//! `desk term [--cwd DIR] [COMMAND]`: a terminal window, with tabs.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

use crate::app::{self, App, Press};
use crate::canvas::{glyph_w, mix, Canvas, GLYPH_H};
use crate::{clip, ui};
use crate::grid::{Cell, Grid, BG, RIGHT_HALF};
use crate::keys::bytes_for;

const COLS: usize = 80;
const ROWS: usize = 25;
const PAD: i32 = 4;
const TAB_H: i32 = 28;
const TAB_W: i32 = 180;
/// The sizes of the letters, in percent.
const ZOOMS: [i32; 5] = [100, 125, 150, 175, 200];
const MENU: [&str; 6] = ["Copy", "Paste", "New tab", "New window", "Find...", "Clear scrollback"];
const MENU_W: i32 = 170;
const MENU_ROW: i32 = 24;

/// A shell (or `sh -c COMMAND`) on a new pseudo-terminal: its master side and the process.
fn start(command: Option<&str>, dir: Option<&str>, cols: usize, rows: usize) -> std::io::Result<(File, Child)> {
    let (mut master, mut slave) = (-1, -1);
    let size = libc::winsize { ws_row: rows as u16, ws_col: cols as u16, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: openpty fills two descriptors, which the Files below own.
    if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    // SAFETY: the program must not keep the master side open.
    unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    let mut c = Command::new("/bin/sh");
    match command {
        Some(line) => c.args(["-c", line]),
        None => c.arg("-l"),
    };
    c.env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    let home = std::env::var("HOME").ok();
    if let Some(dir) = dir.filter(|d| std::path::Path::new(d).is_dir()).or(home.as_deref()) {
        c.current_dir(dir);
    }
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            Ok(())
        });
    }
    let child = c.spawn()?;
    Ok((master, child))
}

/// One shell and what it has written.
struct Tab {
    master: File,
    child: Child,
    grid: Grid,
    parser: vte::Parser,
    ended: bool,
    /// How many lines of history the view is moved up.
    back: usize,
    /// Selected text: from the cell pressed to the cell the mouse is on, counted in
    /// lines since the start of the history.
    select: Option<((usize, usize), (usize, usize))>,
    /// It wrote or rang while another tab was shown.
    unread: bool,
    title: Option<String>,
    command: Option<String>,
}

impl Tab {
    fn open(command: Option<&str>, dir: Option<&str>, cols: usize, rows: usize) -> std::io::Result<Tab> {
        let (master, child) = start(command, dir, cols, rows)?;
        Ok(Tab { master, child, grid: Grid::new(cols, rows), parser: vte::Parser::new(), ended: false, back: 0, select: None, unread: false, title: None, command: command.map(String::from) })
    }

    /// The directory the shell is in.
    fn dir(&self) -> Option<String> {
        cwd(self.child.id())
    }

    /// What the tab is called: what the program says, else what it runs, else where it is.
    fn label(&self) -> String {
        if let Some(name) = self.title.as_ref().or(self.command.as_ref()) {
            return name.clone();
        }
        match self.dir() {
            Some(d) if Some(&d) == std::env::var("HOME").ok().as_ref() => "~".into(),
            Some(d) => d.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/").into(),
            None => "Terminal".into(),
        }
    }

    /// Take what the program wrote, if it wrote something.
    fn read(&mut self) -> bool {
        let mut fd = libc::pollfd { fd: self.master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd; no waiting.
        if unsafe { libc::poll(&mut fd, 1, 0) } <= 0 {
            return false;
        }
        let mut data = [0u8; 4096];
        match self.master.read(&mut data) {
            Ok(n) if n > 0 => {
                // The parser lives as long as the tab and decodes UTF-8 itself, so a
                // character split between two reads is put together again.
                for &b in &data[..n] {
                    self.parser.advance(&mut self.grid, b);
                }
                let _ = self.master.write_all(&std::mem::take(&mut self.grid.reply));
                if let Some(t) = self.grid.title.take() {
                    self.title = Some(t);
                }
            }
            // The program ended.
            _ => self.ended = true,
        }
        true
    }

    fn set_size(&mut self, cols: usize, rows: usize) {
        self.grid.resize(cols, rows);
        (self.back, self.select) = (0, None);
        let size = libc::winsize { ws_row: rows as u16, ws_col: cols as u16, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: the kernel reads one winsize; the program is told by SIGWINCH.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) };
    }

