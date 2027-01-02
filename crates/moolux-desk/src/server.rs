//! The compositor: Wayland globals, windows, the panel and the menu.

mod paint;
mod events;
mod sessionctl;
mod panelctl;
mod windows;
mod globals;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wayland_protocols::xdg::shell::server::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_seat, wl_shm, wl_touch,
    wl_shm_pool, wl_surface,
};
use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource};

mod history;
mod kdedeco;
mod leave;
mod menu;
mod motion;
pub mod screencast;
mod osk;
mod cliphist;
mod cursors;
mod dmabuf;
mod desktop;
mod dnd;
mod primary;
mod ime;
mod portal;
mod quick;
mod keyleds;
pub use keyleds::has_keyboard_light;
mod privacy;
mod battery;
mod updatenote;
mod clocktools;
mod record;
mod search;
mod activation;
mod proto;
pub(crate) mod remote;
mod shell;
mod pins;
pub use pins::add_shortcut;
mod touch;
mod switcher;
mod tips;
mod workspace;

use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::input::{self, Event};
use crate::keys::bytes_for;
use crate::light;
use crate::media::Media;
use crate::output::Output;
use crate::panel;
use crate::session::{Choice, Greeter, Session, APPS, SOCKET};
use crate::settings;
use crate::ui;
use menu::MENU_W;

const KEYMAP: &str = include_str!("../assets/us.xkb");
const TITLE_H: i32 = 26;
const PANEL_H: i32 = 40;
/// The panel's words and pictures are placed as in a 34 px bar; this centres them.
const PANEL_PAD: i32 = (PANEL_H - 34) / 2;
const ITEM_H: i32 = 28;
const BUTTON_W: i32 = 48;
const TASK_W: i32 = 170;
const MIN_W: i32 = 360;
const MIN_H: i32 = 200;
/// Shortcuts on the panel, and the icons on the desktop.
/// The last one opens and closes the on-screen keyboard.
const QUICK: [(&str, &str); 5] = [("files", "folder"), ("browser", "browser"), ("term", "term"), ("edit", "edit"), ("osk", "keyboard")];
const ICONS: [(&str, &[&str], &str); 6] = [
    ("Computer", &["files", "/"], "computer"),
    ("Home", &["files"], "home"),
    ("Browser", &["browser"], "browser"),
    ("Terminal", &["term"], "term"),
    ("Trash", &["files", "trash"], "trash"),
    ("Editor", &["edit"], "edit"),
];
/// The right-click menu of the desktop itself.
const POWER_MENU: [&str; 4] = ["Suspend", "Restart", "Shut down", "Cancel"];
const DESKTOP_MENU: [&str; 5] = ["Open Terminal Here", "New Folder", "Change Background...", "Display Settings", "Refresh"];
/// Room on the panel for the battery, when there is one.
const BATTERY_W: i32 = 70;
/// What a click on the panel (or the desktop) has opened over everything.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Popup {
    /// The month shown.
    Calendar(i32, u32),
    /// Level and muted, as last read or set.
    Volume(u32, bool),
    /// What `State::wifi` holds.
    Network,
    /// Where the right click was.
    Desktop(i32, i32),
    /// The menu of a shortcut or of a start menu entry, and where it was asked for.
    Pin(pins::Target, i32, i32),
    /// The notifications kept: `State::history`, from `State::notes_top`.
    Notes,
    /// The clipboard history (Super+V).
    Clips,
    /// What the power button offers.
    Power,
    /// The menu of a window's button: its toplevel, and where it was clicked.
    Task(u32, i32),
    /// Quick settings, with the volume and whether muted.
    Quick(u32, bool),
    /// The search box in the middle of the screen.
    Search,
}
const QUICK_W: i32 = 38;
/// The bell of the notifications, left of the clock.
const BELL_W: i32 = 30;
/// The panel's clock: the time, and under it the date (day/month/year).
const CLOCK_W: i32 = 88;
/// Room at the right end of the panel for the network, the bell and the clock.
const LINK_W: i32 = 66 + CLOCK_W + BELL_W;
const SOUND_W: i32 = 56;
/// The "show the desktop" strip at the end of the classic panel.
const CORNER: i32 = 6;
/// Rows of the panel's popups, tall enough for a finger.
const POP_ROW: i32 = 32;
const NET_W: i32 = 360;
/// Networks shown at once in the network popup; the wheel scrolls the rest.
const NET_ROWS: i32 = 6;
/// The network popup from its top: status lines, the list's heading, the list, two actions.
const NET_HEAD: i32 = 96;
const NET_LIST: i32 = NET_HEAD + POP_ROW;
const NET_ACTIONS: i32 = NET_LIST + NET_ROWS * POP_ROW + 6;
const ICON_W: i32 = 84;
const ICON_H: i32 = 76;
/// The notifications popup: its width, the rows shown at once (the wheel scrolls the rest),
/// and where the list starts below the heading with the do-not-disturb switch.
const NOTE_W: i32 = 440;
const NOTE_ROWS: i32 = 8;
const NOTE_LIST: i32 = POP_ROW + 12;

struct Window {
    toplevel: xdg_toplevel::XdgToplevel,
    xdg: xdg_surface::XdgSurface,
    surface: wl_surface::WlSurface,
    title: String,
    x: i32,
    y: i32,
    minimized: bool,
    /// Where it was before being maximized.
    restore: Option<(i32, i32, i32, i32)>,
    /// Where it was before filling the screen.
    full: Option<(i32, i32, i32, i32)>,
    /// The application asked for one size only.
    fixed: bool,
    /// The workspace it is on.
    desk: usize,
    /// The window it belongs to (a dialog's main window), and the program's own name for
    /// itself: both tell the taskbar its icon when the title does not.
    parent: Option<xdg_toplevel::XdgToplevel>,
    app_id: String,
}

/// A window being resized: by which edges, from where the pointer started, the window's
/// place and size then (x, y, w, h), and the size last asked for.
#[derive(Clone)]
struct Resize {
    surface: wl_surface::WlSurface,
    edges: u8,
    from: (i32, i32),
    start: (i32, i32, i32, i32),
    /// The size wanted now, the size last sent to the window and when: the window is asked
    /// at most once a frame, however fast the pointer moves.
    asked: (i32, i32),
    sent: (i32, i32),
    sent_at: Instant,
}

#[derive(Default)]
struct Pending {
    buffer: Option<Option<wl_buffer::WlBuffer>>,
    frames: Vec<wl_callback::WlCallback>,
    /// Explicit surface damage accumulated before `wl_surface::commit` (Q-120).
    damage: Option<ui::Rect>,
}

