//! A record of a program that stopped on a bug [REC-14]. Release builds abort on a panic
//! and carry no symbols; the message and the source line, kept in a file, are what is left.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DIR: &str = "/var/log/crash";
/// Older records are removed: a program that crashes again and again must not fill a disk.
const KEPT: usize = 10;

/// From now on a panic of this program is also written to `DIR`.
pub fn record_panics(program: &'static str) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let release = fs::read_to_string("/usr/lib/moolux/release").unwrap_or_default();
        let text = format!("program={}\ntime={}\n{}\n{}\n", program, time, release.trim(), info);
        write(Path::new(DIR), &format!("{}-{:012}.txt", program, time), &text);
    }));
}

fn write(dir: &Path, name: &str, text: &str) {
    if fs::create_dir_all(dir).and_then(|()| fs::write(dir.join(name), text)).is_err() {
        return;
    }
    for old in records(dir).into_iter().rev().skip(KEPT) {
        let _ = fs::remove_file(dir.join(old));
    }
}

/// The names of the records, oldest first.
pub fn records(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".txt"))
        .collect();
    // By the time in the name, whichever program it was.
    names.sort_by_key(|n| n.rsplit('-').next().unwrap_or("").to_string());
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_records_are_kept() {
        let dir = std::env::temp_dir().join(format!("crash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for n in 0..14 {
            write(&dir, &format!("{}-{:012}.txt", if n % 2 == 0 { "desk" } else { "svcd" }, n), "x");
        }
        let left = records(&dir);
        assert_eq!(left.len(), KEPT);
        assert_eq!((left[0].as_str(), left[KEPT - 1].as_str()), ("desk-000000000004.txt", "svcd-000000000013.txt"));
        let _ = fs::remove_dir_all(&dir);
    }
}
