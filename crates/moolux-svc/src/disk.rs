//! Disk space: a look every minute at the persistent disk (/persist, /data, /var/log) and
//! the root filesystem, so that a full disk is noticed before programs start failing.
//!
//! At 90 % a line goes to /var/log/disk.log (once per change, not every minute) and
//! /run/moolux/disk-warning appears for the desktop to show. At 97 % the biggest logs in
//! /var/log are cut down to their last 256 KB so that the system can keep writing. Logs
//! that background programs write themselves (wifi, kernel, sshd...) are also kept to
//! about 1 MB with one older copy, like the service logs svcd writes.
//! `svc disk` runs the same check at once and shows the figures.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::thread;
use std::time::Duration;

use crate::schedule;
use crate::service::LOG_DIR;
use crate::supervisor::LOG_LIMIT;

pub const LOG: &str = "/var/log/disk.log";
/// For the desktop: the first line is the level (90 or 97), then one line per disk.
pub const FLAG: &str = "/run/moolux/disk-warning";
/// Each disk's last level, so that a restarted svcd (or `svc disk`) does not log again.
const STATE: &str = "/run/moolux/disk.state";
const WATCHED: [&str; 4] = ["/persist", "/data", "/var/log", "/"];
/// What is left of a log trimmed because the disk is full.
pub const TRIM_KEEP: u64 = 256 << 10;
/// Compressed older copies kept of each log (`NAME.log.1.gz` is the newest).
pub const GENERATIONS: u32 = 4;
/// Older copies not touched for this long are deleted, whatever their number.
pub const KEEP_DAYS: u64 = 30;
/// A disk counts as better again only this many points below a threshold, so one that
/// hovers around 90 % does not write a line every minute.
const HYSTERESIS: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Fine = 0,
    Full = 90,
    Critical = 97,
}

/// The limits live in one place (/etc/health.conf, read once when svcd starts; the
/// defaults are 90 and 97 percent).
fn limits() -> &'static (u64, u64) {
    static LIMITS: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
    LIMITS.get_or_init(|| {
        let t = moolux_health::monitor::Thresholds::load();
        (t.disk_full, t.disk_critical)
    })
}

fn plain_level(percent: u64) -> Level {
    let (full, critical) = *limits();
    if percent >= critical {
        Level::Critical
    } else if percent >= full {
        Level::Full
    } else {
        Level::Fine
    }
}

/// The level at `percent` used, given the level before.
pub fn level(percent: u64, before: Level) -> Level {
    let up = plain_level(percent);
    if up >= before {
        return up;
    }
    // Going down: only once clearly below the threshold.
    plain_level(percent + HYSTERESIS).min(before)
}

fn describe(level: Level) -> &'static str {
    match level {
        Level::Fine => "back to normal",
        Level::Full => "almost full",
        Level::Critical => "nearly out of space",
    }
}

/// One filesystem, under all the watched names it appears as.
#[derive(Debug, Clone)]
pub struct Usage {
    pub paths: Vec<&'static str>,
    pub total: u64,
    pub used: u64,
    pub avail: u64,
}

impl Usage {
    /// As `df` counts it: of what ordinary programs can use, rounded up.
    pub fn percent(&self) -> u64 {
        let room = self.used + self.avail;
        if room == 0 {
            0
        } else {
            (self.used * 100).div_ceil(room)
        }
    }

    pub fn name(&self) -> String {
        self.paths.join(", ")
    }

    fn key(&self) -> &str {
        self.paths[0]
    }
}

fn statvfs(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path).ok()?;
    // SAFETY: zeroed is a valid statvfs; the call fills it.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid string and buffer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize;
    Some((s.f_blocks * unit, s.f_bfree * unit, s.f_bavail * unit))
}

