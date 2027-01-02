//! Who is using the desktop: the login screen, starting applications as that account, and
//! the requests applications send back.

use std::os::unix::fs::{chown, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use moolux_users::{self as users, User};

use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::ui::{self, Rect};

pub const SOCKET: &str = "/run/desk/wayland-0";
/// The applications that may be asked for.
pub const APPS: [&str; 20] = ["share", "term", "files", "edit", "calc", "settings", "browser", "chromium", "chrome", "app", "view", "store", "tasks", "network", "play", "pdf", "disks", "logs", "install", "welcome"];

pub struct Session {
    pub user: User,
    pub requests: UnixDatagram,
    runtime: String,
    /// The account's `ssh-agent`, which lives as long as the session.
    agent: Option<Child>,
    /// The account's own `svcd`: the services it asked for (`service add`), kept running.
    services: Option<Child>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut svc) = self.services.take() {
            // Asked to stop: it stops its services first (and kills what stays after 5 s).
            // SAFETY: plain signal to our own child.
            unsafe { libc::kill(svc.id() as i32, libc::SIGTERM) };
            let end = std::time::Instant::now() + std::time::Duration::from_secs(7);
            while std::time::Instant::now() < end && matches!(svc.try_wait(), Ok(None)) {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let _ = svc.kill();
            let _ = svc.wait();
        }
        if let Some(mut a) = self.agent.take() {
            let _ = a.kill();
            let _ = a.wait();
        }
    }
}

/// Where the account's ssh agent listens (`SSH_AUTH_SOCK` of everything it starts).
fn agent_socket(runtime: &str) -> String {
    format!("{}/ssh-agent.sock", runtime)
}

/// Start `ssh-agent` as `u`: its keys are the account's own, in memory, never on disk, and
/// nobody else can reach the socket (0600 in a 0700 directory). A missing program is no error:
/// the session works without an agent.
fn start_agent(u: &User, runtime: &str) -> Option<Child> {
    start_as(u, runtime, "/bin/ssh-agent", &["-D", "-a", &agent_socket(runtime)])
}

/// The account's supervisor of its own services (`service add ...` as that account). Not for
/// root: the system's `svcd` is root's.
fn start_services(u: &User, runtime: &str) -> Option<Child> {
    if u.uid == 0 {
        return None;
    }
    start_as(u, runtime, "/bin/svcd", &[])
}

