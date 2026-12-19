//! The file explorer, after Nemo: a toolbar with back, forward, up, home and a path of
//! folder buttons, places, bookmarks and devices at the side, icons, a list with columns or a
//! compact view, tabs, a search by name through the folder and all below it, and a menu on
//! the right button.

mod ops;
pub(crate) use ops::*;
mod view;
mod actions;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::app::{App, Press};
use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::keys::bytes_for;
use crate::ui::{self, Rect};
use crate::{clip, find, ipc};

mod drag;
mod dual;
mod undo;
pub use dual::Dual;
mod job;
mod preview;
mod archive;
pub use drag::drop_helper;

const TOOL_H: i32 = 44;
const TAB_H: i32 = 28;
const SIDE: i32 = 216;
const STATUS_H: i32 = 26;
const HEADER_H: i32 = 24;
const LIST_H: i32 = 28;
const COMPACT: (i32, i32) = (220, 24);
const SIDE_ROW: i32 = 30;
const MENU_W: i32 = 214;
const MENU_ROW: i32 = 22;
const MAX_TABS: usize = 8;
/// The folders Nemo lists under "My Computer", made in the home folder if missing.
const FOLDERS: [&str; 6] = ["Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Folder,
    Picture,
    Pdf,
    Video,
    Audio,
    Code,
    Document,
    Executable,
    Text,
    Archive,
    Other,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Icons,
    List,
    Compact,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Name,
    Size,
    Type,
    Modified,
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    kind: Kind,
    size: u64,
    modified: i64,
}

#[derive(Clone, PartialEq, Debug)]
enum Do {
    Open,
    OpenWithEditor,
    /// Another program than the usual one: a `desk` command, or an add-on.
    OpenWith(&'static str),
    /// A program the ArtCraft Launcher installed: its name and its menu entry.
    OpenWithEntry(String, PathBuf),
    /// Serve it to phones and computers on the same network.
    Share(PathBuf),
    ConnectServer,
    /// Let others on the network send files into this folder.
    Receive(PathBuf),
    SetBackground(PathBuf),
    OpenTab(PathBuf),
    Go(PathBuf),
    Cut,
    Copy,
    Paste,
    Rename,
    Extract,
    Compress,
    CompressZip,
    Trash,
    Restore,
    Delete,
    EmptyTrash,
    NewFolder,
    NewDocument,
    SelectAll,
    Properties,
    /// Put the full path of a file or folder on the clipboard.
    CopyPath(PathBuf),
    /// Turn the execute bits of a file on or off.
    ToggleExec(PathBuf),
    Terminal,
    AddBookmark(PathBuf),
    RemoveBookmark(PathBuf),
    SortBy(Sort),
    Hidden,
    Eject(PathBuf),
}

impl Do {
    fn label(&self, f: &Files) -> String {
        let mark = |on: bool| if on { "* " } else { "  " };
        match self {
            Do::Open => "Open".into(),
            Do::OpenWithEditor => "Open With Text Editor".into(),
            Do::OpenWithEntry(name, _) => format!("Open With {}", name),
            Do::Share(_) => "Share on Wi-Fi (QR Code)".into(),
            Do::ConnectServer => "Connect to Server...".into(),
            Do::Receive(_) => "Receive over Wi-Fi (QR Code)".into(),
            Do::OpenWith(app) => match *app {
                "view" => "Open With Image Viewer",
                "play" => "Open With Media Player",
                "pdf" => "Open With Document Viewer",
                "vlc" => "Open With VLC",
                _ => "Open With OnlyOffice",
            }
            .into(),
            Do::SetBackground(_) => "Set as Background".into(),
            Do::OpenTab(_) => "Open in New Tab".into(),
            Do::Go(_) => "Open".into(),
            Do::Cut => "Cut".into(),
            Do::Copy => "Copy".into(),
            Do::Paste => "Paste".into(),
            Do::Rename => "Rename...".into(),
            Do::Extract => "Extract Here".into(),
            Do::Compress => "Compress...".into(),
            Do::CompressZip => "Compress as .zip".into(),
            Do::Trash => "Move to Trash".into(),
            Do::Restore => "Restore".into(),
            Do::Delete => "Delete Permanently".into(),
            Do::EmptyTrash => "Empty Trash".into(),
            Do::NewFolder => "Create New Folder".into(),
            Do::NewDocument => "Create New Document".into(),
            Do::SelectAll => "Select All".into(),
            Do::Properties => "Properties".into(),
            Do::CopyPath(_) => "Copy Path".into(),
            Do::ToggleExec(p) => if fs::metadata(p).is_ok_and(|m| m.mode() & 0o111 != 0) { "Make Not Executable" } else { "Make Executable" }.into(),
            Do::Terminal => "Open in Terminal".into(),
            Do::AddBookmark(_) => "Add to Bookmarks".into(),
            Do::RemoveBookmark(_) => "Remove Bookmark".into(),
            Do::SortBy(s) => format!("{}Sort by {}", mark(f.sort == *s), sort_name(*s)),
            Do::Hidden => format!("{}Show Hidden Files", mark(f.hidden)),
            Do::Eject(_) => "Eject".into(),
        }
    }
}

impl Files {
    pub fn new(dir: Option<&str>) -> Files {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()));
        for folder in FOLDERS {
            let _ = fs::create_dir(home.join(folder));
        }
        let _ = fs::create_dir_all(home.join(".Trash"));
        let dir = match dir {
            Some("trash") => home.join(".Trash"),
            Some(d) => d.into(),
            None => home.clone(),
        };
        let saved_view = load_view(&home);
        let mut f = Files {
            bookmarks: load_bookmarks(&home),
            home,
            tabs: vec![Tab::at(dir)],
            active: 0,
            all: Vec::new(),
            entries: Vec::new(),
            bar: Default::default(),
            grab: None,
            job: None,
            close_warned: false,
            chosen: BTreeSet::new(),
            view: saved_view,
            zoom: 2,
            sort: Sort::Name,
            reverse: false,
            hidden: false,
            size: (900, 560),
            mods: 0,
            typing: Typing::None,
            history: Default::default(),
            conflict: None,
            message: String::new(),
            popup: None,
            properties: None,
            preview: None,
            archive: None,
            deleting: Vec::new(),
            shown_sticks: Self::sticks(),
            finder: None,
            looking: false,
            view_before: None,
            drag: drag::DragState::default(),
            thumbs: Default::default(),
            glide: Default::default(),
        };
        f.reload();
        f
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn dir(&self) -> PathBuf {
        self.tab().dir.clone()
    }