/// The watched filesystems; /data and /var/log are folders of the persistent disk, so
/// they are reported together with it.
pub fn usage() -> Vec<Usage> {
    let mut found: Vec<(u64, Usage)> = Vec::new();
    for path in WATCHED {
        let (Ok(meta), Some((total, free, avail))) = (fs::metadata(path), statvfs(path)) else { continue };
        // Filesystems without a size (ramfs) cannot fill up in this sense.
        if total == 0 {
            continue;
        }
        match found.iter_mut().find(|(dev, _)| *dev == meta.dev()) {
            Some((_, u)) => u.paths.push(path),
            None => found.push((meta.dev(), Usage { paths: vec![path], total, used: total - free, avail })),
        }
    }
    found.into_iter().map(|(_, u)| u).collect()
}

fn parse_state(text: &str) -> BTreeMap<String, Level> {
    text.lines()
        .filter_map(|l| {
            let (key, value) = l.rsplit_once(' ')?;
            let level = match value {
                "90" => Level::Full,
                "97" => Level::Critical,
                _ => Level::Fine,
            };
            Some((key.to_string(), level))
        })
        .collect()
}

fn format_state(state: &BTreeMap<String, Level>) -> String {
    state.iter().map(|(k, v)| format!("{} {}\n", k, *v as u32)).collect()
}

/// The desktop's notice: the worst level first, then a line per disk that is full.
pub fn flag_text(full: &[(Level, String)]) -> Option<String> {
    let worst = full.iter().map(|(l, _)| *l).max().filter(|l| *l > Level::Fine)?;
    let mut text = format!("{}\n", worst as u32);
    for (_, line) in full {
        text += line;
        text.push('\n');
    }
    Some(text)
}

fn human(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < 4 {
        value /= 1024.0;
        unit += 1;
    }
    let units = ["B", "K", "M", "G", "T"];
    if unit == 0 || value >= 10.0 { format!("{:.0}{}", value, units[unit]) } else { format!("{:.1}{}", value, units[unit]) }
}

fn log(line: &str) {
    let stamp = schedule::show(schedule::now(), schedule::zone_offset());
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(LOG) {
        let _ = writeln!(f, "{} {}", stamp, line);
    }
}

/// Keep only the last `keep` bytes of a log, from the start of a line. The file is cut in
/// place (no copy), so this works on a full disk, and programs appending to it go on
/// writing at its new end.
pub fn trim(path: &Path, keep: u64) -> io::Result<u64> {
    let mut f = fs::OpenOptions::new().read(true).append(true).open(path)?;
    let len = f.metadata()?.len();
    if len <= keep {
        return Ok(0);
    }
    f.seek(SeekFrom::Start(len - keep))?;
    let mut tail = Vec::with_capacity(keep as usize);
    (&f).take(keep).read_to_end(&mut tail)?;
    if let Some(end) = tail.iter().take(4096).position(|&b| b == b'\n') {
        tail.drain(..=end);
    }
    f.set_len(0)?;
    f.write_all(b"[older lines removed: the disk was full]\n")?;
    f.write_all(&tail)?;
    Ok(len.saturating_sub(f.metadata()?.len()))
}

/// Trim the biggest logs in `dir` (current and older copies) while `still_full` says so.
/// Returns how many were trimmed and the bytes freed.
pub fn trim_logs(dir: &str, keep: u64, mut still_full: impl FnMut() -> bool) -> (usize, u64) {
    let mut logs: Vec<(u64, std::path::PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".log") || name.ends_with(".log.1")
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            (meta.is_file() && meta.len() > keep).then(|| (meta.len(), e.path()))
        })
        .collect();
    logs.sort_by_key(|l| std::cmp::Reverse(l.0));
    let (mut count, mut freed) = (0, 0);
    for (_, path) in logs {
        if !still_full() {
            break;
        }
        if let Ok(n) = trim(&path, keep) {
            count += 1;
            freed += n;
        }
    }
    (count, freed)
}

/// Over `limit`: copy to NAME.log.1 and empty the log. Copying (rather than renaming)
/// matters because the writer keeps the file open in append mode: it simply goes on
/// writing at the start of the emptied file. Returns whether it rotated.
fn archive(path: &Path, n: u32) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.gz", n));
    name.into()
}