    /// The history and then the screen, as text.
    fn lines(&self) -> Vec<String> {
        let text = |row: &[Cell]| row.iter().map(|c| c.c).filter(|&c| c != RIGHT_HALF).collect::<String>();
        let mut all: Vec<String> = self.grid.history.iter().map(|row| text(row)).collect();
        all.extend(self.grid.cells.chunks(self.grid.cols.max(1)).map(text));
        all
    }
}

/// The directory a process is in.
fn cwd(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{}/cwd", pid)).ok()?.to_str().map(String::from)
}

/// The last line before `before` holding the words (capitals aside), going round to the
/// end when there is none above: the line and the column.
fn search(lines: &[String], words: &str, before: usize) -> Option<(usize, usize)> {
    let words = words.to_lowercase();
    if words.is_empty() {
        return None;
    }
    let at = |i: usize| lines[i].to_lowercase().find(&words).map(|b| (i, lines[i].to_lowercase()[..b].chars().count()));
    let before = before.min(lines.len());
    (0..before).rev().find_map(at).or_else(|| (before..lines.len()).rev().find_map(at))
}

/// `term_size=WxH` and `term_zoom=` from the user's settings, kept within reason.
fn kept(settings: &str) -> (Option<(i32, i32)>, i32) {
    let value = |key: &str| settings.lines().find_map(|l| l.split_once('=').filter(|p| p.0 == key).map(|p| p.1.trim()));
    let size = value("term_size").and_then(|v| v.split_once('x')).and_then(|(w, h)| Some((w.parse::<i32>().ok()?.clamp(200, 1920), h.parse::<i32>().ok()?.clamp(120, 1080))));
    let zoom = value("term_zoom").and_then(|v| v.parse::<i32>().ok()).filter(|z| ZOOMS.contains(z)).unwrap_or(100);
    (size, zoom)
}

struct Terminal {
    tabs: Vec<Tab>,
    active: usize,
    /// Shells of closed tabs, until they have gone.
    closed: Vec<Child>,
    /// The scrollbar as last drawn, and where its thumb is held.
    bar: ui::Scrollbar,
    grab: Option<i32>,
    cols: usize,
    rows: usize,
    size: (i32, i32),
    zoom: i32,
    selecting: bool,
    /// Last double click (time, line): a third click right after takes the whole line.
    doubled: Option<(std::time::Instant, usize)>,
    mods: u32,
    /// Where the menu of the right button is.
    menu: Option<(i32, i32)>,
    /// The words searched for, while the search line is shown.
    find: Option<String>,
    /// The line found last: the next search starts above it.
    found: usize,
}

impl Terminal {
    fn new(command: Option<&str>, dir: Option<&str>, settings: &str) -> std::io::Result<Terminal> {
        let (size, zoom) = kept(settings);
        let mut t = Terminal { tabs: Vec::new(), active: 0, closed: Vec::new(), bar: Default::default(), grab: None, cols: COLS, rows: ROWS, size: (0, 0), zoom, selecting: false, doubled: None, mods: 0, menu: None, find: None, found: 0 };
        t.size = size.unwrap_or_else(|| (COLS as i32 * t.cell().0 + 2 * PAD + ui::SCROLL_W, ROWS as i32 * t.cell().1 + 2 * PAD + TAB_H));
        (t.cols, t.rows) = t.room(t.size);
        t.tabs.push(Tab::open(command, dir, t.cols, t.rows)?);
        Ok(t)
    }

    /// The room one character takes.
    fn cell(&self) -> (i32, i32) {
        crate::canvas::cell_size(self.zoom)
    }

