//! What the panel controls: volume, brightness, network, notices and starting programs.

use super::*;

impl State {
    /// Give a media key to the media player's window, unless a browser has the keyboard.
    /// False when it is to take the ordinary way.
    pub(super) fn media_key(&mut self, code: u32) -> bool {
        let focused = self.windows.iter().find(|w| self.focus.as_ref() == Some(&w.surface));
        if focused.is_some_and(|w| w.title.ends_with("Chromium") || w.title.ends_with("Google Chrome")) {
            return false;
        }
        let Some(player) = self.windows.iter().find(|w| w.title.ends_with("Media player")).map(|w| w.surface.clone()) else {
            return false;
        };
        let (serial, time) = (self.serial(), self.time());
        for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&player.id())) {
            k.key(serial, time, code, wl_keyboard::KeyState::Pressed);
            k.key(serial, time, code, wl_keyboard::KeyState::Released);
        }
        true
    }

    /// The menu's entries that match what was typed.
    pub(super) fn popup_rect(&self, p: Popup) -> ui::Rect {
        let (w, _) = self.screen;
        let top = self.floor();
        let classic = match p {
            Popup::Calendar(..) => ui::Rect { x: w - 274, y: top - 6 - clocktools::POPUP_H, w: 268, h: clocktools::POPUP_H },
            Popup::Volume(..) => ui::Rect { x: (w - self.link_w() - SOUND_W - 110).max(0), y: top - 140, w: 260, h: 134 },
            Popup::Network => {
                let h = NET_ACTIONS + 2 * POP_ROW + 6;
                ui::Rect { x: (w - NET_W - 6).max(0), y: (top - h - 6).max(0), w: NET_W, h }
            }
            Popup::Desktop(x, y) => {
                let (mw, mh) = (220, DESKTOP_MENU.len() as i32 * ITEM_H + 8);
                ui::Rect { x: x.min(w - mw - 2), y: y.min(top - mh - 2), w: mw, h: mh }
            }
            Popup::Notes => {
                let rows = (self.history.len() as i32).clamp(1, NOTE_ROWS);
                let h = NOTE_LIST + rows * POP_ROW + 6 + POP_ROW + 8;
                ui::Rect { x: (w - NOTE_W - 6).max(0), y: (top - h - 6).max(0), w: NOTE_W.min(w), h }
            }
            Popup::Clips => return self.clips_rect(),
            Popup::Pin(target, x, y) => {
                let (mw, mh) = (220, self.pin_items(target).len() as i32 * ITEM_H + 8);
                return ui::Rect { x: x.min(w - mw - 2).max(0), y: (y - mh - 2).max(0), w: mw, h: mh };
            }
            Popup::Task(_, x) => return self.task_menu_rect(x),
            Popup::Quick(..) => return self.quick_rect(),
            Popup::Search => return self.search_rect(),
            Popup::Power => {
                let (mw, mh) = (220, POWER_MENU.len() as i32 * ITEM_H + 8);
                ui::Rect { x: (w - mw) / 2, y: (self.screen.1 - mh) / 2, w: mw, h: mh }
            }
        };
        if !self.is_modern() {
            return classic;
        }
        // Under the top bar: what belongs to the clock in the middle, the rest at the right.
        match p {
            Popup::Power | Popup::Task(..) | Popup::Quick(..) | Popup::Search => classic,
            Popup::Desktop(..) => ui::Rect { y: classic.y.max(PANEL_H), ..classic },
            Popup::Calendar(..) | Popup::Notes => ui::Rect { x: (w - classic.w) / 2, y: PANEL_H + 6, ..classic },
            _ => ui::Rect { y: PANEL_H + 6, ..classic },
        }
    }

    /// The do-not-disturb switch and the "Clear all" button of the notifications popup `r`.
    pub(super) fn notes_buttons(&self, r: ui::Rect) -> (ui::Rect, ui::Rect) {
        let quiet = ui::Rect { x: r.x + r.w - 196, y: r.y + 6, w: 184, h: POP_ROW };
        let clear = ui::Rect { x: r.x + 12, y: r.y + r.h - POP_ROW - 8, w: 120, h: POP_ROW };
        (quiet, clear)
    }

    /// Open the notifications: the newest at the top, and the bell's dot goes out.
    pub(super) fn open_notes(&mut self) {
        self.history.seen();
        self.notes_top = 0;
        self.popup = Some(Popup::Notes);
    }

    /// A click inside an open popup.
    pub(super) fn popup_click(&mut self, p: Popup, x: i32, y: i32) {
        let r = self.popup_rect(p);
        match p {
            Popup::Calendar(year, month) => {
                // The arrows beside the month's name.
                let step = if y < r.y + 66 && y >= r.y + 38 {
                    if x < r.x + 40 { -1 } else if x >= r.x + r.w - 40 { 1 } else { 0 }
                } else {
                    0
                };
                let (year, month) = panel::next_month(year, month, step);
                self.popup = Some(Popup::Calendar(year, month));
                if let Some((_, act)) = clocktools::buttons(r).into_iter().find(|(b, _)| b.has(x, y)) {
                    self.ext.clock.act(act, Instant::now());
                }
            }
            Popup::Volume(level, muted) => {
                self.popup = Some(p);
                // The track with room above and below it: a finger is not a pixel.
                if y >= r.y + 36 && y < r.y + 84 {
                    let level = panel::slider_level(x, r.x + 20, r.w - 40);
                    self.popup = Some(Popup::Volume(level, muted));
                    // Following the finger until it lifts; the level is kept then.
                    self.sliding = true;
                    self.send_level(level);
                } else if mute_rect(r).has(x, y) {
                    self.set_volume(level, !muted);
                }
            }
            Popup::Network => {
                self.popup = Some(p);
                if y >= r.y + NET_HEAD && y < r.y + NET_LIST {
                    if x >= r.x + r.w - 120 {
                        self.wifi.start_scan();
                    }
                } else if y >= r.y + NET_LIST && y < r.y + NET_LIST + NET_ROWS * POP_ROW {
                    let row = ((y - r.y - NET_LIST) / POP_ROW) as usize;
                    let Some(name) = self.wifi.found.get(self.wifi.top + row).map(|f| f.name.clone()) else { return };
                    if self.wifi.current().as_deref() == Some(name.as_str()) {
                        self.wifi.message = format!("Already connected to {}", name);
                    } else if self.wifi.saved.contains(&name) {
                        self.wifi.prefer(&name);
                    } else {
                        // A new network needs its password typed: the Network application asks.
                        self.popup = None;
                        self.launch(&["network"]);
                    }
                } else if y >= r.y + NET_ACTIONS && y < r.y + NET_ACTIONS + 2 * POP_ROW {
                    self.popup = None;
                    if y < r.y + NET_ACTIONS + POP_ROW {
                        self.launch(&["network"]);
                    } else {
                        self.launch(&["settings", "Network"]);
                    }
                }
            }
            Popup::Desktop(..) => match (y - r.y - 4) / ITEM_H {
                0 => self.launch(&["term"]),
                1 => {
                    self.launch(&["new-folder"]);
                    self.notify("New folder made in your home".into());
                }
                2 => self.launch(&["settings", "Appearance"]),
                3 => self.launch(&["settings", "Screen"]),
                _ => {
                    (self.link, self.signal) = panel::link();
                    self.battery = panel::battery();
                }
            },
            Popup::Notes => {
                // Rows only show what came; the popup stays open for more reading.
                self.popup = Some(p);
                let (quiet, clear) = self.notes_buttons(r);
                if quiet.has(x, y) {
                    self.history.quiet = !self.history.quiet;
                } else if clear.has(x, y) && !self.history.is_empty() {
                    self.history.clear();
                    self.notes_top = 0;
                }
            }
            Popup::Clips => self.clips_click(x, y),
            Popup::Pin(target, ..) => {
                self.popup = None;
                self.pin_click(target, ((y - r.y - 4).max(0) / ITEM_H) as usize);
            }
            Popup::Task(id, _) => self.task_menu_click(id, r, y),
            Popup::Quick(..) => self.quick_click(p, x, y),
            Popup::Search => self.search_click(r, y),
            Popup::Power => {
                let item = POWER_MENU.get(((y - r.y - 4).max(0) / ITEM_H) as usize);
                self.popup = None;
                match item {
                    Some(&"Suspend") => self.suspend(),
                    Some(&"Restart") => self.choose(Choice::Restart),
                    Some(&"Shut down") => self.choose(Choice::ShutDown),
                    _ => {}
                }
            }
        }
    }

    /// Set the level while the slider is dragged: not saved yet, and at most every 60 ms
    /// so that a drag does not start a crowd of `sound` processes.
    pub(super) fn send_level(&mut self, level: u32) {
        self.slid = Instant::now();
        let level = level.to_string();
        if let Ok(child) = Command::new("/bin/sound").args(["volume", &level]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
            self.children.push(child);
        }
    }

    /// The pointer moved while the volume slider is held.
    pub(super) fn slide(&mut self) {
        let Some(Popup::Volume(old, muted)) = self.popup else {
            // Closed meanwhile (Esc): nothing to follow.
            self.sliding = false;
            return;
        };
        let r = self.popup_rect(Popup::Volume(old, muted));
        let level = panel::slider_level(self.pointer.0, r.x + 20, r.w - 40);
        self.popup = Some(Popup::Volume(level, muted));
        if level != old && self.slid.elapsed().as_millis() >= 60 {
            self.send_level(level);
        }
    }

    /// The slider let go: the level it ends on is set and kept.
    pub(super) fn slide_end(&mut self) {
        self.sliding = false;
        if let Some(Popup::Volume(level, muted)) = self.popup {
            self.set_volume(level, muted);
        }
    }

    /// Open the network popup: what is quick to read now, the scan in the background.
    pub(super) fn open_network(&mut self) {
        self.wifi.message.clear();
        self.wifi.top = 0;
        self.wifi.look();
        self.wifi.start_scan();
        self.popup = Some(Popup::Network);
    }

    /// The wheel over the panel's popups and its sound icon; false when it is for a window.
    pub(super) fn panel_wheel(&mut self, steps: i32) -> bool {
        if self.greeting() {
            return false;
        }
        let (x, y) = self.pointer;
        let w = self.screen.0;
        let step = |level: u32| (level as i32 - steps * 5).clamp(0, 100) as u32;
        match self.popup {
            Some(Popup::Volume(level, muted)) => self.set_volume(step(level), muted),
            Some(Popup::Clips) => self.clips_wheel(steps),
            Some(Popup::Network) if self.popup_rect(Popup::Network).has(x, y) => {
                let most = self.wifi.found.len().saturating_sub(NET_ROWS as usize) as i64;
                self.wifi.top = (self.wifi.top as i64 + steps as i64).clamp(0, most) as usize;
            }
            Some(Popup::Notes) if self.popup_rect(Popup::Notes).has(x, y) => {
                let most = self.history.len().saturating_sub(NOTE_ROWS as usize) as i64;
                self.notes_top = (self.notes_top as i64 + steps as i64).clamp(0, most) as usize;
            }
            // Over the speaker: read the level once; the popup it opens then keeps it.
            _ if self.on_bar(y) && x >= w - self.link_w() - SOUND_W - 6 && x < w - self.link_w() - 6 => {
                let (level, muted) = panel::volume().unwrap_or((0, false));
                self.set_volume(step(level), muted);
            }
            _ => return false,
        }
        true
    }

    /// Change the volume from the panel and keep it as the user's choice.
    pub(super) fn set_volume(&mut self, level: u32, muted: bool) {
        self.apply_volume(level, muted);
        self.popup = Some(Popup::Volume(level, muted));
    }

    /// A volume key: the new level shows in one pill at the bottom of the screen.
    pub(super) fn volume_key(&mut self, code: u32) {
        // While the pill shows, it knows the level better than the card does: the last
        // change may still be on its way there.
        let now = match self.osd {
            Some((Osd::Volume(level, muted), _)) => Some((level, muted)),
            _ => panel::volume(),
        };
        let Some(now) = now else {
            return self.flash("This sound card has no volume control".into());
        };
        let (level, muted) = volume_step(now, code);
        self.apply_volume(level, muted);
        if matches!(self.popup, Some(Popup::Volume(..))) {
            self.popup = Some(Popup::Volume(level, muted));
        }
        self.show_osd(Osd::Volume(level, muted));
    }

    pub(super) fn show_osd(&mut self, osd: Osd) {
        self.osd = Some((osd, Instant::now()));
        self.dirty = true;
    }

    pub(super) fn apply_volume(&mut self, level: u32, muted: bool) {
        let level_text = level.to_string();
        for args in [vec!["volume", level_text.as_str()], vec![if muted { "mute" } else { "unmute" }]] {
            if let Ok(child) = Command::new("/bin/sound").args(&args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
                self.children.push(child);
            }
        }
        self.launch(&["set-setting", "volume", &level_text]);
    }

    pub(super) fn launch(&mut self, args: &[&str]) {
        if args == ["logout"] {
            self.leave(leave::Leave::LogOut);
            return;
        }
        if args == ["quick"] {
            self.open_quick();
            return;
        }
        if args == ["snip"] {
            self.menu = false;
            self.selecting = Some(None);
            self.dirty = true;
            return;
        }
        if args == ["suspend"] {
            self.suspend();
            return;
        }
        if args == ["keepawake"] {
            self.awake = !self.awake;
            self.notify(if self.awake { "Keep awake is on: the screen will not lock or go dark by itself" } else { "Keep awake is off" }.into());
            return;
        }
        if args == ["restart"] {
            self.leave(leave::Leave::Restart);
            return;
        }
        if args == ["poweroff"] {
            self.leave(leave::Leave::ShutDown);
            return;
        }
        if args == ["lock"] {
            self.lock_screen();
            return;
        }
        if args == ["osk"] {
            self.osk_toggle();
            return;
        }
        // Add-ons take a while to show a window.
        let slow = match args {
            ["app", id, ..] => crate::apps::APPS.iter().find(|a| a.id == *id).map(|a| a.name.to_string()),
            ["chromium", ..] => Some("Chromium".into()),
            ["chrome", ..] => Some("Chrome".into()),
            ["browser", ..] => Some("the web browser".into()),
            _ => None,
        };
        let windows = self.windows.len();
        let Some(session) = &self.session else { return };
        if let Some(name) = slow {
            self.starting = Some((name, Instant::now(), windows));
            self.dirty = true;
        }
        match session.launch(args) {
            Ok(child) => {
                if self.pins.launched.len() == 64 {
                    self.pins.launched.remove(0);
                }
                self.pins.launched.push((child.id(), args.iter().map(|a| a.to_string()).collect()));
                self.children.push(child);
            }
            Err(e) => self.notify(format!("cannot start {}: {}", args[0], e)),
        }
    }

    /// A notification: kept for the bell's list, and shown in the corner for a few seconds
    /// unless the user asked not to be disturbed or the screen is locked (whoever stands at
    /// a locked screen should not read the session's messages).
    pub(super) fn notify(&mut self, text: String) {
        let time = if self.clock.is_empty() { "--:--" } else { self.clock.as_str() };
        self.history.push(time, &text);
        if self.popup == Some(Popup::Notes) {
            // Being looked at already: nothing unread.
            self.history.seen();
        }
        if !self.history.quiet && !self.screen_locked && self.fullscreen().is_none() {
            self.flash(text);
        }
        self.dirty = true;
    }

    /// A short notice in the corner that is not kept: the answer to a key just pressed
    /// (volume, brightness), which would only crowd the list of notifications.
    pub(super) fn flash(&mut self, text: String) {
        if self.notes.len() == 4 {
            self.notes.remove(0);
        }
        self.notes.push((text, Instant::now()));
        self.dirty = true;
    }

    /// Set the screen's brightness in percent; with `notice`, say so on the screen.
    pub(super) fn set_brightness(&mut self, percent: u32, notice: bool) {
        let Some(b) = &self.backlight else {
            if notice {
                self.flash("This screen has no brightness control".into());
            }
            return;
        };
        match b.set_percent(percent) {
            Ok(set) if notice => self.show_osd(Osd::Brightness(set)),
            Ok(_) => {}
            Err(e) => self.flash(format!("brightness: {}", e)),
        }
    }

    /// The brightness keys: one step, kept as the user's choice once the keys rest.
    pub(super) fn brightness_key(&mut self, up: bool) {
        let Some(now) = self.brightness_save.map(|s| s.0).or_else(|| self.backlight.as_ref().and_then(|b| b.percent())) else {
            return self.set_brightness(0, true);
        };
        let next = light::step(now, up);
        self.set_brightness(next, true);
        self.brightness_save = Some((next, Instant::now()));
    }

    /// The night light from the settings and the time of day; the frame is drawn again
    /// when it changes, since the filter is applied as the frame goes to the screen.
    pub(super) fn read_night_light(&mut self) {
        let home = self.session.as_ref().map(|s| s.user.home.clone());
        let value = |key| setting(home.as_deref(), key).unwrap_or_default();
        let minute = light::minute_of(&self.clock);
        let mut accent = value("accent=");
        // "auto" follows the wallpaper; what it is now is kept for the other programs.
        if accent == "auto" || accent.starts_with("auto:") {
            let now = self.backdrop.accent();
            if home.is_some() && now != accent && now != "auto" {
                self.helper(&["save-accent", &now]);
                accent = now;
            }
        }
        if crate::theme::apply(&value("theme="), &accent, &value("daylight="), minute) {
            self.dirty = true;
        }
        let warm = light::night_filter_at(&value("nightlight="), &value("nightlight-strength="), minute, crate::theme::day(&value("daylight=")));
        if warm != self.warm {
            self.warm = warm;
            self.dirty = true;
        }
    }
}
