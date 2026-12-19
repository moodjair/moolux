//! The start menu: groups on the left, the chosen group's entries on the right, and "Lock
//! screen" and "Log out" below the groups. Typing finds entries of every group. It works
//! with the mouse, the arrow keys and Enter, and by touch; a list too long for the screen
//! has a "More" row.

use super::{State, PANEL_H};
use crate::apps;
use crate::canvas::{Canvas, GLYPH_H};
use crate::chromium::Browser;
use crate::panel;
use crate::ui;

const RAIL_W: i32 = 52;
const CAT_W: i32 = 176;
/// The modern layout's grid of applications: the size of a place in it, where the search
/// field and the first row are below the top bar.
const CELL: (i32, i32) = (128, 112);
const SEARCH_Y: i32 = 22;
const GRID_Y: i32 = 82;
const LIST_W: i32 = 332;
pub const MENU_W: i32 = RAIL_W + CAT_W + LIST_W;
/// Above the entries: the search field.
const HEAD: i32 = 54;
/// Spacious Mint-style row height for categories and applications.
const ROW_H: i32 = 34;

/// Top quick-launch icons and bottom session/power icons on the left rail.
const RAIL_TOP: [(&str, &str); 4] = [("Settings", "settings"), ("Terminal", "term"), ("File explorer", "files"), ("Web browser", "browser")];
const RAIL_BOT: [(&str, &str); 4] = [("Lock screen", "lock"), ("Log out", "logout"), ("Restart", "restart"), ("Power off", "poweroff")];

/// The groups, in the order shown; empty ones are left out.
const ALL_GROUP: &str = "All Applications";
const GROUPS: [&str; 5] = ["Internet", "Office", "Programming", "Media", "System"];

/// Menu entries: label, group (none for the two below the groups) and the arguments `desk`
/// is started with.
pub const MENU: [(&str, &str, &[&str]); 28] = [
    ("Web browser", "Internet", &["browser"]),
    ("Private browser", "Internet", &["browser", "--private"]),
    // Only listed when their add-ons are installed.
    ("Chromium", "Internet", &["chromium"]),
    ("Google Chrome", "Internet", &["chrome"]),
    ("File explorer", "System", &["files"]),
    ("Text editor", "Office", &["edit"]),
    ("Image viewer", "Media", &["view"]),
    ("Screenshot / Snip", "Media", &["snip"]),
    ("Media player", "Media", &["play"]),
    ("Document viewer", "Office", &["pdf"]),
    ("Terminal", "System", &["term"]),
    ("Calculator", "Office", &["calc"]),
    ("Network", "System", &["network"]),
    ("Software", "System", &["store"]),
    ("Task manager", "System", &["tasks"]),
    ("Disks", "System", &["disks"]),
    ("System logs", "System", &["logs"]),
    ("Settings", "System", &["settings"]),
    // Only in the live session (see `entries`).
    ("Install MooLux", "System", &["install"]),
    ("System monitor", "System", &["term", "top"]),
    ("Midnight Commander", "System", &["term", "mc"]),
    ("Keep awake", "System", &["keepawake"]),
    ("Suspend", "System", &["suspend"]),
    ("Quick settings", "System", &["quick"]),
    ("Lock screen", "", &["lock"]),
    ("Log out", "", &["logout"]),
    ("Restart", "", &["restart"]),
    ("Power off", "", &["poweroff"]),
];

#[derive(Clone)]
pub struct Entry {
    pub label: String,
    group: &'static str,
    pub(super) args: Vec<String>,
}

/// What an open menu holds.
#[derive(Default)]
pub struct Menu {
    pub(super) entries: Vec<Entry>,
    /// The group shown, the entry the keys are on, and the page of a long list.
    group: &'static str,
    chosen: usize,
    page: usize,
    /// The caret of the search field.
    input: ui::TextInput,
}

/// Where things are for the entries now listed.
struct Layout {
    groups: Vec<&'static str>,
    list: Vec<Entry>,
    rows: usize,
    page_size: usize,
    top: i32,
}

