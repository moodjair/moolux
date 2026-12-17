//! `du` with GNU's options.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::applets::emsg;
use super::system::fmt_time;
use crate::regex::glob_match;

type Res = Result<i32, String>;

/// How a size is written.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    /// Whole units of so many bytes, rounded up; with the suffix if one was asked for.
    Block(u64, &'static str),
    /// `4.0K`, `12M`: powers of 1024, or of 1000 with `--si`.
    Human(u64),
}

struct Options {
    all: bool,
    apparent: bool,
    inodes: bool,
    separate: bool,
    total: bool,
    one_system: bool,
    follow: bool,
    time: bool,
    end: char,
    unit: Unit,
    depth: usize,
    exclude: Vec<String>,
}

/// GNU's human sizes: one decimal below ten, always rounded up.
pub(super) fn human(bytes: u64, base: u64) -> String {
    let letters = if base == 1024 { ["K", "M", "G", "T", "P"] } else { ["k", "M", "G", "T", "P"] };
    if bytes < base {
        return bytes.to_string();
    }
    let mut unit = base as u128;
    let mut k = 0;
    while bytes as u128 >= unit * base as u128 && k + 1 < letters.len() {
        unit *= base as u128;
        k += 1;
    }
    let tenths = (bytes as u128 * 10).div_ceil(unit);
    if tenths < 100 {
        return format!("{}.{}{}", tenths / 10, tenths % 10, letters[k]);
    }
    let whole = (bytes as u128).div_ceil(unit);
    if whole >= base as u128 && k + 1 < letters.len() {
        return format!("1.0{}", letters[k + 1]);
    }
    format!("{}{}", whole, letters[k])
}

/// `1K`, `M`, `KB`, `4096`: the size of a block, and the suffix GNU prints when the
/// number was left out.
fn block(text: &str) -> Option<Unit> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, letters) = text.split_at(digits);
    let n: u64 = if number.is_empty() { 1 } else { number.parse().ok()? };
    let (size, suffix): (u64, &str) = match letters {
        "" => (1, ""),
        "K" | "KiB" => (1 << 10, "K"),
        "M" | "MiB" => (1 << 20, "M"),
        "G" | "GiB" => (1 << 30, "G"),
        "T" | "TiB" => (1 << 40, "T"),
        "KB" => (1000, "kB"),
        "MB" => (1_000_000, "MB"),
        "GB" => (1_000_000_000, "GB"),
        _ => return None,
    };
    let size = n.checked_mul(size).filter(|s| *s > 0)?;
    Some(Unit::Block(size, if number.is_empty() { suffix } else { "" }))
}

fn amount(o: &Options, value: u64) -> String {
    match o.unit {
        _ if o.inodes => value.to_string(),
        Unit::Human(base) => human(value, base),
        Unit::Block(size, suffix) => format!("{}{}", value.div_ceil(size), suffix),
    }
}

fn line(o: &Options, value: u64, changed: i64, name: &str) {
    if o.time {
        print!("{}\t{}\t{}{}", amount(o, value), fmt_time(changed, "%Y-%m-%d %H:%M"), name, o.end);
    } else {
        print!("{}\t{}{}", amount(o, value), name, o.end);
    }
}

struct Walk<'a> {
    o: &'a Options,
    /// Files with more than one name are counted once.
    seen: HashSet<(u64, u64)>,
    rc: i32,
}

impl Walk<'_> {
    /// The size of `p` with all below it, and when the newest of that changed.
    fn go(&mut self, p: &Path, name: &str, level: usize, device: u64) -> (u64, i64) {
        let meta = if self.o.follow { fs::metadata(p) } else { fs::symlink_metadata(p) };
        let m = match meta {
            Ok(m) => m,
            Err(e) => {
                eprintln!("du: cannot access '{}': {}", name, emsg(&e));
                self.rc = 1;
                return (0, 0);
            }
        };
        if level > 0 && self.o.one_system && m.dev() != device {
            return (0, 0);
        }
        if (m.nlink() > 1 || self.o.follow) && !self.seen.insert((m.dev(), m.ino())) {
            return (0, 0);
        }
        let own = if self.o.inodes {
            1
        } else if self.o.apparent {
            // As GNU: a directory has no size of its own here.
            if m.is_dir() { 0 } else { m.len() }
        } else {
            m.blocks() * 512
        };
        let (mut total, mut under) = (own, 0);
        let mut changed = m.mtime();
        if m.is_dir() {
            match fs::read_dir(p) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        let file = entry.file_name().to_string_lossy().into_owned();
                        let child = format!("{}{}{}", name, if name.ends_with('/') { "" } else { "/" }, file);
                        if self.o.exclude.iter().any(|x| glob_match(x, &file) || glob_match(x, &child)) {
                            continue;
                        }
                        let below_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                        let (size, when) = self.go(&entry.path(), &child, level + 1, device);
                        if below_dir {
                            under += size;
                        } else {
                            total += size;
                        }
                        changed = changed.max(when);
                    }
                }
                Err(e) => {
                    eprintln!("du: cannot read directory '{}': {}", name, emsg(&e));
                    self.rc = 1;
                }
            }
        }
        // What is printed: with -S, without the directories below.
        let shown = if self.o.separate { total } else { total + under };
        if level == 0 || (level <= self.o.depth && (m.is_dir() || self.o.all)) {
            line(self.o, shown, changed, name);
        }
        (total + under, changed)
    }
}

