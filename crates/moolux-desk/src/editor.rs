//! The text editor.

use std::fs;

use crate::app::{App, Press};
use crate::canvas::{glyph_w, mono_width, Canvas, GLYPH_H};
use crate::clip;
use crate::dialog::{Dialog, Outcome};
use crate::highlight;
use crate::keys::bytes_for;
use crate::ui::{self, Rect};

const COLS: usize = 84;
const ROWS: usize = 28;
const BAR_H: i32 = 32;
const LIMIT: u64 = 2 << 20;
/// Characters of room for the line numbers.
const GUTTER_COLS: i32 = 6;
const TAB_H: i32 = 26;
const TAB_W: i32 = 170;

/// Where the text starts, right of the line numbers.
fn text_x() -> i32 {
    8 + GUTTER_COLS * glyph_w()
}

pub struct Editor {
    path: String,
    lines: Vec<Vec<char>>,
    /// Cursor: line and character.
    at: (usize, usize),
    top: usize,
    /// The lines gliding into place after the wheel.
    glide: ui::Glide,
    left: usize,
    changed: bool,
    /// The Open or Save dialog, while it is shown; true when saving.
    dialog: Option<(Dialog, bool)>,
    message: String,
    close_warned: bool,
    /// A file that could not be read must not be written over.
    locked: bool,
    cols: usize,
    rows: usize,
    /// The other end of the selection; the cursor is one end.
    mark: Option<(usize, usize)>,
    dragging: bool,
    undo: Vec<(Vec<Vec<char>>, (usize, usize))>,
    /// The last change was typing a letter: more letters belong to the same step.
    typing: bool,
    /// What Ctrl+Z took back, for Ctrl+Y.
    redo: Vec<(Vec<Vec<char>>, (usize, usize))>,
    /// The last double click: another one right after takes the line.
    doubled: Option<std::time::Instant>,
    /// The words being typed to search for, and the last searched for.
    finding: Option<String>,
    sought: String,
    /// The scrollbar as last drawn, and where its thumb is held.
    bar: ui::Scrollbar,
    grab: Option<i32>,
}

const BUTTONS: [&str; 5] = ["Open", "Save", "Save as", "New", "Print"];

fn buttons() -> Vec<Rect> {
    ui::row(8, 4, &BUTTONS)
}

impl Editor {
    pub fn new(path: Option<&str>) -> Editor {
        let mut e = Editor { path: path.unwrap_or("").into(), lines: vec![Vec::new()], at: (0, 0), top: 0, glide: Default::default(), left: 0, changed: false, dialog: None, message: "Ctrl+O opens, Ctrl+S saves, Ctrl+P prints".into(), close_warned: false, locked: false, cols: COLS, rows: ROWS, mark: None, dragging: false, undo: Vec::new(), redo: Vec::new(), doubled: None, typing: false, finding: None, sought: String::new(), bar: Default::default(), grab: None };
        if let Some(p) = path {
            match fs::metadata(p) {
                Ok(m) if !m.is_file() || m.len() > LIMIT => (e.locked, e.message) = (true, "not a text file, or over 2 MiB".into()),
                Ok(_) => match fs::read_to_string(p) {
                    Ok(text) if !text.contains('\0') => e.lines = text.split('\n').map(|l| l.chars().collect()).collect(),
                    _ => (e.locked, e.message) = (true, "not a text file".into()),
                },
                Err(_) => e.message = "new file".into(),
            }
        }
        e
    }

