//! `df` with GNU's columns and options.

use std::fs;
use std::os::unix::fs::MetadataExt;

use crate::applets::du::human;
use crate::applets::emsg;
use rustix::fs::statvfs;

type Res = Result<i32, String>;

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Block(u64),
    Human(u64),
}

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Source,
    Type,
    Itotal,
    Iused,
    Iavail,
    Ipcent,
    Size,
    Used,
    Avail,
    Pcent,
    File,
    Target,
}

const FIELDS: [(&str, Column); 12] = [
    ("source", Column::Source), ("fstype", Column::Type), ("itotal", Column::Itotal), ("iused", Column::Iused),
    ("iavail", Column::Iavail), ("ipcent", Column::Ipcent), ("size", Column::Size), ("used", Column::Used),
    ("avail", Column::Avail), ("pcent", Column::Pcent), ("file", Column::File), ("target", Column::Target),
];

struct Mount {
    source: String,
    target: String,
    kind: String,
}

/// One row: what is counted, in bytes and in inodes (total, used, free to users).
#[derive(Default, Clone, Copy)]
struct Numbers {
    bytes: [u64; 3],
    inodes: [u64; 3],
}

/// `/proc/mounts` writes space, tab, newline and backslash as `\040` and friends.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        match rest.get(i + 1..i + 4).and_then(|o| u8::from_str_radix(o, 8).ok()) {
            Some(b) => (out.push(b as char), rest = &rest[i + 4..]),
            None => (out.push('\\'), rest = &rest[i + 1..]),
        };
    }
    out + rest
}

fn mounts() -> Result<Vec<Mount>, String> {
    let text = fs::read_to_string("/proc/mounts").map_err(|e| format!("/proc/mounts: {}", emsg(&e)))?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut w = l.split(' ');
            Some(Mount { source: unescape(w.next()?), target: unescape(w.next()?), kind: w.next()?.to_string() })
        })
        .collect())
}

fn remote(m: &Mount) -> bool {
    matches!(m.kind.as_str(), "nfs" | "nfs4" | "cifs" | "smb3" | "fuse.sshfs" | "9p" | "afs") || m.source.contains(':')
}

fn numbers(at: &str) -> Option<Numbers> {
    let s = statvfs(at).ok()?;
    let block = s.f_frsize;
    let total = (s.f_blocks).saturating_mul(block);
    Some(Numbers {
        bytes: [total, total.saturating_sub((s.f_bfree).saturating_mul(block)), (s.f_bavail).saturating_mul(block)],
        inodes: [s.f_files, (s.f_files).saturating_sub(s.f_ffree), s.f_favail],
    })
}

/// GNU's percentage: of what users can fill, rounded up.
fn percent(used: u64, free: u64) -> String {
    match used.checked_add(free) {
        Some(0) | None => "-".into(),
        Some(all) => format!("{}%", (used as u128 * 100).div_ceil(all as u128)),
    }
}

fn amount(unit: Unit, bytes: u64) -> String {
    match unit {
        Unit::Human(base) => human(bytes, base),
        Unit::Block(size) => bytes.div_ceil(size).to_string(),
    }
}

fn header(c: Column, unit: Unit, posix: bool, chosen: bool) -> String {
    match c {
        Column::Source => "Filesystem".into(),
        Column::Type => "Type".into(),
        Column::Itotal => "Inodes".into(),
        Column::Iused => "IUsed".into(),
        Column::Iavail => "IFree".into(),
        Column::Ipcent => "IUse%".into(),
        Column::Size => match unit {
            Unit::Human(_) => "Size".into(),
            Unit::Block(1024) if posix => "1024-blocks".into(),
            Unit::Block(n) if n % (1 << 30) == 0 => format!("{}G-blocks", n >> 30),
            Unit::Block(n) if n % (1 << 20) == 0 => format!("{}M-blocks", n >> 20),
            Unit::Block(n) if n % 1024 == 0 => format!("{}K-blocks", n >> 10),
            Unit::Block(n) => format!("{}B-blocks", n),
        },
        Column::Used => "Used".into(),
        Column::Avail => if chosen || matches!(unit, Unit::Human(_)) { "Avail".into() } else { "Available".into() },
        Column::Pcent => if posix { "Capacity".into() } else { "Use%".into() },
        Column::File => "File".into(),
        Column::Target => "Mounted on".into(),
    }
}