pub(super) fn icon(args: &[String]) -> &str {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["term", "top"] => "tasks",
        ["term", "mc"] => "mc",
        // An add-on has an icon of its own, under its id (see `ui::icon`).
        ["chromium", ..] => "chromium",
        ["chrome", ..] => "chrome",
        ["app", _, ..] => args[1].as_str(),
        [] => "logout",
        ["restart"] => "restart",
        ["keepawake"] | ["suspend"] | ["quick"] => "monitor",
        ["snip"] => "view",
        ["poweroff"] => "poweroff",
        _ => args[0].as_str(),
    }
}

/// Every program the menu lists, by name, with what starts it.
pub(super) fn programs(home: &str) -> Vec<(String, Vec<String>)> {
    entries(home).into_iter().map(|e| (e.label, e.args)).collect()
}

/// What the menu lists now: the programs of the system and the add-ons installed, and what
/// ArtCraft Launcher put in the user's own menu.
fn entries(home: &str) -> Vec<Entry> {
    let mut all: Vec<Entry> = MENU
        .iter()
        .filter(|m| [Browser::Chromium, Browser::Chrome].iter().all(|b| m.2 != [b.command()] || b.installed()))
        // A system that is installed has nothing to install.
        .filter(|m| m.2 != ["install"] || crate::installer::live())
        .map(|&(label, group, args)| Entry { label: label.into(), group, args: args.iter().map(|a| a.to_string()).collect() })
        .collect();
    for app in apps::APPS.iter().filter(|a| apps::version(a.id).is_some()) {
        all.push(Entry { label: app.name.into(), group: app.group, args: vec!["app".into(), app.id.into()] });
    }
    for (label, file) in apps::user_entries(home) {
        all.push(Entry { label, group: "Office", args: vec!["app".into(), "artcraft".into(), "--entry".into(), file.to_string_lossy().into_owned()] });
    }
    // The web apps of Settings -> Web Apps, when a browser is there to run them.
    if Browser::Chromium.installed() {
        for (name, url) in crate::webapps::load(home) {
            all.push(Entry { label: name, group: "Internet", args: crate::webapps::command(&url) });
        }
    }
    all
}

impl State {
    pub(super) fn open_menu(&mut self) {
        self.menu = true;
        self.menu_since = self.animations_on().then(std::time::Instant::now);
        self.search.clear();
        let home = self.session.as_ref().map_or_else(String::new, |s| s.user.home.clone());
        self.start_menu = Menu { entries: entries(&home), group: ALL_GROUP, chosen: 0, page: 0, input: Default::default() };
        ui::caret_show();
    }

    /// How much of the menu shows while it fades in (0 to 255): none of the time once it is open.
    pub(super) fn menu_alpha(&self) -> Option<u32> {
        let ms = self.menu_since?.elapsed().as_millis();
        (self.menu && ms < MENU_FADE_MS).then(|| (ease_out(ms as f32 / MENU_FADE_MS as f32) * 255.0) as u32)
    }

    /// Called every round: a popup of another kind than before starts to fade in (it is the
    /// same popup when only its contents change, such as the volume being moved).
    pub(super) fn note_popup(&mut self) {
        let kind = self.popup.as_ref().map(std::mem::discriminant);
        if kind == self.popup_kind {
            return;
        }
        self.popup_kind = kind;
        self.popup_since = None;
        if kind.is_some() {
            self.popup_since = self.animations_on().then(std::time::Instant::now);
        }
    }

    /// The user's `animations=` setting: on unless it says `off`. It is read when something
    /// starts to move, not every frame.
    pub(super) fn animations_on(&self) -> bool {
        let home = self.session.as_ref().map(|s| s.user.home.clone());
        animations_enabled(super::setting(home.as_deref(), "animations=").as_deref())
    }

    /// How much of the popup shows while it fades in (0 to 255).
    pub(super) fn popup_alpha(&self) -> Option<u32> {
        let ms = self.popup_since?.elapsed().as_millis();
        (self.popup.is_some() && ms < MENU_FADE_MS).then(|| (ease_out(ms as f32 / MENU_FADE_MS as f32) * 255.0) as u32)
    }

    pub(super) fn popup_fading(&self) -> bool {
        self.popup_alpha().is_some()
    }

    pub(super) fn menu_fading(&self) -> bool {
        self.menu_alpha().is_some()
    }

    /// What the menu covers, shadow included.
    pub(super) fn menu_area(&self) -> ui::Rect {
        if self.is_modern() {
            return ui::Rect { x: 0, y: 0, w: self.screen.0, h: self.screen.1 };
        }
        let top = self.menu_layout().top - HEAD - 16;
        ui::Rect { x: 0, y: top, w: MENU_W + 16, h: self.screen.1 - PANEL_H + 8 - top }
    }