    /// The sticks that are mounted now, by device name.
    fn sticks() -> Vec<String> {
        let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
        mounts.lines().filter_map(|l| l.split_whitespace().nth(1)?.strip_prefix("/media/").map(String::from)).collect()
    }

    fn side_rows(&self) -> Vec<Side> {
        let mut rows = vec![Side::Heading("My Computer"), Side::Place("Home".into(), self.home.clone(), Kind::Folder)];
        for folder in FOLDERS {
            rows.push(Side::Place(folder.into(), self.home.join(folder), Kind::Folder));
        }
        let recent = recent_dir(&self.home);
        if recent.is_dir() {
            rows.push(Side::Place("Recent".into(), recent, Kind::Folder));
        }
        rows.push(Side::Place("File System".into(), "/".into(), Kind::Other));
        rows.push(Side::Place("Trash".into(), self.home.join(".Trash"), Kind::Archive));
        if !self.bookmarks.is_empty() {
            rows.push(Side::Heading("Bookmarks"));
            rows.extend(self.bookmarks.iter().cloned().map(Side::Bookmark));
        }
        if !self.shown_sticks.is_empty() {
            rows.push(Side::Heading("Devices"));
            rows.extend(self.shown_sticks.iter().cloned().map(Side::Stick));
        }
        rows
    }

    fn side_path(row: &Side) -> Option<PathBuf> {
        match row {
            Side::Heading(_) => None,
            Side::Place(_, p, _) | Side::Bookmark(p) => Some(p.clone()),
            Side::Stick(s) => Some(Path::new("/media").join(s)),
        }
    }

    /// The side panel line at a height, if any.
    fn side_at(&self, y: i32) -> Option<Side> {
        let at = y - self.top() - 6;
        (at >= 0).then(|| self.side_rows().into_iter().nth((at / SIDE_ROW) as usize)).flatten()
    }

    fn in_trash(&self) -> bool {
        self.tab().dir == self.home.join(".Trash")
    }

