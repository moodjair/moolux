//! The things reached in a click or two: a window's menu on the taskbar, an overview of
//! all windows, quick settings, full screen, and a dock that gets out of the way.

use wayland_server::Resource;

use super::{shell, Osd, Popup, State, ITEM_H, TITLE_H};
use crate::canvas::{glyph_w, Canvas};
use crate::ui::{self, Rect};

const MENU_W: i32 = 220;
const QUICK_W: i32 = 320;
const ROW: i32 = 34;
/// The state of a toplevel that fills the screen, as xdg_shell numbers it.
const FULLSCREEN: u32 = 2;

/// When the dock of the modern layout hides.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum DockHide {
    #[default]
    Never,
    /// While a window is where it would be.
    Intellihide,
    Always,
}

impl DockHide {
    pub fn parse(text: &str) -> DockHide {
        match text.trim() {
            "intellihide" => DockHide::Intellihide,
            "always" => DockHide::Always,
            _ => DockHide::Never,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DockHide::Never => "never",
            DockHide::Intellihide => "intellihide",
            DockHide::Always => "always",
        }
    }

    fn next(self) -> DockHide {
        match self {
            DockHide::Never => DockHide::Intellihide,
            DockHide::Intellihide => DockHide::Always,
            DockHide::Always => DockHide::Never,
        }
    }
}

/// What the desktop keeps for these.
#[derive(Default)]
pub struct Quick {
    pub overview: bool,
    pub hide: DockHide,
    /// The pointer is at the foot of the screen, or still on the dock it brought up.
    pub peek: bool,
    /// The power profile chosen here.
    profile: Option<&'static str>,
}

/// The places of `n` windows shown side by side on a screen: as square a grid as holds
/// them, the last row in the middle.
fn overview_cells(screen: (i32, i32), n: usize) -> Vec<Rect> {
    if n == 0 {
        return Vec::new();
    }
    let n = n as i32;
    let cols = (1..).find(|c| c * c >= n).unwrap_or(1);
    let rows = (n + cols - 1) / cols;
    let (w, h) = ((screen.0 - 80) / cols, (screen.1 - 80) / rows);
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let in_row = if row == rows - 1 { n - row * cols } else { cols };
            let left = (screen.0 - in_row * w) / 2;
            Rect { x: left + col * w + 10, y: 40 + row * h + 10, w: w - 20, h: h - 20 }
        })
        .collect()
}

