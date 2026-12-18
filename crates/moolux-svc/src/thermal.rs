//! Keeps a hot computer from getting hotter. When the processor stays hot the highest
//! frequency it may use is lowered (and, when it gets very hot, turbo is switched off); when
//! it has been cool for a while everything is put back as it was. Nothing is changed on a
//! machine that never gets hot. `thermal-guard=off` in /etc/health.conf turns it off.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Degrees at which the guard acts, and below which it lets go.
const HOT: u32 = 85;
const CRITICAL: u32 = 92;
/// Below this the processor is idle enough to be let go of completely.
const COOL: u32 = 68;
/// Held back hard and below this, one step is given back (under full load a held-back
/// processor settles near 70 degrees; measured on a NUC: letting go at once brought 94
/// degrees back every 90 seconds).
const EASE: u32 = 72;
/// For how long (seconds) the temperature must stay beyond a limit before the guard acts.
const RISE_FOR: u64 = 10;
const FALL_FOR: u64 = 30;
/// How much of the highest frequency is left at each level, in percent.
const CAP_WARM: u64 = 85;
const CAP_HOT: u64 = 70;
const CAP_CRITICAL: u64 = 50;
const CONF: &str = "/etc/health.conf";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Normal,
    /// Given one step back: the highest speed that keeps it below the hot limit.
    Warm,
    Hot,
    Critical,
}

/// When to change level: the temperature must stay past a limit for a while.
#[derive(Debug)]
pub struct Guard {
    pub level: Level,
    rising: Option<u64>,
    falling: Option<u64>,
}

impl Guard {
    pub fn new() -> Guard {
        Guard { level: Level::Normal, rising: None, falling: None }
    }

    /// One reading, at `now` seconds; the new level when it changed.
    pub fn step(&mut self, temp: u32, now: u64) -> Option<Level> {
        let up = match self.level {
            Level::Normal | Level::Warm => temp >= HOT,
            Level::Hot => temp >= CRITICAL,
            Level::Critical => false,
        };
        let down = match self.level {
            Level::Normal => false,
            Level::Warm => temp < COOL,
            Level::Hot => temp < EASE,
            // Below the limit of "hot" by a margin, so that it does not flap at the edge.
            Level::Critical => temp < HOT - 3,
        };
        let held = |since: &mut Option<u64>, on: bool, secs: u64| -> bool {
            match (on, *since) {
                (false, _) => {
                    *since = None;
                    false
                }
                (true, None) => {
                    *since = Some(now);
                    false
                }
                (true, Some(from)) => now.saturating_sub(from) >= secs,
            }
        };
        let (rise, fall) = (held(&mut self.rising, up, RISE_FOR), held(&mut self.falling, down, FALL_FOR));
        let next = match (rise, fall, self.level) {
            (true, _, Level::Normal | Level::Warm) => Level::Hot,
            (true, _, _) => Level::Critical,
            (_, true, Level::Critical) => Level::Hot,
            (_, true, Level::Hot) => Level::Warm,
            (_, true, _) => Level::Normal,
            _ => return None,
        };
        self.rising = None;
        self.falling = None;
        self.level = next;
        Some(next)
    }
}

/// How it was before the guard touched it.
#[derive(Debug, Default)]
pub struct Saved {
    freq: Vec<(PathBuf, String)>,
    epp: Vec<(PathBuf, String)>,
    turbo: Option<(PathBuf, String)>,
}

fn cpufreq_dirs(base: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(base.join("sys/devices/system/cpu"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_prefix("cpu").is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|e| e.path().join("cpufreq"))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|t| t.trim().to_string())
}

