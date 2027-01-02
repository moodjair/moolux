//! Which access point to join, and how long to bear one that carries nothing.
//!
//! A network with several access points may have one that lets us in and then passes no
//! traffic. Waiting for it long, or coming back to the same one, leaves a machine that is
//! reached from afar out of reach; so the next try goes to another.

use std::time::{Duration, Instant};

pub type Bssid = [u8; 6];

/// How long an access point that failed is passed over while there is another.
const SHUNNED: Duration = Duration::from_secs(600);
/// A connection that has worked this long was good: what failed before it is forgotten.
const PROVEN: Duration = Duration::from_secs(300);
/// Below this an access point is no real alternative (dBm).
const FAINT: i32 = -82;

#[derive(Default)]
pub struct Past {
    bad: Vec<(Bssid, Instant)>,
    /// Connections given up in a row because nothing answered.
    silent: u32,
}

impl Past {
    /// How long a connection may go without the router answering, or without an address.
    /// Short at first; longer when connecting again did not help, as then it is the router
    /// that is gone (restarting, perhaps) and not the access point.
    pub fn limit(&self, has_address: bool) -> Duration {
        Duration::from_secs(match (self.silent, has_address) {
            (0 | 1, true) => 45,
            // Some networks are slow to give the first address.
            (0 | 1, false) => 60,
            (2, _) => 90,
            _ => 180,
        })
    }

    pub fn gave_up(&mut self, ap: Bssid) {
        self.silent += 1;
        self.failed(ap);
    }

    pub fn failed(&mut self, ap: Bssid) {
        self.bad.retain(|b| b.0 != ap && b.1.elapsed() < SHUNNED);
        self.bad.push((ap, Instant::now()));
    }

    /// The router answers, `after` this long on the connection.
    pub fn works(&mut self, after: Duration) {
        if after >= PROVEN {
            self.silent = 0;
        }
    }

    /// The best of `found`, given as (place in the list of saved networks, signal, access
    /// point): one that has not failed lately, then the network saved first, then the
    /// strongest. When all have failed, the one whose failure is longest ago.
    pub fn choose(&self, found: &[(usize, i32, Bssid)]) -> Option<usize> {
        let since = |ap: &Bssid| self.bad.iter().find(|b| b.0 == *ap).map(|b| b.1.elapsed()).filter(|t| *t < SHUNNED);
        let good = found.iter().enumerate().filter(|(_, f)| since(&f.2).is_none());
        // A faint one is better than none, but not better than one that failed once.
        let failed = found.iter().any(|f| since(&f.2).is_some());
        let usable = good.filter(|(_, f)| f.1 >= FAINT || !failed);
        usable
            .min_by_key(|(_, f)| (f.0, -f.1))
            .or_else(|| found.iter().enumerate().max_by_key(|(_, f)| since(&f.2).unwrap_or(Duration::ZERO)))
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Bssid = [1; 6];
    const B: Bssid = [2; 6];
    const C: Bssid = [3; 6];

    #[test]
    fn the_first_saved_network_then_the_strongest() {
        let p = Past::default();
        assert_eq!(p.choose(&[]), None);
        assert_eq!(p.choose(&[(1, -40, A), (0, -70, B), (0, -60, C)]), Some(2));
        // Nothing has failed: a faint one of the first network is still that network.
        assert_eq!(p.choose(&[(1, -40, A), (0, -88, B)]), Some(1));
    }

    #[test]
    fn another_access_point_after_a_failure() {
        let mut p = Past::default();
        let home = [(0, -50, A), (0, -65, B), (1, -45, C)];
        p.gave_up(A);
        assert_eq!(p.choose(&home), Some(1), "the same network, another access point");
        p.gave_up(B);
        assert_eq!(p.choose(&home), Some(2), "then another network");
        std::thread::sleep(Duration::from_millis(5));
        p.failed(C);
        assert_eq!(p.choose(&home), Some(0), "all failed: the one longest ago");
        // The only one there is is tried again, whatever it did.
        assert_eq!(p.choose(&[(0, -50, C)]), Some(0));
        // A faint one is no way out.
        let mut p = Past::default();
        p.gave_up(A);
        assert_eq!(p.choose(&[(0, -50, A), (0, -90, B)]), Some(0));
    }

    #[test]
    fn patience_grows_and_is_forgotten() {
        let mut p = Past::default();
        let s = |p: &Past| p.limit(true).as_secs();
        assert_eq!((s(&p), p.limit(false).as_secs()), (45, 60));
        p.gave_up(A);
        assert_eq!(s(&p), 45);
        p.gave_up(A);
        assert_eq!(s(&p), 90);
        p.gave_up(A);
        p.works(Duration::from_secs(60));
        assert_eq!(s(&p), 180, "a minute proves nothing");
        p.works(Duration::from_secs(300));
        assert_eq!(s(&p), 45);
    }
}
