//! A countdown timer and a stopwatch under the calendar of the panel's clock popup.
//! The state is plain durations and instants, so it can be tested without a screen.

use std::time::{Duration, Instant};

use crate::ui::Rect;

const STEP: Duration = Duration::from_secs(60);
const LEAST: Duration = Duration::from_secs(60);
const MOST: Duration = Duration::from_secs(180 * 60);

pub struct ClockTools {
    /// The length the timer starts from.
    set: Duration,
    /// When the running timer ends; None while it is not running.
    end: Option<Instant>,
    /// What was left when it was paused.
    left: Duration,
    since: Option<Instant>,
    before: Duration,
}

impl Default for ClockTools {
    fn default() -> ClockTools {
        ClockTools { set: Duration::from_secs(5 * 60), end: None, left: Duration::from_secs(5 * 60), since: None, before: Duration::ZERO }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    TimerLess,
    TimerMore,
    TimerToggle,
    WatchToggle,
    WatchReset,
}

impl ClockTools {
    pub fn timer_running(&self) -> bool {
        self.end.is_some()
    }

    pub fn watch_running(&self) -> bool {
        self.since.is_some()
    }

    /// Something that must be redrawn every second while the popup is open.
    pub fn busy(&self) -> bool {
        self.timer_running() || self.watch_running()
    }

    pub fn timer_left(&self, now: Instant) -> Duration {
        match self.end {
            Some(end) => end.saturating_duration_since(now),
            None => self.left,
        }
    }