    fn menu_layout(&self) -> Layout {
        let all = &self.start_menu.entries;
        let mut groups: Vec<&str> = vec![ALL_GROUP];
        groups.extend(GROUPS.into_iter().filter(|g| all.iter().any(|e| e.group == *g)));
        let mut list: Vec<Entry> = if self.search.is_empty() {
            if self.start_menu.group == ALL_GROUP {
                all.iter().filter(|e| !e.group.is_empty()).cloned().collect()
            } else {
                all.iter().filter(|e| e.group == self.start_menu.group).cloned().collect()
            }
        } else {
            let labels: Vec<&str> = all.iter().map(|e| e.label.as_str()).collect();
            panel::find_entries(&labels, &self.search).into_iter().map(|i| all[i].clone()).collect()
        };
        if self.search.is_empty() && self.start_menu.group == ALL_GROUP {
            list.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
        }
        let min_rows = menu_rows(self.screen.1);
        let room = ((self.screen.1 - PANEL_H - HEAD - 16) / ROW_H).max(4) as usize;
        let rows = min_rows.min(room);
        let page_size = rows;
        Layout { groups, list, rows, page_size, top: self.screen.1 - PANEL_H - ROW_H * rows as i32 - 8 }
    }

    /// Every entry that matches the search, for the grid.
    fn grid_list(&self) -> Vec<Entry> {
        let all = &self.start_menu.entries;
        if self.search.is_empty() {
            return all.clone();
        }
        let labels: Vec<&str> = all.iter().map(|e| e.label.as_str()).collect();
        panel::find_entries(&labels, &self.search).into_iter().map(|i| all[i].clone()).collect()
    }

    fn grid(&self) -> Grid {
        grid(self.screen, self.grid_list().len())
    }

    /// The entry at a point of the grid, by its number.
    fn grid_at(&self, x: i32, y: i32) -> Option<usize> {
        let g = self.grid();
        let first = self.start_menu.page.min(g.pages - 1) * g.per_page();
        let (col, row) = ((x - g.left).div_euclid(CELL.0), (y - PANEL_H - GRID_Y).div_euclid(CELL.1));
        let inside = (0..g.cols as i32).contains(&col) && (0..g.rows as i32).contains(&row);
        inside.then(|| first + row as usize * g.cols + col as usize).filter(|&i| i < self.grid_list().len())
    }

    /// Whether a point is on the open menu.
    pub(super) fn on_menu(&self, x: i32, y: i32) -> bool {
        // The grid takes the whole screen below the top bar.
        if self.is_modern() {
            return y >= PANEL_H;
        }
        x >= 0 && x < MENU_W && y >= self.menu_layout().top - HEAD && y < self.screen.1 - PANEL_H
    }

    /// Whether something that can be chosen is at this point of the open menu.
    pub(super) fn menu_has_entry(&self, x: i32, y: i32) -> bool {
        if self.is_modern() {
            return self.grid_at(x, y).is_some();
        }
        self.on_menu(x, y) && y >= self.menu_layout().top
    }

    fn start(&mut self, entry: &Entry) {
        self.menu = false;
        let args: Vec<&str> = entry.args.iter().map(String::as_str).collect();
        self.launch(&args);
    }

    fn special(&mut self, label: &str) {
        if let Some(e) = self.start_menu.entries.iter().find(|e| e.label == label).cloned() {
            self.start(&e);
        }
    }

    /// The program of the list at a point of the classic menu.
    fn menu_entry_at(&self, x: i32, y: i32) -> Option<Entry> {
        let l = self.menu_layout();
        if x < RAIL_W + CAT_W || y < l.top {
            return None;
        }
        let row = ((y - l.top) / ROW_H) as usize;
        let top = self.start_menu.page.min(l.list.len().saturating_sub(l.page_size));
        l.list.get(top + row).filter(|_| row < l.page_size).cloned()
    }

    /// The right button on a program of the menu: pin it, or put it on the desktop.
    pub(super) fn menu_context(&mut self, x: i32, y: i32) {
        let found = if self.is_modern() {
            self.grid_at(x, y).and_then(|i| self.grid_list().get(i).cloned())
        } else {
            self.menu_entry_at(x, y)
        };
        let Some(found) = found else { return };
        if let Some(i) = self.start_menu.entries.iter().position(|e| e.label == found.label) {
            self.open_pin_menu(super::pins::Target::Entry(i), x, y);
        }
    }

