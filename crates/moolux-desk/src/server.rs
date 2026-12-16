//! The compositor: Wayland globals, windows, the panel and the menu.

use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wayland_protocols::xdg::shell::server::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource};

mod history;
mod kdedeco;
mod leave;
mod menu;
mod osk;
mod cliphist;
mod cursors;
mod dmabuf;
mod desktop;
mod dnd;
mod primary;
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
const PANEL_H: i32 = 34;
const ITEM_H: i32 = 28;
const BUTTON_W: i32 = 84;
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
const QUICK_W: i32 = 34;
/// The bell of the notifications, left of the clock.
const BELL_W: i32 = 30;
/// Room at the right end of the panel for the network, the bell and the clock.
const LINK_W: i32 = 116 + BELL_W;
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
}

/// A window being resized: by which edges, from where the pointer started, the window's
/// place and size then (x, y, w, h), and the size last asked for.
#[derive(Clone)]
struct Resize {
    surface: wl_surface::WlSurface,
    edges: u8,
    from: (i32, i32),
    start: (i32, i32, i32, i32),
    asked: (i32, i32),
}

#[derive(Default)]
struct Pending {
    buffer: Option<Option<wl_buffer::WlBuffer>>,
    frames: Vec<wl_callback::WlCallback>,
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
    mods: u32,
    locked: u32,
    serial: u32,
    started: Instant,
    children: Vec<Child>,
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

