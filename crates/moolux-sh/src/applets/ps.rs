//! `ps`: the UNIX (`-ef`), BSD (`aux`) and long (`--sort`) spellings of procps.

use std::cmp::Ordering;
use std::fs;

use super::datecmd::local_tm;
use super::system::{meminfo, user_name};

type Res = Result<i32, String>;

/// Clock ticks in a second, as /proc reports them.
const HZ: u64 = 100;

pub(super) struct Proc {
    pub pid: i32,
    ppid: i32,
    pgid: i32,
    sid: i32,
    tty: i32,
    tpgid: i32,
    pub comm: String,
    state: char,
    ticks: u64,
    priority: i64,
    nice: i64,
    threads: u64,
    start: u64,
    vsz_kb: u64,
    rss_kb: u64,
    pub cmdline: String,
    pub uid: u32,
}

/// The fields of /proc/PID/stat that follow the `(name)`.
fn parse_stat(pid: i32, stat: &str) -> Option<Proc> {
    let (l, r) = (stat.find('(')?, stat.rfind(')')?);
    let f: Vec<&str> = stat[r + 1..].split_whitespace().collect();
    let num = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    Some(Proc {
        pid,
        state: f.first().and_then(|s| s.chars().next()).unwrap_or('?'),
        ppid: num(1) as i32,
        pgid: num(2) as i32,
        sid: num(3) as i32,
        tty: num(4) as i32,
        tpgid: num(5) as i32,
        ticks: (num(11) + num(12)).max(0) as u64,
        priority: num(15),
        nice: num(16),
        threads: num(17).max(0) as u64,
        start: num(19).max(0) as u64,
        vsz_kb: num(20).max(0) as u64 / 1024,
        rss_kb: num(21).max(0) as u64 * 4,
        comm: stat.get(l + 1..r)?.to_string(),
        cmdline: String::new(),
        uid: 0,
    })
}

pub(super) fn processes() -> Result<Vec<Proc>, String> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    for e in fs::read_dir("/proc").map_err(|e| e.to_string())?.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(e.path().join("stat")) else {
            continue;
        };
        let Some(mut p) = parse_stat(pid, &stat) else {
            continue;
        };
        let raw = fs::read(e.path().join("cmdline")).unwrap_or_default();
        p.cmdline = String::from_utf8_lossy(&raw).replace(['\0', '\n'], " ").trim().to_string();
        if p.cmdline.is_empty() {
            p.cmdline = format!("[{}]", p.comm);
        }
        p.uid = e.metadata().map(|m| m.uid()).unwrap_or(0);
        out.push(p);
    }
    out.sort_by_key(|p| p.pid);
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Field {
    Pid,
    Ppid,
    Pgid,
    Sid,
    User,
    Uid,
    Comm,
    Args,
    Pcpu,
    Pmem,
    Vsz,
    Rss,
    Stat,
    State,
    Time,
    Bsdtime,
    Etime,
    Etimes,
    Start,
    Stime,
    Nlwp,
    Tty,
    Nice,
    Pri,
    C,
}