    /// A click or tap on the menu (see `on_menu`).
    pub(super) fn menu_click(&mut self, x: i32, y: i32) {
        if self.is_modern() {
            let list = self.grid_list();
            match self.grid_at(x, y).and_then(|i| list.get(i)) {
                Some(e) => self.start(&e.clone()),
                // A click beside the programs and the search field closes the grid.
                None if !search_field(self.screen).has(x, y) => self.menu = false,
                None => {}
            }
            return;
        }
        let l = self.menu_layout();
        let menu_top = l.top - HEAD;
        let panel_y = self.screen.1 - PANEL_H;
        if x < RAIL_W {
            for (k, (label, _)) in RAIL_TOP.iter().enumerate() {
                let ry = menu_top + 10 + k as i32 * 44;
                if y >= ry && y < ry + 38 {
                    self.special(label);
                    return;
                }
            }
            for (k, (label, _)) in RAIL_BOT.iter().enumerate() {
                let ry = panel_y - 10 - (RAIL_BOT.len() - k) as i32 * 44;
                if y >= ry && y < ry + 38 {
                    self.special(label);
                    return;
                }
            }
            return;
        }
        if y < l.top {
            return;
        }
        let row = ((y - l.top) / ROW_H) as usize;
        if x < RAIL_W + CAT_W {
            if let Some(&g) = l.groups.get(row) {
                self.search.clear();
                (self.start_menu.group, self.start_menu.chosen, self.start_menu.page) = (g, 0, 0);
            }
        } else if row < l.page_size {
            let max_top = l.list.len().saturating_sub(l.page_size);
            let top_idx = self.start_menu.page.min(max_top);
            if let Some(e) = l.list.get(top_idx + row) {
                self.start(&e.clone());
            }
        }
    }

    /// The mouse over a group shows it.
    pub(super) fn menu_hover(&mut self) {
        let (x, y) = self.pointer;
        if self.is_modern() || !self.search.is_empty() || x < RAIL_W || x >= RAIL_W + CAT_W || !self.on_menu(x, y) {
            return;
        }
        let l = self.menu_layout();
        if y >= l.top {
            if let Some(&g) = l.groups.get(((y - l.top) / ROW_H) as usize) {
                if g != self.start_menu.group {
                    (self.start_menu.group, self.start_menu.chosen, self.start_menu.page) = (g, 0, 0);
                }
            }
        }
    }

    /// A key while the menu is open: Linux key codes for arrows, Enter and Backspace;
    /// anything typed searches.
    pub(super) fn menu_key(&mut self, code: u32, typed: &str, ctrl: bool) {
        ui::caret_show();
        if self.is_modern() {
            // Arrows walk the grid: across by one, up and down by a row.
            let (g, count) = (self.grid(), self.grid_list().len());
            let step = match code {
                105 => Some(-1),
                106 => Some(1),
                103 => Some(-(g.cols as isize)),
                108 => Some(g.cols as isize),
                _ => None,
            };
            if let Some(step) = step.filter(|_| count > 0) {
                self.start_menu.chosen = (self.start_menu.chosen as isize + step).rem_euclid(count as isize) as usize;
                self.start_menu.page = self.start_menu.chosen / g.per_page();
                return;
            }
            if let 28 | 96 = code {
                if let Some(e) = self.grid_list().get(self.start_menu.chosen).cloned() {
                    self.start(&e);
                }
                return;
            }
        }
        // While something is being searched for, these edit the words. The grid keeps
        // left and right for walking its places.
        let edits = matches!(code, 14 | 111) || ctrl || !self.is_modern() && matches!(code, 102 | 105 | 106 | 107);
        if edits && (!self.search.is_empty() || matches!(code, 14 | 111)) {
            let before = self.search.clone();
            self.start_menu.input.key(&mut self.search, typed.as_bytes(), ctrl, 24);
            if before != self.search {
                (self.start_menu.chosen, self.start_menu.page) = (0, 0);
            }
            return;
        }
        let l = self.menu_layout();
        let count = l.list.len();
        match code {
            28 | 96 => {
                if let Some(e) = l.list.get(self.start_menu.chosen) {
                    self.start(&e.clone());
                }
            }
            // Up and down.
            103 | 108 if count > 0 => {
                self.start_menu.chosen = (self.start_menu.chosen + if code == 103 { count - 1 } else { 1 }) % count;
                let max_top = count.saturating_sub(l.page_size);
                if self.start_menu.chosen < self.start_menu.page {
                    self.start_menu.page = self.start_menu.chosen;
                } else if self.start_menu.chosen >= self.start_menu.page + l.page_size {
                    self.start_menu.page = (self.start_menu.chosen + 1 - l.page_size).min(max_top);
                }
            }
            // Left and right: the group before or after.
            105 | 106 if self.search.is_empty() && !l.groups.is_empty() => {
                let at = l.groups.iter().position(|g| *g == self.start_menu.group).unwrap_or(0);
                let n = l.groups.len();
                self.start_menu.group = l.groups[(at + if code == 105 { n - 1 } else { 1 }) % n];
                (self.start_menu.chosen, self.start_menu.page) = (0, 0);
            }
            _ => {
                if !typed.is_empty() && typed.chars().all(|c| !c.is_control()) && self.start_menu.input.key(&mut self.search, typed.as_bytes(), false, 24) {
                    (self.start_menu.chosen, self.start_menu.page) = (0, 0);
                }
            }
        }
    }