    /// Give a media key to the media player's window, unless a browser has the keyboard.
    /// False when it is to take the ordinary way.
    fn media_key(&mut self, code: u32) -> bool {
        let focused = self.windows.iter().find(|w| self.focus.as_ref() == Some(&w.surface));
        if focused.is_some_and(|w| w.title.ends_with("Chromium") || w.title.ends_with("Google Chrome")) {
            return false;
        }
        let Some(player) = self.windows.iter().find(|w| w.title.ends_with("Media player")).map(|w| w.surface.clone()) else {
            return false;
        };
        let (serial, time) = (self.serial(), self.time());
        for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&player.id())) {
            k.key(serial, time, code, wl_keyboard::KeyState::Pressed);
            k.key(serial, time, code, wl_keyboard::KeyState::Released);
        }
        true
    }

    fn serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    fn size_of(surface: &wl_surface::WlSurface) -> (i32, i32) {
        Self::visible_size(surface)
    }

    fn focus_on(&mut self, surface: Option<wl_surface::WlSurface>) {
        if self.focus == surface {
            return;
        }
        let serial = self.serial();
        if let Some(old) = self.focus.take().filter(|s| s.is_alive()) {
            for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&old.id())) {
                k.leave(serial, &old);
            }
        }
        if let Some(new) = &surface {
            for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&new.id())) {
                k.enter(serial, new, Vec::new());
                k.modifiers(serial, self.mods, 0, self.locked, 0);
            }
        }
        self.focus = surface;
        self.dirty = true;
        self.offer_selection();
        self.offer_primary();
        self.osk_focus();
    }

    fn raise(&mut self, i: usize) {
        let w = self.windows.remove(i);
        let s = w.surface.clone();
        self.windows.push(w);
        self.focus_on(Some(s));
        self.dirty = true;
    }

    /// The topmost window at a point and whether the point is on its title bar.
    fn window_at(&self, x: i32, y: i32) -> Option<(usize, bool)> {
        // A window filling the screen is under every point of it.
        if let Some(i) = self.fullscreen() {
            return Some((i, false));
        }
        self.windows.iter().enumerate().rev().find_map(|(i, w)| {
            let (ww, wh) = Self::size_of(&w.surface);
            (!w.minimized && w.desk == self.ext.desks.current && ww > 0 && x >= w.x && x < w.x + ww && y >= w.y - TITLE_H && y < w.y + wh).then_some((i, y < w.y))
        })
    }

    /// The window whose edges a point takes hold of, and which edges. Windows above hide
    /// the ones below; fixed and maximized windows have no edges.
    fn edge_hit(&self, x: i32, y: i32) -> Option<(usize, u8)> {
        if self.greeting() || self.menu || self.selecting.is_some() || self.popup.is_some() || !self.ext.popups.is_empty() || self.on_shell(x, y) || self.fullscreen().is_some() || self.ext.quick.overview {
            return None;
        }
        let band = if self.touch { touch::TOUCH_BAND } else { touch::BAND };
        for (i, w) in self.windows.iter().enumerate().rev() {
            let (ww, wh) = Self::size_of(&w.surface);
            if w.minimized || w.desk != self.ext.desks.current || ww <= 0 {
                continue;
            }
            let frame = touch::Frame { x: w.x, y: w.y - TITLE_H, w: ww, h: wh + TITLE_H, title: TITLE_H };
            let edges = touch::edge_at(x, y, frame, band);
            if edges != 0 && !w.fixed && w.restore.is_none() {
                return Some((i, edges));
            }
            if frame.has(x, y) {
                return None;
            }
        }
        None
    }

    /// Keep the edges opposite to the ones being dragged where they were, whatever size
    /// the application has taken so far.
    fn follow_resize(&mut self) {
        if self.settle.as_ref().is_some_and(|(_, t)| t.elapsed().as_millis() > 1000) {
            self.settle = None;
        }
        let Some(r) = self.resize.as_ref().or(self.settle.as_ref().map(|s| &s.0)) else { return };
        if r.edges & (touch::LEFT | touch::TOP) == 0 {
            return;
        }
        let (edges, start) = (r.edges, r.start);
        if let Some(w) = self.windows.iter_mut().find(|w| w.surface == r.surface) {
            let (ww, wh) = Self::size_of(&w.surface);
            let place = touch::anchored(edges, start, (ww, wh));
            if ww > 0 && (w.x, w.y) != place {
                (w.x, w.y) = place;
                self.dirty = true;
            }
        }
    }

    fn ask_size(&mut self, i: usize, w: i32, h: i32) {
        eprintln!("desk: asking window {} for {}x{} at {},{}", i, w, h, self.windows[i].x, self.windows[i].y);
        let serial = self.serial();
        let win = &self.windows[i];
        win.toplevel.configure(w, h, Vec::new());
        win.xdg.configure(serial);
    }

    /// The room for a window's content: the screen less the panel and the title bar.
    fn room(&self) -> (i32, i32) {
        (self.screen.0, self.floor() - self.min_y())
    }

    /// What a window is given back after being maximized: never larger than the screen.
    fn remembered(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let (w, h) = touch::fit((w, h), self.room()).unwrap_or((w, h));
        let (x, y) = touch::placed((x, y), (w, h), self.screen, self.min_y(), self.bottom_inset());
        (x, y, w, h)
    }

    /// A window that opens wider or taller than the screen is asked for a size that fits
    /// and put where its right edge shows. It can still be resized afterwards.
    fn fit_new(&mut self, i: usize) {
        let size = Self::size_of(&self.windows[i].surface);
        let mut size = size;
        if let Some(fit) = touch::fit(size, self.room()) {
            if !self.windows[i].fixed {
                self.ask_size(i, fit.0, fit.1);
            }
            size = fit;
        }
        let (min_y, panel) = (self.min_y(), self.bottom_inset());
        let w = &mut self.windows[i];
        (w.x, w.y) = touch::placed((w.x, w.y), size, self.screen, min_y, panel);
    }

    fn toggle_maximized(&mut self, i: usize) {
        if self.windows[i].fixed || self.windows[i].full.is_some() {
            return;
        }
        // A resize that just ended must not pull the window back afterwards.
        self.settle = None;
        let (ww, wh) = Self::size_of(&self.windows[i].surface);
        let screen = self.screen;
        let remembered = self.remembered(self.windows[i].x, self.windows[i].y, ww, wh);
        let (min_y, floor) = (self.min_y(), self.floor());
        let w = &mut self.windows[i];
        let (width, height) = match w.restore.take() {
            Some((x, y, width, height)) => {
                (w.x, w.y) = (x, y);
                (width, height)
            }
            None => {
                w.restore = Some(remembered);
                (w.x, w.y) = (0, min_y);
                (screen.0, floor - min_y)
            }
        };
        self.ask_size(i, width, height);
        self.dirty = true;
    }

    /// The part of the screen a window snapped to a side takes, title bar and all.
    fn snap_area(&self, side: u8) -> ui::Rect {
        let (y, half) = (self.min_y() - TITLE_H, self.screen.0 / 2);
        let (x, w) = match side {
            0 => (0, half),
            2 => (half, half),
            _ => (0, self.screen.0),
        };
        ui::Rect { x, y, w, h: self.floor() - y }
    }

    /// Half of the screen at a side, or all of it at the top.
    fn snap_window(&mut self, i: usize, side: u8) {
        if self.windows[i].fixed {
            return;
        }
        if side == 1 {
            self.toggle_maximized(i);
            return;
        }
        let (ww, wh) = Self::size_of(&self.windows[i].surface);
        let min_y = self.min_y();
        let (width, height) = (self.screen.0 / 2, self.floor() - min_y);
        let remembered = self.remembered(self.windows[i].x, self.windows[i].y, ww, wh);
        let w = &mut self.windows[i];
        w.restore.get_or_insert(remembered);
        (w.x, w.y) = (if side == 0 { 0 } else { width }, min_y);
        self.ask_size(i, width, height);
    }

    fn minimize(&mut self, i: usize) {
        self.windows[i].minimized = true;
        if self.focus.as_ref() == Some(&self.windows[i].surface) {
            let current = self.ext.desks.current;
            let next = self.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
            self.focus_on(next);
        }
        self.dirty = true;
    }

    /// Windows in the order the task list shows them: as they were opened, those of the
    /// current workspace only.
    fn tasks(&self) -> Vec<usize> {
        let desks: Vec<usize> = self.windows.iter().map(|w| w.desk).collect();
        let mut order = workspace::listed(&desks, self.ext.desks.current);
        order.sort_by_key(|&i| self.windows[i].toplevel.id().protocol_id());
        order
    }

    fn task_width(&self) -> i32 {
        TASK_W.min((self.screen.0 - self.tasks_left() - self.right_w() - workspace::SWITCH_W - 10) / (self.tasks().len() as i32).max(1))
    }

    /// The status area at the right end of the panel.
    fn right_w(&self) -> i32 {
        self.link_w() + SOUND_W + if self.battery.is_some() { BATTERY_W } else { 0 } + if self.bluetooth.is_some() { panel::BT_W } else { 0 }
    }

    /// The menu's entries that match what was typed.
    fn popup_rect(&self, p: Popup) -> ui::Rect {
        let (w, _) = self.screen;
        let top = self.floor();
        let classic = match p {
            Popup::Calendar(..) => ui::Rect { x: w - 274, y: top - 6 - clocktools::POPUP_H, w: 268, h: clocktools::POPUP_H },
            Popup::Volume(..) => ui::Rect { x: (w - self.link_w() - SOUND_W - 110).max(0), y: top - 140, w: 260, h: 134 },
            Popup::Network => {
                let h = NET_ACTIONS + 2 * POP_ROW + 6;
                ui::Rect { x: (w - NET_W - 6).max(0), y: (top - h - 6).max(0), w: NET_W, h }
            }
            Popup::Desktop(x, y) => {
                let (mw, mh) = (220, DESKTOP_MENU.len() as i32 * ITEM_H + 8);
                ui::Rect { x: x.min(w - mw - 2), y: y.min(top - mh - 2), w: mw, h: mh }
            }
            Popup::Notes => {
                let rows = (self.history.len() as i32).clamp(1, NOTE_ROWS);
                let h = NOTE_LIST + rows * POP_ROW + 6 + POP_ROW + 8;
                ui::Rect { x: (w - NOTE_W - 6).max(0), y: (top - h - 6).max(0), w: NOTE_W.min(w), h }
            }
            Popup::Clips => return self.clips_rect(),
            Popup::Task(_, x) => return self.task_menu_rect(x),
            Popup::Quick(..) => return self.quick_rect(),
            Popup::Search => return self.search_rect(),
            Popup::Power => {
                let (mw, mh) = (220, POWER_MENU.len() as i32 * ITEM_H + 8);
                ui::Rect { x: (w - mw) / 2, y: (self.screen.1 - mh) / 2, w: mw, h: mh }
            }
        };
        if !self.is_modern() {
            return classic;
        }
        // Under the top bar: what belongs to the clock in the middle, the rest at the right.
        match p {
            Popup::Power | Popup::Task(..) | Popup::Quick(..) | Popup::Search => classic,
            Popup::Desktop(..) => ui::Rect { y: classic.y.max(PANEL_H), ..classic },
            Popup::Calendar(..) | Popup::Notes => ui::Rect { x: (w - classic.w) / 2, y: PANEL_H + 6, ..classic },
            _ => ui::Rect { y: PANEL_H + 6, ..classic },
        }
    }

    /// The do-not-disturb switch and the "Clear all" button of the notifications popup `r`.
    fn notes_buttons(&self, r: ui::Rect) -> (ui::Rect, ui::Rect) {
        let quiet = ui::Rect { x: r.x + r.w - 196, y: r.y + 6, w: 184, h: POP_ROW };
        let clear = ui::Rect { x: r.x + 12, y: r.y + r.h - POP_ROW - 8, w: 120, h: POP_ROW };
        (quiet, clear)
    }

    /// Open the notifications: the newest at the top, and the bell's dot goes out.
    fn open_notes(&mut self) {
        self.history.seen();
        self.notes_top = 0;
        self.popup = Some(Popup::Notes);
    }

    /// A click inside an open popup.
    fn popup_click(&mut self, p: Popup, x: i32, y: i32) {
        let r = self.popup_rect(p);
        match p {
            Popup::Calendar(year, month) => {
                // The arrows beside the month's name.
                let step = if y < r.y + 66 && y >= r.y + 38 {
                    if x < r.x + 40 { -1 } else if x >= r.x + r.w - 40 { 1 } else { 0 }
                } else {
                    0
                };
                let (year, month) = panel::next_month(year, month, step);
                self.popup = Some(Popup::Calendar(year, month));
                if let Some((_, act)) = clocktools::buttons(r).into_iter().find(|(b, _)| b.has(x, y)) {
                    self.ext.clock.act(act, Instant::now());
                }
            }
            Popup::Volume(level, muted) => {
                self.popup = Some(p);
                // The track with room above and below it: a finger is not a pixel.
                if y >= r.y + 36 && y < r.y + 84 {
                    let level = panel::slider_level(x, r.x + 20, r.w - 40);
                    self.popup = Some(Popup::Volume(level, muted));
                    // Following the finger until it lifts; the level is kept then.
                    self.sliding = true;
                    self.send_level(level);
                } else if mute_rect(r).has(x, y) {
                    self.set_volume(level, !muted);
                }
            }
            Popup::Network => {
                self.popup = Some(p);
                if y >= r.y + NET_HEAD && y < r.y + NET_LIST {
                    if x >= r.x + r.w - 120 {
                        self.wifi.start_scan();
                    }
                } else if y >= r.y + NET_LIST && y < r.y + NET_LIST + NET_ROWS * POP_ROW {
                    let row = ((y - r.y - NET_LIST) / POP_ROW) as usize;
                    let Some(name) = self.wifi.found.get(self.wifi.top + row).map(|f| f.name.clone()) else { return };
                    if self.wifi.current().as_deref() == Some(name.as_str()) {
                        self.wifi.message = format!("Already connected to {}", name);
                    } else if self.wifi.saved.contains(&name) {
                        self.wifi.prefer(&name);
                    } else {
                        // A new network needs its password typed: the Network application asks.
                        self.popup = None;
                        self.launch(&["network"]);
                    }
                } else if y >= r.y + NET_ACTIONS && y < r.y + NET_ACTIONS + 2 * POP_ROW {
                    self.popup = None;
                    if y < r.y + NET_ACTIONS + POP_ROW {
                        self.launch(&["network"]);
                    } else {
                        self.launch(&["settings", "Network"]);
                    }
                }
            }
            Popup::Desktop(..) => match (y - r.y - 4) / ITEM_H {
                0 => self.launch(&["term"]),
                1 => {
                    self.launch(&["new-folder"]);
                    self.notify("New folder made in your home".into());
                }
                2 | 3 => self.launch(&["settings", "Screen"]),
                _ => {
                    (self.link, self.signal) = panel::link();
                    self.battery = panel::battery();
                }
            },
            Popup::Notes => {
                // Rows only show what came; the popup stays open for more reading.
                self.popup = Some(p);
                let (quiet, clear) = self.notes_buttons(r);
                if quiet.has(x, y) {
                    self.history.quiet = !self.history.quiet;
                } else if clear.has(x, y) && !self.history.is_empty() {
                    self.history.clear();
                    self.notes_top = 0;
                }
            }
            Popup::Clips => self.clips_click(x, y),
            Popup::Task(id, _) => self.task_menu_click(id, r, y),
            Popup::Quick(..) => self.quick_click(p, x, y),
            Popup::Search => self.search_click(r, y),
            Popup::Power => {
                let item = POWER_MENU.get(((y - r.y - 4).max(0) / ITEM_H) as usize);
                self.popup = None;
                match item {
                    Some(&"Suspend") => self.suspend(),
                    Some(&"Restart") => self.choose(Choice::Restart),
                    Some(&"Shut down") => self.choose(Choice::ShutDown),
                    _ => {}
                }
            }
        }
    }

    /// Set the level while the slider is dragged: not saved yet, and at most every 60 ms
    /// so that a drag does not start a crowd of `sound` processes.
    fn send_level(&mut self, level: u32) {
        self.slid = Instant::now();
        let level = level.to_string();
        if let Ok(child) = Command::new("/bin/sound").args(["volume", &level]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
            self.children.push(child);
        }
    }

    /// The pointer moved while the volume slider is held.
    fn slide(&mut self) {
        let Some(Popup::Volume(old, muted)) = self.popup else {
            // Closed meanwhile (Esc): nothing to follow.
            self.sliding = false;
            return;
        };
        let r = self.popup_rect(Popup::Volume(old, muted));
        let level = panel::slider_level(self.pointer.0, r.x + 20, r.w - 40);
        self.popup = Some(Popup::Volume(level, muted));
        if level != old && self.slid.elapsed().as_millis() >= 60 {
            self.send_level(level);
        }
    }

    /// The slider let go: the level it ends on is set and kept.
    fn slide_end(&mut self) {
        self.sliding = false;
        if let Some(Popup::Volume(level, muted)) = self.popup {
            self.set_volume(level, muted);
        }
    }

    /// Open the network popup: what is quick to read now, the scan in the background.
    fn open_network(&mut self) {
        self.wifi.message.clear();
        self.wifi.top = 0;
        self.wifi.look();
        self.wifi.start_scan();
        self.popup = Some(Popup::Network);
    }

    /// The wheel over the panel's popups and its sound icon; false when it is for a window.
    fn panel_wheel(&mut self, steps: i32) -> bool {
        if self.greeting() {
            return false;
        }
        let (x, y) = self.pointer;
        let w = self.screen.0;
        let step = |level: u32| (level as i32 - steps * 5).clamp(0, 100) as u32;
        match self.popup {
            Some(Popup::Volume(level, muted)) => self.set_volume(step(level), muted),
            Some(Popup::Clips) => self.clips_wheel(steps),
            Some(Popup::Network) if self.popup_rect(Popup::Network).has(x, y) => {
                let most = self.wifi.found.len().saturating_sub(NET_ROWS as usize) as i64;
                self.wifi.top = (self.wifi.top as i64 + steps as i64).clamp(0, most) as usize;
            }
            Some(Popup::Notes) if self.popup_rect(Popup::Notes).has(x, y) => {
                let most = self.history.len().saturating_sub(NOTE_ROWS as usize) as i64;
                self.notes_top = (self.notes_top as i64 + steps as i64).clamp(0, most) as usize;
            }
            // Over the speaker: read the level once; the popup it opens then keeps it.
            _ if self.on_bar(y) && x >= w - self.link_w() - SOUND_W - 6 && x < w - self.link_w() - 6 => {
                let (level, muted) = panel::volume().unwrap_or((0, false));
                self.set_volume(step(level), muted);
            }
            _ => return false,
        }
        true
    }

    /// Change the volume from the panel and keep it as the user's choice.
    fn set_volume(&mut self, level: u32, muted: bool) {
        self.apply_volume(level, muted);
        self.popup = Some(Popup::Volume(level, muted));
    }

    /// A volume key: the new level shows in one pill at the bottom of the screen.
    fn volume_key(&mut self, code: u32) {
        // While the pill shows, it knows the level better than the card does: the last
        // change may still be on its way there.
        let now = match self.osd {
            Some((Osd::Volume(level, muted), _)) => Some((level, muted)),
            _ => panel::volume(),
        };
        let Some(now) = now else {
            return self.flash("This sound card has no volume control".into());
        };
        let (level, muted) = volume_step(now, code);
        self.apply_volume(level, muted);
        if matches!(self.popup, Some(Popup::Volume(..))) {
            self.popup = Some(Popup::Volume(level, muted));
        }
        self.show_osd(Osd::Volume(level, muted));
    }

    fn show_osd(&mut self, osd: Osd) {
        self.osd = Some((osd, Instant::now()));
        self.dirty = true;
    }

    fn apply_volume(&mut self, level: u32, muted: bool) {
        let level_text = level.to_string();
        for args in [vec!["volume", level_text.as_str()], vec![if muted { "mute" } else { "unmute" }]] {
            if let Ok(child) = Command::new("/bin/sound").args(&args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
                self.children.push(child);
            }
        }
        self.launch(&["set-setting", "volume", &level_text]);
    }

    fn tasks_left(&self) -> i32 {
        BUTTON_W + 8 + QUICK.len() as i32 * QUICK_W + 6
    }

    /// The active window's button puts it away; any other brings it up.
    fn task_click(&mut self, i: usize) {
        if !self.windows[i].minimized && self.focus.as_ref() == Some(&self.windows[i].surface) {
            self.minimize(i);
        } else {
            self.activate(i);
        }
    }

    fn activate(&mut self, i: usize) {
        // A window on another workspace is brought up there.
        if !self.on_current(i) {
            self.switch_desk(self.windows[i].desk, None);
        }
        self.windows[i].minimized = false;
        self.raise(i);
    }

    /// What changes of make the whole look different at once: a menu or popup coming or
    /// going, windows appearing or put away, another workspace.
    fn scene_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.menu, self.popup.map(|p| std::mem::discriminant(&p)), self.ext.desks.current).hash(&mut h);
        (self.greeting(), self.screen_locked).hash(&mut h);
        self.windows.iter().filter(|w| !w.minimized).count().hash(&mut h);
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

    fn launch(&mut self, args: &[&str]) {
        if args == ["logout"] {
            self.leave(leave::Leave::LogOut);
            return;
        }
        if args == ["quick"] {
            self.open_quick();
            return;
        }
        if args == ["snip"] {
            self.menu = false;
            self.selecting = Some(None);
            self.dirty = true;
            return;
        }
        if args == ["suspend"] {
            self.suspend();
            return;
        }
        if args == ["keepawake"] {
            self.awake = !self.awake;
            self.notify(if self.awake { "Keep awake is on: the screen will not lock or go dark by itself" } else { "Keep awake is off" }.into());
            return;
        }
        if args == ["restart"] {
            self.leave(leave::Leave::Restart);
            return;
        }
        if args == ["poweroff"] {
            self.leave(leave::Leave::ShutDown);
            return;
        }
        if args == ["lock"] {
            self.lock_screen();
            return;
        }
        if args == ["osk"] {
            self.osk_toggle();
            return;
        }
        // Add-ons take a while to show a window.
        let slow = match args {
            ["app", id, ..] => crate::apps::APPS.iter().find(|a| a.id == *id).map(|a| a.name.to_string()),
            ["chromium", ..] => Some("Chromium".into()),
            ["chrome", ..] => Some("Chrome".into()),
            ["browser", ..] => Some("the web browser".into()),
            _ => None,
        };
        let windows = self.windows.len();
        let Some(session) = &self.session else { return };
        if let Some(name) = slow {
            self.starting = Some((name, Instant::now(), windows));
            self.dirty = true;
        }
        match session.launch(args) {
            Ok(child) => self.children.push(child),
            Err(e) => self.notify(format!("cannot start {}: {}", args[0], e)),
        }
    }

    /// A notification: kept for the bell's list, and shown in the corner for a few seconds
    /// unless the user asked not to be disturbed or the screen is locked (whoever stands at
    /// a locked screen should not read the session's messages).
    fn notify(&mut self, text: String) {
        let time = if self.clock.is_empty() { "--:--" } else { self.clock.as_str() };
        self.history.push(time, &text);
        if self.popup == Some(Popup::Notes) {
            // Being looked at already: nothing unread.
            self.history.seen();
        }
        if !self.history.quiet && !self.screen_locked {
            self.flash(text);
        }
        self.dirty = true;
    }

    /// A short notice in the corner that is not kept: the answer to a key just pressed
    /// (volume, brightness), which would only crowd the list of notifications.
    fn flash(&mut self, text: String) {
        if self.notes.len() == 4 {
            self.notes.remove(0);
        }
        self.notes.push((text, Instant::now()));
        self.dirty = true;
    }

    /// Set the screen's brightness in percent; with `notice`, say so on the screen.
    fn set_brightness(&mut self, percent: u32, notice: bool) {
        let Some(b) = &self.backlight else {
            if notice {
                self.flash("This screen has no brightness control".into());
            }
            return;
        };
        match b.set_percent(percent) {
            Ok(set) if notice => self.show_osd(Osd::Brightness(set)),
            Ok(_) => {}
            Err(e) => self.flash(format!("brightness: {}", e)),
        }
    }

    /// The brightness keys: one step, kept as the user's choice once the keys rest.
    fn brightness_key(&mut self, up: bool) {
        let Some(now) = self.brightness_save.map(|s| s.0).or_else(|| self.backlight.as_ref().and_then(|b| b.percent())) else {
            return self.set_brightness(0, true);
        };
        let next = light::step(now, up);
        self.set_brightness(next, true);
        self.brightness_save = Some((next, Instant::now()));
    }

    /// The night light from the settings and the time of day; the frame is drawn again
    /// when it changes, since the filter is applied as the frame goes to the screen.
    fn read_night_light(&mut self) {
        let home = self.session.as_ref().map(|s| s.user.home.clone());
        let value = |key| setting(home.as_deref(), key).unwrap_or_default();
        let minute = light::minute_of(&self.clock);
        if crate::theme::apply(&value("theme="), &value("accent="), &value("daylight="), minute) {
            self.dirty = true;
        }
        let warm = light::night_filter_at(&value("nightlight="), &value("nightlight-strength="), minute, crate::theme::day(&value("daylight=")));
        if warm != self.warm {
            self.warm = warm;
            self.dirty = true;
        }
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

    fn log_in(&mut self, user: moolux_users::User) {
        let name = user.name.clone();
        match Session::open(user) {
            Ok(s) => {
                // Many microphones start shut, and the sound chip asleep.
                if let Ok(child) = Command::new("/bin/sound").arg("mic").stderr(std::process::Stdio::null()).spawn() {
                    self.children.push(child);
                }
                // Cards start silent: set the user's volume.
                let volume = setting(Some(&s.user.home), "volume=").unwrap_or_else(|| "70".into());
                if let Ok(child) = Command::new("/bin/sound").args(["volume", &volume]).stderr(std::process::Stdio::null()).spawn() {
                    self.children.push(child);
                }
                // The brightness the user chose last time; the night light follows their settings.
                let brightness = setting(Some(&s.user.home), "brightness=").and_then(|v| v.trim().parse().ok());
                let layout = setting(Some(&s.user.home), "layout=").unwrap_or_default();
                self.session = Some(s);
                self.set_layout(&layout);
                if let Some(percent) = brightness {
                    self.set_brightness(percent, false);
                }
                self.read_night_light();
                self.notify(format!("Welcome, {}", name));
                // Once per user: the welcome wizard, until it has been finished or closed.
                let home = self.session.as_ref().map(|s| s.user.home.clone());
                if home.as_ref().is_some_and(|h| crate::welcome::needed(setting(Some(h), "welcome=").as_deref())) {
                    self.launch(&["welcome"]);
                }
                self.ext.shortcuts = crate::shortcuts::parse(&home.as_ref().and_then(|h| setting(Some(h), "shortcuts=")).unwrap_or_default());
                // What Settings -> Startup lists.
                if let Some(h) = &home {
                    for name in settings::startup_list(&setting(Some(h), "startup=").unwrap_or_default()) {
                        self.launch(&[name]);
                    }
                }
            }
            Err(e) => self.notify(format!("cannot log in: {}", e)),
        }
        self.dirty = true;
    }

    fn lock_screen(&mut self) {
        self.ext.desks.switching = None;
        let Some(user) = self.session.as_ref().map(|s| s.user.clone()) else { return };
        if !moolux_users::has_password(&user.name) {
            self.notify(format!("{} has no password: nothing would be locked (passwd {})", user.name, user.name));
            return;
        }
        self.greeter = Greeter::lock(user);
        self.focus_on(None);
        // Nothing of the lock, or of what is typed there, is recorded.
        self.stop_recording();
        (self.screen_locked, self.menu, self.drag, self.resize, self.held, self.selecting, self.shot, self.dirty) = (true, false, None, None, false, None, None, true);
        self.notes.clear();
    }

    /// Whether the login screen or the lock has the keyboard and mouse.
    fn greeting(&self) -> bool {
        self.session.is_none() || self.screen_locked
    }

    /// Hand the picture to a helper of the user's, which writes it into their folder.
    fn save_shot(&mut self, c: &Canvas, r: ui::Rect) {
        let Some(session) = &self.session else { return };
        let (x, y) = (r.x.clamp(0, c.w - 1), r.y.clamp(0, c.h - 1));
        let (w, h) = (r.w.min(c.w - x).max(1), r.h.min(c.h - y).max(1));
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            for p in &c.px[(row * c.w + x) as usize..(row * c.w + x + w) as usize] {
                data.extend_from_slice(&p.to_le_bytes());
            }
        }
        if !self.greeting() {
            let (pixels, inbox) = (data.clone(), self.ext.image_inbox.clone());
            std::thread::spawn(move || {
                // Stored as blue, green, red, unused.
                let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
                let mut png = Vec::new();
                if moolux_picture::encode_png(&mut png, w as u32, h as u32, &rgb).is_ok() {
                    if let Ok(mut inbox) = inbox.lock() {
                        *inbox = Some(png);
                    }
                }
            });
        }
        match session.command(&["save-png", &w.to_string(), &h.to_string()]).stdin(std::process::Stdio::piped()).spawn() {
            Ok(mut child) => {
                if let Some(mut pipe) = child.stdin.take() {
                    std::thread::spawn(move || std::io::Write::write_all(&mut pipe, &data));
                }
                self.children.push(child);
            }
            Err(e) => self.notify(format!("screenshot: {}", e)),
        }
    }

    fn log_out(&mut self) {
        self.stop_recording();
        for mut child in self.children.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.media.release();
        crate::session::give_sound(0, 0);
        moolux_users::sessions::end(std::process::id());
        self.session = None;
        self.awake = false;
        self.screen_locked = false;
        self.notes.clear();
        // The next one to log in does not read this user's messages.
        self.history = history::History::default();
        self.brightness_save = None;
        self.read_night_light();
        // The next one to log in must not see what this user copied.
        self.ext.clips.clear();
        (self.menu, self.drag, self.resize, self.held, self.dirty) = (false, None, None, false, true);
        // With only an open root account there is nothing to log in to.
        let alone = moolux_users::accounts().len() == 1 && !moolux_users::has_password("root");
        if !self.boot || alone {
            self.quit = true;
        }
        self.greeter = Greeter::new();
    }

    /// Lock, then put the machine to sleep: a moment later, so the lock is what is on the
    /// screen when it wakes.
    fn suspend(&mut self) {
        if self.session.is_some() && !self.screen_locked {
            self.lock_screen();
        }
        self.popup = None;
        self.sleep_at = Some(Instant::now() + Duration::from_millis(700));
        self.dirty = true;
    }

    fn choose(&mut self, choice: Choice) {
        self.dirty = true;
        match choice {
            Choice::None => {}
            Choice::Login(user) if self.screen_locked => {
                // Only the one who locked it opens it again.
                if self.session.as_ref().is_some_and(|s| s.user.uid == user.uid) {
                    (self.screen_locked, self.last_input) = (false, Instant::now());
                    let current = self.ext.desks.current;
                    let top = self.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
                    self.focus_on(top);
                }
            }
            Choice::Login(user) => self.log_in(user),
            Choice::Restart => self.leave(leave::Leave::Restart),
            Choice::ShutDown => self.leave(leave::Leave::ShutDown),
            Choice::Console => self.quit = true,
        }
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

    fn pointer_moved(&mut self) {
        let (x, y) = self.pointer;
        self.dirty = true;
        if self.menu {
            self.menu_hover();
        }
        if self.dragging() {
            return self.drag_motion();
        }
        if self.sliding {
            self.slide();
            return;
        }
        if let Some((surface, dx, dy)) = &self.drag {
            let (surface, mut dx, dy) = (surface.clone(), *dx, *dy);
            if let Some((tx, ty)) = self.tear {
                if (x - tx).abs() <= touch::SLOP && (y - ty).abs() <= touch::SLOP {
                    return;
                }
                // Moved for real: now the maximized window gets its old size back.
                self.tear = None;
                if let Some(i) = self.windows.iter().position(|w| w.surface == surface) {
                    if let Some((_, _, width, height)) = self.windows[i].restore.take() {
                        dx = width / 2;
                        self.drag = Some((surface.clone(), dx, dy));
                        self.ask_size(i, width, height);
                    }
                }
            }
            let (limit, min_y) = (self.floor(), self.min_y());
            self.snap = match (x, y) {
                (x, _) if x <= 2 => Some(0),
                (x, _) if x >= self.screen.0 - 3 => Some(2),
                (_, y) if y <= 2 => Some(1),
                _ => None,
            };
            let screen_w = self.screen.0;
            if let Some(w) = self.windows.iter_mut().find(|w| w.surface == surface) {
                // Some of the title bar always stays on the screen, to take it back by.
                let width = Self::size_of(&w.surface).0.max(MIN_W);
                (w.x, w.y) = ((x - dx).clamp(80 - width, screen_w - 80), (y - dy).clamp(min_y, limit.max(min_y)));
            }
            return;
        }
        if let Some(r) = self.resize.clone() {
            if let Some(i) = self.windows.iter().position(|w| w.surface == r.surface) {
                let (dx, dy) = (x - r.from.0, y - r.from.1);
                let size = touch::resized(r.edges, r.start, dx, dy, (MIN_W, MIN_H), self.floor(), self.min_y());
                if size != r.asked {
                    self.resize = Some(Resize { asked: size, ..r });
                    self.ask_size(i, size.0, size.1);
                }
            }
            return;
        }
        let target = if self.held {
            self.inside.clone()
        } else if self.menu || self.on_shell(x, y) || self.osk_covers(x, y) {
            None
        } else {
            self.hit(x, y).map(|h| h.0)
        };
        let origin = |s: &wl_surface::WlSurface| self.surface_origin(s);
        let time = self.time();
        let entered = target != self.inside;
        let at = target.as_ref().and_then(origin).map(|(wx, wy)| ((x - wx) as f64, (y - wy) as f64));
        if entered {
            let serial = self.serial.wrapping_add(1);
            self.serial = serial;
            if let Some(old) = self.inside.take().filter(|s| s.is_alive()) {
                for p in self.pointers.iter().filter(|p| p.id().same_client_as(&old.id())) {
                    p.leave(serial, &old);
                    frame(p);
                }
            }
            self.inside = target.clone();
            self.pointer_left();
        }
        if let (Some(s), Some((sx, sy))) = (&target, at) {
            for p in self.pointers.iter().filter(|p| p.id().same_client_as(&s.id())) {
                if entered {
                    p.enter(self.serial, s, sx, sy);
                } else {
                    p.motion(time, sx, sy);
                }
                frame(p);
            }
        }
    }

    fn button(&mut self, code: u32, down: bool) {
        let (x, y) = self.pointer;
        self.dirty = true;
        if code == 0x110 {
            self.left_down = down;
        }
        if down {
            self.tip_dismiss();
        }
        // The indicator of a remote viewer takes the click that disconnects it.
        if code == 0x110 && self.remote_banner_click(x, y, down) {
            return;
        }
        // During drag and drop the release drops; behind the lock the drag is given up.
        if self.dragging() {
            if !self.greeting() {
                if !down {
                    self.drop_drag();
                }
                return;
            }
            self.end_drag();
        }
        if self.greeting() {
            if down && code == 0x110 {
                let choice = self.greeter.click(self.osk_free(), x, y);
                self.choose(choice);
            }
            return;
        }
        if let Some(start) = self.selecting {
            if down && code == 0x110 {
                self.selecting = Some(Some((x, y)));
            } else if let (false, Some((sx, sy))) = (down, start) {
                self.selecting = None;
                self.shot = Some(ui::Rect { x: x.min(sx), y: y.min(sy), w: (x - sx).abs(), h: (y - sy).abs() });
            }
            return;
        }
        if down && code == 0x110 && (self.portal_click(x, y) || self.update_click(x, y)) {
            return;
        }
        if !down {
            if self.sliding {
                self.slide_end();
                return;
            }
            if let (Some((surface, ..)), Some(side)) = (self.drag.take(), self.snap.take()) {
                if let Some(i) = self.windows.iter().position(|w| w.surface == surface) {
                    self.snap_window(i, side);
                }
            }
            self.drag = None;
            self.tear = None;
            if let Some(r) = self.resize.take() {
                self.settle = Some((r, Instant::now()));
            }
            if self.held {
                self.held = false;
                self.send_button(code, false);
            }
            return;
        }
        // A popup takes the click inside it; any click outside closes it, and a click on
        // the panel button that opened it does nothing more.
        let mut closed = None;
        if let Some(p) = self.popup.take() {
            if self.popup_rect(p).has(x, y) {
                if code == 0x110 {
                    self.popup_click(p, x, y);
                } else {
                    self.popup = Some(p);
                }
                return;
            }
            closed = Some(std::mem::discriminant(&p));
        }
        if self.ext.quick.overview {
            self.overview_click(x, y);
            return;
        }
        // A window's button: the right one opens its menu, the middle one closes it.
        if code != 0x110 && !self.menu {
            if let Some(i) = self.window_button_at(x, y) {
                match code {
                    0x111 => self.open_task_menu(i, x),
                    0x112 => self.windows[i].toplevel.close(),
                    _ => {}
                }
                return;
            }
            // The speaker's right button: quick settings.
            let w = self.screen.0;
            if code == 0x111 && self.on_bar(y) && x >= w - self.link_w() - SOUND_W - 6 && x < w - self.link_w() - 6 && self.fullscreen().is_none() {
                self.open_quick();
                return;
            }
        }
        // An application's own menus (xdg popups) close on a click outside them.
        if self.client_popup_click() {
            return;
        }
        if self.menu {
            if self.on_menu(x, y) {
                return self.menu_click(x, y);
            }
            self.menu = false;
            if x < self.start_w() && self.on_bar(y) {
                return;
            }
        }
        if self.dock_visible() && self.dock().0.has(x, y) {
            if code == 0x110 {
                self.dock_click(x);
            }
            return;
        }
        if self.on_bar(y) {
            // The strip in the corner shows the desktop.
            if !self.is_modern() && x >= self.screen.0 - CORNER {
                self.show_desktop();
                self.dirty = true;
            } else if x < self.start_w() {
                self.open_menu();
            } else {
                let w = self.screen.0;
                let opened = |p: Popup| closed == Some(std::mem::discriminant(&p));
                if x >= self.clock_x() && x < self.clock_x() + 50 {
                    let (year, month, _) = panel::today();
                    let p = Popup::Calendar(year, month);
                    self.popup = (!opened(p)).then_some(p);
                    return;
                }
                if x >= self.bell_x() && x < self.clock_x() {
                    if !opened(Popup::Notes) {
                        self.open_notes();
                    }
                    return;
                }
                if x >= w - self.link_w() - 6 {
                    if !opened(Popup::Network) {
                        self.open_network();
                    }
                    return;
                }
                if x >= w - self.link_w() - SOUND_W - 6 {
                    let p = Popup::Volume(0, false);
                    if !opened(p) {
                        let (level, muted) = panel::volume().unwrap_or((0, false));
                        self.popup = Some(Popup::Volume(level, muted));
                    }
                    return;
                }
                if self.switcher_click(x) {
                    return;
                }
                if self.bluetooth.is_some() && x >= w - self.right_w() - 6 && x < w - self.right_w() + panel::BT_W {
                    self.launch(&["settings", "Bluetooth"]);
                    return;
                }
                if self.battery.is_some() && x >= w - self.right_w() - 6 {
                    self.launch(&["settings", "Power"]);
                    return;
                }
                if self.is_modern() {
                    return;
                }
                if x < self.tasks_left() {
                    let k = (x - BUTTON_W - 8) / QUICK_W;
                    if let Some(q) = QUICK.get(k as usize) {
                        self.launch(&[q.0]);
                    }
                    return;
                }
                let at = (x - self.tasks_left()) / self.task_width().max(1);
                if let Some(&i) = self.tasks().get(at as usize) {
                    self.task_click(i);
                }
            }
            return;
        }
        self.settle = None;
        if let Some((i, edges)) = self.edge_hit(x, y) {
            self.raise(i);
            let w = &self.windows[self.windows.len() - 1];
            let (ww, wh) = Self::size_of(&w.surface);
            self.resize = Some(Resize { surface: w.surface.clone(), edges, from: (x, y), start: (w.x, w.y, ww, wh), asked: (ww, wh) });
            return;
        }
        let Some((i, title)) = self.window_at(x, y) else {
            if code == 0x111 {
                self.popup = Some(Popup::Desktop(x, y));
                return;
            }
            // A double click on a desktop icon starts it.
            if let Some(k) = self.icon_at(x, y) {
                if self.clicked_icon.is_some_and(|(j, t)| j == k && t.elapsed().as_millis() < 600) {
                    self.clicked_icon = None;
                    let open = self.desktop_items().swap_remove(k).open;
                    self.launch(&open.iter().map(String::as_str).collect::<Vec<_>>());
                } else {
                    self.clicked_icon = Some((k, Instant::now()));
                }
            }
            return;
        };
        self.raise(i);
        let top = self.windows.len() - 1;
        let (ww, _) = Self::size_of(&self.windows[top].surface);
        let w = &self.windows[top];
        if title {
            // Close, maximize and minimize, from the right.
            match (w.x + ww - 1 - x) / TITLE_H {
                0 => w.toplevel.close(),
                1 if !w.fixed => self.toggle_maximized(top),
                1 => self.minimize(top),
                2 if !w.fixed => self.minimize(top),
                _ => {
                    let double = self.last_title.is_some_and(|t| t.elapsed().as_millis() < 500);
                    self.last_title = (!double).then(Instant::now);
                    if double {
                        self.toggle_maximized(top);
                    } else {
                        let w = &mut self.windows[top];
                        let mut grab = (x - w.x, y - w.y);
                        if self.touch && w.restore.is_some() {
                            // A finger waits to see whether this is a drag at all.
                            self.drag = Some((w.surface.clone(), grab.0, grab.1));
                            self.tear = Some((x, y));
                        } else if let Some((_, _, width, height)) = w.restore.take() {
                            // Dragging a maximized window gives it its old size back.
                            grab.0 = width / 2;
                            self.drag = Some((w.surface.clone(), grab.0, grab.1));
                            self.ask_size(top, width, height);
                        } else {
                            self.drag = Some((w.surface.clone(), grab.0, grab.1));
                        }
                    }
                }
            }
            return;
        }
        self.pointer_moved();
        self.held = true;
        self.send_button(code, true);
    }

    fn send_button(&mut self, code: u32, down: bool) {
        let (serial, time) = (self.serial(), self.time());
        let Some(s) = self.inside.as_ref().filter(|s| s.is_alive()) else { return };
        let state = if down { wl_pointer::ButtonState::Pressed } else { wl_pointer::ButtonState::Released };
        for p in self.pointers.iter().filter(|p| p.id().same_client_as(&s.id())) {
            p.button(serial, time, code, state);
            frame(p);
        }
    }

    fn key(&mut self, code: u32, down: bool) {
        // Modifier bits as in the keymap: Shift 1, Lock 2, Control 4, Mod1 (Alt) 8, Mod4 (Super) 64.
        let bit = match code {
            42 | 54 => 1,
            29 | 97 => 4,
            56 | 100 => 8,
            125 | 126 => 64,
            _ => 0,
        };
        let before = (self.mods, self.locked);
        // The power button. At the login screen or the lock it only puts the machine to
        // sleep; on the desktop it asks, and pressed again it switches off.
        if code == 116 {
            if !down {
                return;
            }
            if self.greeting() || self.screen_locked {
                self.suspend();
            } else if self.popup == Some(Popup::Power) {
                self.popup = None;
                self.choose(Choice::ShutDown);
            } else {
                (self.menu, self.popup, self.dirty) = (false, Some(Popup::Power), true);
            }
            return;
        }
        // The brightness keys work everywhere, the login screen too: one may need to see it.
        if down && (code == 224 || code == 225) {
            self.brightness_key(code == 225);
            return;
        }
        if self.greeting() {
            if code == 42 || code == 54 {
                self.mods = if down { self.mods | 1 } else { self.mods & !1 };
            } else if code == 58 && down {
                self.locked ^= 2;
            } else if code == 69 && down {
                self.locked ^= 16;
            } else if down {
                // Leaving for the console is for the login screen only, never past a lock.
                if code == 14 && self.mods & 12 == 12 && !self.screen_locked {
                    self.quit = true;
                    return;
                }
                let choice = self.greeter.key(&bytes_for(code, self.mods, self.locked, false));
                self.choose(choice);
                self.mods &= 1;
            }
            return;
        }
        if down && bit == 0 {
            self.refresh_selection();
        }
        if down {
            self.mods |= bit;
            if code == 58 {
                self.locked ^= 2;
                self.show_osd(Osd::Caps(self.locked & 2 != 0));
            }
            if code == 69 {
                self.locked ^= 16;
                self.show_osd(Osd::Num(self.locked & 16 != 0));
            }
        } else {
            self.mods &= !bit;
        }
        if down {
            // Ctrl+Alt+Backspace leaves the desktop; Super opens the menu.
            if code == 14 && self.mods & 12 == 12 {
                self.quit = true;
                return;
            }
            // The user's own shortcuts come first, so that they can take over a usual one.
            if let Some(action) = crate::shortcuts::find(&self.ext.shortcuts, self.mods, code).map(|s| s.action.clone()) {
                (self.menu, self.popup, self.dirty) = (false, None, true);
                if crate::session::APPS.contains(&action.as_str()) {
                    self.launch(&[&action]);
                } else {
                    self.launch(&["term", &action]);
                }
                return;
            }
            // The usual shortcuts: a terminal, the files, the task manager.
            let app = match code {
                20 if self.mods & 12 == 12 => Some("term"),
                18 if self.mods & 64 != 0 => Some("files"),
                1 if self.mods & 5 == 5 => Some("tasks"),
                _ => None,
            };
            if let Some(app) = app {
                // Super alone opened the menu as it went down.
                (self.menu, self.popup, self.dirty) = (false, None, true);
                self.launch(&[app]);
                return;
            }
            // Ctrl+Alt+Shift+R: record the screen, or stop.
            if code == 19 && self.mods & 13 == 13 {
                self.toggle_recording();
                return;
            }
            // Super+Space or Alt+Space: find a program; Super+.: a symbol.
            if code == 57 && self.mods & 72 != 0 {
                self.toggle_search(false);
                return;
            }
            if code == 52 && self.mods & 64 != 0 {
                self.toggle_search(true);
                return;
            }
            if self.popup == Some(Popup::Search) {
                let typed = String::from_utf8_lossy(&bytes_for(code, self.mods, self.locked, false)).into_owned();
                if self.search_key(code, &typed) {
                    return;
                }
            }
            // Super+Tab: all windows at once. Super+A: quick settings.
            if code == 15 && self.mods & 64 != 0 {
                self.toggle_overview();
                return;
            }
            if code == 30 && self.mods & 64 != 0 {
                self.menu = false;
                self.open_quick();
                return;
            }
            if code == 1 && self.close_overview() {
                self.dirty = true;
                return;
            }
            // Workspaces, window placing, and the clipboard history.
            if self.desk_key(code) || self.tile_key(code) || self.clips_key(code) {
                return;
            }
            // Alt+Tab chooses among the windows of the workspace, Alt+F4 closes one.
            if code == 15 && self.mods & 8 != 0 {
                self.alt_tab(self.mods & 1 != 0);
                return;
            }
            if code == 1 && self.ext.desks.switching.is_some() {
                (self.ext.desks.switching, self.dirty) = (None, true);
                return;
            }
            if code == 62 && self.mods & 8 != 0 {
                if let Some(w) = self.windows.iter().find(|w| self.focus.as_ref() == Some(&w.surface)) {
                    w.toplevel.close();
                }
                return;
            }
            // The microphone key, and the keys of the keyboard's own light.
            if code == keyleds::MICMUTE {
                self.mic_mute_key();
                return;
            }
            if matches!(code, keyleds::KBD_TOGGLE..=keyleds::KBD_UP) {
                self.backlight_key(code);
                return;
            }
            // The volume keys: mute, quieter, louder.
            if let 113..=115 = code {
                self.volume_key(code);
                return;
            }
            // Play, pause, next and so on (a keyboard's or earbuds') go to the media player
            // even when another window has the keyboard, but not away from a browser.
            if matches!(code, 163..=166 | 200 | 201) && self.media_key(code) {
                return;
            }
            // Super+L locks, PrintScreen saves the screen, with Shift a part of it.
            if code == 38 && self.mods & 64 != 0 {
                self.lock_screen();
                self.mods = 0;
                return;
            }
            if code == 99 {
                if self.mods & 1 != 0 {
                    self.selecting = Some(None);
                    self.notify("Drag over the part to save (Esc cancels)".into());
                } else {
                    self.shot = Some(ui::Rect { x: 0, y: 0, w: self.screen.0, h: self.screen.1 });
                    self.dirty = true;
                }
                return;
            }
            if code == 1 && self.selecting.is_some() {
                (self.selecting, self.dirty) = (None, true);
                return;
            }
            if code == 125 {
                if self.menu {
                    self.menu = false;
                } else {
                    self.open_menu();
                }
                self.popup = None;
                self.dirty = true;
                return;
            }
            if code == 1 && self.popup.is_some() {
                (self.popup, self.dirty) = (None, true);
                return;
            }
            if code == 1 && self.menu {
                self.menu = false;
                self.dirty = true;
                return;
            }
            // Keys go to the open menu: arrows, Enter, and typing to find an entry.
            if self.menu && self.mods & 8 == 0 {
                let typed = String::from_utf8_lossy(&bytes_for(code, self.mods, self.locked, false)).into_owned();
                self.menu_key(code, &typed, self.mods & 4 != 0);
                self.dirty = true;
                return;
            }
        }
        // Letting Alt go ends Alt+Tab. When the keyboard moves, the new window is told what
        // is held as it gets it.
        if !down && bit == 8 && self.mods & 8 == 0 && self.switch_done() {
            return;
        }
        let (serial, time) = (self.serial(), self.time());
        let Some(s) = self.focus.as_ref().filter(|s| s.is_alive()) else { return };
        let state = if down { wl_keyboard::KeyState::Pressed } else { wl_keyboard::KeyState::Released };
        for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&s.id())) {
            if before != (self.mods, self.locked) {
                k.modifiers(serial, self.mods, 0, self.locked, 0);
            }
            k.key(serial, time, code, state);
        }
    }

    fn input(&mut self, event: Event) {
        let (w, h) = self.screen;
        match event {
            Event::Move { dx, dy } => {
                let (alone, dirty) = (self.pointer_alone(), self.dirty);
                self.touch = false;
                self.pointer = ((self.pointer.0 + dx).clamp(0, w - 1), (self.pointer.1 + dy).clamp(0, h - 1));
                self.moved(alone, dirty);
            }
            Event::Place { x, y, touch } => {
                let (alone, dirty) = (self.pointer_alone(), self.dirty);
                self.touch = touch;
                if let Some(x) = x {
                    self.pointer.0 = (x * (w - 1) as f64) as i32;
                }
                if let Some(y) = y {
                    self.pointer.1 = (y * (h - 1) as f64) as i32;
                }
                if self.press.is_some() {
                    self.finger_moved();
                } else {
                    self.moved(alone, dirty);
                }
            }
            Event::Button { code, down, touch } => {
                self.touch = touch;
                // The on-screen keyboard first: a finger on it is no gesture for a window.
                if self.osk_button(code, down) {
                    return;
                }
                if touch && code == 0x110 {
                    self.finger(down);
                } else {
                    self.button(code, down);
                }
            }
            // Clients repeat held keys themselves.
            Event::Key { code, down, repeat } => {
                if !repeat {
                    self.key(code, down);
                }
            }
            Event::Lid { closed } => self.lid_closed = closed,
            // Three fingers across the touchpad: a swipe to the left brings the next workspace, as the content moves with the fingers.
            Event::Swipe(way) => {
                let to = workspace::step(self.ext.desks.current, -way);
                if to != self.ext.desks.current {
                    self.switch_desk(to, None);
                }
            }
            Event::Wheel(steps) => {
                self.touch = false;
                self.wheel(steps * 120, 0);
            }
            Event::Scroll { down, right } => {
                self.touch = false;
                self.wheel(down, right);
            }
        }
    }

    /// The wheel moved, in 120ths of a notch.
    fn wheel(&mut self, down: i32, right: i32) {
        // The desktop's own lists move by whole notches; fine wheels add up to them.
        let steps = notches(&mut self.wheel_rest, down);
        // Over the speaker or an open popup, the wheel belongs to the panel.
        if steps != 0 && (self.grid_wheel(steps) || self.panel_wheel(steps)) {
            self.dirty = true;
            return;
        }
        let (x, y) = self.pointer;
        if self.menu || self.popup.is_some() || self.on_shell(x, y) {
            return;
        }
        let time = self.time();
        if let Some(s) = self.inside.as_ref().filter(|s| s.is_alive()) {
            for p in self.pointers.iter().filter(|p| p.id().same_client_as(&s.id())) {
                for (axis, v120) in [(wl_pointer::Axis::VerticalScroll, down), (wl_pointer::Axis::HorizontalScroll, right)] {
                    if v120 == 0 {
                        continue;
                    }
                    if p.version() >= 8 {
                        p.axis_value120(axis, v120);
                    }
                    p.axis(time, axis, v120 as f64 * 15.0 / 120.0);
                }
                frame(p);
            }
        }
    }

    /// A finger touched or left the screen. On a title bar, an edge, the panel or a menu
    /// it acts at once, as a mouse button; on a window's contents or the desktop it waits
    /// to become a tap, a scroll, a drag or a long press.
    fn finger(&mut self, down: bool) {
        let (x, y) = self.pointer;
        if !down {
            let Some(p) = self.press.take() else { return self.button(0x110, false) };
            match p.gesture {
                touch::Gesture::Pending => {
                    self.click_at(p.at, 0x110);
                    self.osk_tapped(p.at);
                }
                touch::Gesture::Drag => self.button(0x110, false),
                touch::Gesture::Scroll | touch::Gesture::Long => {}
            }
            return;
        }
        let waits = !self.greeting()
            && self.selecting.is_none()
            && !self.menu
            && self.popup.is_none()
            && !self.on_shell(x, y)
            && self.edge_hit(x, y).is_none()
            && self.window_at(x, y).is_none_or(|(_, title)| !title);
        if !waits {
            return self.button(0x110, true);
        }
        // Tell the window where the finger is, so that a scroll goes to it.
        self.pointer_moved();
        self.press = Some(touch::Press::new((x, y)));
    }

    /// A press and a release of a button at a place, as a finger's tap or long press.
    fn click_at(&mut self, at: (i32, i32), code: u32) {
        self.pointer = at;
        self.pointer_moved();
        self.button(code, true);
        self.button(code, false);
    }

    /// The finger moved while it was not yet known what it means, or while it scrolls.
    fn finger_moved(&mut self) {
        let (x, y) = self.pointer;
        let Some(p) = self.press.as_mut() else { return };
        if p.gesture == touch::Gesture::Pending {
            p.gesture = touch::classify(x - p.at.0, y - p.at.1, p.when.elapsed().as_millis());
            match p.gesture {
                touch::Gesture::Drag => {
                    // A drag sideways is a mouse drag: press where the finger went down.
                    let at = p.at;
                    self.pointer = at;
                    self.pointer_moved();
                    self.button(0x110, true);
                    self.pointer = (x, y);
                }
                touch::Gesture::Long => {
                    let at = p.at;
                    self.click_at(at, 0x111);
                    return;
                }
                _ => {}
            }
        }
        let Some(p) = self.press.as_mut() else { return };
        match p.gesture {
            touch::Gesture::Scroll => {
                p.travel += y - p.last;
                p.last = y;
                let (steps, rest) = touch::wheel_steps(p.travel);
                p.travel = rest;
                // The pointer stays with the window being scrolled, as the finger does.
                self.dirty = true;
                if steps != 0 {
                    self.wheel(steps * 120, 0);
                }
            }
            touch::Gesture::Drag => self.pointer_moved(),
            _ => self.dirty = true,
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
        self.follow_resize();
        self.osk_tick();
        self.desk_tick();
        self.clip_tick();
        self.portal_tick();
        self.update_tick();
        self.privacy_tick();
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
        let wait = if self.fade.is_some() { wait.min(16) } else if self.starting.is_some() { wait.min(120) } else { wait };
        let wait = if self.recording.is_some() { wait.min(100) } else { wait };
        let wait = if self.frames_due { wait.min(FRAME.saturating_sub(self.framed.elapsed()).as_millis() as i32 + 1) } else { wait };
        let wait = match self.osd {
            Some((_, since)) => wait.min(OSD_TIME.saturating_sub(since.elapsed()).as_millis() as i32 + 10),
            None => wait,
        };
        self.osk_wait().map_or(wait, |k| k.min(wait)).min(self.desk_wait_ms())
    }

    fn draw(&mut self, c: &mut Canvas) {
        ui::forget_spots();
        ui::set_pointer(self.pointer, self.left_down);
        let w = self.screen.0;
        let home = self.session.as_ref().map(|x| x.user.home.as_str());
        let chosen = crate::wallpaper::Choice::parse(&setting(home, "background=").unwrap_or_default());
        // A window over the whole desktop hides the picture, the icons and what is under
        // it: they are not drawn at all.
        let cover = if self.greeting() { None } else { self.cover() };
        if cover.is_none() {
            self.backdrop.draw(c, chosen, self.session.as_ref());
        }
        if self.greeting() {
            // With the on-screen keyboard up, the login screen fits into what is left above it.
            let free = self.osk_free().1;
            self.greeter.draw(&mut Canvas { px: &mut c.px[..(w * free) as usize], w, h: free }, &self.clock, self.locked & 2 != 0);
            self.draw_osk(c);
            self.draw_osd(c);
        self.draw_notes(c);
            self.draw_remote(c);
            self.draw_software_pointer(c);
            return;
        }
        let items = if cover.is_none() { self.desktop_items() } else { Vec::new() };
        if cover.is_some() {
            // Behind the rounded corners of the window's title bar.
            c.fill(0, self.top_inset(), w, TITLE_H, ui::BORDER);
        }
        for (k, item) in items.iter().enumerate() {
            let (x, y) = self.icon_place(k);
            let (label, kind) = (item.label.as_str(), item.kind);
            if self.clicked_icon.is_some_and(|(j, _)| j == k) {
                c.round(x + 4, y, ICON_W - 8, ICON_H - 6, 6, 0x4a5a40);
            }
            ui::icon(c, kind, x + 22, y + 4, 40);
            let lx = x + (ICON_W - crate::canvas::text_width(label)) / 2;
            c.text(lx + 1, y + 50, label, 0x000000);
            c.text(lx, y + 49, label, 0xffffff);
        }
        for win in self.windows.iter().skip(cover.unwrap_or(0)).filter(|w| !w.minimized && w.desk == self.ext.desks.current) {
            let (iw, ih) = Self::size_of(&win.surface);
            if iw == 0 {
                continue;
            }
            // Under the window being dragged to an edge: where letting go would put it.
            if let Some(side) = self.snap.filter(|_| !win.fixed && self.drag.as_ref().is_some_and(|d| d.0 == win.surface)) {
                tint(c, self.snap_area(side), ui::ACCENT, 80);
            }
            let active = self.focus.as_ref() == Some(&win.surface);
            let (x, y) = (win.x, win.y - TITLE_H);
            c.shadow(x, y, iw, ih + TITLE_H, if active { 14 } else { 8 });
            let bar = if active { 0x2b2b2b } else { 0x353535 };
            c.round(x - 1, y - 1, iw + 2, ih + TITLE_H + 2, 9, if active { 0x5a5a5a } else { ui::BORDER });
            c.round(x, y, iw, TITLE_H + 8, 8, bar);
            c.fill(x, y + TITLE_H - 1, iw, 1, 0x232323);
            let buttons = if win.fixed { 2 } else { 3 };
            let room = ((iw - 2 * buttons * TITLE_H - 16) / glyph_w()).max(0) as usize;
            let title = ui::clip(&win.title, room);
            let tx = x + (iw - crate::canvas::text_width(&title)) / 2;
            c.text(tx, y + 5, &title, if active { 0xdadada } else { 0x8a8a8a });
            // Close, maximize, minimize from the right; round, as in Mint-Y.
            let cell = |k: i32| (x + iw - (k + 1) * TITLE_H + TITLE_H / 2, y + TITLE_H / 2);
            let under = |k: i32| {
                let (cx, cy) = cell(k);
                (self.pointer.0 - cx).abs() < TITLE_H / 2 && (self.pointer.1 - cy).abs() < TITLE_H / 2
            };
            let (cx, cy) = cell(0);
            let pressed = self.left_down;
            let close = if under(0) && pressed { 0x9c3b3b } else if under(0) { ui::WARN } else if active { ui::ACCENT } else { 0x5a5a5a };
            c.circle(cx, cy, 8, close);
            for d in -3..=3 {
                c.fill(cx + d, cy + d, 2, 2, 0x2b2b2b);
                c.fill(cx + d, cy - d - 1, 2, 2, 0x2b2b2b);
            }
            let others: &[(i32, bool)] = if win.fixed { &[(1, false)] } else { &[(1, true), (2, false)] };
            for &(k, maximize) in others {
                let (cx, cy) = cell(k);
                let back = if pressed { 0x222222 } else { 0x4a4a4a };
                if under(k) {
                    c.circle(cx, cy, 9, back);
                }
                let mark = if active { 0xc8c8c8 } else { 0x7a7a7a };
                if maximize {
                    c.fill(cx - 4, cy - 4, 9, 9, mark);
                    c.fill(cx - 3, cy - 2, 7, 6, if under(k) { back } else { bar });
                } else {
                    c.fill(cx - 4, cy + 2, 9, 2, mark);
                }
            }
            self.draw_window(c, &win.surface, win.x, win.y);
            if !win.fixed && win.restore.is_none() {
                for k in 0..3 {
                    c.fill(win.x + iw - 4 - k * 4, win.y + ih - 3, 2, 2, 0x7a7a7a);
                    c.fill(win.x + iw - 3, win.y + ih - 4 - k * 4, 2, 2, 0x7a7a7a);
                }
            }
        }
        self.draw_popups(c);
        let (top, modern) = (self.bar_top(), self.is_modern());
        self.backdrop.glass(c, ui::Rect { x: 0, y: top, w, h: PANEL_H }, 0, 0x2f2f2f, 218);
        c.fill(0, if modern { PANEL_H - 1 } else { top }, w, 1, 0x454545);
        let on_menu = self.menu || (self.on_bar(self.pointer.1) && self.pointer.0 < self.start_w());
        if on_menu {
            c.round(4, top + 4, self.start_w() - 8, PANEL_H - 8, 4, 0x474747);
        }
        if modern {
            c.text((self.start_w() - crate::canvas::text_width("Activities")) / 2, top + 9, "Activities", 0xdadada);
        } else {
            // The Mint leaf: a green disc with a white bar.
            c.circle(20, top + PANEL_H / 2, 9, ui::ACCENT);
            c.fill(16, top + 12, 3, 11, 0xffffff);
            c.fill(16, top + 20, 9, 3, 0xffffff);
            c.text(34, top + 9, "Menu", 0xdadada);
            for (k, (_, kind)) in QUICK.iter().enumerate() {
                let x = BUTTON_W + 8 + k as i32 * QUICK_W;
                if self.pointer.1 >= top && self.pointer.0 >= x && self.pointer.0 < x + QUICK_W - 4 {
                    c.round(x, top + 4, QUICK_W - 4, PANEL_H - 8, 4, 0x474747);
                }
                ui::icon(c, kind, x + 5, top + 7, 20);
            }
            let task = self.task_width();
            for (k, i) in self.tasks().into_iter().enumerate() {
                let win = &self.windows[i];
                let x = self.tasks_left() + k as i32 * task;
                let active = self.focus.as_ref() == Some(&win.surface);
                if active {
                    c.round(x, top + 4, task - 6, PANEL_H - 8, 4, 0x474747);
                    c.fill(x + 4, top + PANEL_H - 6, task - 14, 2, ui::ACCENT);
                } else if !win.minimized {
                    c.round(x, top + 4, task - 6, PANEL_H - 8, 4, 0x3a3a3a);
                }
                if task >= 60 {
                    ui::icon(c, shell::window_icon(&win.title), x + 6, top + 8, 18);
                }
                let left = if task >= 60 { 28 } else { 8 };
                let title = ui::clip(&win.title, ((task - left - 12) / glyph_w()).max(0) as usize);
                c.text(x + left, top + 9, &title, if win.minimized { 0x8a8a8a } else { 0xdadada });
            }
        }
        self.draw_recording(c);
        if self.awake {
            c.circle(self.bell_x() - 8, top + PANEL_H / 2, 4, ui::NOTE);
        }
        let hover = |from: i32, to: i32| self.on_bar(self.pointer.1) && self.pointer.0 >= from && self.pointer.0 < to;
        if !modern {
            let lit = hover(w - CORNER, w);
            c.fill(w - CORNER, top + 1, 1, PANEL_H - 1, 0x5a5a5a);
            if lit {
                c.fill(w - CORNER + 1, top + 1, CORNER - 1, PANEL_H - 1, 0x6a6a6a);
            }
        }
        let (clock, link) = (self.clock_x(), self.link_w());
        if hover(clock, clock + 50) {
            c.round(clock - 2, top + 4, 50, PANEL_H - 8, 4, 0x474747);
        }
        // The icon of an open popup stays lit, as it does under the pointer.
        let open = |p: Popup| self.popup.is_some_and(|q| std::mem::discriminant(&q) == std::mem::discriminant(&p));
        if hover(w - link - SOUND_W - 6, w - link - 6) || open(Popup::Volume(0, false)) {
            c.round(w - link - SOUND_W + 4, top + 4, SOUND_W - 12, PANEL_H - 8, 4, 0x474747);
        }
        if hover(w - link - 6, w - link + LINK_W - 50 - BELL_W) || open(Popup::Network) {
            c.round(w - link - 4, top + 4, LINK_W - 48 - BELL_W, PANEL_H - 8, 4, 0x474747);
        }
        let bell = self.bell_x();
        if hover(bell, clock) || open(Popup::Notes) {
            c.round(bell, top + 4, BELL_W - 2, PANEL_H - 8, 4, 0x474747);
        }
        draw_bell(c, bell + 7, top + 8, self.history.quiet, self.history.unread() > 0);
        c.text(clock + 40 - crate::canvas::text_width(&self.clock), top + 9, &self.clock, 0xdadada);
        self.draw_switcher(c);
        if let Some((level, charging)) = self.battery {
            // A battery outline filled to its charge; red when low.
            let bx = w - self.right_w() + 4 + if self.bluetooth.is_some() { panel::BT_W } else { 0 };
            let colour = if level <= 15 && !charging { 0xd25454 } else { 0xdadada };
            c.round(bx, top + 10, 24, 14, 2, colour);
            c.fill(bx + 2, top + 12, 20, 10, 0x2f2f2f);
            c.fill(bx + 24, top + 14, 3, 6, colour);
            c.fill(bx + 3, top + 13, (18 * level as i32 / 100).max(1), 8, if charging { ui::ACCENT } else { colour });
            let label = format!("{}%{}", level, if charging { "+" } else { "" });
            c.text(bx + 31, top + 9, &label, 0xdadada);
        }
        if let Some(on) = self.bluetooth {
            panel::draw_bluetooth(c, w - self.right_w() + 8, top + 9, on);
        }
        // Network: WiFi bars lit by the signal, or a wired plug; the warning colour when
        // joined but the router does not answer, red when offline.
        let nx = w - link;
        let colour = match self.link {
            panel::Link::Wifi | panel::Link::Wired => 0xdadada,
            panel::Link::NoRouter => ui::NOTE,
            panel::Link::Connecting => ui::DIM,
            panel::Link::Offline => 0xd87878,
        };
        if self.link == panel::Link::Wired {
            // Three boxes joined, as wired networks are drawn.
            c.fill(nx + 6, top + 8, 9, 7, colour);
            c.fill(nx + 10, top + 15, 1, 4, colour);
            c.fill(nx + 2, top + 18, 17, 1, colour);
            c.fill(nx + 2, top + 18, 1, 3, colour);
            c.fill(nx + 18, top + 18, 1, 3, colour);
            c.fill(nx, top + 21, 6, 5, colour);
            c.fill(nx + 15, top + 21, 6, 5, colour);
        } else {
            let lit = match self.link {
                panel::Link::Wifi | panel::Link::NoRouter => self.signal.map_or(4, panel::bars),
                _ => 0,
            };
            for b in 0..4 {
                c.fill(nx + b * 5, top + 23 - b * 4, 3, 4 + b * 4, if b < lit { colour } else { 0x5a5a5a });
            }
        }
        c.text(nx + 24, top + 9, self.link.label(), colour);
        // Sound: a speaker.
        let sx = w - link - SOUND_W + 14;
        c.fill(sx, top + 13, 4, 8, 0xdadada);
        for k in 0..6 {
            c.fill(sx + 4 + k, top + 13 - k, 1, 8 + 2 * k, 0xdadada);
        }
        c.fill(sx + 13, top + 12, 2, 10, 0xdadada);
        c.fill(sx + 17, top + 9, 2, 16, 0xdadada);
        if self.dock_visible() {
            self.draw_dock(c);
        }
        self.draw_fullscreen(c);
        self.draw_overview(c);
        self.draw_osk(c);
        if self.menu {
            self.draw_menu(c);
        }
        if let Some(p) = self.popup {
            self.draw_popup(c, p);
        }
        if let Some(start) = self.selecting {
            self.draw_selection(c, start);
        }
        self.draw_desk_label(c);
        self.draw_alt_tab(c);
        self.draw_starting(c);
        self.draw_osd(c);
        self.draw_notes(c);
        self.draw_portal(c);
        self.draw_update(c);
        self.draw_privacy(c);
        self.draw_tip(c);
        self.draw_drag(c);
        self.draw_remote(c);
        self.draw_software_pointer(c);
    }

    fn draw_popup(&self, c: &mut Canvas, p: Popup) {
        let r = self.popup_rect(p);
        c.shadow(r.x, r.y, r.w, r.h, 10);
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 7, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, 6, 0x2f2f2f);
        let centre = |c: &mut Canvas, y: i32, text: &str, colour: u32| c.text(r.x + (r.w - crate::canvas::text_width(&text)) / 2, y, text, colour);
        let hover = |x: i32, y: i32, w: i32, h: i32| self.pointer.0 >= x && self.pointer.0 < x + w && self.pointer.1 >= y && self.pointer.1 < y + h;
        match p {
            Popup::Calendar(year, month) => {
                let (ty, tm, td) = panel::today();
                centre(c, r.y + 12, &panel::long_date(ty, tm, td), ui::TEXT);
                c.fill(r.x + 10, r.y + 34, r.w - 20, 1, 0x454545);
                // The month, with arrows to the others.
                for (ax, mark) in [(r.x + 10, '<'), (r.x + r.w - 34, '>')] {
                    if hover(ax, r.y + 40, 24, 24) {
                        c.round(ax, r.y + 40, 24, 24, 4, 0x474747);
                    }
                    c.glyph(ax + 8, r.y + 44, mark, ui::TEXT, true);
                }
                centre(c, r.y + 44, &format!("{} {}", panel::MONTHS[month as usize - 1], year), ui::TEXT);
                let (cell_w, cell_h, gx, gy) = (34, 26, r.x + 15, r.y + 74);
                for (k, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
                    c.text(gx + k as i32 * cell_w + 9, gy, d, if k >= 5 { 0xb07878 } else { ui::DIM });
                }
                for (k, day) in panel::month_grid(year, month).iter().enumerate() {
                    let Some(day) = day else { continue };
                    let (cx, cy) = (gx + (k % 7) as i32 * cell_w, gy + 22 + (k / 7) as i32 * cell_h);
                    let today = (year, month, *day) == (ty, tm, td);
                    if today {
                        c.round(cx + 3, cy - 3, cell_w - 6, cell_h - 4, 4, ui::ACCENT);
                    }
                    let text = day.to_string();
                    let colour = if today { 0xffffff } else if k % 7 >= 5 { 0xd0a0a0 } else { ui::TEXT };
                    c.text(cx + (cell_w - crate::canvas::text_width(&text)) / 2, cy + 2, &text, colour);
                }
                self.draw_clock_tools(c, r);
            }
            Popup::Volume(level, muted) => {
                c.text(r.x + 16, r.y + 12, "Volume", ui::TEXT);
                let value = if muted { format!("{}% muted", level) } else { format!("{}%", level) };
                c.text(r.x + r.w - 16 - crate::canvas::text_width(&value), r.y + 12, &value, ui::DIM);
                // The slider: a track, the part up to the level, and a knob big enough to see
                // under a finger.
                let (tx, tw, ty) = (r.x + 20, r.w - 40, r.y + 57);
                c.round(tx, ty, tw, 6, 3, 0x474747);
                let filled = tw * level as i32 / 100;
                c.round(tx, ty, filled.max(6), 6, 3, if muted { 0x6a6a6a } else { ui::ACCENT });
                c.circle(tx + filled, ty + 3, 10, if self.sliding { 0xffffff } else { 0xdadada });
                let mute = mute_rect(r);
                ui::button(c, mute, if muted { "Unmute" } else { "Mute" }, if hover(mute.x, mute.y, mute.w, mute.h) { 0x5a5a5a } else { ui::BUTTON });
                c.text(mute.x + mute.w + 14, mute.y + 8, "wheel: +/-5", ui::DIM);
            }
            Popup::Network => self.draw_network(c, r),
            Popup::Notes => self.draw_history(c, r),
            Popup::Clips => self.draw_clips(c, r),
            Popup::Task(id, _) => self.draw_task_menu(c, id, r),
            Popup::Quick(level, muted) => self.draw_quick(c, (level, muted), r),
            Popup::Search => self.draw_search(c, r),
            Popup::Power => {
                c.round(r.x, r.y, r.w, r.h, 6, ui::BACK);
                for (i, label) in POWER_MENU.into_iter().enumerate() {
                    let row = ui::Rect { x: r.x + 4, y: r.y + 4 + i as i32 * ITEM_H, w: r.w - 8, h: ITEM_H };
                    c.text(row.x + 10, row.y + (ITEM_H - 16) / 2, label, ui::TEXT);
                    ui::spot(row, ui::Cursor::Hand);
                }
            }
            Popup::Desktop(..) => {
                for (k, label) in DESKTOP_MENU.iter().enumerate() {
                    let y = r.y + 4 + k as i32 * ITEM_H;
                    if hover(r.x, y, r.w, ITEM_H) {
                        c.round(r.x + 4, y + 1, r.w - 8, ITEM_H - 2, 4, ui::SELECT);
                    }
                    let kind = ["term", "folder", "view", "monitor", "settings"][k];
                    ui::icon(c, kind, r.x + 10, y + 4, 20);
                    c.text(r.x + 40, y + (ITEM_H - GLYPH_H) / 2, label, ui::TEXT);
                }
            }
        }
    }

    /// The network popup: the daemon's status, signal and addresses, the networks in range,
    /// and the ways on to the Network application and Settings.
    fn draw_network(&self, c: &mut Canvas, r: ui::Rect) {
        let v = &self.wifi;
        let hover = |x: i32, y: i32, w: i32, h: i32| self.pointer.0 >= x && self.pointer.0 < x + w && self.pointer.1 >= y && self.pointer.1 < y + h;
        let room = |px: i32| (px / glyph_w()).max(0) as usize;
        let warn = self.link == panel::Link::NoRouter;
        c.text(r.x + 16, r.y + 12, &ui::clip(&v.status, room(r.w - 32)), if warn { ui::NOTE } else { ui::TEXT });
        // Below it, signal and addresses; the last thing asked takes the last line.
        let message = (!v.message.is_empty()).then_some((v.message.as_str(), ui::NOTE));
        let shown = v.info.iter().take(if message.is_some() { 2 } else { 3 }).map(|l| (l.as_str(), ui::DIM)).chain(message);
        for (k, (line, colour)) in shown.enumerate() {
            c.text(r.x + 16, r.y + 34 + k as i32 * 20, &ui::clip(line, room(r.w - 32)), colour);
        }
        c.fill(r.x + 10, r.y + NET_HEAD - 3, r.w - 20, 1, 0x454545);
        let hy = r.y + NET_HEAD;
        c.text(r.x + 16, hy + 8, "Networks", ui::TEXT);
        let again = ui::Rect { x: r.x + r.w - 116, y: hy + 3, w: 104, h: POP_ROW - 6 };
        if v.scanning() {
            c.text(again.x + 4, hy + 8, "Scanning...", ui::DIM);
        } else {
            ui::button(c, again, "Rescan", if hover(again.x, again.y, again.w, again.h) { 0x5a5a5a } else { ui::BUTTON });
        }
        let ly = r.y + NET_LIST;
        if v.found.is_empty() {
            c.text(r.x + 16, ly + 8, if v.scanning() { "Looking for networks..." } else { "No networks to show" }, ui::DIM);
        }
        let current = v.current();
        for (k, f) in v.found.iter().skip(v.top).take(NET_ROWS as usize).enumerate() {
            let y = ly + k as i32 * POP_ROW;
            let here = current.as_deref() == Some(f.name.as_str());
            if hover(r.x, y, r.w, POP_ROW) {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, ui::SELECT);
            } else if here {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, 0x3d4a35);
            }
            for b in 0..4 {
                let lit = b < panel::bars(f.signal);
                c.fill(r.x + 14 + b * 5, y + 22 - b * 4, 3, 4 + b * 4, if lit { ui::TEXT } else { 0x5a5a5a });
            }
            // What clicking does shows on the right: in use, saved (joins), or its security
            // (opens the Network application to type the password).
            let (mark, mark_colour) = if here {
                ("connected", 0xa6be8d)
            } else if v.saved.contains(&f.name) {
                ("saved", ui::TEXT)
            } else {
                (f.security.as_str(), ui::DIM)
            };
            let mark_w = crate::canvas::text_width(&mark);
            c.text(r.x + r.w - 16 - mark_w, y + 8, mark, mark_colour);
            c.text(r.x + 44, y + 8, &ui::clip(&f.name, room(r.w - 44 - 26 - mark_w)), ui::TEXT);
        }
        // Where the rows shown are among all of them.
        let all = v.found.len() as i32;
        if all > NET_ROWS {
            let track = NET_ROWS * POP_ROW;
            c.fill(r.x + r.w - 5, ly + track * v.top as i32 / all, 3, track * NET_ROWS / all, 0x5a5a5a);
        }
        let ay = r.y + NET_ACTIONS;
        c.fill(r.x + 10, ay - 3, r.w - 20, 1, 0x454545);
        for (k, (label, kind)) in [("Other network...", "network"), ("Network settings", "settings")].into_iter().enumerate() {
            let y = ay + k as i32 * POP_ROW;
            if hover(r.x, y, r.w, POP_ROW) {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, ui::SELECT);
            }
            ui::icon(c, kind, r.x + 12, y + 6, 20);
            c.text(r.x + 44, y + 8, label, ui::TEXT);
        }
    }

    /// The notifications popup: a heading with the do-not-disturb switch, the notifications
    /// newest first with their time, and "Clear all".
    fn draw_history(&self, c: &mut Canvas, r: ui::Rect) {
        let hover = |b: ui::Rect| b.has(self.pointer.0, self.pointer.1);
        let room = |px: i32| (px / glyph_w()).max(0) as usize;
        let (quiet, clear) = self.notes_buttons(r);
        c.text(r.x + 16, r.y + 6 + (POP_ROW - GLYPH_H) / 2, "Notifications", ui::TEXT);
        // The switch: a track lit when on, with a knob at the side that is on.
        if hover(quiet) {
            c.round(quiet.x, quiet.y, quiet.w, quiet.h, 4, 0x474747);
        }
        c.text(quiet.x + 8, quiet.y + (POP_ROW - GLYPH_H) / 2, "Do not disturb", ui::TEXT);
        let (sx, sy) = (quiet.x + quiet.w - 40, quiet.y + 8);
        c.round(sx, sy, 32, 16, 8, if self.history.quiet { ui::ACCENT } else { 0x5a5a5a });
        c.circle(if self.history.quiet { sx + 24 } else { sx + 8 }, sy + 8, 6, 0xffffff);
        c.fill(r.x + 10, r.y + NOTE_LIST - 4, r.w - 20, 1, 0x454545);
        let ly = r.y + NOTE_LIST;
        if self.history.is_empty() {
            c.text(r.x + 16, ly + (POP_ROW - GLYPH_H) / 2, "No notifications", ui::DIM);
        }
        let time_w = 6 * glyph_w();
        for (k, note) in self.history.newest_first().skip(self.notes_top).take(NOTE_ROWS as usize).enumerate() {
            let y = ly + k as i32 * POP_ROW;
            if hover(ui::Rect { x: r.x, y, w: r.w, h: POP_ROW }) {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, 0x3a3a3a);
            }
            let ty = y + (POP_ROW - GLYPH_H) / 2;
            c.text(r.x + 14, ty, &note.time, ui::DIM);
            c.text(r.x + 14 + time_w, ty, &ui::clip(&note.text, room(r.w - 28 - time_w)), ui::TEXT);
        }
        // Where the rows shown are among all of them.
        let all = self.history.len() as i32;
        if all > NOTE_ROWS {
            let track = NOTE_ROWS * POP_ROW;
            c.fill(r.x + r.w - 5, ly + track * self.notes_top as i32 / all, 3, track * NOTE_ROWS / all, 0x5a5a5a);
        }
        c.fill(r.x + 10, clear.y - 5, r.w - 20, 1, 0x454545);
        let colour = if self.history.is_empty() { 0x3a3a3a } else if hover(clear) { 0x5a5a5a } else { ui::BUTTON };
        ui::button(c, clear, "Clear all", colour);
        if self.history.quiet {
            c.text(clear.x + clear.w + 14, clear.y + (POP_ROW - GLYPH_H) / 2, "kept here, not shown", ui::DIM);
        }
    }

    /// The volume or brightness just changed: an icon's name, a bar and the number.
    fn draw_osd(&self, c: &mut Canvas) {
        let Some((osd, _)) = self.osd else { return };
        let (name, level, value) = osd_text(osd);
        let (w, h) = (320, 40);
        let r = ui::Rect { x: (self.screen.0 - w) / 2, y: self.screen.1 - 120, w, h };
        c.shadow(r.x, r.y, r.w, r.h, 10);
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, h / 2 + 1, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, h / 2, 0x2f2f2f);
        c.text(r.x + 20, r.y + 12, name, 0xdadada);
        let bar = ui::Rect { x: r.x + 112, y: r.y + h / 2 - 3, w: 144, h: 6 };
        c.round(bar.x, bar.y, bar.w, bar.h, 3, ui::BUTTON);
        if level > 0 {
            c.round(bar.x, bar.y, (bar.w * level as i32 / 100).max(6), bar.h, 3, ui::ACCENT);
        }
        c.text(r.x + r.w - 20 - crate::canvas::text_width(&value), r.y + 12, &value, 0xdadada);
    }

    fn draw_notes(&self, c: &mut Canvas) {
        for (i, (text, _)) in self.notes.iter().enumerate() {
            let width = crate::canvas::text_width(&text) + 40;
            let r = ui::Rect { x: self.screen.0 - width - 12, y: self.top_inset() + 12 + i as i32 * 44, w: width, h: 36 };
            c.shadow(r.x, r.y, r.w, r.h, 8);
            c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 7, ui::BORDER);
            c.round(r.x, r.y, r.w, r.h, 6, 0x2f2f2f);
            c.circle(r.x + 15, r.y + r.h / 2, 5, ui::ACCENT);
            c.text(r.x + 28, r.y + 10, text, 0xdadada);
        }
    }

    /// Whether a click at this point of the desktop's own furniture does something.
    fn over_button(&self, x: i32, y: i32) -> bool {
        if self.greeting() || self.drag.is_some() || self.resize.is_some() || self.dragging() {
            return false;
        }
        if let Some(p) = self.popup {
            if self.popup_rect(p).has(x, y) {
                return matches!(p, Popup::Desktop(..)) || ui::spot_at(x, y).is_some_and(|s| s.1 == ui::Cursor::Hand);
            }
        }
        if self.menu {
            return self.menu_has_entry(x, y);
        }
        if self.is_modern() && self.dock().1.iter().any(|r| r.has(x, y)) {
            return true;
        }
        if !self.on_bar(y) {
            return false;
        }
        let status = x >= self.screen.0 - self.right_w() - 6;
        let clock = x >= self.bell_x() && x < self.clock_x() + 50;
        // The classic panel also has the shortcuts and the windows' buttons.
        let launchers = !self.is_modern() && x >= self.start_w() && x < self.tasks_left() + self.task_width() * self.tasks().len() as i32;
        x < self.start_w() || status || clock || launchers
    }

    fn draw_software_pointer(&self, c: &mut Canvas) {
        if !self.hw_cursor {
            self.draw_pointer(c, self.pointer);
        }
    }

    /// The pointer as it looks where it now is, drawn with its hot spot at `at`.
    fn draw_pointer(&self, c: &mut Canvas, at: (i32, i32)) {
        let (px, py) = self.pointer;
        // Over a window's edge, or resizing: a double arrow.
        let edges = match &self.resize {
            Some(r) => Some(r.edges),
            None if !self.held && self.drag.is_none() && self.press.is_none() => self.edge_hit(px, py).map(|e| e.1),
            None => None,
        };
        if let Some(e) = edges {
            if proto::draw_shape(c, at.0, at.1, touch::shape(e)) {
                return;
            }
        }
        if self.over_button(px, py) {
            return cursors::draw(c, at.0, at.1, &cursors::HAND, cursors::Turn::None);
        }
        if self.draw_cursor(c, at) {
            return;
        }
        cursors::draw(c, at.0, at.1, &cursors::ARROW, cursors::Turn::None);
    }

    /// Choosing a part of the screen to save: the rest is dimmed, with lines through the
    /// pointer and, once the button is down, the size of what is chosen.
    fn draw_selection(&self, c: &mut Canvas, start: Option<(i32, i32)>) {
        let (x, y) = self.pointer;
        let (w, h) = (c.w, c.h);
        let part = start.map(|(sx, sy)| ui::Rect { x: x.min(sx), y: y.min(sy), w: (x - sx).abs(), h: (y - sy).abs() });
        let keep = part.unwrap_or(ui::Rect { x: 0, y: 0, w: 0, h: 0 });
        for around in [
            ui::Rect { x: 0, y: 0, w, h: keep.y },
            ui::Rect { x: 0, y: keep.y + keep.h, w, h: h - keep.y - keep.h },
            ui::Rect { x: 0, y: keep.y, w: keep.x, h: keep.h },
            ui::Rect { x: keep.x + keep.w, y: keep.y, w: w - keep.x - keep.w, h: keep.h },
        ] {
            tint(c, around, 0x000000, 90);
        }
        match part {
            Some(r) => {
                for (a, b, cw, ch) in [(r.x, r.y, r.w, 1), (r.x, r.y + r.h, r.w, 1), (r.x, r.y, 1, r.h), (r.x + r.w, r.y, 1, r.h)] {
                    c.fill(a, b, cw.max(1), ch.max(1), 0xffd75f);
                }
                let label = format!("{} × {}", r.w, r.h);
                let width = crate::canvas::text_width(&label) + 16;
                let (bx, by) = ((x + 14).min(w - width - 2), (y + 18).min(h - 26));
                c.round(bx, by, width, 24, 6, 0x202020);
                c.text(bx + 8, by + 4, &label, 0xffffff);
            }
            None => {
                c.fill(x, 0, 1, h, 0xffd75f);
                c.fill(0, y, w, 1, 0xffd75f);
            }
        }
    }

    /// The pointer's picture for a cursor plane `side` pixels square, with its hot spot.
    /// None when an application's cursor does not fit there.
    fn pointer_image(&self, side: i32) -> Option<(Vec<u32>, (i32, i32))> {
        let hot = (side / 4, side / 4);
        if !self.cursor_fits(hot, side) {
            return None;
        }
        let render = |back: u32| {
            let mut px = vec![back; (side * side) as usize];
            self.draw_pointer(&mut Canvas { px: &mut px, w: side, h: side }, hot);
            px
        };
        Some((see_through(&render(0), &render(0x00ff_ffff)), hot))
    }

    /// Whether moving the pointer here changes nothing in the picture but the pointer: it is
    /// over a window or the bare desktop, with nothing following it.
    fn pointer_alone(&self) -> bool {
        let (x, y) = self.pointer;
        !(self.greeting() || self.ext.quick.overview || self.menu || self.popup.is_some() || self.dragging() || self.drag.is_some() || self.resize.is_some() || self.sliding || self.press.is_some() || self.selecting.is_some())
            && !self.on_shell(x, y)
            && !self.osk_covers(x, y)
            && !self.window_at(x, y).is_some_and(|w| w.1)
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

    /// Tell the applications a frame was shown, so that they draw the next one.
    fn send_frames(&mut self) {
        self.frames_due = true;
    }

    /// Do so at most 60 times a second, and not for windows nobody can see: an application
    /// waiting to hear of it draws nothing meanwhile.
    fn frames_tick(&mut self) {
        if !self.frames_due || self.framed.elapsed() < FRAME {
            return;
        }
        let cover = if self.greeting() { None } else { self.cover() };
        let current = self.ext.desks.current;
        let hidden: Vec<wl_surface::WlSurface> =
            self.windows.iter().enumerate().filter(|(i, w)| w.minimized || w.desk != current || cover.is_some_and(|c| *i < c)).map(|(_, w)| w.surface.clone()).collect();
        self.all_frames(&hidden);
        (self.frames_due, self.framed) = (false, Instant::now());
    }

    /// The topmost window that hides everything below the panel, by its place in the list.
    fn cover(&self) -> Option<usize> {
        if self.drag.is_some() || self.resize.is_some() || self.ext.desks.switching.is_some() || self.ext.quick.overview {
            return None;
        }
        let bottom = if self.is_modern() { self.screen.1 } else { self.bar_top() };
        let room = (self.screen.0, self.top_inset(), bottom);
        let current = self.ext.desks.current;
        self.windows.iter().enumerate().rev().filter(|(_, w)| !w.minimized && w.desk == current).find_map(|(i, w)| {
            let opaque = w.surface.data::<SurfaceData>().is_some_and(|d| !d.alpha.load(std::sync::atomic::Ordering::Relaxed));
            (opaque && covers((w.x, w.y - TITLE_H), Self::size_of(&w.surface), room)).then_some(i)
        })
    }
}

