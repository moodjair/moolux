//! Alt+Tab, as a row of the open windows with the last used first, chosen when Alt is let
//! go; and the Super keys that place windows.
//!
//! The stacking order is the order of use: whatever gets the keyboard is raised.

use wayland_server::protocol::wl_surface;
use wayland_server::Resource;

use super::{State, MIN_H};
use crate::canvas::{glyph_w, Canvas};
use crate::ui;

/// The room of one window in the row, at most.
const CELL_W: i32 = 132;
const CELL_H: i32 = 96;

/// The switcher while Alt is held: the windows and the one chosen.
pub struct Switching {
    windows: Vec<wl_surface::WlSurface>,
    chosen: usize,
}

/// The windows of workspace `on`, the last used first. `desks` is per window, bottom of
/// the stack first.
pub fn by_use(desks: &[usize], on: usize) -> Vec<usize> {
    (0..desks.len()).rev().filter(|&i| desks[i] == on).collect()
}

/// The next of `len` from `at`, forwards or back, round the ends.
fn turn(at: usize, len: usize, back: bool) -> usize {
    (at + if back { len - 1 } else { 1 }) % len.max(1)
}

impl State {
    /// Alt+Tab (with Shift `back`): show the switcher, or move on in it. The first press
    /// chooses the window used before this one.
    pub(super) fn alt_tab(&mut self, back: bool) {
        match self.ext.desks.switching.take() {
            Some(mut s) => {
                s.chosen = turn(s.chosen, s.windows.len(), back);
                self.ext.desks.switching = Some(s);
            }
            None => {
                let desks: Vec<usize> = self.windows.iter().map(|w| w.desk).collect();
                let windows: Vec<_> = by_use(&desks, self.ext.desks.current).into_iter().map(|i| self.windows[i].surface.clone()).collect();
                if windows.is_empty() {
                    return;
                }
                // With nothing focused (all put away), the last used is the one wanted.
                let chosen = if self.focus.as_ref() == Some(&windows[0]) { turn(0, windows.len(), back) } else { 0 };
                (self.menu, self.popup) = (false, None);
                self.ext.desks.switching = Some(Switching { windows, chosen });
            }
        }
        self.dirty = true;
    }

    /// Alt was let go: bring up the chosen window. True when that moved the keyboard.
    pub(super) fn switch_done(&mut self) -> bool {
        let Some(s) = self.ext.desks.switching.take() else { return false };
        self.dirty = true;
        let chosen = &s.windows[s.chosen];
        let moved = self.focus.as_ref() != Some(chosen);
        if let Some(i) = self.windows.iter().position(|w| &w.surface == chosen) {
            self.activate(i);
        }
        moved
    }

    /// Super with an arrow or D; true when the key was one of them.
    pub(super) fn tile_key(&mut self, code: u32) -> bool {
        if self.mods & 64 == 0 || self.mods & 12 != 0 || ![32, 103, 105, 106, 108].contains(&code) {
            return false;
        }
        // Super alone opens the menu as it goes down; a shortcut with it does not.
        (self.menu, self.popup, self.dirty) = (false, None, true);
        if code == 32 {
            self.show_desktop();
            return true;
        }
        let Some(i) = self.focused_window() else { return true };
        match code {
            105 => self.snap_window(i, 0),
            106 => self.snap_window(i, 2),
            103 => self.maximize(i),
            // Down: back to its own size, and from there out of the way.
            _ if self.windows[i].restore.is_some() && !self.windows[i].fixed => self.toggle_maximized(i),
            _ => self.minimize(i),
        }
        true
    }

    /// The whole room for windows, also from a half of it.
    fn maximize(&mut self, i: usize) {
        if self.windows[i].fixed {
            return;
        }
        if self.windows[i].restore.is_none() {
            return self.toggle_maximized(i);
        }
        let (min_y, floor, width) = (self.min_y(), self.floor(), self.screen.0);
        (self.windows[i].x, self.windows[i].y) = (0, min_y);
        self.ask_size(i, width, (floor - min_y).max(MIN_H));
    }

    /// Put away every window of this workspace; again brings the same ones back.
    pub(super) fn show_desktop(&mut self) {
        let current = self.ext.desks.current;
        let shown: Vec<wl_surface::WlSurface> = self.windows.iter().filter(|w| w.desk == current && !w.minimized).map(|w| w.surface.clone()).collect();
        if shown.is_empty() {
            // Bottom of the stack first, so that they end up stacked as they were.
            for surface in std::mem::take(&mut self.ext.desks.put_away) {
                if let Some(i) = self.windows.iter().position(|w| w.surface == surface && w.desk == current) {
                    self.windows[i].minimized = false;
                    self.raise(i);
                }
            }
            return;
        }
        for w in self.windows.iter_mut().filter(|w| w.desk == current) {
            w.minimized = true;
        }
        self.ext.desks.put_away = shown;
        self.focus_on(None);
    }

    /// The row of windows in the middle of the screen.
    pub(super) fn draw_alt_tab(&self, c: &mut Canvas) {
        let Some(s) = &self.ext.desks.switching else { return };
        let n = s.windows.len() as i32;
        let cell = CELL_W.min((self.screen.0 - 40) / n).max(1);
        let (w, h) = (n * cell + 16, CELL_H + 16);
        let (x, y) = ((self.screen.0 - w) / 2, (self.screen.1 - h) / 2);
        c.shadow(x, y, w, h, 12);
        c.round(x - 1, y - 1, w + 2, h + 2, 11, ui::BORDER);
        c.round(x, y, w, h, 10, 0x2f2f2f);
        for (k, surface) in s.windows.iter().enumerate() {
            let Some(at) = self.windows.iter().position(|w| &w.surface == surface).filter(|&i| self.windows[i].surface.is_alive()) else { continue };
            let window = &self.windows[at];
            let left = x + 8 + k as i32 * cell;
            if k == s.chosen {
                c.round(left, y + 8, cell, CELL_H, 8, ui::ACCENT);
                c.round(left + 2, y + 10, cell - 4, CELL_H - 4, 7, 0x3d4a35);
            }
            let size = 44.min(cell - 6);
            ui::icon(c, self.icon_of(at), left + (cell - size) / 2, y + 22, size);
            let room = ((cell - 10) / glyph_w()).max(0) as usize;
            let title = ui::clip(&window.title, room);
            let tx = left + (cell - crate::canvas::text_width(&title)) / 2;
            c.text(tx, y + 8 + CELL_H - 24, &title, ui::TEXT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_used_come_first_and_turning_wraps() {
        // Bottom of the stack first; window 3 was used last.
        assert_eq!(by_use(&[1, 0, 0, 0], 0), [3, 2, 1]);
        assert!(by_use(&[1], 0).is_empty());
        assert_eq!((turn(0, 3, false), turn(2, 3, false), turn(0, 3, true)), (1, 0, 2));
        assert_eq!(turn(0, 1, false), 0);
    }
}