    /// Mouse wheel over the open grid or Classic application list.
    pub(super) fn grid_wheel(&mut self, steps: i32) -> bool {
        if !self.menu {
            return false;
        }
        if !self.is_modern() {
            let l = self.menu_layout();
            let max_top = l.list.len().saturating_sub(l.page_size) as i64;
            self.start_menu.page = (self.start_menu.page as i64 + steps as i64).clamp(0, max_top) as usize;
            return true;
        }
        let g = self.grid();
        self.start_menu.page = (self.start_menu.page as i64 + steps.signum() as i64).clamp(0, g.pages as i64 - 1) as usize;
        self.start_menu.chosen = self.start_menu.page * g.per_page();
        true
    }

    fn draw_grid(&self, c: &mut Canvas) {
        let (w, h) = self.screen;
        // What is behind stays, dimmed.
        c.shade(0, PANEL_H, w, h - PANEL_H, 205);
        let field = search_field(self.screen);
        c.round(field.x, field.y, field.w, field.h, 16, if self.search.is_empty() { 0x565656 } else { ui::ACCENT });
        c.round(field.x + 1, field.y + 1, field.w - 2, field.h - 2, 15, ui::FIELD);
        let text_y = field.y + (field.h - GLYPH_H) / 2;
        if self.search.is_empty() {
            c.text(field.x + 16, text_y, "Type to search", ui::DIM);
        } else {
            self.start_menu.input.draw(c, (field.x + 16, text_y), ((field.w - 32) / crate::canvas::glyph_w()) as usize, &self.search, false, true);
        }
        let list = self.grid_list();
        let g = self.grid();
        let page = self.start_menu.page.min(g.pages - 1);
        let over = self.grid_at(self.pointer.0, self.pointer.1);
        if list.is_empty() {
            c.text((w - crate::canvas::text_width("Nothing found")) / 2, PANEL_H + GRID_Y + 20, "Nothing found", ui::DIM);
        }
        for (k, e) in list.iter().enumerate().skip(page * g.per_page()).take(g.per_page()) {
            let at = k - page * g.per_page();
            let (x, y) = (g.left + (at % g.cols) as i32 * CELL.0, PANEL_H + GRID_Y + (at / g.cols) as i32 * CELL.1);
            if k == self.start_menu.chosen || over == Some(k) {
                c.round(x + 4, y + 2, CELL.0 - 8, CELL.1 - 6, 10, 0x4a5a40);
            }
            ui::icon(c, icon(&e.args), x + (CELL.0 - 64) / 2, y + 10, 64);
            let label = ui::clip(&e.label, ((CELL.0 - 8) / crate::canvas::glyph_w()) as usize);
            c.text(x + (CELL.0 - crate::canvas::text_width(&label)) / 2, y + 82, &label, 0xffffff);
        }
        // A dot for each page.
        if g.pages > 1 {
            for p in 0..g.pages {
                let x = w / 2 - g.pages as i32 * 8 + p as i32 * 16 + 8;
                c.circle(x, h - 14, 4, if p == page { 0xffffff } else { 0x6a6a6a });
            }
        }
    }