    fn top(&self) -> i32 {
        TOOL_H + if self.tabs.len() > 1 { TAB_H } else { 0 }
    }

    /// The first line of files, below the column headings in the list.
    fn content_top(&self) -> i32 {
        self.top() + if self.view == View::List { HEADER_H } else { 0 }
    }

    fn reload(&mut self) {
        let dir = self.dir();
        let query = self.tab().search.clone();
        if !query.is_empty() {
            // Search the folder and everything below it, in the background: the hits come
            // in through `ready`, listed with the folder each is in.
            self.finder = Some(find::Search::start(dir, &query, self.hidden));
            self.looking = true;
            self.all.clear();
            if self.view_before.is_none() {
                self.view_before = Some(self.view);
                self.view = View::List;
            }
            self.refresh();
            return;
        }
        self.finder = None;
        self.looking = false;
        if let Some(view) = self.view_before.take() {
            self.view = view;
        }
        self.all = match fs::read_dir(&dir) {
            Ok(list) => list
                .flatten()
                .map(|e| {
                    let meta = fs::metadata(e.path()).ok();
                    let name = e.file_name().to_string_lossy().into_owned();
                    let kind = kind_of(&name, meta.as_ref().is_some_and(|m| m.is_dir()));
                    Entry { kind, size: meta.as_ref().map_or(0, |m| m.len()), modified: meta.map_or(0, |m| m.mtime()), name }
                })
                .collect(),
            Err(e) => {
                self.message = e.to_string();
                Vec::new()
            }
        };
        self.refresh();
    }

    /// Filter and sort again, keeping the cursor in range.
    fn refresh(&mut self) {
        let search = self.tab().search.to_lowercase();
        self.entries = self.all.iter().filter(|e| (self.hidden || !e.name.starts_with('.')) && e.name.to_lowercase().contains(&search)).cloned().collect();
        // Hits stay in the order found, nearest first: sorting would move them under the
        // pointer while more come in.
        if self.finder.is_none() {
            sort_entries(&mut self.entries, self.sort, self.reverse);
        }
        self.chosen.clear();
        let last = self.entries.len().saturating_sub(1);
        self.tab_mut().cursor = self.tab().cursor.min(last);
        self.follow();
    }

    fn go(&mut self, dir: PathBuf, remember: bool) {
        let old = self.dir();
        let tab = self.tab_mut();
        if remember && dir != old {
            tab.past.push(old);
            tab.future.clear();
        }
        (tab.dir, tab.cursor, tab.top) = (dir, 0, 0);
        tab.search.clear();
        (self.popup, self.properties, self.typing) = (None, None, Typing::None);
        self.message.clear();
        self.reload();
    }

    fn back(&mut self) {
        if let Some(p) = self.tab_mut().past.pop() {
            let now = self.dir();
            self.tab_mut().future.push(now);
            self.go(p, false);
        }
    }

    fn forward(&mut self) {
        if let Some(p) = self.tab_mut().future.pop() {
            let now = self.dir();
            self.tab_mut().past.push(now);
            self.go(p, false);
        }
    }

    fn up(&mut self) {
        if let Some(p) = self.dir().parent().map(Path::to_path_buf) {
            self.go(p, true);
        }
    }

    fn new_tab(&mut self, dir: PathBuf) {
        if self.tabs.len() >= MAX_TABS {
            self.message = format!("at most {} tabs", MAX_TABS);
            return;
        }
        self.tabs.push(Tab::at(dir));
        self.switch(self.tabs.len() - 1);
    }

