//! Windows: focus, size, snapping and the task bar.

use super::*;

impl State {
    pub(super) fn focus_on(&mut self, surface: Option<wl_surface::WlSurface>) {
        if self.focus == surface {
            return;
        }
        let serial = self.serial();
        if let Some(old) = self.focus.take().filter(|s| s.is_alive()) {
            for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&old.id())) {
                k.leave(serial, &old);
            }
        }
        if let Some(new) = &surface {
            for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&new.id())) {
                k.enter(serial, new, Vec::new());
                k.modifiers(serial, self.mods, 0, self.locked, 0);
            }
        }
        self.focus = surface;
        self.dirty = true;
        self.offer_selection();
        self.offer_primary();
        self.osk_focus();
    }

    pub(super) fn raise(&mut self, i: usize) {
        let w = self.windows.remove(i);
        let s = w.surface.clone();
        self.windows.push(w);
        self.focus_on(Some(s));
        self.dirty = true;
    }

    /// The topmost window at a point and whether the point is on its title bar.
    pub(super) fn window_at(&self, x: i32, y: i32) -> Option<(usize, bool)> {
        // A window filling the screen is under every point of it.
        if let Some(i) = self.fullscreen() {
            return Some((i, false));
        }
        self.windows.iter().enumerate().rev().find_map(|(i, w)| {
            let (ww, wh) = Self::size_of(&w.surface);
            (!w.minimized && w.desk == self.ext.desks.current && ww > 0 && x >= w.x && x < w.x + ww && y >= w.y - TITLE_H && y < w.y + wh).then_some((i, y < w.y))
        })
    }

    /// The window whose edges a point takes hold of, and which edges. Windows above hide
    /// the ones below; fixed and maximized windows have no edges.
    pub(super) fn edge_hit(&self, x: i32, y: i32) -> Option<(usize, u8)> {
        if self.greeting() || self.menu || self.selecting.is_some() || self.popup.is_some() || !self.ext.popups.is_empty() || self.on_shell(x, y) || self.fullscreen().is_some() || self.ext.quick.overview {
            return None;
        }
        let band = if self.touch { touch::TOUCH_BAND } else { touch::BAND };
        for (i, w) in self.windows.iter().enumerate().rev() {
            let (ww, wh) = Self::size_of(&w.surface);
            if w.minimized || w.desk != self.ext.desks.current || ww <= 0 {
                continue;
            }
            let frame = touch::Frame { x: w.x, y: w.y - TITLE_H, w: ww, h: wh + TITLE_H, title: TITLE_H };
            let edges = touch::edge_at(x, y, frame, band);
            if edges != 0 && !w.fixed && w.restore.is_none() {
                return Some((i, edges));
            }
            if frame.has(x, y) {
                return None;
            }
        }
        None
    }

    /// Keep the edges opposite to the ones being dragged where they were, whatever size
    /// the application has taken so far.
    pub(super) fn follow_resize(&mut self) {
        if self.settle.as_ref().is_some_and(|(_, t)| t.elapsed().as_millis() > 1000) {
            self.settle = None;
        }
        let Some(r) = self.resize.as_ref().or(self.settle.as_ref().map(|s| &s.0)) else { return };
        if r.edges & (touch::LEFT | touch::TOP) == 0 {
            return;
        }
        let (edges, start) = (r.edges, r.start);
        if let Some(w) = self.windows.iter_mut().find(|w| w.surface == r.surface) {
            let (ww, wh) = Self::size_of(&w.surface);
            let place = touch::anchored(edges, start, (ww, wh));
            if ww > 0 && (w.x, w.y) != place {
                (w.x, w.y) = place;
                self.dirty = true;
            }
        }
    }

    /// Ask the window being resized for the size wanted now, when it is a frame since the last
    /// time (or `now`: the last size, at the end). Chrome and the like redraw everything for
    /// each size they are given, so dozens a second would only keep the processor busy.
    pub(super) fn send_resize(&mut self, now: bool) {
        let Some(r) = self.resize.as_mut() else { return };
        if r.asked == r.sent || !(now || r.sent_at.elapsed() >= super::FRAME) {
            return;
        }
        (r.sent, r.sent_at) = (r.asked, Instant::now());
        let (surface, (w, h)) = (r.surface.clone(), r.asked);
        if let Some(i) = self.windows.iter().position(|win| win.surface == surface) {
            self.ask_size(i, w, h);
        }
    }

    /// How long until a size that is waiting is due, for the main loop's sleep.
    pub(super) fn resize_wait(&self) -> Option<i32> {
        let r = self.resize.as_ref().filter(|r| r.asked != r.sent)?;
        Some(super::FRAME.saturating_sub(r.sent_at.elapsed()).as_millis() as i32 + 1)
    }

    pub(super) fn ask_size(&mut self, i: usize, w: i32, h: i32) {
        let serial = self.serial();
        let win = &self.windows[i];
        win.toplevel.configure(w, h, self.states_of(i));
        win.xdg.configure(serial);
    }

    /// What xdg_shell calls the states of a toplevel: 2 fills the screen, 4 is the active window.
    pub(super) fn states_of(&self, i: usize) -> Vec<u8> {
        let w = &self.windows[i];
        let mut states: Vec<u32> = Vec::new();
        if w.full.is_some() {
            states.push(2);
        }
        if self.activated.as_ref() == Some(&w.surface) {
            states.push(4);
        }
        states.into_iter().flat_map(u32::to_ne_bytes).collect()
    }

    /// Tell the window that gained the keyboard focus, and the one that lost it, so that GTK
    /// and the like draw the first as in use and the second as in the background (without
    /// this every dialog looks washed out).
    pub(super) fn sync_activation(&mut self) {
        let now = self.focused_window().filter(|&i| !self.windows[i].minimized).map(|i| self.windows[i].surface.clone());
        if now == self.activated {
            return;
        }
        let before = std::mem::replace(&mut self.activated, now.clone());
        for surface in [before, now].into_iter().flatten() {
            if let Some(i) = self.windows.iter().position(|w| w.surface == surface) {
                let (w, h) = Self::size_of(&self.windows[i].surface);
                self.ask_size(i, w, h);
            }
        }
    }

    /// The room for a window's content: the screen less the panel and the title bar.
    pub(super) fn room(&self) -> (i32, i32) {
        (self.screen.0, self.floor() - self.min_y())
    }

    /// What a window is given back after being maximized: never larger than the screen.
    pub(super) fn remembered(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let (w, h) = touch::fit((w, h), self.room()).unwrap_or((w, h));
        let (x, y) = touch::placed((x, y), (w, h), self.screen, self.min_y(), self.bottom_inset());
        (x, y, w, h)
    }

    /// A window that opens wider or taller than the screen is asked for a size that fits
    /// and put where its right edge shows. It can still be resized afterwards.
    pub(super) fn fit_new(&mut self, i: usize) {
        let size = Self::size_of(&self.windows[i].surface);
        let mut size = size;
        if let Some(fit) = touch::fit(size, self.room()) {
            if !self.windows[i].fixed {
                self.ask_size(i, fit.0, fit.1);
            }
            size = fit;
        }
        let (min_y, panel) = (self.min_y(), self.bottom_inset());
        let w = &mut self.windows[i];
        (w.x, w.y) = touch::placed((w.x, w.y), size, self.screen, min_y, panel);
    }

    pub(super) fn toggle_maximized(&mut self, i: usize) {
        if self.windows[i].fixed || self.windows[i].full.is_some() {
            return;
        }
        // A resize that just ended must not pull the window back afterwards.
        self.settle = None;
        let (ww, wh) = Self::size_of(&self.windows[i].surface);
        let screen = self.screen;
        let remembered = self.remembered(self.windows[i].x, self.windows[i].y, ww, wh);
        let (min_y, floor) = (self.min_y(), self.floor());
        let w = &mut self.windows[i];
        let (width, height) = match w.restore.take() {
            Some((x, y, width, height)) => {
                (w.x, w.y) = (x, y);
                (width, height)
            }
            None => {
                w.restore = Some(remembered);
                (w.x, w.y) = (0, min_y);
                (screen.0, floor - min_y)
            }
        };
        self.ask_size(i, width, height);
        self.dirty = true;
    }

    /// The part of the screen a window snapped to a side takes, title bar and all.
    pub(super) fn snap_area(&self, side: u8) -> ui::Rect {
        let (y, half) = (self.min_y() - TITLE_H, self.screen.0 / 2);
        let (x, w) = match side {
            0 => (0, half),
            2 => (half, half),
            _ => (0, self.screen.0),
        };
        ui::Rect { x, y, w, h: self.floor() - y }
    }

    /// Half of the screen at a side, or all of it at the top.
    pub(super) fn snap_window(&mut self, i: usize, side: u8) {
        if self.windows[i].fixed {
            return;
        }
        if side == 1 {
            self.toggle_maximized(i);
            return;
        }
        let (ww, wh) = Self::size_of(&self.windows[i].surface);
        let min_y = self.min_y();
        let (width, height) = (self.screen.0 / 2, self.floor() - min_y);
        let remembered = self.remembered(self.windows[i].x, self.windows[i].y, ww, wh);
        let w = &mut self.windows[i];
        w.restore.get_or_insert(remembered);
        (w.x, w.y) = (if side == 0 { 0 } else { width }, min_y);
        self.ask_size(i, width, height);
    }

    pub(super) fn minimize(&mut self, i: usize) {
        self.windows[i].minimized = true;
        if self.focus.as_ref() == Some(&self.windows[i].surface) {
            let current = self.ext.desks.current;
            let next = self.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
            self.focus_on(next);
        }
        self.dirty = true;
    }

    /// Windows in the order the task list shows them: as they were opened, those of the
    /// current workspace only.
    pub(super) fn tasks(&self) -> Vec<usize> {
        let desks: Vec<usize> = self.windows.iter().map(|w| w.desk).collect();
        let mut order = workspace::listed(&desks, self.ext.desks.current);
        order.sort_by_key(|&i| self.windows[i].toplevel.id().protocol_id());
        order
    }

    pub(super) fn task_width(&self) -> i32 {
        TASK_W.min((self.screen.0 - self.tasks_left() - self.right_w() - workspace::SWITCH_W - 10) / (self.tasks().len() as i32).max(1))
    }

    pub(super) fn tasks_left(&self) -> i32 {
        BUTTON_W + 8 + self.pins.list.len() as i32 * QUICK_W + 6
    }

    /// The active window's button puts it away; any other brings it up.
    pub(super) fn task_click(&mut self, i: usize) {
        if !self.windows[i].minimized && self.focus.as_ref() == Some(&self.windows[i].surface) {
            self.minimize(i);
        } else {
            self.activate(i);
        }
    }

    pub(super) fn activate(&mut self, i: usize) {
        // A window on another workspace is brought up there.
        if !self.on_current(i) {
            self.switch_desk(self.windows[i].desk, None);
        }
        self.windows[i].minimized = false;
        self.raise(i);
    }
}