    fn text(&self) -> String {
        self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    fn save(&mut self) {
        if self.locked {
            self.message = "this file was not opened, so it is not written".into();
            return;
        }
        if self.path.is_empty() {
            return self.save_as();
        }
        match fs::write(&self.path, self.text()) {
            Ok(()) => (self.changed, self.close_warned, self.message) = (false, false, "saved".into()),
            Err(e) => self.message = format!("not saved: {}", e),
        }
    }

    fn here(&self) -> std::path::PathBuf {
        if self.path.is_empty() {
            std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
        } else {
            std::path::PathBuf::from(&self.path)
        }
    }

    fn save_as(&mut self) {
        let name = self.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("untitled.txt").to_string();
        self.dialog = Some((Dialog::save(&self.here(), &name, &[]), true));
    }

    fn open(&mut self) {
        self.dialog = Some((Dialog::open(&self.here(), &[]), false));
    }

    /// Ctrl+P: the saved file as it is, or the text on screen through a temporary copy
    /// (which the print dialog removes when it closes).
    fn print(&mut self) {
        let title = self.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("untitled").to_string();
        let file = if !self.path.is_empty() && !self.changed && !self.locked {
            self.path.clone()
        } else {
            let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
            let copy = format!("{}/print-{}-{}.txt", dir, std::process::id(), self.undo.len());
            if let Err(e) = fs::write(&copy, self.text()) {
                self.message = format!("cannot print: {}", e);
                return;
            }
            copy
        };
        let temp = file != self.path;
        if let Err(e) = crate::printdlg::launch(&file, &title, temp) {
            self.message = e;
        }
    }

    /// What the dialog ended with.
    fn finished(&mut self, outcome: Outcome) {
        let Outcome::Pick(path) = outcome else {
            if outcome == Outcome::Cancel {
                self.dialog = None;
            }
            return;
        };
        let Some((_, saving)) = self.dialog.take() else { return };
        let path = path.to_string_lossy().into_owned();
        if saving {
            (self.path, self.locked) = (path, false);
            self.save();
        } else if self.changed {
            // This window keeps its own text; the file opens in another.
            self.message = match crate::ipc::open(&["edit", &path]) {
                Ok(()) => "opened in a new window".into(),
                Err(e) => e,
            };
        } else {
            let (cols, rows) = (self.cols, self.rows);
            *self = Editor::new(Some(&path));
            (self.cols, self.rows) = (cols, rows);
        }
    }

    /// Put the cursor where the mouse is.
    fn point(&mut self, x: i32, y: i32) {
        let line = self.top + ((y - BAR_H - 4).max(0) / GLYPH_H) as usize;
        // Characters are not all one cell wide (CJK takes two, accents none).
        let chars = self.lines.get(line.min(self.lines.len() - 1)).map(|l| &l[self.left.min(l.len())..]).unwrap_or(&[]);
        let col = (0..=chars.len()).take_while(|&n| n == 0 || text_x() + span(&chars[..n]) - glyph_w() / 2 <= x).last().unwrap_or(0);
        self.move_to(line, self.left + col);
    }

    fn follow(&mut self) {
        let (line, col) = self.at;
        self.top = self.top.clamp(line.saturating_sub(self.rows - 1), line);
        self.left = self.left.clamp(col.saturating_sub(self.cols - 1), col);
    }

    fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        self.mark.filter(|&m| m != self.at).map(|m| (m.min(self.at), m.max(self.at)))
    }

    fn selected_text(&self) -> String {
        let Some((from, to)) = self.selection() else { return String::new() };
        (from.0..=to.0)
            .map(|l| {
                let line = &self.lines[l];
                let (a, b) = (if l == from.0 { from.1 } else { 0 }, if l == to.0 { to.1 } else { line.len() });
                line[a..b].iter().collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Remember the text before a change.
    fn remember(&mut self) {
        if self.undo.len() == 200 {
            self.undo.remove(0);
        }
        self.undo.push((self.lines.clone(), self.at));
        self.redo.clear();
    }

    fn undo(&mut self) {
        if let Some((lines, at)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.lines, lines), self.at));
            (self.at, self.mark, self.changed, self.typing) = (at, None, true, false);
            self.follow();
        }
    }