/// What a surface currently shows, copied out of the client's buffer at commit.
#[derive(Default)]
pub struct SurfaceData {
    pending: Mutex<Pending>,
    image: Mutex<(i32, i32, Vec<u32>)>,
    /// The picture has an alpha channel (premultiplied ARGB).
    alpha: std::sync::atomic::AtomicBool,
    /// The window geometry inside the buffer: what is the window, without its shadow.
    geometry: Mutex<Option<(i32, i32, i32, i32)>>,
    xdg: Mutex<Option<xdg_surface::XdgSurface>>,
    /// Duplicated DMA-BUF fd + metadata for fullscreen hardware overlay scanout (Q-114).
    scanout: Mutex<Option<(OwnedFd, crate::output::overlay::ScanoutRequest)>>,
}

struct Pool {
    fd: OwnedFd,
    map: Mutex<(*mut u8, usize)>,
}
// SAFETY: the mapping is only touched under the mutex.
unsafe impl Send for Pool {}
unsafe impl Sync for Pool {}

impl Pool {
    fn map(fd: &OwnedFd, size: usize) -> *mut u8 {
        // SAFETY: a read-only shared mapping of the client's file; failure is checked.
        let p = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        if p == libc::MAP_FAILED { std::ptr::null_mut() } else { p.cast() }
    }

    /// The size the client's file really has, so that a lie cannot crash the desktop.
    fn real_size(fd: &OwnedFd) -> usize {
        // SAFETY: fstat fills the struct.
        let mut s: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut s) } == 0 { s.st_size as usize } else { 0 }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        if let Ok(m) = self.map.lock() {
            if !m.0.is_null() {
                // SAFETY: the mapping made above.
                unsafe { libc::munmap(m.0.cast(), m.1) };
            }
        }
    }
}

struct BufferData {
    pool: Arc<Pool>,
    offset: i32,
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
}

struct State {
    screen: (i32, i32),
    windows: Vec<Window>,
    pointers: Vec<wl_pointer::WlPointer>,
    touches: Vec<wl_touch::WlTouch>,
    /// The window a finger is on, when its program takes touches itself: the surface and
    /// where on the screen it starts.
    finger_on: Option<(wl_surface::WlSurface, i32, i32)>,
    keyboards: Vec<wl_keyboard::WlKeyboard>,
    pointer: (i32, i32),
    /// The surface under the pointer that was sent `enter`.
    inside: Option<wl_surface::WlSurface>,
    focus: Option<wl_surface::WlSurface>,
    drag: Option<(wl_surface::WlSurface, i32, i32)>,
    resize: Option<Resize>,
    /// A resize just ended: the application may still be catching up with the last size,
    /// and a window resized from the left or top has to follow it.
    settle: Option<(Resize, Instant)>,
    /// The last press or move came from a touch screen: wider edges, and gestures.
    touch: bool,
    /// A finger down on contents or the desktop, until it is known what it means.
    press: Option<touch::Press>,
    /// A maximized window taken by the title with a finger: it is given its old size back
    /// only once the finger really moves (else a double tap would restore it twice).
    tear: Option<(i32, i32)>,
    /// A button went down in a window's contents: it keeps the pointer until released.
    held: bool,
    menu: bool,
    /// What the open menu lists and where in it the user is.
    start_menu: menu::Menu,
    dirty: bool,
    /// Explicit damage rect accumulated from Wayland surface commits this tick (Q-120).
    commit_damage: Option<ui::Rect>,
    /// Set when a commit cannot be represented as a single sub-rect (first frame, resize, etc.).
    commit_full: bool,
    /// True when the DRM output exposes a hardware overlay plane (Q-114).
    has_overlay: bool,
    mods: u32,
    locked: u32,
    serial: u32,
    started: Instant,
    children: Vec<Child>,
    pins: pins::Pins,
    /// To ask who is at the other end of a window.
    display: DisplayHandle,
    next_place: i32,
    last_title: Option<Instant>,
    clock: String,
    quit: bool,
    /// Whether this desktop was started at boot: logging out goes to the login screen.
    boot: bool,
    session: Option<Session>,
    greeter: Greeter,
    notes: Vec<(String, Instant)>,
    /// Where the next release of a dragged window would snap it: 0 left, 1 top, 2 right.
    snap: Option<u8>,
    clicked_icon: Option<(usize, Instant)>,
    /// What is in `~/Desktop`: names, and whether each is a folder.
    desktop_files: Vec<(String, bool)>,
    /// Drops on the desktop still being copied, with what was dragged.
    drop_jobs: Vec<(Child, wayland_server::protocol::wl_data_source::WlDataSource)>,
    media: Media,
    /// What the panel says about the network, and the WiFi signal when known.
    link: panel::Link,
    signal: Option<i32>,
    /// The network popup's contents and its background `wifi` commands.
    wifi: panel::WifiView,
    backdrop: crate::wallpaper::Backdrop,
    /// `layout=modern` in the settings.
    modern: bool,
    /// The left button is down, for the pressed look of what it is on.
    left_down: bool,
    /// The pointer is on the cursor plane of the screen, not in the picture.
    hw_cursor: bool,
    /// What the pointer rests on in the panel or the dock.
    tip: Option<tips::Tip>,
    /// The quiet spell for which the screen was already asked to lock.
    lock_asked: Option<Instant>,
    /// What a fine wheel turned that does not yet make a notch.
    wheel_rest: i32,
    /// Applications wait to hear that a frame was shown; when they were last told.
    /// What the screen shows as a whole, and the picture fading away after it changed.
    scene: u64,
    fade: Option<(Vec<u32>, Instant)>,
    motion: motion::Motions,
    /// A program asked for and not on screen yet: its name, since when, and how many
    /// windows there were.
    starting: Option<(String, Instant, usize)>,
    /// Keep Awake, switched on by hand.
    awake: bool,
    /// The lid was closed, and when to go to sleep.
    lid_closed: bool,
    sleep_at: Option<Instant>,
    frames_due: bool,
    framed: Instant,
    /// The volume or brightness shown for a moment.
    osd: Option<(Osd, Instant)>,
    leaving: leave::Leaving,
    /// When the caret of the open menu's search field last changed.
    blink: Instant,
    /// A finger or button is dragging the volume slider; when the level was last sent.
    sliding: bool,
    /// When the start menu opened, while it fades in (none with `animations=off`).
    menu_since: Option<Instant>,
    /// Which kind of popup is open, and since when: a new one fades in like the menu.
    popup_kind: Option<std::mem::Discriminant<Popup>>,
    popup_since: Option<Instant>,
    /// The slots of the fingers beside the first that a program was told about.
    extra_fingers: Vec<u32>,
    /// The window that was last told it is the active one (`activated`), so that toolkits
    /// draw it as focused and the others as in the background.
    activated: Option<wl_surface::WlSurface>,
    slid: Instant,
    /// The screen is locked: the greeter is shown over a session that goes on.
    screen_locked: bool,
    last_input: Instant,
    /// Picking the part of the screen to save: where the button went down.
    selecting: Option<Option<(i32, i32)>>,
    /// The screen recording going on.
    recording: Option<record::Recording>,
    /// Save this part of the next picture drawn.
    shot: Option<ui::Rect>,
    /// Subsurfaces, popups, cursors and the clipboard of outside applications.
    ext: proto::Extra,
    popup: Option<Popup>,
    /// Typed into the open menu to find an entry.
    search: String,
    battery: Option<(u32, bool)>,
    /// Every notification of the session, for the bell's popup, and the first row it shows.
    history: history::History,
    notes_top: usize,
    /// The screen's backlight, when it has one, and a brightness set by the keys that is
    /// still to be saved (once they rest, so that holding a key does not write each step).
    backlight: Option<light::Backlight>,
    brightness_save: Option<(u32, Instant)>,
    /// The night light's filter while it is on, applied when the frame goes to the screen.
    warm: Option<light::Warm>,
    /// The on-screen keyboard.
    osk: osk::Osk,
    /// A Bluetooth adapter, and whether it is on.
    bluetooth: Option<bool>,
    /// A remote viewer is connected (the indicator is shown); the indicator was clicked;
    /// the keys (by keysym) and buttons the viewer holds down.
    remote_on: bool,
    remote_kick: bool,
    remote_keys: std::collections::HashMap<u32, u32>,
    remote_buttons: Vec<u32>,
}