    fn switch(&mut self, i: usize) {
        self.active = i.min(self.tabs.len() - 1);
        (self.popup, self.properties, self.typing) = (None, None, Typing::None);
        self.reload();
    }

    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() > 1 {
            self.tabs.remove(i);
            let next = if self.active > i { self.active - 1 } else { self.active };
            self.switch(next);
        }
    }

    fn cell_size(&self) -> (i32, i32) {
        match self.view {
            View::Icons => (20 * self.zoom + 64, 18 * self.zoom + 52),
            View::List => (self.size.0 - SIDE, LIST_H + 4 * (self.zoom - 1)),
            View::Compact => COMPACT,
        }
    }

    fn columns(&self) -> usize {
        ((self.size.0 - SIDE) / self.cell_size().0).max(1) as usize
    }

    fn rows_shown(&self) -> usize {
        ((self.size.1 - STATUS_H - self.content_top()) / self.cell_size().1).max(1) as usize
    }

    fn follow(&mut self) {
        let row = self.tab().cursor / self.columns();
        let shown = self.rows_shown();
        let tab = self.tab_mut();
        tab.top = tab.top.clamp(row.saturating_sub(shown - 1), row);
    }

    fn cell(&self, i: usize) -> Option<Rect> {
        let row = (i / self.columns()).checked_sub(self.tab().top)?;
        if row >= self.rows_shown() {
            return None;
        }
        let (w, h) = self.cell_size();
        Some(Rect { x: SIDE + (i % self.columns()) as i32 * w, y: self.content_top() + row as i32 * h, w, h })
    }

    /// Where an entry is drawn while the list glides `offset` short of its place: also
    /// those just beyond the ends, which the headings and the status line then cover.
    fn drawn_cell(&self, i: usize, offset: i32) -> Option<Rect> {
        let row = (i / self.columns()) as i32 - self.tab().top as i32;
        let spare = if offset == 0 { 0 } else { 3 };
        if row < -spare || row >= self.rows_shown() as i32 + spare {
            return None;
        }
        let (w, h) = self.cell_size();
        Some(Rect { x: SIDE + (i % self.columns()) as i32 * w, y: self.content_top() + row * h + offset, w, h })
    }

    fn at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.entries.len()).find(|&i| self.cell(i).is_some_and(|r| r.has(x, y)))
    }

    fn paths(&self) -> Vec<PathBuf> {
        let dir = self.dir();
        self.chosen.iter().filter_map(|&i| self.entries.get(i)).map(|e| dir.join(&e.name)).collect()
    }

    fn select_only(&mut self, i: usize) {
        self.chosen = [i].into();
        self.tab_mut().cursor = i;
        self.follow();
    }

    fn toolbar(&self) -> Toolbar {
        let y = 8;
        let nav = [0, 1, 2, 3].map(|i| Rect { x: 8 + i * 34, y, w: 30, h: 28 });
        let right = self.size.0 - 8;
        let find = Rect { x: right - 30, y, w: 30, h: 28 };
        let views = [2, 1, 0].map(|i| Rect { x: find.x - 10 - (i + 1) * 32, y, w: 30, h: 28 });
        let search = matches!(self.typing, Typing::Search) || !self.tab().search.is_empty();
        let search = search.then(|| Rect { x: views[0].x - 10 - 200, y: y + 2, w: 200, h: 24 });
        let end = search.map_or(views[0].x, |s| s.x) - 10;
        let path = Rect { x: nav[3].x + nav[3].w + 12, y, w: (end - nav[3].x - nav[3].w - 12).max(40), h: 28 };
        Toolbar { nav, path, search, views, find }
    }

    /// The path buttons that fit, from the end.
    fn crumb_rects(&self) -> Vec<(Rect, String, PathBuf)> {
        let area = self.toolbar().path;
        let all = crumbs(&self.dir(), &self.home);
        let widths: Vec<i32> = all.iter().map(|(n, _)| crate::canvas::text_width(&ui::clip(n, 24)) + 18).collect();
        let mut first = 0;
        while first + 1 < all.len() && widths[first..].iter().map(|w| w + 2).sum::<i32>() > area.w {
            first += 1;
        }
        let mut x = area.x;
        all.into_iter()
            .zip(widths)
            .skip(first)
            .map(|((name, path), w)| {
                let r = Rect { x, y: area.y, w: w.min(area.x + area.w - x), h: area.h };
                x += w + 2;
                (r, name, path)
            })
            .collect()
    }

    fn tab_rects(&self) -> Vec<Rect> {
        let n = self.tabs.len() as i32;
        let w = 200.min(self.size.0 / n.max(1));
        (0..n).map(|i| Rect { x: i * w, y: TOOL_H, w, h: TAB_H }).collect()
    }

    fn zoom_rects(&self) -> [Rect; 2] {
        let y = self.size.1 - STATUS_H + 4;
        [Rect { x: self.size.0 - 128, y, w: 20, h: 18 }, Rect { x: self.size.0 - 28, y, w: 20, h: 18 }]
    }

    /// The button that stops the work, in the bottom bar.
    fn cancel_rect(&self) -> Rect {
        Rect { x: self.size.0 - 80, y: self.size.1 - STATUS_H + 3, w: 72, h: STATUS_H - 6 }
    }

    fn empty_trash_rect(&self) -> Rect {
        Rect { x: self.size.0 - 252, y: self.size.1 - STATUS_H + 3, w: 96, h: STATUS_H - 6 }
    }

    fn popup_rect(&self) -> Option<Rect> {
        let p = self.popup.as_ref()?;
        let h = p.items.iter().map(|i| if i.is_some() { MENU_ROW } else { 9 }).sum::<i32>() + 8;
        Some(Rect { x: p.x.min(self.size.0 - MENU_W - 2), y: p.y.min(self.size.1 - h - 2).max(0), w: MENU_W, h })
    }

}