/// Put the processor at `level`. `saved` keeps what was there, to be put back at Normal.
pub fn apply(base: &Path, level: Level, saved: &mut Option<Saved>) {
    if level == Level::Normal {
        if let Some(old) = saved.take() {
            for (path, value) in old.freq.iter().chain(&old.epp).chain(old.turbo.iter()) {
                let _ = fs::write(path, format!("{value}\n"));
            }
        }
        return;
    }
    let was = saved.get_or_insert_with(|| {
        let mut s = Saved::default();
        for dir in cpufreq_dirs(base) {
            if let Some(v) = read(&dir.join("scaling_max_freq")) {
                s.freq.push((dir.join("scaling_max_freq"), v));
            }
            if let Some(v) = read(&dir.join("energy_performance_preference")) {
                s.epp.push((dir.join("energy_performance_preference"), v));
            }
        }
        for (path, _) in [("sys/devices/system/cpu/intel_pstate/no_turbo", 1), ("sys/devices/system/cpu/cpufreq/boost", 0)] {
            if let Some(v) = read(&base.join(path)) {
                s.turbo = Some((base.join(path), v));
                break;
            }
        }
        s
    });
    let percent = match level {
        Level::Critical => CAP_CRITICAL,
        Level::Hot => CAP_HOT,
        _ => CAP_WARM,
    };
    let preference = if level == Level::Warm { "balance_power" } else { "power" };
    for dir in cpufreq_dirs(base) {
        if let Some(top) = read(&dir.join("cpuinfo_max_freq")).and_then(|v| v.parse::<u64>().ok()) {
            let _ = fs::write(dir.join("scaling_max_freq"), format!("{}\n", top * percent / 100));
        }
        if dir.join("energy_performance_preference").exists() {
            let _ = fs::write(dir.join("energy_performance_preference"), format!("{preference}\n"));
        }
    }
    // Turbo off at Critical; at Hot as it was.
    if let Some((path, orig)) = &was.turbo {
        let off = if path.ends_with("no_turbo") { "1" } else { "0" };
        let _ = fs::write(path, format!("{}\n", if level == Level::Critical { off } else { orig }));
    }
}

/// The processor's temperature in degrees, when the machine says.
pub fn cpu_temp(base: &Path) -> Option<u32> {
    let mut best: Option<u32> = None;
    let mut look = |path: PathBuf| {
        if let Some(milli) = read(&path).and_then(|t| t.parse::<i64>().ok()).filter(|m| (1000..150_000).contains(m)) {
            best = best.max(Some(milli as u32 / 1000));
        }
    };
    for e in fs::read_dir(base.join("sys/class/thermal")).into_iter().flatten().flatten() {
        let kind = read(&e.path().join("type")).unwrap_or_default();
        if ["x86_pkg_temp", "cpu-thermal", "TCPU", "k10temp", "coretemp"].contains(&kind.as_str()) {
            look(e.path().join("temp"));
        }
    }
    for e in fs::read_dir(base.join("sys/class/hwmon")).into_iter().flatten().flatten() {
        if ["coretemp", "k10temp", "zenpower"].contains(&read(&e.path().join("name")).unwrap_or_default().as_str()) {
            look(e.path().join("temp1_input"));
        }
    }
    best
}

fn enabled(conf: &str) -> bool {
    !conf.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "thermal-guard" && v.trim() == "off"))
}