fn cell(c: Column, unit: Unit, m: &Mount, n: &Numbers, file: &str) -> String {
    match c {
        Column::Source => m.source.clone(),
        Column::Type => m.kind.clone(),
        Column::Itotal => inodes(unit, n.inodes[0]),
        Column::Iused => inodes(unit, n.inodes[1]),
        Column::Iavail => inodes(unit, n.inodes[2]),
        Column::Ipcent => percent(n.inodes[1], n.inodes[2]),
        Column::Size => amount(unit, n.bytes[0]),
        Column::Used => amount(unit, n.bytes[1]),
        Column::Avail => amount(unit, n.bytes[2]),
        Column::Pcent => percent(n.bytes[1], n.bytes[2]),
        Column::File => file.to_string(),
        Column::Target => m.target.clone(),
    }
}

fn inodes(unit: Unit, count: u64) -> String {
    match unit {
        Unit::Human(base) => human(count, base),
        Unit::Block(_) => count.to_string(),
    }
}

fn block(text: &str) -> Option<Unit> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, letters) = text.split_at(digits);
    let n: u64 = if number.is_empty() { 1 } else { number.parse().ok()? };
    let size: u64 = match letters {
        "" => 1,
        "K" | "KiB" => 1 << 10,
        "M" | "MiB" => 1 << 20,
        "G" | "GiB" => 1 << 30,
        "T" | "TiB" => 1 << 40,
        "KB" => 1000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        _ => return None,
    };
    n.checked_mul(size).filter(|s| *s > 0).map(Unit::Block)
}