    fn redo(&mut self) {
        if let Some((lines, at)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.lines, lines), self.at));
            (self.at, self.mark, self.changed, self.typing) = (at, None, true, false);
            self.follow();
        }
    }

    /// Ctrl+Left or Right: to the word's start or end, over to the next line at the edge.
    fn jump(&mut self, back: bool) {
        let (l, col) = self.at;
        if back && col == 0 && l > 0 {
            self.at = (l - 1, self.lines[l - 1].len());
        } else if !back && col == self.lines[l].len() && l + 1 < self.lines.len() {
            self.at = (l + 1, 0);
        } else {
            self.at.1 = ui::word_step(&self.lines[l], col, back);
        }
    }

    /// The whole line the cursor is on, its end of line included.
    fn select_line(&mut self) {
        let l = self.at.0;
        self.mark = Some((l, 0));
        self.at = if l + 1 < self.lines.len() { (l + 1, 0) } else { (l, self.lines[l].len()) };
    }

    fn delete_selection(&mut self) -> bool {
        let Some((from, to)) = self.selection() else { return false };
        let tail = self.lines[to.0].split_off(to.1);
        self.lines[from.0].truncate(from.1);
        self.lines[from.0].extend(tail);
        self.lines.drain(from.0 + 1..=to.0);
        (self.at, self.mark, self.changed) = (from, None, true);
        true
    }

    fn paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.remember();
        self.delete_selection();
        for c in text.chars().filter(|&c| c != '\r') {
            self.insert(c);
        }
    }

    /// Select the next place the words are, after the cursor and around.
    fn find(&mut self) {
        let want: Vec<char> = self.sought.chars().collect();
        if want.is_empty() {
            return;
        }
        let n = self.lines.len();
        for step in 0..=n {
            let l = (self.at.0 + step) % n;
            let from = if step == 0 { self.at.1 } else { 0 };
            if let Some(c) = self.lines[l].windows(want.len()).enumerate().skip(from).find(|(_, w)| *w == want).map(|(c, _)| c) {
                self.mark = Some((l, c));
                self.at = (l, c + want.len());
                self.follow();
                return;
            }
        }
        self.message = format!("not found: {}", self.sought);
    }

    fn insert(&mut self, c: char) {
        let (l, col) = self.at;
        if c == '\n' {
            let rest = self.lines[l].split_off(col);
            self.lines.insert(l + 1, rest);
            self.at = (l + 1, 0);
        } else {
            self.lines[l].insert(col, c);
            self.at.1 += 1;
        }
        self.changed = true;
    }

    fn delete_back(&mut self) {
        let (l, col) = self.at;
        if col > 0 {
            self.lines[l].remove(col - 1);
            self.at.1 -= 1;
        } else if l > 0 {
            let line = self.lines.remove(l);
            self.at = (l - 1, self.lines[l - 1].len());
            self.lines[l - 1].extend(line);
        } else {
            return;
        }
        self.changed = true;
    }

    fn move_to(&mut self, line: usize, col: usize) {
        let line = line.min(self.lines.len() - 1);
        self.at = (line, col.min(self.lines[line].len()));
    }

    fn edit(&mut self, bytes: &[u8]) {
        if let Some(words) = &mut self.finding {
            match bytes {
                [b'\r'] => {
                    self.sought = std::mem::take(words);
                    self.finding = None;
                    self.find();
                }
                [0x1b] => self.finding = None,
                [0x7f] => {
                    words.pop();
                }
                [b] if (32..127).contains(b) => words.push(*b as char),
                _ => {}
            }
            return;
        }
        match bytes {
            // Ctrl+C, X, V, A, Z, F and G.
            [3] => return clip::copy(&self.selected_text()),
            [24] => {
                if self.selection().is_some() {
                    clip::copy(&self.selected_text());
                    self.remember();
                    self.delete_selection();
                    self.follow();
                }
                return;
            }
            [22] => {
                self.paste(&clip::paste());
                return self.follow();
            }
            [1] => {
                let end = self.lines.len() - 1;
                (self.mark, self.at) = (Some((0, 0)), (end, self.lines[end].len()));
                return;
            }
            [26] => return self.undo(),
            // Ctrl+Y.
            [25] => return self.redo(),
            [6] => return self.finding = Some(self.sought.clone()),
            [15] => return self.open(),
            [16] => return self.print(),
            [7] => return self.find(),
            _ => {}
        }
        // Anything that changes the text replaces the selection and can be undone.
        let letter = matches!(bytes, [b] if (32..127).contains(b));
        if letter || matches!(bytes, [b'\r'] | [b'\t'] | [0x7f] | b"\x1b[3~") {
            if !(letter && self.typing && self.selection().is_none()) {
                self.remember();
            }
            if self.delete_selection() && matches!(bytes, [0x7f] | b"\x1b[3~") {
                self.typing = false;
                return self.follow();
            }
        }
        self.typing = letter;
        let (l, col) = self.at;
        match bytes {
            [19] => self.save(),
            [b'\r'] => self.insert('\n'),
            [b'\t'] => (0..4).for_each(|_| self.insert(' ')),
            [0x7f] => self.delete_back(),
            b"\x1b[3~" => {
                if col < self.lines[l].len() || l + 1 < self.lines.len() {
                    let (nl, nc) = if col < self.lines[l].len() { (l, col + 1) } else { (l + 1, 0) };
                    self.at = (nl, nc);
                    self.delete_back();
                }
            }
            b"\x1b[A" => self.move_to(l.saturating_sub(1), col),
            b"\x1b[B" => self.move_to(l + 1, col),
            b"\x1b[C" if col == self.lines[l].len() && l + 1 < self.lines.len() => self.at = (l + 1, 0),
            b"\x1b[C" => self.move_to(l, col + 1),
            b"\x1b[D" if col == 0 && l > 0 => self.at = (l - 1, self.lines[l - 1].len()),
            b"\x1b[D" => self.move_to(l, col.saturating_sub(1)),
            b"\x1b[H" => self.at.1 = 0,
            b"\x1b[F" => self.at.1 = self.lines[l].len(),
            b"\x1b[5~" => self.move_to(l.saturating_sub(self.rows), col),
            b"\x1b[6~" => self.move_to(l + self.rows, col),
            [b] if (32..127).contains(b) => self.insert(*b as char),
            _ => {}
        }
        self.follow();
    }

    /// The lines shown with the selection and the caret, `offset` pixels low.
    fn draw_text(&self, c: &mut Canvas, offset: i32) {
        // A few lines beyond both ends while gliding.
        let spare = if offset == 0 { 0 } else { 9 };
        let first = self.top.saturating_sub(spare);
        let last = (self.top + self.rows + spare).min(self.lines.len());
        let line_y = |l: usize| 4 + (l as i32 - self.top as i32) * GLYPH_H + offset;
        if let Some((from, to)) = self.selection() {
            for l in (first..last).filter(|&l| l >= from.0 && l <= to.0) {
                let a = if l == from.0 { from.1 } else { 0 };
                let b = if l == to.0 { to.1 } else { self.lines[l].len() + 1 };
                let line = &self.lines[l][self.left.min(self.lines[l].len())..];
                let at = |n: usize| span(&line[..n.saturating_sub(self.left).min(line.len())]) + if n > self.left + line.len() { glyph_w() } else { 0 };
                let (a, b) = (at(a), at(b));
                c.fill(text_x() + a, line_y(l), (b - a).min(self.cols as i32 * glyph_w() - a), GLYPH_H, ui::SELECT);
            }
        }
        let language = highlight::language(&self.path);
        for l in first..last {
            let number = (l + 1).to_string();
            c.mono(text_x() - (number.len() as i32 + 1) * glyph_w(), line_y(l), &number, ui::DIM);
            let mut room = self.cols as i32 * glyph_w();
            let shown: String = self.lines[l]
                .iter()
                .skip(self.left)
                .map(|&ch| if ch.is_control() { ' ' } else { ch })
                .take_while(|&ch| {
                    room -= mono_width(ch.encode_utf8(&mut [0; 4]));
                    room >= 0
                })
                .collect();
            let Some(language) = language else {
                c.mono(text_x(), line_y(l), &shown, ui::TEXT);
                continue;
            };
            // Runs of one colour, each after the width of what came before.
            let colours = highlight::colours(&self.lines[l], language, ui::TEXT);
            let chars: Vec<char> = shown.chars().collect();
            let (mut from, mut x) = (0, text_x());
            while from < chars.len() {
                let colour = colours[self.left + from];
                let to = from + (from..chars.len()).take_while(|&k| colours[self.left + k] == colour).count();
                let run: String = chars[from..to].iter().collect();
                c.mono(x, line_y(l), &run, colour);
                (x, from) = (x + mono_width(&run), to);
            }
        }
        if self.dialog.is_none() && self.at.0 >= self.top && self.at.0 < self.top + self.rows && (!ui::focused() || ui::caret_lit()) {
            let line = &self.lines[self.at.0];
            let x = span(&line[self.left.min(line.len())..self.at.1.max(self.left).min(line.len())]);
            let colour = if ui::focused() { ui::ACCENT } else { 0x6a6a6a };
            c.fill(text_x() + x, line_y(self.at.0), 2, GLYPH_H, colour);
        }
    }
}

