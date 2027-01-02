//! Drawing the file manager and receiving its events.

use super::*;

impl App for Files {
    fn size(&self) -> (i32, i32) {
        (900, 560)
    }

    fn resizable(&self) -> bool {
        true
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.size = (w.max(640), h.max(320));
        self.popup = None;
        self.follow();
    }

    fn title(&self) -> String {
        let dir = self.dir();
        let name = if self.in_trash() { "Trash".into() } else if dir == self.home { "Home".into() } else { dir.file_name().map_or("File System".into(), |n| n.to_string_lossy().into_owned()) };
        format!("{} - Files", name)
    }

    fn tick(&self) -> Option<std::time::Duration> {
        // Often while a search brings in hits, so that they show as they are found.
        Some(std::time::Duration::from_millis(if self.glide.active() { 16 } else if self.drag.scroll != 0 { 80 } else if self.looking || self.thumbs.waiting() { 100 } else if self.job.is_some() { 200 } else { 2000 }))
    }

    fn ready(&mut self) -> bool {
        let mut changed = self.edge_scroll() | self.thumbs.take() | self.glide.step();
        if let Some(job) = self.job.as_mut() {
            changed = true;
            if job.finished() {
                let said = job.end();
                (self.job, self.close_warned) = (None, false);
                self.reload();
                self.message = said;
            }
        }
        if let Some(f) = self.finder.as_mut() {
            let hits = f.take();
            let running = f.running();
            for h in hits {
                let entry = Entry { kind: kind_of(h.name(), h.dir), size: h.size, modified: h.modified, name: h.path };
                // The search walks hidden folders only when they are shown, so it can go
                // straight to the list, keeping the cursor and what is chosen.
                self.entries.push(entry.clone());
                self.all.push(entry);
                changed = true;
            }
            if self.looking && !running {
                self.looking = false;
                changed = true;
            }
        }
        // Sticks come and go on their own.
        let sticks = Self::sticks();
        if sticks == self.shown_sticks {
            return changed;
        }
        self.shown_sticks = sticks;
        for i in 0..self.tabs.len() {
            let d = &self.tabs[i].dir;
            if !d.exists() || (d.starts_with("/media") && !self.shown_sticks.iter().any(|s| d.starts_with(Path::new("/media").join(s)))) {
                self.tabs[i] = Tab::at(self.home.clone());
            }
        }
        self.reload();
        true
    }

