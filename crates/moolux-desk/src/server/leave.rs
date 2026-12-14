//! Logging out, restarting and shutting down: the windows are asked to close first, so that
//! an application with unsaved work can say no. Asking the same again within a while goes
//! through whatever they say.

use std::process::Command;
use std::time::{Duration, Instant};

use super::State;

/// How long the windows get to close.
const GRACE: Duration = Duration::from_secs(3);
/// How long after a refusal the same request is taken to mean it.
const INSIST: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Leave {
    LogOut,
    Restart,
    ShutDown,
}

#[derive(Default)]
pub struct Leaving {
    /// What waits for the windows to close, and since when.
    waiting: Option<(Leave, Instant)>,
    /// What was last refused, and when.
    refused: Option<(Leave, Instant)>,
}

#[derive(PartialEq, Debug)]
enum Next {
    Go,
    Wait,
    Refuse,
}

/// What to do with a request still waiting: `open` windows remain after `waited`.
fn next(open: usize, waited: Duration) -> Next {
    match open {
        0 => Next::Go,
        _ if waited >= GRACE => Next::Refuse,
        _ => Next::Wait,
    }
}

impl State {
    pub(super) fn leave(&mut self, what: Leave) {
        let insisted = self.leaving.refused.is_some_and(|(w, t)| w == what && t.elapsed() < INSIST);
        if self.windows.is_empty() || self.session.is_none() || insisted {
            return self.leave_now(what);
        }
        for w in &self.windows {
            w.toplevel.close();
        }
        self.leaving.waiting = Some((what, Instant::now()));
    }

    fn leave_now(&mut self, what: Leave) {
        self.leaving = Leaving::default();
        match what {
            Leave::LogOut => self.log_out(),
            Leave::Restart => drop(Command::new("/bin/reboot").spawn()),
            Leave::ShutDown => drop(Command::new("/bin/poweroff").spawn()),
        }
    }

    /// Each time round the loop while something waits.
    pub(super) fn leave_tick(&mut self) {
        let Some((what, since)) = self.leaving.waiting else { return };
        match next(self.windows.len(), since.elapsed()) {
            Next::Wait => {}
            Next::Go => self.leave_now(what),
            Next::Refuse => {
                self.leaving = Leaving { waiting: None, refused: Some((what, Instant::now())) };
                let name = match what {
                    Leave::LogOut => "Log out",
                    Leave::Restart => "Restart",
                    Leave::ShutDown => "Shut down",
                };
                self.notify(format!("{} stopped: a program has unsaved work. Choose it again to leave anyway.", name));
            }
        }
    }

    pub(super) fn leave_waits(&self) -> bool {
        self.leaving.waiting.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_waits_for_the_windows_but_not_for_ever() {
        assert_eq!(next(0, Duration::ZERO), Next::Go);
        assert_eq!(next(2, Duration::from_secs(1)), Next::Wait);
        assert_eq!(next(1, GRACE), Next::Refuse);
    }
}
