//! Keyboard, pointer and touch input.

use super::*;

impl State {
    pub(super) fn pointer_moved(&mut self) {
        let (x, y) = self.pointer;
        self.dirty = true;
        if self.menu {
            self.menu_hover();
        }
        if self.dragging() {
            return self.drag_motion();
        }
        if self.sliding {
            self.slide();
            return;
        }
        if let Some((surface, dx, dy)) = &self.drag {
            let (surface, mut dx, dy) = (surface.clone(), *dx, *dy);
            if let Some((tx, ty)) = self.tear {
                if (x - tx).abs() <= touch::SLOP && (y - ty).abs() <= touch::SLOP {
                    return;
                }
                // Moved for real: now the maximized window gets its old size back.
                self.tear = None;
                if let Some(i) = self.windows.iter().position(|w| w.surface == surface) {
                    if let Some((_, _, width, height)) = self.windows[i].restore.take() {
                        dx = width / 2;
                        self.drag = Some((surface.clone(), dx, dy));
                        self.ask_size(i, width, height);
                    }
                }
            }
            let (limit, min_y) = (self.floor(), self.min_y());
            self.snap = match (x, y) {
                (x, _) if x <= 2 => Some(0),
                (x, _) if x >= self.screen.0 - 3 => Some(2),
                (_, y) if y <= 2 => Some(1),
                _ => None,
            };
            let screen_w = self.screen.0;
            if let Some(w) = self.windows.iter_mut().find(|w| w.surface == surface) {
                // Some of the title bar always stays on the screen, to take it back by.
                let width = Self::size_of(&w.surface).0.max(MIN_W);
                (w.x, w.y) = ((x - dx).clamp(80 - width, screen_w - 80), (y - dy).clamp(min_y, limit.max(min_y)));
            }
            return;
        }
        if let Some(r) = self.resize.clone() {
            if self.windows.iter().any(|w| w.surface == r.surface) {
                let (dx, dy) = (x - r.from.0, y - r.from.1);
                let size = touch::resized(r.edges, r.start, dx, dy, (MIN_W, MIN_H), self.floor(), self.min_y());
                if size != r.asked {
                    self.resize = Some(Resize { asked: size, ..r });
                    self.send_resize(false);
                }
            }
            return;
        }
        let target = if self.held {
            self.inside.clone()
        } else if self.menu || self.on_shell(x, y) || self.osk_covers(x, y) {
            None
        } else {
            self.hit(x, y).map(|h| h.0)
        };
        let origin = |s: &wl_surface::WlSurface| self.surface_origin(s);
        let time = self.time();
        let entered = target != self.inside;
        let at = target.as_ref().and_then(origin).map(|(wx, wy)| ((x - wx) as f64, (y - wy) as f64));
        if entered {
            let serial = self.serial.wrapping_add(1);
            self.serial = serial;
            if let Some(old) = self.inside.take().filter(|s| s.is_alive()) {
                for p in self.pointers.iter().filter(|p| p.id().same_client_as(&old.id())) {
                    p.leave(serial, &old);
                    frame(p);
                }
            }
            self.inside = target.clone();
            self.pointer_left();
        }
        if let (Some(s), Some((sx, sy))) = (&target, at) {
            for p in self.pointers.iter().filter(|p| p.id().same_client_as(&s.id())) {
                if entered {
                    p.enter(self.serial, s, sx, sy);
                } else {
                    p.motion(time, sx, sy);
                }
                frame(p);
            }
        }
    }

