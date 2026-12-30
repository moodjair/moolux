//! ls with the GNU options: sorting, long formats and time styles, indicators, colours,
//! columns, recursion, quoting, ignore patterns.

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::files::mode_string;
use super::system::{fmt_time, user_name};
use super::{emsg, longopts, path, Opts};
use crate::regex::glob_match;
use crate::unicode;

type Res = Result<i32, String>;

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Time,
    Size,
    Ext,
    Version,
    None,
}

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    One,
    Columns,
    Across,
    Commas,
    Long,
}

struct Ls {
    layout: Layout,
    all: bool,
    almost: bool,
    human: Option<u64>,
    recursive: bool,
    dir_itself: bool,
    reverse: bool,
    sort: Sort,
    time: char,
    time_style: String,
    classify: bool,
    /// `--file-type`: as `-F`, without the `*` of programs.
    file_type: bool,
    slash: bool,
    inode: bool,
    blocks: bool,
    numeric: bool,
    no_owner: bool,
    no_group: bool,
    deref: bool,
    deref_cmd: bool,
    color: bool,
    quote: bool,
    escape: bool,
    literal: bool,
    hide_control: bool,
    ignore: Vec<String>,
    ignore_backups: bool,
    dirs_first: bool,
    width: usize,
    block_size_k: bool,
}

struct Entry {
    name: String,
    path: PathBuf,
    meta: fs::Metadata,
    target_meta: Option<fs::Metadata>,
}

impl Entry {
    /// The metadata to describe: the link target when -L applies.
    fn m(&self) -> &fs::Metadata {
        self.target_meta.as_ref().unwrap_or(&self.meta)
    }
}

fn human(n: u64, base: u64) -> String {
    if n < base {
        return n.to_string();
    }
    let units = if base == 1000 { ["k", "M", "G", "T", "P", "E"] } else { ["K", "M", "G", "T", "P", "E"] };
    let mut x = n as f64;
    let mut k = 0;
    while x >= base as f64 && k < 5 {
        x /= base as f64;
        k += 1;
    }
    // GNU rounds up.
    let r = (x * 10.0).ceil() / 10.0;
    if r < 10.0 {
        format!("{:.1}{}", r, units[k - 1])
    } else {
        format!("{}{}", x.ceil() as u64, units[k - 1])
    }
}

fn color_for(e: &Entry) -> Option<&'static str> {
    let m = &e.meta;
    let t = m.file_type();
    Some(if t.is_symlink() {
        if e.target_meta.is_none() && fs::metadata(&e.path).is_err() { "40;31;01" } else { "01;36" }
    } else if t.is_dir() {
        if m.mode() & 0o002 != 0 {
            if m.mode() & 0o1000 != 0 { "30;42" } else { "34;42" }
        } else if m.mode() & 0o1000 != 0 {
            "37;44"
        } else {
            "01;34"
        }
    } else if t.is_fifo() {
        "40;33"
    } else if t.is_socket() {
        "01;35"
    } else if t.is_block_device() || t.is_char_device() {
        "40;33;01"
    } else if m.mode() & 0o4000 != 0 {
        "37;41"
    } else if m.mode() & 0o2000 != 0 {
        "30;43"
    } else if m.mode() & 0o111 != 0 {
        "01;32"
    } else {
        let n = e.name.to_lowercase();
        let ext = n.rsplit_once('.').map(|x| x.1).unwrap_or("");
        match ext {
            "tar" | "tgz" | "gz" | "zip" | "xz" | "bz2" | "zst" | "7z" | "rar" | "deb" | "rpm" | "z" | "lz" | "lzma" | "tbz" | "txz" | "jar" => "01;31",
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "svg" | "webp" | "tif" | "tiff" | "mp4" | "mkv" | "avi" | "mov" | "webm" => "01;35",
            "mp3" | "ogg" | "wav" | "flac" | "opus" | "m4a" | "aac" => "00;36",
            _ => return None,
        }
    })
}

