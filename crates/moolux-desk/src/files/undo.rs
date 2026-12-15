//! Undo and redo (`Ctrl+Z`, `Ctrl+Y`) for what Files did to names: a rename, a move, and
//! sending things to the Trash. Each entry is a group of steps (a batch rename is one entry).

use std::io;
use std::path::{Path, PathBuf};

use super::{move_to, restore, trash};

/// How many entries are kept.
const KEEP: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// `from` was renamed or moved to `to`.
    Move { from: PathBuf, to: PathBuf },
    /// `orig` went to the Trash and is called `bin` there.
    Trashed { orig: PathBuf, bin: String },
    /// What the Trash gave back to `orig`.
    Restored { orig: PathBuf },
}

impl Step {
    /// Take the step back; the answer is the step that does it again.
    fn reverse(&self, home: &Path) -> io::Result<Step> {
        match self {
            Step::Move { from, to } => move_to(to, from).map(|()| Step::Move { from: to.clone(), to: from.clone() }),
            Step::Trashed { orig, bin } => restore(home, bin).map(|()| Step::Restored { orig: orig.clone() }),
            Step::Restored { orig } => trash(home, orig).map(|bin| Step::Trashed { orig: orig.clone(), bin }),
        }
    }
}

#[derive(Default)]
pub struct History {
    undo: Vec<Vec<Step>>,
    redo: Vec<Vec<Step>>,
}

impl History {
    /// Something was done: it can be undone, and what was undone before it cannot be redone.
    pub fn note(&mut self, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push(steps);
        if self.undo.len() > KEEP {
            self.undo.remove(0);
        }
    }

    /// Undo the latest entry. The text says what happened.
    pub fn undo(&mut self, home: &Path) -> String {
        let Some(group) = self.undo.pop() else { return "nothing to undo".into() };
        match Self::apply(&group, home) {
            Ok(back) => {
                self.redo.push(back);
                "undone".into()
            }
            Err((e, rest)) => {
                self.redo.extend(rest);
                e
            }
        }
    }

    pub fn redo(&mut self, home: &Path) -> String {
        let Some(group) = self.redo.pop() else { return "nothing to redo".into() };
        match Self::apply(&group, home) {
            Ok(back) => {
                self.undo.push(back);
                "redone".into()
            }
            Err((e, rest)) => {
                self.undo.extend(rest);
                e
            }
        }
    }

    /// Reverse a group, last step first; the answer undoes the group again. When a step
    /// fails, what had been reversed is returned as an entry of its own.
    fn apply(group: &[Step], home: &Path) -> Result<Vec<Step>, (String, Option<Vec<Step>>)> {
        let mut back = Vec::new();
        for step in group.iter().rev() {
            match step.reverse(home) {
                Ok(s) => back.insert(0, s),
                Err(e) => return Err((format!("could not undo: {}", e), (!back.is_empty()).then_some(back))),
            }
        }
        Ok(back)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rename_and_trash_are_undone_and_redone() {
        let home = std::env::temp_dir().join(format!("desk-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("a.txt"), "a").unwrap();
        fs::write(home.join("c.txt"), "c").unwrap();
        let mut h = History::default();
        // A rename.
        move_to(&home.join("a.txt"), &home.join("b.txt")).unwrap();
        h.note(vec![Step::Move { from: home.join("a.txt"), to: home.join("b.txt") }]);
        // The Trash.
        let bin = trash(&home, &home.join("c.txt")).unwrap();
        h.note(vec![Step::Trashed { orig: home.join("c.txt"), bin }]);
        assert!(!home.join("c.txt").exists());
        assert_eq!(h.undo(&home), "undone");
        assert!(home.join("c.txt").exists());
        assert_eq!(h.undo(&home), "undone");
        assert!(home.join("a.txt").exists() && !home.join("b.txt").exists());
        assert_eq!(h.undo(&home), "nothing to undo");
        // And again, in the order it was done.
        assert_eq!(h.redo(&home), "redone");
        assert!(home.join("b.txt").exists());
        assert_eq!(h.redo(&home), "redone");
        assert!(!home.join("c.txt").exists());
        assert_eq!(h.redo(&home), "nothing to redo");
        // A new action ends the redo line.
        h.undo(&home);
        h.note(vec![Step::Move { from: home.join("x"), to: home.join("y") }]);
        assert_eq!(h.redo(&home), "nothing to redo");
        // Undoing what has vanished says so and does not lose the entry's other steps.
        assert!(h.undo(&home).starts_with("could not undo"));
        let _ = fs::remove_dir_all(&home);
    }
}
