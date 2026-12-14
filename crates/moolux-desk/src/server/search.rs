//! One search box in the middle of the screen: Super+Space (or Alt+Space) starts
//! programs, works out sums and finds recent files; Super+. picks a symbol to paste.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{menu, Popup, State, ITEM_H};
use crate::canvas::{glyph_w, Canvas};
use crate::panel;
use crate::ui::{self, Rect};

const W: i32 = 560;
const HEAD: i32 = 40;
const ROWS: usize = 8;
/// The most recently changed files offered.
const FILES: usize = 200;

/// Symbols by what people call them, in English and Indonesian.
const SYMBOLS: [(&str, &str); 48] = [
    ("✓", "check tick centang benar"),
    ("✗", "cross wrong silang salah"),
    ("×", "times multiply kali"),
    ("÷", "divide bagi"),
    ("±", "plus minus"),
    ("≈", "about approximately kira"),
    ("≠", "not equal tidak sama"),
    ("≤", "less or equal kurang"),
    ("≥", "greater or equal lebih"),
    ("∞", "infinity tak hingga"),
    ("√", "root akar"),
    ("π", "pi"),
    ("µ", "micro mikro"),
    ("²", "squared kuadrat"),
    ("³", "cubed kubik"),
    ("½", "half setengah"),
    ("¼", "quarter seperempat"),
    ("¾", "three quarters tiga perempat"),
    ("%", "percent persen"),
    ("‰", "per mille permil"),
    ("°", "degree derajat"),
    ("→", "arrow right panah kanan"),
    ("←", "arrow left panah kiri"),
    ("↑", "arrow up panah atas"),
    ("↓", "arrow down panah bawah"),
    ("↔", "arrow both panah dua arah"),
    ("⇒", "implies double arrow panah"),
    ("•", "bullet dot titik"),
    ("·", "middle dot titik tengah"),
    ("…", "ellipsis dots titik tiga"),
    ("–", "en dash garis"),
    ("—", "em dash garis panjang"),
    ("«", "quote left kutip"),
    ("»", "quote right kutip"),
    ("§", "section pasal"),
    ("¶", "paragraph paragraf"),
    ("©", "copyright hak cipta"),
    ("®", "registered merek terdaftar"),
    ("™", "trademark merek"),
    ("€", "euro currency mata uang"),
    ("£", "pound currency mata uang"),
    ("¥", "yen yuan currency mata uang"),
    ("₿", "bitcoin currency"),
    ("☺", "smile smiley senyum emoji"),
    ("☹", "sad frown sedih emoji"),
    ("♥", "heart love hati cinta emoji"),
    ("★", "star bintang emoji"),
    ("☎", "phone telephone telepon emoji"),
];

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Launch(Vec<String>),
    /// Put on the clipboard.
    Copy(String),
}

#[derive(Default)]
pub struct Search {
    symbols: bool,
    query: String,
    cursor: usize,
    entries: Vec<(String, Act)>,
    /// What can be found, gathered as the box opens.
    programs: Vec<(String, Vec<String>)>,
    files: Vec<PathBuf>,
}

/// The sum typed, when it is one: after a "=", or plainly numbers and signs.
fn sum(query: &str) -> Option<(String, String)> {
    let text = query.strip_prefix('=').unwrap_or(query).trim();
    let asked = query.starts_with('=');
    let plain = text.chars().all(|c| c.is_ascii_digit() || " .+-*/()".contains(c)) && text.chars().skip(1).any(|c| "+-*/".contains(c));
    if !(asked || plain) {
        return None;
    }
    let value = crate::calc::evaluate(text).filter(|v| v.is_finite())?;
    let shown = if value == value.trunc() && value.abs() < 1e15 { format!("{}", value as i64) } else { format!("{}", (value * 1e10).round() / 1e10) };
    Some((format!("{} = {}", text, shown), shown))
}

