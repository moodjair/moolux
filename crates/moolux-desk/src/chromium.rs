//! `desk chromium` and `desk chrome`: optional add-ons. Debian's Chromium and the libraries
//! it needs are in /data/chromium (scripts/build-chromium.sh); Google Chrome, fetched from
//! Google by `addons`, is in /data/google-chrome and runs on the same libraries. Both run in
//! their own view of the file system.
//!
//! Unlike the Servo browser it keeps its own sandbox, which makes user namespaces. The
//! kernel refuses those to a chrooted process, so the bundle is moved over `/` of a private
//! mount namespace (the initramfs cannot be pivoted away from), as `box` does.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crate::browser::{mount, own};

/// The number of the X display that is the screen to share, inside the sandbox.
const SCREEN: u32 = 77;
pub const ROOT: &str = "/data/chromium";
pub const CHROME: &str = "/data/google-chrome";
/// The home inside for a root session, whose browser is nobody. Made anew at every start;
/// a user's browser sees their home under its own name, and this name leads there too
/// (profiles written before say it).
const HOME: &str = "/home/user";

/// Where the home is inside: the user's own path when it is a plain one under `/data/home`
/// or `/home`.
fn inside_home(session_uid: u32, mine: &str) -> String {
    let rest = mine.strip_prefix("/data/home/").or_else(|| mine.strip_prefix("/home/"));
    let plain = rest.is_some_and(|n| !n.is_empty() && !n.starts_with('.') && !n.contains('/'));
    if session_uid != 0 && plain { mine.to_string() } else { HOME.to_string() }
}

/// What makes the Open and Save dialogs (GTK 3) look like the desktop: its light or dark
/// theme, buttons that stand out, and a size that fits a small screen. The sizes the user
/// gives the dialogs are kept in the profile, which outlives the home.
fn dress(home: &str, dark: bool) -> std::io::Result<()> {
    use std::fs;
    let gtk = format!("{}/.config/gtk-3.0", home);
    fs::create_dir_all(&gtk)?;
    let theme = if dark { "Adwaita-dark" } else { "Adwaita" };
    fs::write(format!("{}/settings.ini", gtk), format!("[Settings]\ngtk-theme-name={}\ngtk-application-prefer-dark-theme={}\n", theme, dark))?;
    fs::write(format!("{}/gtk.css", gtk), "dialog button.suggested-action, dialog button:default { background-image: none; background-color: #3b7d4f; color: #ffffff; }\n")?;
    fs::create_dir_all("/profile/glib-2.0/settings")?;
    let keep = "/profile/glib-2.0/settings/keyfile";
    let text = fs::read_to_string(keep).unwrap_or_else(|_| FIRST_CHOOSER.into());
    fs::write(keep, with_theme(&text, theme))?;
    match std::os::unix::fs::symlink("/profile/glib-2.0", format!("{}/.config/glib-2.0", home)) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// The Open and Save dialogs' first size. GTK 3 takes the kept size only together with a
/// kept place (`window-position` not negative), so both are given; without the place the
/// dialog opened at its own large size and kept that.
const FIRST_CHOOSER: &str = "[org/gtk/settings/file-chooser]\nwindow-size=(720, 480)\nwindow-position=(0, 0)\n";

/// The kept settings with the theme of the interface set to `theme`.
fn with_theme(keyfile: &str, theme: &str) -> String {
    const GROUP: &str = "[org/gnome/desktop/interface]";
    let ours = format!("gtk-theme='{}'", theme);
    let mut lines: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in keyfile.lines() {
        if line.starts_with('[') {
            inside = line == GROUP;
        }
        if !(inside && line.starts_with("gtk-theme=")) {
            lines.push(line);
        }
    }
    let at = match lines.iter().position(|l| *l == GROUP) {
        Some(k) => k + 1,
        None => {
            lines.push(GROUP);
            lines.len()
        }
    };
    lines.insert(at, &ours);
    lines.iter().map(|l| format!("{}\n", l)).collect()
}

/// The group the sound devices are lent to, for a browser started from a root session.
pub(crate) const AUDIO_GROUP: u32 = 29;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Browser {
    Chromium,
    Chrome,
}

impl Browser {
    /// The `desk` command, which is also the name of the profiles' folder.
    pub fn command(self) -> &'static str {
        match self {
            Browser::Chromium => "chromium",
            Browser::Chrome => "chrome",
        }
    }

    /// Its program, as seen inside.
    fn program(self) -> &'static str {
        match self {
            Browser::Chromium => "/usr/lib/chromium/chromium",
            Browser::Chrome => "/opt/google/chrome/chrome",
        }
    }

    /// Ready to start (Chrome needs the Chromium add-on for its libraries).
    pub fn installed(self) -> bool {
        let chromium = Path::new(ROOT).join("usr/lib/chromium/chromium").exists();
        match self {
            Browser::Chromium => chromium,
            Browser::Chrome => chromium && Path::new(CHROME).join("chrome/chrome").exists(),
        }
    }
}