/// Name as typed after `-o`/`--sort`, the field, and its header.
const FIELDS: &[(&str, Field, &str)] = &[
    ("pid", Field::Pid, "PID"),
    ("ppid", Field::Ppid, "PPID"),
    ("pgid", Field::Pgid, "PGID"),
    ("pgrp", Field::Pgid, "PGRP"),
    ("sid", Field::Sid, "SID"),
    ("sess", Field::Sid, "SESS"),
    ("user", Field::User, "USER"),
    ("euser", Field::User, "EUSER"),
    ("uname", Field::User, "USER"),
    ("ruser", Field::User, "RUSER"),
    ("uid", Field::Uid, "UID"),
    ("euid", Field::Uid, "EUID"),
    ("comm", Field::Comm, "COMMAND"),
    ("ucmd", Field::Comm, "CMD"),
    ("ucomm", Field::Comm, "COMMAND"),
    ("args", Field::Args, "COMMAND"),
    ("command", Field::Args, "COMMAND"),
    ("cmd", Field::Args, "CMD"),
    ("%cpu", Field::Pcpu, "%CPU"),
    ("pcpu", Field::Pcpu, "%CPU"),
    ("%mem", Field::Pmem, "%MEM"),
    ("pmem", Field::Pmem, "%MEM"),
    ("vsz", Field::Vsz, "VSZ"),
    ("vsize", Field::Vsz, "VSZ"),
    ("rss", Field::Rss, "RSS"),
    ("rssize", Field::Rss, "RSS"),
    ("stat", Field::Stat, "STAT"),
    ("s", Field::State, "S"),
    ("state", Field::State, "S"),
    ("time", Field::Time, "TIME"),
    ("cputime", Field::Time, "TIME"),
    ("bsdtime", Field::Bsdtime, "TIME"),
    ("etime", Field::Etime, "ELAPSED"),
    ("etimes", Field::Etimes, "ELAPSED"),
    ("start", Field::Start, "STARTED"),
    ("start_time", Field::Stime, "START"),
    ("stime", Field::Stime, "STIME"),
    ("nlwp", Field::Nlwp, "NLWP"),
    ("thcount", Field::Nlwp, "THCNT"),
    ("tty", Field::Tty, "TT"),
    ("tt", Field::Tty, "TT"),
    ("tname", Field::Tty, "TTY"),
    ("ni", Field::Nice, "NI"),
    ("nice", Field::Nice, "NI"),
    ("pri", Field::Pri, "PRI"),
    ("c", Field::C, "C"),
];

fn field(name: &str) -> Option<(Field, &'static str)> {
    let name = name.to_ascii_lowercase();
    FIELDS.iter().find(|f| f.0 == name).map(|f| (f.1, f.2))
}

#[derive(Clone)]
struct Column {
    field: Field,
    head: String,
    width: usize,
    left: bool,
}

fn column(field: Field, head: &str) -> Column {
    use Field::*;
    let (width, left) = match field {
        Pid | Ppid | Pgid | Sid => (7, false),
        User => (8, true),
        Uid => (5, false),
        Comm => (15, true),
        Args => (27, true),
        Pcpu | Pmem | Nlwp => (4, false),
        Vsz => (6, false),
        Rss => (5, false),
        Stat => (4, true),
        State => (1, true),
        Time => (8, false),
        Bsdtime => (6, false),
        Etime => (11, false),
        Etimes => (7, false),
        Start => (8, false),
        Stime => (5, true),
        Tty => (8, true),
        Nice | Pri => (3, false),
        C => (2, false),
    };
    Column { field, head: head.to_string(), width: width.max(head.len()), left }
}

fn columns(list: &[(&str, &str)]) -> Vec<Column> {
    list.iter()
        .filter_map(|(name, head)| field(name).map(|f| column(f.0, head)))
        .collect()
}

/// The `-o` list: `name[=header]`, separated by commas or blanks.
fn parse_format(spec: &str) -> Result<Vec<Column>, String> {
    spec.split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(|item| {
            let (name, head) = match item.split_once('=') {
                Some((n, h)) => (n, Some(h)),
                None => (item, None),
            };
            let (f, default) = field(name)
                .ok_or_else(|| format!("unknown user-defined format specifier \"{}\"", name))?;
            Ok(column(f, head.unwrap_or(default)))
        })
        .collect()
}

/// `--sort` keys: `[+|-]name`, comma separated. `true` means descending.
fn parse_sort(spec: &str) -> Result<Vec<(Field, bool)>, String> {
    spec.split(',')
        .map(|k| {
            let (name, down) = match k.strip_prefix('-') {
                Some(n) => (n, true),
                None => (k.strip_prefix('+').unwrap_or(k), false),
            };
            field(name)
                .map(|f| (f.0, down))
                .ok_or_else(|| format!("unknown sort specifier '{}'", name))
        })
        .collect()
}