    pub(super) fn draw_menu(&self, c: &mut Canvas) {
        if self.is_modern() {
            return self.draw_grid(c);
        }
        let l = self.menu_layout();
        let (top, panel) = (l.top, self.screen.1 - PANEL_H);
        let menu_top = top - HEAD;
        c.shadow(0, menu_top, MENU_W, panel - menu_top, 12);
        c.round(0, menu_top, MENU_W, panel - menu_top + 6, 8, 0x222226);
        self.backdrop.glass(c, ui::Rect { x: 0, y: menu_top, w: MENU_W, h: panel - menu_top }, 8, 0x222226, 240);
        // Darker left icon rail (Mint Cinnamon style).
        c.round(0, menu_top, RAIL_W, panel - menu_top + 6, 8, 0x303036);
        c.fill(RAIL_W - 6, menu_top, 6, panel - menu_top, 0x303036);
        c.fill(RAIL_W, menu_top, 1, panel - menu_top, 0x303036);
        let (px, py) = self.pointer;
        let over_rect = |x: i32, y: i32, w: i32, h: i32| px >= x && px < x + w && py >= y && py < y + h;
        // Rail: quick-launch at top, session/power at bottom.
        for (k, (_, kind)) in RAIL_TOP.iter().enumerate() {
            let (rx, ry) = (7, menu_top + 10 + k as i32 * 44);
            let hovered = over_rect(rx, ry, 38, 38);
            c.round(rx, ry, 38, 38, 8, if hovered { ui::SELECT } else { 0x222226 });
            ui::icon(c, kind, rx + 7, ry + 7, 24);
        }
        let mut named = None;
        for (k, (label, _)) in RAIL_TOP.iter().enumerate() {
            let ry = menu_top + 10 + k as i32 * 44;
            if over_rect(7, ry, 38, 38) {
                named = Some((RAIL_W + 4, ry + 6, crate::canvas::text_width(label) + 16, *label));
            }
        }
        for (k, (label, kind)) in RAIL_BOT.iter().enumerate() {
            let (rx, ry) = (7, panel - 10 - (RAIL_BOT.len() - k) as i32 * 44);
            let hovered = over_rect(rx, ry, 38, 38);
            c.round(rx, ry, 38, 38, 8, if hovered { ui::SELECT } else { 0x222226 });
            ui::icon(c, kind, rx + 7, ry + 7, 24);
            if hovered {
                // What it does, beside it: an icon alone is a guess when it switches off.
                let wide = crate::canvas::text_width(label) + 16;
                named = Some((RAIL_W + 4, ry + 6, wide, *label));
            }
        }
        // Wide search bar across columns 2 & 3.
        let field = ui::Rect { x: RAIL_W + 12, y: menu_top + 12, w: CAT_W + LIST_W - 24, h: 32 };
        c.round(field.x, field.y, field.w, field.h, 6, if self.search.is_empty() { 0x484848 } else { ui::ACCENT });
        c.round(field.x + 1, field.y + 1, field.w - 2, field.h - 2, 5, ui::FIELD);
        c.circle(field.x + field.w - 18, field.y + 14, 5, 0x9d9d9d);
        c.circle(field.x + field.w - 18, field.y + 14, 3, ui::FIELD);
        for k in 0..4 {
            c.fill(field.x + field.w - 15 + k, field.y + 18 + k, 2, 2, 0x9d9d9d);
        }
        if self.search.is_empty() {
            c.text(field.x + 12, field.y + 8, "Type to search...", ui::DIM);
        } else {
            self.start_menu.input.draw(c, (field.x + 12, field.y + 8), ((field.w - 40) / crate::canvas::glyph_w()) as usize, &self.search, false, true);
        }
        c.fill(RAIL_W + CAT_W, top, 1, panel - top - 8, 0x404040);
        let over = |x: i32, w: i32, y: i32| px >= x && px < x + w && py >= y && py < y + ROW_H;
        let text_y = (ROW_H - GLYPH_H) / 2;
        let group_icon = |g: &str| match g {
            ALL_GROUP => "moolux",
            "Internet" => "browser",
            "Office" => "edit",
            "Programming" => "term",
            "Media" => "view",
            "System" => "settings",
            _ => "files",
        };
        for (row, &group) in l.groups.iter().enumerate() {
            let y = top + row as i32 * ROW_H;
            if self.search.is_empty() && group == self.start_menu.group {
                c.round(RAIL_W + 8, y + 2, CAT_W - 16, ROW_H - 4, 5, ui::SELECT);
            }
            ui::icon(c, group_icon(group), RAIL_W + 14, y + 6, 22);
            c.text(RAIL_W + 44, y + text_y, group, 0xe1e1e1);
        }
        let list_x = RAIL_W + CAT_W;
        if l.list.is_empty() {
            c.text(list_x + 18, top + text_y, "Nothing found", ui::DIM);
            return;
        }
        let max_top = l.list.len().saturating_sub(l.page_size);
        let first = self.start_menu.page.min(max_top);
        let bar_w = if l.list.len() > l.page_size { ui::SCROLL_W + 4 } else { 0 };
        for (row, e) in l.list.iter().skip(first).take(l.page_size).enumerate() {
            let y = top + row as i32 * ROW_H;
            if first + row == self.start_menu.chosen || over(list_x, LIST_W - bar_w, y) {
                c.round(list_x + 8, y + 2, LIST_W - 16 - bar_w, ROW_H - 4, 5, ui::SELECT);
            }
            ui::icon(c, icon(&e.args), list_x + 14, y + 5, 24);
            c.text(list_x + 48, y + text_y, &ui::clip(&e.label, ((LIST_W - 60 - bar_w) / crate::canvas::glyph_w()) as usize), 0xe1e1e1);
        }
        if l.list.len() > l.page_size {
            let bar = ui::Scrollbar {
                track: ui::Rect { x: MENU_W - ui::SCROLL_W - 4, y: top + 2, w: ui::SCROLL_W, h: l.rows as i32 * ROW_H - 4 },
                total: l.list.len(),
                shown: l.page_size,
                top: first,
            };
            bar.draw(c);
        }
        if let Some((x, y, wide, label)) = named {
            c.round(x, y, wide, 26, 6, 0x111111);
            c.text(x + 8, y + 5, label, 0xf0f0f0);
        }
    }
}