/// A new profile uses the desktop's title bar instead of drawing a second set of buttons, and
/// saves into Downloads without asking: the rest of the home inside is gone at the end.
fn first_settings(home: &str) {
    let settings = "/profile/Default/Preferences";
    if !Path::new(settings).exists() {
        let _ = std::fs::create_dir_all("/profile/Default");
        let preferences = r#"{"browser":{"custom_chrome_frame":false},"download":{"default_directory":"HOME/Downloads","prompt_for_download":false},"savefile":{"default_directory":"HOME/Downloads"},"selectfile":{"last_directory":"HOME/Downloads"}}"#;
        let _ = std::fs::write(settings, preferences.replace("HOME", home));
    }
}

/// Written by `bt daemon` while it carries browser sound on to Bluetooth earbuds.
const BRIDGE: &str = "/run/bluetooth.bridge";

/// ALSA settings that point the browser's sound and microphone at the loopback card, whose
/// other end the daemon serves. `ready` is what the daemon wrote into [`BRIDGE`]: the sizes
/// its ends took, which the kernel makes ours take too. An older daemon wrote none and
/// used a third of a second.
fn to_bridge(ready: &str) -> String {
    let size = |name: &str| {
        ready.lines().find_map(|l| {
            let mut words = l.split_whitespace();
            (words.next() == Some(name)).then(|| Some((words.next()?.parse::<u32>().ok()?, words.next()?.parse::<u32>().ok()?))).flatten()
        })
    };
    let (play, record) = (size("play").unwrap_or((2048, 16384)), size("record").unwrap_or((2048, 16384)));
    format!(
        r#"pcm.moolux_play {{
    type dmix
    ipc_key 1297626704
    ipc_key_add_uid true
    slave {{ pcm "hw:Loopback,0,0" rate 48000 channels 2 format S16_LE period_size {} buffer_size {} }}
}}
pcm.moolux_record {{
    type dsnoop
    ipc_key 1297626705
    ipc_key_add_uid true
    slave {{ pcm "hw:Loopback,0,0" rate 48000 channels 2 format S16_LE period_size {} buffer_size {} }}
}}
pcm.moolux_play_any {{ type plug slave.pcm "moolux_play" }}
pcm.moolux_record_any {{ type plug slave.pcm "moolux_record" }}
pcm.!default {{
    type asym
    playback.pcm "moolux_play_any"
    capture.pcm "moolux_record_any"
}}
"#,
        play.0, play.1, record.0, record.1
    )
}

/// Run `f` with the user's rights on files, so that nothing they put in their own folders
/// makes root create or change something elsewhere.
pub(crate) fn as_user<T>(uid: u32, gid: u32, f: impl FnOnce() -> T) -> T {
    // SAFETY: only changes which account file system calls are checked against.
    unsafe {
        libc::setfsgid(gid);
        libc::setfsuid(uid);
    }
    let result = f();
    // SAFETY: back to root.
    unsafe {
        libc::setfsuid(0);
        libc::setfsgid(0);
    }
    result
}

/// Let a sandboxed program draw on the graphics card: its user (for a root session, whose
/// programs are nobody's, the shared group) may open the render node.
pub fn give_gpu(session_uid: u32, uid: u32, gid: u32) -> std::io::Result<()> {
    let node = "/dev/dri/renderD128";
    let (owner, group) = if session_uid == 0 { (None, AUDIO_GROUP) } else { (Some(uid), gid) };
    std::os::unix::fs::chown(node, owner, Some(group)).and_then(|()| std::fs::set_permissions(node, std::os::unix::fs::PermissionsExt::from_mode(0o660)))
}

