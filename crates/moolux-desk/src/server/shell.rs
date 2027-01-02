//! The two shapes of the desktop. `layout=classic` (the default) has one panel at the
//! bottom with the menu, the window list and the status icons. `layout=modern` has a slim
//! bar at the top, a dock floating at the bottom and a full screen grid of applications.

use super::{State, PANEL_H, TITLE_H};
use crate::canvas::Canvas;
use crate::ui::{self, Rect};

/// Room the dock takes from the bottom of the screen, and its own height.
pub(super) const DOCK_SPACE: i32 = 64;
const DOCK_H: i32 = 52;
/// The widest a dock item gets; narrower when there are many.
const ITEM_W: i32 = 50;
/// Between the pinned programs and the open windows.
const GAP: i32 = 12;
/// "Activities" in the top bar.
const ACTIVITIES_W: i32 = 104;
/// What the dock always holds: the command and its icon.
pub(super) const PINNED: [(&str, &str); 7] =
    [("files", "folder"), ("browser", "browser"), ("term", "term"), ("edit", "edit"), ("store", "store"), ("settings", "settings"), ("osk", "keyboard")];

/// What a dock item stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Item {
    Pinned(usize),
    Window(usize),
}

/// The icon of an open window, told by its title (every MooLux program sets one).
pub(super) fn window_icon(title: &str) -> &'static str {
    const ENDS: [(&str, &str); 4] = [("Text editor", "edit"), ("Image viewer", "view"), ("Media player", "play"), ("System logs", "logs")];
    const WHOLE: [(&str, &str); 11] = [
        ("Share on Wi-Fi", "network"),
        ("Terminal", "term"),
        ("Settings", "settings"),
        ("Calculator", "calc"),
        ("Software", "store"),
        ("Task manager", "tasks"),
        ("Disks", "disks"),
        ("Network", "network"),
        ("Document viewer", "pdf"),
        ("Install MooLux", "install"),
        ("Trash", "trash"),
    ];
    if let Some(found) = ENDS.iter().find(|e| title.ends_with(e.0)) {
        return found.1;
    }
    if let Some(found) = WHOLE.iter().find(|w| title == w.0) {
        return found.1;
    }
    let lower = title.to_lowercase();
    ["chromium", "chrome", "firefox", "vlc", "remmina", "tn5250j", "onlyoffice", "antigravity", "artcraft", "obsidian", "zed"]
        .into_iter()
        .find(|name| lower.contains(name))
        .unwrap_or(if lower.contains("visual studio code") {
            "vscode"
        } else if lower.contains("rusty teams") || lower.contains("rusty-teams") {
            "rustyteams"
        } else {
            "folder"
        })
}

/// The icon for a window given as (title, program name) of it and then of the windows it
/// belongs to: the first that says more than the plain folder. A "Save File" dialog of
/// Chrome is Chrome's, not Files'.
pub(super) fn pick_icon<'a>(chain: impl IntoIterator<Item = (&'a str, &'a str)>) -> &'static str {
    for (title, app_id) in chain {
        for said in [title, app_id] {
            let icon = window_icon(said);
            if icon != "folder" {
                return icon;
            }
        }
    }
    "folder"
}

/// Where the dock and its items are, for `pinned` programs and `windows` open ones.
pub(super) fn dock_layout(screen: (i32, i32), windows: usize) -> (Rect, Vec<Rect>) {
    let pinned = PINNED.len();
    let count = (pinned + windows) as i32;
    let gap = if windows > 0 { GAP } else { 0 };
    let item = ITEM_W.min((screen.0 - 24 - gap) / count).max(1);
    let w = count * item + gap + 12;
    let dock = Rect { x: (screen.0 - w) / 2, y: screen.1 - DOCK_H - 6, w, h: DOCK_H };
    let items = (0..count).map(|i| Rect { x: dock.x + 6 + i * item + if i as usize >= pinned { gap } else { 0 }, y: dock.y, w: item, h: DOCK_H }).collect();
    (dock, items)
}

