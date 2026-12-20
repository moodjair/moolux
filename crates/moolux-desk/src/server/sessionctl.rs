//! Logging in and out, locking, suspending and screenshots.

use super::*;

impl State {
    pub(super) fn log_in(&mut self, user: moolux_users::User) {
        let name = user.name.clone();
        match Session::open(user) {
            Ok(s) => {
                // Many microphones start shut, and the sound chip asleep.
                if let Ok(child) = Command::new("/bin/sound").arg("mic").stderr(std::process::Stdio::null()).spawn() {
                    self.children.push(child);
                }
                // Cards start silent: set the user's volume.
                let volume = setting(Some(&s.user.home), "volume=").unwrap_or_else(|| "70".into());
                if let Ok(child) = Command::new("/bin/sound").args(["volume", &volume]).stderr(std::process::Stdio::null()).spawn() {
                    self.children.push(child);
                }
                // The brightness the user chose last time; the night light follows their settings.
                let brightness = setting(Some(&s.user.home), "brightness=").and_then(|v| v.trim().parse().ok());
                let layout = setting(Some(&s.user.home), "layout=").unwrap_or_default();
                let pinned = setting(Some(&s.user.home), "pinned=");
                self.session = Some(s);
                self.load_pins(pinned);
                self.set_layout(&layout);
                if let Some(percent) = brightness {
                    self.set_brightness(percent, false);
                }
                self.read_night_light();
                self.notify(format!("Welcome, {}", name));
                // Once per user: the welcome wizard, until it has been finished or closed.
                let home = self.session.as_ref().map(|s| s.user.home.clone());
                if home.as_ref().is_some_and(|h| crate::welcome::needed(setting(Some(h), "welcome=").as_deref())) {
                    self.launch(&["welcome"]);
                }
                self.ext.shortcuts = crate::shortcuts::parse(&home.as_ref().and_then(|h| setting(Some(h), "shortcuts=")).unwrap_or_default());
                // What Settings -> Startup lists.
                if let Some(h) = &home {
                    for name in settings::startup_list(&setting(Some(h), "startup=").unwrap_or_default()) {
                        self.launch(&[name]);
                    }
                }
            }
            Err(e) => self.notify(format!("cannot log in: {}", e)),
        }
        self.dirty = true;
    }

    pub(super) fn lock_screen(&mut self) {
        self.ext.desks.switching = None;
        let Some(user) = self.session.as_ref().map(|s| s.user.clone()) else { return };
        if !moolux_users::has_password(&user.name) {
            self.notify(format!("{} has no password: nothing would be locked (passwd {})", user.name, user.name));
            return;
        }
        self.greeter = Greeter::lock(user);
        self.focus_on(None);
        // Nothing of the lock, or of what is typed there, is recorded.
        self.stop_recording();
        (self.screen_locked, self.menu, self.drag, self.resize, self.held, self.selecting, self.shot, self.dirty) = (true, false, None, None, false, None, None, true);
        self.notes.clear();
    }

    /// Whether the login screen or the lock has the keyboard and mouse.
    pub(super) fn greeting(&self) -> bool {
        self.session.is_none() || self.screen_locked
    }