    pub fn watch_elapsed(&self, now: Instant) -> Duration {
        self.before + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    /// True once, when a running timer has reached its end; it then stands at its start.
    pub fn timer_finished(&mut self, now: Instant) -> bool {
        match self.end {
            Some(end) if now >= end => {
                self.end = None;
                self.left = self.set;
                true
            }
            _ => false,
        }
    }

    pub fn act(&mut self, what: Act, now: Instant) {
        match what {
            Act::TimerLess | Act::TimerMore if self.end.is_none() => {
                self.set = if what == Act::TimerMore { (self.set + STEP).min(MOST) } else { self.set.saturating_sub(STEP).max(LEAST) };
                self.left = self.set;
            }
            Act::TimerLess | Act::TimerMore => {}
            Act::TimerToggle => match self.end {
                Some(end) => {
                    self.left = end.saturating_duration_since(now);
                    self.end = None;
                }
                None => self.end = Some(now + self.left),
            },
            Act::WatchToggle => match self.since.take() {
                Some(s) => self.before += now.saturating_duration_since(s),
                None => self.since = Some(now),
            },
            Act::WatchReset => {
                self.before = Duration::ZERO;
                if self.since.is_some() {
                    self.since = Some(now);
                }
            }
        }
    }
}

/// "05:00": minutes and seconds, with hours from one hour on.
pub fn clock_text(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// The buttons of the tools inside a calendar popup `r`, and what each does.
pub fn buttons(r: Rect) -> [(Rect, Act); 5] {
    let row1 = r.y + 270;
    let row2 = r.y + 304;
    let b = |x: i32, y: i32, w: i32| Rect { x: r.x + x, y, w, h: 24 };
    [
        (b(76, row1, 24), Act::TimerLess),
        (b(160, row1, 24), Act::TimerMore),
        (b(196, row1, 62), Act::TimerToggle),
        (b(142, row2, 54), Act::WatchReset),
        (b(202, row2, 56), Act::WatchToggle),
    ]
}

/// Where the popup ends: the calendar's 264 and the two rows.
pub const POPUP_H: i32 = 340;

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn the_timer_counts_down_pauses_and_finishes() {
        let t0 = Instant::now();
        let mut c = ClockTools::default();
        assert_eq!(c.timer_left(t0), s(300));
        c.act(Act::TimerMore, t0);
        assert_eq!(c.timer_left(t0), s(360));
        c.act(Act::TimerToggle, t0);
        assert!(c.timer_running());
        // The length cannot be changed while it runs.
        c.act(Act::TimerMore, t0);
        assert_eq!(c.timer_left(t0 + s(10)), s(350));
        // Paused, it keeps what was left.
        c.act(Act::TimerToggle, t0 + s(60));
        assert_eq!(c.timer_left(t0 + s(500)), s(300));
        c.act(Act::TimerToggle, t0 + s(500));
        assert!(!c.timer_finished(t0 + s(799)));
        assert!(c.timer_finished(t0 + s(800)));
        // Said once, and it stands at its start again.
        assert!(!c.timer_finished(t0 + s(900)));
        assert_eq!(c.timer_left(t0 + s(900)), s(360));
    }

    #[test]
    fn the_timer_length_stays_within_reason() {
        let t0 = Instant::now();
        let mut c = ClockTools::default();
        for _ in 0..10 {
            c.act(Act::TimerLess, t0);
        }
        assert_eq!(c.timer_left(t0), s(60));
        for _ in 0..300 {
            c.act(Act::TimerMore, t0);
        }
        assert_eq!(c.timer_left(t0), s(180 * 60));
    }

    #[test]
    fn the_stopwatch_adds_up_and_resets() {
        let t0 = Instant::now();
        let mut c = ClockTools::default();
        c.act(Act::WatchToggle, t0);
        assert_eq!(c.watch_elapsed(t0 + s(5)), s(5));
        c.act(Act::WatchToggle, t0 + s(5));
        assert_eq!(c.watch_elapsed(t0 + s(100)), s(5));
        c.act(Act::WatchToggle, t0 + s(100));
        assert_eq!(c.watch_elapsed(t0 + s(107)), s(12));
        // Reset while running starts from nothing and keeps running.
        c.act(Act::WatchReset, t0 + s(107));
        assert!(c.watch_running());
        assert_eq!(c.watch_elapsed(t0 + s(109)), s(2));
        c.act(Act::WatchToggle, t0 + s(109));
        c.act(Act::WatchReset, t0 + s(120));
        assert_eq!(c.watch_elapsed(t0 + s(130)), Duration::ZERO);
    }

    #[test]
    fn times_read_as_a_clock_and_the_buttons_fit_the_popup() {
        assert_eq!(clock_text(s(5)), "00:05");
        assert_eq!(clock_text(s(300)), "05:00");
        assert_eq!(clock_text(s(3725)), "1:02:05");
        let r = Rect { x: 100, y: 50, w: 268, h: POPUP_H };
        for (b, _) in buttons(r) {
            assert!(b.x >= r.x && b.x + b.w <= r.x + r.w && b.y + b.h <= r.y + r.h, "{:?}", b);
        }
    }
}

impl super::State {
    /// A finished timer says so in the notifications; a running one keeps the open popup fresh.
    pub(super) fn clock_tools_tick(&mut self) {
        let now = Instant::now();
        if self.ext.clock.timer_finished(now) {
            self.notify("Timer finished".into());
            self.dirty = true;
        } else if self.ext.clock.busy() && matches!(self.popup, Some(super::Popup::Calendar(..))) {
            self.dirty = true;
        }
    }

    pub(super) fn draw_clock_tools(&self, c: &mut crate::canvas::Canvas, r: Rect) {
        use crate::ui;
        let now = Instant::now();
        let tools = &self.ext.clock;
        c.fill(r.x + 10, r.y + 262, r.w - 20, 1, 0x454545);
        let hover = |b: Rect| b.has(self.pointer.0, self.pointer.1);
        for (b, act) in buttons(r) {
            let label = match act {
                Act::TimerLess => "-",
                Act::TimerMore => "+",
                Act::TimerToggle if tools.timer_running() => "Pause",
                Act::TimerToggle => "Start",
                Act::WatchReset => "Reset",
                Act::WatchToggle if tools.watch_running() => "Stop",
                Act::WatchToggle => "Start",
            };
            let colour = if matches!(act, Act::TimerToggle | Act::WatchToggle) { ui::ACCENT } else if hover(b) { 0x5a5a5a } else { ui::BUTTON };
            ui::button(c, b, label, colour);
        }
        let row1 = r.y + 270;
        let row2 = r.y + 304;
        c.text(r.x + 14, row1 + 4, "Timer", ui::DIM);
        c.text(r.x + 104, row1 + 4, &clock_text(tools.timer_left(now)), ui::TEXT);
        c.text(r.x + 14, row2 + 4, "Watch", ui::DIM);
        c.text(r.x + 80, row2 + 4, &clock_text(tools.watch_elapsed(now)), ui::TEXT);
    }
}
