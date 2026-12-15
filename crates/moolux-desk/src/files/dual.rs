//! Split View: `F3` puts a second Files pane beside the first. Each pane is a whole Files
//! (its own tabs, folder, search and job), drawn on its own and placed side by side; the
//! keys, clicks and drags go to the pane they belong to. `F6` copies what is chosen in the
//! pane that has the keyboard into the folder of the other, `Shift+F6` moves it.

use std::time::Duration;

use super::{job, Files};
use crate::app::{App, Press};
use crate::canvas::Canvas;
use crate::ui::{self, Rect};

const KEY_F3: u32 = 61;
const KEY_F6: u32 = 64;
/// Each pane needs this much room to be usable (Files keeps to it).
const PANE_MIN: i32 = 640;

pub struct Dual {
    left: Files,
    right: Option<Files>,
    /// The pane that has the keyboard: 0 or 1.
    focus: usize,
    /// The pane the pointer is over, for the wheel.
    hover: usize,
    size: (i32, i32),
    maximize: bool,
}

/// Which pane a point is in, and its place inside that pane.
pub fn pane_at(split: bool, width: i32, x: i32) -> (usize, i32) {
    let half = width / 2;
    if split && x >= half {
        (1, x - half)
    } else {
        (0, x)
    }
}

impl Dual {
    pub fn new(dir: Option<&str>) -> Dual {
        Dual { left: Files::new(dir), right: None, focus: 0, hover: 0, size: (900, 560), maximize: false }
    }

    fn split(&self) -> bool {
        self.right.is_some()
    }

    fn pane(&mut self, i: usize) -> &mut Files {
        match (i, self.right.as_mut()) {
            (1, Some(r)) => r,
            _ => &mut self.left,
        }
    }

    fn fit(&mut self) {
        let (w, h) = self.size;
        let half = w / 2;
        if let Some(r) = self.right.as_mut() {
            self.left.resize(half, h);
            r.resize(w - half, h);
        } else {
            self.left.resize(w, h);
        }
    }

    fn toggle(&mut self) {
        if self.right.take().is_some() {
            self.focus = 0;
            self.hover = 0;
        } else {
            let dir = self.left.dir();
            self.right = Some(Files::new(dir.to_str()));
            // Two panes want a wide window.
            self.maximize = self.size.0 < 2 * PANE_MIN;
        }
        self.fit();
    }

    /// Copy (or move) what is chosen in the focused pane into the other pane's folder.
    fn send(&mut self, cut: bool) {
        let (from, to) = (self.focus, 1 - self.focus);
        if !self.split() {
            return;
        }
        let items = self.pane(from).paths();
        let dest = self.pane(to).dir();
        if items.is_empty() {
            self.pane(from).message = "choose something to copy to the other pane".into();
            return;
        }
        self.pane(to).work(|| job::Job::paste(items, dest, cut, job::Policy::quiet(cut), || {}));
        // What was moved is gone from where it was.
        if cut {
            self.pane(from).reload();
        }
    }
}

impl App for Dual {
    fn size(&self) -> (i32, i32) {
        self.left.size()
    }

    fn resizable(&self) -> bool {
        true
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.size = (w, h);
        self.fit();
    }

    fn title(&self) -> String {
        match (self.focus, self.right.as_ref()) {
            (1, Some(r)) => r.title(),
            _ => self.left.title(),
        }
    }

    fn draw(&mut self, c: &mut Canvas) {
        let Some(right) = self.right.as_mut() else { return self.left.draw(c) };
        let half = c.w / 2;
        for (i, (pane, x, w)) in [(&mut self.left, 0, half), (right, half, c.w - half)].into_iter().enumerate() {
            let mut buffer = vec![0u32; (w.max(1) * c.h.max(1)) as usize];
            pane.draw(&mut Canvas { px: &mut buffer, w, h: c.h });
            c.blit(x, 0, &buffer, w, c.h);
            // The pane with the keyboard has the accent along its top.
            c.fill(x, 0, w, 2, if i == self.focus { ui::ACCENT } else { ui::BORDER });
        }
        c.fill(half - 1, 0, 2, c.h, ui::BORDER);
    }

    fn key(&mut self, p: Press) {
        // Tab is Files' own while it types a name; F3 and F6 are only ours.
        match p.code {
            KEY_F3 => self.toggle(),
            KEY_F6 if self.split() => self.send(p.mods & 1 != 0),
            _ => {
                let focus = self.focus;
                self.pane(focus).key(p)
            }
        }
    }

    fn click(&mut self, x: i32, y: i32, double: bool) {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        (self.focus, self.hover) = (i, i);
        self.pane(i).click(x, y, double);
    }