    /// Columns and lines in a window of that size.
    fn room(&self, (w, h): (i32, i32)) -> (usize, usize) {
        let (cw, ch) = self.cell();
        (((w - 2 * PAD - ui::SCROLL_W) / cw).max(10) as usize, ((h - TAB_H - 2 * PAD) / ch).max(3) as usize)
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        let i = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[i]
    }

    fn show(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.active = i;
            self.tabs[i].unread = false;
            (self.selecting, self.grab, self.find) = (false, None, None);
        }
    }

    fn new_tab(&mut self) {
        let dir = self.tab().dir();
        if let Ok(tab) = Tab::open(None, dir.as_deref(), self.cols, self.rows) {
            self.tabs.push(tab);
            self.show(self.tabs.len() - 1);
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        // Dropping the master side hangs up on the program.
        let Tab { child, master, .. } = self.tabs.remove(i);
        drop(master);
        self.closed.push(child);
        if i < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.unread = false;
        }
    }

    fn set_zoom(&mut self, by: i32) {
        let now = ZOOMS.iter().position(|&z| z == self.zoom).unwrap_or(0) as i32;
        let zoom = if by == 0 { 100 } else { ZOOMS[(now + by).clamp(0, ZOOMS.len() as i32 - 1) as usize] };
        if zoom != self.zoom {
            self.zoom = zoom;
            self.fit();
            let _ = crate::settings::save_setting("term_zoom", &zoom.to_string());
        }
    }

    fn fit(&mut self) {
        (self.cols, self.rows) = self.room(self.size);
        let (cols, rows) = (self.cols, self.rows);
        self.tabs.iter_mut().for_each(|t| t.set_size(cols, rows));
    }

    /// The places of the tabs, and of the button for another.
    fn tab_rects(&self) -> (Vec<ui::Rect>, ui::Rect) {
        let n = self.tabs.len() as i32;
        let w = TAB_W.min((self.size.0 - 34) / n.max(1)).max(24);
        ((0..n).map(|i| ui::Rect { x: i * w, y: 0, w, h: TAB_H }).collect(), ui::Rect { x: n * w + 4, y: 2, w: 26, h: TAB_H - 4 })
    }

    fn menu_rect(&self, (x, y): (i32, i32)) -> ui::Rect {
        let h = MENU.len() as i32 * MENU_ROW + 8;
        ui::Rect { x: x.min(self.size.0 - MENU_W - 2).max(0), y: y.min(self.size.1 - h - 2).max(0), w: MENU_W, h }
    }

    fn pick(&mut self, item: usize) {
        match MENU.get(item).copied() {
            Some("Copy") => clip::copy(&self.selected_text()),
            Some("Paste") => self.paste(),
            Some("New tab") => self.new_tab(),
            Some("New window") => self.new_window(),
            Some("Find...") => self.find = Some(String::new()),
            Some("Clear scrollback") => {
                let tab = self.tab_mut();
                tab.grid.history.clear();
                (tab.back, tab.select) = (0, None);
            }
            _ => {}
        }
        if MENU.get(item) == Some(&"Find...") {
            self.found = usize::MAX;
        }
    }

    fn new_window(&mut self) {
        let dir = self.tab().dir().unwrap_or_default();
        let _ = crate::ipc::open(&["term", "--cwd", &dir]);
    }

    fn paste(&mut self) {
        let text = clip::paste().replace('\n', "\r");
        self.send(text.as_bytes());
    }

    fn cell_at(&self, x: i32, y: i32) -> (usize, usize) {
        let (cw, ch) = self.cell();
        let col = ((x - PAD).max(0) / cw) as usize;
        let row = ((y - TAB_H - PAD).max(0) / ch) as usize;
        let tab = self.tab();
        let first = tab.grid.history.len() - tab.back.min(tab.grid.history.len());
        (first + row.min(self.rows - 1), col.min(self.cols - 1))
    }

    fn word_span(&self, line: usize, col: usize) -> (usize, usize) {
        let tab = self.tab();
        let first = tab.grid.history.len() - tab.back.min(tab.grid.history.len());
        let row = line.saturating_sub(first).min(self.rows - 1);
        let class = |c: char| -> u8 {
            if c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '~' | '+' | '%') {
                1
            } else if c.is_whitespace() || c == '\0' {
                2
            } else {
                3
            }
        };
        let col = col.min(self.cols.saturating_sub(1));
        let k = class(tab.grid.seen(col, row, tab.back).c);
        let mut from = col;
        while from > 0 && class(tab.grid.seen(from - 1, row, tab.back).c) == k {
            from -= 1;
        }
        let mut to = col;
        while to + 1 < self.cols && class(tab.grid.seen(to + 1, row, tab.back).c) == k {
            to += 1;
        }
        (from, to)
    }

    fn selected(&self, line: usize, col: usize) -> bool {
        self.tab().select.is_some_and(|(a, b)| a != b && (line, col) >= a.min(b) && (line, col) <= a.max(b))
    }

    fn selected_text(&self) -> String {
        let tab = self.tab();
        let Some((a, b)) = tab.select.filter(|(a, b)| a != b) else { return String::new() };
        let (from, to) = (a.min(b), a.max(b));
        let first = tab.grid.history.len() - tab.back.min(tab.grid.history.len());
        (from.0..=to.0)
            .map(|line| {
                let row = line.saturating_sub(first).min(self.rows - 1);
                let (a, b) = (if line == from.0 { from.1 } else { 0 }, if line == to.0 { to.1 } else { self.cols - 1 });
                (a..=b).map(|x| tab.grid.seen(x, row, tab.back).c).filter(|&c| c != RIGHT_HALF).collect::<String>().trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn send(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let tab = self.tab_mut();
            (tab.back, tab.select) = (0, None);
            let _ = tab.master.write_all(bytes);
        }
    }

    /// The next place above that holds the words searched for.
    fn look(&mut self) {
        let Some(words) = self.find.clone() else { return };
        let before = self.found;
        let rows = self.rows;
        let tab = self.tab_mut();
        let history = tab.grid.history.len();
        match search(&tab.lines(), &words, before) {
            Some((line, col)) => {
                // In view, a third of the way down where history allows.
                tab.back = (history + rows / 3).saturating_sub(line).min(history);
                tab.select = Some(((line, col), (line, col + words.chars().count().saturating_sub(1))));
                self.found = line;
            }
            None => tab.select = None,
        }
    }

    fn find_key(&mut self, bytes: &[u8]) {
        let Some(words) = &mut self.find else { return };
        match bytes {
            [27] => return self.find = None,
            [13] => {}
            [8] | [127] => {
                words.pop();
                self.found = usize::MAX;
            }
            _ => match std::str::from_utf8(bytes) {
                Ok(t) if t.chars().all(|c| !c.is_control()) && words.len() < 100 => {
                    words.push_str(t);
                    self.found = usize::MAX;
                }
                _ => return,
            },
        }
        self.look();
    }

    /// The scrollbar's thumb, held, is at `y`.
    fn scroll_to(&mut self, y: i32) {
        if let Some(grab) = self.grab {
            let top = self.bar.top_at(y, grab);
            let tab = self.tab_mut();
            tab.back = tab.grid.history.len().saturating_sub(top);
        }
    }
}

impl App for Terminal {
    fn drag_over(&mut self, _x: i32, _y: i32, mimes: &[String]) -> Option<String> {
        moolux_desk::uri::accept(mimes)
    }

    fn dropped(&mut self, _x: i32, _y: i32, _mime: &str, data: &[u8], _moving: bool) {
        let words = moolux_desk::uri::shell_words(data);
        self.send(words.as_bytes());
    }

    fn size(&self) -> (i32, i32) {
        self.size
    }

    fn resizable(&self) -> bool {
        true
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.size = (w, h);
        self.menu = None;
        self.fit();
    }

    fn title(&self) -> String {
        self.tab().title.clone().or_else(|| self.tab().command.clone()).unwrap_or_else(|| "Terminal".into())
    }

    /// A terminal always takes text: its cursor is where it goes.
    fn typing(&self) -> Option<ui::Rect> {
        let (cw, ch) = self.cell();
        let grid = &self.tab().grid;
        Some(ui::Rect { x: PAD + grid.x as i32 * cw, y: TAB_H + PAD + grid.y as i32 * ch, w: cw, h: ch })
    }

    fn draw(&mut self, c: &mut Canvas) {
        crate::theme::as_is(|| self.draw_cells(c));
        self.draw_tabs(c);
        self.draw_over(c);
    }

    fn modifiers(&mut self, mods: u32) {
        self.mods = mods;
    }

    fn key(&mut self, p: Press) {
        let (shift, ctrl, alt) = (p.mods & 1 != 0, p.mods & 4 != 0, p.mods & 8 != 0);
        if self.menu.take().is_some() && p.code == 1 {
            return;
        }
        let n = self.tabs.len();
        match p.code {
            // Ctrl+Shift+C and V: the clipboard.
            46 if ctrl && shift => return clip::copy(&self.selected_text()),
            47 if ctrl && shift => return self.paste(),
            // Tabs and windows.
            20 if ctrl && shift => return self.new_tab(),
            17 if ctrl && shift => return self.close_tab(self.active),
            49 if ctrl && shift => return self.new_window(),
            33 if ctrl && shift => {
                (self.find, self.found) = (Some(String::new()), usize::MAX);
                return;
            }
            104 if ctrl => return self.show((self.active + n - 1) % n),
            109 if ctrl => return self.show((self.active + 1) % n),
            15 if ctrl => return self.show((self.active + if shift { n - 1 } else { 1 }) % n),
            2..=10 if alt && !ctrl => return self.show(p.code as usize - 2),
            // The size of the letters.
            13 | 78 if ctrl => return self.set_zoom(1),
            12 | 74 if ctrl => return self.set_zoom(-1),
            11 if ctrl => return self.set_zoom(0),
            // Shift+PageUp and Down: the history.
            104 if shift => {
                let half = self.rows / 2;
                let tab = self.tab_mut();
                return tab.back = (tab.back + half).min(tab.grid.history.len());
            }
            109 if shift => {
                let half = self.rows / 2;
                let tab = self.tab_mut();
                return tab.back = tab.back.saturating_sub(half);
            }
            _ => {}
        }
        let bytes = bytes_for(p.code, p.mods, p.locked, self.tab().grid.app_cursor);
        if self.find.is_some() {
            return self.find_key(&bytes);
        }
        self.send(&bytes);
    }

    fn menu(&mut self, x: i32, y: i32) {
        self.menu = Some((x, y));
    }

    fn middle(&mut self, x: i32, y: i32) {
        match self.tab_rects().0.iter().position(|r| r.has(x, y)) {
            Some(i) => self.close_tab(i),
            None => self.paste(),
        }
    }

    fn click(&mut self, x: i32, y: i32, double: bool) {
        if let Some(at) = self.menu.take() {
            let r = self.menu_rect(at);
            if r.has(x, y) {
                self.pick(((y - r.y - 4).max(0) / MENU_ROW) as usize);
            }
            return;
        }
        if y < TAB_H {
            let (tabs, plus) = self.tab_rects();
            if plus.has(x, y) {
                self.new_tab();
            } else if let Some((i, r)) = tabs.into_iter().enumerate().find(|(_, r)| r.has(x, y)) {
                if x >= r.x + r.w - 20 && r.w >= 48 {
                    self.close_tab(i);
                } else {
                    self.show(i);
                }
            }
            return;
        }
        if let Some(grab) = self.bar.press(x, y) {
            self.grab = Some(grab);
            return self.scroll_to(y);
        }
        let at = self.cell_at(x, y);
        let last = self.cols - 1;
        self.tab_mut().select = Some((at, at));
        self.selecting = true;
        if double {
            // Double click selects the word under the pointer.
            let (from, to) = self.word_span(at.0, at.1);
            self.tab_mut().select = Some(((at.0, from), (at.0, to)));
            self.selecting = false;
            self.doubled = Some((std::time::Instant::now(), at.0));
            clip::copy(&self.selected_text());
        } else if self.doubled.take().is_some_and(|(t, line)| line == at.0 && t.elapsed().as_millis() < 500) {
            // Triple click selects the whole line.
            self.tab_mut().select = Some(((at.0, 0), (at.0, last)));
            self.selecting = false;
            clip::copy(&self.selected_text());
        }
    }

    fn motion(&mut self, x: i32, y: i32) {
        if self.grab.is_some() {
            return self.scroll_to(y);
        }
        if self.selecting {
            let at = self.cell_at(x, y);
            if let Some((_, to)) = &mut self.tab_mut().select {
                *to = at;
            }
        }
    }

    fn release(&mut self, _: i32, _: i32) {
        self.grab = None;
        if std::mem::take(&mut self.selecting) {
            clip::copy(&self.selected_text());
        }
    }

    fn scroll(&mut self, steps: i32) {
        if self.mods & 4 != 0 {
            return self.set_zoom(-steps.signum());
        }
        let tab = self.tab_mut();
        // Full screen programs have no history; they move with the arrows.
        if tab.grid.history.is_empty() || tab.grid.app_cursor {
            let arrow: &[u8] = match (steps < 0, tab.grid.app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let _ = tab.master.write_all(&arrow.repeat(3));
        } else {
            tab.back = (tab.back as i64 - steps as i64 * 3).clamp(0, tab.grid.history.len() as i64) as usize;
        }
    }

    fn fds(&self) -> Vec<RawFd> {
        self.tabs.iter().map(|t| t.master.as_raw_fd()).collect()
    }

    fn ready(&mut self) -> bool {
        let active = self.active;
        let mut news = false;
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if tab.read() {
                news = true;
                tab.unread |= i != active;
            }
        }
        while let Some(i) = self.tabs.iter().position(|t| t.ended) {
            // The last one stays, so that there is something to show as the window goes.
            if self.tabs.len() == 1 {
                break;
            }
            self.close_tab(i);
        }
        self.closed.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        news
    }

    fn done(&self) -> bool {
        self.tabs.iter().all(|t| t.ended)
    }
}

impl Terminal {
    fn draw_tabs(&mut self, c: &mut Canvas) {
        c.fill(0, 0, c.w, TAB_H, ui::BAR);
        let (tabs, plus) = self.tab_rects();
        for (i, (tab, r)) in self.tabs.iter().zip(tabs).enumerate() {
            let on = i == self.active;
            c.fill(r.x + 1, r.y + 2, r.w - 2, r.h - 2, if on { ui::FIELD } else { ui::BACK });
            if on {
                c.fill(r.x + 1, r.y + 2, r.w - 2, 2, ui::ACCENT);
            }
            let room = ((r.w - 40) / glyph_w()).max(0) as usize;
            c.text(r.x + 10, r.y + 7, &ui::clip(&tab.label(), room), if on { ui::TEXT } else { ui::DIM });
            if tab.unread {
                c.circle(r.x + 5, r.y + TAB_H / 2, 3, ui::NOTE);
            }
            if r.w >= 48 {
                c.text(r.x + r.w - 16, r.y + 7, "×", ui::DIM);
            }
            ui::spot(r, ui::Cursor::Hand);
        }
        ui::button(c, plus, "+", ui::BUTTON);
    }

    /// The search line and the menu, over the text.
    fn draw_over(&mut self, c: &mut Canvas) {
        if let Some(words) = &self.find {
            let y = c.h - 26;
            c.fill(0, y, c.w, 26, ui::BAR);
            let text = format!("Find: {}_    (Enter: further up, Esc: close)", words);
            c.text(10, y + 5, &ui::clip(&text, ((c.w - 20) / glyph_w()).max(0) as usize), ui::TEXT);
        }
        if let Some(at) = self.menu {
            let r = self.menu_rect(at);
            c.shadow(r.x, r.y, r.w, r.h, 8);
            c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 6, ui::BORDER);
            c.round(r.x, r.y, r.w, r.h, 5, ui::BACK);
            for (i, label) in MENU.into_iter().enumerate() {
                let row = ui::Rect { x: r.x + 4, y: r.y + 4 + i as i32 * MENU_ROW, w: r.w - 8, h: MENU_ROW };
                c.text(row.x + 8, row.y + 4, label, ui::TEXT);
                ui::spot(row, ui::Cursor::Hand);
            }
        }
    }

    /// One character in its cell, at the size chosen.
    fn draw_char(&self, c: &mut Canvas, (x, y): (i32, i32), ch: char, fg: u32, bold: bool, cells: i32) {
        if self.zoom == 100 {
            return c.glyph_cells(x, y, ch, fg, bold, cells);
        }
        if cells == 1 && c.glyph_zoom(x, y, ch, fg, bold, self.zoom) {
            return;
        }
        // Drawn white on black at the plain size, then enlarged as a mask.
        let (w, h) = (cells * glyph_w(), GLYPH_H);
        let mut mask = vec![0u32; (w * h) as usize];
        Canvas { px: &mut mask, w, h }.glyph_cells(0, 0, ch, 0x00ff_ffff, bold, cells);
        let (cw, ch_) = self.cell();
        let (out_w, out_h) = (cells * cw, ch_);
        let at = |x: i32, y: i32| (mask[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize] & 255) as f32;
        for dy in 0..out_h {
            let fy = (dy as f32 + 0.5) * h as f32 / out_h as f32 - 0.5;
            let (y0, wy) = (fy.floor() as i32, fy - fy.floor());
            for dx in 0..out_w {
                let fx = (dx as f32 + 0.5) * w as f32 / out_w as f32 - 0.5;
                let (x0, wx) = (fx.floor() as i32, fx - fx.floor());
                let top = at(x0, y0) * (1.0 - wx) + at(x0 + 1, y0) * wx;
                let bottom = at(x0, y0 + 1) * (1.0 - wx) + at(x0 + 1, y0 + 1) * wx;
                let a = (top * (1.0 - wy) + bottom * wy) as u32;
                let (px, py) = (x + dx, y + dy);
                if a > 0 && px >= 0 && py >= 0 && px < c.w && py < c.h {
                    let i = (py * c.w + px) as usize;
                    c.px[i] = mix(c.px[i], fg, a.min(255));
                }
            }
        }
    }

    fn draw_cells(&mut self, c: &mut Canvas) {
        c.fill(0, 0, c.w, c.h, BG);
        ui::spot(ui::Rect { x: 0, y: TAB_H, w: c.w, h: c.h - TAB_H }, ui::Cursor::Text);
        let (cw, ch) = self.cell();
        let tab = self.tab();
        let history = tab.grid.history.len();
        let first = history - tab.back.min(history);
        let track = ui::Rect { x: c.w - ui::SCROLL_W, y: TAB_H, w: ui::SCROLL_W, h: c.h - TAB_H };
        // Full screen programs draw the screen themselves: there is nothing to scroll.
        let bar = ui::Scrollbar { track, total: if tab.grid.app_cursor { 0 } else { history + self.rows }, shown: self.rows, top: first };
        for row in 0..self.rows {
            for col in 0..self.cols {
                let cell = tab.grid.seen(col, row, tab.back);
                // The right half of a wide character was drawn with its left half.
                if cell.c == RIGHT_HALF {
                    continue;
                }
                let wide = col + 1 < self.cols && tab.grid.seen(col + 1, row, tab.back).c == RIGHT_HALF;
                let cells = 1 + wide as i32;
                let (x, y) = (PAD + col as i32 * cw, TAB_H + PAD + row as i32 * ch);
                let cursor = tab.back == 0 && tab.grid.cursor && (col, row) == (tab.grid.x, tab.grid.y);
                // A block that blinks; only its outline when the keyboard is elsewhere.
                let block = cursor && ui::focused() && ui::caret_lit();
                let (mut fg, mut bg) = if block { (cell.bg, cell.fg) } else { (cell.fg, cell.bg) };
                if self.selected(first + row, col) {
                    (fg, bg) = (0xffffff, ui::SELECT);
                }
                if bg != BG {
                    c.fill(x, y, cells * cw, ch, bg);
                }
                if cell.c != ' ' {
                    self.draw_char(c, (x, y), cell.c, fg, cell.bold, cells);
                }
                if cursor && !ui::focused() {
                    let w = cells * cw;
                    for (rx, ry, rw, rh) in [(x, y, w, 1), (x, y + ch - 1, w, 1), (x, y, 1, ch), (x + w - 1, y, 1, ch)] {
                        c.fill(rx, ry, rw, rh, cell.fg);
                    }
                }
            }
        }
        self.bar = bar;
        self.bar.draw(c);
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (dir, args) = match args {
        [flag, dir, rest @ ..] if flag == "--cwd" => (Some(dir.as_str()), rest),
        _ => (None, args),
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let settings = std::fs::read_to_string(format!("{}/.desk.conf", home)).unwrap_or_default();
    let mut t = Terminal::new(args.first().map(String::as_str), dir, &settings).map_err(|x| format!("cannot start the shell: {}", x))?;
    let opened = t.size;
    let result = app::run(&mut t);
    // The next one opens as large as this one was left.
    if t.size != opened {
        let _ = crate::settings::save_setting("term_size", &format!("{}x{}", t.size.0, t.size.1));
    }
    // Closing the window hangs up on the programs.
    while !t.tabs.is_empty() {
        t.close_tab(0);
    }
    t.closed.iter_mut().for_each(|c| {
        let _ = c.try_wait();
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(t: &mut Terminal, done: impl Fn(&Terminal) -> bool) -> bool {
        for _ in 0..500 {
            t.ready();
            if done(t) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn tabs_open_in_the_same_directory_read_in_the_background_and_close() {
        let mut t = Terminal::new(None, Some("/proc"), "").unwrap();
        assert!(until(&mut t, |t| t.tab().dir().as_deref() == Some("/proc")));
        t.new_tab();
        assert_eq!((t.tabs.len(), t.active), (2, 1));
        assert!(until(&mut t, |t| t.tabs[1].dir().as_deref() == Some("/proc")));
        // The tab left behind goes on being read, and says so.
        t.tabs[0].master.write_all(b"echo behind-$((40+2))\r").unwrap();
        assert!(until(&mut t, |t| t.tabs[0].lines().iter().any(|l| l.contains("behind-42")) && t.tabs[0].unread));
        t.show(0);
        assert!(!t.tabs[0].unread);
        // A shell that exits takes its tab with it; the last one ends the window.
        t.send(b"exit\r");
        assert!(until(&mut t, |t| t.tabs.len() == 1));
        assert!(!t.done());
        t.send(b"exit\r");
        assert!(until(&mut t, |t| t.done()));
    }

    #[test]
    fn the_search_goes_up_and_round_again() {
        let lines: Vec<String> = ["Alpha beta", "gamma", "BETA", "delta"].iter().map(|s| s.to_string()).collect();
        assert_eq!(search(&lines, "beta", usize::MAX), Some((2, 0)));
        assert_eq!(search(&lines, "beta", 2), Some((0, 6)));
        assert_eq!(search(&lines, "beta", 0), Some((2, 0)));
        assert_eq!((search(&lines, "zzz", 4), search(&lines, "", 4)), (None, None));
    }

    #[test]
    fn size_and_zoom_are_kept_within_reason() {
        assert_eq!(kept("theme=dark\nterm_size=800x500\nterm_zoom=150\n"), (Some((800, 500)), 150));
        assert_eq!(kept("term_size=99999x1\nterm_zoom=37\n"), (Some((1920, 120)), 100));
        assert_eq!(kept("term_size=wide\n"), (None, 100));
    }

    #[test]
    fn the_directory_of_a_process() {
        assert_eq!(cwd(std::process::id()).map(Into::into), std::env::current_dir().ok());
        assert_eq!(cwd(u32::MAX), None);
    }
}