/// Gzip `from` into `to`, through a temporary file so that a full disk leaves nothing half.
fn pack(from: &Path, to: &Path) -> io::Result<()> {
    let mut temporary = to.as_os_str().to_owned();
    temporary.push(".new");
    let temporary = std::path::PathBuf::from(temporary);
    let result = (|| {
        let mut input = fs::File::open(from)?;
        let mut encoder = flate2::write::GzEncoder::new(fs::File::create(&temporary)?, flate2::Compression::new(6));
        io::copy(&mut input, &mut encoder)?;
        encoder.finish()?.sync_all()?;
        fs::rename(&temporary, to)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Move the older copies one place on, dropping the oldest, to free the first place.
fn shift(path: &Path) {
    let _ = fs::remove_file(archive(path, GENERATIONS));
    for n in (1..GENERATIONS).rev() {
        let _ = fs::rename(archive(path, n), archive(path, n + 1));
    }
}

/// When `path` is over `limit` bytes, keep it as the newest compressed copy and empty it
/// (copy and truncate: a program that has the file open goes on appending to it).
pub fn rotate(path: &Path, limit: u64) -> bool {
    if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > limit) {
        return false;
    }
    // A plain NAME.log.1 is what init leaves at boot; it becomes a compressed copy first.
    let mut plain = path.as_os_str().to_owned();
    plain.push(".1");
    let plain = std::path::PathBuf::from(plain);
    if plain.is_file() {
        shift(path);
        if pack(&plain, &archive(path, 1)).is_ok() {
            let _ = fs::remove_file(&plain);
        }
    }
    shift(path);
    if pack(path, &archive(path, 1)).is_err() {
        // No room for the copy: keep the recent part instead.
        return trim(path, TRIM_KEEP).is_ok();
    }
    fs::OpenOptions::new().write(true).open(path).and_then(|f| f.set_len(0)).is_ok()
}

/// Delete the older copies in `dir` that nobody has written for `days` days.
pub fn expire(dir: &Path, days: u64) -> usize {
    let limit = Duration::from_secs(days * 86400);
    let mut removed = 0;
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // NAME.log.N or NAME.log.N.gz
        let Some((stem, tail)) = name.split_once(".log.") else { continue };
        let number = tail.strip_suffix(".gz").unwrap_or(tail);
        if stem.is_empty() || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > limit);
        if old && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The logs in `dir`: every plain file called NAME.log.
fn logs_in(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut logs: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".log") && e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    logs.sort();
    logs
}

pub fn rotate_logs() {
    for path in logs_in(Path::new(LOG_DIR)) {
        rotate(&path, LOG_LIMIT);
    }
    expire(Path::new(LOG_DIR), KEEP_DAYS);
}

/// One look at the disks: log changes, update the desktop's notice, trim logs if
/// /var/log is nearly out of space. Returns a line per disk for `svc disk`.
pub fn check() -> Vec<String> {
    let before = parse_state(&fs::read_to_string(STATE).unwrap_or_default());
    let mut state = BTreeMap::new();
    let mut full = Vec::new();
    let mut report = Vec::new();
    for mut u in usage() {
        let previous = before.get(u.key()).copied().unwrap_or(Level::Fine);
        if plain_level(u.percent()) == Level::Critical && u.paths.contains(&"/var/log") {
            let dev_path = u.paths[0];
            let (count, freed) = trim_logs(LOG_DIR, TRIM_KEEP, || {
                statvfs(dev_path).is_some_and(|(_, free, avail)| {
                    let used = u.total - free;
                    plain_level((used * 100).div_ceil((used + avail).max(1))) == Level::Critical
                })
            });
            if count > 0 {
                log(&format!("{}: {}% used: trimmed {} log(s) in {} to their last {}, freed {}",
                    u.name(), u.percent(), count, LOG_DIR, human(TRIM_KEEP), human(freed)));
                if let Some((total, free, avail)) = statvfs(dev_path) {
                    (u.total, u.used, u.avail) = (total, total - free, avail);
                }
            }
        }
        let now = level(u.percent(), previous);
        let summary = format!("{} is {}% full ({} free of {})", u.name(), u.percent(), human(u.avail), human(u.total));
        if now != previous {
            log(&format!("{}: {}", summary, describe(now)));
        }
        if now > Level::Fine {
            full.push((now, summary.clone()));
        }
        report.push(format!("{:<4} {}", match now {
            Level::Fine => "ok",
            Level::Full => "FULL",
            Level::Critical => "CRIT",
        }, summary));
        state.insert(u.key().to_string(), now);
    }
    let _ = fs::create_dir_all("/run/moolux");
    let _ = fs::write(STATE, format_state(&state));
    match flag_text(&full) {
        // Rewritten only when different, so the desktop can tell news by the level.
        Some(text) => {
            if fs::read_to_string(FLAG).ok().as_deref() != Some(&text) {
                let _ = fs::write(FLAG, text);
            }
        }
        None => {
            let _ = fs::remove_file(FLAG);
        }
    }
    report
}

/// svcd's background thread.
pub fn watch() {
    loop {
        check();
        rotate_logs();
        thread::sleep(Duration::from_secs(60));
    }
}

/// `svc disk`: check now and show the figures.
pub fn command() -> Result<(), String> {
    for line in check() {
        println!("{}", line);
    }
    rotate_logs();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("moolux-disk-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn levels() {
        use Level::*;
        assert_eq!(level(50, Fine), Fine);
        assert_eq!(level(90, Fine), Full);
        assert_eq!(level(97, Fine), Critical);
        assert_eq!(level(96, Full), Full);
        assert_eq!(level(99, Full), Critical);
        // Down only once two points below.
        assert_eq!(level(89, Full), Full);
        assert_eq!(level(88, Full), Full);
        assert_eq!(level(87, Full), Fine);
        assert_eq!(level(95, Critical), Critical);
        assert_eq!(level(94, Critical), Full);
        assert_eq!(level(40, Critical), Fine);
    }

    #[test]
    fn percent_like_df() {
        let u = Usage { paths: vec!["/data"], total: 1000, used: 901, avail: 99 };
        assert_eq!(u.percent(), 91);
        // Space reserved for root does not count as room.
        let u = Usage { paths: vec!["/data"], total: 1000, used: 900, avail: 50 };
        assert_eq!(u.percent(), 95);
        assert_eq!(Usage { paths: vec!["/"], total: 0, used: 0, avail: 0 }.percent(), 0);
        let u = Usage { paths: vec!["/persist", "/data", "/var/log"], total: 1, used: 1, avail: 0 };
        assert_eq!(u.name(), "/persist, /data, /var/log");
    }

    #[test]
    fn state_and_notice() {
        let mut s = BTreeMap::new();
        s.insert("/persist".to_string(), Level::Full);
        s.insert("/".to_string(), Level::Fine);
        let text = format_state(&s);
        assert_eq!(text, "/ 0\n/persist 90\n");
        assert_eq!(parse_state(&text), s);
        assert_eq!(flag_text(&[]), None);
        assert_eq!(flag_text(&[(Level::Fine, "x".into())]), None);
        let n = flag_text(&[(Level::Full, "/ is 91% full".into()), (Level::Critical, "/persist is 98% full".into())]).unwrap();
        assert_eq!(n, "97\n/ is 91% full\n/persist is 98% full\n");
    }

    #[test]
    fn trimming() {
        let dir = temp("trim");
        let path = dir.join("big.log");
        let mut text = String::new();
        for i in 0..10000 {
            text += &format!("line {:05}\n", i);
        }
        fs::write(&path, &text).unwrap();
        let freed = trim(&path, 1000).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.starts_with("[older lines removed: the disk was full]\nline 09"));
        assert!(after.ends_with("line 09999\n"));
        // Whole lines only, the last ones.
        assert!(after.lines().skip(1).all(|l| l.len() == 10));
        assert_eq!(freed, text.len() as u64 - after.len() as u64);
        assert!(after.len() <= 1000 + 41);
        // Small files are left alone.
        assert_eq!(trim(&path, 1 << 20).unwrap(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn biggest_logs_first() {
        let dir = temp("logs");
        for (name, size) in [("a.log", 5000), ("b.log", 9000), ("c.log.1", 7000), ("d.txt", 20000), ("e.log", 100)] {
            fs::write(dir.join(name), "x\n".repeat(size / 2)).unwrap();
        }
        let mut rounds = 0;
        let (count, freed) = trim_logs(dir.to_str().unwrap(), 1000, || {
            rounds += 1;
            rounds <= 2
        });
        assert_eq!(count, 2);
        assert!(freed > 10000);
        let size = |n: &str| fs::metadata(dir.join(n)).unwrap().len();
        // b (biggest) and c.log.1 were cut; a waited, d is not a log, e is small.
        assert!(size("b.log") < 1100 && size("c.log.1") < 1100);
        assert_eq!((size("a.log"), size("d.txt"), size("e.log")), (5000, 20000, 100));
        let _ = fs::remove_dir_all(&dir);
    }

    fn unpack(path: &Path) -> Vec<u8> {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(fs::File::open(path).unwrap()).read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn every_log_is_found() {
        let dir = temp("find");
        for name in ["bluetooth.log", "x.log", "x.log.1", "x.log.1.gz", "notes.txt"] {
            fs::write(dir.join(name), "a").unwrap();
        }
        let found: Vec<String> = logs_in(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(found, ["bluetooth.log", "x.log"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation() {
        let dir = temp("rotate");
        let path = dir.join("wifi.log");
        fs::write(&path, "x".repeat(3000)).unwrap();
        // A writer that keeps the file open, as init's children do.
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        assert!(!rotate(&path, 5000));
        assert!(rotate(&path, 2000));
        let first = dir.join("wifi.log.1.gz");
        assert_eq!(unpack(&first), "x".repeat(3000).as_bytes());
        assert!(fs::metadata(&first).unwrap().len() < 200, "compressed");
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        writer.write_all(b"after\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "after\n");
        assert!(!rotate(&dir.join("missing.log"), 10));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_so_many_copies_are_kept_newest_first() {
        let dir = temp("generations");
        let path = dir.join("svcd.log");
        for round in 1..=6u8 {
            fs::write(&path, vec![b'0' + round; 100]).unwrap();
            assert!(rotate(&path, 10));
        }
        for n in 1..=GENERATIONS {
            // The newest copy has the last round's digit.
            assert_eq!(unpack(&dir.join(format!("svcd.log.{}.gz", n)))[0], b'0' + 7 - n as u8, "copy {}", n);
        }
        assert!(!dir.join("svcd.log.5.gz").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plain_copy_from_init_is_compressed_not_lost() {
        let dir = temp("plain");
        let path = dir.join("update.log");
        fs::write(dir.join("update.log.1"), "before boot").unwrap();
        fs::write(&path, "x".repeat(100)).unwrap();
        assert!(rotate(&path, 10));
        assert!(!dir.join("update.log.1").exists());
        assert_eq!(unpack(&dir.join("update.log.1.gz")), "x".repeat(100).as_bytes());
        assert_eq!(unpack(&dir.join("update.log.2.gz")), b"before boot");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_copies_expire_but_current_logs_do_not() {
        let dir = temp("expire");
        for name in ["a.log", "a.log.1.gz", "a.log.2", "b.log.1.gz", "c.txt.1"] {
            fs::write(dir.join(name), "a").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(40 * 86400);
        for name in ["a.log", "a.log.1.gz", "a.log.2", "c.txt.1"] {
            fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(long_ago).unwrap();
        }
        assert_eq!(expire(&dir, 30), 2);
        assert!(dir.join("a.log").exists() && dir.join("b.log.1.gz").exists() && dir.join("c.txt.1").exists());
        assert!(!dir.join("a.log.1.gz").exists() && !dir.join("a.log.2").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