#[derive(Default)]
struct Args {
    format: Vec<Column>,
    sort: Vec<(Field, bool)>,
    pids: Vec<i32>,
    ppids: Vec<i32>,
    users: Vec<String>,
    names: Vec<String>,
    negate: bool,
    no_headers: bool,
    full: bool,
    long: bool,
    jobs: bool,
    user_format: bool,
    /// Some option had a dash: the UNIX column set rather than the BSD one.
    unix: bool,
    version: bool,
}

fn words(list: &str) -> impl Iterator<Item = &str> {
    list.split([',', ' ']).filter(|s| !s.is_empty())
}

fn numbers(list: &str, out: &mut Vec<i32>) -> Result<(), String> {
    for w in words(list) {
        out.push(w.parse().map_err(|_| format!("process ID list syntax error: '{}'", w))?);
    }
    Ok(())
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.iter().peekable();
    while let Some(arg) = it.next() {
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (long, None),
            };
            let mut value = || {
                inline
                    .clone()
                    .or_else(|| it.next().cloned())
                    .ok_or_else(|| format!("option --{} requires an argument", name))
            };
            match name {
                "sort" => a.sort = parse_sort(&value()?)?,
                "format" => a.format.extend(parse_format(&value()?)?),
                "pid" => {
                    a.unix = true;
                    numbers(&value()?, &mut a.pids)?
                }
                "ppid" => {
                    a.unix = true;
                    numbers(&value()?, &mut a.ppids)?
                }
                "user" | "User" => a.users.extend(words(&value()?).map(String::from)),
                "no-headers" | "no-heading" => a.no_headers = true,
                "forest" | "cumulative" | "headers" => {}
                "version" => a.version = true,
                _ => return Err(format!("unknown gnu long option '--{}'", name)),
            }
            continue;
        }
        let (dash, body) = match arg.strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, arg.as_str()),
        };
        // A bare list of numbers selects processes (`ps 1`).
        if !dash && body.starts_with(|c: char| c.is_ascii_digit()) {
            numbers(body, &mut a.pids)?;
            continue;
        }
        // procps treats `-x` like the BSD `x`.
        a.unix |= dash && body != "x";
        for (i, c) in body.char_indices() {
            let rest = &body[i + c.len_utf8()..];
            // `-aux` is the BSD `aux` with a habit dash, not `-a -u x`.
            let bsd_u = c == 'u' && (!dash || body[..i].contains('a'));
            let takes_value = matches!(c, 'o' | 'p' | 'C' | 'k' | 'U') || (c == 'u' && !bsd_u);
            if takes_value {
                let value = if rest.is_empty() {
                    it.next_if(|v| !v.starts_with('-') || c == 'k').cloned()
                } else {
                    Some(rest.to_string())
                };
                let Some(value) = value else {
                    // `ps -aux`: no user named, so this is the BSD user format.
                    if c == 'u' {
                        a.user_format = true;
                        break;
                    }
                    return Err(format!("option requires an argument -- '{}'", c));
                };
                match c {
                    'o' => a.format.extend(parse_format(&value)?),
                    'p' => numbers(&value, &mut a.pids)?,
                    'C' => a.names.extend(words(&value).map(String::from)),
                    'k' => a.sort = parse_sort(&value)?,
                    _ => a.users.extend(words(&value).map(String::from)),
                }
                break;
            }
            match c {
                'u' => a.user_format = true,
                'f' if dash => a.full = true,
                'F' => a.full = true,
                'l' => a.long = true,
                'j' => a.jobs = true,
                'N' => a.negate = true,
                'h' if !dash => a.no_headers = true,
                // Every process is listed anyway; width and trees are not limited here.
                'a' | 'e' | 'A' | 'x' | 'w' | 'f' | 'H' | 'L' | 'T' => {}
                _ => return Err(format!("unsupported option '{}'", c)),
            }
        }
    }
    Ok(a)
}

/// What the figures that depend on the whole machine are measured against.
struct Machine {
    uptime: u64,
    boot: i64,
    mem_kb: u64,
}