struct Quiet;
impl ClientData for Quiet {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, reason: DisconnectReason) {
        // A program closing is ordinary; one thrown out for breaking the protocol is not.
        if let DisconnectReason::ProtocolError(error) = reason {
            eprintln!("desk: a program was disconnected: {:?}", error);
        }
    }
}

impl State {
    fn time(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    fn serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    fn size_of(surface: &wl_surface::WlSurface) -> (i32, i32) {
        Self::visible_size(surface)
    }

    /// The status area at the right end of the panel.
    fn right_w(&self) -> i32 {
        self.link_w() + SOUND_W + if self.battery.is_some() { BATTERY_W } else { 0 } + if self.bluetooth.is_some() { panel::BT_W } else { 0 }
    }

    /// What changes of make the whole look different at once: a menu or popup coming or
    /// going, the login screen. Windows and workspaces move by themselves (`motion`).
    fn scene_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.menu, self.popup.map(|p| std::mem::discriminant(&p))).hash(&mut h);
        (self.greeting(), self.screen_locked).hash(&mut h);
        h.finish()
    }

    /// The note that a program is on its way, at the foot of the screen.
    fn draw_starting(&self, c: &mut Canvas) {
        let Some((name, since, _)) = &self.starting else { return };
        let dots = ".".repeat(1 + (since.elapsed().as_millis() / 350 % 3) as usize);
        let text = format!("Starting {}", name);
        let w = crate::canvas::text_width(&text) + 40;
        let y = if self.is_modern() { self.dock().0.y - 40 } else { self.bar_top() - 40 };
        let x = (self.screen.0 - w) / 2;
        c.shadow(x, y, w, 30, 8);
        c.round(x, y, w, 30, 15, 0x2f2f2f);
        c.text(x + 16, y + 7, &text, 0xdadada);
        c.text(x + w - 22, y + 7, &dots, ui::ACCENT);
    }

    /// The screen changed size: keep windows and pointer on it.
    fn resized(&mut self, screen: (i32, i32)) {
        self.screen = screen;
        self.pointer = (self.pointer.0.min(screen.0 - 1), self.pointer.1.min(screen.1 - 1));
        let (min_y, floor) = (self.min_y(), self.floor());
        for i in 0..self.windows.len() {
            self.set_fullscreen(i, false);
            let w = &mut self.windows[i];
            (w.x, w.y) = (w.x.clamp(0, (screen.0 - 80).max(0)), w.y.clamp(min_y, (floor - 40).max(min_y)));
            if w.restore.take().is_some() {
                self.ask_size(i, MIN_W.max(screen.0 * 2 / 3), MIN_H.max(screen.1 / 2));
            }
        }
        self.dirty = true;
    }

    /// A message from an application of the session.
    fn request(&mut self, message: &str) {
        let parts: Vec<&str> = message.split('\0').collect();
        match parts.split_first() {
            Some((&"open", args)) if args.first().is_some_and(|a| APPS.contains(a)) => {
                // Installing is for administrators, not for any program that asks.
                if args[0] != "browser" || !args.get(1).is_some_and(|a| *a == "install" || *a == "setup") {
                    self.launch(args);
                }
            }
            Some((&"shot", [])) => {
                self.shot = Some(ui::Rect { x: 0, y: 0, w: self.screen.0, h: self.screen.1 });
                self.dirty = true;
            }
            Some((&"power", ["suspend"])) => self.suspend(),
            Some((&"power", ["restart"])) => self.choose(Choice::Restart),
            Some((&"power", ["off"])) => self.choose(Choice::ShutDown),
            Some((&"eject", [device])) => {
                let said = self.media.eject(device);
                self.notify(said);
            }
            Some((&"mount", [device])) => {
                if let Some((uid, gid)) = self.session.as_ref().map(|s| (s.user.uid, s.user.gid)) {
                    let said = self.media.remount(device, uid, gid);
                    self.notify(said);
                }
            }
            Some((&"notify", [text])) => self.notify(text.chars().take(80).collect()),
            // From Settings: its brightness slider, and "the night light settings changed".
            Some((&"brightness", [value])) => {
                if let Ok(percent) = value.trim().parse() {
                    self.set_brightness(percent, false);
                }
            }
            Some((&"sound-device", [kind @ ("output" | "input"), which])) if *which == "auto" || which.parse::<u8>().is_ok() => {
                if let Ok(child) = Command::new("/bin/sound").args([kind, which]).stderr(std::process::Stdio::null()).spawn() {
                    self.children.push(child);
                }
            }
            Some((&"light", [])) => self.read_night_light(),
            _ => {}
        }
    }

    /// A finger held still long enough: a right click where it is.
    fn tick(&mut self) {
        if self.menu && self.blink.elapsed() >= ui::BLINK {
            ui::caret_toggle();
            (self.blink, self.dirty) = (Instant::now(), true);
        }
        if let Some((percent, at)) = self.brightness_save {
            if at.elapsed().as_millis() >= 800 {
                self.brightness_save = None;
                self.launch(&["set-setting", "brightness", &percent.to_string()]);
            }
        }
        if let Some(p) = self.press.as_mut().filter(|p| p.gesture == touch::Gesture::Pending) {
            if p.when.elapsed().as_millis() >= touch::LONG_MS {
                p.gesture = touch::Gesture::Long;
                let at = p.at;
                self.click_at(at, 0x111);
            }
        }
        self.send_resize(false);
        self.follow_resize();
        self.osk_tick();
        self.desk_tick();
        self.clip_tick();
        self.portal_tick();
        self.update_tick();
        self.privacy_tick();
        self.cast_tick();
        self.clock_tools_tick();
    }

    /// How long the main loop may sleep: less while a finger may become a long press.
    fn wait_ms(&self) -> i32 {
        let wait = match &self.press {
            Some(p) if p.gesture == touch::Gesture::Pending => (touch::LONG_MS.saturating_sub(p.when.elapsed().as_millis()) as i32).clamp(1, 1000),
            _ => 1000,
        };
        let wait = if self.menu { wait.min(ui::BLINK.as_millis() as i32) } else { wait };
        let wait = self.tip_wait().map_or(wait, |t| t.min(wait));
        let wait = if self.leave_waits() { wait.min(100) } else { wait };
        let wait = if self.fade.is_some() || self.motion.active() { wait.min(16) } else if self.starting.is_some() { wait.min(120) } else { wait };
        let wait = if self.recording.is_some() { wait.min(100) } else { wait };
        let wait = self.resize_wait().map_or(wait, |t| t.min(wait));
        let wait = self.cast_wait().map_or(wait, |t| t.min(wait));
        let wait = if self.menu_fading() || self.popup_fading() { wait.min(16) } else { wait };
        let wait = if self.frames_due { wait.min(FRAME.saturating_sub(self.framed.elapsed()).as_millis() as i32 + 1) } else { wait };
        let wait = match self.osd {
            Some((_, since)) => wait.min(OSD_TIME.saturating_sub(since.elapsed()).as_millis() as i32 + 10),
            None => wait,
        };
        self.osk_wait().map_or(wait, |k| k.min(wait)).min(self.desk_wait_ms())
    }

    /// The pointer moved: the picture is drawn again only when something in it follows.
    fn moved(&mut self, from_alone: bool, was_dirty: bool) {
        self.dock_peek();
        if self.ext.quick.overview {
            self.dirty = true;
        }
        self.pointer_moved();
        if self.hw_cursor && from_alone && !was_dirty && self.pointer_alone() {
            self.dirty = false;
        }
    }

}