impl App for Editor {
    fn tick(&self) -> Option<std::time::Duration> {
        self.glide.active().then(|| std::time::Duration::from_millis(16))
    }

    fn ready(&mut self) -> bool {
        self.glide.step()
    }

    fn drag_over(&mut self, _x: i32, _y: i32, mimes: &[String]) -> Option<String> {
        moolux_desk::uri::accept(mimes)
    }

    fn dropped(&mut self, _x: i32, _y: i32, _mime: &str, data: &[u8], _moving: bool) {
        let Some(path) = moolux_desk::uri::first_file(data).and_then(|p| p.to_str().map(String::from)) else { return };
        // Unsaved work is never replaced: the file then gets a window of its own.
        if self.changed || self.dialog.is_some() {
            if let Err(e) = moolux_desk::ipc::open(&["edit", &path]) {
                self.message = e;
            }
            return;
        }
        let (cols, rows) = (self.cols, self.rows);
        *self = Editor::new(Some(&path));
        (self.cols, self.rows) = (cols, rows);
    }

    fn size(&self) -> (i32, i32) {
        (COLS as i32 * glyph_w() + text_x() + 8, BAR_H + ROWS as i32 * GLYPH_H + 32)
    }

    fn resizable(&self) -> bool {
        true
    }

    fn resize(&mut self, w: i32, h: i32) {
        (self.cols, self.rows) = ((((w - text_x() - 8) / glyph_w()).max(20)) as usize, (((h - BAR_H - 32) / GLYPH_H).max(3)) as usize);
        self.follow();
    }

