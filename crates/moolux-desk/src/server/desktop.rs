//! The desktop's icons: the shortcuts of the classic layout and what is in `~/Desktop`,
//! and what files dropped on the desktop do. Everything that reads or writes files for a
//! drop runs as the session's user (`desk drop-files`); the server only lists names.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{State, ICONS, ICON_H, ICON_W};
use crate::ui;

/// No more than this many of the user's files are shown.
const MOST: usize = 60;

/// What a drop on the desktop does.
#[derive(Clone, PartialEq, Debug)]
pub enum Onto {
    Folder(PathBuf),
    Trash,
    Editor,
}

pub struct Item {
    pub label: String,
    pub kind: String,
    /// The application and argument a double click starts.
    pub open: Vec<String>,
    pub onto: Option<Onto>,
}

/// The names in `HOME/Desktop` with whether each is a folder: folders first. Nothing when
/// it is not a real folder of this user, so that a link cannot show another's files.
pub fn scan(home: &str, uid: u32) -> Vec<(String, bool)> {
    let dir = Path::new(home).join("Desktop");
    if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && m.uid() == uid) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(&dir) else { return Vec::new() };
    let mut out: Vec<(String, bool)> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok().map(|n| (n, fs::metadata(e.path()).is_ok_and(|m| m.is_dir()))))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    out.sort_by_key(|(n, dir)| (!dir, n.to_lowercase()));
    out.truncate(MOST);
    out
}

/// The top left corner of the `i`th icon: down the columns, from `top` to above `floor`.
fn place(i: usize, top: i32, floor: i32) -> (i32, i32) {
    let rows = ((floor - top - 16) / ICON_H).max(1) as usize;
    (16 + (i / rows) as i32 * ICON_W, top + 16 + (i % rows) as i32 * ICON_H)
}

impl State {
    pub(super) fn desktop_items(&self) -> Vec<Item> {
        let home = self.session.as_ref().map(|s| PathBuf::from(&s.user.home));
        let mut out = Vec::new();
        // The modern desktop has no shortcuts, only the user's own files.
        for (label, args, kind) in ICONS.iter().filter(|_| !self.is_modern()) {
            let onto = match *label {
                "Home" => home.clone().map(Onto::Folder),
                "Trash" => Some(Onto::Trash),
                "Editor" => Some(Onto::Editor),
                _ => None,
            };
            out.push(Item { label: label.to_string(), kind: kind.to_string(), open: args.iter().map(|a| a.to_string()).collect(), onto });
        }
        let Some(dir) = home.map(|h| h.join("Desktop")) else { return out };
        for (name, folder) in &self.desktop_files {
            let path = dir.join(name);
            // A shortcut to a program: only its name is looked at, never what is in it.
            if let Some((label, args)) = name.strip_suffix(".desktop").and_then(|n| self.pins.programs.iter().find(|p| p.0 == n)) {
                out.push(Item { label: ui::clip(label, (ICON_W / crate::canvas::glyph_w().max(1)) as usize), kind: super::pins::icon(args).to_string(), open: args.clone(), onto: None });
                continue;
            }
            let app = if *folder { "files" } else { crate::files::program_for(name) };
            let kind = match app {
                "files" => "folder",
                "view" => "view",
                _ => "edit",
            };
            out.push(Item {
                label: ui::clip(name, (ICON_W / crate::canvas::glyph_w().max(1)) as usize),
                kind: kind.to_string(),
                open: vec![app.to_string(), path.to_string_lossy().into_owned()],
                onto: folder.then(|| Onto::Folder(path)),
            });
        }
        out
    }

    pub(super) fn icon_place(&self, i: usize) -> (i32, i32) {
        place(i, self.top_inset(), self.floor())
    }

    pub(super) fn icon_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.desktop_items().len()).find(|&i| {
            let (ix, iy) = self.icon_place(i);
            ui::Rect { x: ix, y: iy, w: ICON_W, h: ICON_H }.has(x, y)
        })
    }

    /// Where a drop at a point of the bare desktop goes, if anywhere.
    pub(super) fn onto_at(&self, x: i32, y: i32) -> Option<Onto> {
        let home = self.session.as_ref()?.user.home.clone();
        match self.icon_at(x, y) {
            Some(i) => self.desktop_items().swap_remove(i).onto,
            None => Some(Onto::Folder(Path::new(&home).join("Desktop"))),
        }
    }

    /// Look at `~/Desktop` again.
    pub(super) fn scan_desktop(&mut self) {
        let found = self.session.as_ref().map_or_else(Vec::new, |s| scan(&s.user.home, s.user.uid));
        if found != self.desktop_files {
            (self.desktop_files, self.clicked_icon, self.dirty) = (found, None, true);
            let shortcuts = self.desktop_files.iter().any(|f| f.0.ends_with(".desktop"));
            self.pins.programs = match &self.session {
                Some(s) if shortcuts => super::menu::programs(&s.user.home),
                _ => Vec::new(),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_fill_columns_and_only_real_desktops_are_listed() {
        assert_eq!(place(0, 0, 600), (16, 16));
        let rows = ((600 - 16) / ICON_H) as usize;
        assert_eq!(place(rows, 0, 600), (16 + ICON_W, 16));
        assert_eq!(place(rows + 1, 32, 632), (16 + ICON_W, 32 + 16 + ICON_H));

        let home = std::env::temp_dir().join(format!("desk-icons-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("Desktop/zdir")).unwrap();
        fs::write(home.join("Desktop/b.txt"), "").unwrap();
        fs::write(home.join("Desktop/.hidden"), "").unwrap();
        let uid = fs::metadata(&home).unwrap().uid();
        let h = home.to_str().unwrap();
        assert_eq!(scan(h, uid), [("zdir".to_string(), true), ("b.txt".to_string(), false)]);
        // Another user's, or a link to elsewhere, shows nothing.
        assert!(scan(h, uid + 1).is_empty());
        fs::rename(home.join("Desktop"), home.join("real")).unwrap();
        std::os::unix::fs::symlink(home.join("real"), home.join("Desktop")).unwrap();
        assert!(scan(h, uid).is_empty());
        let _ = fs::remove_dir_all(&home);
    }
}