/// The user's own folder (Downloads): made if it is missing, and theirs even when something
/// else made it first (a root shell, an installer). The browser asks where to save instead of
/// saving when it cannot write to its folder, and what it was told to open is lost.
pub(crate) fn user_folder(path: &str, uid: u32, gid: u32) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    as_user(uid, gid, || dir(path))?;
    // Not following a link: the user could point it anywhere.
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {}", path, e))?;
    if meta.is_dir() && (meta.uid() != uid || meta.mode() & 0o700 != 0o700) {
        own(path, uid, gid)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(meta.mode() & 0o7777 | 0o700)).map_err(|e| format!("{}: {}", path, e))?;
    }
    Ok(())
}

/// In a root session the browser saves to `target` (it runs as nobody and cannot use root's
/// home). So that the files are found in root's own Downloads, that name leads there; a
/// Downloads folder (or anything else) that is already there is left alone.
pub(crate) fn link_downloads(home: &std::path::Path, target: &str) {
    let link = home.join("Downloads");
    if std::fs::symlink_metadata(&link).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        let _ = std::os::unix::fs::symlink(target, &link);
    }
}

/// Bind a file or folder of the user's onto `to`. It is opened with the user's rights, so
/// that a link put in its place cannot make root show them something they could not open.
pub(crate) fn bind_own(from: &str, to: &str, uid: u32, gid: u32) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let held = as_user(uid, gid, || std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH).open(from)).map_err(|e| format!("{}: {}", from, e))?;
    mount(&format!("/proc/self/fd/{}", held.as_raw_fd()), to, "none", libc::MS_BIND)
}

pub(crate) fn dir(path: &str) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("{}: {}", path, e))
}