/// A program of the session, run as the account with its runtime folder and home.
fn start_as(u: &User, runtime: &str, program: &str, args: &[&str]) -> Option<Child> {
    let mut c = Command::new(program);
    c.args(args)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("SSH_AUTH_SOCK", agent_socket(runtime))
        .env("PATH", "/bin:/data/bin:/data/dev/bin:/usr/bin")
        .env("USER", &u.name)
        .env("LOGNAME", &u.name)
        .env("HOME", &u.home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let (uid, gid) = (u.uid, u.gid);
    let groups = moolux_users::groups::supplementary(u);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(move || {
            // An ordinary program: the protection from the OOM killer is the desktop's own.
            let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if fd >= 0 {
                libc::write(fd, b"0".as_ptr().cast(), 1);
                libc::close(fd);
            }
            if uid != 0 && (libc::setgroups(groups.len(), groups.as_ptr()) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c.spawn().ok()
}

impl Session {
    /// Prepare the account's runtime directory and give it the desktop's sockets.
    pub fn open(user: User) -> Result<Session, String> {
        let e = |e: std::io::Error| e.to_string();
        let runtime = format!("/run/user/{}", user.uid);
        let _ = std::fs::remove_dir_all(&runtime);
        std::fs::create_dir_all(&runtime).map_err(e)?;
        let socket = format!("{}/desk.sock", runtime);
        let requests = UnixDatagram::bind(&socket).map_err(e)?;
        requests.set_nonblocking(true).map_err(e)?;
        for path in [runtime.as_str(), &socket, SOCKET] {
            chown(path, Some(user.uid), Some(user.gid)).map_err(e)?;
        }
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).map_err(e)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).map_err(e)?;
        std::fs::set_permissions(SOCKET, std::fs::Permissions::from_mode(0o600)).map_err(e)?;
        let _ = std::fs::create_dir_all(&user.home);
        // Whoever sits at the machine may use its speakers.
        give_sound(user.uid, user.gid);
        // For `who` and `last`; the desktop process lives as long as the session.
        users::sessions::start(&user.name, "seat0", "-", std::process::id());
        let agent = start_agent(&user, &runtime);
        // The keys kept in the session keyring (opened at the login) go into the agent.
        if agent.is_some() {
            if let Some(mut load) = start_as(&user, &runtime, "/bin/ssh-add", &["-K"]) {
                std::thread::spawn(move || {
                    let _ = load.wait();
                });
            }
        }
        let services = start_services(&user, &runtime);
        Ok(Session { user, requests, runtime, agent, services })
    }

    /// Start `desk ARGS` for this account. The browsers start as root, because they have to
    /// set up their own view of the file system, and drop their rights themselves.
    pub fn launch(&self, args: &[&str]) -> std::io::Result<Child> {
        self.command(args).spawn()
    }

    /// `desk ARGS` set up for this account, not yet started.
    pub fn command(&self, args: &[&str]) -> Command {
        let u = &self.user;
        let mut c = Command::new("/proc/self/exe");
        c.args(args)
            .env("WAYLAND_DISPLAY", SOCKET)
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("SSH_AUTH_SOCK", agent_socket(&self.runtime))
            .env("HOME", &u.home)
            .env("USER", &u.name)
            .env("LOGNAME", &u.name)
            .env("PATH", "/bin:/data/bin:/data/dev/bin:/usr/bin")
            // Applications and what they start (terminals, bundles) use UTF-8 text.
            .env("LANG", "C.UTF-8")
            .current_dir(&u.home);
        // The desktop protects itself from the OOM killer; its applications are ordinary.
        // SAFETY: only async-signal-safe calls (open, write, close) between fork and exec.
        unsafe {
            c.pre_exec(|| {
                let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                if fd >= 0 {
                    libc::write(fd, b"0".as_ptr().cast(), 1);
                    libc::close(fd);
                }
                Ok(())
            });
        }
        if args.first().is_some_and(|a| ["browser", "chromium", "chrome", "app"].contains(a)) {
            c.env("DESK_UID", u.uid.to_string()).env("DESK_GID", u.gid.to_string());
        } else if u.uid != 0 {
            let (uid, gid) = (u.uid, u.gid);
            let groups = moolux_users::groups::supplementary(u);
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe {
                c.pre_exec(move || {
                    if libc::setgroups(groups.len(), groups.as_ptr()) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        c
    }
}

/// Hand the cameras to an account: by itself only root can open /dev/video*.
pub fn give_cameras(uid: u32, gid: u32) {
    for device in std::fs::read_dir("/dev").into_iter().flatten().flatten() {
        if is_camera(&device.file_name().to_string_lossy()) {
            let _ = chown(device.path(), Some(uid), Some(gid));
        }
    }
}

fn is_camera(name: &str) -> bool {
    name.strip_prefix("video").or_else(|| name.strip_prefix("media")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Hand the sound devices to an account (root again at logout).
pub fn give_sound(uid: u32, gid: u32) {
    give_cameras(uid, gid);
    // The same for sound over Bluetooth: `bt daemon` lets this account play.
    let _ = std::fs::write("/run/sound.user", format!("{}\n", uid));
    for device in std::fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
        let _ = chown(device.path(), Some(uid), Some(gid));
    }
}

/// What the login screen was asked to do.
pub enum Choice {
    None,
    Login(User),
    Restart,
    ShutDown,
    Console,
}

#[derive(Default)]
pub struct Greeter {
    users: Vec<User>,
    chosen: usize,
    password: String,
    message: String,
    /// The screen lock of one account: only its password, and no way round it.
    lock: bool,
    /// The password is shown as typed.
    show: bool,
}

const BOX_W: i32 = 360;

/// The button at the right end of the password field.
fn show_button(field: Rect) -> Rect {
    Rect { x: field.x + field.w - 52, y: field.y + 2, w: 50, h: field.h - 4 }
}

/// Which of the seven bars (top, top left, top right, middle, bottom left, bottom right,
/// bottom) make a digit.
fn bars(c: char) -> [bool; 7] {
    let on = match c {
        '0' => 0b1110111,
        '1' => 0b0010010,
        '2' => 0b1011101,
        '3' => 0b1011011,
        '4' => 0b0111010,
        '5' => 0b1101011,
        '6' => 0b1101111,
        '7' => 0b1010010,
        '8' => 0b1111111,
        '9' => 0b1111011,
        _ => 0,
    };
    std::array::from_fn(|i| on >> (6 - i) & 1 == 1)
}

/// The clock, centred on `cx`, drawn as seven-bar digits `height` pixels high: the same
/// at any size, whatever font the desktop uses.
fn large(c: &mut Canvas, cx: i32, y: i32, text: &str, scale: i32) {
    let height = GLYPH_H * scale;
    let (digit_w, thick, gap) = (height * 11 / 20, (height / 9).max(2), height / 6);
    let width = |ch: char| if ch == ':' { thick * 2 } else { digit_w };
    let total: i32 = text.chars().map(width).sum::<i32>() + gap * (text.chars().count() as i32 - 1).max(0);
    let mut x = cx - total / 2;
    for ch in text.chars() {
        let w = width(ch);
        // A shadow keeps it readable on a light picture; then the bars themselves.
        for (dx, colour) in [(2, 0x101010), (0, 0xf2f2f2)] {
            let (x, y) = (x + dx, y + dx);
            if ch == ':' {
                for dot in [height / 3, height * 2 / 3] {
                    c.fill(x, y + dot - thick / 2, thick * 2, thick * 2, colour);
                }
                continue;
            }
            let half = height / 2;
            let rects = [
                (thick, 0, w - 2 * thick, thick),
                (0, thick, thick, half - thick),
                (w - thick, thick, thick, half - thick),
                (thick, half - thick / 2, w - 2 * thick, thick),
                (0, half + thick / 2, thick, half - thick),
                (w - thick, half + thick / 2, thick, half - thick),
                (thick, height - thick, w - 2 * thick, thick),
            ];
            for (on, (rx, ry, rw, rh)) in bars(ch).into_iter().zip(rects) {
                if on {
                    c.fill(x + rx, y + ry, rw, rh, colour);
                }
            }
        }
        x += w + gap;
    }
}

/// The guest: no password, a home that is made new for each visit on the memory-backed
/// `/run`, so that nothing is left behind once the machine is off.
pub const GUEST_UID: u32 = 59999;
const GUEST_HOME: &str = "/run/guest";

pub fn guest() -> User {
    User { name: "guest".into(), uid: GUEST_UID, gid: GUEST_UID, home: GUEST_HOME.into() }
}

/// An empty home for the guest (the welcome wizard is not shown to it).
fn prepare_guest(home: &std::path::Path, owner: bool) -> std::io::Result<()> {
    let _ = std::fs::remove_dir_all(home);
    std::fs::create_dir_all(home)?;
    std::fs::write(home.join(".desk.conf"), "welcome=done\n")?;
    std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700))?;
    if owner {
        for path in [home.to_path_buf(), home.join(".desk.conf")] {
            chown(&path, Some(GUEST_UID), Some(GUEST_UID))?;
        }
    }
    Ok(())
}

impl Greeter {
    pub fn new() -> Greeter {
        let mut users = users::login_accounts();
        users.push(guest());
        Greeter { users, ..Greeter::default() }
    }

    pub fn lock(user: User) -> Greeter {
        Greeter { users: vec![user], lock: true, ..Greeter::default() }
    }

    fn buttons(&self) -> &'static [&'static str] {
        if self.lock {
            &["Restart", "Shut down"]
        } else {
            &["Restart", "Shut down", "Text console"]
        }
    }

    fn layout(&self, screen: (i32, i32)) -> (Rect, Vec<Rect>, Rect, Rect, Vec<Rect>) {
        let rows = self.users.len().min(6) as i32;
        let h = 240 + rows * 32;
        let b = Rect { x: (screen.0 - BOX_W) / 2, y: (screen.1 - h) / 2, w: BOX_W, h };
        let names = (0..rows).map(|i| Rect { x: b.x + 24, y: b.y + 114 + i * 32, w: BOX_W - 48, h: 28 }).collect();
        let field = Rect { x: b.x + 24, y: b.y + 126 + rows * 32, w: BOX_W - 48, h: 28 };
        let enter = Rect { x: b.x + 24, y: field.y + 40, w: BOX_W - 48, h: 30 };
        let mut at = 16;
        let power = self
            .buttons()
            .iter()
            .map(|l| {
                let r = Rect { x: at, y: screen.1 - 40, w: crate::canvas::text_width(l) + 24, h: 26 };
                at += r.w + 8;
                r
            })
            .collect();
        (b, names, field, enter, power)
    }

    /// `clock` is "HH:MM"; `caps` says Caps Lock is on.
    pub fn draw(&self, c: &mut Canvas, clock: &str, caps: bool) {
        let (b, names, field, enter, power) = self.layout((c.w, c.h));
        // The time and the day above the card, where there is room for them.
        if b.y >= 110 {
            let (year, month, day) = crate::panel::today();
            large(c, c.w / 2, b.y - 100, clock, 4);
            let date = crate::panel::long_date(year, month, day);
            let x = (c.w - crate::canvas::text_width(&date)) / 2;
            c.text(x + 1, b.y - 27, &date, 0x101010);
            c.text(x, b.y - 28, &date, 0xf2f2f2);
        }
        c.shadow(b.x, b.y, b.w, b.h, 18);
        c.round(b.x - 1, b.y - 1, b.w + 2, b.h + 2, 11, ui::BORDER);
        c.round(b.x, b.y, b.w, b.h, 10, 0x2f2f2f);
        // The chosen account's picture: its first letter on a green disc.
        let name = self.users.get(self.chosen).map_or("?", |u| u.name.as_str());
        let (cx, cy) = (b.x + b.w / 2, b.y + 46);
        c.circle(cx, cy, 30, 0x6f8a5a);
        c.circle(cx, cy, 28, ui::ACCENT);
        // At twice the text's size (a 16 px letter was lost in the 60 px disc).
        let letter = name.chars().next().unwrap_or('?').to_ascii_uppercase();
        let (lw, lh) = crate::canvas::cell_size(200);
        if !c.glyph_zoom(cx - lw / 2, cy - lh / 2, letter, 0xffffff, true, 200) {
            c.glyph(cx - glyph_w() / 2, cy - 8, letter, 0xffffff, true);
        }
        let heading = if self.lock { format!("{} (locked)", name) } else { "Welcome to MooLux".to_string() };
        c.text(b.x + (b.w - crate::canvas::text_width(&heading)) / 2, b.y + 86, &heading, ui::TEXT);
        let first = self.chosen.saturating_sub(5);
        for (r, (i, u)) in names.into_iter().zip(self.users.iter().enumerate().skip(first)) {
            ui::button(c, r, &u.name, if i == self.chosen { ui::ACCENT } else { ui::BUTTON });
        }
        c.round(field.x, field.y, field.w, field.h, 4, ui::ACCENT);
        c.round(field.x + 1, field.y + 1, field.w - 2, field.h - 2, 3, ui::FIELD);
        let room = ((field.w - 68) / glyph_w()).max(4) as usize;
        let count = self.password.chars().count();
        // The end of a long one: where the typing is.
        let typed: String = if self.show { self.password.chars().skip(count.saturating_sub(room - 1)).collect() } else { "*".repeat(count.min(room - 1)) };
        let shown = if self.password.is_empty() { "Password".to_string() } else { format!("{}_", typed) };
        c.text(field.x + 8, field.y + 6, &shown, if self.password.is_empty() { ui::DIM } else { ui::TEXT });
        ui::button(c, show_button(field), if self.show { "Hide" } else { "Show" }, ui::BUTTON);
        if caps {
            let text = "Caps Lock is ON";
            let w = crate::canvas::text_width(&text) + 20;
            let badge = Rect { x: b.x + (b.w - w) / 2, y: enter.y + 56, w, h: GLYPH_H + 4 };
            c.round(badge.x, badge.y, badge.w, badge.h, 8, ui::WARN);
            ui::text_on(c, badge.x + 10, badge.y + 2, text, ui::WARN);
        }
        ui::button(c, enter, if self.lock { "Unlock" } else { "Log in" }, ui::ACCENT);
        c.text(b.x + 24, enter.y + 40, &ui::clip(&self.message, ((b.w - 48) / glyph_w()) as usize), 0xe88a8a);
        for (r, label) in power.into_iter().zip(self.buttons()) {
            c.shadow(r.x, r.y, r.w, r.h, 4);
            ui::button(c, r, label, 0x2f2f2f);
        }
    }

    fn login(&mut self) -> Choice {
        let Some(user) = self.users.get(self.chosen).cloned() else { return Choice::None };
        let password = std::mem::take(&mut self.password);
        self.show = false;
        // Root without a password is open, as the console is, while it is the only account.
        // Other accounts need one.
        let open = user.uid == 0 && users::root_is_open();
        // The lock of a guest's screen opens without a password and keeps the home.
        if user.uid == GUEST_UID && self.lock {
            return Choice::Login(user);
        }
        if user.uid == GUEST_UID {
            return match prepare_guest(std::path::Path::new(GUEST_HOME), true) {
                Ok(()) => Choice::Login(user),
                Err(e) => {
                    self.message = format!("guest session: {}", e);
                    Choice::None
                }
            };
        }
        if open || users::verify(&user.name, &password) {
            // The session keyring opens with the password (and is made on the first login).
            if !open && !password.is_empty() {
                let paths = moolux_vault::keyring::Paths::of(&user.home, user.uid);
                let _ = if moolux_vault::keyring::exists(&paths) {
                    moolux_vault::keyring::unlock(&paths, &password, Some(user.uid))
                } else {
                    moolux_vault::keyring::create(&paths, &password, Some(user.uid))
                };
            }
            return Choice::Login(user);
        }
        self.message = if users::has_password(&user.name) || user.uid == 0 { "wrong password".into() } else { format!("set one first: passwd {}", user.name) };
        Choice::None
    }

    /// A key, as the bytes a terminal would get.
    pub fn key(&mut self, bytes: &[u8]) -> Choice {
        match bytes {
            [b'\r'] => return self.login(),
            [b'\t'] | b"\x1b[B" => self.chosen = (self.chosen + 1) % self.users.len().max(1),
            b"\x1b[A" => self.chosen = (self.chosen + self.users.len().max(1) - 1) % self.users.len().max(1),
            [0x7f] => {
                self.password.pop();
            }
            [0x1b] => self.password.clear(),
            [b] if (32..127).contains(b) && self.password.len() < 128 => self.password.push(*b as char),
            _ => {}
        }
        Choice::None
    }

    pub fn click(&mut self, screen: (i32, i32), x: i32, y: i32) -> Choice {
        let (_, names, field, enter, power) = self.layout(screen);
        let first = self.chosen.saturating_sub(5);
        if let Some(i) = names.iter().position(|r| r.has(x, y)) {
            self.chosen = first + i;
            self.show = false;
            self.message.clear();
        } else if show_button(field).has(x, y) {
            self.show = !self.show;
        } else if enter.has(x, y) {
            return self.login();
        } else if let Some(i) = power.iter().position(|r| r.has(x, y)) {
            return match i {
                0 => Choice::Restart,
                1 => Choice::ShutDown,
                _ => Choice::Console,
            };
        }
        Choice::None
    }
}

#[cfg(test)]
mod camera_tests {
    #[test]
    fn camera_names() {
        for yes in ["video0", "video12", "media0"] {
            assert!(super::is_camera(yes), "{yes}");
        }
        for no in ["video", "media", "vda", "videox", "mediactl"] {
            assert!(!super::is_camera(no), "{no}");
        }
    }
}

#[cfg(test)]
mod guest_tests {
    use super::*;

    #[test]
    fn the_clock_digits_have_their_bars() {
        let lit = |c| bars(c).iter().filter(|b| **b).count();
        assert_eq!((lit('8'), lit('1'), lit('7'), lit('0'), lit('4')), (7, 2, 3, 6, 4));
        assert_eq!(lit(':'), 0);
        // Every digit is different from the others.
        let all: std::collections::HashSet<[bool; 7]> = ('0'..='9').map(bars).collect();
        assert_eq!(all.len(), 10);
    }

    #[test]
    fn the_clock_fits_inside_the_screen_and_draws_something() {
        let mut px = vec![0u32; 600 * 200];
        let mut c = Canvas { px: &mut px, w: 600, h: 200 };
        large(&mut c, 300, 20, "12:34", 4);
        assert!(px.iter().any(|p| *p == 0xf2f2f2));
        // Nothing is drawn at the edges of a 600 pixel wide canvas.
        assert!((0..200).all(|y| px[y * 600] == 0 && px[y * 600 + 599] == 0));
    }

    #[test]
    fn the_agent_socket_is_in_the_runtime_directory() {
        assert_eq!(agent_socket("/run/user/1000"), "/run/user/1000/ssh-agent.sock");
    }

    #[test]
    fn the_guest_is_a_person_without_an_account_and_starts_with_an_empty_home() {
        let g = guest();
        assert!(users::is_person(&g));
        assert!(!users::accounts().iter().any(|u| u.uid == g.uid));
        let d = std::env::temp_dir().join(format!("desk-guest-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("left-behind"), "x").unwrap();
        prepare_guest(&d, false).unwrap();
        assert!(!d.join("left-behind").exists());
        assert_eq!(std::fs::read_to_string(d.join(".desk.conf")).unwrap(), "welcome=done\n");
        let _ = std::fs::remove_dir_all(&d);
    }
}
