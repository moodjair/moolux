//! The start menu: groups on the left, the chosen group's entries on the right, and "Lock
//! screen" and "Log out" below the groups. Typing finds entries of every group. It works
//! with the mouse, the arrow keys and Enter, and by touch; a list too long for the screen
//! has a "More" row.

use super::{State, ITEM_H, PANEL_H};
use crate::apps;
use crate::canvas::{Canvas, GLYPH_H};
use crate::chromium::Browser;
use crate::panel;
use crate::ui;

const CAT_W: i32 = 130;
/// The modern layout's grid of applications: the size of a place in it, where the search
/// field and the first row are below the top bar.
const CELL: (i32, i32) = (128, 112);
const SEARCH_Y: i32 = 22;
const GRID_Y: i32 = 82;
const LIST_W: i32 = 220;
pub const MENU_W: i32 = CAT_W + LIST_W;
/// Above the entries: the user's name and the search field.
const HEAD: i32 = 66;

/// The groups, in the order shown; empty ones are left out.
const GROUPS: [&str; 5] = ["Internet", "Office", "Programming", "Media", "System"];

/// Menu entries: label, group (none for the two below the groups) and the arguments `desk`
/// is started with.
pub const MENU: [(&str, &str, &[&str]); 27] = [
    ("Web browser", "Internet", &["browser"]),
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
    args: Vec<String>,
}

/// What an open menu holds.
#[derive(Default)]
pub struct Menu {
    entries: Vec<Entry>,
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
    /// Entries on a page; with more than one page the last row turns them.
    page_size: usize,
    pages: usize,
    top: i32,
}

/// What is at the foot of the menu, whatever group is shown.
const FOOTER: [(&str, &str); 4] = [("Lock screen", "lock"), ("Log out", "logout"), ("Restart", "restart"), ("Power off", "poweroff")];

fn icon(args: &[String]) -> &str {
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
    all
}

impl State {
    pub(super) fn open_menu(&mut self) {
        self.menu = true;
        self.search.clear();
        let home = self.session.as_ref().map_or_else(String::new, |s| s.user.home.clone());
        self.start_menu = Menu { entries: entries(&home), group: GROUPS[0], chosen: 0, page: 0, input: Default::default() };
        ui::caret_show();
    }

    fn menu_layout(&self) -> Layout {
        let all = &self.start_menu.entries;
        let groups: Vec<&str> = GROUPS.into_iter().filter(|g| all.iter().any(|e| e.group == *g)).collect();
        let list: Vec<Entry> = if self.search.is_empty() {
            all.iter().filter(|e| e.group == self.start_menu.group).cloned().collect()
        } else {
            let labels: Vec<&str> = all.iter().map(|e| e.label.as_str()).collect();
            panel::find_entries(&labels, &self.search).into_iter().map(|i| all[i].clone()).collect()
        };
        // As tall as the fullest group needs, so that choosing another one moves nothing.
        let fullest = GROUPS.iter().map(|g| all.iter().filter(|e| e.group == *g).count()).max().unwrap_or(0);
        let room = ((self.screen.1 - PANEL_H - HEAD) / ITEM_H).max(4) as usize;
        let rows = fullest.max(groups.len() + FOOTER.len()).min(room);
        let page_size = if list.len() > rows { rows - 1 } else { rows };
        let pages = list.len().div_ceil(page_size).max(1);
        Layout { groups, list, rows, page_size, pages, top: self.screen.1 - PANEL_H - ITEM_H * rows as i32 }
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
        if y < l.top {
            return;
        }
        let row = ((y - l.top) / ITEM_H) as usize;
        if x < CAT_W {
            if row + FOOTER.len() >= l.rows && row < l.rows {
                self.special(FOOTER[row + FOOTER.len() - l.rows].0);
            } else if let Some(&g) = l.groups.get(row) {
                self.search.clear();
                (self.start_menu.group, self.start_menu.chosen, self.start_menu.page) = (g, 0, 0);
            }
        } else if l.pages > 1 && row == l.page_size {
            self.start_menu.page = (self.start_menu.page + 1) % l.pages;
            self.start_menu.chosen = self.start_menu.page * l.page_size;
        } else if row < l.page_size {
            if let Some(e) = l.list.get(self.start_menu.page * l.page_size + row) {
                self.start(&e.clone());
            }
        }
    }