pub fn run(browser: Browser, url: Option<&str>) -> Result<(), String> {
    let command = browser.command();
    // Read before /run is out of sight.
    let tracing = std::path::Path::new("/run/desk-trace-dnd").exists();
    if !browser.installed() {
        return Err(format!("{} is not installed: see Software in the menu", command));
    }
    // SAFETY: plain getter.
    if unsafe { libc::getuid() } != 0 || std::env::var_os("DESK_UID").is_none() {
        // Only the desktop starts it properly (also for root at a terminal): ask it to.
        let mut args = vec![command];
        args.extend(url);
        return crate::ipc::open(&args);
    }
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok()).ok_or(format!("bad {}", name));
    let (session_uid, session_gid) = (number("DESK_UID")?, number("DESK_GID")?);
    // Web pages never run as root: a root session's browser runs as nobody.
    let (uid, gid) = if session_uid == 0 { (65534, 65534) } else { (session_uid, session_gid) };
    let name = std::env::var("USER").unwrap_or_else(|_| "root".into());
    let downloads = if session_uid == 0 {
        // Root's home is closed to nobody.
        dir("/data/downloads")?;
        own("/data/downloads", uid, gid)?;
        link_downloads(std::path::Path::new("/root"), "/data/downloads");
        "/data/downloads".to_string()
    } else {
        let downloads = format!("{}/Downloads", std::env::var("HOME").map_err(|_| "no HOME".to_string())?);
        user_folder(&downloads, uid, gid)?;
        downloads
    };
    let mine = std::env::var("HOME").unwrap_or_default();
    let inside = inside_home(session_uid, &mine);
    // Read with the user's rights: the file is theirs to point anywhere.
    let dark = as_user(uid, gid, || std::fs::read_to_string(format!("{}/.desk.conf", mine))).map_or(true, |c| !c.lines().any(|l| l == "theme=light"));
    // Settings, cookies and the cache stay outside the bundle, so that an update keeps them.
    // The parent is root's, so a user cannot put a link in their folder's place.
    let profile = format!("/data/{}-profile/{}", command, name);
    dir(&profile)?;
    own(&profile, uid, gid)?;
    std::fs::set_permissions(&profile, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|e| e.to_string())?;
    // /tmp is kept per account until the next boot: a second start finds the running
    // Chromium through a socket there and hands it the address.
    let tmp = format!("/run/chromium/{}", uid);
    dir(&tmp)?;
    own(&tmp, uid, gid)?;
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|e| e.to_string())?;

    // A mount namespace of its own: nothing is left behind when the browser ends.
    // SAFETY: plain unshare of the mount namespace.
    if unsafe { libc::unshare(libc::CLONE_NEWNS) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // Nothing mounted here shows outside, but a USB stick plugged in or taken out outside
    // does here (/media is a shared mount).
    mount("none", "/", "none", libc::MS_REC | libc::MS_SLAVE)?;
    mount(ROOT, ROOT, "none", libc::MS_BIND)?;
    let at = |p: &str| format!("{}{}", ROOT, p);
    for d in ["/dev", "/proc", "/sys"] {
        mount(d, &at(d), "none", libc::MS_BIND | libc::MS_REC)?;
    }
    dir(&at("/data"))?;
    for d in ["/dev/shm", "/run", "/home", "/data"] {
        mount("tmpfs", &at(d), "tmpfs", libc::MS_NOSUID | libc::MS_NODEV)?;
    }
    std::fs::set_permissions(at("/dev/shm"), std::os::unix::fs::PermissionsExt::from_mode(0o1777)).map_err(|e| e.to_string())?;
    mount(&tmp, &at("/tmp"), "none", libc::MS_BIND)?;
    // Mount points in the new, still root-only home; then it is handed to the user.
    let home = at(&inside);
    let inside_downloads = format!("{}/Downloads", home);
    dir(&inside_downloads)?;
    bind_own(&downloads, &inside_downloads, uid, gid)?;
    own(&home, uid, gid)?;
    if inside != HOME {
        std::os::unix::fs::symlink(&inside, at(HOME)).map_err(|e| format!("{}: {}", HOME, e))?;
    }
    if let Some(user_name) = inside.strip_prefix("/data/home/") {
        let alias = format!("/home/{}", user_name);
        if alias != HOME {
            std::os::unix::fs::symlink(&inside, at(&alias)).map_err(|e| format!("{}: {}", alias, e))?;
        }
    }
    // In a root session, File Explorer drags from /root/Downloads or /data/downloads.
    if session_uid == 0 {
        std::os::unix::fs::symlink(format!("{}/Downloads", HOME), at("/data/downloads")).map_err(|e| format!("/data/downloads: {}", e))?;
        dir(&at("/root"))?;
        mount("tmpfs", &at("/root"), "tmpfs", libc::MS_NOSUID | libc::MS_NODEV)?;
        std::fs::set_permissions(at("/root"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(|e| e.to_string())?;
        std::os::unix::fs::symlink(format!("{}/Downloads", HOME), at("/root/Downloads")).map_err(|e| format!("/root/Downloads: {}", e))?;
    }
    // The user's other folders and the USB sticks, to open files from and save into. Not
    // for a root session, whose browser is nobody.
    if session_uid != 0 {
        for folder in ["Documents", "Pictures", "Desktop", "Videos", "Music"] {
            let (from, to) = (format!("{}/{}", mine, folder), format!("{}/{}", home, folder));
            if let Err(e) = user_folder(&from, uid, gid).and_then(|()| dir(&to)).and_then(|()| bind_own(&from, &to, uid, gid)) {
                eprintln!("desk: {}: {}", command, e);
            }
        }
        if Path::new("/media").is_dir() {
            dir(&at("/media"))?;
            mount("/media", &at("/media"), "none", libc::MS_BIND | libc::MS_REC)?;
        }
    }
    mount(&profile, &at("/profile"), "none", libc::MS_BIND)?;
    // The machine's names, accounts and time zone (the bundle has empty files for them).
    for file in ["/etc/resolv.conf", "/etc/hosts", "/etc/passwd", "/etc/localtime"] {
        if Path::new(file).exists() {
            mount(file, &at(file), "none", libc::MS_BIND)?;
        }
    }

    // A root session's browser is nobody, who cannot open the sound devices: lend them to
    // a group of the browser's own, for the speakers and the microphone.
    let audio = if session_uid == 0 { AUDIO_GROUP } else { gid };
    if session_uid == 0 {
        for device in std::fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
            let path = device.path();
            std::os::unix::fs::chown(&path, None, Some(AUDIO_GROUP)).and_then(|_| std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o660))).map_err(|e| format!("{}: {}", path.display(), e))?;
        }
    }
    crate::session::give_cameras(uid, gid);
    let render_node = "/dev/dri/renderD128";
    let has_gpu = std::env::var_os("MOOLUX_SW_GL").is_none() && Path::new(render_node).exists() && {
        let perm = give_gpu(session_uid, uid, gid);
        if let Err(e) = perm {
            eprintln!("desk: {}: {}: {}", command, render_node, e);
            false
        } else {
            dir(&at("/dev/dri"))?;
            let _ = std::fs::File::create(at(render_node));
            mount(render_node, &at(render_node), "none", libc::MS_BIND).is_ok()
        }
    };
    let _ = moolux_sound::enable_mic();
    if Path::new(BRIDGE).exists() {
        // The loopback card may have come after the login that handed the devices out.
        if session_uid != 0 {
            if let Some(card) = moolux_sound::loopback() {
                let ours = [format!("controlC{}", card), format!("pcmC{}D", card)];
                for device in std::fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
                    if ours.iter().any(|o| device.file_name().to_string_lossy().starts_with(o.as_str())) {
                        std::os::unix::fs::chown(device.path(), Some(uid), Some(gid)).map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        let ready = std::fs::read_to_string(BRIDGE).unwrap_or_default();
        std::fs::write(at("/run/asound.conf"), to_bridge(&ready)).map_err(|e| e.to_string())?;
        // The bundle has no such file; an empty one changes nothing.
        let target = at("/etc/asound.conf");
        if !Path::new(&target).exists() {
            std::fs::File::create(&target).map_err(|e| format!("{}: {}", target, e))?;
        }
        mount(&at("/run/asound.conf"), &target, "none", libc::MS_BIND)?;
    } else if let Some((card, device)) = moolux_sound::choice::output() {
        // The device the user chose, instead of the first card.
        let config = format!("pcm.!default {{ type plug slave.pcm \"dmix:{},{}\" }}\n", card, device);
        std::fs::write(at("/run/asound.conf"), config).map_err(|e| e.to_string())?;
        let target = at("/etc/asound.conf");
        if !Path::new(&target).exists() {
            std::fs::File::create(&target).map_err(|e| format!("{}: {}", target, e))?;
        }
        mount(&at("/run/asound.conf"), &target, "none", libc::MS_BIND)?;
    }

    // The sound library wants a group called "audio" for what programs playing at the same
    // time share: the group the sound devices belong to.
    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
    let mut groups: String = groups.lines().filter(|l| !l.starts_with("audio:")).map(|l| format!("{}\n", l)).collect();
    groups.push_str(&format!("audio:x:{}:\n", audio));
    std::fs::write(at("/run/group"), groups).map_err(|e| e.to_string())?;
    mount(&at("/run/group"), &at("/etc/group"), "none", libc::MS_BIND)?;

    // Printing: libcups finds a server at this socket, kept by a helper that ends with the
    // browser. Without it the browser can still save a page as PDF itself.
    if let Err(e) = moolux_desk::print::cups::start(&at(moolux_desk::print::cups::SOCKET_IN), uid, gid, &downloads) {
        eprintln!("desk: {}: no printing: {}", command, e);
    }

    // The one thing it may ask of the desktop: to open an address. Sign-in callbacks of other
    // programs (`antigravity://...`) and mail links reach their program this way (bridge.rs).
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", session_uid));
    let door = (|| -> Result<(), String> {
        let _ = std::fs::create_dir_all(at("/usr/bin"));
        std::fs::File::create(at("/usr/bin/xdg-open")).map_err(|e| e.to_string())?;
        mount("/bin/desk", &at("/usr/bin/xdg-open"), "none", libc::MS_BIND)?;
        crate::bridge::start(&at(crate::bridge::SOCKET_IN), (uid, gid), (session_uid, session_gid), &runtime, &mine)
    })();
    if let Err(e) = door {
        eprintln!("desk: {}: cannot open addresses on the desktop: {}", command, e);
    }

    // Expose the Wayland socket via bind-mount for both root and user sessions so GTK3
    // (Save As / Upload file chooser) can open a second Wayland connection alongside Ozone.
    let socket = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| crate::session::SOCKET.into());
    if session_uid == 0 {
        std::os::unix::fs::chown(&socket, None, Some(AUDIO_GROUP))
            .and_then(|_| std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o660)))
            .map_err(|e| format!("{}: {}", socket, e))?;
    }
    // Sharing the screen in a call: the desktop's little X server (server/screencast.rs),
    // which asks the person first. Without it there is the browser's own tab sharing.
    let screen = crate::server::screencast::socket(session_uid);
    let shares = Path::new(&screen).exists() && (|| -> Result<(), String> {
        if session_uid == 0 {
            std::os::unix::fs::chown(&screen, None, Some(AUDIO_GROUP)).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&screen, std::os::unix::fs::PermissionsExt::from_mode(0o660)).map_err(|e| e.to_string())?;
        }
        let inside = at(&format!("/tmp/.X11-unix/X{}", SCREEN));
        dir(&at("/tmp/.X11-unix"))?;
        let _ = std::fs::remove_file(&inside);
        std::fs::File::create(&inside).map_err(|e| e.to_string())?;
        mount(&screen, &inside, "none", libc::MS_BIND)
    })()
    .map_err(|e| eprintln!("desk: {}: no screen sharing: {}", command, e))
    .is_ok();
    std::fs::File::create(at("/run/wayland-0")).map_err(|e| e.to_string())?;
    mount(&socket, &at("/run/wayland-0"), "none", libc::MS_BIND)?;
    if browser == Browser::Chrome {
        dir(&at("/opt/google/chrome"))?;
        mount(&format!("{}/chrome", CHROME), &at("/opt/google/chrome"), "none", libc::MS_BIND)?;
    }
    mount("none", ROOT, "none", libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY)?;

    std::env::set_current_dir(ROOT).map_err(|e| e.to_string())?;
    mount(".", "/", "none", libc::MS_MOVE)?;
    std::os::unix::fs::chroot(".").map_err(|e| format!("chroot: {}", e))?;
    std::env::set_current_dir(&inside).map_err(|e| e.to_string())?;
    // SAFETY: dropping privileges for good, groups first.
    if unsafe { libc::setgroups(1, &audio) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 } {
        return Err(format!("cannot drop privileges: {}", std::io::Error::last_os_error()));
    }
    first_settings(&inside);
    if let Err(e) = dress(&inside, dark) {
        eprintln!("desk: {}: the dialogs' looks: {}", command, e);
    }
    let mut c = Command::new(browser.program());
    c.env_clear()
        .env("HOME", &inside)
        .env("USER", &name)
        .env("LOGNAME", &name)
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("XDG_RUNTIME_DIR", "/tmp")
        // What the browser takes the picture of a screen from; its windows are Wayland's
        // whatever this says (`--ozone-platform`).
        .env("XDG_SESSION_TYPE", if shares { "x11" } else { "wayland" })
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .env("XDG_DATA_DIRS", "/usr/share")
        .env("GDK_BACKEND", "wayland")
        .env("GTK_USE_PORTAL", "0")
        // No dconf service here: the file chooser keeps its size (and the rest) in a file.
        .env("GSETTINGS_BACKEND", "keyfile")
        .env("WAYLAND_DISPLAY", "/run/wayland-0")
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "disabled:")
        .env("CUPS_SERVER", moolux_desk::print::cups::SOCKET_IN);
    if shares {
        c.env("DISPLAY", format!(":{}", SCREEN));
    }
    if tracing {
        // The browser's side of a drag (see `server::dnd::trace`): every Wayland message.
        c.env("WAYLAND_DEBUG", "1");
        if let Ok(log) = std::fs::File::create("/tmp/wayland.log") {
            c.stderr(log);
        }
    }
    // Use /dev/dri/renderD128 + zwp_linux_dmabuf_v1 when available; keep HTTP cache in RAM (/tmp).
    c.args([
        "--ozone-platform=wayland",
        "--no-first-run",
        "--no-default-browser-check",
        "--password-store=basic",
        "--user-data-dir=/profile",
        "--disk-cache-dir=/tmp/chrome-cache",
        "--disk-cache-size=268435456",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-features=MediaRouter",
        "--num-raster-threads=4",
    ]);
    if has_gpu {
        // Video decoding on the graphics chip, where the driver offers it (VA-API).
        c.args(["--enable-gpu-rasterization", "--ignore-gpu-blocklist", "--enable-zero-copy", "--enable-features=VaapiVideoDecoder,VaapiVideoEncoder,VaapiVideoDecodeLinuxGL"]);
    } else {
        c.arg("--disable-gpu");
    }
    if let Some(u) = url {
        // A web app: the site in a window of its own, with no tabs or address bar.
        if let Some(address) = crate::webapps::app_address(u) {
            c.arg(format!("--app={}", address));
        } else {
            // After "--" an address is never read as an option.
            c.args(["--", u]);
        }
    }
    Err(format!("{}: {}", command, c.exec()))
}