/// How long after the lock, or after the time to lock when nothing locks, the screen goes
/// dark.
const BLANK_AFTER: u64 = 120;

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

/// A `key=value` line of the user's own settings, else of those for everybody.
fn setting(home: Option<&str>, key: &str) -> Option<String> {
    // Only an ordinary small file: reading a pipe would stall the whole desktop.
    let read = |p: String| std::fs::metadata(&p).ok().filter(|m| m.is_file() && m.len() < 4096).and_then(|_| std::fs::read_to_string(p).ok());
    let find = |text: String| text.lines().find_map(|l| l.strip_prefix(key).map(String::from));
    home.and_then(|h| read(format!("{}/.desk.conf", h))).and_then(find).or_else(|| read(settings::CONFIG.into()).and_then(find))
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

impl GlobalDispatch<wl_shm::WlShm, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<wl_shm::WlShm>, _: &(), init: &mut DataInit<'_, Self>) {
        let shm = init.init(new, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl GlobalDispatch<wl_output::WlOutput, ()> for State {
    fn bind(state: &mut Self, _: &DisplayHandle, _: &Client, new: New<wl_output::WlOutput>, _: &(), init: &mut DataInit<'_, Self>) {
        let o = init.init(new, ());
        let (w, h) = state.screen;
        o.geometry(0, 0, 0, 0, wl_output::Subpixel::Unknown, "MooLux".into(), "screen".into(), wl_output::Transform::Normal);
        o.mode(wl_output::Mode::Current | wl_output::Mode::Preferred, w, h, 60000);
        if o.version() >= 2 {
            o.scale(1);
            o.done();
        }
    }
}

impl GlobalDispatch<wl_seat::WlSeat, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<wl_seat::WlSeat>, _: &(), init: &mut DataInit<'_, Self>) {
        let seat = init.init(new, ());
        seat.capabilities(wl_seat::Capability::Pointer | wl_seat::Capability::Keyboard);
    }
}