pub fn df(args: &[String]) -> Res {
    let mut unit = Unit::Block(1024);
    let (mut all, mut posix, mut types, mut inode, mut local, mut total) = (false, false, false, false, false, false);
    let (mut only, mut not): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut output: Option<Vec<Column>> = None;
    let mut files: Vec<String> = Vec::new();
    let mut it = args.iter();
    let mut options = true;
    while let Some(a) = it.next() {
        if !options || !a.starts_with('-') || a == "-" {
            files.push(a.clone());
            continue;
        }
        if a == "--" {
            options = false;
            continue;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (flag, value) = match long.split_once('=') {
                Some((f, v)) => (f, Some(v.to_string())),
                None => (long, None),
            };
            let mut argument = || value.clone().or_else(|| it.next().cloned()).ok_or_else(|| format!("option '--{}' requires an argument", flag));
            match flag {
                "all" => all = true,
                "human-readable" => unit = Unit::Human(1024),
                "si" => unit = Unit::Human(1000),
                "inodes" => inode = true,
                "local" => local = true,
                "portability" => posix = true,
                "print-type" => types = true,
                "total" => total = true,
                "sync" | "no-sync" => {}
                "type" => only.push(argument()?),
                "exclude-type" => not.push(argument()?),
                "block-size" => {
                    let v = argument()?;
                    unit = block(&v).ok_or_else(|| format!("invalid --block-size argument '{}'", v))?;
                }
                "output" => {
                    let mut columns = Vec::new();
                    match &value {
                        None => columns.extend(FIELDS.iter().map(|f| f.1)),
                        Some(list) => {
                            for name in list.split(',') {
                                let field = FIELDS.iter().find(|f| f.0 == name).ok_or_else(|| format!("option --output: field '{}' unknown", name))?;
                                columns.push(field.1);
                            }
                        }
                    }
                    output = Some(columns);
                }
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
                'a' => all = true,
                'h' => unit = Unit::Human(1024),
                'H' => unit = Unit::Human(1000),
                'i' => inode = true,
                'k' => unit = Unit::Block(1024),
                'm' => unit = Unit::Block(1 << 20),
                'l' => local = true,
                'P' => posix = true,
                'T' => types = true,
                'v' => {}
                't' => only.push(argument()?),
                'x' => not.push(argument()?),
                'B' => {
                    let v = argument()?;
                    unit = block(&v).ok_or_else(|| format!("invalid -B argument '{}'", v))?;
                }
                _ => return Err(format!("invalid option -- '{}'", c)),
            }
        }
    }
    let chosen = output.is_some();
    let columns = output.unwrap_or_else(|| {
        use Column::*;
        let mut c = vec![Source];
        if types {
            c.push(Type);
        }
        c.extend(if inode { [Itotal, Iused, Iavail, Ipcent] } else { [Size, Used, Avail, Pcent] });
        c.push(Target);
        c
    });
    let table = mounts()?;
    let wanted = |m: &Mount| (only.is_empty() || only.contains(&m.kind)) && !not.contains(&m.kind) && !(local && remote(m));
    let mut rc = 0;
    let mut rows: Vec<(&Mount, Numbers, String)> = Vec::new();
    if files.is_empty() {
        let mut seen: Vec<(u64, usize)> = Vec::new();
        for m in table.iter().filter(|m| wanted(m)) {
            let Some(n) = numbers(&m.target) else { continue };
            if !all && n.bytes[0] == 0 {
                continue;
            }
            // One line for each file system, however often it is mounted.
            let device = fs::metadata(&m.target).map_or(0, |x| x.dev());
            match seen.iter().find(|s| s.0 == device).map(|s| s.1) {
                Some(at) if !all => {
                    if m.target.len() < rows[at].0.target.len() {
                        rows[at] = (m, n, "-".into());
                    }
                }
                _ => {
                    seen.push((device, rows.len()));
                    rows.push((m, n, "-".into()));
                }
            }
        }
    } else {
        for file in &files {
            let at = match fs::canonicalize(file) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("df: {}: {}", file, emsg(&e));
                    rc = 1;
                    continue;
                }
            };
            // The longest mount point above the file; of equals, the one mounted last.
            let found = table.iter().filter(|m| at.starts_with(&m.target)).max_by_key(|m| m.target.len());
            if let Some(m) = found.filter(|m| wanted(m)) {
                if let Some(n) = numbers(&m.target) {
                    rows.push((m, n, file.clone()));
                }
            }
        }
    }
    if rows.is_empty() {
        if rc == 0 {
            eprintln!("df: no file systems processed");
        }
        return Ok(1);
    }
    let mut lines = vec![columns.iter().map(|&c| header(c, unit, posix, chosen)).collect::<Vec<_>>()];
    for (m, n, file) in &rows {
        lines.push(columns.iter().map(|&c| cell(c, unit, m, n, file)).collect());
    }
    if total {
        let mut sum = Numbers::default();
        for (_, n, _) in &rows {
            for k in 0..3 {
                sum.bytes[k] = sum.bytes[k].saturating_add(n.bytes[k]);
                sum.inodes[k] = sum.inodes[k].saturating_add(n.inodes[k]);
            }
        }
        let labelled = columns.contains(&Column::Source);
        let m = Mount { source: "total".into(), target: if labelled { "-".into() } else { "total".into() }, kind: "-".into() };
        lines.push(columns.iter().map(|&c| cell(c, unit, &m, &sum, "-")).collect());
    }
    let widths: Vec<usize> = (0..columns.len())
        .map(|k| lines.iter().map(|l| l[k].chars().count()).max().unwrap_or(0).max(if columns[k] == Column::Source { 14 } else { 5 }))
        .collect();
    for l in &lines {
        let mut text = String::new();
        for (k, value) in l.iter().enumerate() {
            let left = matches!(columns[k], Column::Source | Column::Type | Column::File | Column::Target);
            if k > 0 {
                text.push(' ');
            }
            if k + 1 == l.len() && left {
                text.push_str(value);
            } else if left {
                text.push_str(&format!("{:<w$}", value, w = widths[k]));
            } else {
                text.push_str(&format!("{:>w$}", value, w = widths[k]));
            }
        }
        println!("{}", text);
    }
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_and_mount_names() {
        assert_eq!(percent(1, 99), "1%");
        assert_eq!(percent(1, 1000), "1%");
        assert_eq!(percent(0, 0), "-");
        assert_eq!(unescape("/media/USB\\040stick"), "/media/USB stick");
        assert_eq!(unescape("a\\b"), "a\\b");
    }
}