#[cfg(test)]
mod downloads_tests {
    use super::link_downloads;

    #[test]
    fn roots_downloads_leads_to_where_the_browser_saves_and_nothing_is_replaced() {
        let home = std::env::temp_dir().join(format!("desk-dl-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        link_downloads(&home, "/data/downloads");
        assert_eq!(std::fs::read_link(home.join("Downloads")).unwrap().to_str(), Some("/data/downloads"));
        // A second call, or a folder that is already there, is left as it is.
        link_downloads(&home, "/elsewhere");
        assert_eq!(std::fs::read_link(home.join("Downloads")).unwrap().to_str(), Some("/data/downloads"));
        let other = home.join("other");
        std::fs::create_dir_all(other.join("Downloads")).unwrap();
        link_downloads(&other, "/data/downloads");
        assert!(other.join("Downloads").is_dir() && std::fs::read_link(other.join("Downloads")).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod home_tests {
    use super::{inside_home, with_theme, FIRST_CHOOSER};

    #[test]
    fn a_user_sees_their_own_home_and_the_dialogs_keep_their_size() {
        assert_eq!(inside_home(1000, "/home/sari"), "/home/sari");
        assert_eq!(inside_home(1000, "/data/home/moodjair"), "/data/home/moodjair");
        assert_eq!(inside_home(0, "/root"), "/home/user");
        for odd in ["/root", "/home/", "/home/a/b", "/home/..", "/data/home/", "/data/home/a/b", "/data/home/..", ""] {
            assert_eq!(inside_home(1000, odd), "/home/user", "{}", odd);
        }
        assert!(FIRST_CHOOSER.contains("window-size=(720, 480)") && FIRST_CHOOSER.contains("window-position=(0, 0)"));
        let new = with_theme("[org/gtk/settings/file-chooser]\nwindow-size=(720, 480)\n", "Adwaita");
        assert_eq!(new, "[org/gtk/settings/file-chooser]\nwindow-size=(720, 480)\n[org/gnome/desktop/interface]\ngtk-theme='Adwaita'\n");
        // A second start changes the theme only.
        assert_eq!(with_theme(&new, "Adwaita-dark"), new.replace("'Adwaita'", "'Adwaita-dark'"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_takes_the_sizes_the_bridge_opened() {
        let short = to_bridge("3\nplay 512 2048\nrecord 512 2048\n");
        assert_eq!(short.matches("period_size 512 buffer_size 2048").count(), 2);
        // From a bridge that wrote only its card, or nothing readable: what it used to be.
        for old in ["3\n", "", "3\nplay x 2048\n"] {
            assert_eq!(to_bridge(old).matches("period_size 2048 buffer_size 16384").count(), 2);
        }
        let mixed = to_bridge("3\nrecord 1024 4096\n");
        assert!(mixed.contains("dmix\n    ipc_key 1297626704\n    ipc_key_add_uid true\n    slave { pcm \"hw:Loopback,0,0\" rate 48000 channels 2 format S16_LE period_size 2048 buffer_size 16384 }"));
        assert!(mixed.contains("dsnoop\n    ipc_key 1297626705\n    ipc_key_add_uid true\n    slave { pcm \"hw:Loopback,0,0\" rate 48000 channels 2 format S16_LE period_size 1024 buffer_size 4096 }"));
    }
}