/// The program that opens a file.
fn opener(path: &Path) -> &'static str {
    let name = path.to_string_lossy().to_lowercase();
    if moolux_picture::is_image(&name) {
        "view"
    } else if crate::pdf::is_pdf(&name) {
        "pdf"
    } else if [".mp3", ".wav", ".ogg", ".flac", ".sbc"].iter().any(|e| name.ends_with(e)) {
        "play"
    } else {
        "edit"
    }
}

/// The files of the user's usual folders, the last changed first. Folders are not walked
/// into, and nothing hidden is offered.
fn recent_files(home: &Path) -> Vec<PathBuf> {
    let mut all: Vec<(SystemTime, PathBuf)> = ["", "Desktop", "Documents", "Downloads", "Pictures"]
        .iter()
        .flat_map(|d| std::fs::read_dir(home.join(d)).into_iter().flatten().flatten().take(500))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        // The kind of the entry itself: a link is not followed.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0));
    all.into_iter().take(FILES).map(|(_, p)| p).collect()
}

impl Search {
    /// What matches what was typed, the best first.
    fn find(&mut self) {
        self.cursor = 0;
        let query = self.query.clone();
        if self.symbols {
            let words = query.to_lowercase();
            self.entries = SYMBOLS
                .iter()
                .filter(|(s, names)| query == *s || words.split_whitespace().all(|w| names.contains(w)))
                .map(|(s, names)| (format!("{}   {}", s, names), Act::Copy(s.to_string())))
                .collect();
            return;
        }
        let mut found: Vec<(String, Act)> = sum(&query).map(|(label, value)| (label, Act::Copy(value))).into_iter().collect();
        let labels: Vec<&str> = self.programs.iter().map(|p| p.0.as_str()).collect();
        found.extend(panel::find_entries(&labels, &query).into_iter().map(|i| (self.programs[i].0.clone(), Act::Launch(self.programs[i].1.clone()))));
        // Files only once something is typed.
        if !query.trim().is_empty() {
            let names: Vec<&str> = self.files.iter().map(|p| p.file_name().and_then(|n| n.to_str()).unwrap_or("")).collect();
            found.extend(panel::filter(&names, &query).into_iter().map(|i| {
                let path = &self.files[i];
                (format!("File: {}", names[i]), Act::Launch(vec![opener(path).into(), path.to_string_lossy().into_owned()]))
            }));
        }
        self.entries = found;
    }
}

impl State {
    pub(super) fn toggle_search(&mut self, symbols: bool) {
        let open = self.popup == Some(Popup::Search) && self.ext.search.symbols == symbols;
        (self.menu, self.popup, self.dirty) = (false, None, true);
        if open {
            return;
        }
        let home = self.session.as_ref().map(|s| s.user.home.clone()).unwrap_or_default();
        self.ext.search = Search {
            symbols,
            programs: if symbols { Vec::new() } else { menu::programs(&home) },
            files: if symbols || home.is_empty() { Vec::new() } else { recent_files(Path::new(&home)) },
            ..Search::default()
        };
        self.ext.search.find();
        self.popup = Some(Popup::Search);
    }

    /// A key while the box is open; false leaves it to the rest of the desktop.
    pub(super) fn search_key(&mut self, code: u32, typed: &str) -> bool {
        // Modifiers pass, and so do shortcuts with Super or Alt.
        if matches!(code, 29 | 97 | 42 | 54 | 56 | 100 | 125 | 126) || self.mods & 72 != 0 {
            return false;
        }
        let s = &mut self.ext.search;
        match code {
            1 => self.popup = None,
            103 => s.cursor = s.cursor.saturating_sub(1),
            108 => s.cursor = (s.cursor + 1).min(s.entries.len().saturating_sub(1)),
            28 | 96 => {
                let at = s.cursor;
                self.search_run(at);
            }
            14 => {
                s.query.pop();
                s.find();
            }
            _ if !typed.is_empty() && typed.chars().all(|c| !c.is_control()) && s.query.len() < 100 => {
                s.query.push_str(typed);
                s.find();
            }
            _ => {}
        }
        self.dirty = true;
        true
    }