impl Machine {
    fn read() -> Machine {
        let uptime = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.0);
        let boot = fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok()))
            .unwrap_or(0);
        Machine { uptime: (uptime * HZ as f64) as u64, boot, mem_kb: meminfo("MemTotal").max(1) }
    }
}

/// Share of one CPU used since the process started, in tenths of a percent.
fn cpu_permille(p: &Proc, m: &Machine) -> u64 {
    let alive = m.uptime.saturating_sub(p.start).max(1);
    p.ticks * 1000 / alive
}

fn elapsed(p: &Proc, m: &Machine) -> u64 {
    m.uptime.saturating_sub(p.start) / HZ
}

/// `[[DD-]HH:]MM:SS`
fn etime(s: u64) -> String {
    let (d, h, min, sec) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        format!("{}-{:02}:{:02}:{:02}", d, h, min, sec)
    } else if h > 0 {
        format!("{:02}:{:02}:{:02}", h, min, sec)
    } else {
        format!("{:02}:{:02}", min, sec)
    }
}

fn cpu_time(ticks: u64) -> String {
    let s = ticks / HZ;
    let day = if s >= 86400 { format!("{}-", s / 86400) } else { String::new() };
    format!("{}{:02}:{:02}:{:02}", day, s / 3600 % 24, s / 60 % 60, s % 60)
}

fn started(p: &Proc, m: &Machine, long: bool) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let tm = local_tm(m.boot + (p.start / HZ) as i64);
    if elapsed(p, m) >= 86400 {
        let month = MONTHS[tm.tm_mon.clamp(0, 11) as usize];
        format!("{}{}{:02}", month, if long { " " } else { "" }, tm.tm_mday)
    } else if long {
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    } else {
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

fn tty_name(nr: i32) -> String {
    let major = (nr >> 8) & 0xfff;
    let minor = (nr & 0xff) | ((nr >> 12) & 0xfff00);
    match major {
        0 => "?".into(),
        4 if minor < 64 => format!("tty{}", minor),
        4 => format!("ttyS{}", minor - 64),
        136..=143 => format!("pts/{}", (major - 136) * 256 + minor),
        188 => format!("ttyUSB{}", minor),
        _ => format!("{},{}", major, minor),
    }
}

fn stat_flags(p: &Proc) -> String {
    let mut s = p.state.to_string();
    if p.nice < 0 {
        s.push('<');
    } else if p.nice > 0 {
        s.push('N');
    }
    if p.pid == p.sid {
        s.push('s');
    }
    if p.threads > 1 {
        s.push('l');
    }
    if p.tpgid == p.pgid {
        s.push('+');
    }
    s
}

fn cell(f: Field, p: &Proc, m: &Machine) -> String {
    let tenths = |v: u64| format!("{}.{}", v / 10, v % 10);
    match f {
        Field::Pid => p.pid.to_string(),
        Field::Ppid => p.ppid.to_string(),
        Field::Pgid => p.pgid.to_string(),
        Field::Sid => p.sid.to_string(),
        Field::User => user_name(p.uid),
        Field::Uid => p.uid.to_string(),
        Field::Comm => p.comm.clone(),
        Field::Args => p.cmdline.clone(),
        // Like procps: no decimal once it no longer fits the column.
        Field::Pcpu => match cpu_permille(p, m) {
            v if v >= 1000 => (v / 10).to_string(),
            v => tenths(v),
        },
        Field::Pmem => tenths(p.rss_kb * 1000 / m.mem_kb),
        Field::Vsz => p.vsz_kb.to_string(),
        Field::Rss => p.rss_kb.to_string(),
        Field::Stat => stat_flags(p),
        Field::State => p.state.to_string(),
        Field::Time => cpu_time(p.ticks),
        Field::Bsdtime => format!("{}:{:02}", p.ticks / HZ / 60, p.ticks / HZ % 60),
        Field::Etime => etime(elapsed(p, m)),
        Field::Etimes => elapsed(p, m).to_string(),
        Field::Start => started(p, m, true),
        Field::Stime => started(p, m, false),
        Field::Nlwp => p.threads.to_string(),
        Field::Tty => tty_name(p.tty),
        Field::Nice => p.nice.to_string(),
        Field::Pri => (39 - p.priority).to_string(),
        Field::C => (cpu_permille(p, m) / 10).min(99).to_string(),
    }
}

fn compare(f: Field, a: &Proc, b: &Proc, m: &Machine) -> Ordering {
    match f {
        Field::Pid => a.pid.cmp(&b.pid),
        Field::Ppid => a.ppid.cmp(&b.ppid),
        Field::Pgid => a.pgid.cmp(&b.pgid),
        Field::Sid => a.sid.cmp(&b.sid),
        Field::User => user_name(a.uid).cmp(&user_name(b.uid)),
        Field::Uid => a.uid.cmp(&b.uid),
        Field::Comm => a.comm.cmp(&b.comm),
        Field::Args => a.cmdline.cmp(&b.cmdline),
        Field::Pcpu | Field::C => cpu_permille(a, m).cmp(&cpu_permille(b, m)),
        Field::Pmem | Field::Rss => a.rss_kb.cmp(&b.rss_kb),
        Field::Vsz => a.vsz_kb.cmp(&b.vsz_kb),
        Field::Stat | Field::State => a.state.cmp(&b.state),
        Field::Time | Field::Bsdtime => a.ticks.cmp(&b.ticks),
        // A later start is a shorter life.
        Field::Etime | Field::Etimes => b.start.cmp(&a.start),
        Field::Start | Field::Stime => a.start.cmp(&b.start),
        Field::Nlwp => a.threads.cmp(&b.threads),
        Field::Tty => a.tty.cmp(&b.tty),
        Field::Nice => a.nice.cmp(&b.nice),
        Field::Pri => b.priority.cmp(&a.priority),
    }
}

fn line(cols: &[Column], cells: &[String]) -> String {
    let mut out = String::new();
    for (i, (c, text)) in cols.iter().zip(cells).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let pad = " ".repeat(c.width.saturating_sub(text.chars().count()));
        // The last column is neither cut nor padded.
        if c.left {
            out.push_str(text);
            if i + 1 < cols.len() {
                out.push_str(&pad);
            }
        } else {
            out.push_str(&pad);
            out.push_str(text);
        }
    }
    out
}