    fn draw(&mut self, c: &mut Canvas) {
        let (w, h) = (c.w, c.h);
        let gw = glyph_w();
        let dir = self.dir();
        c.fill(0, 0, w, h, ui::FIELD);
        let rename = match &self.typing {
            Typing::Rename(i, t) => Some((*i, t.clone())),
            _ => None,
        };
        // The files.
        let list = self.view == View::List;
        let right = w - 8;
        let offset = self.glide.offset();
        for (i, e) in self.entries.iter().enumerate() {
            let Some(r) = self.drawn_cell(i, offset) else { continue };
            let chosen = self.chosen.contains(&i);
            let name = match &rename {
                Some((j, t)) if *j == i => format!("{}_", t),
                _ => base_name(&e.name).to_string(),
            };
            match self.view {
                View::List => {
                    if chosen {
                        c.fill(r.x, r.y, r.w, r.h, ui::ACCENT);
                    } else if i % 2 == 1 {
                        c.fill(r.x, r.y, r.w, r.h, ui::BACK);
                    }
                    let iy = r.y + (r.h - 18) / 2;
                    icon(c, r.x + 8, iy, e.kind, 1);
                    let ty = r.y + (r.h - GLYPH_H) / 2;
                    c.text(r.x + 36, ty, &ui::clip(&name, ((right - 390 - r.x - 44) / gw).max(4) as usize), ui::TEXT);
                    let size = if e.kind == Kind::Folder { String::new() } else { human(e.size) };
                    let dim = if chosen { ui::TEXT } else { ui::DIM };
                    c.text(right - 390, ty, &size, dim);
                    // A hit of a search shows the folder it is in, where the type would be.
                    let third = match (&self.finder, find::folder_of(&e.name)) {
                        (Some(_), "") => "(here)".to_string(),
                        (Some(_), folder) => folder.to_string(),
                        (None, _) => type_label(&e.name, e.kind),
                    };
                    c.text(right - 300, ty, &ui::clip(&third, 18), dim);
                    c.text(right - 160, ty, &date(e.modified), dim);
                }
                View::Compact => {
                    if chosen {
                        c.fill(r.x + 2, r.y + 1, r.w - 4, r.h - 2, ui::ACCENT);
                    }
                    icon(c, r.x + 6, r.y + 3, e.kind, 1);
                    let name = ui::clip(&name, ((r.w - 38) / gw) as usize);
                    if chosen {
                        ui::text_on(c, r.x + 32, r.y + 4, &name, ui::ACCENT);
                    } else {
                        c.text(r.x + 32, r.y + 4, &name, ui::TEXT);
                    }
                }
                View::Icons => {
                    let u = self.zoom;
                    let (iw, ih) = (20 * u, 18 * u);
                    let ix = r.x + (r.w - iw) / 2;
                    if chosen {
                        c.fill(ix - 4, r.y + 4, iw + 8, ih + 8, ui::BUTTON);
                    }
                    let shown = (e.kind == Kind::Picture && !self.in_trash()).then(|| self.thumbs.get(&dir.join(&e.name), e.modified, (iw, ih))).flatten();
                    match shown {
                        Some(t) => c.blit(r.x + (r.w - t.w) / 2, r.y + 8 + (ih - t.h) / 2, &t.px, t.w, t.h),
                        None => icon(c, ix, r.y + 8, e.kind, u),
                    }
                    // The name in up to two lines under the icon.
                    let lines = two_lines(&name, r.w - 6);
                    let ty = r.y + ih + 16;
                    for (k, line) in lines.iter().enumerate() {
                        let lw = crate::canvas::text_width(line);
                        let lx = r.x + (r.w - lw) / 2;
                        let ly = ty + k as i32 * GLYPH_H;
                        if chosen {
                            c.fill(lx - 3, ly - 1, lw + 6, GLYPH_H + 2, ui::ACCENT);
                            ui::text_on(c, lx, ly, line, ui::ACCENT);
                        } else {
                            c.text(lx, ly, line, ui::TEXT);
                        }
                    }
                }
            }
        }
        if self.entries.is_empty() {
            let text = if self.finder.as_ref().is_some_and(|f| f.running()) {
                "Searching..."
            } else if !self.tab().search.is_empty() {
                "No files match the search"
            } else if self.in_trash() {
                "The trash is empty"
            } else {
                "This folder is empty"
            };
            let x = SIDE + (w - SIDE - crate::canvas::text_width(&text)) / 2;
            c.text(x, self.content_top() + 60, text, ui::DIM);
        }
        if list {
            let y = self.top();
            c.fill(SIDE, y, w - SIDE, HEADER_H, ui::BACK);
            c.fill(SIDE, y + HEADER_H - 1, w - SIDE, 1, ui::BUTTON);
            for (s, x) in [(Sort::Name, SIDE + 36), (Sort::Size, right - 390), (Sort::Type, right - 300), (Sort::Modified, right - 160)] {
                let name = if s == Sort::Type && self.finder.is_some() { "Folder" } else { sort_name(s) };
                let label = format!("{}{}", name, if self.sort == s && self.finder.is_none() { if self.reverse { " v" } else { " ^" } } else { "" });
                c.text(x, y + 4, &label, if self.sort == s { ui::TEXT } else { ui::DIM });
                if s != Sort::Name {
                    c.fill(x - 8, y + 4, 1, HEADER_H - 8, ui::BUTTON);
                }
            }
        }
        // Tabs.
        if self.tabs.len() > 1 {
            c.fill(0, TOOL_H, w, TAB_H, ui::BAR);
            for (i, r) in self.tab_rects().into_iter().enumerate() {
                let on = i == self.active;
                c.fill(r.x + 1, r.y + 2, r.w - 2, r.h - 2, if on { ui::FIELD } else { ui::BACK });
                if on {
                    c.fill(r.x + 1, r.y + 2, r.w - 2, 2, ui::ACCENT);
                }
                let d = &self.tabs[i].dir;
                let name = if *d == self.home { "Home".into() } else { d.file_name().map_or("File System".into(), |n| n.to_string_lossy().into_owned()) };
                c.text(r.x + 10, r.y + 7, &ui::clip(&name, ((r.w - 34) / gw).max(2) as usize), if on { ui::TEXT } else { ui::DIM });
                c.text(r.x + r.w - 18, r.y + 7, "x", ui::DIM);
            }
        }
        // The side panel.
        let top = self.top();
        c.fill(0, top, SIDE, h - top - STATUS_H, ui::BACK);
        c.fill(SIDE - 1, top, 1, h - top - STATUS_H, ui::BAR);
        for (k, row) in self.side_rows().into_iter().enumerate() {
            let y = top + 6 + k as i32 * SIDE_ROW;
            if y + SIDE_ROW > h - STATUS_H {
                break;
            }
            if !matches!(row, Side::Heading(_)) {
                ui::spot(Rect { x: 4, y, w: SIDE - 9, h: SIDE_ROW }, ui::Cursor::Hand);
            }
            match &row {
                Side::Heading(t) => c.text(10, y + 6, t, ui::DIM),
                _ => {
                    let path = Self::side_path(&row).unwrap_or_default();
                    if path == dir {
                        c.fill(4, y, SIDE - 9, SIDE_ROW, ui::ACCENT);
                    }
                    let (label, kind) = match &row {
                        Side::Place(n, _, k) => (n.clone(), *k),
                        Side::Bookmark(p) => (p.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned()), Kind::Folder),
                        Side::Stick(s) => (format!("USB {}", s), Kind::Other),
                        Side::Heading(_) => unreachable!(),
                    };
                    if matches!(row, Side::Stick(_)) || (kind == Kind::Other && path == Path::new("/")) {
                        drive(c, 14, y + 3);
                    } else {
                        icon(c, 14, y + 3, kind, 1);
                    }
                    let room = if matches!(row, Side::Stick(_)) { SIDE - 72 } else { SIDE - 50 };
                    c.text(40, y + 4, &ui::clip(&label, (room / gw) as usize), ui::TEXT);
                    // How full a drive is: a thin bar under its name.
                    if matches!(row, Side::Stick(_)) || path == Path::new("/") {
                        if let Some((free, total)) = space(&path) {
                            let width = SIDE - 62;
                            c.fill(40, y + SIDE_ROW - 4, width, 2, ui::BORDER);
                            let used = used_width(free, total, width);
                            c.fill(40, y + SIDE_ROW - 4, used, 2, if used * 10 > width * 9 { ui::WARN } else { ui::DIM });
                        }
                    }
                    if matches!(row, Side::Stick(_)) {
                        // Eject: a triangle on a bar.
                        let ex = SIDE - 24;
                        for k in 0..5 {
                            c.fill(ex + 5 - k, y + 6 + k, 2 * k + 2, 1, ui::TEXT);
                        }
                        c.fill(ex, y + 13, 12, 2, ui::TEXT);
                    }
                }
            }
        }
        // The toolbar.
        c.fill(0, 0, w, TOOL_H, ui::BAR);
        c.fill(0, TOOL_H - 1, w, 1, ui::BACK);
        let t = self.toolbar();
        for r in t.nav.iter().chain(&t.views).chain([&t.find]).copied().chain(self.crumb_rects().into_iter().map(|c| c.0)) {
            ui::spot(r, ui::Cursor::Hand);
        }
        let can = [!self.tab().past.is_empty(), !self.tab().future.is_empty(), dir.parent().is_some(), true];
        for (k, r) in t.nav.iter().enumerate() {
            ui::button(c, *r, "", ui::BUTTON);
            let colour = if can[k] { ui::TEXT } else { ui::DIM };
            match k {
                0 => arrow(c, *r, -1, colour),
                1 => arrow(c, *r, 1, colour),
                2 => arrow(c, *r, 0, colour),
                _ => house(c, *r, colour),
            }
        }
        match &self.typing {
            Typing::Location(text) => {
                let r = t.path;
                c.fill(r.x, r.y + 2, r.w, r.h - 4, ui::FIELD);
                c.fill(r.x, r.y + r.h - 4, r.w, 2, ui::ACCENT);
                let shown: String = format!("{}_", text);
                let room = ((r.w - 12) / gw).max(4) as usize;
                let tail: String = shown.chars().skip(shown.chars().count().saturating_sub(room)).collect();
                c.text(r.x + 6, r.y + 6, &tail, ui::TEXT);
            }
            _ => {
                let rects = self.crumb_rects();
                let last = rects.len().saturating_sub(1);
                for (k, (r, name, _)) in rects.into_iter().enumerate() {
                    ui::button(c, r, &ui::clip(&name, ((r.w - 12) / gw).max(1) as usize), if k == last { ui::ACCENT } else { ui::BUTTON });
                }
            }
        }
        if let Some(r) = t.search {
            c.fill(r.x, r.y, r.w, r.h, ui::FIELD);
            let focused = matches!(self.typing, Typing::Search);
            if focused {
                c.fill(r.x, r.y + r.h - 2, r.w, 2, ui::ACCENT);
            }
            let text = &self.tab().search;
            let shown = if text.is_empty() && !focused { "Search".to_string() } else { format!("{}{}", text, if focused { "_" } else { "" }) };
            c.text(r.x + 6, r.y + 4, &ui::clip(&shown, ((r.w - 12) / gw) as usize), if text.is_empty() && !focused { ui::DIM } else { ui::TEXT });
        }
        for (k, r) in t.views.iter().enumerate() {
            let on = [View::Icons, View::List, View::Compact][k] == self.view;
            ui::button(c, *r, "", if on { ui::ACCENT } else { ui::BUTTON });
            let (x, y) = (r.x + 8, r.y + 7);
            match k {
                0 => {
                    for (a, b) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                        c.fill(x + a, y + b, 6, 6, ui::TEXT);
                    }
                }
                1 => {
                    for b in [0, 5, 10] {
                        c.fill(x, y + b, 14, 2, ui::TEXT);
                    }
                }
                _ => {
                    for (a, b) in [(0, 0), (0, 5), (0, 10), (8, 0), (8, 5), (8, 10)] {
                        c.fill(x + a, y + b, 6, 2, ui::TEXT);
                    }
                }
            }
        }
        ui::button(c, t.find, "", if t.search.is_some() { ui::ACCENT } else { ui::BUTTON });
        // A magnifying glass.
        let (gx, gy) = (t.find.x + 8, t.find.y + 6);
        c.fill(gx + 2, gy, 6, 2, ui::TEXT);
        c.fill(gx + 2, gy + 8, 6, 2, ui::TEXT);
        c.fill(gx, gy + 2, 2, 6, ui::TEXT);
        c.fill(gx + 8, gy + 2, 2, 6, ui::TEXT);
        for k in 0..5 {
            c.fill(gx + 9 + k, gy + 9 + k, 2, 2, ui::TEXT);
        }
        // The status bar with the zoom.
        let sy = h - STATUS_H;
        c.fill(0, sy, w, STATUS_H, ui::BAR);
        let status = match &self.typing {
            Typing::Rename(..) => "Type the new name, then Enter (Esc cancels)".to_string(),
            Typing::Location(_) => "Type a folder, then Enter (Esc cancels)".to_string(),
            _ => self.status(),
        };
        // Work going on takes the bar: how far it is, and a way to stop it.
        if let Some(job) = &self.job {
            if let Some(part) = job.part() {
                c.fill(0, sy, (w as f64 * part) as i32, 3, ui::ACCENT);
            }
            c.text(10, sy + 6, &ui::clip(&job.line(), ((w - 100) / gw).max(4) as usize), ui::TEXT);
            ui::button(c, self.cancel_rect(), "Cancel", ui::BUTTON);
        }
        if self.job.is_none() {
            let show_empty = self.in_trash() && !self.entries.is_empty();
            let reserve = if show_empty { 270 } else { 160 };
            c.text(10, sy + 5, &ui::clip(&status, ((w - reserve) / gw).max(4) as usize), ui::TEXT);
            if show_empty {
                let er = self.empty_trash_rect();
                ui::button(c, er, "Empty Trash", ui::WARN);
                ui::spot(er, ui::Cursor::Hand);
            }
            let [minus, plus] = self.zoom_rects();
            c.text(minus.x + 7, sy + 5, "-", ui::TEXT);
            c.text(plus.x + 7, sy + 5, "+", ui::TEXT);
            let (tx, tw) = (minus.x + minus.w + 6, plus.x - minus.x - minus.w - 12);
            c.fill(tx, sy + 12, tw, 2, ui::BUTTON);
            let knob = tx + (self.zoom - 1) * (tw - 8) / 3;
            c.fill(knob, sy + 7, 8, 12, ui::TEXT);
        }
        let rows = self.entries.len().div_ceil(self.columns());
        let track = Rect { x: w - ui::SCROLL_W, y: self.content_top(), w: ui::SCROLL_W, h: h - STATUS_H - self.content_top() };
        self.bar = ui::Scrollbar { track, total: rows, shown: self.rows_shown(), top: self.tab().top };
        self.bar.draw(c);
        // Menus and dialogs on top.
        if let (Some(r), Some(p)) = (self.popup_rect(), &self.popup) {
            c.fill(r.x - 1, r.y - 1, r.w + 2, r.h + 2, ui::BUTTON);
            c.fill(r.x, r.y, r.w, r.h, ui::BACK);
            let mut y = r.y + 4;
            for item in &p.items {
                match item {
                    Some(d) => {
                        c.text(r.x + 12, y + 3, &d.label(self), ui::TEXT);
                        y += MENU_ROW;
                    }
                    None => {
                        c.fill(r.x + 8, y + 4, r.w - 16, 1, ui::BUTTON);
                        y += 9;
                    }
                }
            }
        }
        if let Some(look) = &self.preview {
            look.draw(c);
        }
        if let Some(b) = &mut self.archive {
            b.draw(c);
        }
        if let Some(lines) = &self.properties {
            let r = Rect { x: w / 2 - 210, y: h / 2 - 120, w: 420, h: 240 };
            c.fill(r.x - 1, r.y - 1, r.w + 2, r.h + 2, ui::BUTTON);
            c.fill(r.x, r.y, r.w, r.h, ui::BACK);
            c.fill(r.x, r.y, r.w, 30, ui::BAR);
            c.text(r.x + 14, r.y + 7, "Properties", ui::TEXT);
            for (i, line) in lines.iter().enumerate() {
                c.text(r.x + 14, r.y + 42 + i as i32 * (GLYPH_H + 5), &ui::clip(line, ((r.w - 28) / gw) as usize), ui::TEXT);
            }
            c.text(r.x + 14, r.y + r.h - 24, "click or Esc to close", ui::DIM);
        }
        self.draw_drop(c);
    }

    fn modifiers(&mut self, mods: u32) {
        self.mods = mods;
    }

    fn motion(&mut self, x: i32, y: i32) {
        if let Some(grab) = self.grab {
            let top = self.bar.top_at(y, grab);
            self.tab_mut().top = top;
            return;
        }
        self.drag_motion(x, y);
    }

    fn release(&mut self, _x: i32, _y: i32) {
        self.grab = None;
        self.drag_release();
    }

    /// Closing while work goes on stops it, and asks first.
    fn may_close(&mut self) -> bool {
        let Some(job) = self.job.as_mut().filter(|j| !j.finished()) else { return true };
        if !self.close_warned {
            (self.close_warned, self.message) = (true, String::new());
            if let Ok(mut n) = job.progress.current.lock() {
                *n = "close again to cancel".into();
            }
            return false;
        }
        // Waited for, so that no half of a file is left.
        job.cancel();
        job.end();
        true
    }

    fn take_drag(&mut self) -> Option<Vec<(String, Vec<u8>)>> {
        Files::take_drag(self)
    }

    fn drag_done(&mut self) {
        Files::drag_done(self);
    }

    fn drag_over(&mut self, x: i32, y: i32, mimes: &[String]) -> Option<String> {
        self.drop_over(x, y, mimes)
    }

    fn drag_left(&mut self) {
        self.drop_left();
    }

    fn dropped(&mut self, x: i32, y: i32, _mime: &str, data: &[u8], moving: bool) {
        self.drop_in(x, y, data, moving);
    }

    fn key(&mut self, p: Press) {
        let bytes = bytes_for(p.code, p.mods, p.locked, false);
        // A paste waits for R, S or K.
        if self.conflict.is_some() {
            let key = if p.code == 1 { 27 } else { bytes.first().copied().unwrap_or(0) };
            return self.answer_conflict(key);
        }
        let (ctrl, shift, alt) = (p.mods & 4 != 0, p.mods & 1 != 0, p.mods & 8 != 0);
        if let Some(b) = &mut self.archive {
            let act = b.key(p.code as u16, ctrl, shift);
            return self.archive_act(act);
        }
        // Space and Esc close the Quick Look; any other key does its work too.
        if self.preview.take().is_some() && matches!(p.code, 57 | 1) {
            return;
        }
        if self.properties.take().is_some() || (self.popup.take().is_some() && bytes == [0x1b]) {
            return;
        }
        if !matches!(self.typing, Typing::None) {
            // Ctrl+F leaves the search, or moves into it; other Ctrl keys still work.
            if !(ctrl && matches!(p.code, 33 | 38 | 20 | 17)) {
                return self.typed(&bytes, ctrl && p.code == 47);
            }
            if matches!(self.typing, Typing::Search) && p.code == 33 {
                self.typing = Typing::None;
                return;
            }
            self.typing = Typing::None;
        }
        self.message.clear();
        if ctrl {
            match p.code {
                46 => self.act(Do::Copy),
                45 => self.act(Do::Cut),
                47 => self.act(Do::Paste),
                30 => self.act(Do::SelectAll),
                35 => self.act(Do::Hidden),
                38 => self.typing = Typing::Location(self.dir().display().to_string()),
                33 => self.typing = Typing::Search,
                20 => self.new_tab(self.dir()),
                17 => self.close_tab(self.active),
                15 => self.switch((self.active + if shift { self.tabs.len() - 1 } else { 1 }) % self.tabs.len()),
                32 => self.act(Do::AddBookmark(self.dir())),
                44 => self.history_step(false),
                21 => self.history_step(true),
                49 if shift => self.act(Do::NewFolder),
                2 => { self.view = View::Icons; save_view(&self.home, self.view); }
                3 => { self.view = View::List; save_view(&self.home, self.view); }
                4 => { self.view = View::Compact; save_view(&self.home, self.view); }
                13 | 78 => self.set_zoom(1),
                12 | 74 => self.set_zoom(-1),
                11 => self.zoom = 2,
                _ => {}
            }
            self.follow();
            return;
        }
        if alt {
            match p.code {
                105 => self.back(),
                106 => self.forward(),
                103 => self.up(),
                102 => self.go(self.home.clone(), true),
                _ => {}
            }
            return;
        }
        let columns = self.columns();
        let last = self.entries.len().saturating_sub(1);
        let cursor = self.tab().cursor;
        let to = match p.code {
            103 => Some(cursor.saturating_sub(columns)),
            108 => Some((cursor + columns).min(last)),
            105 => Some(cursor.saturating_sub(1)),
            106 => Some((cursor + 1).min(last)),
            104 => Some(cursor.saturating_sub(columns * self.rows_shown())),
            109 => Some((cursor + columns * self.rows_shown()).min(last)),
            102 => Some(0),
            107 => Some(last),
            _ => None,
        };
        if let Some(to) = to {
            self.tab_mut().cursor = to;
            if !shift {
                self.chosen.clear();
            }
            if !self.entries.is_empty() {
                self.chosen.insert(to);
            }
            self.follow();
            return;
        }
        match (p.code, bytes.as_slice()) {
            (57, _) => self.quick_look(),
            (28, _) | (96, _) if alt => self.act(Do::Properties),
            (28, _) | (96, _) => self.act(Do::Open),
            (14, _) => self.up(),
            (60, _) if self.chosen.len() > 1 => self.typing = Typing::Batch("Item #".into()),
            (60, _) => self.act(Do::Rename),
            (63, _) => self.reload(),
            (111, _) if shift || self.in_trash() => self.act(Do::Delete),
            (111, _) => self.act(Do::Trash),
            (1, _) => {
                self.chosen.clear();
                if let Some(f) = self.finder.as_ref().filter(|f| f.running()) {
                    f.stop();
                } else if !self.tab().search.is_empty() {
                    self.tab_mut().search.clear();
                    self.reload();
                }
            }
            (_, [b]) if b.is_ascii_graphic() => {
                // Typing a letter jumps to the next name that starts with it.
                let want = (*b as char).to_ascii_lowercase();
                let n = self.entries.len();
                if let Some(i) = (1..=n).map(|k| (cursor + k) % n).find(|&i| self.entries[i].name.to_lowercase().starts_with(want)) {
                    self.select_only(i);
                }
            }
            _ => {}
        }
    }

    fn click(&mut self, x: i32, y: i32, double: bool) {
        if let Some(b) = &mut self.archive {
            let act = b.click(x, y, double, self.size);
            return self.archive_act(act);
        }
        if self.preview.take().is_some() || self.properties.take().is_some() {
            return;
        }
        if self.popup.is_some() {
            let chosen = self.popup_hit(x, y);
            self.popup = None;
            if let Some(d) = chosen {
                self.act(d);
            }
            return;
        }
        if let Some(grab) = self.bar.press(x, y) {
            self.grab = Some(grab);
            let top = self.bar.top_at(y, grab);
            self.tab_mut().top = top;
            return;
        }
        let typing_search = matches!(self.typing, Typing::Search);
        if !typing_search {
            self.typing = Typing::None;
        }
        self.message.clear();
        if y < TOOL_H {
            let t = self.toolbar();
            if let Some(k) = t.nav.iter().position(|r| r.has(x, y)) {
                self.typing = Typing::None;
                return match k {
                    0 => self.back(),
                    1 => self.forward(),
                    2 => self.up(),
                    _ => self.go(self.home.clone(), true),
                };
            }
            if let Some(k) = t.views.iter().position(|r| r.has(x, y)) {
                self.view = [View::Icons, View::List, View::Compact][k];
                save_view(&self.home, self.view);
                // Chosen by hand: it stays after a search too.
                self.view_before = None;
                self.tab_mut().top = 0;
                return self.follow();
            }
            if t.find.has(x, y) {
                if t.search.is_some() {
                    self.typing = Typing::None;
                    self.tab_mut().search.clear();
                    self.reload();
                } else {
                    self.typing = Typing::Search;
                }
                return;
            }
            if t.search.is_some_and(|r| r.has(x, y)) {
                self.typing = Typing::Search;
                return;
            }
            self.typing = Typing::None;
            if let Some((_, _, path)) = self.crumb_rects().into_iter().find(|(r, _, _)| r.has(x, y)) {
                return self.go(path, true);
            }
            if t.path.has(x, y) {
                // The empty part of the path bar: type a place.
                self.typing = Typing::Location(self.dir().display().to_string());
            }
            return;
        }
        if typing_search {
            self.typing = Typing::None;
        }
        if self.tabs.len() > 1 && y < TOOL_H + TAB_H {
            if let Some(i) = self.tab_rects().iter().position(|r| r.has(x, y)) {
                let r = self.tab_rects()[i];
                if x >= r.x + r.w - 24 {
                    self.close_tab(i);
                } else {
                    self.switch(i);
                }
            }
            return;
        }
        if y >= self.size.1 - STATUS_H {
            if let Some(job) = &self.job {
                if self.cancel_rect().has(x, y) {
                    job.cancel();
                }
                return;
            }
            if self.in_trash() && !self.entries.is_empty() && self.empty_trash_rect().has(x, y) {
                self.act(Do::EmptyTrash);
                return;
            }
            let [minus, plus] = self.zoom_rects();
            if minus.has(x, y) {
                self.set_zoom(-1);
            } else if plus.has(x, y) {
                self.set_zoom(1);
            }
            return;
        }
        if x < SIDE {
            let Some(row) = self.side_at(y) else { return };
            let Some(path) = Self::side_path(&row) else { return };
            if matches!(row, Side::Stick(_)) && x >= SIDE - 30 {
                self.eject(&path);
            } else {
                self.go(path, true);
            }
            return;
        }
        self.click_content(x, y, double);
    }

    fn menu(&mut self, x: i32, y: i32) {
        (self.properties, self.typing) = (None, Typing::None);
        self.popup = None;
        if y < self.top() || y >= self.size.1 - STATUS_H {
            return;
        }
        let items = if x < SIDE {
            match self.side_at(y) {
                Some(Side::Bookmark(p)) => vec![Some(Do::Go(p.clone())), Some(Do::OpenTab(p.clone())), None, Some(Do::RemoveBookmark(p))],
                Some(Side::Stick(s)) => {
                    let p = Path::new("/media").join(s);
                    vec![Some(Do::Go(p.clone())), Some(Do::OpenTab(p.clone())), None, Some(Do::Eject(p))]
                }
                Some(row @ Side::Place(..)) => {
                    let p = Self::side_path(&row).unwrap_or_default();
                    vec![Some(Do::Go(p.clone())), Some(Do::OpenTab(p.clone())), Some(Do::AddBookmark(p))]
                }
                _ => return,
            }
        } else {
            match self.at(x, y) {
                Some(i) => {
                    if !self.chosen.contains(&i) {
                        self.select_only(i);
                    }
                    self.item_menu(i)
                }
                None => {
                    self.chosen.clear();
                    self.background_menu()
                }
            }
        };
        self.popup = Some(Popup { x, y, items });
    }

    fn navigate(&mut self, forward: bool) {
        (self.popup, self.typing) = (None, Typing::None);
        if forward {
            self.forward();
        } else {
            self.back();
        }
    }

    fn scroll(&mut self, steps: i32) {
        if let Some(b) = &mut self.archive {
            return b.scroll(steps);
        }
        self.popup = None;
        if self.mods & 4 != 0 {
            return self.set_zoom(-steps.signum());
        }
        let rows = self.entries.len().div_ceil(self.columns());
        let step = if self.view == View::Icons { 1 } else { 3 };
        let most = rows.saturating_sub(self.rows_shown()) as i64;
        let before = self.tab().top as i64;
        let top = (before + (steps * step) as i64).clamp(0, most);
        let row = self.cell_size().1;
        self.glide.moved((top - before) as i32 * row);
        self.tab_mut().top = top as usize;
    }
}