/// A name under an icon, in up to two lines of at most `room` pixels.
fn two_lines(name: &str, room: i32) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let fits = |n: usize| crate::canvas::text_width(&chars[..n].iter().collect::<String>()) <= room;
    let mut cut = chars.len();
    while cut > 1 && !fits(cut) {
        cut -= 1;
    }
    if cut == chars.len() {
        return vec![name.to_string()];
    }
    let rest: String = chars[cut..].iter().collect();
    vec![chars[..cut].iter().collect(), ui::clip(&rest, (room / glyph_w()).max(4) as usize)]
}

/// Icons on a grid of 20 by 18 squares, `u` pixels each.
fn icon(c: &mut Canvas, x: i32, y: i32, kind: Kind, u: i32) {
    let mut part = |a: i32, b: i32, w: i32, h: i32, colour: u32| c.fill(x + a * u, y + b * u, w * u, h * u, colour);
    match kind {
        Kind::Folder => {
            // Mint-Y: a green folder, its tab at the back and a lighter front.
            part(1, 2, 7, 2, 0x1f953f);
            part(1, 3, 18, 13, 0x1f953f);
            part(2, 5, 16, 1, 0xe4e4e4);
            part(1, 6, 18, 11, 0x50c16f);
            part(1, 6, 18, 1, 0x71d28b);
            part(1, 16, 18, 1, 0x1f953f);
        }
        Kind::Picture => {
            part(2, 1, 16, 16, 0xd9dde3);
            part(3, 2, 14, 14, 0x5f93c9);
            part(12, 4, 3, 3, 0xf4d35e);
            part(3, 11, 14, 5, 0x5e9b5a);
            part(6, 9, 4, 2, 0x5e9b5a);
        }
        Kind::Archive => {
            part(3, 1, 14, 16, 0xb08a5a);
            part(3, 1, 14, 1, 0xc9a36f);
            part(9, 1, 2, 9, 0x5c4a35);
            part(8, 9, 4, 3, 0xdfe3ea);
        }
        Kind::Pdf => {
            part(4, 1, 10, 16, 0xf2f2f2);
            part(14, 4, 2, 13, 0xf2f2f2);
            part(14, 1, 2, 3, 0xd64545);
            part(4, 10, 12, 5, 0xd64545);
            part(6, 12, 8, 1, 0xffffff);
        }
        Kind::Video => {
            part(2, 3, 16, 12, 0x3b6ea5);
            part(3, 4, 14, 10, 0x1f2d3d);
            part(8, 6, 5, 6, 0x71d28b);
        }
        Kind::Audio => {
            part(3, 2, 14, 14, 0x6a5090);
            part(6, 10, 3, 3, 0xf2f2f2);
            part(11, 9, 3, 3, 0xf2f2f2);
            part(8, 4, 1, 7, 0xf2f2f2);
            part(13, 4, 1, 6, 0xf2f2f2);
            part(8, 4, 6, 2, 0xf2f2f2);
        }
        Kind::Code => {
            part(4, 1, 10, 16, 0x2b2f36);
            part(14, 4, 2, 13, 0x2b2f36);
            part(14, 1, 2, 3, 0x35a854);
            for line in [5, 8, 11, 14] {
                part(6, line, 8, 1, 0x71d28b);
            }
        }
        Kind::Document => {
            part(4, 1, 10, 16, 0xf2f2f2);
            part(14, 4, 2, 13, 0xf2f2f2);
            part(14, 1, 2, 3, 0x3584e4);
            for line in [5, 8, 11, 14] {
                part(6, line, 8, 1, 0x3584e4);
            }
        }
        Kind::Executable => {
            part(3, 2, 14, 14, 0x3a3f46);
            part(5, 4, 10, 10, 0x1f2226);
            part(6, 6, 4, 2, 0x50c16f);
            part(6, 10, 8, 1, 0xe4e4e4);
        }
        Kind::Text | Kind::Other => {
            part(4, 1, 10, 16, 0xeeeeec);
            part(14, 4, 2, 13, 0xeeeeec);
            part(14, 1, 2, 3, 0xbfc3c8);
            if kind == Kind::Text {
                for line in [5, 8, 11, 14] {
                    part(6, line, 8, 1, 0x8a919c);
                }
            } else {
                part(6, 7, 8, 6, 0xbfc3c8);
            }
        }
    }
}