struct Grid {
    cols: usize,
    rows: usize,
    pages: usize,
    left: i32,
}

impl Grid {
    fn per_page(&self) -> usize {
        self.cols * self.rows
    }
}

/// How long the menu takes to appear.
const MENU_FADE_MS: u128 = 140;

/// What the `animations=` setting says: on, unless it is `off`.
pub(super) fn animations_enabled(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("off")
}

/// How much of the new picture shows while the whole screen fades into it (0 to 255), `done`
/// being how far the fade is (0 to 1): the same curve as the menu and the popups.
pub(super) fn crossfade_alpha(done: f32) -> u32 {
    (ease_out(done) * 255.0) as u32
}

/// A curve that starts fast and settles gently: 0 to 1.
pub(super) fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// How many rows the Start menu shows: ten, twelve on a tall screen so that fewer
/// programs need scrolling.
fn menu_rows(screen_h: i32) -> usize {
    let base = (RAIL_TOP.len() + RAIL_BOT.len() + 2).max(10);
    if screen_h >= 900 { base.max(12) } else { base }
}

fn grid(screen: (i32, i32), count: usize) -> Grid {
    let cols = ((screen.0 - 40) / CELL.0).clamp(1, 7) as usize;
    let rows = ((screen.1 - PANEL_H - GRID_Y - 30) / CELL.1).max(1) as usize;
    Grid { cols, rows, pages: count.div_ceil(cols * rows).max(1), left: (screen.0 - cols as i32 * CELL.0) / 2 }
}

