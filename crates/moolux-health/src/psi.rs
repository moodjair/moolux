//! Memory-pressure guard. When the kernel's pressure stall information says the machine is
//! thrashing (programs waiting on memory most of the time) and almost nothing is left, one
//! ordinary program is ended before the compositor freezes. The victim is the one with the
//! highest `oom_score`; anything with a negative `oom_score_adj` (init, sshd, svcd, desk)
//! is never touched.

use std::fs;
use std::thread;
use std::time::Duration;

/// `full avg10` above this (percent) ...
pub const FULL_AVG10: f64 = 50.0;
/// ... with less than this percent of RAM + swap available, is a crisis.
pub const AVAILABLE_PERCENT: f64 = 5.0;
const INTERVAL: Duration = Duration::from_secs(2);
/// After a kill, give the system time to recover before judging again.
const COOLDOWN: Duration = Duration::from_secs(10);

/// `full avg10` from `/proc/pressure/memory`.
pub fn full_avg10(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.starts_with("full "))?;
    line.split_whitespace().find_map(|w| w.strip_prefix("avg10=")?.parse().ok())
}

/// Percent of RAM + swap that is available, from `/proc/meminfo`.
pub fn available_percent(meminfo: &str) -> Option<f64> {
    let get = |key: &str| -> Option<u64> {
        meminfo.lines().find_map(|l| l.strip_prefix(key)?.trim_start_matches(':').split_whitespace().next()?.parse().ok())
    };
    let total = get("MemTotal")? + get("SwapTotal").unwrap_or(0);
    let free = get("MemAvailable")? + get("SwapFree").unwrap_or(0);
    (total > 0).then(|| free as f64 * 100.0 / total as f64)
}

pub fn critical(full: f64, available: f64) -> bool {
    full > FULL_AVG10 && available < AVAILABLE_PERCENT
}

/// (pid, oom_score_adj, oom_score) -> the pid to end, if any.
pub fn pick(candidates: &[(i32, i32, i64)]) -> Option<i32> {
    candidates.iter().filter(|&&(pid, adj, _)| pid > 1 && adj >= 0).max_by_key(|&&(_, adj, score)| (adj, score)).map(|&(pid, ..)| pid)
}

fn read_num(path: String) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn candidates() -> Vec<(i32, i32, i64)> {
    let Ok(dir) = fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            // Kernel threads have no command line.
            if fs::read(format!("/proc/{pid}/cmdline")).ok()?.is_empty() {
                return None;
            }
            let adj = read_num(format!("/proc/{pid}/oom_score_adj"))? as i32;
            Some((pid, adj, read_num(format!("/proc/{pid}/oom_score"))?))
        })
        .collect()
}

/// Watches until the system ends. Does nothing where the kernel has no PSI.
pub fn run() {
    if fs::metadata("/proc/pressure/memory").is_err() {
        return;
    }
    loop {
        thread::sleep(INTERVAL);
        let (Ok(p), Ok(m)) = (fs::read_to_string("/proc/pressure/memory"), fs::read_to_string("/proc/meminfo")) else { continue };
        let (Some(full), Some(avail)) = (full_avg10(&p), available_percent(&m)) else { continue };
        if !critical(full, avail) {
            continue;
        }
        if let Some(pid) = pick(&candidates()) {
            let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            eprintln!("[init] memory pressure (full {full:.0}%, {avail:.1}% available): ending {} (pid {pid})", name.trim());
            // SAFETY: plain kill(2) on a pid we just chose.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            thread::sleep(COOLDOWN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pressure_and_memory() {
        let p = "some avg10=12.00 avg60=1.00 avg300=0.00 total=1\nfull avg10=63.50 avg60=9.00 avg300=1.00 total=2\n";
        assert_eq!(full_avg10(p), Some(63.5));
        let m = "MemTotal: 1000 kB\nMemAvailable: 30 kB\nSwapTotal: 1000 kB\nSwapFree: 40 kB\n";
        assert_eq!(available_percent(m), Some(3.5));
        assert_eq!(full_avg10("some avg10=1.0\n"), None);
    }

    #[test]
    fn only_a_real_crisis_counts() {
        assert!(critical(60.0, 3.0));
        assert!(!critical(60.0, 20.0));
        assert!(!critical(10.0, 3.0));
    }

    #[test]
    fn protected_processes_are_never_chosen() {
        assert_eq!(pick(&[(1, -1000, 9999), (50, -900, 900), (60, -800, 800)]), None);
        assert_eq!(pick(&[(1, 0, 9), (50, -900, 900), (70, 0, 300), (80, 200, 100), (90, 0, 500)]), Some(80));
        assert_eq!(pick(&[(70, 0, 300), (90, 0, 500)]), Some(90));
    }
}