/// Requests that need no action.
macro_rules! ignore {
    ($($interface:ty),*) => {$(
        impl Dispatch<$interface, ()> for State {
            fn request(_: &mut Self, _: &Client, _: &$interface, _: <$interface as Resource>::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
        }
    )*};
}
ignore!(wl_region::WlRegion, wl_output::WlOutput, wl_keyboard::WlKeyboard);

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_callback::WlCallback, _: wl_callback::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn request(_state: &mut Self, _: &Client, _: &wl_compositor::WlCompositor, request: wl_compositor::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                let s = init.init(id, SurfaceData::default());
                _state.ext.surfaces.push(s);
            }
            wl_compositor::Request::CreateRegion { id } => {
                init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, SurfaceData> for State {
    fn request(state: &mut Self, _: &Client, surface: &wl_surface::WlSurface, request: wl_surface::Request, data: &SurfaceData, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        let Ok(mut pending) = data.pending.lock() else { return };
        match request {
            wl_surface::Request::Attach { buffer, .. } => pending.buffer = Some(buffer),
            wl_surface::Request::Frame { callback } => pending.frames.push(init.init(callback, ())),
            wl_surface::Request::Commit => {
                let attached = pending.buffer.take();
                drop(pending);
                if let Some(buffer) = attached {
                    let mut reusable = data.image.lock().map(|mut i| std::mem::take(&mut i.2)).unwrap_or_default();
                    let image = buffer
                        .as_ref()
                        .and_then(|b| copy_buffer_into(b, &mut reusable).map(|(w, h)| (w, h, reusable)))
                        .unwrap_or_default();
                    // A window with no picture is not shown at all: say why it went.
                    if let (0, Some(b)) = (image.0, buffer.as_ref().and_then(|b| b.data::<BufferData>())) {
                        let have = b.pool.map.lock().map_or(0, |m| if m.0.is_null() { 0 } else { m.1 });
                        eprintln!(
                            "desk: unusable buffer {}x{} stride {} offset {}: mapped {} bytes, file {} bytes",
                            b.width, b.height, b.stride, b.offset, have, Pool::real_size(&b.pool.fd)
                        );
                    }
                    let alpha = buffer.as_ref().is_some_and(|b| {
                        b.data::<BufferData>().is_some_and(|d| d.alpha)
                            || b.data::<dmabuf::DmabufBuffer>().is_some_and(|d| d.alpha)
                    });
                    data.alpha.store(alpha, std::sync::atomic::Ordering::Relaxed);
                    let first = Self::size_of(surface).0 == 0 && image.0 > 0;
                    if let Ok(mut i) = data.image.lock() {
                        *i = image;
                    }
                    if let Some(b) = buffer {
                        b.release();
                    }
                    if first {
                        if let Some(i) = state.windows.iter().position(|w| &w.surface == surface) {
                            // It shows up where the user is now, even if they switched
                            // while it was starting.
                            state.windows[i].desk = state.ext.desks.current;
                            state.fit_new(i);
                            state.raise(i);
                        }
                    }
                }
                state.dirty = true;
            }
            _ => {}
        }
    }
}

/// Copy the pixels of a client's buffer (`wl_shm` or `dmabuf`) into `px` (reusing its allocation
/// when the size matches), or return `None` if its description does not fit its file.
fn copy_buffer_into(buffer: &wl_buffer::WlBuffer, px: &mut Vec<u32>) -> Option<(i32, i32)> {
    if let Some(d) = buffer.data::<dmabuf::DmabufBuffer>() {
        return d.copy_into(px);
    }
    let b = buffer.data::<BufferData>()?;
    let map = b.pool.map.lock().ok()?;
    let (w, h) = (b.width, b.height);
    if map.0.is_null() || w <= 0 || h <= 0 || w > 8192 || h > 8192 || b.offset < 0 || b.stride < w.checked_mul(4)? {
        return None;
    }
    let end = b.offset as usize + b.stride as usize * h as usize;
    if end > map.1 || end > Pool::real_size(&b.pool.fd) {
        return None;
    }
    let need = (w * h) as usize;
    if px.len() != need {
        px.resize(need, 0);
    }
    for y in 0..h as usize {
        // SAFETY: inside the mapping and inside the file, checked above.
        unsafe {
            let from = map.0.add(b.offset as usize + y * b.stride as usize);
            std::ptr::copy_nonoverlapping(from, px[y * w as usize..].as_mut_ptr().cast::<u8>(), w as usize * 4);
        }
    }
    Some((w, h))
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn request(_: &mut Self, _: &Client, shm: &wl_shm::WlShm, request: wl_shm::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let wl_shm::Request::CreatePool { id, fd, size } = request {
            let size = size.max(0) as usize;
            let map = Pool::map(&fd, size);
            if map.is_null() {
                shm.post_error(wl_shm::Error::InvalidFd, "cannot map the pool");
            }
            init.init(id, Arc::new(Pool { fd, map: Mutex::new((map, size)) }));
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Arc<Pool>> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_shm_pool::WlShmPool, request: wl_shm_pool::Request, pool: &Arc<Pool>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            wl_shm_pool::Request::CreateBuffer { id, offset, width, height, stride, format } => {
                let alpha = matches!(format, wayland_server::WEnum::Value(wl_shm::Format::Argb8888));
                init.init(id, BufferData { pool: pool.clone(), offset, width, height, stride, alpha });
            }
            wl_shm_pool::Request::Resize { size } => {
                let Ok(mut m) = pool.map.lock() else { return };
                let size = size.max(0) as usize;
                if size > m.1 {
                    if !m.0.is_null() {
                        // SAFETY: the old mapping, replaced below.
                        unsafe { libc::munmap(m.0.cast(), m.1) };
                    }
                    *m = (Pool::map(&pool.fd, size), size);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufferData> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_buffer::WlBuffer, _: wl_buffer::Request, _: &BufferData, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn request(state: &mut Self, _: &Client, _: &wl_seat::WlSeat, request: wl_seat::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            wl_seat::Request::GetPointer { id } => state.pointers.push(init.init(id, ())),
            wl_seat::Request::GetKeyboard { id } => {
                let k = init.init(id, ());
                if let Ok(fd) = keymap_file() {
                    k.keymap(wl_keyboard::KeymapFormat::XkbV1, fd.as_fd(), KEYMAP.len() as u32 + 1);
                }
                if k.version() >= 4 {
                    k.repeat_info(30, 400);
                }
                state.keyboards.push(k);
            }
            _ => {}
        }
    }
}

fn keymap_file() -> std::io::Result<std::fs::File> {
    // SAFETY: a new anonymous file owned by the returned File.
    let fd = unsafe { libc::memfd_create(c"keymap".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut f = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    f.write_all(KEYMAP.as_bytes())?;
    f.write_all(&[0])?;
    Ok(f)
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &xdg_wm_base::XdgWmBase, request: xdg_wm_base::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                let xdg = init.init(id, surface.clone());
                if let Some(Ok(mut x)) = surface.data::<SurfaceData>().map(|d| d.xdg.lock()) {
                    *x = Some(xdg);
                }
            }
            xdg_wm_base::Request::CreatePositioner { id } => {
                init.init(id, Mutex::new(proto::Positioner::default()));
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, wl_surface::WlSurface> for State {
    fn request(state: &mut Self, _: &Client, xdg: &xdg_surface::XdgSurface, request: xdg_surface::Request, surface: &wl_surface::WlSurface, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            xdg_surface::Request::GetToplevel { id } => {
                let toplevel = init.init(id, ());
                let step = state.next_place % 8;
                state.next_place += 1;
                // Size 0x0: the client chooses its own.
                toplevel.configure(0, 0, Vec::new());
                xdg.configure(state.serial());
                state.windows.push(Window { toplevel, xdg: xdg.clone(), surface: surface.clone(), title: "Window".into(), x: 60 + step * 32, y: 60 + step * 28, minimized: false, restore: None, full: None, fixed: false, desk: state.ext.desks.current });
            }
            xdg_surface::Request::GetPopup { id, parent, positioner } => {
                state.get_popup(xdg, surface, id, parent, &positioner, init);
            }
            xdg_surface::Request::SetWindowGeometry { x, y, width, height } => {
                state.window_geometry(surface, (x, y, width, height));
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn request(state: &mut Self, client: &Client, toplevel: &xdg_toplevel::XdgToplevel, request: xdg_toplevel::Request, _: &(), dh: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        match request {
            xdg_toplevel::Request::SetTitle { title } => {
                if let Some(w) = state.windows.iter_mut().find(|w| &w.toplevel == toplevel) {
                    let environ = client.get_credentials(dh).ok().and_then(|c| std::fs::read(format!("/proc/{}/environ", c.pid)).ok()).unwrap_or_default();
                    w.title = x11_title(title, &environ);
                    state.dirty = true;
                }
            }
            xdg_toplevel::Request::Move { .. } => state.client_move(toplevel, None),
            xdg_toplevel::Request::Resize { edges, .. } => state.client_move(toplevel, Some(u32::from(edges) as u8 & 15)),
            xdg_toplevel::Request::SetFullscreen { .. } | xdg_toplevel::Request::UnsetFullscreen => {
                let on = matches!(request, xdg_toplevel::Request::SetFullscreen { .. });
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    state.set_fullscreen(i, on);
                }
            }
            xdg_toplevel::Request::SetMaximized => {
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    // Asking for what it already is changes nothing (it would be undone).
                    if state.windows[i].restore.is_none() {
                        state.toggle_maximized(i);
                    }
                }
            }
            xdg_toplevel::Request::UnsetMaximized => {
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    if state.windows[i].restore.is_some() {
                        state.toggle_maximized(i);
                    }
                }
            }
            xdg_toplevel::Request::SetMinimized => {
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    state.minimize(i);
                }
            }
            // A largest size means the window is not to be resized.
            xdg_toplevel::Request::SetMaxSize { width, .. } => {
                if let Some(w) = state.windows.iter_mut().find(|w| &w.toplevel == toplevel) {
                    w.fixed = width > 0;
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, toplevel: &xdg_toplevel::XdgToplevel, _: &()) {
        state.windows.retain(|w| &w.toplevel != toplevel);
        let current = state.ext.desks.current;
        let next = state.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
        if state.focus.as_ref().is_some_and(|f| !state.windows.iter().any(|w| &w.surface == f)) {
            state.focus = None;
            state.focus_on(next);
        }
        state.overview_check();
        state.drag = None;
        state.resize = None;
        state.held = false;
        state.dirty = true;
    }
}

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

    let mut screen = (output.width, output.height);
    let mut state = State {
        screen,
        windows: Vec::new(),
        pointers: Vec::new(),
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
        mods: 0,
        // Num Lock on, as on the text console.
        locked: 16,
        serial: 0,
        started: Instant::now(),
        children: Vec::new(),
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
    let alone = moolux_users::accounts().len() == 1 && !moolux_users::has_password("root");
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
    let mut scanned = Instant::now();
    let mut warnings = crate::warnings::Warnings::default();
    state.clock = clock();
    state.read_night_light();
    (state.link, state.signal) = panel::link();
    let mut events = Vec::new();
    let mut remote = remote::Remote::new();
    while !state.quit {
        let mut fds: Vec<libc::pollfd> = [listener.as_raw_fd(), display.backend().poll_fd().as_raw_fd()]
            .into_iter()
            .chain([state.session.as_ref().map_or(-1, |s| s.requests.as_raw_fd())])
            .chain(devices.iter().map(|d| d.file.as_raw_fd()))
            .map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 })
            .collect();
        // The remote screen's sockets go last: the indexes above stay as they are.
        fds.extend(remote.fds());
        // SAFETY: a valid array of pollfd of the given length.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, state.wait_ms()) };
        while let Ok((stream, _)) = listener.accept() {
            let _ = dh.insert_client(stream, Arc::new(Quiet));
        }
        for d in &mut devices {
            d.read(&mut pads, &mut events);
        }
        input::turn(&mut events, output.turn, &mut touched);
        // An unplugged device would otherwise keep waking the loop.
        let gone: Vec<usize> = (0..devices.len()).filter(|&i| fds[i + 3].revents & (libc::POLLHUP | libc::POLLERR) != 0).collect();
        for i in gone.into_iter().rev() {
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
        if state.notes.iter().any(|(_, t)| t.elapsed().as_secs() >= 5) {
            state.notes.retain(|(_, t)| t.elapsed().as_secs() < 5);
            state.dirty = true;
        }
        if state.osd.is_some_and(|(_, t)| t.elapsed() >= OSD_TIME) {
            (state.osd, state.dirty) = (None, true);
        }
        display.dispatch_clients(&mut state).map_err(|e| e.to_string())?;
        state.tick();
        state.pointers.retain(|p| p.is_alive());
        state.keyboards.retain(|k| k.is_alive());
        state.children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        state.finish_drops();
        state.leave_tick();
        // The network popup's scan ends on its own time; the loop wakes at least each second.
        if state.backdrop.poll() {
            state.dirty = true;
        }
        if state.wifi.poll() {
            state.dirty = true;
        }
        if asked.elapsed().as_secs() >= 5 {
            asked = Instant::now();
            let now = clock();
            // Also picks up a new background.
            state.dirty = true;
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
        }
        state.tip_tick();
        // The pointer goes on the cursor plane unless someone watches from afar, who would
        // not see it there.
        // The cursor plane is not in the picture: a recording has the pointer drawn into it.
        let side = output.pointer_side().filter(|_| !remote.connected() && state.recording.is_none());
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
            state.fade = output.is_on().then(|| (back.clone(), Instant::now()));
            state.dirty = true;
        }
        state.record_tick(&back);
        state.dirty |= state.fade.is_some() || state.starting.is_some();
        let drew = state.dirty;
        if state.dirty {
            state.dirty = false;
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
                    // Quick at first, settling at the end.
                    let a = (255.0 * (1.0 - (1.0 - done) * (1.0 - done))) as u32;
                    for (now, before) in back.iter_mut().zip(old).filter(|(now, before)| **now != **before) {
                        *now = crate::canvas::mix(*before, *now, a);
                    }
                }
            }
            output.present(&back, state.warm);
            state.send_frames();
        }
        state.frames_tick();
        if drew || remote.waiting() {
            remote.frame(&back, (screen.0 as usize, screen.1 as usize));
        }
        display.flush_clients().map_err(|e| e.to_string())?;
    }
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
