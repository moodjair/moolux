//! The command history kept between shells: `$HISTFILE` (else `~/.sh_history`), so that a new
//! terminal window or tab starts with what the last ones ran.
//!
//! Rules as in other shells' `ignoreboth`: a line that starts with a space is not kept (that is
//! how a password typed on a command line stays out of the file) and neither is a line equal to
//! the one before. The file is private (0600).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// Lines kept in memory (`HISTSIZE`) and in the file before it is cut back (`HISTFILESIZE`).
pub const SIZE: usize = 1000;
pub const FILE_SIZE: usize = 2000;

/// Where the history lives: `$HISTFILE`, else `$HOME/.sh_history`, else `/root/.sh_history`.
pub fn path(histfile: Option<&str>, home: Option<&str>) -> PathBuf {
    match (histfile.filter(|s| !s.is_empty()), home.filter(|s| !s.is_empty() && *s != "/")) {
        (Some(f), _) => PathBuf::from(f),
        (None, Some(h)) => PathBuf::from(h).join(".sh_history"),
        _ => PathBuf::from("/root/.sh_history"),
    }
}

/// Whether `line` (as typed, before trimming) goes into the history after `last`.
pub fn keep(line: &str, last: Option<&String>) -> bool {
    let t = line.trim();
    !t.is_empty() && !line.starts_with(' ') && last.map(String::as_str) != Some(t)
}

/// Add `line` to the history, keeping at most `SIZE` lines. True if it was added.
pub fn record(history: &mut Vec<String>, line: &str) -> bool {
    if !keep(line, history.last()) {
        return false;
    }
    if history.len() >= SIZE {
        history.remove(0);
    }
    history.push(line.trim().to_string());
    true
}

/// Read the file: the last `SIZE` lines. A file grown past `FILE_SIZE` is cut back to them.
/// A missing or unreadable file is an empty history.
pub fn load(path: &PathBuf) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let mut lines: Vec<String> = text.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect();
    if lines.len() > FILE_SIZE {
        lines.drain(..lines.len() - SIZE);
        let _ = write_all(path, &lines);
    } else if lines.len() > SIZE {
        lines.drain(..lines.len() - SIZE);
    }
    lines
}

fn write_all(path: &PathBuf, lines: &[String]) -> std::io::Result<()> {
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    for l in lines {
        writeln!(f, "{}", l)?;
    }
    Ok(())
}

/// Append one line (a failure is silent: a read-only home must not stop the shell).
/// Lines are single-line commands: a newline inside would split into two entries.
pub fn append(path: &PathBuf, line: &str) {
    let line = line.trim().replace('\n', " ");
    if let Ok(mut f) = OpenOptions::new().append(true).create(true).mode(0o600).open(path) {
        let _ = writeln!(f, "{}", line);
    }
}

/// The most recent entry before `from` (an index into `history`) that contains `needle`.
/// Used by Ctrl+R: pressing it again searches further back from the previous hit.
pub fn search_back(history: &[String], needle: &str, from: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    history[..from.min(history.len())].iter().rposition(|h| h.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("moolux-hist-{}-{}", std::process::id(), name));
        let _ = fs::remove_file(&d);
        d
    }

    #[test]
    fn the_file_is_histfile_then_home_then_root() {
        assert_eq!(path(Some("/x/h"), Some("/home/a")), PathBuf::from("/x/h"));
        assert_eq!(path(None, Some("/home/a")), PathBuf::from("/home/a/.sh_history"));
        assert_eq!(path(Some(""), None), PathBuf::from("/root/.sh_history"));
        assert_eq!(path(None, Some("/")), PathBuf::from("/root/.sh_history"), "a bare / is no home");
    }

    #[test]
    fn spaces_and_repeats_are_not_kept() {
        let mut h = Vec::new();
        assert!(record(&mut h, "ls -l"));
        assert!(!record(&mut h, "ls -l"), "same as the one before");
        assert!(!record(&mut h, " mysql -pSECRET"), "leading space: a password stays out");
        assert!(!record(&mut h, "   "));
        assert!(record(&mut h, "pwd"));
        assert!(record(&mut h, "ls -l"), "not the one before any more");
        assert_eq!(h, ["ls -l", "pwd", "ls -l"]);
    }

    #[test]
    fn memory_keeps_the_last_thousand() {
        let mut h = Vec::new();
        for i in 0..SIZE + 5 {
            record(&mut h, &format!("cmd {}", i));
        }
        assert_eq!((h.len(), h[0].as_str()), (SIZE, "cmd 5"));
    }

    #[test]
    fn a_new_shell_reads_what_the_last_one_wrote_and_the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp("roundtrip");
        append(&p, "echo one");
        append(&p, "echo two\nthree");
        assert_eq!(load(&p), ["echo one", "echo two three"]);
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = fs::remove_file(&p);
        assert!(load(&p).is_empty(), "no file: no history");
    }

    #[test]
    fn a_file_past_the_limit_is_cut_back_when_read() {
        let p = tmp("cut");
        for i in 0..FILE_SIZE + 10 {
            append(&p, &format!("c{}", i));
        }
        let h = load(&p);
        assert_eq!((h.len(), h[0].as_str()), (SIZE, "c1010"));
        assert_eq!(load(&p).len(), SIZE, "and the file itself was cut");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn reverse_search_goes_back_from_the_last_hit() {
        let h: Vec<String> = ["make", "ls", "make test", "pwd"].iter().map(|s| s.to_string()).collect();
        let first = search_back(&h, "make", h.len());
        assert_eq!(first, Some(2));
        assert_eq!(search_back(&h, "make", first.unwrap()), Some(0));
        assert_eq!(search_back(&h, "make", 0), None);
        assert_eq!(search_back(&h, "", 4), None);
    }
}