fn layout(a: &Args) -> Vec<Column> {
    if !a.format.is_empty() {
        return a.format.clone();
    }
    if a.user_format {
        columns(&[
            ("user", "USER"), ("pid", "PID"), ("%cpu", "%CPU"), ("%mem", "%MEM"), ("vsz", "VSZ"),
            ("rss", "RSS"), ("tty", "TTY"), ("stat", "STAT"), ("stime", "START"), ("bsdtime", "TIME"),
            ("args", "COMMAND"),
        ])
    } else if a.full {
        columns(&[
            ("user", "UID"), ("pid", "PID"), ("ppid", "PPID"), ("c", "C"), ("stime", "STIME"),
            ("tty", "TTY"), ("time", "TIME"), ("args", "CMD"),
        ])
    } else if a.long {
        columns(&[
            ("s", "S"), ("uid", "UID"), ("pid", "PID"), ("ppid", "PPID"), ("c", "C"), ("pri", "PRI"),
            ("ni", "NI"), ("vsz", "VSZ"), ("tty", "TTY"), ("time", "TIME"), ("comm", "CMD"),
        ])
    } else if a.jobs {
        columns(&[
            ("pid", "PID"), ("pgid", "PGID"), ("sid", "SID"), ("tty", "TTY"), ("time", "TIME"),
            ("comm", "CMD"),
        ])
    } else if a.unix {
        columns(&[("pid", "PID"), ("tty", "TTY"), ("time", "TIME"), ("comm", "CMD")])
    } else {
        // Plain `ps` shows whole command lines, which is what people grep for.
        columns(&[
            ("pid", "PID"), ("tty", "TTY"), ("stat", "STAT"), ("bsdtime", "TIME"),
            ("args", "COMMAND"),
        ])
    }
}

