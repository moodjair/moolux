//! "MooLux Update Available": once a day the desktop runs `moolux update check --cache`,
//! which leaves what it found in `/run/moolux.update` (and removes the file when the system
//! is up to date). A found update is announced once in the notifications, and stays as a
//! small notice in the corner that opens Settings -> Update.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::State;
use crate::canvas::{text_width, Canvas};
use crate::ui::{self, Rect};

const FILE: &str = "/run/moolux.update";
const TEXT: &str = "MooLux Update Available";
/// The first check comes a few minutes after the desktop started, then one a day.
const FIRST: Duration = Duration::from_secs(180);
const EVERY: Duration = Duration::from_secs(24 * 3600);
const LOOK: Duration = Duration::from_secs(5);

pub struct UpdateNote {
    started: Instant,
    checked: Option<Instant>,
    looked: Option<Instant>,
    /// What the cache file says now.
    found: Option<String>,
    /// Announced in the notifications already.
    announced: Option<String>,
    /// Put aside with the cross: not shown again until a different update is found.
    dismissed: Option<String>,
}

impl Default for UpdateNote {
    fn default() -> UpdateNote {
        UpdateNote { started: Instant::now(), checked: None, looked: None, found: None, announced: None, dismissed: None }
    }
}

/// The one line of the cache file, when it is fit to be shown.
pub fn found(text: &str) -> Option<String> {
    let line = text.lines().next()?.trim();
    (!line.is_empty() && line.len() < 200 && !line.chars().any(char::is_control)).then(|| line.to_string())
}

/// Whether a check is due: `since_start` is the age of the desktop, `since_check` the time
/// since the last check (None: not yet checked).
pub fn check_due(since_start: Duration, since_check: Option<Duration>) -> bool {
    match since_check {
        None => since_start >= FIRST,
        Some(t) => t >= EVERY,
    }
}

impl State {
    pub(super) fn update_tick(&mut self) {
        // Only an installed system updates itself; the live session runs from the media.
        if self.session.is_none() || crate::installer::live() {
            return;
        }
        let note = &mut self.ext.update;
        if check_due(note.started.elapsed(), note.checked.map(|t| t.elapsed())) {
            note.checked = Some(Instant::now());
            if let Ok(child) = Command::new("/bin/moolux").args(["update", "check", "--cache"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                self.children.push(child);
            }
        }
        let note = &mut self.ext.update;
        if note.looked.is_some_and(|t| t.elapsed() < LOOK) {
            return;
        }
        note.looked = Some(Instant::now());
        let now = std::fs::read_to_string(FILE).ok().and_then(|t| found(&t));
        if note.found != now {
            note.found = now.clone();
            self.dirty = true;
        }
        if let Some(line) = now.filter(|l| note.announced.as_ref() != Some(l)) {
            note.announced = Some(line.clone());
            self.notify(format!("{}: {}. Open Settings > Update", TEXT, line));
        }
    }

    /// Where the notice is, under the toasts (and the Wi-Fi sign-in notice); `None` when
    /// there is nothing to show.
    fn update_rect(&self) -> Option<Rect> {
        let note = &self.ext.update;
        if note.found.is_none() || note.found == note.dismissed || self.greeting() || self.fullscreen().is_some() {
            return None;
        }
        let width = text_width(TEXT) + 56;
        let below = if self.portal_shown() { 44 } else { 0 };
        Some(Rect { x: self.screen.0 - width - 12, y: self.top_inset() + 12 + self.notes.len() as i32 * 44 + below, w: width, h: 36 })
    }

    pub(super) fn update_click(&mut self, x: i32, y: i32) -> bool {
        let Some(r) = self.update_rect().filter(|r| r.has(x, y)) else { return false };
        self.ext.update.dismissed = self.ext.update.found.clone();
        if x < r.x + r.w - 30 {
            self.launch(&["settings", "Update"]);
        }
        self.dirty = true;
        true
    }

    pub(super) fn draw_update(&self, c: &mut Canvas) {
        let Some(r) = self.update_rect() else { return };
        c.shadow(r.x, r.y, r.w, r.h, 8);
        c.round(r.x, r.y, r.w, r.h, 8, ui::ACCENT);
        c.text(r.x + 14, r.y + 10, TEXT, ui::TEXT);
        c.text(r.x + r.w - 22, r.y + 10, "×", ui::TEXT);
        ui::spot(r, ui::Cursor::Hand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_line_is_shown() {
        assert_eq!(found("7.0.1 (35 MiB)\n"), Some("7.0.1 (35 MiB)".into()));
        assert_eq!(found("first\nsecond\n"), Some("first".into()));
        assert_eq!(found(""), None);
        assert_eq!(found("\n"), None);
        assert_eq!(found("bad\u{1b}[1m"), None);
        assert_eq!(found(&"x".repeat(300)), None);
    }

    #[test]
    fn a_check_comes_soon_after_start_and_then_daily() {
        let s = Duration::from_secs;
        assert!(!check_due(s(60), None));
        assert!(check_due(s(200), None));
        assert!(!check_due(s(90_000), Some(s(3600))));
        assert!(check_due(s(90_000), Some(s(24 * 3600))));
    }
}