    pub(super) fn button(&mut self, code: u32, down: bool) {
        let (x, y) = self.pointer;
        self.dirty = true;
        if code == 0x110 {
            self.left_down = down;
        }
        if down {
            self.tip_dismiss();
        }
        // The indicator of a remote viewer takes the click that disconnects it.
        if code == 0x110 && self.remote_banner_click(x, y, down) {
            return;
        }
        // During drag and drop the release drops; behind the lock the drag is given up.
        if self.dragging() {
            if !self.greeting() {
                if !down {
                    self.drop_drag();
                }
                return;
            }
            self.end_drag();
        }
        if self.greeting() {
            if down && code == 0x110 {
                let choice = self.greeter.click(self.osk_free(), x, y);
                self.choose(choice);
            }
            return;
        }
        if let Some(start) = self.selecting {
            if down && code == 0x110 {
                self.selecting = Some(Some((x, y)));
            } else if let (false, Some((sx, sy))) = (down, start) {
                self.selecting = None;
                self.shot = Some(ui::Rect { x: x.min(sx), y: y.min(sy), w: (x - sx).abs(), h: (y - sy).abs() });
            }
            return;
        }
        if down && code == 0x110 && (self.cast_click(x, y) || self.portal_click(x, y) || self.update_click(x, y)) {
            return;
        }
        if !down {
            if self.sliding {
                self.slide_end();
                return;
            }
            if let (Some((surface, ..)), Some(side)) = (self.drag.take(), self.snap.take()) {
                if let Some(i) = self.windows.iter().position(|w| w.surface == surface) {
                    self.snap_window(i, side);
                }
            }
            self.drag = None;
            self.tear = None;
            // The last size wanted is sent, even if it is not a frame since the one before.
            self.send_resize(true);
            if let Some(r) = self.resize.take() {
                self.settle = Some((r, Instant::now()));
            }
            if self.held {
                self.held = false;
                self.send_button(code, false);
            }
            return;
        }
        // A popup takes the click inside it; any click outside closes it, and a click on
        // the panel button that opened it does nothing more.
        let mut closed = None;
        if let Some(p) = self.popup.take() {
            if self.popup_rect(p).has(x, y) {
                if code == 0x110 {
                    self.popup_click(p, x, y);
                } else {
                    self.popup = Some(p);
                }
                return;
            }
            closed = Some(std::mem::discriminant(&p));
        }
        if self.ext.quick.overview {
            self.overview_click(x, y);
            return;
        }
        // A window's button: the right one opens its menu, the middle one closes it.
        if code != 0x110 && !self.menu {
            if let Some(i) = self.window_button_at(x, y) {
                match code {
                    0x111 => self.open_task_menu(i, x),
                    0x112 => self.windows[i].toplevel.close(),
                    _ => {}
                }
                return;
            }
            // A shortcut's right button: move or remove it.
            let k = (x - BUTTON_W - 8).div_euclid(QUICK_W);
            if code == 0x111 && !self.is_modern() && self.on_bar(y) && x < self.tasks_left() && k >= 0 && (k as usize) < self.pins.list.len() && self.fullscreen().is_none() {
                self.open_pin_menu(pins::Target::Panel(k as usize), x, self.bar_top());
                return;
            }
            // The speaker's right button: quick settings.
            let w = self.screen.0;
            if code == 0x111 && self.on_bar(y) && x >= w - self.link_w() - SOUND_W - 6 && x < w - self.link_w() - 6 && self.fullscreen().is_none() {
                self.open_quick();
                return;
            }
        }
        // An application's own menus (xdg popups) close on a click outside them.
        if self.client_popup_click() {
            return;
        }
        if self.menu {
            if self.on_menu(x, y) {
                return if code == 0x111 { self.menu_context(x, y) } else { self.menu_click(x, y) };
            }
            self.menu = false;
            if x < self.start_w() && self.on_bar(y) {
                return;
            }
        }
        if self.dock_visible() && self.dock().0.has(x, y) {
            if code == 0x110 {
                self.dock_click(x);
            }
            return;
        }
        if self.on_bar(y) {
            // The strip in the corner shows the desktop.
            if !self.is_modern() && x >= self.screen.0 - CORNER {
                self.show_desktop();
                self.dirty = true;
            } else if x < self.start_w() {
                self.open_menu();
            } else {
                let w = self.screen.0;
                let opened = |p: Popup| closed == Some(std::mem::discriminant(&p));
                if x >= self.clock_x() && x < self.clock_x() + CLOCK_W {
                    let (year, month, _) = panel::today();
                    let p = Popup::Calendar(year, month);
                    self.popup = (!opened(p)).then_some(p);
                    return;
                }
                if x >= self.bell_x() && x < self.clock_x() {
                    if !opened(Popup::Notes) {
                        self.open_notes();
                    }
                    return;
                }
                if x >= w - self.link_w() - 6 {
                    if !opened(Popup::Network) {
                        self.open_network();
                    }
                    return;
                }
                if x >= w - self.link_w() - SOUND_W - 6 {
                    let p = Popup::Volume(0, false);
                    if !opened(p) {
                        let (level, muted) = panel::volume().unwrap_or((0, false));
                        self.popup = Some(Popup::Volume(level, muted));
                    }
                    return;
                }
                if self.switcher_click(x) {
                    return;
                }
                if self.bluetooth.is_some() && x >= w - self.right_w() - 6 && x < w - self.right_w() + panel::BT_W {
                    self.launch(&["settings", "Bluetooth"]);
                    return;
                }
                if self.battery.is_some() && x >= w - self.right_w() - 6 {
                    self.launch(&["settings", "Power"]);
                    return;
                }
                if self.is_modern() {
                    return;
                }
                if x < self.tasks_left() {
                    let k = (x - BUTTON_W - 8) / QUICK_W;
                    if let Some(args) = self.pins.list.get(k as usize).cloned() {
                        self.launch(&args.iter().map(String::as_str).collect::<Vec<_>>());
                    }
                    return;
                }
                let at = (x - self.tasks_left()) / self.task_width().max(1);
                if let Some(&i) = self.tasks().get(at as usize) {
                    self.task_click(i);
                }
            }
            return;
        }
        self.settle = None;
        if let Some((i, edges)) = self.edge_hit(x, y) {
            self.raise(i);
            let w = &self.windows[self.windows.len() - 1];
            let (ww, wh) = Self::size_of(&w.surface);
            self.resize = Some(Resize { surface: w.surface.clone(), edges, from: (x, y), start: (w.x, w.y, ww, wh), asked: (ww, wh), sent: (ww, wh), sent_at: Instant::now() });
            return;
        }
        let Some((i, title)) = self.window_at(x, y) else {
            if code == 0x111 {
                self.popup = Some(Popup::Desktop(x, y));
                return;
            }
            // A double click on a desktop icon starts it.
            if let Some(k) = self.icon_at(x, y) {
                if self.clicked_icon.is_some_and(|(j, t)| j == k && t.elapsed().as_millis() < 600) {
                    self.clicked_icon = None;
                    let open = self.desktop_items().swap_remove(k).open;
                    self.launch(&open.iter().map(String::as_str).collect::<Vec<_>>());
                } else {
                    self.clicked_icon = Some((k, Instant::now()));
                }
            }
            return;
        };
        if title && code == 0x112 {
            // Middle-click on titlebar lowers the window.
            let win = self.windows.remove(i);
            self.windows.insert(0, win);
            self.dirty = true;
            return;
        }
        // Alt+Right-Drag resizes the window from anywhere inside it.
        if code == 0x111 && self.mods & 8 != 0 && self.mods & 68 == 0 {
            self.raise(i);
            let top = self.windows.len() - 1;
            let w = &self.windows[top];
            let (ww, wh) = Self::size_of(&w.surface);
            let edges = (if x < w.x + ww / 2 { 4 } else { 8 }) | (if y < w.y + wh / 2 { 1 } else { 2 });
            self.resize = Some(Resize { surface: w.surface.clone(), edges, from: (x, y), start: (w.x, w.y, ww, wh), asked: (ww, wh), sent: (ww, wh), sent_at: Instant::now() });
            return;
        }
        self.raise(i);
        let top = self.windows.len() - 1;
        if title && code == 0x111 {
            // Right-click on titlebar opens the window menu.
            self.open_task_menu(top, x);
            return;
        }
        let (ww, _) = Self::size_of(&self.windows[top].surface);
        let w = &self.windows[top];
        if title {
            // Close, maximize and minimize, from the right.
            match (w.x + ww - 1 - x) / TITLE_H {
                0 => w.toplevel.close(),
                1 if !w.fixed => self.toggle_maximized(top),
                1 => self.minimize(top),
                2 if !w.fixed => self.minimize(top),
                _ => {
                    let double = self.last_title.is_some_and(|t| t.elapsed().as_millis() < 500);
                    self.last_title = (!double).then(Instant::now);
                    if double {
                        self.toggle_maximized(top);
                    } else {
                        let w = &mut self.windows[top];
                        let mut grab = (x - w.x, y - w.y);
                        if self.touch && w.restore.is_some() {
                            // A finger waits to see whether this is a drag at all.
                            self.drag = Some((w.surface.clone(), grab.0, grab.1));
                            self.tear = Some((x, y));
                        } else if let Some((_, _, width, height)) = w.restore.take() {
                            // Dragging a maximized window gives it its old size back.
                            grab.0 = width / 2;
                            self.drag = Some((w.surface.clone(), grab.0, grab.1));
                            self.ask_size(top, width, height);
                        } else {
                            self.drag = Some((w.surface.clone(), grab.0, grab.1));
                        }
                    }
                }
            }
            return;
        }
        self.pointer_moved();
        self.held = true;
        self.send_button(code, true);
    }