/// How long after the lock, or after the time to lock when nothing locks, the screen goes
/// dark.
const BLANK_AFTER: u64 = 120;
/// Idle dim delay (seconds) and target brightness percent on battery only (Q-88).
const IDLE_DIM_AFTER: u64 = 90;
const IDLE_DIM_PERCENT: u32 = 30;

fn idle_dim_due(idle: u64, on_battery: bool, locked: bool) -> bool {
    on_battery && !locked && idle >= IDLE_DIM_AFTER
}

/// Whether the monitor should be dark: `idle` seconds without input, `lock_after` minutes
/// the configured time to lock (0: never).
fn blank_due(locked: bool, idle: u64, lock_after: Option<u64>) -> bool {
    match lock_after {
        _ if locked => idle >= BLANK_AFTER,
        Some(minutes) if minutes > 0 => idle >= minutes * 60 + BLANK_AFTER,
        _ => false,
    }
}

/// How long one picture takes to fade into the next.
const FADE: std::time::Duration = std::time::Duration::from_millis(130);

/// The least time between two rounds of frame callbacks: 60 a second.
const FRAME: std::time::Duration = std::time::Duration::from_millis(16);

/// Whether a window with its title bar at `at` and contents of `size` hides all of a
/// screen `width` wide between the lines `top` and `bottom`.
fn covers((x, y): (i32, i32), (w, h): (i32, i32), (width, top, bottom): (i32, i32, i32)) -> bool {
    x <= 0 && y <= top && x + w >= width && y + TITLE_H + h >= bottom
}

/// How long the volume or brightness pill stays.
const OSD_TIME: std::time::Duration = std::time::Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Osd {
    Volume(u32, bool),
    Brightness(u32),
    Caps(bool),
    Num(bool),
    Mic(bool),
    Keyboard(u32),
}

/// What the volume keys (mute 113, quieter 114, louder 115) make of a level. Turning it
/// up or down ends a mute.
fn volume_step((level, muted): (u32, bool), code: u32) -> (u32, bool) {
    match code {
        113 => (level, !muted),
        114 => (level.saturating_sub(5), false),
        _ => ((level + 5).min(100), false),
    }
}

/// The pill's name, how full its bar is, and what it says at the end.
fn osd_text(osd: Osd) -> (&'static str, u32, String) {
    match osd {
        Osd::Volume(_, true) => ("Volume", 0, "Muted".into()),
        Osd::Volume(level, false) => ("Volume", level, format!("{}%", level)),
        Osd::Brightness(level) => ("Brightness", level, format!("{}%", level)),
        Osd::Caps(on) => ("Caps Lock", if on { 100 } else { 0 }, if on { "On" } else { "Off" }.into()),
        Osd::Num(on) => ("Num Lock", if on { 100 } else { 0 }, if on { "On" } else { "Off" }.into()),
        Osd::Mic(muted) => ("Microphone", if muted { 0 } else { 100 }, if muted { "Muted" } else { "On" }.into()),
        Osd::Keyboard(level) => ("Keyboard light", level, format!("{}%", level)),
    }
}

/// The whole notches reached by `v120` more 120ths, keeping what is left over. Turning
/// back drops the leftover, so that the first notch back is a full one.
fn notches(rest: &mut i32, v120: i32) -> i32 {
    if (*rest > 0) != (v120 > 0) {
        *rest = 0;
    }
    *rest += v120;
    let steps = *rest / 120;
    *rest %= 120;
    steps
}

/// Lay a colour over part of the picture, `alpha` of 256.
fn tint(c: &mut Canvas, r: ui::Rect, colour: u32, alpha: u32) {
    let (w, h) = (c.w, c.h);
    let (x0, x1) = (r.x.clamp(0, w), (r.x + r.w).clamp(0, w));
    for y in r.y.clamp(0, h)..(r.y + r.h).clamp(0, h) {
        let edge = y == r.y || y == r.y + r.h - 1;
        for x in x0..x1 {
            let at = (y * w + x) as usize;
            let rim = edge || x == r.x || x == r.x + r.w - 1;
            c.px[at] = crate::canvas::mix(c.px[at], colour, if rim { 220 } else { alpha });
        }
    }
}

/// ARGB from the same picture drawn on black and on white: what differs between the two is
/// what shows through, and the one on black is the colour already scaled by the cover.
fn see_through(black: &[u32], white: &[u32]) -> Vec<u32> {
    black
        .iter()
        .zip(white)
        .map(|(&b, &w)| {
            let through = ((w >> 16) & 0xff).saturating_sub((b >> 16) & 0xff);
            ((255 - through) << 24) | (b & 0x00ff_ffff)
        })
        .collect()
}