fn indicator(l: &Ls, e: &Entry) -> &'static str {
    let t = e.meta.file_type();
    if t.is_dir() {
        return if l.classify || l.slash { "/" } else { "" };
    }
    if !l.classify {
        return "";
    }
    if t.is_symlink() {
        "@"
    } else if t.is_fifo() {
        "|"
    } else if t.is_socket() {
        "="
    } else if !l.file_type && e.meta.mode() & 0o111 != 0 {
        "*"
    } else {
        ""
    }
}

fn shown_name(l: &Ls, name: &str) -> String {
    if l.literal {
        return name.to_string();
    }
    if l.escape {
        let mut out = String::new();
        for c in name.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\\' => out.push_str("\\\\"),
                ' ' => out.push_str("\\ "),
                c if (c as u32) < 32 => out.push_str(&format!("\\{:03o}", c as u32)),
                c => out.push(c),
            }
        }
        return out;
    }
    if l.quote {
        return format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
    }
    if l.hide_control {
        return unicode::shown(name).into_owned();
    }
    name.to_string()
}

fn display(l: &Ls, e: &Entry) -> (String, usize) {
    let shown = shown_name(l, &e.name);
    let ind = indicator(l, e);
    let width = unicode::str_width(&shown) + ind.len();
    let body = match (l.color, color_for(e)) {
        (true, Some(c)) => format!("\x1b[{}m{}\x1b[0m{}", c, shown, ind),
        _ => format!("{}{}", shown, ind),
    };
    (body, width)
}

fn time_of(l: &Ls, m: &fs::Metadata) -> (i64, i64) {
    match l.time {
        'a' => (m.atime(), m.atime_nsec()),
        'c' => (m.ctime(), m.ctime_nsec()),
        _ => (m.mtime(), m.mtime_nsec()),
    }
}

fn format_time(l: &Ls, secs: i64, nsec: i64, now: i64) -> String {
    let recent = (now - secs).abs() < 183 * 86400 / 1 && secs <= now + 3600;
    let recent = recent || (secs > now && secs - now < 3600 && false);
    let style = l.time_style.as_str();
    match style {
        "full-iso" => fmt_time(secs, &format!("%Y-%m-%d %H:%M:%S.{:09} %z", nsec)),
        "long-iso" => fmt_time(secs, "%Y-%m-%d %H:%M"),
        "iso" => fmt_time(secs, if recent { "%m-%d %H:%M" } else { "%Y-%m-%d " }),
        s if s.starts_with('+') => {
            let f = &s[1..];
            let f = match f.split_once('\n') {
                Some((old, new)) => if recent { new } else { old },
                None => f,
            };
            fmt_time(secs, f)
        }
        _ => fmt_time(secs, if recent { "%b %e %H:%M" } else { "%b %e  %Y" }),
    }
}

fn blocks_k(m: &fs::Metadata) -> u64 {
    (m.blocks() * 512).div_ceil(1024)
}

fn sort_entries(l: &Ls, v: &mut [Entry]) {
    if l.sort == Sort::None {
        return;
    }
    v.sort_by(|a, b| {
        use std::cmp::Ordering::*;
        if l.dirs_first {
            let (da, db) = (a.m().is_dir(), b.m().is_dir());
            if da != db {
                return if da { Less } else { Greater };
            }
        }
        let ord = match l.sort {
            Sort::Time => time_of(l, b.m()).cmp(&time_of(l, a.m())),
            Sort::Size => b.m().len().cmp(&a.m().len()),
            Sort::Ext => {
                let ext = |n: &str| n.rsplit_once('.').filter(|x| !x.0.is_empty()).map(|x| x.1.to_string()).unwrap_or_default();
                ext(&a.name).cmp(&ext(&b.name))
            }
            Sort::Version => version_cmp(&a.name, &b.name),
            _ => Equal,
        };
        let ord = ord.then_with(|| a.name.cmp(&b.name));
        if l.reverse && !l.dirs_first { ord.reverse() } else if l.reverse { if a.m().is_dir() == b.m().is_dir() { ord.reverse() } else { ord } } else { ord }
    });
}

fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let (mut s, mut t) = (String::new(), String::new());
                while let Some(d) = x.peek().copied().filter(|c| c.is_ascii_digit()) {
                    s.push(d);
                    x.next();
                }
                while let Some(d) = y.peek().copied().filter(|c| c.is_ascii_digit()) {
                    t.push(d);
                    y.next();
                }
                let (s, t) = (s.trim_start_matches('0'), t.trim_start_matches('0'));
                let o = s.len().cmp(&t.len()).then_with(|| s.cmp(t));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(p), Some(q)) => {
                if p != q {
                    return p.cmp(&q);
                }
                x.next();
                y.next();
            }
        }
    }
}

fn print_entries(l: &Ls, entries: &mut Vec<Entry>, with_total: bool) {
    sort_entries(l, entries);
    let mut out = io::stdout().lock();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let bsize = |m: &fs::Metadata| -> String {
        match l.human {
            Some(b) => human(m.blocks() * 512, b),
            None => blocks_k(m).to_string(),
        }
    };
    if l.layout == Layout::Long {
        if with_total {
            let total: u64 = entries.iter().map(|e| e.m().blocks() * 512).sum();
            let _ = writeln!(out, "total {}", match l.human { Some(b) => human(total, b), None => total.div_ceil(1024).to_string() });
        }
        let size = |m: &fs::Metadata| {
            if m.file_type().is_char_device() || m.file_type().is_block_device() {
                format!("{}, {}", libc::major(m.rdev()), libc::minor(m.rdev()))
            } else if let Some(b) = l.human {
                human(m.len(), b)
            } else {
                m.len().to_string()
            }
        };
        let owner = |id: u32| if l.numeric { id.to_string() } else { user_name(id) };
        let group = |id: u32| if l.numeric { id.to_string() } else { super::sysutils::group_name(id) };
        let rows: Vec<[String; 8]> = entries
            .iter()
            .map(|e| {
                let m = e.m();
                let (s, ns) = time_of(l, m);
                [
                    if l.inode { m.ino().to_string() } else { String::new() },
                    if l.blocks { bsize(m) } else { String::new() },
                    format!("{} {}", mode_string(m), m.nlink()),
                    if l.no_owner { String::new() } else { owner(m.uid()) },
                    if l.no_group { String::new() } else { group(m.gid()) },
                    size(m),
                    format_time(l, s, ns, now),
                    String::new(),
                ]
            })
            .collect();
        let w: Vec<usize> = (0..8).map(|c| rows.iter().map(|r| unicode::str_width(&r[c])).max().unwrap_or(0)).collect();
        for (e, r) in entries.iter().zip(rows.iter()) {
            let mut line = String::new();
            if l.inode {
                line.push_str(&format!("{:>w$} ", r[0], w = w[0]));
            }
            if l.blocks {
                line.push_str(&format!("{:>w$} ", r[1], w = w[1]));
            }
            // "mode nlink": the link count is right-aligned.
            let (mode, nlink) = r[2].split_once(' ').unwrap();
            let nw = rows.iter().map(|x| x[2].split_once(' ').unwrap().1.len()).max().unwrap_or(1);
            line.push_str(&format!("{} {:>nw$} ", mode, nlink, nw = nw));
            if !l.no_owner {
                line.push_str(&format!("{:<w$} ", r[3], w = w[3]));
            }
            if !l.no_group {
                line.push_str(&format!("{:<w$} ", r[4], w = w[4]));
            }
            line.push_str(&format!("{:>w$} {} ", r[5], r[6], w = w[5]));
            line.push_str(&display(l, e).0);
            if e.meta.file_type().is_symlink() {
                if let Ok(t) = fs::read_link(&e.path) {
                    let t = unicode::from_os(t.as_os_str());
                    line.push_str(" -> ");
                    line.push_str(&if l.hide_control { unicode::shown(&t).into_owned() } else { t });
                }
            }
            let _ = out.write_all(&unicode::to_bytes(&line));
            let _ = out.write_all(b"\n");
        }
        return;
    }
    let cells: Vec<(String, usize)> = entries
        .iter()
        .map(|e| {
            let (body, w) = display(l, e);
            let mut pre = String::new();
            let mut pw = 0;
            if l.inode {
                let s = format!("{} ", e.m().ino());
                pw += s.len();
                pre.push_str(&s);
            }
            if l.blocks {
                let s = format!("{} ", bsize(e.m()));
                pw += s.len();
                pre.push_str(&s);
            }
            (format!("{}{}", pre, body), w + pw)
        })
        .collect();
    let mut emit = |s: &str| {
        let _ = out.write_all(&unicode::to_bytes(s));
    };
    match l.layout {
        Layout::One => {
            if with_total && l.blocks {
                let total: u64 = entries.iter().map(|e| e.m().blocks() * 512).sum();
                emit(&format!("total {}\n", match l.human { Some(b) => human(total, b), None => total.div_ceil(1024).to_string() }));
            }
            for (c, _) in &cells {
                emit(c);
                emit("\n");
            }
        }
        Layout::Commas => {
            let mut col = 0;
            for (i, (c, w)) in cells.iter().enumerate() {
                let last = i + 1 == cells.len();
                let piece = if last { c.clone() } else { format!("{}, ", c) };
                if col > 0 && col + w + if last { 0 } else { 1 } > l.width {
                    emit("\n");
                    col = 0;
                }
                emit(&piece);
                col += w + 2;
            }
            if !cells.is_empty() {
                emit("\n");
            }
        }
        _ => {
            if cells.is_empty() {
                return;
            }
            if with_total && l.blocks {
                let total: u64 = entries.iter().map(|e| e.m().blocks() * 512).sum();
                emit(&format!("total {}\n", match l.human { Some(b) => human(total, b), None => total.div_ceil(1024).to_string() }));
            }
            let n = cells.len();
            // The largest number of columns that fits, like GNU.
            let mut cols = n.min((l.width / 3).max(1));
            let across = l.layout == Layout::Across;
            let widths_for = |cols: usize| -> Option<Vec<usize>> {
                let rows = n.div_ceil(cols);
                let mut ws = vec![0usize; cols];
                for (i, (_, w)) in cells.iter().enumerate() {
                    let c = if across { i % cols } else { i / rows };
                    ws[c] = ws[c].max(*w);
                }
                let total: usize = ws.iter().sum::<usize>() + 2 * (cols - 1);
                (total <= l.width).then_some(ws)
            };
            let mut ws = None;
            while cols >= 1 {
                if let Some(w) = widths_for(cols) {
                    ws = Some(w);
                    break;
                }
                cols -= 1;
            }
            let ws = ws.unwrap_or_else(|| vec![cells.iter().map(|c| c.1).max().unwrap_or(1)]);
            let cols = ws.len();
            let rows = n.div_ceil(cols);
            for r in 0..rows {
                let mut line = String::new();
                let mut c = 0;
                loop {
                    let idx = if across { r * cols + c } else { c * rows + r };
                    if c >= cols || idx >= n {
                        break;
                    }
                    let next_exists = if across { r * cols + c + 1 < n && c + 1 < cols } else { (c + 1) * rows + r < n && c + 1 < cols };
                    line.push_str(&cells[idx].0);
                    if next_exists {
                        line.push_str(&" ".repeat(ws[c] - cells[idx].1 + 2));
                    }
                    c += 1;
                }
                emit(&line);
                emit("\n");
            }
        }
    }
}