    pub(super) fn send_button(&mut self, code: u32, down: bool) {
        let (serial, time) = (self.serial(), self.time());
        let Some(s) = self.inside.as_ref().filter(|s| s.is_alive()) else { return };
        let state = if down { wl_pointer::ButtonState::Pressed } else { wl_pointer::ButtonState::Released };
        for p in self.pointers.iter().filter(|p| p.id().same_client_as(&s.id())) {
            p.button(serial, time, code, state);
            frame(p);
        }
    }

    pub(super) fn key(&mut self, code: u32, down: bool) {
        // Modifier bits as in the keymap: Shift 1, Lock 2, Control 4, Mod1 (Alt) 8, Mod4 (Super) 64.
        let bit = match code {
            42 | 54 => 1,
            29 | 97 => 4,
            56 | 100 => 8,
            125 | 126 => 64,
            _ => 0,
        };
        let before = (self.mods, self.locked);
        // The power button. At the login screen or the lock it only puts the machine to
        // sleep; on the desktop it asks, and pressed again it switches off.
        if code == 116 {
            if !down {
                return;
            }
            if self.greeting() || self.screen_locked {
                self.suspend();
            } else if self.popup == Some(Popup::Power) {
                self.popup = None;
                self.choose(Choice::ShutDown);
            } else {
                (self.menu, self.popup, self.dirty) = (false, Some(Popup::Power), true);
            }
            return;
        }
        // The brightness keys work everywhere, the login screen too: one may need to see it.
        if down && (code == 224 || code == 225) {
            self.brightness_key(code == 225);
            return;
        }
        if self.greeting() {
            if code == 42 || code == 54 {
                self.mods = if down { self.mods | 1 } else { self.mods & !1 };
            } else if code == 58 && down {
                self.locked ^= 2;
            } else if code == 69 && down {
                self.locked ^= 16;
            } else if down {
                // Leaving for the console is for the login screen only, never past a lock.
                if code == 14 && self.mods & 12 == 12 && !self.screen_locked {
                    self.quit = true;
                    return;
                }
                let choice = self.greeter.key(&bytes_for(code, self.mods, self.locked, false));
                self.choose(choice);
                self.mods &= 1;
            }
            return;
        }
        if down && bit == 0 {
            self.refresh_selection();
        }
        if down {
            self.mods |= bit;
            if code == 58 {
                self.locked ^= 2;
                self.show_osd(Osd::Caps(self.locked & 2 != 0));
            }
            if code == 69 {
                self.locked ^= 16;
                self.show_osd(Osd::Num(self.locked & 16 != 0));
            }
        } else {
            self.mods &= !bit;
        }
        if down {
            // Ctrl+Alt+Backspace leaves the desktop; Super opens the menu.
            if code == 14 && self.mods & 12 == 12 {
                self.quit = true;
                return;
            }
            // The user's own shortcuts come first, so that they can take over a usual one.
            if let Some(action) = crate::shortcuts::find(&self.ext.shortcuts, self.mods, code).map(|s| s.action.clone()) {
                (self.menu, self.popup, self.dirty) = (false, None, true);
                if crate::session::APPS.contains(&action.as_str()) {
                    self.launch(&[&action]);
                } else {
                    self.launch(&["term", &action]);
                }
                return;
            }
            // Alt+Space (code 57): open the window menu for the top/focused window.
            if code == 57 && self.mods & 8 != 0 && self.mods & 68 == 0 {
                if let Some(top) = self.windows.len().checked_sub(1) {
                    let x = self.windows[top].x + 24;
                    self.open_task_menu(top, x);
                    return;
                }
            }
            // Alt+F2 (code 60): open the search/Run dialog.
            if code == 60 && self.mods & 8 != 0 && self.mods & 68 == 0 {
                self.toggle_search(false);
                return;
            }
            // The usual shortcuts: a terminal, the files, the task manager.
            let app = match code {
                20 if self.mods & 12 == 12 => Some("term"),
                18 if self.mods & 64 != 0 => Some("files"),
                1 if self.mods & 5 == 5 => Some("tasks"),
                _ => None,
            };
            if let Some(app) = app {
                // Super alone opened the menu as it went down.
                (self.menu, self.popup, self.dirty) = (false, None, true);
                self.launch(&[app]);
                return;
            }
            // Ctrl+Alt+Shift+R: record the screen, or stop.
            if code == 19 && self.mods & 13 == 13 {
                self.toggle_recording();
                return;
            }
            // Super+Space or Alt+Space: find a program; Super+.: a symbol.
            if code == 57 && self.mods & 72 != 0 {
                self.toggle_search(false);
                return;
            }
            if code == 52 && self.mods & 64 != 0 {
                self.toggle_search(true);
                return;
            }
            if self.popup == Some(Popup::Search) {
                let typed = String::from_utf8_lossy(&bytes_for(code, self.mods, self.locked, false)).into_owned();
                if self.search_key(code, &typed) {
                    return;
                }
            }
            // Super+Tab: all windows at once. Super+A: quick settings.
            if code == 15 && self.mods & 64 != 0 {
                self.toggle_overview();
                return;
            }
            if code == 30 && self.mods & 64 != 0 {
                self.menu = false;
                self.open_quick();
                return;
            }
            if code == 1 && self.close_overview() {
                self.dirty = true;
                return;
            }
            // Workspaces, window placing, and the clipboard history.
            if self.desk_key(code) || self.tile_key(code) || self.clips_key(code) {
                return;
            }
            // Alt+Tab / Alt+~ (grave, code 41) choose among the windows of the workspace; Alt+F4 closes one.
            if (code == 15 || code == 41) && self.mods & 8 != 0 {
                self.alt_tab(self.mods & 1 != 0);
                return;
            }
            if code == 1 && self.ext.desks.switching.is_some() {
                (self.ext.desks.switching, self.dirty) = (None, true);
                return;
            }
            if code == 62 && self.mods & 8 != 0 {
                if let Some(w) = self.windows.iter().find(|w| self.focus.as_ref() == Some(&w.surface)) {
                    w.toplevel.close();
                }
                return;
            }
            // The microphone key, and the keys of the keyboard's own light.
            if code == keyleds::MICMUTE {
                self.mic_mute_key();
                return;
            }
            if matches!(code, keyleds::KBD_TOGGLE..=keyleds::KBD_UP) {
                self.backlight_key(code);
                return;
            }
            // The volume keys: mute, quieter, louder.
            if let 113..=115 = code {
                self.volume_key(code);
                return;
            }
            // Play, pause, next and so on (a keyboard's or earbuds') go to the media player
            // even when another window has the keyboard, but not away from a browser.
            if matches!(code, 163..=166 | 200 | 201) && self.media_key(code) {
                return;
            }
            // Super+L locks, PrintScreen saves the screen, with Shift a part of it.
            if code == 38 && self.mods & 64 != 0 {
                self.lock_screen();
                self.mods = 0;
                return;
            }
            // Super+Shift+S is the other way to Shift+PrintScreen.
            if code == 99 || (code == 31 && self.mods & 64 != 0 && self.mods & 1 != 0) {
                if self.mods & 1 != 0 {
                    self.selecting = Some(None);
                    self.notify("Drag over the part to save (Esc cancels)".into());
                } else {
                    self.shot = Some(ui::Rect { x: 0, y: 0, w: self.screen.0, h: self.screen.1 });
                    self.dirty = true;
                }
                return;
            }
            if code == 1 && self.selecting.is_some() {
                (self.selecting, self.dirty) = (None, true);
                return;
            }
            if code == 125 {
                if self.menu {
                    self.menu = false;
                } else {
                    self.open_menu();
                }
                self.popup = None;
                self.dirty = true;
                return;
            }
            if code == 1 && self.popup.is_some() {
                (self.popup, self.dirty) = (None, true);
                return;
            }
            if code == 1 && self.menu {
                self.menu = false;
                self.dirty = true;
                return;
            }
            // Keys go to the open menu: arrows, Enter, and typing to find an entry.
            if self.menu && self.mods & 8 == 0 {
                let typed = String::from_utf8_lossy(&bytes_for(code, self.mods, self.locked, false)).into_owned();
                self.menu_key(code, &typed, self.mods & 4 != 0);
                self.dirty = true;
                return;
            }
        }
        // Letting Alt go ends Alt+Tab. When the keyboard moves, the new window is told what
        // is held as it gets it.
        if !down && bit == 8 && self.mods & 8 == 0 && self.switch_done() {
            return;
        }
        // An input method that has the field takes the key first (it passes on what it does not use).
        if self.ime_key(code, down, before != (self.mods, self.locked)) {
            return;
        }
        let (serial, time) = (self.serial(), self.time());
        let Some(s) = self.focus.as_ref().filter(|s| s.is_alive()) else { return };
        let state = if down { wl_keyboard::KeyState::Pressed } else { wl_keyboard::KeyState::Released };
        for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&s.id())) {
            if before != (self.mods, self.locked) {
                k.modifiers(serial, self.mods, 0, self.locked, 0);
            }
            k.key(serial, time, code, state);
        }
    }

    pub(super) fn input(&mut self, event: Event) {
        let (w, h) = self.screen;
        match event {
            Event::Move { dx, dy } => {
                let (alone, dirty) = (self.pointer_alone(), self.dirty);
                self.touch = false;
                self.pointer = ((self.pointer.0 + dx).clamp(0, w - 1), (self.pointer.1 + dy).clamp(0, h - 1));
                self.moved(alone, dirty);
            }
            Event::Place { x, y, touch } => {
                let (alone, dirty) = (self.pointer_alone(), self.dirty);
                self.touch = touch;
                if let Some(x) = x {
                    self.pointer.0 = (x * (w - 1) as f64) as i32;
                }
                if let Some(y) = y {
                    self.pointer.1 = (y * (h - 1) as f64) as i32;
                }
                if self.finger_on.is_some() && self.drag.is_none() && self.resize.is_none() {
                    self.touch_motion();
                    return;
                }
                // The program asked for its window to be dragged or sized: the finger is
                // the compositor's from here on.
                self.touch_cancel();
                if self.press.is_some() {
                    self.finger_moved();
                } else {
                    self.moved(alone, dirty);
                }
            }
            Event::Finger { slot, phase, x, y } => self.finger_event(slot, phase, x, y),
            Event::Button { code, down, touch } => {
                self.touch = touch;
                // The on-screen keyboard first: a finger on it is no gesture for a window.
                if self.osk_button(code, down) {
                    return;
                }
                if touch && code == 0x110 {
                    self.finger(down);
                } else {
                    self.button(code, down);
                }
            }
            // Clients repeat held keys themselves.
            Event::Key { code, down, repeat } => {
                if !repeat {
                    self.key(code, down);
                }
            }
            Event::Lid { closed } => self.lid_closed = closed,
            // Three fingers across the touchpad: a swipe to the left brings the next workspace, as the content moves with the fingers.
            Event::Swipe(way) => {
                let to = workspace::step(self.ext.desks.current, -way);
                if to != self.ext.desks.current {
                    self.switch_desk(to, None);
                }
            }
            Event::Wheel(steps) => {
                self.touch = false;
                self.wheel(steps * 120, 0);
            }
            Event::Scroll { down, right } => {
                self.touch = false;
                self.wheel(down, right);
            }
        }
    }

    /// The wheel moved, in 120ths of a notch.
    pub(super) fn wheel(&mut self, down: i32, right: i32) {
        // The desktop's own lists move by whole notches; fine wheels add up to them.
        let steps = notches(&mut self.wheel_rest, down);
        // Over the speaker or an open popup, the wheel belongs to the panel.
        if steps != 0 && (self.grid_wheel(steps) || self.panel_wheel(steps)) {
            self.dirty = true;
            return;
        }
        let (x, y) = self.pointer;
        if self.menu || self.popup.is_some() || self.on_shell(x, y) {
            return;
        }
        let time = self.time();
        if let Some(s) = self.inside.as_ref().filter(|s| s.is_alive()) {
            for p in self.pointers.iter().filter(|p| p.id().same_client_as(&s.id())) {
                for (axis, v120) in [(wl_pointer::Axis::VerticalScroll, down), (wl_pointer::Axis::HorizontalScroll, right)] {
                    if v120 == 0 {
                        continue;
                    }
                    if p.version() >= 8 {
                        p.axis_value120(axis, v120);
                    }
                    p.axis(time, axis, v120 as f64 * 15.0 / 120.0);
                }
                frame(p);
            }
        }
    }

    /// A finger touched or left the screen. On a title bar, an edge, the panel or a menu
    /// it acts at once, as a mouse button; on a window's contents or the desktop it waits
    /// to become a tap, a scroll, a drag or a long press.
    pub(super) fn finger(&mut self, down: bool) {
        let (x, y) = self.pointer;
        if !down {
            if self.touch_up() {
                return;
            }
            let Some(p) = self.press.take() else { return self.button(0x110, false) };
            match p.gesture {
                touch::Gesture::Pending => {
                    self.click_at(p.at, 0x110);
                    self.osk_tapped(p.at);
                }
                touch::Gesture::Drag => self.button(0x110, false),
                touch::Gesture::Scroll | touch::Gesture::Long => {}
            }
            return;
        }
        let waits = !self.greeting()
            && self.selecting.is_none()
            && !self.menu
            && self.popup.is_none()
            && !self.on_shell(x, y)
            && self.edge_hit(x, y).is_none()
            && self.window_at(x, y).is_none_or(|(_, title)| !title);
        if !waits {
            return self.button(0x110, true);
        }
        // A program that takes touches gets the finger itself, so that it can draw with
        // it; the gestures below are for those that only know a mouse.
        if self.touch_down() {
            return;
        }
        // Tell the window where the finger is, so that a scroll goes to it.
        self.pointer_moved();
        self.press = Some(touch::Press::new((x, y)));
    }

    /// Give the finger to the window under it, if its program listens for touches.
    fn touch_down(&mut self) -> bool {
        let (x, y) = self.pointer;
        let Some((surface, ox, oy)) = self.hit(x, y) else { return false };
        if !self.touches.iter().any(|t| t.id().same_client_as(&surface.id())) {
            return false;
        }
        // A tap outside a program's open menu only closes it.
        if self.client_popup_click() {
            return true;
        }
        if let Some((i, _)) = self.window_at(x, y) {
            self.raise(i);
        }
        self.tip_dismiss();
        self.serial = self.serial.wrapping_add(1);
        let (serial, time) = (self.serial, self.time());
        for t in self.touches.iter().filter(|t| t.id().same_client_as(&surface.id())) {
            t.down(serial, time, &surface, 0, (x - ox) as f64, (y - oy) as f64);
            t.frame();
        }
        (self.finger_on, self.left_down, self.dirty) = (Some((surface, ox, oy)), true, true);
        true
    }

    fn touch_motion(&mut self) {
        let (x, y) = self.pointer;
        let time = self.time();
        self.dirty = true;
        let Some((surface, ox, oy)) = self.finger_on.as_ref().filter(|f| f.0.is_alive()) else { return };
        for t in self.touches.iter().filter(|t| t.id().same_client_as(&surface.id())) {
            t.motion(time, 0, (x - ox) as f64, (y - oy) as f64);
            t.frame();
        }
    }

    /// A finger beside the first, for the program that has the first: it is a touch point of
    /// its own (numbered from 1; the first is 0).
    fn finger_event(&mut self, slot: u32, phase: crate::input::Phase, x: f64, y: f64) {
        use crate::input::Phase;
        let Some((surface, ox, oy)) = self.finger_on.clone().filter(|f| f.0.is_alive()) else { return };
        let (w, h) = self.screen;
        let (px, py) = ((x * (w - 1) as f64) as i32 - ox, (y * (h - 1) as f64) as i32 - oy);
        let (id, time) = (slot as i32 + 1, self.time());
        match phase {
            Phase::Down => {
                if self.extra_fingers.contains(&slot) {
                    return;
                }
                self.extra_fingers.push(slot);
            }
            Phase::Move | Phase::Up => {
                if !self.extra_fingers.contains(&slot) {
                    return;
                }
                if phase == Phase::Up {
                    self.extra_fingers.retain(|s| *s != slot);
                }
            }
        }
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        for t in self.touches.iter().filter(|t| t.id().same_client_as(&surface.id())) {
            match phase {
                Phase::Down => t.down(serial, time, &surface, id, px as f64, py as f64),
                Phase::Move => t.motion(time, id, px as f64, py as f64),
                Phase::Up => t.up(serial, time, id),
            }
            t.frame();
        }
        self.dirty = true;
    }

    fn touch_up(&mut self) -> bool {
        let Some((surface, ..)) = self.finger_on.take() else { return false };
        let extra = std::mem::take(&mut self.extra_fingers);
        if surface.is_alive() && !extra.is_empty() {
            self.serial = self.serial.wrapping_add(1);
            let (serial, time) = (self.serial, self.time());
            for t in self.touches.iter().filter(|t| t.id().same_client_as(&surface.id())) {
                for slot in &extra {
                    t.up(serial, time, *slot as i32 + 1);
                }
            }
        }
        (self.left_down, self.dirty) = (false, true);
        if surface.is_alive() {
            self.serial = self.serial.wrapping_add(1);
            let (serial, time) = (self.serial, self.time());
            for t in self.touches.iter().filter(|t| t.id().same_client_as(&surface.id())) {
                t.up(serial, time, 0);
                t.frame();
            }
            self.osk_tapped(self.pointer);
        }
        true
    }

    fn touch_cancel(&mut self) {
        self.extra_fingers.clear();
        let Some((surface, ..)) = self.finger_on.take() else { return };
        if surface.is_alive() {
            for t in self.touches.iter().filter(|t| t.id().same_client_as(&surface.id())) {
                t.cancel();
            }
        }
    }

    /// A press and a release of a button at a place, as a finger's tap or long press.
    pub(super) fn click_at(&mut self, at: (i32, i32), code: u32) {
        self.pointer = at;
        self.pointer_moved();
        self.button(code, true);
        self.button(code, false);
    }

    /// The finger moved while it was not yet known what it means, or while it scrolls.
    pub(super) fn finger_moved(&mut self) {
        let (x, y) = self.pointer;
        let Some(p) = self.press.as_mut() else { return };
        if p.gesture == touch::Gesture::Pending {
            p.gesture = touch::classify(x - p.at.0, y - p.at.1, p.when.elapsed().as_millis());
            match p.gesture {
                touch::Gesture::Drag => {
                    // A drag sideways is a mouse drag: press where the finger went down.
                    let at = p.at;
                    self.pointer = at;
                    self.pointer_moved();
                    self.button(0x110, true);
                    self.pointer = (x, y);
                }
                touch::Gesture::Long => {
                    let at = p.at;
                    self.click_at(at, 0x111);
                    return;
                }
                _ => {}
            }
        }
        let Some(p) = self.press.as_mut() else { return };
        match p.gesture {
            touch::Gesture::Scroll => {
                p.travel += y - p.last;
                p.last = y;
                let (steps, rest) = touch::wheel_steps(p.travel);
                p.travel = rest;
                // The pointer stays with the window being scrolled, as the finger does.
                self.dirty = true;
                if steps != 0 {
                    self.wheel(steps * 120, 0);
                }
            }
            touch::Gesture::Drag => self.pointer_moved(),
            _ => self.dirty = true,
        }
    }
}