    /// The caret, kept within the lines shown (the Open/Save dialog lies above it).
    fn typing(&self) -> Option<Rect> {
        let row = self.at.0.saturating_sub(self.top).min(self.rows.saturating_sub(1)) as i32;
        let col = self.at.1.saturating_sub(self.left).min(self.cols) as i32;
        Some(Rect { x: text_x() + col * glyph_w(), y: BAR_H + 4 + row * GLYPH_H, w: 2, h: GLYPH_H })
    }

    fn title(&self) -> String {
        let name = if self.path.is_empty() { "untitled" } else { self.path.rsplit('/').next().unwrap_or("") };
        format!("{}{} - Text editor", if self.changed { "*" } else { "" }, name)
    }

    fn draw(&mut self, c: &mut Canvas) {
        c.fill(0, 0, c.w, c.h, ui::FIELD);
        c.fill(0, 0, c.w, BAR_H, ui::BAR);
        ui::spot(Rect { x: 0, y: BAR_H, w: c.w, h: c.h - BAR_H - 24 }, ui::Cursor::Text);
        for (r, label) in buttons().into_iter().zip(BUTTONS) {
            ui::button(c, r, label, ui::BUTTON);
        }
        // The text is drawn into the part of the window that is its own, so that what
        // glides past its edges is cut off.
        let (width, end) = (c.w, c.h - 24);
        if end > BAR_H {
            let offset = self.glide.offset();
            let area = &mut c.px[(BAR_H * width) as usize..(end * width) as usize];
            self.draw_text(&mut Canvas { px: area, w: width, h: end - BAR_H }, offset);
        }
        let bottom = c.h - 24;
        let track = Rect { x: c.w - ui::SCROLL_W, y: BAR_H, w: ui::SCROLL_W, h: bottom - BAR_H };
        self.bar = ui::Scrollbar { track, total: self.lines.len(), shown: self.rows, top: self.top };
        self.bar.draw(c);
        c.fill(0, bottom, c.w, 24, ui::BAR);
        let status = match &self.finding {
            Some(words) => format!("Find: {}_   (Enter, Esc; Ctrl+G next)", words),
            None => format!("Line {}, column {}   {}", self.at.0 + 1, self.at.1 + 1, self.message),
        };
        c.text(8, bottom + 4, &ui::clip(&status, self.cols), ui::TEXT);
        if let Some((d, _)) = &mut self.dialog {
            d.draw(c);
        }
    }