/// Keep the processes any of `-p`, `--ppid`, `-u` and `-C` names; all of them without those.
fn selected(a: &Args, p: &Proc) -> bool {
    if a.pids.is_empty() && a.ppids.is_empty() && a.users.is_empty() && a.names.is_empty() {
        return !a.negate;
    }
    let hit = a.pids.contains(&p.pid)
        || a.ppids.contains(&p.ppid)
        || a.names.contains(&p.comm)
        || a.users.iter().any(|u| *u == user_name(p.uid) || u.parse() == Ok(p.uid));
    hit != a.negate
}

pub(super) fn run(args: &[String]) -> Res {
    let a = parse(args)?;
    if a.version {
        println!("ps (MooLux)");
        return Ok(0);
    }
    let m = Machine::read();
    let mut list = processes()?;
    list.retain(|p| selected(&a, p));
    list.sort_by(|x, y| {
        a.sort.iter().fold(Ordering::Equal, |order, &(f, down)| {
            order.then_with(|| {
                let o = compare(f, x, y, &m);
                if down { o.reverse() } else { o }
            })
        })
    });
    let cols = layout(&a);
    let mut out = String::new();
    if !a.no_headers && cols.iter().any(|c| !c.head.is_empty()) {
        let heads: Vec<String> = cols.iter().map(|c| c.head.clone()).collect();
        out.push_str(&line(&cols, &heads));
        out.push('\n');
    }
    for p in &list {
        let cells: Vec<String> = cols.iter().map(|c| cell(c.field, p, &m)).collect();
        out.push_str(&line(&cols, &cells));
        out.push('\n');
    }
    // A closed pipe (`ps aux | head`) is not an error.
    let _ = std::io::Write::write_all(&mut std::io::stdout(), out.as_bytes());
    Ok(i32::from(list.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn spellings() {
        assert!(args("aux").unwrap().user_format);
        assert!(args("-aux").unwrap().user_format);
        assert!(args("-ef").unwrap().full);
        assert_eq!(args("-u root").unwrap().users, ["root"]);
        assert_eq!(args("-p 1,2 --pid=3 4").unwrap().pids, [1, 2, 3, 4]);
        let a = args("-eo pid,comm,%cpu --sort=-%cpu,pid").unwrap();
        assert_eq!(a.format.len(), 3);
        assert_eq!(a.sort, [(Field::Pcpu, true), (Field::Pid, false)]);
        assert_eq!(args("axo pid --sort rss").unwrap().sort, [(Field::Rss, false)]);
        assert!(args("--sort=nothing").is_err());
        assert!(args("-o nothing").is_err());
        assert!(args("-z").is_err());
    }

    #[test]
    fn stat_line_and_times() {
        let p = parse_stat(7, "7 (a ) b) S 1 7 7 34816 7 0 0 0 0 0 250 50 0 0 20 0 2 0 100 2048000 10 0").unwrap();
        assert_eq!((p.comm.as_str(), p.ppid, p.ticks, p.start, p.vsz_kb, p.rss_kb), ("a ) b", 1, 300, 100, 2000, 40));
        assert_eq!(stat_flags(&p), "Ssl+");
        assert_eq!(tty_name(p.tty), "pts/0");
        let m = Machine { uptime: 1100, boot: 0, mem_kb: 1000 };
        assert_eq!(cell(Field::Pcpu, &p, &m), "30.0");
        assert_eq!(cell(Field::Pmem, &p, &m), "4.0");
        assert_eq!(etime(90061), "1-01:01:01");
        assert_eq!(etime(61), "01:01");
        assert_eq!(cpu_time(300), "00:00:03");
    }

    #[test]
    fn empty_headers() {
        let cols = parse_format("pid=,comm=").unwrap();
        assert!(cols.iter().all(|c| c.head.is_empty()));
        assert_eq!(line(&cols, &["5".into(), "sh".into()]), "      5 sh");
    }
}