/// Runs as long as svcd does.
pub fn watch() {
    let base = Path::new("/");
    if !enabled(&fs::read_to_string(CONF).unwrap_or_default()) || cpu_temp(base).is_none() {
        return;
    }
    let (mut guard, mut saved, start) = (Guard::new(), None, Instant::now());
    loop {
        thread::sleep(Duration::from_secs(5));
        let Some(temp) = cpu_temp(base) else { continue };
        if let Some(level) = guard.step(temp, start.elapsed().as_secs()) {
            apply(base, level, &mut saved);
            println!("[thermal] {temp} C: {level:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_acts_only_when_the_heat_stays_and_gives_back_one_step_at_a_time() {
        let mut g = Guard::new();
        // A short peak changes nothing.
        assert_eq!(g.step(95, 0), None);
        assert_eq!(g.step(60, 5), None);
        // Hot for ten seconds.
        assert_eq!(g.step(86, 100), None);
        assert_eq!(g.step(87, 105), None);
        assert_eq!(g.step(87, 110), Some(Level::Hot));
        // Very hot, for ten seconds.
        assert_eq!(g.step(93, 115), None);
        assert_eq!(g.step(94, 125), Some(Level::Critical));
        // Cooling a little is not enough; below the margin for thirty seconds gives one step.
        assert_eq!(g.step(83, 130), None);
        assert_eq!(g.step(70, 135), None);
        assert_eq!(g.step(70, 165), Some(Level::Hot));
        // Held back and still working, about 70 degrees: one step back, not everything.
        assert_eq!(g.step(70, 170), None);
        assert_eq!(g.step(71, 200), Some(Level::Warm));
        // At the step it settles: warm but below the limit changes nothing, however long.
        for t in (210..2000).step_by(10) {
            assert_eq!(g.step(80, t), None);
        }
        // Too hot again at that step: back to the harder limit.
        assert_eq!(g.step(86, 2000), None);
        assert_eq!(g.step(86, 2010), Some(Level::Hot));
        assert_eq!(g.step(70, 2020), None);
        assert_eq!(g.step(70, 2050), Some(Level::Warm));
        // Only when it has gone cool is everything given back.
        assert_eq!(g.step(60, 2060), None);
        assert_eq!(g.step(60, 2090), Some(Level::Normal));
        assert_eq!(g.level, Level::Normal);
    }

    #[test]
    fn the_processor_is_slowed_and_put_back() {
        let base = std::env::temp_dir().join(format!("moolux-thermal-{}", std::process::id()));
        let cpu = base.join("sys/devices/system/cpu");
        for n in 0..2 {
            let d = cpu.join(format!("cpu{n}/cpufreq"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("cpuinfo_max_freq"), "4000000\n").unwrap();
            fs::write(d.join("scaling_max_freq"), "4000000\n").unwrap();
            fs::write(d.join("energy_performance_preference"), "balance_performance\n").unwrap();
        }
        fs::create_dir_all(cpu.join("cpufreq")).unwrap();
        fs::create_dir_all(cpu.join("intel_pstate")).unwrap();
        fs::write(cpu.join("intel_pstate/no_turbo"), "0\n").unwrap();
        let get = |p: &str| fs::read_to_string(cpu.join(p)).unwrap().trim().to_string();
        let mut saved = None;
        apply(&base, Level::Warm, &mut saved);
        assert_eq!((get("cpu1/cpufreq/scaling_max_freq").as_str(), get("cpu0/cpufreq/energy_performance_preference").as_str()), ("3400000", "balance_power"));
        apply(&base, Level::Hot, &mut saved);
        assert_eq!((get("cpu1/cpufreq/scaling_max_freq").as_str(), get("cpu0/cpufreq/energy_performance_preference").as_str(), get("intel_pstate/no_turbo").as_str()), ("2800000", "power", "0"));
        apply(&base, Level::Critical, &mut saved);
        assert_eq!((get("cpu0/cpufreq/scaling_max_freq").as_str(), get("intel_pstate/no_turbo").as_str()), ("2000000", "1"));
        apply(&base, Level::Hot, &mut saved);
        assert_eq!(get("intel_pstate/no_turbo"), "0");
        apply(&base, Level::Normal, &mut saved);
        assert_eq!((get("cpu0/cpufreq/scaling_max_freq").as_str(), get("cpu1/cpufreq/energy_performance_preference").as_str(), get("intel_pstate/no_turbo").as_str()), ("4000000", "balance_performance", "0"));
        assert!(saved.is_none());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn the_temperature_is_the_processors_and_the_guard_can_be_turned_off() {
        let base = std::env::temp_dir().join(format!("moolux-thermal-t-{}", std::process::id()));
        for (zone, kind, temp) in [("thermal_zone0", "iwlwifi_1", "99000"), ("thermal_zone1", "x86_pkg_temp", "71000"), ("thermal_zone2", "x86_pkg_temp", "-274000")] {
            let d = base.join("sys/class/thermal").join(zone);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("type"), format!("{kind}\n")).unwrap();
            fs::write(d.join("temp"), format!("{temp}\n")).unwrap();
        }
        assert_eq!(cpu_temp(&base), Some(71));
        assert_eq!(cpu_temp(Path::new("/nonexistent")), None);
        assert!(enabled("warnings=on\n") && !enabled("a=b\nthermal-guard = off\n"));
        let _ = fs::remove_dir_all(base);
    }
}