    fn key(&mut self, p: Press) {
        let bytes = bytes_for(p.code, p.mods, p.locked, false);
        if bytes.is_empty() {
            return;
        }
        if let Some((d, _)) = &mut self.dialog {
            let outcome = d.press(&bytes, p.mods & 4 != 0);
            return self.finished(outcome);
        }
        self.message.clear();
        // Working on: a later close asks again.
        self.close_warned = false;
        // Ctrl+Shift+S: save under another name.
        if p.code == 31 && p.mods & 5 == 5 {
            return self.save_as();
        }
        // Shift with a movement key stretches the selection; without it, lets it go.
        if [102, 103, 104, 105, 106, 107, 108, 109].contains(&p.code) {
            if p.mods & 1 == 0 {
                self.mark = None;
            } else if self.mark.is_none() {
                self.mark = Some(self.at);
            }
            self.typing = false;
        }
        if self.finding.is_none() && p.mods & 4 != 0 {
            // Ctrl+Shift+Z redoes, as Ctrl+Y does.
            if p.mods & 1 != 0 && bytes == [26] {
                return self.redo();
            }
            if let 105 | 106 = p.code {
                self.jump(p.code == 105);
                return self.follow();
            }
        }
        self.edit(&bytes);
    }

    fn click(&mut self, x: i32, y: i32, double: bool) {
        if let Some((d, _)) = &mut self.dialog {
            let outcome = d.click(x, y, double);
            return self.finished(outcome);
        }
        if let Some(i) = buttons().iter().position(|r| r.has(x, y)) {
            match i {
                0 => self.open(),
                1 => self.save(),
                2 => self.save_as(),
                4 => self.print(),
                _ if self.changed => self.message = "save first".into(),
                _ => *self = Editor::new(None),
            }
        } else if let Some(grab) = self.bar.press(x, y) {
            (self.grab, self.top) = (Some(grab), self.bar.top_at(y, grab));
        } else if y >= BAR_H + 4 {
            self.point(x, y);
            (self.mark, self.dragging, self.typing) = (Some(self.at), true, false);
            // Once: the cursor. Twice: the word. Three times: the line.
            if double {
                self.doubled = Some(std::time::Instant::now());
                let chars = &self.lines[self.at.0];
                let from = ui::word_step(chars, (self.at.1 + 1).min(chars.len()), true);
                let to = ui::word_step(chars, from, false);
                (self.mark, self.at.1, self.dragging) = (Some((self.at.0, from)), to, false);
            } else if self.doubled.take().is_some_and(|t| t.elapsed().as_millis() < 500) {
                self.select_line();
                self.dragging = false;
            }
        }
    }

    fn motion(&mut self, x: i32, y: i32) {
        if let Some(grab) = self.grab {
            self.top = self.bar.top_at(y, grab);
        }
        if self.dragging && self.dialog.is_none() {
            self.point(x, y);
        }
    }

    fn release(&mut self, _: i32, _: i32) {
        (self.dragging, self.grab) = (false, None);
    }

    fn scroll(&mut self, steps: i32) {
        if let Some((d, _)) = &mut self.dialog {
            return d.scroll(steps);
        }
        let top = (self.top as i64 + steps as i64 * 3).clamp(0, self.lines.len() as i64 - 1) as usize;
        self.glide.moved((top as i32 - self.top as i32) * GLYPH_H);
        self.top = top;
        // The cursor stays on screen.
        // (The cursor itself stays where it is, so that a selection is not changed.)
    }

    fn may_close(&mut self) -> bool {
        if !self.changed || self.close_warned {
            return true;
        }
        (self.close_warned, self.message) = (true, "not saved! close again to throw the changes away".into());
        false
    }
}

/// The window: one editor per tab. The tab bar shows from the second one on.
pub struct Editors {
    tabs: Vec<Editor>,
    active: usize,
    size: (i32, i32),
    /// The last tab was closed.
    closed: bool,
}

impl Editors {
    pub fn new(path: Option<&str>) -> Editors {
        let first = Editor::new(path);
        let size = first.size();
        Editors { tabs: vec![first], active: 0, size, closed: false }
    }

    fn top(&self) -> i32 {
        if self.tabs.len() > 1 {
            TAB_H
        } else {
            0
        }
    }