fn search_field(screen: (i32, i32)) -> ui::Rect {
    let w = 360.min(screen.0 - 20);
    ui::Rect { x: (screen.0 - w) / 2, y: PANEL_H + SEARCH_Y, w, h: 32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_are_on_unless_switched_off() {
        assert!(animations_enabled(None) && animations_enabled(Some("on")) && animations_enabled(Some("")));
        assert!(!animations_enabled(Some("off")) && !animations_enabled(Some(" off\n")));
        // The whole-screen fade (workspaces, windows opening and put away) starts at the old
        // picture, ends at the new one, and never goes back.
        assert_eq!((crossfade_alpha(0.0), crossfade_alpha(1.0)), (0, 255));
        assert!((0..100).all(|i| crossfade_alpha((i + 1) as f32 / 100.0) >= crossfade_alpha(i as f32 / 100.0)));
    }

    #[test]
    fn the_menu_eases_out() {
        assert_eq!((ease_out(0.0), ease_out(1.0), ease_out(2.0)), (0.0, 1.0, 1.0));
        // Fast at the start, slow at the end, never going back.
        assert!(ease_out(0.25) > 0.5 && ease_out(0.9) - ease_out(0.8) < ease_out(0.2) - ease_out(0.1));
        assert!((0..100).all(|i| ease_out((i + 1) as f32 / 100.0) >= ease_out(i as f32 / 100.0)));
    }

    #[test]
    fn menu_words_name_menu_entries() {
        // A renamed entry would quietly lose its other words.
        for (label, _) in panel::MENU_WORDS {
            assert!(MENU.iter().any(|m| m.0 == label) || apps::APPS.iter().any(|a| a.name == label), "{} is not in the menu", label);
        }
        for (label, group, _) in MENU {
            assert!(group.is_empty() || GROUPS.contains(&group), "{} is in no group", label);
        }
        let labels: Vec<&str> = MENU.iter().map(|m| m.0).collect();
        for (typed, wanted) in [("konsol", "Terminal"), ("berkas", "File explorer"), ("files", "File explorer"), ("pengaturan", "Settings"), ("terminal", "Terminal")] {
            let first = panel::find_entries(&labels, typed).first().map(|&i| MENU[i].0);
            assert_eq!(first, Some(wanted), "typed {}", typed);
        }
    }

    #[test]
    fn a_tall_screen_gets_a_taller_menu() {
        assert_eq!(menu_rows(768), 10);
        assert_eq!(menu_rows(899), 10);
        assert_eq!(menu_rows(900), 12);
        assert_eq!(menu_rows(1440), 12);
    }

    #[test]
    fn the_grid_fits_the_screen_and_holds_everything() {
        for screen in [(640, 480), (1280, 800), (1920, 1080)] {
            let g = grid(screen, 40);
            assert!(g.left >= 0 && g.left + g.cols as i32 * CELL.0 <= screen.0);
            assert!(PANEL_H + GRID_Y + g.rows as i32 * CELL.1 <= screen.1);
            assert!(g.pages * g.per_page() >= 40 && (g.pages - 1) * g.per_page() < 40);
        }
        assert_eq!(grid((1280, 800), 0).pages, 1);
    }

    #[test]
    fn the_four_ways_out_look_different() {
        let drawn = |kind: &str| {
            let mut px = vec![0u32; 20 * 20];
            ui::icon(&mut Canvas { px: &mut px, w: 20, h: 20 }, kind, 0, 0, 20);
            px
        };
        let all: Vec<Vec<u32>> = ["lock", "logout", "restart", "poweroff", "moolux"].iter().map(|k| drawn(k)).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.iter().filter(|p| **p != 0).count() > 60, "icon {} is nearly empty", i);
            for b in &all[i + 1..] {
                let differ = a.iter().zip(b).filter(|(x, y)| x != y).count();
                assert!(differ > 80, "icons {} and another differ in {} pixels only", i, differ);
            }
        }
    }

    #[test]
    fn every_add_on_has_an_icon_of_its_own() {
        let drawn = |kind: &str, size: i32| {
            let mut px = vec![0u32; (size * size) as usize];
            ui::icon(&mut Canvas { px: &mut px, w: size, h: size }, kind, 0, 0, size);
            px
        };
        let mut kinds: Vec<String> = apps::APPS.iter().map(|a| icon(&["app".into(), a.id.into()]).to_string()).collect();
        for command in ["chromium", "chrome"] {
            kinds.push(icon(&[command.into()]).to_string());
        }
        for size in [20, 32, 40, 64] {
            let mut seen: Vec<Vec<u32>> = ["edit", "logout", "browser", "term", "play", "network"].iter().map(|k| drawn(k, size)).collect();
            for kind in &kinds {
                let picture = drawn(kind, size);
                assert!(!seen.contains(&picture), "{} at {} looks like another icon", kind, size);
                seen.push(picture);
            }
        }
    }
}
