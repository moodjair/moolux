//! Opening an archive lists what is inside, and takes out only what is chosen (like a
//! file roller), without unpacking all of it.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::ui::{self, Rect};

const HEAD: i32 = 30;
const FOOT: i32 = 28;
const ROW: i32 = GLYPH_H + 6;
/// No more names than this are kept: a huge archive is not read to its end.
const MAX: usize = 20_000;

pub enum Act {
    None,
    Close,
    /// Take out these members (an empty list is all of the archive).
    Extract(Vec<String>),
}

pub struct Browser {
    pub path: PathBuf,
    items: Vec<String>,
    cut: bool,
    chosen: BTreeSet<usize>,
    cursor: usize,
    top: usize,
    rows: usize,
    note: String,
}

/// The member names of an archive, in its own order.
pub fn list(path: &Path) -> Option<(Vec<String>, bool)> {
    let mut cmd = if super::is_zip(path) {
        let mut c = Command::new("/bin/unzip");
        c.arg("-Z1").arg(path);
        c
    } else {
        let mut c = Command::new("/bin/tar");
        c.arg("-tf").arg(path);
        c
    };
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn().ok()?;
    let mut names: Vec<String> = BufReader::new(child.stdout.take()?).lines().map_while(Result::ok).take(MAX + 1).collect();
    let cut = names.len() > MAX;
    names.truncate(MAX);
    if cut {
        let _ = child.kill();
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false) || cut;
    (ok && !names.is_empty()).then_some((names, cut))
}

/// The command that takes `names` (or all, when empty) out of `path` into `to`.
/// Members that begin with `-` are left out: they would read as options.
pub fn extract_command(path: &Path, to: &Path, names: &[String], zip: bool) -> Command {
    let names = names.iter().filter(|n| !n.starts_with('-'));
    if zip {
        let mut c = Command::new("/bin/unzip");
        c.arg("-q").arg("-n").arg(path).arg("-d").arg(to);
        for n in names {
            c.arg(n);
            // A chosen folder takes what is under it too.
            if n.ends_with('/') {
                c.arg(format!("{}*", n));
            }
        }
        c
    } else {
        let mut c = Command::new("/bin/tar");
        c.arg("-xf").arg(path).arg("-C").arg(to);
        c.args(names);
        c
    }
}

impl Browser {
    pub fn new(path: &Path) -> Browser {
        let (items, cut, note) = match list(path) {
            Some((items, cut)) => (items, cut, String::new()),
            None => (Vec::new(), false, "The archive cannot be listed".to_string()),
        };
        Browser { path: path.to_path_buf(), items, cut, chosen: BTreeSet::new(), cursor: 0, top: 0, rows: 10, note }
    }

    fn rect(c_w: i32, c_h: i32) -> Rect {
        let (w, h) = ((c_w - 80).max(100), (c_h - 80).max(100));
        Rect { x: (c_w - w) / 2, y: (c_h - h) / 2, w, h }
    }

    fn follow(&mut self) {
        let rows = self.rows.max(1);
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor >= self.top + rows {
            self.top = self.cursor + 1 - rows;
        }
    }

    /// What Enter takes out: the marked members, or the one under the cursor.
    fn picked(&self) -> Vec<String> {
        if self.chosen.is_empty() {
            return self.items.get(self.cursor).cloned().into_iter().collect();
        }
        self.chosen.iter().filter_map(|&i| self.items.get(i).cloned()).collect()
    }

    pub fn key(&mut self, code: u16, ctrl: bool, shift: bool) -> Act {
        let last = self.items.len().saturating_sub(1);
        let page = self.rows.max(1);
        match code {
            1 => return Act::Close,
            103 => self.cursor = self.cursor.saturating_sub(1),
            108 => self.cursor = (self.cursor + 1).min(last),
            104 => self.cursor = self.cursor.saturating_sub(page),
            109 => self.cursor = (self.cursor + page).min(last),
            102 => self.cursor = 0,
            107 => self.cursor = last,
            57 if !self.items.is_empty() => {
                // Space marks, and moves on.
                if !self.chosen.remove(&self.cursor) {
                    self.chosen.insert(self.cursor);
                }
                self.cursor = (self.cursor + 1).min(last);
            }
            30 if ctrl => {
                self.chosen = if self.chosen.len() == self.items.len() { BTreeSet::new() } else { (0..self.items.len()).collect() };
            }
            // Shift+Enter takes everything.
            28 | 96 if shift && !self.items.is_empty() => return Act::Extract(Vec::new()),
            28 | 96 if !self.items.is_empty() => return Act::Extract(self.picked()),
            _ => {}
        }
        self.follow();
        Act::None
    }