    /// Every tab has the room below the tab bar.
    fn fit(&mut self) {
        let (w, h) = (self.size.0, self.size.1 - self.top());
        self.tabs.iter_mut().for_each(|t| t.resize(w, h));
    }

    fn add(&mut self, path: Option<&str>) {
        self.tabs.push(Editor::new(path));
        self.active = self.tabs.len() - 1;
        self.fit();
    }

    /// Close a tab; one with changes warns the first time, as the window does.
    fn close(&mut self, i: usize) {
        if !self.tabs[i].may_close() {
            self.active = i;
            return;
        }
        if self.tabs.len() == 1 {
            self.closed = true;
            return;
        }
        self.tabs.remove(i);
        if self.active > i {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        self.fit();
    }

    fn tab(&mut self) -> &mut Editor {
        &mut self.tabs[self.active]
    }

    fn tab_rect(&self, i: usize) -> Rect {
        let w = TAB_W.min((self.size.0 - 8) / self.tabs.len() as i32);
        Rect { x: 4 + i as i32 * w, y: 2, w: w - 4, h: TAB_H - 4 }
    }
}

impl App for Editors {
    fn tick(&self) -> Option<std::time::Duration> {
        self.tabs[self.active].tick()
    }

    fn ready(&mut self) -> bool {
        self.tab().ready()
    }

    fn drag_over(&mut self, x: i32, y: i32, mimes: &[String]) -> Option<String> {
        self.tab().drag_over(x, y, mimes)
    }

    fn dropped(&mut self, _x: i32, _y: i32, _mime: &str, data: &[u8], _moving: bool) {
        let Some(path) = moolux_desk::uri::first_file(data).and_then(|p| p.to_str().map(String::from)) else { return };
        // An untouched empty tab takes the file; otherwise it gets a tab of its own.
        let tab = &self.tabs[self.active];
        if tab.path.is_empty() && !tab.changed && tab.dialog.is_none() {
            self.tabs[self.active] = Editor::new(Some(&path));
            self.fit();
        } else {
            self.add(Some(&path));
        }
    }

    fn size(&self) -> (i32, i32) {
        self.tabs[0].size()
    }

    fn resizable(&self) -> bool {
        true
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.size = (w, h);
        self.fit();
    }

    fn typing(&self) -> Option<Rect> {
        self.tabs[self.active].typing().map(|r| Rect { y: r.y + self.top(), ..r })
    }

    fn title(&self) -> String {
        self.tabs[self.active].title()
    }

    fn draw(&mut self, c: &mut Canvas) {
        let top = self.top();
        let (w, h, active) = (c.w, c.h, self.active);
        if h <= top {
            return;
        }
        self.tabs[active].draw(&mut Canvas { px: &mut c.px[(top * w) as usize..], w, h: h - top });
        if top == 0 {
            return;
        }
        c.fill(0, 0, w, top, ui::BAR);
        for i in 0..self.tabs.len() {
            let (r, tab) = (self.tab_rect(i), &self.tabs[i]);
            c.round(r.x, r.y, r.w, r.h, 5, if i == active { ui::SELECT } else { ui::BUTTON });
            let name = if tab.path.is_empty() { "untitled" } else { tab.path.rsplit('/').next().unwrap_or("") };
            let name = format!("{}{}", if tab.changed { "*" } else { "" }, name);
            c.text(r.x + 8, r.y + 3, &ui::clip(&name, ((r.w - 30) / glyph_w()).max(1) as usize), ui::TEXT);
            c.text(r.x + r.w - 16, r.y + 3, "×", ui::TEXT);
        }
    }

    fn key(&mut self, p: Press) {
        if p.mods & 4 != 0 {
            match p.code {
                // Ctrl+T, Ctrl+W, and Ctrl+Tab (with Shift, backwards).
                20 => return self.add(None),
                17 => return self.close(self.active),
                15 => {
                    let n = self.tabs.len();
                    self.active = (self.active + if p.mods & 1 != 0 { n - 1 } else { 1 }) % n;
                    return;
                }
                _ => {}
            }
        }
        self.tab().key(p);
    }