impl State {
    /// The icon of window `i` (see `pick_icon`), following at most four parents.
    pub(super) fn icon_of(&self, i: usize) -> &'static str {
        let mut chain = vec![i];
        while chain.len() < 5 {
            let last = &self.windows[chain[chain.len() - 1]];
            match last.parent.as_ref().and_then(|p| self.windows.iter().position(|w| &w.toplevel == p)) {
                Some(p) if !chain.contains(&p) => chain.push(p),
                _ => break,
            }
        }
        pick_icon(chain.iter().map(|&k| (self.windows[k].title.as_str(), self.windows[k].app_id.as_str())))
    }

    /// The modern layout, in use: the login screen has no bar in either.
    pub(super) fn is_modern(&self) -> bool {
        self.modern && !self.greeting()
    }

    /// Where the panel (classic) or the top bar (modern) begins.
    pub(super) fn bar_top(&self) -> i32 {
        if self.is_modern() {
            0
        } else {
            self.screen.1 - PANEL_H
        }
    }

    /// The top of the room for windows, title bar and all.
    pub(super) fn top_inset(&self) -> i32 {
        if self.is_modern() {
            PANEL_H
        } else {
            0
        }
    }

    /// The highest a window's contents go.
    pub(super) fn min_y(&self) -> i32 {
        self.top_inset() + TITLE_H
    }

    pub(super) fn bottom_inset(&self) -> i32 {
        if self.is_modern() {
            // A dock that hides leaves its room to the windows.
            if self.ext.quick.hide == super::quick::DockHide::Never {
                DOCK_SPACE
            } else {
                0
            }
        } else {
            PANEL_H
        }
    }

    /// The bottom of the room for windows.
    pub(super) fn floor(&self) -> i32 {
        self.screen.1 - self.bottom_inset()
    }

    pub(super) fn on_bar(&self, y: i32) -> bool {
        y >= self.bar_top() && y < self.bar_top() + PANEL_H && self.fullscreen().is_none()
    }

    /// Whether a point is on the desktop's own furniture: the panel, the top bar or the dock.
    pub(super) fn on_shell(&self, x: i32, y: i32) -> bool {
        self.on_bar(y) || self.dock_visible() && self.dock().0.has(x, y)
    }

    /// The width of the button that opens the menu or the grid.
    pub(super) fn start_w(&self) -> i32 {
        if self.is_modern() {
            ACTIVITIES_W
        } else {
            super::BUTTON_W
        }
    }

    /// The bell, then the clock: at the right end, or in the middle of the top bar.
    pub(super) fn bell_x(&self) -> i32 {
        if self.is_modern() {
            (self.screen.0 - super::BELL_W - super::CLOCK_W) / 2
        } else {
            self.screen.0 - super::CLOCK_W - super::BELL_W
        }
    }

    pub(super) fn clock_x(&self) -> i32 {
        self.bell_x() + super::BELL_W
    }

    /// Room from the screen's right edge to the end of the network's place.
    pub(super) fn link_w(&self) -> i32 {
        let after = if self.is_modern() { 4 } else { super::CLOCK_W + super::BELL_W };
        super::LINK_W - super::CLOCK_W - super::BELL_W + after
    }

    pub(super) fn dock(&self) -> (Rect, Vec<Rect>) {
        dock_layout(self.screen, self.tasks().len())
    }

    fn dock_items(&self) -> Vec<(Rect, Item)> {
        let tasks = self.tasks();
        let what = (0..PINNED.len()).map(Item::Pinned).chain(tasks.into_iter().map(Item::Window));
        self.dock().1.into_iter().zip(what).collect()
    }

    /// A click on the dock at `x`.
    pub(super) fn dock_click(&mut self, x: i32) {
        match self.dock_items().into_iter().find(|(r, _)| x >= r.x && x < r.x + r.w) {
            Some((_, Item::Pinned(k))) => self.launch(&[PINNED[k].0]),
            Some((_, Item::Window(i))) => self.task_click(i),
            None => {}
        }
    }

    pub(super) fn draw_dock(&self, c: &mut Canvas) {
        let (dock, _) = self.dock();
        c.shadow(dock.x, dock.y, dock.w, dock.h, 10);
        c.round(dock.x - 1, dock.y - 1, dock.w + 2, dock.h + 2, 15, ui::BORDER);
        c.round(dock.x, dock.y, dock.w, dock.h, 14, 0x2f2f2f);
        self.backdrop.glass(c, dock, 14, 0x2f2f2f, 218);
        let tasks = self.tasks().len();
        for (r, item) in self.dock_items() {
            if r.has(self.pointer.0, self.pointer.1) {
                c.round(r.x + 1, r.y + 4, r.w - 2, r.h - 8, 8, 0x474747);
            }
            let size = 40.min(r.w - 8).max(8);
            let kind = match item {
                Item::Pinned(k) => PINNED[k].1,
                Item::Window(i) => self.icon_of(i),
            };
            ui::icon(c, kind, r.x + (r.w - size) / 2, r.y + (r.h - size) / 2 - 2, size);
            // A dot under each open window, a wider one in the accent colour for the active.
            if let Item::Window(i) = item {
                let active = self.focus.as_ref() == Some(&self.windows[i].surface);
                let (w, colour) = if active { (14, ui::ACCENT) } else { (5, 0x9a9a9a) };
                c.round(r.x + (r.w - w) / 2, r.y + r.h - 6, w, 4, 2, colour);
            }
            if tasks > 0 && item == Item::Pinned(PINNED.len() - 1) {
                c.fill(r.x + r.w + GAP / 2, r.y + 12, 1, r.h - 24, 0x5a5a5a);
            }
        }
        // The keyboard's icon stays marked while the keyboard is up.
        if self.osk_area().is_some() {
            if let Some((r, _)) = self.dock_items().into_iter().find(|(_, i)| *i == Item::Pinned(PINNED.len() - 1)) {
                c.fill(r.x + 8, r.y + r.h - 4, r.w - 16, 2, ui::ACCENT);
            }
        }
    }

    /// Change the layout in use, keeping the windows within the new room.
    pub(super) fn set_layout(&mut self, name: &str) {
        let modern = name == "modern";
        if modern != self.modern {
            self.modern = modern;
            (self.menu, self.popup) = (false, None);
            self.resized(self.screen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widest_date_and_the_time_fit_the_clock() {
        for text in ["30/12/2026", "28/08/2088", "88/88/8888", "00:00", "23:59"] {
            assert!(crate::canvas::text_width(text) <= super::super::CLOCK_W - 8, "{} is {} wide", text, crate::canvas::text_width(text));
        }
        // Two lines of text stay inside the panel.
        assert!(2 * crate::canvas::GLYPH_H + 6 <= super::super::PANEL_H);
    }

    #[test]
    fn a_dialog_takes_the_icon_of_its_program_or_its_main_window() {
        // Chrome's Save dialog: titled "Save File", main window "... - Google Chrome".
        assert_eq!(pick_icon([("Save File", ""), ("drop test - Google Chrome", "google-chrome")]), "chrome");
        assert_eq!(pick_icon([("Save File", "chromium-browser")]), "chromium");
        assert_eq!(pick_icon([("Home - Files", "")]), "folder");
        assert_eq!(pick_icon([("Terminal", "google-chrome")]), "term");
        assert_eq!(pick_icon(std::iter::empty()), "folder");
    }

    #[test]
    fn the_dock_stays_on_the_screen() {
        for screen in [(640, 480), (1920, 1080)] {
            for windows in [0, 3, 30] {
                let (dock, items) = dock_layout(screen, windows);
                assert_eq!(items.len(), PINNED.len() + windows);
                assert!(dock.x >= 0 && dock.x + dock.w <= screen.0, "{:?} {}", screen, windows);
                assert!(dock.y + dock.h <= screen.1 && dock.y >= screen.1 - DOCK_SPACE);
                assert!(items.windows(2).all(|p| p[0].x + p[0].w <= p[1].x));
                assert!(items.iter().all(|i| i.x >= dock.x && i.x + i.w <= dock.x + dock.w));
            }
        }
    }

    #[test]
    fn a_window_has_the_icon_of_its_program() {
        for (title, kind) in [("Terminal", "term"), ("*notes.txt - Text editor", "edit"), ("a.png - Image viewer", "view"), ("Home", "folder"), ("Settings", "settings"), ("page - Chromium", "chromium")] {
            assert_eq!(window_icon(title), kind, "{}", title);
        }
    }
}