pub fn du(args: &[String]) -> Res {
    let mut o = Options {
        all: false, apparent: false, inodes: false, separate: false, total: false, one_system: false,
        follow: false, time: false, end: '\n', unit: Unit::Block(1024, ""), depth: usize::MAX, exclude: Vec::new(),
    };
    let mut names: Vec<String> = Vec::new();
    let (mut summarize, mut depth, mut from) = (false, None, None);
    let mut it = args.iter();
    let mut options = true;
    while let Some(a) = it.next() {
        if !options || !a.starts_with('-') || a == "-" {
            names.push(a.clone());
            continue;
        }
        if a == "--" {
            options = false;
            continue;
        }
        let number = |v: &str| v.parse::<usize>().map_err(|_| format!("invalid maximum depth '{}'", v));
        if let Some(long) = a.strip_prefix("--") {
            let (flag, value) = match long.split_once('=') {
                Some((f, v)) => (f, Some(v.to_string())),
                None => (long, None),
            };
            let mut argument = || value.clone().or_else(|| it.next().cloned()).ok_or_else(|| format!("option '--{}' requires an argument", flag));
            match flag {
                "all" => o.all = true,
                "apparent-size" => o.apparent = true,
                "bytes" => (o.apparent, o.unit) = (true, Unit::Block(1, "")),
                "total" => o.total = true,
                "summarize" => summarize = true,
                "human-readable" => o.unit = Unit::Human(1024),
                "si" => o.unit = Unit::Human(1000),
                "separate-dirs" => o.separate = true,
                "one-file-system" => o.one_system = true,
                "dereference" => o.follow = true,
                "no-dereference" => o.follow = false,
                "null" => o.end = '\0',
                "inodes" => o.inodes = true,
                "time" => o.time = true,
                "max-depth" => depth = Some(number(&argument()?)?),
                "block-size" => {
                    let v = argument()?;
                    o.unit = block(&v).ok_or_else(|| format!("invalid --block-size argument '{}'", v))?;
                }
                "exclude" => o.exclude.push(argument()?),
                "files0-from" => from = Some(argument()?),
                _ => return Err(format!("unrecognized option '{}'", a)),
            }
            continue;
        }
        let mut letters = a[1..].chars();
        while let Some(c) = letters.next() {
            let mut argument = || {
                let rest: String = letters.by_ref().collect();
                if rest.is_empty() { it.next().cloned().ok_or_else(|| format!("option requires an argument -- '{}'", c)) } else { Ok(rest) }
            };
            match c {
                'a' => o.all = true,
                'b' => (o.apparent, o.unit) = (true, Unit::Block(1, "")),
                'c' => o.total = true,
                's' => summarize = true,
                'h' => o.unit = Unit::Human(1024),
                'k' => o.unit = Unit::Block(1024, ""),
                'm' => o.unit = Unit::Block(1 << 20, ""),
                'S' => o.separate = true,
                'x' => o.one_system = true,
                'L' => o.follow = true,
                'P' => o.follow = false,
                '0' => o.end = '\0',
                'd' => depth = Some(number(&argument()?)?),
                'B' => {
                    let v = argument()?;
                    o.unit = block(&v).ok_or_else(|| format!("invalid -B argument '{}'", v))?;
                }
                _ => return Err(format!("invalid option -- '{}'", c)),
            }
        }
    }
    o.depth = match (summarize, depth) {
        (true, Some(d)) if d > 0 => return Err("summarizing conflicts with --max-depth".into()),
        (true, _) => 0,
        (false, d) => d.unwrap_or(usize::MAX),
    };
    if let Some(source) = from {
        let mut data = Vec::new();
        let read = if source == "-" { std::io::stdin().read_to_end(&mut data).map(drop) } else { fs::File::open(&source).and_then(|mut f| f.read_to_end(&mut data).map(drop)) };
        read.map_err(|e| format!("{}: {}", source, emsg(&e)))?;
        names.extend(data.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8_lossy(n).into_owned()));
    } else if names.is_empty() {
        names.push(".".into());
    }
    let mut walk = Walk { o: &o, seen: HashSet::new(), rc: 0 };
    let (mut all, mut newest) = (0, i64::MIN);
    for name in &names {
        let device = fs::metadata(name).map_or(0, |m| m.dev());
        let (size, changed) = walk.go(Path::new(name), name, 0, device);
        all += size;
        newest = newest.max(changed);
    }
    let rc = walk.rc;
    if o.total {
        line(&o, all, newest, "total");
    }
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_as_gnu_writes_them() {
        assert_eq!(human(0, 1024), "0");
        assert_eq!(human(1000, 1024), "1000");
        assert_eq!(human(4096, 1024), "4.0K");
        assert_eq!(human(4097, 1024), "4.1K");
        assert_eq!(human(10 * 1024, 1024), "10K");
        assert_eq!(human(1_048_575, 1024), "1.0M");
        assert_eq!(human(1500, 1000), "1.5k");
        assert!(block("1K") == Some(Unit::Block(1024, "")));
        assert!(block("M") == Some(Unit::Block(1 << 20, "M")));
        assert!(block("x").is_none() && block("0").is_none());
    }
}