    /// The mouse over a group shows it.
    pub(super) fn menu_hover(&mut self) {
        let (x, y) = self.pointer;
        if self.is_modern() || !self.search.is_empty() || x >= CAT_W || !self.on_menu(x, y) {
            return;
        }
        let l = self.menu_layout();
        if y >= l.top {
            if let Some(&g) = l.groups.get(((y - l.top) / ITEM_H) as usize) {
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
                self.start_menu.page = self.start_menu.chosen / l.page_size;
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

    /// The wheel over the open grid turns its pages; false for the classic menu.
    pub(super) fn grid_wheel(&mut self, steps: i32) -> bool {
        if !self.menu || !self.is_modern() {
            return false;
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
        c.shadow(0, top - HEAD, MENU_W, panel - top + HEAD, 10);
        c.round(0, top - HEAD, MENU_W, panel - top + HEAD + 6, 6, 0x2f2f2f);
        self.backdrop.glass(c, ui::Rect { x: 0, y: top - HEAD, w: MENU_W, h: panel - top + HEAD }, 6, 0x2f2f2f, 232);
        let who = self.session.as_ref().map_or("", |s| s.user.name.as_str());
        let hy = top - HEAD + 6;
        c.circle(18, hy + 11, 10, ui::ACCENT);
        c.glyph(15, hy + 3, who.chars().next().unwrap_or('?').to_ascii_uppercase(), 0xffffff, true);
        c.text(36, hy + 3, who, 0xdadada);
        // The search field: what was typed, or a hint.
        let field = ui::Rect { x: 8, y: top - 34, w: MENU_W - 16, h: 26 };
        c.round(field.x, field.y, field.w, field.h, 4, if self.search.is_empty() { 0x454545 } else { ui::ACCENT });
        c.round(field.x + 1, field.y + 1, field.w - 2, field.h - 2, 3, ui::FIELD);
        // A magnifier.
        c.circle(field.x + 13, field.y + 11, 5, 0x9d9d9d);
        c.circle(field.x + 13, field.y + 11, 3, ui::FIELD);
        for k in 0..4 {
            c.fill(field.x + 16 + k, field.y + 15 + k, 2, 2, 0x9d9d9d);
        }
        if self.search.is_empty() {
            c.text(field.x + 26, field.y + 5, "Type to search", ui::DIM);
        } else {
            self.start_menu.input.draw(c, (field.x + 26, field.y + 5), ((field.w - 34) / crate::canvas::glyph_w()) as usize, &self.search, false, true);
        }
        c.fill(CAT_W, top, 1, panel - top, 0x454545);
        let (px, py) = self.pointer;
        let over = |x: i32, w: i32, y: i32| px >= x && px < x + w && py >= y && py < y + ITEM_H;
        let text_y = (ITEM_H - GLYPH_H) / 2;
        let group_icon = |g: &str| match g {
            "Internet" => "browser",
            "Office" => "edit",
            "Programming" => "term",
            "Media" => "view",
            "System" => "settings",
            _ => "files",
        };
        for (row, &group) in l.groups.iter().enumerate() {
            let y = top + row as i32 * ITEM_H;
            if self.search.is_empty() && group == self.start_menu.group {
                c.round(4, y + 1, CAT_W - 8, ITEM_H - 2, 4, ui::SELECT);
            }
            ui::icon(c, group_icon(group), 8, y + 4, 20);
            c.text(32, y + text_y, group, 0xdadada);
        }
        for (k, (label, kind)) in FOOTER.into_iter().enumerate() {
            let y = top + (l.rows - FOOTER.len() + k) as i32 * ITEM_H;
            if k == 0 {
                c.fill(8, y, CAT_W - 16, 1, 0x454545);
            }
            if over(0, CAT_W, y) {
                c.round(4, y + 1, CAT_W - 8, ITEM_H - 2, 4, ui::SELECT);
            }
            ui::icon(c, kind, 8, y + 4, 20);
            c.text(32, y + text_y, label, 0xdadada);
        }
        if l.list.is_empty() {
            c.text(CAT_W + 14, top + text_y, "Nothing found", ui::DIM);
        }
        let first = self.start_menu.page * l.page_size;
        for (row, e) in l.list.iter().skip(first).take(l.page_size).enumerate() {
            let y = top + row as i32 * ITEM_H;
            if first + row == self.start_menu.chosen || over(CAT_W, LIST_W, y) {
                c.round(CAT_W + 4, y + 1, LIST_W - 8, ITEM_H - 2, 4, ui::SELECT);
            }
            ui::icon(c, icon(&e.args), CAT_W + 10, y + 4, 20);
            c.text(CAT_W + 40, y + text_y, &ui::clip(&e.label, ((LIST_W - 48) / crate::canvas::glyph_w()) as usize), 0xdadada);
        }
        if l.pages > 1 {
            let y = top + l.page_size as i32 * ITEM_H;
            if over(CAT_W, LIST_W, y) {
                c.round(CAT_W + 4, y + 1, LIST_W - 8, ITEM_H - 2, 4, ui::SELECT);
            }
            c.text(CAT_W + 40, y + text_y, &format!("More ({}/{})...", self.start_menu.page + 1, l.pages), ui::DIM);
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