    fn click(&mut self, x: i32, y: i32, double: bool) {
        let top = self.top();
        if y >= top {
            return self.tab().click(x, y - top, double);
        }
        if let Some(i) = (0..self.tabs.len()).find(|&i| self.tab_rect(i).has(x, y)) {
            let r = self.tab_rect(i);
            if x >= r.x + r.w - 22 {
                self.close(i);
            } else {
                self.active = i;
            }
        }
    }

    fn motion(&mut self, x: i32, y: i32) {
        let top = self.top();
        self.tab().motion(x, y - top);
    }

    fn release(&mut self, x: i32, y: i32) {
        let top = self.top();
        self.tab().release(x, y - top);
    }

    fn scroll(&mut self, steps: i32) {
        self.tab().scroll(steps);
    }

    /// Every tab with changes is warned about, one after another.
    fn may_close(&mut self) -> bool {
        match (0..self.tabs.len()).find(|&i| !self.tabs[i].may_close()) {
            Some(i) => {
                self.active = i;
                false
            }
            None => true,
        }
    }

    fn done(&self) -> bool {
        self.closed
    }
}

/// Pixels that `chars` take when drawn: CJK takes two cells, accents none.
fn span(chars: &[char]) -> i32 {
    // Control characters (tabs) are drawn as one blank cell.
    mono_width(&chars.iter().map(|&c| if c.is_control() { ' ' } else { c }).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_undo_and_find() {
        let mut e = Editor::new(None);
        for b in b"one two" {
            e.edit(&[*b]);
        }
        e.edit(&[1]);
        assert_eq!(e.selected_text(), "one two");
        e.edit(b"x");
        assert_eq!(e.text(), "x");
        e.edit(&[26]);
        assert_eq!(e.text(), "one two");
        e.at = (0, 0);
        e.sought = "two".into();
        e.find();
        assert_eq!(e.selected_text(), "two");
        e.paste("2\n3");
        assert_eq!(e.text(), "one 2\n3");
    }

    #[test]
    fn words_redo_and_whole_lines() {
        let mut e = Editor::new(None);
        for &b in b"one two_x, three" {
            e.edit(&[b]);
        }
        e.jump(true);
        assert_eq!(e.at, (0, 11));
        e.jump(true);
        assert_eq!(e.at, (0, 4));
        e.jump(false);
        assert_eq!(e.at, (0, 9));
        e.edit(&[b'\r']);
        e.undo();
        assert_eq!(e.text(), "one two_x, three");
        e.redo();
        assert_eq!(e.text(), "one two_x\n, three");
        // A new change leaves nothing to redo.
        e.undo();
        e.edit(b"!");
        e.redo();
        assert_eq!(e.text(), "one two_x!, three");
        e.select_line();
        assert_eq!(e.selected_text(), "one two_x!, three");
    }

    #[test]
    fn tabs_open_and_close_and_keep_changes() {
        let ctrl = |code| Press { code, mods: 4, locked: 0 };
        let mut e = Editors::new(None);
        e.key(ctrl(20));
        e.tab().edit(b"x");
        assert_eq!((e.tabs.len(), e.active, e.top()), (2, 1, TAB_H));
        e.key(ctrl(15));
        assert_eq!(e.active, 0);
        // The window does not go while a tab has changes, until asked again.
        assert!(!e.may_close());
        assert_eq!(e.active, 1);
        assert!(e.may_close());
        e.tab().close_warned = false;
        e.key(ctrl(17));
        assert_eq!(e.tabs.len(), 2);
        e.key(ctrl(17));
        e.key(ctrl(17));
        assert!(e.done());
    }

    #[test]
    fn typing_joining_and_saving() {
        let path = std::env::temp_dir().join(format!("desk-edit-{}", std::process::id()));
        let path = path.to_str().unwrap();
        let _ = fs::remove_file(path);
        let mut e = Editor::new(Some(path));
        for b in [b"a", b"b", b"\r", b"c"] {
            e.edit(b);
        }
        assert_eq!(e.text(), "ab\nc");
        e.edit(b"\x1b[H");
        e.edit(b"\x7f");
        assert_eq!(e.text(), "abc");
        assert!(!e.may_close());
        e.edit(&[19]);
        assert_eq!(fs::read_to_string(path).unwrap(), "abc");
        assert!(e.may_close());
        let _ = fs::remove_file(path);
    }
}