    fn search_run(&mut self, at: usize) {
        let Some((_, act)) = self.ext.search.entries.get(at).cloned() else { return };
        (self.popup, self.dirty) = (None, true);
        match act {
            Act::Launch(args) => self.launch(&args.iter().map(String::as_str).collect::<Vec<_>>()),
            Act::Copy(text) => {
                self.copy_text(&text);
                self.flash(format!("Copied {}: paste with Ctrl+V", text));
            }
        }
    }

    /// The first row shown, so that the chosen one is in view.
    fn search_top(&self) -> usize {
        self.ext.search.cursor.saturating_sub(ROWS - 1)
    }

    pub(super) fn search_rect(&self) -> Rect {
        let (w, h) = self.screen;
        let width = W.min(w - 20);
        Rect { x: (w - width) / 2, y: h / 6, w: width, h: HEAD + ROWS as i32 * ITEM_H + 10 }
    }

    pub(super) fn search_click(&mut self, r: Rect, y: i32) {
        self.popup = Some(Popup::Search);
        if y >= r.y + HEAD {
            let at = self.search_top() + ((y - r.y - HEAD) / ITEM_H) as usize;
            self.search_run(at);
        }
    }

    pub(super) fn draw_search(&self, c: &mut Canvas, r: Rect) {
        let s = &self.ext.search;
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 11, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, 10, ui::BACK);
        c.round(r.x + 8, r.y + 8, r.w - 16, HEAD - 12, 6, ui::FIELD);
        let hint = if s.symbols { "Search for a symbol" } else { "Search programs and files, or type a sum" };
        let room = ((r.w - 40) / glyph_w()).max(0) as usize;
        let (text, colour) = if s.query.is_empty() { (hint.to_string(), ui::DIM) } else { (format!("{}_", s.query), ui::TEXT) };
        c.text(r.x + 18, r.y + 14, &ui::clip(&text, room), colour);
        for (row, (i, (label, _))) in s.entries.iter().enumerate().skip(self.search_top()).take(ROWS).enumerate() {
            let place = Rect { x: r.x + 8, y: r.y + HEAD + row as i32 * ITEM_H, w: r.w - 16, h: ITEM_H };
            if i == s.cursor {
                c.round(place.x, place.y, place.w, place.h, 6, ui::SELECT);
            }
            c.text(place.x + 10, place.y + (ITEM_H - 16) / 2, &ui::clip(label, room), ui::TEXT);
            ui::spot(place, ui::Cursor::Hand);
        }
        if s.entries.is_empty() {
            c.text(r.x + 18, r.y + HEAD + 8, "Nothing found", ui::DIM);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_are_worked_out_and_words_are_not_sums() {
        assert_eq!(sum("= 25000*12"), Some(("25000*12 = 300000".into(), "300000".into())));
        assert_eq!(sum("10/4").map(|s| s.1), Some("2.5".into()));
        assert_eq!((sum("2024"), sum("term"), sum("= 1/0"), sum("-5")), (None, None, None, None));
    }

    #[test]
    fn programs_files_and_symbols_are_found() {
        let mut s = Search { programs: vec![("Terminal".into(), vec!["term".into()]), ("Restart".into(), vec!["restart".into()])], files: vec![PathBuf::from("/h/terms.pdf")], ..Search::default() };
        s.query = "term".into();
        s.find();
        assert_eq!(s.entries[0].1, Act::Launch(vec!["term".into()]));
        assert_eq!(s.entries[1].1, Act::Launch(vec!["pdf".into(), "/h/terms.pdf".into()]));
        // Words people use for the entry, and nothing typed offers no files.
        s.query = "reboot".into();
        s.find();
        assert_eq!(s.entries[0].1, Act::Launch(vec!["restart".into()]));
        s.query.clear();
        s.find();
        assert_eq!(s.entries.len(), 2);
        let mut picker = Search { symbols: true, query: "panah kanan".into(), ..Search::default() };
        picker.find();
        assert_eq!(picker.entries[0].1, Act::Copy("→".into()));
    }
}