    /// Hand the picture to a helper of the user's, which writes it into their folder.
    pub(super) fn save_shot(&mut self, c: &Canvas, r: ui::Rect) {
        let Some(session) = &self.session else { return };
        let (x, y) = (r.x.clamp(0, c.w - 1), r.y.clamp(0, c.h - 1));
        let (w, h) = (r.w.min(c.w - x).max(1), r.h.min(c.h - y).max(1));
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            for p in &c.px[(row * c.w + x) as usize..(row * c.w + x + w) as usize] {
                data.extend_from_slice(&p.to_le_bytes());
            }
        }
        if !self.greeting() {
            let (pixels, inbox) = (data.clone(), self.ext.image_inbox.clone());
            std::thread::spawn(move || {
                if let Some(png) = shot_png(&pixels, w as u32, h as u32) {
                    if let Ok(mut inbox) = inbox.lock() {
                        *inbox = Some(png);
                    }
                }
            });
        }
        match session.command(&["save-png", &w.to_string(), &h.to_string()]).stdin(std::process::Stdio::piped()).spawn() {
            Ok(mut child) => {
                if let Some(mut pipe) = child.stdin.take() {
                    std::thread::spawn(move || std::io::Write::write_all(&mut pipe, &data));
                }
                self.children.push(child);
            }
            Err(e) => self.notify(format!("screenshot: {}", e)),
        }
    }

    pub(super) fn log_out(&mut self) {
        self.stop_recording();
        for mut child in self.children.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.media.release();
        crate::session::give_sound(0, 0);
        moolux_users::sessions::end(std::process::id());
        if let Some(s) = &self.session {
            moolux_vault::keyring::lock(&moolux_vault::keyring::Paths::of(&s.user.home, s.user.uid));
        }
        self.session = None;
        self.awake = false;
        self.screen_locked = false;
        self.notes.clear();
        // The next one to log in does not read this user's messages.
        self.history = history::History::default();
        self.brightness_save = None;
        self.read_night_light();
        // The next one to log in must not see what this user copied.
        self.ext.clips.clear();
        (self.menu, self.drag, self.resize, self.held, self.dirty) = (false, None, None, false, true);
        // With only an open root account there is nothing to log in to.
        let alone = moolux_users::root_is_open() && moolux_users::accounts().len() == 1;
        if !self.boot || alone {
            self.quit = true;
        }
        self.greeter = Greeter::new();
    }

    /// Lock, then put the machine to sleep: a moment later, so the lock is what is on the
    /// screen when it wakes.
    pub(super) fn suspend(&mut self) {
        if self.session.is_some() && !self.screen_locked {
            self.lock_screen();
        }
        self.popup = None;
        self.sleep_at = Some(Instant::now() + Duration::from_millis(700));
        self.dirty = true;
    }

    pub(super) fn choose(&mut self, choice: Choice) {
        self.dirty = true;
        match choice {
            Choice::None => {}
            Choice::Login(user) if self.screen_locked => {
                // Only the one who locked it opens it again.
                if self.session.as_ref().is_some_and(|s| s.user.uid == user.uid) {
                    (self.screen_locked, self.last_input) = (false, Instant::now());
                    let current = self.ext.desks.current;
                    let top = self.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
                    self.focus_on(top);
                }
            }
            Choice::Login(user) => self.log_in(user),
            Choice::Restart => self.leave(leave::Leave::Restart),
            Choice::ShutDown => self.leave(leave::Leave::ShutDown),
            Choice::Console => self.quit = true,
        }
    }
}

/// The PNG of a screenshot for the clipboard, from the canvas pixels (stored as blue, green,
/// red, unused).
fn shot_png(pixels: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    if pixels.len() != w as usize * h as usize * 4 {
        return None;
    }
    let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let mut png = Vec::new();
    moolux_picture::encode_png(&mut png, w, h, &rgb).ok().map(|_| png)
}

#[cfg(test)]
mod shot_tests {
    use super::*;

    #[test]
    fn a_screenshot_reaches_the_clipboard_as_a_png_with_the_right_colors() {
        // Two pixels, the canvas way (B, G, R, unused): pure red, then pure blue.
        let png = shot_png(&[0, 0, 255, 0, 255, 0, 0, 0], 2, 1).unwrap();
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G'], "what a client asking for image/png gets");
        let picture = moolux_picture::decode_bytes(&png).unwrap();
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(picture.rgb, [255, 0, 0, 0, 0, 255], "red stays red, blue stays blue");
    }

    #[test]
    fn a_picture_whose_size_does_not_match_its_pixels_is_not_made() {
        assert!(shot_png(&[0; 7], 2, 1).is_none());
    }
}