    pub fn click(&mut self, x: i32, y: i32, double: bool, room: (i32, i32)) -> Act {
        let r = Self::rect(room.0, room.1);
        if !r.has(x, y) {
            return Act::Close;
        }
        let list_top = r.y + HEAD;
        if y >= list_top && y < r.y + r.h - FOOT {
            let i = self.top + ((y - list_top) / ROW) as usize;
            if i < self.items.len() {
                self.cursor = i;
                if double {
                    return Act::Extract(vec![self.items[i].clone()]);
                }
                if !self.chosen.remove(&i) {
                    self.chosen.insert(i);
                }
            }
        } else if y >= r.y + r.h - FOOT {
            return Act::Extract(self.picked());
        }
        Act::None
    }

    pub fn scroll(&mut self, steps: i32) {
        let max = self.items.len().saturating_sub(self.rows);
        self.top = (self.top as i32 + steps * 3).clamp(0, max as i32) as usize;
    }

    pub fn draw(&mut self, c: &mut Canvas) {
        let r = Self::rect(c.w, c.h);
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 9, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, 8, ui::BACK);
        let room = ((r.w - 20) / glyph_w()).max(1) as usize;
        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let head = format!("{}   {} items{}", name, self.items.len(), if self.cut { "+" } else { "" });
        c.text(r.x + 10, r.y + 7, &ui::clip(&head, room), ui::TEXT);
        self.rows = ((r.h - HEAD - FOOT) / ROW).max(1) as usize;
        self.follow();
        c.fill(r.x + 4, r.y + HEAD, r.w - 8, r.h - HEAD - FOOT, ui::FIELD);
        if self.items.is_empty() {
            c.text(r.x + 14, r.y + HEAD + 8, &self.note, ui::DIM);
        }
        for (row, i) in (self.top..self.items.len()).take(self.rows).enumerate() {
            let y = r.y + HEAD + row as i32 * ROW;
            let marked = self.chosen.contains(&i);
            if marked {
                c.fill(r.x + 4, y, r.w - 8, ROW, ui::ACCENT);
            } else if i == self.cursor {
                c.fill(r.x + 4, y, r.w - 8, ROW, ui::BUTTON);
            }
            let mark = if marked { "[x] " } else { "[ ] " };
            let text = format!("{}{}", mark, self.items[i]);
            let clipped: String = text.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect();
            c.text(r.x + 12, y + 3, &ui::clip(&clipped, room.saturating_sub(2)), ui::TEXT);
        }
        let hint = if self.chosen.is_empty() { "Space marks, Enter takes out this one, Shift+Enter all, Esc closes".to_string() } else { format!("{} marked: Enter takes them out, Esc closes", self.chosen.len()) };
        c.text(r.x + 10, r.y + r.h - FOOT + 6, &ui::clip(&hint, room), ui::DIM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(items: &[&str]) -> Browser {
        Browser { path: "a.zip".into(), items: items.iter().map(|s| s.to_string()).collect(), cut: false, chosen: BTreeSet::new(), cursor: 0, top: 0, rows: 3, note: String::new() }
    }

    #[test]
    fn enter_takes_the_marked_members_or_the_one_under_the_cursor() {
        let mut b = browser(&["a/", "a/x", "b"]);
        b.key(108, false, false);
        assert!(matches!(b.key(28, false, false), Act::Extract(v) if v == ["a/x"]));
        b.key(57, false, false); // marks a/x, moves to b
        b.key(57, false, false); // marks b
        assert!(matches!(b.key(28, false, false), Act::Extract(v) if v == ["a/x", "b"]));
        assert!(matches!(b.key(28, false, true), Act::Extract(v) if v.is_empty()));
        assert!(matches!(b.key(1, false, false), Act::Close));
    }

    #[test]
    fn the_cursor_stays_in_view() {
        let mut b = browser(&["1", "2", "3", "4", "5", "6"]);
        for _ in 0..5 {
            b.key(108, false, false);
        }
        assert_eq!((b.cursor, b.top), (5, 3));
        b.key(102, false, false);
        assert_eq!((b.cursor, b.top), (0, 0));
    }

    #[test]
    fn options_are_never_member_names() {
        let c = extract_command(Path::new("a.tar"), Path::new("out"), &["-x".into(), "ok".into()], false);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-xf", "a.tar", "-C", "out", "ok"]);
        let c = extract_command(Path::new("a.zip"), Path::new("out"), &["d/".into()], true);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[args.len() - 2..], ["d/", "d/*"]);
    }

    #[test]
    fn a_tar_is_listed_by_the_archive_tool() {
        if !Path::new("/bin/tar").exists() {
            return;
        }
        let b = Browser::new(Path::new("/nonexistent.tar"));
        assert!(b.items.is_empty() && !b.note.is_empty());
    }
}