/// A disk drive, 20 by 18.
fn drive(c: &mut Canvas, x: i32, y: i32) {
    c.fill(x + 1, y + 5, 18, 10, 0x9aa1ab);
    c.fill(x + 1, y + 5, 18, 2, 0xc3c8cf);
    c.fill(x + 3, y + 10, 10, 2, 0x5d636c);
    c.fill(x + 15, y + 10, 2, 2, 0x8fa876);
}

/// A chevron (`dx` -1 left, 1 right) or, with `dx` 0, one pointing up.
fn arrow(c: &mut Canvas, r: Rect, dx: i32, colour: u32) {
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    for k in -5..=5i32 {
        let d = 5 - k.abs();
        if dx == 0 {
            c.fill(cx + k - 1, cy + 2 - d, 3, 2, colour);
        } else {
            c.fill(cx + dx * (d - 2) - 1, cy + k, 2, 1, colour);
        }
    }
}

fn house(c: &mut Canvas, r: Rect, colour: u32) {
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    for k in 0..6 {
        c.fill(cx - k - 1, cy - 6 + k, 2 * k + 2, 1, colour);
    }
    c.fill(cx - 5, cy, 10, 6, colour);
    c.fill(cx - 1, cy + 2, 3, 4, ui::BAR);
}

#[cfg(test)]
mod tests {