    fn modifiers(&mut self, mods: u32) {
        self.left.modifiers(mods);
        if let Some(r) = self.right.as_mut() {
            r.modifiers(mods);
        }
    }

    fn menu(&mut self, x: i32, y: i32) {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        (self.focus, self.hover) = (i, i);
        self.pane(i).menu(x, y);
    }

    fn middle(&mut self, x: i32, y: i32) {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        self.pane(i).middle(x, y);
    }

    fn take_maximize(&mut self) -> bool {
        std::mem::take(&mut self.maximize) | self.left.take_maximize()
    }

    fn release(&mut self, x: i32, y: i32) {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        self.pane(i).release(x, y);
    }

    fn motion(&mut self, x: i32, y: i32) {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        self.hover = i;
        self.pane(i).motion(x, y);
    }

    fn scroll(&mut self, steps: i32) {
        let i = self.hover;
        self.pane(i).scroll(steps);
    }

    fn navigate(&mut self, forward: bool) {
        let i = self.focus;
        self.pane(i).navigate(forward);
    }

    fn cursor(&self, x: i32, y: i32) -> ui::Cursor {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        match (i, self.right.as_ref()) {
            (1, Some(r)) => r.cursor(x, y),
            _ => self.left.cursor(x, y),
        }
    }

    fn ready(&mut self) -> bool {
        let right = self.right.as_mut().is_some_and(|r| r.ready());
        self.left.ready() | right
    }

    fn tick(&self) -> Option<Duration> {
        match (self.left.tick(), self.right.as_ref().and_then(|r| r.tick())) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn may_close(&mut self) -> bool {
        let right = self.right.as_mut().is_none_or(|r| r.may_close());
        self.left.may_close() & right
    }

    fn done(&self) -> bool {
        self.left.done()
    }

    fn typing(&self) -> Option<Rect> {
        let half = self.size.0 / 2;
        match (self.focus, self.right.as_ref()) {
            (1, Some(r)) => r.typing().map(|t| Rect { x: t.x + half, ..t }),
            _ => self.left.typing(),
        }
    }

    fn take_drag(&mut self) -> Option<Vec<(String, Vec<u8>)>> {
        let i = self.hover;
        self.pane(i).take_drag()
    }

    fn drag_done(&mut self) {
        self.left.drag_done();
        if let Some(r) = self.right.as_mut() {
            r.drag_done();
        }
    }

    fn drag_over(&mut self, x: i32, y: i32, mimes: &[String]) -> Option<String> {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        self.pane(i).drag_over(x, y, mimes)
    }

    fn drag_left(&mut self) {
        self.left.drag_left();
        if let Some(r) = self.right.as_mut() {
            r.drag_left();
        }
    }

    fn dropped(&mut self, x: i32, y: i32, mime: &str, data: &[u8], moving: bool) {
        let (i, x) = pane_at(self.split(), self.size.0, x);
        self.pane(i).dropped(x, y, mime, data, moving);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_belongs_to_the_pane_it_is_in() {
        assert_eq!(pane_at(false, 1000, 700), (0, 700));
        assert_eq!(pane_at(true, 1000, 499), (0, 499));
        assert_eq!(pane_at(true, 1000, 500), (1, 0));
        assert_eq!(pane_at(true, 1000, 750), (1, 250));
    }

    fn press(code: u32, mods: u32) -> Press {
        Press { code, mods, locked: 0 }
    }

    #[test]
    fn f3_splits_and_f6_copies_to_the_other_pane() {
        let base = std::env::temp_dir().join(format!("desk-dual-{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("note.txt"), "hello").unwrap();
        let mut d = Dual::new(a.to_str());
        d.resize(1400, 600);
        assert!(!d.split());
        d.key(press(KEY_F3, 0));
        assert!(d.split());
        // Two panes in a narrow window ask for it to be wider.
        assert!(d.take_maximize() || d.size.0 >= 2 * PANE_MIN);
        // The new pane starts where the first was; send it to b.
        assert_eq!(d.pane(1).dir(), a);
        d.pane(1).go(b.clone(), true);
        d.left.reload();
        d.pane(0).select_only(0);
        d.key(press(KEY_F6, 0));
        for _ in 0..100 {
            if d.ready() && b.join("note.txt").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(std::fs::read_to_string(b.join("note.txt")).unwrap(), "hello");
        assert!(a.join("note.txt").exists(), "copy, not move");
        // F3 again goes back to one pane.
        d.key(press(KEY_F3, 0));
        assert!(!d.split());
        let _ = std::fs::remove_dir_all(&base);
    }
}