/// The bell of the notifications, 16 by 18 from (x, y): crossed out for do not disturb, a
/// dot when something came that was not looked at yet.
fn draw_bell(c: &mut Canvas, x: i32, y: i32, quiet: bool, unread: bool) {
    let colour = if quiet { 0x8a8a8a } else { 0xdadada };
    // The dome, widening to the rim, then the rim and the clapper.
    c.circle(x + 8, y + 6, 5, colour);
    c.fill(x + 3, y + 6, 11, 6, colour);
    c.fill(x + 1, y + 12, 15, 2, colour);
    c.fill(x + 6, y + 15, 5, 2, colour);
    if quiet {
        for k in 0..18 {
            c.fill(x + k, y + k, 2, 1, 0x2f2f2f);
            c.fill(x + k - 1, y + k, 1, 1, colour);
        }
    }
    if unread {
        c.circle(x + 15, y + 2, 4, 0x2f2f2f);
        c.circle(x + 15, y + 2, 3, ui::WARN);
    }
}

/// The mute button of the volume popup `r`.
fn mute_rect(r: ui::Rect) -> ui::Rect {
    ui::Rect { x: r.x + 16, y: r.y + 92, w: 110, h: POP_ROW }
}

fn frame(p: &wl_pointer::WlPointer) {
    if p.version() >= 5 {
        p.frame();
    }
}

/// The time of day as `date` prints it, so that the zone chosen with `timezone` applies.
fn clock() -> String {
    Command::new("/bin/date")
        .arg("+%H:%M")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

thread_local! {
    /// Settings files as last read: path -> (modified, length, text). The desktop asks for
    /// a dozen settings every few seconds; a file is read again only when it changed.
    static CONF_CACHE: std::cell::RefCell<std::collections::HashMap<String, (Option<std::time::SystemTime>, u64, Option<String>)>> = Default::default();
    /// Counts the times a file was found changed, so that the loop can tell.
    static CONF_CHANGES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times a settings file has been found different from before (the first read
/// of each counts too).
fn conf_changes() -> u64 {
    CONF_CHANGES.with(|c| c.get())
}

/// The text of a settings file: only an ordinary small file (reading a pipe would stall the
/// whole desktop), read again only when its time or length changed.
fn conf_text(path: &str) -> Option<String> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() < 4096);
    let stamp = meta.as_ref().map(|m| (m.modified().ok(), m.len()));
    CONF_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((time, len, text)) = cache.get(path) {
            if stamp == Some((*time, *len)) || (stamp.is_none() && text.is_none()) {
                return text.clone();
            }
        }
        let text = stamp.and_then(|_| std::fs::read_to_string(path).ok());
        let (time, len) = stamp.unwrap_or((None, 0));
        cache.insert(path.to_string(), (time, len, text.clone()));
        CONF_CHANGES.with(|c| c.set(c.get() + 1));
        text
    })
}

/// A `key=value` line of the user's own settings, else of those for everybody.
fn setting(home: Option<&str>, key: &str) -> Option<String> {
    let find = |text: String| text.lines().find_map(|l| l.strip_prefix(key).map(String::from));
    home.and_then(|h| conf_text(&format!("{}/.desk.conf", h))).and_then(find).or_else(|| conf_text(settings::CONFIG).and_then(find))
}

/// The time spent suspended since boot: the clock that counts sleep less the one that
/// does not.
fn time_asleep() -> Duration {
    let read = |clock| {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: the kernel fills the structure.
        unsafe { libc::clock_gettime(clock, &mut t) };
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    read(libc::CLOCK_BOOTTIME).saturating_sub(read(libc::CLOCK_MONOTONIC))
}

/// The touchpad choices of Settings.
fn read_pads(home: Option<&str>, pads: &mut input::Pads) {
    let value = |key| setting(home, key).unwrap_or_default();
    pads.tap = value("tap=") != "off";
    pads.natural = value("natural=") == "on";
    pads.typing = value("typing=") != "off";
    input::set_flat(value("pointer_accel=") == "off");
    pads.speed = value("pointer_speed=").trim().parse().map_or(100, |v: i32| v.clamp(20, 400));
}

macro_rules! global {
    ($interface:ty) => {
        impl GlobalDispatch<$interface, ()> for State {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<$interface>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(new, ());
            }
        }
    };
}
global!(wl_compositor::WlCompositor);
global!(xdg_wm_base::XdgWmBase);

/// The title Xwayland gives the one window it shows ("Xwayland on :10") says nothing: the
/// script that starts it names the program in MOOLUX_TITLE, and that is the title.
fn x11_title(title: String, environ: &[u8]) -> String {
    if !title.starts_with("Xwayland on ") {
        return title;
    }
    environ.split(|&b| b == 0).find_map(|v| v.strip_prefix(b"MOOLUX_TITLE=")).map(|t| String::from_utf8_lossy(t).into_owned()).filter(|t| !t.is_empty()).unwrap_or_else(|| "X11 program".into())
}