/// A picture made to fit `into` (never enlarged), each pixel the average of those it
/// stands for.
fn shrink(c: &mut Canvas, from: &[u32], (fw, fh): (i32, i32), into: Rect) {
    if fw <= 0 || fh <= 0 || into.w <= 0 || into.h <= 0 {
        return;
    }
    let (w, h) = if fw * into.h > fh * into.w { (into.w.min(fw), (into.w.min(fw) * fh / fw).max(1)) } else { ((into.h.min(fh) * fw / fh).max(1), into.h.min(fh)) };
    let (left, top) = (into.x + (into.w - w) / 2, into.y + (into.h - h) / 2);
    for y in 0..h {
        for x in 0..w {
            let (x0, x1) = (x * fw / w, ((x + 1) * fw / w).max(x * fw / w + 1));
            let (y0, y1) = (y * fh / h, ((y + 1) * fh / h).max(y * fh / h + 1));
            let mut sum = [0u32; 3];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = from[(sy * fw + sx) as usize];
                    for (s, shift) in sum.iter_mut().zip([0, 8, 16]) {
                        *s += (p >> shift) & 255;
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            let (px, py) = (left + x, top + y);
            if px >= 0 && py >= 0 && px < c.w && py < c.h {
                c.px[(py * c.w + px) as usize] = sum[0] / n | (sum[1] / n) << 8 | (sum[2] / n) << 16;
            }
        }
    }
}

impl State {
    fn window_of(&self, id: u32) -> Option<usize> {
        self.windows.iter().position(|w| w.toplevel.id().protocol_id() == id)
    }

    // --- Full screen -------------------------------------------------------------------

    /// The window that has the whole screen, when nothing is in front of it.
    pub(super) fn fullscreen(&self) -> Option<usize> {
        let current = self.ext.desks.current;
        let top = self.windows.iter().rposition(|w| !w.minimized && w.desk == current)?;
        (!self.greeting() && self.windows[top].full.is_some()).then_some(top)
    }

    pub(super) fn set_fullscreen(&mut self, i: usize, on: bool) {
        if self.windows[i].fixed || on == self.windows[i].full.is_some() {
            return;
        }
        self.settle = None;
        let (ww, wh) = Self::size_of(&self.windows[i].surface);
        let screen = self.screen;
        let serial = self.serial();
        let w = &mut self.windows[i];
        let (width, height, states) = if on {
            w.full = Some((w.x, w.y, ww, wh));
            (w.x, w.y) = (0, 0);
            (screen.0, screen.1, FULLSCREEN.to_ne_bytes().to_vec())
        } else {
            let (x, y, width, height) = w.full.take().unwrap_or((w.x, w.y, ww, wh));
            (w.x, w.y) = (x, y);
            (width, height, Vec::new())
        };
        w.toplevel.configure(width, height, states);
        w.xdg.configure(serial);
        self.dirty = true;
        // Asking again lets the window keep the active state next to the new one.
        let (cw, ch) = (width, height);
        self.ask_size(i, cw, ch);
    }

    /// The full screen window over everything of the desktop's own.
    pub(super) fn draw_fullscreen(&self, c: &mut Canvas) {
        let Some(i) = self.fullscreen() else { return };
        c.fill(0, 0, c.w, c.h, 0);
        let w = &self.windows[i];
        self.draw_window(c, &w.surface, 0, 0);
        self.draw_popups(c);
    }

    // --- The dock -----------------------------------------------------------------------

    /// Whether the modern layout's dock is on the screen.
    pub(super) fn dock_visible(&self) -> bool {
        if !self.is_modern() || self.fullscreen().is_some() {
            return false;
        }
        match self.ext.quick.hide {
            DockHide::Never => true,
            _ if self.ext.quick.peek => true,
            DockHide::Always => false,
            DockHide::Intellihide => {
                let dock = self.dock().0;
                let current = self.ext.desks.current;
                !self.windows.iter().filter(|w| !w.minimized && w.desk == current).any(|w| {
                    let (ww, wh) = Self::size_of(&w.surface);
                    w.x < dock.x + dock.w && dock.x < w.x + ww && w.y - TITLE_H < dock.y + dock.h && dock.y < w.y + wh
                })
            }
        }
    }

    /// The pointer brings a hidden dock up at the foot of the screen.
    pub(super) fn dock_peek(&mut self) {
        if !self.is_modern() || self.ext.quick.hide == DockHide::Never {
            return;
        }
        let (x, y) = self.pointer;
        let dock = self.dock().0;
        let over = x >= dock.x && x < dock.x + dock.w;
        let peek = over && (y >= self.screen.1 - 3 || self.ext.quick.peek && y >= dock.y);
        if peek != self.ext.quick.peek {
            (self.ext.quick.peek, self.dirty) = (peek, true);
        }
    }

    /// The window a button of the taskbar or an icon of the dock stands for.
    pub(super) fn window_button_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.is_modern() {
            if !self.dock_visible() || !self.dock().0.has(x, y) {
                return None;
            }
            let (_, items) = self.dock();
            let k = items.iter().position(|r| x >= r.x && x < r.x + r.w)?;
            return self.tasks().get(k.checked_sub(shell::PINNED.len())?).copied();
        }
        if !self.on_bar(y) || x < self.tasks_left() {
            return None;
        }
        self.tasks().get(((x - self.tasks_left()) / self.task_width().max(1)) as usize).copied()
    }

    // --- A window's menu -----------------------------------------------------------------

    fn menu_items(&self, id: u32) -> Vec<&'static str> {
        let w = self.window_of(id).map(|i| &self.windows[i]);
        let minimize = if w.is_some_and(|w| w.minimized) { "Restore" } else { "Minimize" };
        let maximize = if w.is_some_and(|w| w.restore.is_some()) { "Unmaximize" } else { "Maximize" };
        let mut items = vec![minimize, maximize, "To workspace 1", "To workspace 2", "To workspace 3", "To workspace 4", "Close"];
        // Last, so that the others stay where they were: pin what the desktop started.
        if let Some(args) = self.window_of(id).filter(|_| !self.is_modern()).and_then(|i| self.program_of(i)) {
            items.push(if self.is_pinned(&args) { "Unpin from taskbar" } else { "Pin to taskbar" });
        }
        items
    }

    pub(super) fn task_menu_rect(&self, x: i32) -> Rect {
        let h = 7 * ITEM_H + 8;
        let foot = if self.is_modern() { self.screen.1 - shell::DOCK_SPACE } else { self.bar_top() };
        Rect { x: x.min(self.screen.0 - MENU_W - 2).max(0), y: foot - h - 4, w: MENU_W, h }
    }

    pub(super) fn open_task_menu(&mut self, i: usize, x: i32) {
        (self.menu, self.popup, self.dirty) = (false, Some(Popup::Task(self.windows[i].toplevel.id().protocol_id(), x)), true);
    }

    pub(super) fn task_menu_click(&mut self, id: u32, r: Rect, y: i32) {
        self.popup = None;
        let Some(i) = self.window_of(id) else { return };
        match ((y - r.y - 4).max(0) / ITEM_H) as usize {
            0 if self.windows[i].minimized => self.activate(i),
            0 => self.minimize(i),
            1 => {
                self.activate(i);
                let top = self.windows.len() - 1;
                self.toggle_maximized(top);
            }
            k @ 2..=5 => self.move_window(i, k - 2),
            6 => self.windows[i].toplevel.close(),
            7 => {
                if let Some(args) = self.program_of(i) {
                    self.toggle_pin(args);
                }
            }
            _ => {}
        }
    }

    /// Send a window to another workspace, staying on this one.
    fn move_window(&mut self, i: usize, to: usize) {
        if self.windows[i].desk == to {
            return;
        }
        self.windows[i].desk = to;
        if self.focus.as_ref() == Some(&self.windows[i].surface) && to != self.ext.desks.current {
            let current = self.ext.desks.current;
            let next = self.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
            self.focus_on(next);
        }
        self.dirty = true;
    }

    pub(super) fn draw_task_menu(&self, c: &mut Canvas, id: u32, r: Rect) {
        c.round(r.x, r.y, r.w, r.h, 6, ui::BACK);
        for (i, label) in self.menu_items(id).into_iter().enumerate() {
            let row = Rect { x: r.x + 4, y: r.y + 4 + i as i32 * ITEM_H, w: r.w - 8, h: ITEM_H };
            c.text(row.x + 10, row.y + (ITEM_H - 16) / 2, label, ui::TEXT);
            ui::spot(row, ui::Cursor::Hand);
        }
    }

    // --- The overview -------------------------------------------------------------------

    pub(super) fn toggle_overview(&mut self) {
        self.ext.quick.overview = !self.ext.quick.overview && !self.tasks().is_empty();
        (self.menu, self.popup, self.dirty) = (false, None, true);
    }

    fn overview_windows(&self) -> Vec<(Rect, usize)> {
        let tasks = self.tasks();
        overview_cells(self.screen, tasks.len()).into_iter().zip(tasks).collect()
    }

    pub(super) fn overview_click(&mut self, x: i32, y: i32) {
        let chosen = self.overview_windows().into_iter().find(|(r, _)| r.has(x, y)).map(|(_, i)| i);
        (self.ext.quick.overview, self.dirty) = (false, true);
        if let Some(i) = chosen {
            self.activate(i);
        }
    }

    pub(super) fn draw_overview(&self, c: &mut Canvas) {
        if !self.ext.quick.overview {
            return;
        }
        super::tint(c, Rect { x: 0, y: 0, w: c.w, h: c.h }, 0x101010, 200);
        for (r, i) in self.overview_windows() {
            let w = &self.windows[i];
            let (ww, wh) = Self::size_of(&w.surface);
            if r.has(self.pointer.0, self.pointer.1) {
                c.round(r.x - 4, r.y - 4, r.w + 8, r.h + 8, 8, ui::ACCENT);
                c.round(r.x - 2, r.y - 2, r.w + 4, r.h + 4, 7, 0x2f2f2f);
            }
            if ww > 0 && wh > 0 {
                let mut picture = vec![0x2f2f2f; (ww * wh) as usize];
                self.draw_window(&mut Canvas { px: &mut picture, w: ww, h: wh }, &w.surface, 0, 0);
                shrink(c, &picture, (ww, wh), Rect { x: r.x, y: r.y, w: r.w, h: r.h - 24 });
            }
            let title = ui::clip(&w.title, ((r.w - 8) / glyph_w()).max(0) as usize);
            c.text(r.x + (r.w - crate::canvas::text_width(&title)) / 2, r.y + r.h - 20, &title, ui::TEXT);
            ui::spot(r, ui::Cursor::Hand);
        }
    }

    // --- Quick settings ------------------------------------------------------------------

    fn setting_of(&self, key: &str) -> String {
        super::setting(self.session.as_ref().map(|s| s.user.home.as_str()), key).unwrap_or_default()
    }

    /// Kept in the user's own settings, written as that user.
    fn choose_setting(&mut self, key: &str, value: &str) {
        self.launch(&["set-setting", key, value]);
    }

    /// The labels of the switches, and whether each is on.
    fn switches(&self) -> Vec<(String, bool)> {
        let night = self.setting_of("nightlight=");
        let light = self.setting_of("theme=") == "light";
        let mut all = vec![
            ("Do not disturb".to_string(), self.history.quiet),
            ("Keep awake".to_string(), self.awake),
            ("Night light".to_string(), night == "always"),
            ("Light theme".to_string(), light),
            ("Network...".to_string(), false),
            ("Bluetooth...".to_string(), self.bluetooth == Some(true)),
            (format!("Power: {}", self.ext.quick.profile.unwrap_or("balanced")), false),
        ];
        if self.is_modern() {
            all.push((format!("Dock: {}", match self.ext.quick.hide {
                DockHide::Never => "shown",
                DockHide::Intellihide => "hides",
                DockHide::Always => "hidden",
            }), false));
        }
        all
    }

    pub(super) fn open_quick(&mut self) {
        let (level, muted) = crate::panel::volume().unwrap_or((0, false));
        (self.menu, self.popup, self.dirty) = (false, Some(Popup::Quick(level, muted)), true);
    }

    pub(super) fn quick_rect(&self) -> Rect {
        let rows = (self.switches().len() as i32 + 1) / 2;
        let h = rows * ROW + 2 * ROW + 16;
        let y = if self.is_modern() { super::PANEL_H + 6 } else { self.bar_top() - h - 6 };
        Rect { x: (self.screen.0 - QUICK_W - 6).max(0), y, w: QUICK_W, h }
    }

    /// Where the switches are, and then minus and plus of the volume and the brightness.
    fn quick_places(&self, r: Rect) -> (Vec<Rect>, [Rect; 4]) {
        let w = (r.w - 24) / 2;
        let n = self.switches().len();
        let switches = (0..n).map(|i| Rect { x: r.x + 8 + (i as i32 % 2) * (w + 8), y: r.y + 8 + (i as i32 / 2) * ROW, w, h: ROW - 6 }).collect();
        let top = r.y + 8 + ((n as i32 + 1) / 2) * ROW;
        let step = |k: i32| Rect { x: r.x + r.w - 88 + (k % 2) * 44, y: top + (k / 2) * ROW + 4, w: 36, h: ROW - 8 };
        (switches, [step(0), step(1), step(2), step(3)])
    }

    pub(super) fn quick_click(&mut self, p: Popup, x: i32, y: i32) {
        let r = self.quick_rect();
        let (switches, steps) = self.quick_places(r);
        self.popup = Some(p);
        if let Some(k) = switches.iter().position(|s| s.has(x, y)) {
            match k {
                0 => self.history.quiet = !self.history.quiet,
                1 => self.awake = !self.awake,
                2 => {
                    let next = if self.setting_of("nightlight=") == "always" { "off" } else { "always" };
                    self.choose_setting("nightlight", next);
                }
                3 => {
                    let next = if self.setting_of("theme=") == "light" { "dark" } else { "light" };
                    self.choose_setting("theme", next);
                }
                4 => self.open_network(),
                5 => {
                    self.popup = None;
                    self.launch(&["settings", "Bluetooth"]);
                }
                6 => {
                    let next = match self.ext.quick.profile {
                        Some("performance") => "power-saver",
                        Some("power-saver") => "balanced",
                        _ => "performance",
                    };
                    // The desktop runs as root: no password for what changes nothing for good.
                    match std::process::Command::new("/bin/moolux").args(["power", next]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
                        Ok(child) => {
                            self.children.push(child);
                            self.ext.quick.profile = Some(next);
                        }
                        Err(e) => self.notify(format!("power profile: {}", e)),
                    }
                }
                _ => {
                    let next = self.ext.quick.hide.next();
                    self.ext.quick.hide = next;
                    self.choose_setting("dock_hide", next.name());
                }
            }
        } else if let Some(k) = steps.iter().position(|s| s.has(x, y)) {
            match k {
                0 => self.volume_key(114),
                1 => self.volume_key(115),
                k => self.brightness_key(k == 3),
            }
            if k < 2 {
                if let Some((Osd::Volume(level, muted), _)) = self.osd {
                    self.popup = Some(Popup::Quick(level, muted));
                }
            }
        }
        self.dirty = true;
    }

    pub(super) fn draw_quick(&self, c: &mut Canvas, (level, muted): (u32, bool), r: Rect) {
        c.round(r.x, r.y, r.w, r.h, 8, ui::BACK);
        let (switches, steps) = self.quick_places(r);
        for (place, (label, on)) in switches.iter().zip(self.switches()) {
            c.round(place.x, place.y, place.w, place.h, 6, if on { ui::ACCENT } else { ui::BUTTON });
            c.text(place.x + 10, place.y + (place.h - 16) / 2, &ui::clip(&label, ((place.w - 16) / glyph_w()).max(0) as usize), ui::TEXT);
            ui::spot(*place, ui::Cursor::Hand);
        }
        let volume = if muted { "Volume: muted".to_string() } else { format!("Volume: {}%", level) };
        let brightness = self.brightness_save.map(|s| s.0).or_else(|| self.backlight.as_ref().and_then(|b| b.percent()));
        let brightness = brightness.map_or_else(|| "Brightness: -".to_string(), |b| format!("Brightness: {}%", b));
        for (k, label) in [volume, brightness].into_iter().enumerate() {
            c.text(r.x + 12, steps[k * 2].y + 5, &label, ui::TEXT);
        }
        for (place, sign) in steps.into_iter().zip(["-", "+", "-", "+"]) {
            ui::button(c, place, sign, ui::BUTTON);
        }
    }

    pub(super) fn close_overview(&mut self) -> bool {
        std::mem::take(&mut self.ext.quick.overview)
    }

    /// A window went: an overview of nothing is put away.
    pub(super) fn overview_check(&mut self) {
        if self.ext.quick.overview && self.tasks().is_empty() {
            self.ext.quick.overview = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overview_fits_every_window_on_the_screen() {
        for n in [1, 2, 3, 5, 9, 14] {
            let cells = overview_cells((1280, 800), n);
            assert_eq!(cells.len(), n);
            assert!(cells.iter().all(|r| r.x >= 0 && r.y >= 0 && r.x + r.w <= 1280 && r.y + r.h <= 800 && r.w > 0 && r.h > 0), "{}", n);
            for (i, a) in cells.iter().enumerate() {
                assert!(cells[i + 1..].iter().all(|b| a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y), "{} overlap", n);
            }
        }
        assert!(overview_cells((800, 600), 0).is_empty());
    }

    #[test]
    fn a_thumbnail_averages_and_keeps_its_shape() {
        // 4x2: left half black, right half white, into a 2x2 place: one row of two pixels.
        let from = [0, 0, 0xffffff, 0xffffff, 0, 0, 0xffffff, 0xffffff];
        let mut px = vec![7u32; 4];
        shrink(&mut Canvas { px: &mut px, w: 2, h: 2 }, &from, (4, 2), Rect { x: 0, y: 0, w: 2, h: 2 });
        assert_eq!(px, [0, 0xffffff, 7, 7]);
    }

    #[test]
    fn hiding_is_read_and_cycled() {
        assert_eq!(DockHide::parse("intellihide").next().name(), "always");
        assert_eq!(DockHide::parse("nonsense"), DockHide::Never);
    }
}