fn make_entry(l: &Ls, name: String, p: PathBuf, follow: bool) -> io::Result<Entry> {
    let meta = fs::symlink_metadata(&p)?;
    let target_meta = if meta.file_type().is_symlink() && (follow || l.deref) { fs::metadata(&p).ok() } else { None };
    Ok(Entry { name, path: p, meta, target_meta })
}

pub fn run(args: &[String]) -> Res {
    let args = longopts::expand("ls", args);
    let mut known = String::from("aAbBcCdDfFgGhHiklLmnNopPqQrRsStuUvxX1ZjyV0)");
    known.push('%');
    let o = Opts::parse(&args, &known, "wIT@#&%^~*(_")?;
    let tty = io::stdout().is_terminal();
    let color = match o.value('@').unwrap_or("never") {
        "always" | "yes" | "force" => true,
        "auto" | "tty" | "if-tty" => tty && std::env::var("TERM").map(|t| t != "dumb").unwrap_or(true),
        "never" | "no" | "none" => false,
        other => return Err(format!("invalid argument '{}' for '--color'", other)),
    };
    let mut layout = if o.has('l') || o.has('g') || o.has('o') || o.has('n') || o.has('G') && false { Layout::Long } else if o.has('1') { Layout::One } else if tty { Layout::Columns } else { Layout::One };
    if o.has('l') || o.has('g') || o.has('o') || o.has('n') || o.has(')') {
        layout = Layout::Long;
    }
    if let Some(f) = o.value('^') {
        layout = match f {
            "long" | "verbose" => Layout::Long,
            "commas" => Layout::Commas,
            "across" | "horizontal" => Layout::Across,
            "vertical" | "columns" => Layout::Columns,
            "single-column" => Layout::One,
            _ => return Err(format!("invalid argument '{}' for '--format'", f)),
        };
    }
    if layout != Layout::Long {
        if o.has('m') {
            layout = Layout::Commas;
        } else if o.has('x') {
            layout = Layout::Across;
        } else if o.has('C') {
            layout = Layout::Columns;
        }
    }
    let mut sort = if o.has('t') { Sort::Time } else if o.has('S') { Sort::Size } else if o.has('X') { Sort::Ext } else if o.has('v') { Sort::Version } else { Sort::Name };
    if o.has('U') || o.has('f') {
        sort = Sort::None;
    }
    if let Some(s) = o.value('%') {
        sort = match s {
            "size" => Sort::Size,
            "time" => Sort::Time,
            "none" => Sort::None,
            "extension" => Sort::Ext,
            "version" => Sort::Version,
            "name" => Sort::Name,
            _ => return Err(format!("invalid argument '{}' for '--sort'", s)),
        };
    }
    let time = match o.value('&') {
        Some("atime") | Some("access") | Some("use") => 'a',
        Some("ctime") | Some("status") => 'c',
        _ if o.has('u') => 'a',
        _ if o.has('c') => 'c',
        _ => 'm',
    };
    let width = o.value('w').and_then(|w| w.parse().ok()).or_else(|| std::env::var("COLUMNS").ok().and_then(|c| c.parse().ok())).unwrap_or_else(|| if tty { crate::term::term_size().0 } else { 80 });
    let human_base = if o.has('H') { Some(1000) } else if o.has('h') { Some(1024) } else { None };
    let _ = o.has('k');
    let l = Ls {
        layout,
        all: o.has('a') || o.has('f'),
        almost: o.has('A'),
        human: human_base,
        recursive: o.has('R'),
        dir_itself: o.has('d'),
        reverse: o.has('r'),
        sort,
        time,
        time_style: if o.has(')') { "full-iso".into() } else { o.value('#').map(String::from).unwrap_or_else(|| std::env::var("TIME_STYLE").unwrap_or_else(|_| "locale".into())) },
        classify: o.has('F'),
        file_type: false,
        slash: o.has('p'),
        inode: o.has('i'),
        blocks: o.has('s'),
        numeric: o.has('n'),
        no_owner: o.has('g'),
        no_group: o.has('G') || o.has('o'),
        deref: o.has('L'),
        deref_cmd: o.has('D') || o.has('H') && false,
        color,
        quote: o.has('Q'),
        escape: o.has('b'),
        literal: o.has('N') || o.has('0') || !tty && !o.has('q'),
        hide_control: (tty && !o.has('0') && !o.has('N')) || o.has('q'),
        ignore: o.values('I').into_iter().chain(o.values('~')).collect(),
        ignore_backups: o.has('B'),
        dirs_first: o.has('j'),
        width: width.max(10),
        block_size_k: false,
    };
    let _ = l.block_size_k;
    let mut l = l;
    if l.hide_control && !tty {
        l.literal = false;
    }
    if !l.hide_control && !l.escape && !l.quote {
        l.literal = true;
    }
    let style = o.value('*').or(o.has('P').then_some("file-type"));
    match style {
        None => {}
        Some("none") => (l.classify, l.slash) = (false, false),
        Some("slash") => (l.classify, l.slash) = (false, true),
        Some("file-type") => (l.classify, l.file_type) = (true, true),
        Some("classify") => l.classify = true,
        Some(other) => return Err(format!("invalid argument '{}' for '--indicator-style'", other)),
    }
    let targets: Vec<String> = if o.args.is_empty() { vec![".".to_string()] } else { o.args.clone() };
    let (mut files, mut dirs, mut rc) = (Vec::new(), Vec::new(), 0);
    for t in &targets {
        let follow = l.deref_cmd || (l.layout != Layout::Long && !l.dir_itself);
        match make_entry(&l, t.clone(), path(t), false) {
            Ok(mut e) => {
                if e.meta.file_type().is_symlink() && (follow || l.deref) && !l.dir_itself {
                    if let Ok(m) = fs::metadata(&e.path) {
                        if m.is_dir() {
                            e.target_meta = Some(m);
                        }
                    }
                }
                let is_dir = e.m().is_dir();
                if is_dir && !l.dir_itself {
                    dirs.push(e);
                } else {
                    files.push(e);
                }
            }
            Err(e) => {
                eprintln!("ls: cannot access '{}': {}", unicode::shown(t), emsg(&e));
                rc = 2;
            }
        }
    }
    let mut printed = !files.is_empty();
    print_entries(&l, &mut files, false);
    let header = l.recursive || targets.len() > 1;
    sort_entries(&l, &mut dirs);
    let mut stack: Vec<(String, PathBuf)> = dirs.into_iter().rev().map(|e| (e.name, e.path)).collect();
    while let Some((shown, dir)) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) => {
                if header {
                    if printed {
                        println!();
                    }
                    println!("{}:", unicode::shown(&shown));
                    printed = true;
                }
                eprintln!("ls: cannot open directory '{}': {}", unicode::shown(&shown), emsg(&e));
                rc = 2;
                continue;
            }
        };
        let mut entries: Vec<Entry> = Vec::new();
        if l.all {
            for dot in [".", ".."] {
                if let Ok(e) = make_entry(&l, dot.to_string(), dir.join(dot), false) {
                    entries.push(e);
                }
            }
        }
        for e in rd.flatten() {
            let name = unicode::from_os(&e.file_name());
            if name.starts_with('.') && !l.all && !l.almost {
                continue;
            }
            if l.ignore_backups && name.ends_with('~') {
                continue;
            }
            if l.ignore.iter().any(|p| glob_match(p, &name)) {
                continue;
            }
            if let Ok(en) = make_entry(&l, name, e.path(), false) {
                entries.push(en);
            }
        }
        if header {
            if printed {
                println!();
            }
            println!("{}:", unicode::shown(&shown));
        }
        printed = true;
        let subdirs: Vec<(String, PathBuf)> = if l.recursive {
            let mut sorted: Vec<&Entry> = entries.iter().filter(|e| e.meta.is_dir() && e.name != "." && e.name != "..").collect();
            let mut tmp: Vec<Entry> = Vec::new();
            for e in sorted.drain(..) {
                tmp.push(Entry { name: e.name.clone(), path: e.path.clone(), meta: fs::symlink_metadata(&e.path).unwrap_or_else(|_| e.meta.clone()), target_meta: None });
            }
            sort_entries(&l, &mut tmp);
            tmp.into_iter().map(|e| (join_shown(&shown, &e.name), e.path)).collect()
        } else {
            Vec::new()
        };
        print_entries(&l, &mut entries, true);
        for s in subdirs.into_iter().rev() {
            stack.push(s);
        }
    }
    Ok(rc)
}

fn join_shown(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{}{}", dir, name) } else { format!("{}/{}", dir, name) }
}

#[allow(dead_code)]
fn unused(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_sizes_round_up() {
        assert_eq!(human(3000, 1024), "3.0K");
        assert_eq!(human(1024, 1024), "1.0K");
        assert_eq!(human(12 * 1024 * 1024 + 1, 1024), "13M");
        assert_eq!(human(999, 1024), "999");
        assert_eq!(human(1500, 1000), "1.5k");
    }

    #[test]
    fn version_order() {
        assert_eq!(version_cmp("v1.2", "v1.10"), std::cmp::Ordering::Less);
        assert_eq!(version_cmp("a", "a"), std::cmp::Ordering::Equal);
    }
}
