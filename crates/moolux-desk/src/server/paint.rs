//! Drawing the screen.

use super::*;

impl State {
    pub(super) fn draw(&mut self, c: &mut Canvas) {
        ui::forget_spots();
        ui::set_pointer(self.pointer, self.left_down);
        let w = self.screen.0;
        let home = self.session.as_ref().map(|x| x.user.home.as_str());
        let chosen = crate::wallpaper::Choice::parse(&setting(home, "background=").unwrap_or_default());
        // A window over the whole desktop hides the picture, the icons and what is under
        // it: they are not drawn at all.
        let cover = if self.greeting() { None } else { self.cover() };
        if cover.is_none() {
            self.backdrop.draw(c, chosen, self.session.as_ref());
        }
        if self.greeting() {
            // The picture blurred and darkened under the login card: the wallpaper's own
            // logo sat right behind the clock and the card and stuck out around them.
            if cover.is_none() {
                self.backdrop.glass(c, ui::Rect { x: 0, y: 0, w, h: self.screen.1 }, 0, 0x0b0f0c, 120);
            }
            // With the on-screen keyboard up, the login screen fits into what is left above it.
            let free = self.osk_free().1;
            // Once per boot: when the login screen is first drawn (`dmesg`, see init's `mark`).
            static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed) {
                if let Ok(mut kmsg) = std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
                    use std::io::Write;
                    let _ = kmsg.write_all(b"<6>moolux: login screen drawn\n");
                }
            }
            self.greeter.draw(&mut Canvas { px: &mut c.px[..(w * free) as usize], w, h: free }, &self.clock, self.locked & 2 != 0);
            self.draw_osk(c);
            self.draw_osd(c);
        self.draw_notes(c);
            self.draw_remote(c);
            self.draw_software_pointer(c);
            return;
        }
        let items = if cover.is_none() { self.desktop_items() } else { Vec::new() };
        if cover.is_some() {
            // Behind the rounded corners of the window's title bar.
            c.fill(0, self.top_inset(), w, TITLE_H, ui::BORDER);
        }
        for (k, item) in items.iter().enumerate() {
            let (x, y) = self.icon_place(k);
            let (label, kind) = (item.label.as_str(), item.kind.as_str());
            if self.clicked_icon.is_some_and(|(j, _)| j == k) {
                c.round(x + 4, y, ICON_W - 8, ICON_H - 6, 6, 0x4a5a40);
            }
            ui::icon(c, kind, x + 22, y + 4, 40);
            let lx = x + (ICON_W - crate::canvas::text_width(label)) / 2;
            c.text(lx + 1, y + 50, label, 0x000000);
            c.text(lx, y + 49, label, 0xffffff);
        }
        for win in self.windows.iter().skip(cover.unwrap_or(0)).filter(|w| w.desk == self.ext.desks.current && (!w.minimized || self.motion.leaving(&w.surface.id()))) {
            let (iw, ih) = Self::size_of(&win.surface);
            if iw == 0 {
                continue;
            }
            // Under the window being dragged to an edge: where letting go would put it.
            if let Some(side) = self.snap.filter(|_| !win.fixed && self.drag.as_ref().is_some_and(|d| d.0 == win.surface)) {
                tint(c, self.snap_area(side), ui::ACCENT, 80);
            }
            let active = self.focus.as_ref() == Some(&win.surface);
            let shadow = if active { 14 } else { 8 };
            let frame = ui::Rect { x: win.x, y: win.y - TITLE_H, w: iw, h: ih + TITLE_H };
            match self.motion.of(&win.surface.id(), frame) {
                Some(now) => super::motion::moving(c, frame, now, shadow, |c| self.draw_framed(c, win, active)),
                None => {
                    c.shadow(frame.x, frame.y, frame.w, frame.h, shadow);
                    self.draw_framed(c, win, active);
                }
            }
        }
        self.motion.draw_gone(c);
        let moving = (self.top_inset(), if self.is_modern() { self.screen.1 } else { self.bar_top() });
        self.motion.draw_slide(c, moving);
        self.draw_popups(c);
        let (bar, modern) = (self.bar_top(), self.is_modern());
        let top = bar + PANEL_PAD;
        self.backdrop.glass(c, ui::Rect { x: 0, y: bar, w, h: PANEL_H }, 0, 0x1d1d21, 238);
        c.fill(0, if modern { PANEL_H - 1 } else { bar }, w, 1, 0x454545);
        let on_menu = self.menu || (self.on_bar(self.pointer.1) && self.pointer.0 < self.start_w());
        if on_menu {
            c.round(4, bar + 4, self.start_w() - 8, PANEL_H - 8, 4, 0x474747);
        }
        if modern {
            c.text((self.start_w() - crate::canvas::text_width("Activities")) / 2, top + 9, "Activities", 0xdadada);
        } else {
            // The icon alone, in the middle of the button: the word "Menu" did not fit in
            // 48 pixels and the first quick icon covered its end.
            ui::icon(c, "moolux", (super::BUTTON_W - 26) / 2, bar + (PANEL_H - 26) / 2, 26);
            for (k, args) in self.pins.list.iter().enumerate() {
                let x = BUTTON_W + 8 + k as i32 * QUICK_W;
                if self.on_bar(self.pointer.1) && self.pointer.0 >= x && self.pointer.0 < x + QUICK_W - 4 {
                    c.round(x, bar + 3, QUICK_W - 4, PANEL_H - 6, 4, 0x474747);
                }
                ui::icon(c, pins::icon(args), x + (QUICK_W - 4 - 24) / 2, bar + (PANEL_H - 24) / 2, 24);
            }
            let task = self.task_width();
            for (k, i) in self.tasks().into_iter().enumerate() {
                let win = &self.windows[i];
                let x = self.tasks_left() + k as i32 * task;
                let active = self.focus.as_ref() == Some(&win.surface);
                if active {
                    c.round(x, bar + 4, task - 6, PANEL_H - 8, 4, 0x41584d);
                    c.fill(x + 4, bar + PANEL_H - 6, task - 14, 2, ui::ACCENT);
                } else if !win.minimized {
                    c.round(x, bar + 4, task - 6, PANEL_H - 8, 4, 0x3a3a3a);
                }
                if task >= 60 {
                    ui::icon(c, self.icon_of(i), x + 6, bar + (PANEL_H - 22) / 2, 22);
                }
                let left = if task >= 60 { 32 } else { 8 };
                let title = ui::clip(&win.title, ((task - left - 12) / glyph_w()).max(0) as usize);
                c.text(x + left, top + 9, &title, if win.minimized { 0x8a8a8a } else { 0xdadada });
            }
        }
        self.draw_recording(c);
        if self.awake {
            c.circle(self.bell_x() - 8, bar + PANEL_H / 2, 4, ui::NOTE);
        }
        let hover = |from: i32, to: i32| self.on_bar(self.pointer.1) && self.pointer.0 >= from && self.pointer.0 < to;
        if !modern {
            let lit = hover(w - CORNER, w);
            c.fill(w - CORNER, bar + 1, 1, PANEL_H - 1, 0x5a5a5a);
            if lit {
                c.fill(w - CORNER + 1, bar + 1, CORNER - 1, PANEL_H - 1, 0x6a6a6a);
            }
        }
        let (clock, link) = (self.clock_x(), self.link_w());
        if hover(clock, clock + CLOCK_W) {
            c.round(clock - 2, bar + 4, CLOCK_W, PANEL_H - 8, 4, 0x474747);
        }
        // The icon of an open popup stays lit, as it does under the pointer.
        let open = |p: Popup| self.popup.is_some_and(|q| std::mem::discriminant(&q) == std::mem::discriminant(&p));
        if hover(w - link - SOUND_W - 6, w - link - 6) || open(Popup::Volume(0, false)) {
            c.round(w - link - SOUND_W + 4, bar + 4, SOUND_W - 12, PANEL_H - 8, 4, 0x474747);
        }
        if hover(w - link - 6, w - link + LINK_W - CLOCK_W - BELL_W) || open(Popup::Network) {
            c.round(w - link - 4, bar + 4, LINK_W - CLOCK_W + 2 - BELL_W, PANEL_H - 8, 4, 0x474747);
        }
        let bell = self.bell_x();
        if hover(bell, clock) || open(Popup::Notes) {
            c.round(bell, bar + 4, BELL_W - 2, PANEL_H - 8, 4, 0x474747);
        }
        draw_bell(c, bell + 7, top + 8, self.history.quiet, self.history.unread() > 0);
        // The time over the date, each in the middle of the clock's place.
        let (year, month, day) = panel::today();
        let date = format!("{:02}/{:02}/{:04}", day, month, year);
        let mid = |text: &str| clock + (CLOCK_W - 2 - crate::canvas::text_width(text)) / 2;
        c.text(mid(&self.clock), bar + 3, &self.clock, 0xdadada);
        c.text(mid(&date), bar + 3 + GLYPH_H, &date, 0xa8a8a8);
        self.draw_switcher(c);
        if let Some((level, charging)) = self.battery {
            // A battery outline filled to its charge; red when low.
            let bx = w - self.right_w() + 4 + if self.bluetooth.is_some() { panel::BT_W } else { 0 };
            let colour = if level <= 15 && !charging { 0xd25454 } else { 0xdadada };
            c.round(bx, top + 10, 24, 14, 2, colour);
            c.fill(bx + 2, top + 12, 20, 10, 0x2f2f2f);
            c.fill(bx + 24, top + 14, 3, 6, colour);
            c.fill(bx + 3, top + 13, (18 * level as i32 / 100).max(1), 8, if charging { ui::ACCENT } else { colour });
            let label = format!("{}%{}", level, if charging { "+" } else { "" });
            c.text(bx + 31, top + 9, &label, 0xdadada);
        }
        if let Some(on) = self.bluetooth {
            panel::draw_bluetooth(c, w - self.right_w() + 8, top + 9, on);
        }
        // Network: WiFi bars lit by the signal, or a wired plug; the warning colour when
        // joined but the router does not answer, red when offline.
        let nx = w - link;
        let colour = match self.link {
            panel::Link::Wifi | panel::Link::Wired => 0xdadada,
            panel::Link::NoRouter => ui::NOTE,
            panel::Link::Connecting => ui::DIM,
            panel::Link::Offline => 0xd87878,
        };
        if self.link == panel::Link::Wired {
            // Three boxes joined, as wired networks are drawn.
            c.fill(nx + 6, top + 8, 9, 7, colour);
            c.fill(nx + 10, top + 15, 1, 4, colour);
            c.fill(nx + 2, top + 18, 17, 1, colour);
            c.fill(nx + 2, top + 18, 1, 3, colour);
            c.fill(nx + 18, top + 18, 1, 3, colour);
            c.fill(nx, top + 21, 6, 5, colour);
            c.fill(nx + 15, top + 21, 6, 5, colour);
        } else {
            let lit = match self.link {
                panel::Link::Wifi | panel::Link::NoRouter => self.signal.map_or(4, panel::bars),
                _ => 0,
            };
            for b in 0..4 {
                c.fill(nx + b * 5, top + 23 - b * 4, 3, 4 + b * 4, if b < lit { colour } else { 0x5a5a5a });
            }
        }
        c.text(nx + 24, top + 9, self.link.label(), colour);
        // Sound: a speaker.
        let sx = w - link - SOUND_W + 14;
        c.fill(sx, top + 13, 4, 8, 0xdadada);
        for k in 0..6 {
            c.fill(sx + 4 + k, top + 13 - k, 1, 8 + 2 * k, 0xdadada);
        }
        c.fill(sx + 13, top + 12, 2, 10, 0xdadada);
        c.fill(sx + 17, top + 9, 2, 16, 0xdadada);
        if self.dock_visible() {
            self.draw_dock(c);
        }
        self.draw_fullscreen(c);
        self.draw_overview(c);
        self.draw_osk(c);
        if self.menu {
            match self.menu_alpha() {
                Some(alpha) => {
                    let a = self.menu_area();
                    let before = c.copy_rect(a.x, a.y, a.w, a.h);
                    self.draw_menu(c);
                    c.fade_rect(a.x, a.y, a.w, a.h, &before, alpha);
                }
                None => self.draw_menu(c),
            }
        }
        if let Some(p) = self.popup {
            match self.popup_alpha() {
                Some(alpha) => {
                    let r = self.popup_rect(p);
                    let (x, y) = ((r.x - 16).max(0), (r.y - 16).max(0));
                    let (w, h) = ((r.w + 32).min(self.screen.0 - x), (r.h + 32).min(self.screen.1 - y));
                    let before = c.copy_rect(x, y, w, h);
                    self.draw_popup(c, p);
                    c.fade_rect(x, y, w, h, &before, alpha);
                }
                None => self.draw_popup(c, p),
            }
        }
        if let Some(start) = self.selecting {
            self.draw_selection(c, start);
        }
        self.draw_desk_label(c);
        self.draw_alt_tab(c);
        self.draw_starting(c);
        self.draw_osd(c);
        self.draw_notes(c);
        self.draw_portal(c);
        self.draw_update(c);
        self.draw_privacy(c);
        self.draw_tip(c);
        self.draw_drag(c);
        self.draw_remote(c);
        self.draw_cast(c);
        self.draw_software_pointer(c);
    }

    /// A window at its place, with its border and title bar (the shadow is under it already).
    fn draw_framed(&self, c: &mut Canvas, win: &Window, active: bool) {
        let (iw, ih) = Self::size_of(&win.surface);
        let (x, y) = (win.x, win.y - TITLE_H);
        let bar = if active { 0x2b2b2b } else { 0x353535 };
        c.round(x - 1, y - 1, iw + 2, ih + TITLE_H + 2, 9, if active { 0x5a5a5a } else { ui::BORDER });
        c.round(x, y, iw, TITLE_H + 8, 8, bar);
        c.fill(x, y + TITLE_H - 1, iw, 1, 0x232323);
        let buttons = if win.fixed { 2 } else { 3 };
        let room = ((iw - 2 * buttons * TITLE_H - 16) / glyph_w()).max(0) as usize;
        let title = ui::clip(&win.title, room);
        let tx = x + (iw - crate::canvas::text_width(&title)) / 2;
        c.text(tx, y + 5, &title, if active { 0xdadada } else { 0x8a8a8a });
        // Close, maximize, minimize from the right; round, as in Mint-Y.
        let cell = |k: i32| (x + iw - (k + 1) * TITLE_H + TITLE_H / 2, y + TITLE_H / 2);
        let under = |k: i32| {
            let (cx, cy) = cell(k);
            (self.pointer.0 - cx).abs() < TITLE_H / 2 && (self.pointer.1 - cy).abs() < TITLE_H / 2
        };
        let (cx, cy) = cell(0);
        let pressed = self.left_down;
        let close = if under(0) && pressed { 0x9c3b3b } else if under(0) { ui::WARN } else if active { ui::ACCENT } else { 0x5a5a5a };
        c.circle(cx, cy, 8, close);
        for d in -3..=3 {
            c.fill(cx + d, cy + d, 2, 2, 0x2b2b2b);
            c.fill(cx + d, cy - d - 1, 2, 2, 0x2b2b2b);
        }
        let others: &[(i32, bool)] = if win.fixed { &[(1, false)] } else { &[(1, true), (2, false)] };
        for &(k, maximize) in others {
            let (cx, cy) = cell(k);
            let back = if pressed { 0x222222 } else { 0x4a4a4a };
            if under(k) {
                c.circle(cx, cy, 9, back);
            }
            let mark = if active { 0xc8c8c8 } else { 0x7a7a7a };
            if maximize {
                c.fill(cx - 4, cy - 4, 9, 9, mark);
                c.fill(cx - 3, cy - 2, 7, 6, if under(k) { back } else { bar });
            } else {
                c.fill(cx - 4, cy + 2, 9, 2, mark);
            }
        }
        self.draw_window(c, &win.surface, win.x, win.y);
        if !win.fixed && win.restore.is_none() {
            for k in 0..3 {
                c.fill(win.x + iw - 4 - k * 4, win.y + ih - 3, 2, 2, 0x7a7a7a);
                c.fill(win.x + iw - 3, win.y + ih - 4 - k * 4, 2, 2, 0x7a7a7a);
            }
        }
    }

    pub(super) fn draw_popup(&self, c: &mut Canvas, p: Popup) {
        let r = self.popup_rect(p);
        c.shadow(r.x, r.y, r.w, r.h, 10);
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 7, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, 6, 0x2f2f2f);
        let centre = |c: &mut Canvas, y: i32, text: &str, colour: u32| c.text(r.x + (r.w - crate::canvas::text_width(&text)) / 2, y, text, colour);
        let hover = |x: i32, y: i32, w: i32, h: i32| self.pointer.0 >= x && self.pointer.0 < x + w && self.pointer.1 >= y && self.pointer.1 < y + h;
        match p {
            Popup::Calendar(year, month) => {
                let (ty, tm, td) = panel::today();
                centre(c, r.y + 12, &panel::long_date(ty, tm, td), ui::TEXT);
                c.fill(r.x + 10, r.y + 34, r.w - 20, 1, 0x454545);
                // The month, with arrows to the others.
                for (ax, mark) in [(r.x + 10, '<'), (r.x + r.w - 34, '>')] {
                    if hover(ax, r.y + 40, 24, 24) {
                        c.round(ax, r.y + 40, 24, 24, 4, 0x474747);
                    }
                    c.glyph(ax + 8, r.y + 44, mark, ui::TEXT, true);
                }
                centre(c, r.y + 44, &format!("{} {}", panel::MONTHS[month as usize - 1], year), ui::TEXT);
                let (cell_w, cell_h, gx, gy) = (34, 26, r.x + 15, r.y + 74);
                for (k, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
                    c.text(gx + k as i32 * cell_w + 9, gy, d, if k >= 5 { 0xb07878 } else { ui::DIM });
                }
                for (k, day) in panel::month_grid(year, month).iter().enumerate() {
                    let Some(day) = day else { continue };
                    let (cx, cy) = (gx + (k % 7) as i32 * cell_w, gy + 22 + (k / 7) as i32 * cell_h);
                    let today = (year, month, *day) == (ty, tm, td);
                    if today {
                        c.round(cx + 3, cy - 3, cell_w - 6, cell_h - 4, 4, ui::ACCENT);
                    }
                    let text = day.to_string();
                    let colour = if k % 7 >= 5 { 0xd0a0a0 } else { ui::TEXT };
                    let tx = cx + (cell_w - crate::canvas::text_width(&text)) / 2;
                    if today {
                        ui::text_on(c, tx, cy + 2, &text, ui::ACCENT);
                    } else {
                        c.text(tx, cy + 2, &text, colour);
                    }
                }
                self.draw_clock_tools(c, r);
            }
            Popup::Volume(level, muted) => {
                c.text(r.x + 16, r.y + 12, "Volume", ui::TEXT);
                let value = if muted { format!("{}% muted", level) } else { format!("{}%", level) };
                c.text(r.x + r.w - 16 - crate::canvas::text_width(&value), r.y + 12, &value, ui::DIM);
                // The slider: a track, the part up to the level, and a knob big enough to see
                // under a finger.
                let (tx, tw, ty) = (r.x + 20, r.w - 40, r.y + 57);
                c.round(tx, ty, tw, 6, 3, 0x474747);
                let filled = tw * level as i32 / 100;
                c.round(tx, ty, filled.max(6), 6, 3, if muted { 0x6a6a6a } else { ui::ACCENT });
                c.circle(tx + filled, ty + 3, 10, if self.sliding { 0xffffff } else { 0xdadada });
                let mute = mute_rect(r);
                ui::button(c, mute, if muted { "Unmute" } else { "Mute" }, if hover(mute.x, mute.y, mute.w, mute.h) { 0x5a5a5a } else { ui::BUTTON });
                c.text(mute.x + mute.w + 14, mute.y + 8, "wheel: +/-5", ui::DIM);
            }
            Popup::Network => self.draw_network(c, r),
            Popup::Notes => self.draw_history(c, r),
            Popup::Clips => self.draw_clips(c, r),
            Popup::Pin(target, ..) => {
                c.round(r.x, r.y, r.w, r.h, 6, ui::BACK);
                for (i, label) in self.pin_items(target).into_iter().enumerate() {
                    let row = ui::Rect { x: r.x + 4, y: r.y + 4 + i as i32 * ITEM_H, w: r.w - 8, h: ITEM_H };
                    c.text(row.x + 10, row.y + (ITEM_H - 16) / 2, label, ui::TEXT);
                    ui::spot(row, ui::Cursor::Hand);
                }
            }
            Popup::Task(id, _) => self.draw_task_menu(c, id, r),
            Popup::Quick(level, muted) => self.draw_quick(c, (level, muted), r),
            Popup::Search => self.draw_search(c, r),
            Popup::Power => {
                c.round(r.x, r.y, r.w, r.h, 6, ui::BACK);
                for (i, label) in POWER_MENU.into_iter().enumerate() {
                    let row = ui::Rect { x: r.x + 4, y: r.y + 4 + i as i32 * ITEM_H, w: r.w - 8, h: ITEM_H };
                    c.text(row.x + 10, row.y + (ITEM_H - 16) / 2, label, ui::TEXT);
                    ui::spot(row, ui::Cursor::Hand);
                }
            }
            Popup::Desktop(..) => {
                for (k, label) in DESKTOP_MENU.iter().enumerate() {
                    let y = r.y + 4 + k as i32 * ITEM_H;
                    if hover(r.x, y, r.w, ITEM_H) {
                        c.round(r.x + 4, y + 1, r.w - 8, ITEM_H - 2, 4, ui::SELECT);
                    }
                    let kind = ["term", "folder", "view", "monitor", "settings"][k];
                    ui::icon(c, kind, r.x + 10, y + 4, 20);
                    c.text(r.x + 40, y + (ITEM_H - GLYPH_H) / 2, label, ui::TEXT);
                }
            }
        }
    }

    /// The network popup: the daemon's status, signal and addresses, the networks in range,
    /// and the ways on to the Network application and Settings.
    pub(super) fn draw_network(&self, c: &mut Canvas, r: ui::Rect) {
        let v = &self.wifi;
        let hover = |x: i32, y: i32, w: i32, h: i32| self.pointer.0 >= x && self.pointer.0 < x + w && self.pointer.1 >= y && self.pointer.1 < y + h;
        let room = |px: i32| (px / glyph_w()).max(0) as usize;
        let warn = self.link == panel::Link::NoRouter;
        c.text(r.x + 16, r.y + 12, &ui::clip(&v.status, room(r.w - 32)), if warn { ui::NOTE } else { ui::TEXT });
        // Below it, signal and addresses; the last thing asked takes the last line.
        let message = (!v.message.is_empty()).then_some((v.message.as_str(), ui::NOTE));
        let shown = v.info.iter().take(if message.is_some() { 2 } else { 3 }).map(|l| (l.as_str(), ui::DIM)).chain(message);
        for (k, (line, colour)) in shown.enumerate() {
            c.text(r.x + 16, r.y + 34 + k as i32 * 20, &ui::clip(line, room(r.w - 32)), colour);
        }
        c.fill(r.x + 10, r.y + NET_HEAD - 3, r.w - 20, 1, 0x454545);
        let hy = r.y + NET_HEAD;
        c.text(r.x + 16, hy + 8, "Networks", ui::TEXT);
        let again = ui::Rect { x: r.x + r.w - 116, y: hy + 3, w: 104, h: POP_ROW - 6 };
        if v.scanning() {
            c.text(again.x + 4, hy + 8, "Scanning...", ui::DIM);
        } else {
            ui::button(c, again, "Rescan", if hover(again.x, again.y, again.w, again.h) { 0x5a5a5a } else { ui::BUTTON });
        }
        let ly = r.y + NET_LIST;
        if v.found.is_empty() {
            c.text(r.x + 16, ly + 8, if v.scanning() { "Looking for networks..." } else { "No networks to show" }, ui::DIM);
        }
        let current = v.current();
        for (k, f) in v.found.iter().skip(v.top).take(NET_ROWS as usize).enumerate() {
            let y = ly + k as i32 * POP_ROW;
            let here = current.as_deref() == Some(f.name.as_str());
            if hover(r.x, y, r.w, POP_ROW) {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, ui::SELECT);
            } else if here {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, 0x3d4a35);
            }
            for b in 0..4 {
                let lit = b < panel::bars(f.signal);
                c.fill(r.x + 14 + b * 5, y + 22 - b * 4, 3, 4 + b * 4, if lit { ui::TEXT } else { 0x5a5a5a });
            }
            // What clicking does shows on the right: in use, saved (joins), or its security
            // (opens the Network application to type the password).
            let (mark, mark_colour) = if here {
                ("connected", 0xa6be8d)
            } else if v.saved.contains(&f.name) {
                ("saved", ui::TEXT)
            } else {
                (f.security.as_str(), ui::DIM)
            };
            let mark_w = crate::canvas::text_width(&mark);
            c.text(r.x + r.w - 16 - mark_w, y + 8, mark, mark_colour);
            c.text(r.x + 44, y + 8, &ui::clip(&f.name, room(r.w - 44 - 26 - mark_w)), ui::TEXT);
        }
        // Where the rows shown are among all of them.
        let all = v.found.len() as i32;
        if all > NET_ROWS {
            let track = NET_ROWS * POP_ROW;
            c.fill(r.x + r.w - 5, ly + track * v.top as i32 / all, 3, track * NET_ROWS / all, 0x5a5a5a);
        }
        let ay = r.y + NET_ACTIONS;
        c.fill(r.x + 10, ay - 3, r.w - 20, 1, 0x454545);
        for (k, (label, kind)) in [("Other network...", "network"), ("Network settings", "settings")].into_iter().enumerate() {
            let y = ay + k as i32 * POP_ROW;
            if hover(r.x, y, r.w, POP_ROW) {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, ui::SELECT);
            }
            ui::icon(c, kind, r.x + 12, y + 6, 20);
            c.text(r.x + 44, y + 8, label, ui::TEXT);
        }
    }

    /// The notifications popup: a heading with the do-not-disturb switch, the notifications
    /// newest first with their time, and "Clear all".
    pub(super) fn draw_history(&self, c: &mut Canvas, r: ui::Rect) {
        let hover = |b: ui::Rect| b.has(self.pointer.0, self.pointer.1);
        let room = |px: i32| (px / glyph_w()).max(0) as usize;
        let (quiet, clear) = self.notes_buttons(r);
        c.text(r.x + 16, r.y + 6 + (POP_ROW - GLYPH_H) / 2, "Notifications", ui::TEXT);
        // The switch: a track lit when on, with a knob at the side that is on.
        if hover(quiet) {
            c.round(quiet.x, quiet.y, quiet.w, quiet.h, 4, 0x474747);
        }
        c.text(quiet.x + 8, quiet.y + (POP_ROW - GLYPH_H) / 2, "Do not disturb", ui::TEXT);
        let (sx, sy) = (quiet.x + quiet.w - 40, quiet.y + 8);
        c.round(sx, sy, 32, 16, 8, if self.history.quiet { ui::ACCENT } else { 0x5a5a5a });
        c.circle(if self.history.quiet { sx + 24 } else { sx + 8 }, sy + 8, 6, 0xffffff);
        c.fill(r.x + 10, r.y + NOTE_LIST - 4, r.w - 20, 1, 0x454545);
        let ly = r.y + NOTE_LIST;
        if self.history.is_empty() {
            c.text(r.x + 16, ly + (POP_ROW - GLYPH_H) / 2, "No notifications", ui::DIM);
        }
        let time_w = 6 * glyph_w();
        for (k, note) in self.history.newest_first().skip(self.notes_top).take(NOTE_ROWS as usize).enumerate() {
            let y = ly + k as i32 * POP_ROW;
            if hover(ui::Rect { x: r.x, y, w: r.w, h: POP_ROW }) {
                c.round(r.x + 4, y + 1, r.w - 8, POP_ROW - 2, 4, 0x3a3a3a);
            }
            let ty = y + (POP_ROW - GLYPH_H) / 2;
            c.text(r.x + 14, ty, &note.time, ui::DIM);
            c.text(r.x + 14 + time_w, ty, &ui::clip(&note.text, room(r.w - 28 - time_w)), ui::TEXT);
        }
        // Where the rows shown are among all of them.
        let all = self.history.len() as i32;
        if all > NOTE_ROWS {
            let track = NOTE_ROWS * POP_ROW;
            c.fill(r.x + r.w - 5, ly + track * self.notes_top as i32 / all, 3, track * NOTE_ROWS / all, 0x5a5a5a);
        }
        c.fill(r.x + 10, clear.y - 5, r.w - 20, 1, 0x454545);
        let colour = if self.history.is_empty() { 0x3a3a3a } else if hover(clear) { 0x5a5a5a } else { ui::BUTTON };
        ui::button(c, clear, "Clear all", colour);
        if self.history.quiet {
            c.text(clear.x + clear.w + 14, clear.y + (POP_ROW - GLYPH_H) / 2, "kept here, not shown", ui::DIM);
        }
    }

    /// The volume or brightness just changed: an icon's name, a bar and the number.
    pub(super) fn draw_osd(&self, c: &mut Canvas) {
        let Some((osd, _)) = self.osd else { return };
        let (name, level, value) = osd_text(osd);
        let (w, h) = (320, 40);
        let r = ui::Rect { x: (self.screen.0 - w) / 2, y: self.screen.1 - 120, w, h };
        c.shadow(r.x, r.y, r.w, r.h, 10);
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, h / 2 + 1, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, h / 2, 0x2f2f2f);
        c.text(r.x + 20, r.y + 12, name, 0xdadada);
        let bar = ui::Rect { x: r.x + 112, y: r.y + h / 2 - 3, w: 144, h: 6 };
        c.round(bar.x, bar.y, bar.w, bar.h, 3, ui::BUTTON);
        if level > 0 {
            c.round(bar.x, bar.y, (bar.w * level as i32 / 100).max(6), bar.h, 3, ui::ACCENT);
        }
        c.text(r.x + r.w - 20 - crate::canvas::text_width(&value), r.y + 12, &value, 0xdadada);
    }

    pub(super) fn draw_notes(&self, c: &mut Canvas) {
        for (i, (text, _)) in self.notes.iter().enumerate() {
            let width = crate::canvas::text_width(&text) + 40;
            let r = ui::Rect { x: self.screen.0 - width - 12, y: self.top_inset() + 12 + i as i32 * 44, w: width, h: 36 };
            let hovered = r.has(self.pointer.0, self.pointer.1);
            let before = hovered.then(|| c.copy_rect(r.x - 1, r.y - 1, r.w + 2, r.h + 2));
            if !hovered {
                c.shadow(r.x, r.y, r.w, r.h, 8);
            }
            c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 7, ui::BORDER);
            c.round(r.x, r.y, r.w, r.h, 6, 0x2f2f2f);
            c.circle(r.x + 15, r.y + r.h / 2, 5, ui::ACCENT);
            c.text(r.x + 28, r.y + 10, text, 0xdadada);
            if let Some(bg) = before {
                c.fade_rect(r.x - 1, r.y - 1, r.w + 2, r.h + 2, &bg, 102);
            }
        }
    }

    /// Whether a click at this point of the desktop's own furniture does something.
    pub(super) fn over_button(&self, x: i32, y: i32) -> bool {
        if self.greeting() || self.drag.is_some() || self.resize.is_some() || self.dragging() {
            return false;
        }
        if let Some(p) = self.popup {
            if self.popup_rect(p).has(x, y) {
                return matches!(p, Popup::Desktop(..)) || ui::spot_at(x, y).is_some_and(|s| s.1 == ui::Cursor::Hand);
            }
        }
        if self.menu {
            return self.menu_has_entry(x, y);
        }
        if self.is_modern() && self.dock().1.iter().any(|r| r.has(x, y)) {
            return true;
        }
        if !self.on_bar(y) {
            return false;
        }
        let status = x >= self.screen.0 - self.right_w() - 6;
        let clock = x >= self.bell_x() && x < self.clock_x() + CLOCK_W;
        // The classic panel also has the shortcuts and the windows' buttons.
        let launchers = !self.is_modern() && x >= self.start_w() && x < self.tasks_left() + self.task_width() * self.tasks().len() as i32;
        x < self.start_w() || status || clock || launchers
    }

    pub(super) fn draw_software_pointer(&self, c: &mut Canvas) {
        if !self.hw_cursor {
            self.draw_pointer(c, self.pointer);
        }
    }

    /// The pointer as it looks where it now is, drawn with its hot spot at `at`.
    pub(super) fn draw_pointer(&self, c: &mut Canvas, at: (i32, i32)) {
        let (px, py) = self.pointer;
        // Over a window's edge, or resizing: a double arrow.
        let edges = match &self.resize {
            Some(r) => Some(r.edges),
            None if !self.held && self.drag.is_none() && self.press.is_none() => self.edge_hit(px, py).map(|e| e.1),
            None => None,
        };
        if let Some(e) = edges {
            if proto::draw_shape(c, at.0, at.1, touch::shape(e)) {
                return;
            }
        }
        if self.over_button(px, py) {
            return cursors::draw(c, at.0, at.1, &cursors::HAND, cursors::Turn::None);
        }
        if self.draw_cursor(c, at) {
            return;
        }
        cursors::draw(c, at.0, at.1, &cursors::ARROW, cursors::Turn::None);
    }

    /// Choosing a part of the screen to save: the rest is dimmed, with lines through the
    /// pointer and, once the button is down, the size of what is chosen.
    pub(super) fn draw_selection(&self, c: &mut Canvas, start: Option<(i32, i32)>) {
        let (x, y) = self.pointer;
        let (w, h) = (c.w, c.h);
        let part = start.map(|(sx, sy)| ui::Rect { x: x.min(sx), y: y.min(sy), w: (x - sx).abs(), h: (y - sy).abs() });
        let keep = part.unwrap_or(ui::Rect { x: 0, y: 0, w: 0, h: 0 });
        for around in [
            ui::Rect { x: 0, y: 0, w, h: keep.y },
            ui::Rect { x: 0, y: keep.y + keep.h, w, h: h - keep.y - keep.h },
            ui::Rect { x: 0, y: keep.y, w: keep.x, h: keep.h },
            ui::Rect { x: keep.x + keep.w, y: keep.y, w: w - keep.x - keep.w, h: keep.h },
        ] {
            tint(c, around, 0x000000, 90);
        }
        match part {
            Some(r) => {
                for (a, b, cw, ch) in [(r.x, r.y, r.w, 1), (r.x, r.y + r.h, r.w, 1), (r.x, r.y, 1, r.h), (r.x + r.w, r.y, 1, r.h)] {
                    c.fill(a, b, cw.max(1), ch.max(1), 0xffd75f);
                }
                let label = format!("{} × {}", r.w, r.h);
                let width = crate::canvas::text_width(&label) + 16;
                let (bx, by) = ((x + 14).min(w - width - 2), (y + 18).min(h - 26));
                c.round(bx, by, width, 24, 6, 0x202020);
                c.text(bx + 8, by + 4, &label, 0xffffff);
            }
            None => {
                c.fill(x, 0, 1, h, 0xffd75f);
                c.fill(0, y, w, 1, 0xffd75f);
            }
        }
    }

    /// The pointer's picture for a cursor plane `side` pixels square, with its hot spot.
    /// None when an application's cursor does not fit there.
    pub(super) fn pointer_image(&self, side: i32) -> Option<(Vec<u32>, (i32, i32))> {
        let hot = (side / 4, side / 4);
        if !self.cursor_fits(hot, side) {
            return None;
        }
        let render = |back: u32| {
            let mut px = vec![back; (side * side) as usize];
            self.draw_pointer(&mut Canvas { px: &mut px, w: side, h: side }, hot);
            px
        };
        Some((see_through(&render(0), &render(0x00ff_ffff)), hot))
    }

    /// Whether moving the pointer here changes nothing in the picture but the pointer: it is
    /// over a window or the bare desktop, with nothing following it.
    pub(super) fn pointer_alone(&self) -> bool {
        let (x, y) = self.pointer;
        !(self.greeting() || self.ext.quick.overview || self.menu || self.popup.is_some() || self.dragging() || self.drag.is_some() || self.resize.is_some() || self.sliding || self.press.is_some() || self.selecting.is_some())
            && !self.on_shell(x, y)
            && !self.osk_covers(x, y)
            && !self.window_at(x, y).is_some_and(|w| w.1)
    }

    /// Tell the applications a frame was shown, so that they draw the next one.
    pub(super) fn send_frames(&mut self) {
        self.frames_due = true;
    }

    /// Do so at most 60 times a second, and not for windows nobody can see: an application
    /// waiting to hear of it draws nothing meanwhile.
    pub(super) fn frames_tick(&mut self) {
        if !self.frames_due || self.framed.elapsed() < FRAME {
            return;
        }
        let cover = if self.greeting() { None } else { self.cover() };
        let current = self.ext.desks.current;
        let hidden: Vec<wl_surface::WlSurface> =
            self.windows.iter().enumerate().filter(|(i, w)| w.minimized || w.desk != current || cover.is_some_and(|c| *i < c)).map(|(_, w)| w.surface.clone()).collect();
        self.all_frames(&hidden);
        (self.frames_due, self.framed) = (false, Instant::now());
    }

    /// The topmost window that hides everything below the panel, by its place in the list.
    pub(super) fn cover(&self) -> Option<usize> {
        if self.motion.active() || self.drag.is_some() || self.resize.is_some() || self.ext.desks.switching.is_some() || self.ext.quick.overview {
            return None;
        }
        let bottom = if self.is_modern() { self.screen.1 } else { self.bar_top() };
        let room = (self.screen.0, self.top_inset(), bottom);
        let current = self.ext.desks.current;
        self.windows.iter().enumerate().rev().filter(|(_, w)| !w.minimized && w.desk == current).find_map(|(i, w)| {
            let opaque = w.surface.data::<SurfaceData>().is_some_and(|d| !d.alpha.load(std::sync::atomic::Ordering::Relaxed));
            (opaque && covers((w.x, w.y - TITLE_H), Self::size_of(&w.surface), room)).then_some(i)
        })
    }
}
