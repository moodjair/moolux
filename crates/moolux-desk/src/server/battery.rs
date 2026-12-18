//! A laptop that runs on its battery: a warning when it runs low, what to do when it is
//! nearly empty, and sleeping when left alone. All three are settings of the Battery page
//! of Settings (`battery_low=`, `battery_critical_action=`, `sleep_idle=` in `.desk.conf`).
//! Nothing here happens on a machine without a battery, or while it is on the mains.

use std::time::{Duration, Instant};

use super::State;

/// The level that counts as nearly empty; the warning level is a setting above it.
pub const CRITICAL: u32 = 4;
/// How long a nearly empty battery is given to be plugged in before the action is taken.
const GRACE: Duration = Duration::from_secs(30);
/// How far the level must rise again before a warning can come a second time.
const HYSTERESIS: u32 = 3;

#[derive(Default)]
pub struct Battery {
    low: bool,
    critical: bool,
    /// When the nearly empty battery is acted on, unless it is plugged in before.
    deadline: Option<Instant>,
    /// The `last_input` of the quiet spell that was put to sleep already.
    slept: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Low(u32),
    Critical(u32),
}

/// What a new reading of the battery means: each warning comes once per discharge.
pub fn step(memo: &mut Battery, level: u32, charging: bool, low: u32) -> Option<Event> {
    if charging {
        (memo.low, memo.critical) = (false, false);
        return None;
    }
    if level > low + HYSTERESIS {
        memo.low = false;
    }
    if level > CRITICAL + HYSTERESIS {
        memo.critical = false;
    }
    if level <= CRITICAL && !memo.critical {
        (memo.low, memo.critical) = (true, true);
        return Some(Event::Critical(level));
    }
    if level <= low && level > CRITICAL && !memo.low {
        memo.low = true;
        return Some(Event::Low(level));
    }
    None
}

/// Whether the machine has been left alone long enough to sleep: only on the battery, only
/// once per quiet spell, never when the setting is 0.
pub fn idle_due(on_battery: bool, idle: Duration, minutes: u64, done: bool) -> bool {
    on_battery && minutes > 0 && !done && idle >= Duration::from_secs(minutes * 60)
}

/// The warning level from the setting, within what makes sense.
pub fn low_level(text: &str) -> u32 {
    text.trim().parse::<u32>().ok().filter(|v| (CRITICAL + 1..=50).contains(v)).unwrap_or(10)
}

impl State {
    /// Looked at with every new reading of the battery. `value` gives a setting's text.
    pub(super) fn battery_tick(&mut self, value: &dyn Fn(&str) -> String) {
        let Some((level, charging)) = self.battery else {
            self.ext.battery = Battery::default();
            return;
        };
        if self.session.is_none() {
            return;
        }
        let low = low_level(&value("battery_low="));
        let action = value("battery_critical_action=");
        match step(&mut self.ext.battery, level, charging, low) {
            Some(Event::Low(l)) => self.notify(format!("Battery low: {}%", l)),
            Some(Event::Critical(l)) => match action.trim() {
                "warn" => self.notify(format!("Battery almost empty: {}%", l)),
                what => {
                    let doing = if what == "shutdown" { "shutting down" } else { "going to sleep" };
                    self.notify(format!("Battery almost empty: {}%, {} in {} s unless it is plugged in", l, doing, GRACE.as_secs()));
                    self.ext.battery.deadline = Some(Instant::now() + GRACE);
                }
            },
            None => {}
        }
        if let Some(t) = self.ext.battery.deadline {
            if charging {
                self.ext.battery.deadline = None;
            } else if Instant::now() >= t {
                self.ext.battery.deadline = None;
                if action.trim() == "shutdown" {
                    self.leave(super::leave::Leave::ShutDown);
                } else {
                    self.suspend();
                }
                return;
            }
        }
        let minutes = value("sleep_idle=").trim().parse().unwrap_or(0);
        let done = self.ext.battery.slept == Some(self.last_input);
        if idle_due(!charging, self.last_input.elapsed(), minutes, done) {
            self.ext.battery.slept = Some(self.last_input);
            self.suspend();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_warning_comes_once_per_discharge() {
        let mut m = Battery::default();
        assert_eq!(step(&mut m, 40, false, 15), None);
        assert_eq!(step(&mut m, 15, false, 15), Some(Event::Low(15)));
        assert_eq!(step(&mut m, 14, false, 15), None);
        assert_eq!(step(&mut m, 4, false, 15), Some(Event::Critical(4)));
        assert_eq!(step(&mut m, 4, false, 15), None);
        // Plugged in: the next discharge warns again.
        assert_eq!(step(&mut m, 4, true, 15), None);
        assert_eq!(step(&mut m, 14, false, 15), Some(Event::Low(14)));
    }

    #[test]
    fn a_level_hovering_at_the_threshold_does_not_nag() {
        let mut m = Battery::default();
        assert_eq!(step(&mut m, 15, false, 15), Some(Event::Low(15)));
        // Up a point or two (a reading that jumps) and down again: silent.
        assert_eq!(step(&mut m, 17, false, 15), None);
        assert_eq!(step(&mut m, 15, false, 15), None);
        // Well above, then down: a new warning.
        assert_eq!(step(&mut m, 25, false, 15), None);
        assert_eq!(step(&mut m, 14, false, 15), Some(Event::Low(14)));
    }

    #[test]
    fn starting_nearly_empty_says_critical_not_low() {
        let mut m = Battery::default();
        assert_eq!(step(&mut m, 3, false, 15), Some(Event::Critical(3)));
        assert_eq!(step(&mut m, 3, false, 15), None);
    }

    #[test]
    fn on_the_mains_nothing_is_said() {
        let mut m = Battery::default();
        assert_eq!(step(&mut m, 2, true, 15), None);
    }

    #[test]
    fn sleeping_when_left_alone_needs_the_battery_the_setting_and_a_new_spell() {
        let ten = Duration::from_secs(600);
        assert!(idle_due(true, ten, 10, false));
        assert!(!idle_due(true, ten - Duration::from_secs(1), 10, false));
        assert!(!idle_due(false, ten, 10, false), "on the mains");
        assert!(!idle_due(true, ten, 0, false), "never");
        assert!(!idle_due(true, ten, 10, true), "already slept this spell");
    }

    #[test]
    fn the_warning_level_is_kept_sensible() {
        assert_eq!(low_level(""), 10);
        assert_eq!(low_level("20"), 20);
        assert_eq!(low_level("2"), 10);
        assert_eq!(low_level("90"), 10);
        assert_eq!(low_level("x"), 10);
    }
}