    #[test]
    fn recent_files_are_linked_once_and_the_oldest_forgotten() {
        let home = std::env::temp_dir().join(format!("desk-recent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let f = home.join("doc.txt");
        fs::write(&f, "x").unwrap();
        note_recent(&home, &f);
        note_recent(&home, &f);
        let dir = recent_dir(&home);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read_link(dir.join("doc.txt")).unwrap(), f);
        for n in 0..RECENT + 5 {
            let g = home.join(format!("f{}", n));
            fs::write(&g, "").unwrap();
            note_recent(&home, &g);
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), RECENT);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn receiving_runs_the_share_command_for_the_folder() {
        let c = receive_command(Path::new("/home/a b/it's"));
        assert!(c.contains("moolux share --receive '/home/a b/it'\\''s'"), "{}", c);
    }

    #[test]
    fn smb_addresses_become_a_mount_command() {
        let c = smb_command("smb://nas.local/photos").unwrap();
        assert!(c.contains("moolux mount-smb '//nas.local/photos' '/media/smb-nas.local-photos' 'guest'"), "{}", c);
        assert!(smb_command("smb://bob:s3cret@nas/docs/").unwrap().contains("'user=bob,pass=s3cret'"));
        assert!(smb_command("smb://nas").is_none());
        assert!(smb_command("smb://nas/a b").is_none());
        assert!(smb_command("smb://bob:a,b@nas/x").is_none());
        assert!(smb_command("smb://-o/x").is_none());
    }

    #[test]
    fn batch_names_number_the_files_and_keep_their_endings() {
        let names: Vec<String> = ["a.jpg", "b.tar.gz", "notes", ".rc"].map(String::from).into();
        assert_eq!(batch_names("Photo-##", &names), ["Photo-01.jpg", "Photo-02.gz", "Photo-03", "Photo-04"].map(String::from));
        assert_eq!(batch_names("x", &names[..2]), ["x (1).jpg", "x (2).gz"].map(String::from));
    }

    #[test]
    fn taken_names_leave_out_a_copy_beside_itself() {
        let base = std::env::temp_dir().join(format!("desk-taken-{}", std::process::id()));
        fs::create_dir_all(base.join("a")).unwrap();
        fs::create_dir_all(base.join("b")).unwrap();
        fs::write(base.join("a/x"), "").unwrap();
        fs::write(base.join("a/y"), "").unwrap();
        fs::write(base.join("b/x"), "").unwrap();
        let items = [base.join("a/x"), base.join("a/y")];
        assert_eq!(taken_names(&items, &base.join("b")), ["x"]);
        assert!(taken_names(&items, &base.join("a")).is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn drive_bars_and_execute_bits() {
        assert_eq!(used_width(25, 100, 100), 75);
        assert_eq!(used_width(0, 100, 50), 50);
        assert_eq!(used_width(10, 0, 50), 0);
        assert_eq!(toggled_exec(0o644), 0o755);
        assert_eq!(toggled_exec(0o600), 0o700);
        assert_eq!(toggled_exec(0o755), 0o644);
        assert_eq!(toggled_exec(0o100), 0o000);
    }

    #[test]
    fn a_folder_is_counted_through() {
        let base = std::env::temp_dir().join(format!("desk-count-{}", std::process::id()));
        fs::create_dir_all(base.join("sub/deep")).unwrap();
        fs::write(base.join("a"), "x").unwrap();
        fs::write(base.join("sub/b"), "y").unwrap();
        // a, sub, sub/b, sub/deep
        assert_eq!(tree_count(&base, &mut 100), 4);
        assert_eq!(tree_count(&base, &mut 2), 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn names_are_never_options() {
        let names = ["--directory".to_string(), "-x".to_string(), "a".to_string()];
        assert_eq!(super::archive_operands(&names), ["./--directory", "./-x", "./a"]);
    }

    #[test]
    fn files_and_their_programs() {
        assert_eq!(super::addon_for("a.DOCX"), Some("onlyoffice"));
        assert_eq!(super::addon_for("film.mkv"), Some("vlc"));
        assert_eq!(super::addon_for("notes.txt"), None);
        assert_eq!(super::others("p.webp"), ["view"]);
        assert_eq!(super::others("s.mp3"), ["play", "vlc"]);
        assert_eq!(super::others("x.pdf"), ["pdf", "onlyoffice"]);
        assert!(super::others("notes").is_empty());
    }

    #[test]
    fn server_addresses() {
        let tail = "; echo; echo Press Enter to close; read x";
        assert_eq!(super::sftp_command("sftp://budi@nas.local:2222/data/a b"), Some(format!("sftp -P 2222 'budi@nas.local:/data/a b'{}", tail)));
        assert_eq!(super::sftp_command("sftp://10.0.0.2"), Some(format!("sftp -P 22 '10.0.0.2'{}", tail)));
        for bad in ["sftp://", "sftp://-oProxy@h", "sftp://u@-h", "sftp://a;b", "sftp://h:0", "sftp://h:x", "http://h"] {
            assert_eq!(super::sftp_command(bad), None, "{}", bad);
        }
        assert!(super::share_command(std::path::Path::new("/a/it's")).contains("moolux share '/a/it'\\''s'"));
    }

    #[test]
    fn archive_names() {
        assert_eq!(super::archive_name(1, "notes", "tar.gz"), "notes.tar.gz");
        assert_eq!(super::archive_name(1, "Pictures/", "tar.gz"), "Pictures.tar.gz");
        assert_eq!(super::archive_name(3, "a.txt", "tar.gz"), "Archive.tar.gz");
        assert_eq!(super::archive_name(1, "notes", "zip"), "notes.zip");
        assert_eq!(super::archive_name(2, "notes", "zip"), "Archive.zip");
        assert_eq!(super::archive_stem("src.tar.xz"), "src");
        assert_eq!(super::archive_stem("a.TBZ2"), "a");
        assert_eq!(super::archive_stem("photos.zip"), "photos");
        assert_eq!(super::archive_stem("x.tar.zst"), "x");
        assert_eq!(super::archive_stem(".zip"), ".zip");
    }

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("desk-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn copies_and_moves_trees_without_replacing() {
        let base = scratch("copy");
        fs::create_dir_all(base.join("a/sub")).unwrap();
        fs::create_dir_all(base.join("b")).unwrap();
        fs::write(base.join("a/sub/x"), "1").unwrap();
        paste(&base.join("a"), &base.join("b"), false).unwrap();
        assert_eq!(fs::read_to_string(base.join("b/a/sub/x")).unwrap(), "1");
        // A copy beside itself gets a new name; a move onto another is refused.
        paste(&base.join("a"), &base.join("b"), false).unwrap();
        assert!(base.join("b/a (2)/sub/x").exists());
        assert!(paste(&base.join("a"), &base.join("b"), true).is_err());
        assert!(base.join("a").exists());
        assert!(paste(&base.join("a"), &base.join("a/sub"), false).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn trash_and_back() {
        let home = scratch("trash");
        fs::create_dir_all(home.join("d")).unwrap();
        fs::write(home.join("d/n.txt"), "1").unwrap();
        fs::write(home.join("n.txt"), "2").unwrap();
        trash(&home, &home.join("d/n.txt")).unwrap();
        trash(&home, &home.join("n.txt")).unwrap();
        assert!(home.join(".Trash/n (2).txt").exists());
        restore(&home, "n.txt").unwrap();
        assert_eq!(fs::read_to_string(home.join("d/n.txt")).unwrap(), "1");
        assert!(trash(&home, &home).is_err());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("a.PNG", false), Kind::Picture);
        assert_eq!(kind_of("a.tar.gz", false), Kind::Archive);
        for n in ["a.zip", "a.tar.xz", "a.TAR.BZ2", "a.tar.zst", "a.txz"] {
            assert_eq!(kind_of(n, false), Kind::Archive, "{}", n);
        }
        assert_eq!(kind_of("README", false), Kind::Text);
        assert_eq!(kind_of("a.bin", false), Kind::Other);
    }

    #[test]
    fn sorting_keeps_folders_first() {
        let e = |name: &str, kind, size, modified| Entry { name: name.into(), kind, size, modified };
        let mut v = vec![e("b.txt", Kind::Text, 5, 3), e("Zeta", Kind::Folder, 0, 1), e("a.png", Kind::Picture, 9, 2), e("alpha", Kind::Folder, 0, 2)];
        sort_entries(&mut v, Sort::Name, false);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["alpha", "Zeta", "a.png", "b.txt"]);
        sort_entries(&mut v, Sort::Size, true);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Zeta", "alpha", "a.png", "b.txt"]);
        sort_entries(&mut v, Sort::Modified, true);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["alpha", "Zeta", "b.txt", "a.png"]);
        sort_entries(&mut v, Sort::Type, false);
        assert_eq!(v[2].name, "a.png");
    }

    #[test]
    fn path_buttons() {
        let home = Path::new("/data/home/budi");
        let names = |d: &str| crumbs(Path::new(d), home).into_iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(names("/data/home/budi/Documents/x"), ["Home", "Documents", "x"]);
        assert_eq!(names("/data/home/budi"), ["Home"]);
        assert_eq!(names("/etc/ssh"), ["File System", "etc", "ssh"]);
        assert_eq!(names("/"), ["File System"]);
        assert_eq!(crumbs(Path::new("/etc/ssh"), home)[1].1, Path::new("/etc"));
    }

    #[test]
    fn bookmarks_file_round_trip() {
        let home = scratch("marks");
        assert!(load_bookmarks(&home).is_empty());
        let list = vec![PathBuf::from("/data"), PathBuf::from("/media/sda")];
        save_bookmarks(&home, &list).unwrap();
        fs::write(bookmarks_file(&home), "/data\nnot a path\n/media/sda\n").unwrap();
        assert_eq!(load_bookmarks(&home), list);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn shell_quoting_and_types() {
        assert_eq!(quote("/a b/it's"), "'/a b/it'\\''s'");
        assert_eq!(type_label("x.PNG", Kind::Picture), "PNG image");
        assert_eq!(type_label("run.sh", Kind::Code), "Shell script");
        assert_eq!(type_label("a.bin", Kind::Other), "BIN file");
        assert_eq!(type_label("docs", Kind::Folder), "Folder");
    }
}