pub fn run(autostart: &[String], boot: bool) -> Result<(), String> {
    let mut output = Output::open()?;
    let mut devices = Vec::new();
    input::scan(&mut devices);
    let mut pads = input::Pads::default();
    // Where the last touch or tablet put the pointer, as fractions of the panel.
    let mut touched = (0.0, 0.0);
    // How long the machine has slept in all, to notice that it just woke.
    let mut slept = time_asleep();
    let mut lights = (u32::MAX, 0);
    if devices.is_empty() {
        return Err("no keyboard or mouse in /dev/input (modprobe evdev)".into());
    }
    // SAFETY: plain getter.
    if unsafe { libc::getuid() } != 0 {
        return Err("the desktop has to be started by root (it then runs your programs as you)".into());
    }
    std::fs::create_dir_all("/run/desk").map_err(|e| e.to_string())?;
    // Everybody may pass through; the socket itself belongs to whoever is logged in.
    let _ = std::fs::set_permissions("/run/desk", std::os::unix::fs::PermissionsExt::from_mode(0o755));
    let _ = std::fs::remove_file(SOCKET);
    let listener = UnixListener::bind(SOCKET).map_err(|e| format!("{}: {}", SOCKET, e))?;
    let _ = std::fs::set_permissions(SOCKET, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let mut display: Display<State> = Display::new().map_err(|e| e.to_string())?;
    let mut dh = display.handle();
    dh.create_global::<State, wl_compositor::WlCompositor, _>(4, ());
    dh.create_global::<State, wl_shm::WlShm, _>(1, ());
    dh.create_global::<State, wl_output::WlOutput, _>(2, ());
    dh.create_global::<State, wl_seat::WlSeat, _>(8, ());
    dh.create_global::<State, xdg_wm_base::XdgWmBase, _>(3, ());
    proto::globals(&dh);
    dmabuf::globals(&dh);
    osk::globals(&dh);
    ime::globals(&dh);

    let mut screen = (output.width, output.height);
    let mut state = State {
        screen,
        windows: Vec::new(),
        pointers: Vec::new(),
        touches: Vec::new(),
        finger_on: None,
        keyboards: Vec::new(),
        pointer: (screen.0 / 2, screen.1 / 2),
        inside: None,
        focus: None,
        drag: None,
        resize: None,
        settle: None,
        touch: false,
        press: None,
        tear: None,
        held: false,
        menu: false,
        start_menu: menu::Menu::default(),
        dirty: true,
        commit_damage: None,
        commit_full: true,
        has_overlay: output.overlay().is_some(),
        mods: 0,
        // Num Lock on, as on the text console.
        locked: 16,
        serial: 0,
        started: Instant::now(),
        children: Vec::new(),
        pins: Default::default(),
        display: dh.clone(),
        next_place: 0,
        last_title: None,
        clock: String::new(),
        quit: false,
        boot,
        session: None,
        greeter: Greeter::new(),
        notes: Vec::new(),
        snap: None,
        clicked_icon: None,
        desktop_files: Vec::new(),
        drop_jobs: Vec::new(),
        media: Media::default(),
        link: panel::Link::Offline,
        signal: None,
        wifi: panel::WifiView::default(),
        backdrop: Default::default(),
        modern: false,
        left_down: false,
        hw_cursor: false,
        tip: None,
        lock_asked: None,
        wheel_rest: 0,
        scene: 0,
        fade: None,
        motion: motion::Motions::default(),
        starting: None,
        awake: false,
        lid_closed: false,
        sleep_at: None,
        frames_due: false,
        framed: Instant::now(),
        osd: None,
        leaving: Default::default(),
        blink: Instant::now(),
        sliding: false,
        menu_since: None,
        popup_kind: None,
        popup_since: None,
        extra_fingers: Vec::new(),
        activated: None,
        slid: Instant::now(),
        screen_locked: false,
        last_input: Instant::now(),
        selecting: None,
        shot: None,
        recording: None,
        ext: proto::Extra::default(),
        popup: None,
        search: String::new(),
        battery: panel::battery(),
        history: history::History::default(),
        notes_top: 0,
        backlight: light::Backlight::find(std::path::Path::new(light::BACKLIGHTS)),
        brightness_save: None,
        warm: None,
        osk: osk::Osk::default(),
        bluetooth: panel::bluetooth(),
        remote_on: false,
        remote_kick: false,
        remote_keys: Default::default(),
        remote_buttons: Vec::new(),
    };
    // Typed at the console, it is the console's root. At boot, ask who is there, unless
    // there is only an open root account.
    let alone = moolux_users::root_is_open() && moolux_users::accounts().len() == 1;
    if !boot || alone {
        if let Some(root) = moolux_users::lookup("root") {
            state.log_in(root);
        }
    }
    for command in autostart {
        state.launch(&["term", command]);
    }
    let mut back = vec![0u32; (screen.0 * screen.1) as usize];
    let mut lock_after: Option<u64> = Some(10);
    // For Settings to list.
    let _ = std::fs::write("/run/desk/modes", output.sizes().join("\n"));
    let mut media_looked = Instant::now();
    let mut asked = Instant::now();
    let mut zone_seen = None;
    let mut scanned = Instant::now();
    let mut warnings = crate::warnings::Warnings::default();
    state.clock = clock();
    state.read_night_light();
    (state.link, state.signal) = panel::link();
    let mut events = Vec::new();
    let mut remote = remote::Remote::new();
    let mut fds: Vec<libc::pollfd> = Vec::new();
    let mut gone: Vec<usize> = Vec::new();
    let mut pending_damage: Option<ui::Rect> = None;
    let mut pending_full = true;
    while !state.quit {
        fds.clear();
        fds.extend([
            listener.as_raw_fd(),
            display.backend().poll_fd().as_raw_fd(),
            state.session.as_ref().map_or(-1, |s| s.requests.as_raw_fd()),
            output.flip_fd().unwrap_or(-1),
        ]
            .into_iter()
            .chain(devices.iter().map(|d| d.file.as_raw_fd()))
            .map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
        // The remote screen's sockets go last: the indexes above stay as they are.
        fds.extend(remote.fds());
        let wait = output.flip_wait_ms().map_or(state.wait_ms(), |f| state.wait_ms().min(f));
        // SAFETY: a valid array of pollfd of the given length.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait) };
        if fds[3].revents & libc::POLLIN != 0 {
            output.finish_flip();
        }
        while let Ok((stream, _)) = listener.accept() {
            let _ = dh.insert_client(stream, Arc::new(Quiet));
        }
        for d in &mut devices {
            d.read(&mut pads, &mut events);
        }
        input::turn(&mut events, output.turn, &mut touched);
        // An unplugged device would otherwise keep waking the loop.
        gone.clear();
        gone.extend((0..devices.len()).filter(|&i| fds[i + 4].revents & (libc::POLLHUP | libc::POLLERR) != 0));
        for &i in gone.iter().rev() {
            devices.remove(i);
        }
        if scanned.elapsed().as_secs() >= 2 {
            scanned = Instant::now();
            input::scan(&mut devices);
            read_pads(state.session.as_ref().map(|s| s.user.home.as_str()), &mut pads);
            state.scan_desktop();
        }
        // Input wakes a dark screen. On the open desktop what woke it does nothing else, as
        // one cannot see what it would hit; at the lock it may be the password's start.
        let woke = !events.is_empty() && !output.is_on();
        if woke {
            state.last_input = Instant::now();
            output.set_power(true);
            state.dirty = true;
        }
        input::coalesce(&mut events);
        for e in events.drain(..) {
            state.last_input = Instant::now();
            // Releases still go through, so that no key is left looking held.
            let release = matches!(e, Event::Key { down: false, .. } | Event::Button { down: false, .. } | Event::Lid { .. });
            if !woke || state.greeting() || release {
                state.input(e);
            }
        }
        // The remote screen: what a viewer did, as if done here. No clipboard is shared
        // while the login screen or the lock is up.
        if std::mem::take(&mut state.remote_kick) {
            remote.disconnect();
        }
        let ctx = remote::Ctx {
            screen: (screen.0 as usize, screen.1 as usize),
            clip: if state.greeting() { None } else { state.clip_path().map(|(p, ..)| p.into()) },
        };
        for action in remote.pump(&ctx) {
            state.remote_do(action);
        }
        if state.remote_on != remote.connected() {
            state.remote_on = remote.connected();
            state.dirty = true;
        }
        // Keyboard lights follow the locks (also on keyboards plugged in later).
        if lights != (state.locked, devices.len()) {
            lights = (state.locked, devices.len());
            for d in &mut devices {
                d.show_locks(state.locked);
            }
        }
        // While something asks to stay awake, the quiet time does not build up. A screen
        // locked by hand still goes dark.
        if !state.screen_locked && state.kept_awake() {
            state.last_input = Instant::now();
        }
        if let (Some(minutes), false) = (lock_after, state.screen_locked) {
            // Once per quiet spell: without a password there is nothing to lock.
            if minutes > 0 && state.session.is_some() && state.lock_asked != Some(state.last_input) && state.last_input.elapsed().as_secs() >= minutes * 60 {
                state.lock_asked = Some(state.last_input);
                state.lock_screen();
            }
        }
        // A closed lid sleeps, unless another monitor is in use.
        if std::mem::take(&mut state.lid_closed) && !output.has_mirrors() {
            state.suspend();
        }
        if state.sleep_at.is_some_and(|t| Instant::now() >= t) {
            state.sleep_at = None;
            // In the background: the write returns only when the machine wakes.
            if let Err(e) = std::process::Command::new("/bin/moolux").arg("suspend").spawn() {
                state.notify(format!("Cannot suspend: {}", e));
            }
        }
        if time_asleep() > slept + Duration::from_secs(1) {
            slept = time_asleep();
            // The screen may have lost its mode while asleep.
            output.set_power(false);
            output.set_power(true);
            (state.last_input, state.dirty) = (Instant::now(), true);
        }
        if output.is_on() && blank_due(state.screen_locked, state.last_input.elapsed().as_secs(), lock_after) {
            output.set_power(false);
        }
        let mut message = [0u8; 4096];
        let mut requests = Vec::new();
        if let Some(session) = &state.session {
            while let Ok(n) = session.requests.recv(&mut message) {
                requests.push(String::from_utf8_lossy(&message[..n]).into_owned());
            }
        }
        for r in requests {
            state.request(&r);
        }
        if media_looked.elapsed().as_secs() >= 2 {
            media_looked = Instant::now();
            if let Some((uid, gid)) = state.session.as_ref().map(|s| (s.user.uid, s.user.gid)) {
                for news in state.media.scan(uid, gid) {
                    state.notify(news);
                }
            }
        }
        if state.notes.iter().any(|(_, t)| t.elapsed().as_secs() >= 4) {
            state.notes.retain(|(_, t)| t.elapsed().as_secs() < 4);
            state.dirty = true;
        }
        if state.osd.is_some_and(|(_, t)| t.elapsed() >= OSD_TIME) {
            (state.osd, state.dirty) = (None, true);
        }
        let pre_dirty = state.dirty;
        state.dirty = false;
        state.commit_damage = None;
        state.commit_full = false;
        display.dispatch_clients(&mut state).map_err(|e| e.to_string())?;
        state.tick();
        state.pointers.retain(|p| p.is_alive());
        state.touches.retain(|t| t.is_alive());
        state.keyboards.retain(|k| k.is_alive());
        state.children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        state.finish_drops();
        state.leave_tick();
        // The network popup's scan ends on its own time; the loop wakes at least each second.
        if state.backdrop.take_fresh() {
            state.read_night_light();
        }
        if state.backdrop.poll() {
            state.dirty = true;
        }
        if state.wifi.poll() {
            state.dirty = true;
        }
        if asked.elapsed().as_secs() >= 5 {
            asked = Instant::now();
            panel::follow_zone(&mut zone_seen);
            let now = clock();
            // The panel is drawn again only when something it shows (or a setting) changed.
            let before = (state.clock.clone(), state.link, state.signal, state.battery, state.bluetooth, conf_changes());
            state.clock = now;
            (state.link, state.signal) = panel::link();
            if state.popup == Some(Popup::Network) {
                state.wifi.look();
            }
            state.battery = panel::battery();
            state.bluetooth = panel::bluetooth();
            {
                let home = state.session.as_ref().map(|s| s.user.home.clone());
                state.battery_tick(&|key| setting(home.as_deref(), key).unwrap_or_default());
            }
            for note in warnings.news(state.session.is_some() && !state.screen_locked, matches!(state.link, panel::Link::Wifi | panel::Link::Wired)) {
                state.notify(note);
                state.dirty = true;
            }
            let home = state.session.as_ref().map(|s| s.user.home.clone());
            let value = |key| setting(home.as_deref(), key).unwrap_or_default();
            crate::keys::set_layout(&value("keyboard="));
            state.set_layout(&value("layout="));
            state.ext.quick.hide = quick::DockHide::parse(&value("dock_hide="));
            // Older settings say 1 or 2 for the scale.
            let scale: u32 = value("scale=").trim().parse().map_or(100, |v| if v <= 4 { v * 100 } else { v });
            let resized = output.configure(&value("mode="), scale, value("rotate=").trim().parse().unwrap_or(0));
            if output.watch_mirrors() {
                state.dirty = true;
            }
            if resized {
                screen = (output.width, output.height);
                back = vec![0; (screen.0 * screen.1) as usize];
                state.resized(screen);
            }
            lock_after = setting(state.session.as_ref().map(|s| s.user.home.as_str()), "lock=").and_then(|v| v.parse().ok()).or(Some(10));
            // Also turns the evening schedule on and off as the clock passes its hours.
            state.read_night_light();
            let after = (state.clock.clone(), state.link, state.signal, state.battery, state.bluetooth, conf_changes());
            if before != after || resized {
                state.dirty = true;
            }
        }
        state.tip_tick();
        // The pointer goes on the cursor plane unless someone watches from afar, who would
        // not see it there.
        // The cursor plane is not in the picture: a recording has the pointer drawn into it.
        let side = output.pointer_side().filter(|_| !remote.connected() && state.recording.is_none() && !state.ext.cast.active());
        let image = side.and_then(|side| state.pointer_image(side));
        let hw = match image {
            Some((image, hot)) => output.pointer(image, hot, (state.pointer.0 - hot.0, state.pointer.1 - hot.1), state.warm),
            None => {
                output.hide_pointer();
                false
            }
        };
        if hw != state.hw_cursor {
            (state.hw_cursor, state.dirty) = (hw, true);
            eprintln!("desk: the pointer is drawn {}", if hw { "by the display controller" } else { "into the picture" });
        }
        if state.starting.as_ref().is_some_and(|(_, since, windows)| state.windows.len() > *windows || since.elapsed().as_secs() >= 20) {
            (state.starting, state.dirty) = (None, true);
        }
        // `back` still holds the last picture: it fades into the new one.
        let scene = state.scene_key();
        if scene != state.scene {
            state.scene = scene;
            // A menu or popup, the login screen: the screen fades into the new picture,
            // unless the user switched animations off.
            state.fade = (output.is_on() && state.animations_on()).then(|| (back.clone(), Instant::now()));
            state.dirty = true;
        }
        state.watch_motion(&back, output.is_on());
        if state.motion.tick() || state.motion.active() {
            state.dirty = true;
        }
        state.record_tick(&back);
        state.note_popup();
        state.sync_activation();
        let non_commit_dirty = pre_dirty
            || state.dirty
            || state.commit_full
            || state.fade.is_some()
            || state.starting.is_some()
            || state.menu_fading()
            || state.popup_fading();
        state.dirty = false;
        if non_commit_dirty {
            pending_full = true;
            pending_damage = None;
        } else if let Some(r) = state.commit_damage.take() {
            if !pending_full {
                pending_damage = Some(crate::output::joined(pending_damage, r));
            }
        }
        let need_draw = pending_full || pending_damage.is_some();
        let mut drew = false;
        if need_draw && !output.is_flipping() {
            let damage = if pending_full { None } else { pending_damage };
            pending_full = false;
            pending_damage = None;
            // Q-114: direct fullscreen hardware overlay scanout when unobstructed.
            let overlay_ok = state.has_overlay
                && !state.greeting()
                && !state.menu
                && state.popup.is_none()
                && state.ext.popups.is_empty()
                && state.osd.is_none()
                && state.notes.is_empty()
                && state.fade.is_none()
                && !state.motion.active()
                && state.starting.is_none()
                && state.shot.is_none()
                && !remote.connected()
                && state.recording.is_none()
                && !state.ext.cast.active()
                && !state.ext.quick.overview
                && state.fullscreen().is_some_and(|i| {
                    state.windows[i]
                        .surface
                        .data::<SurfaceData>()
                        .and_then(|d| d.scanout.lock().ok())
                        .is_some_and(|g| {
                            g.as_ref().is_some_and(|(fd, req)| output.present_overlay(fd.as_fd(), req))
                        })
                });
            if !overlay_ok {
                let began = Instant::now();
                let mut canvas = Canvas { px: &mut back, w: screen.0, h: screen.1 };
                state.draw(&mut canvas);
                if let Some(area) = state.shot.take() {
                    state.save_shot(&canvas, area);
                }
                // The night light is laid over only on the way to the screen: the picture kept
                // in `back`, which screenshots are taken from, stays true to its colours.
                if let Some((old, since)) = &state.fade {
                    let done = since.elapsed().as_secs_f32() / FADE.as_secs_f32();
                    if done >= 1.0 || old.len() != back.len() {
                        state.fade = None;
                    } else {
                        // Quick at first, settling at the end (as the menu does).
                        let a = menu::crossfade_alpha(done);
                        for (now, before) in back.iter_mut().zip(old).filter(|(now, before)| **now != **before) {
                            *now = crate::canvas::mix(*before, *now, a);
                        }
                    }
                }
                output.present(&back, damage, state.warm);
                if state.motion.active() && state.motion.took(began.elapsed()) {
                    // Left out from here on: the next frame shows the end.
                    pending_full = true;
                }
                drew = true;
            }
            state.send_frames();
        }
        state.frames_tick();
        state.cast_frame(&back, drew);
        if drew || remote.waiting() {
            remote.frame(&back, (screen.0 as usize, screen.1 as usize));
        }
        display.flush_clients().map_err(|e| e.to_string())?;
    }
    output.clear_overlay();
    remote.shutdown();
    for mut child in state.children {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = std::fs::remove_file(SOCKET);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_file_is_read_again_only_when_it_changed() {
        let dir = std::env::temp_dir().join(format!("desk-conf-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let home = dir.to_str().unwrap();
        let file = dir.join(".desk.conf");
        std::fs::write(&file, "theme=dark\n").unwrap();
        assert_eq!(setting(Some(home), "theme=").as_deref(), Some("dark"));
        let seen = conf_changes();
        // Asked again: from the cache, no change counted.
        assert_eq!(setting(Some(home), "theme=").as_deref(), Some("dark"));
        assert_eq!(conf_changes(), seen);
        // A different length is a change, whatever the clock says.
        std::fs::write(&file, "theme=light\n").unwrap();
        assert_eq!(setting(Some(home), "theme=").as_deref(), Some("light"));
        assert!(conf_changes() > seen);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xwayland_window_is_named_after_its_program() {
        let env = b"HOME=/root\0MOOLUX_TITLE=VLC media player\0PATH=/bin\0";
        assert_eq!(x11_title("Xwayland on :10".into(), env), "VLC media player");
        assert_eq!(x11_title("Xwayland on :10".into(), b"HOME=/\0"), "X11 program");
        assert_eq!(x11_title("Notes".into(), env), "Notes");
    }

    #[test]
    fn a_wide_window_opens_within_the_screen() {
        // The Xwayland screen of OnlyOffice and VLC is 1200x700; the screen here 1024x768.
        let room = (1024, 768 - PANEL_H - TITLE_H);
        let size = touch::fit((1200, 700), room).unwrap();
        assert_eq!(size, (1024, 700));
        let (x, y) = touch::placed((60, 60), size, (1024, 768), TITLE_H, PANEL_H);
        assert!(x + size.0 <= 1024 && y + size.1 <= 768 - PANEL_H);
    }

    #[test]
    fn a_cursor_keeps_what_shows_through() {
        // Solid black, solid white, nothing, and half black.
        let on_black = [0x000000, 0xffffff, 0x000000, 0x000000];
        let on_white = [0x000000, 0xffffff, 0xffffff, 0x7f7f7f];
        assert_eq!(see_through(&on_black, &on_white), [0xff000000, 0xffffffff, 0x00000000, 0x80000000]);
    }

    #[test]
    fn the_screen_darkens_after_the_lock_or_the_idle_time() {
        assert!(!blank_due(true, 119, Some(10)) && blank_due(true, 120, Some(10)));
        // Nothing to lock with: two minutes after the time it would have.
        assert!(!blank_due(false, 719, Some(10)) && blank_due(false, 720, Some(10)));
        // Never to lock is never to darken either, until locked by hand.
        assert!(!blank_due(false, 100_000, Some(0)) && !blank_due(false, 100_000, None));
        assert!(blank_due(true, 300, Some(0)));
    }

    #[test]
    fn fine_wheels_add_up_to_notches() {
        let mut rest = 0;
        assert_eq!([notches(&mut rest, 50), notches(&mut rest, 50), notches(&mut rest, 50)], [0, 0, 1]);
        assert_eq!((rest, notches(&mut rest, -100), notches(&mut rest, -20)), (30, 0, -1));
        assert_eq!(notches(&mut rest, 240), 2);
    }

    #[test]
    fn volume_keys_and_their_pill() {
        assert_eq!(volume_step((70, true), 114), (65, false));
        assert_eq!(volume_step((98, false), 115), (100, false));
        assert_eq!(volume_step((0, false), 114), (0, false));
        assert_eq!(volume_step((40, false), 113), (40, true));
        assert_eq!(osd_text(Osd::Volume(40, true)), ("Volume", 0, "Muted".to_string()));
        assert_eq!(osd_text(Osd::Brightness(55)).2, "55%");
        assert_eq!(osd_text(Osd::Mic(true)), ("Microphone", 0, "Muted".to_string()));
        assert_eq!(osd_text(Osd::Num(true)).2, "On");
    }

    #[test]
    fn only_a_window_over_the_whole_desktop_hides_it() {
        let room = (1000, 0, 700);
        assert!(covers((0, 0), (1000, 700 - TITLE_H), room));
        assert!(!covers((0, 0), (999, 700), room));
        assert!(!covers((1, 0), (1000, 700), room));
        assert!(!covers((0, 0), (1000, 600), room));
    }
}
