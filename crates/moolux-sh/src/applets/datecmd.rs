//! date with GNU options (-d free-form dates, -u, -I, -R, -r, -f, +FORMAT with flags).

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;

use super::system::{load_zone, now_secs};
use super::{emsg, longopts, path, Opts};

type Res = Result<i32, String>;

const WEEKDAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];
const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

pub(super) fn local_tm(secs: i64) -> libc::tm {
    load_zone();
    // SAFETY: localtime_r fills a zeroed struct.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    }
}

fn mk(tm: &mut libc::tm, utc: bool) -> Option<i64> {
    // SAFETY: mktime/timegm normalise the struct in place.
    let t = unsafe {
        if utc {
            libc::timegm(tm)
        } else {
            tm.tm_isdst = -1;
            libc::mktime(tm)
        }
    };
    (t != -1).then_some(t as i64)
}

fn is_utc() -> bool {
    matches!(std::env::var("TZ").as_deref(), Ok("UTC0") | Ok("UTC") | Ok("UTC0UTC"))
}

/// Parse a GNU-style date string. `now` is the reference for relative words.
pub fn parse(text: &str, now: i64) -> Result<i64, String> {
    let bad = || format!("invalid date '{}'", text);
    let t = text.trim();
    if let Some(e) = t.strip_prefix('@') {
        let n: f64 = e.parse().map_err(|_| bad())?;
        return Ok(n.floor() as i64);
    }
    let utc = is_utc();
    let mut tm = local_tm(now);
    let (mut set_date, mut set_time) = (false, false);
    let mut offset_secs: Option<i64> = None;
    let mut rel: (i64, i64, i64, i64, i64, i64) = (0, 0, 0, 0, 0, 0); // years months days hours minutes seconds
    let mut weekday: Option<(i32, i32)> = None;
    let words: Vec<String> = t.replace(',', " ").split_whitespace().map(|w| w.to_lowercase()).collect();
    let mut i = 0;
    let mut pending_num: Option<i64> = None;
    let unit = |u: &str| -> Option<(usize, i64)> {
        let u = u.trim_end_matches('s');
        Some(match u {
            "year" => (0, 1),
            "month" => (1, 1),
            "fortnight" => (2, 14),
            "week" => (2, 7),
            "day" => (2, 1),
            "hour" => (3, 1),
            "minute" | "min" => (4, 1),
            "second" | "sec" => (5, 1),
            _ => return None,
        })
    };
    let add = |rel: &mut (i64, i64, i64, i64, i64, i64), k: usize, n: i64| match k {
        0 => rel.0 += n,
        1 => rel.1 += n,
        2 => rel.2 += n,
        3 => rel.3 += n,
        4 => rel.4 += n,
        _ => rel.5 += n,
    };
    while i < words.len() {
        let w = words[i].as_str();
        i += 1;
        // Date forms.
        if w.len() >= 8 && w.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) && (w.contains('-') || w.contains('/')) && !w.contains(':') || (w.contains('t') && w.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) && w.contains('-')) {
            let (date_part, time_part) = match w.split_once('t') {
                Some((d, t)) if d.contains('-') => (d, Some(t)),
                _ => (w, None),
            };
            let sep = if date_part.contains('/') { '/' } else { '-' };
            let n: Vec<&str> = date_part.split(sep).collect();
            if n.len() == 3 {
                let nums: Vec<i32> = n.iter().map(|x| x.parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
                let (y, m, d) = if n[0].len() == 4 { (nums[0], nums[1], nums[2]) } else { (nums[2], nums[0], nums[1]) };
                tm.tm_year = if y < 100 { (if y < 69 { 2000 + y } else { 1900 + y }) - 1900 } else { y - 1900 };
                tm.tm_mon = m - 1;
                tm.tm_mday = d;
                set_date = true;
                if !set_time {
                    tm.tm_hour = 0;
                    tm.tm_min = 0;
                    tm.tm_sec = 0;
                }
            } else {
                return Err(bad());
            }
            if let Some(tp) = time_part {
                i -= 1;
                let mut words2 = words.clone();
                words2[i] = tp.to_string();
                return parse_rest(text, now, tm, set_date, set_time, &words2[i..], offset_secs, rel, weekday, utc);
            }
            continue;
        }
        if let Some(c) = clock(w) {
            tm.tm_hour = c.0;
            tm.tm_min = c.1;
            tm.tm_sec = c.2;
            set_time = true;
            if let Some(off) = c.3 {
                offset_secs = Some(off);
            }
            continue;
        }
        // "5pm", "5 pm"
        if let Some(h) = w.strip_suffix("pm").or_else(|| w.strip_suffix("am")).and_then(|x| x.parse::<i32>().ok()) {
            let pm = w.ends_with("pm");
            tm.tm_hour = h % 12 + if pm { 12 } else { 0 };
            tm.tm_min = 0;
            tm.tm_sec = 0;
            set_time = true;
            continue;
        }
        if (w == "pm" || w == "am") && pending_num.is_some() {
            tm.tm_hour = (pending_num.take().unwrap() as i32) % 12 + if w == "pm" { 12 } else { 0 };
            tm.tm_min = 0;
            tm.tm_sec = 0;
            set_time = true;
            continue;
        }
        match w {
            "now" | "today" => {
                if w == "today" && !set_time {
                    // Keep the current time of day.
                }
                continue;
            }
            "yesterday" => {
                rel.2 -= 1;
                continue;
            }
            "tomorrow" => {
                rel.2 += 1;
                continue;
            }
            "midnight" => {
                tm.tm_hour = 0;
                tm.tm_min = 0;
                tm.tm_sec = 0;
                set_time = true;
                continue;
            }
            "noon" => {
                tm.tm_hour = 12;
                tm.tm_min = 0;
                tm.tm_sec = 0;
                set_time = true;
                continue;
            }
            "ago" => {
                rel = (-rel.0, -rel.1, -rel.2, -rel.3, -rel.4, -rel.5);
                continue;
            }
            "utc" | "gmt" | "z" => {
                offset_secs = Some(0);
                continue;
            }
            "next" | "last" | "this" | "previous" => {
                let dir: i64 = match w {
                    "next" => 1,
                    "this" => 0,
                    _ => -1,
                };
                let Some(what) = words.get(i) else { return Err(bad()) };
                i += 1;
                if let Some(wd) = WEEKDAYS.iter().position(|d| d.starts_with(&what[..what.len().min(3)]) && what.len() >= 3) {
                    weekday = Some((wd as i32, dir as i32));
                } else if let Some((k, mul)) = unit(what) {
                    add(&mut rel, k, dir * mul);
                } else {
                    return Err(bad());
                }
                continue;
            }
            _ => {}
        }
        if let Some(wd) = WEEKDAYS.iter().position(|d| w.len() >= 3 && d.starts_with(w.trim_end_matches('.'))) {
            weekday = Some((wd as i32, 0));
            continue;
        }
        if let Some(m) = MONTHS.iter().position(|mn| w.len() >= 3 && mn.starts_with(w.trim_end_matches('.'))) {
            tm.tm_mon = m as i32;
            set_date = true;
            if !set_time {
                tm.tm_hour = 0;
                tm.tm_min = 0;
                tm.tm_sec = 0;
            }
            // "Mar 4 2021" or "March 4"
            if let Some(d) = words.get(i).and_then(|x| x.trim_end_matches(['s', 't', 'n', 'd', 'r', 'h']).parse::<i32>().ok()) {
                tm.tm_mday = d;
                i += 1;
                if let Some(y) = words.get(i).and_then(|x| x.parse::<i32>().ok()).filter(|&y| y >= 1000) {
                    tm.tm_year = y - 1900;
                    i += 1;
                }
            }
            continue;
        }
        // Numbers: "4 march 2021", "2 days", "+3 hours", "2021"
        let signed = w.strip_prefix('+').unwrap_or(w);
        if let Ok(n) = signed.parse::<i64>() {
            if let Some(next) = words.get(i) {
                if let Some((k, mul)) = unit(next) {
                    add(&mut rel, k, n * mul);
                    i += 1;
                    continue;
                }
                if let Some(m) = MONTHS.iter().position(|mn| next.len() >= 3 && mn.starts_with(next.trim_end_matches('.'))) {
                    tm.tm_mday = n as i32;
                    tm.tm_mon = m as i32;
                    set_date = true;
                    if !set_time {
                        tm.tm_hour = 0;
                        tm.tm_min = 0;
                        tm.tm_sec = 0;
                    }
                    i += 1;
                    if let Some(y) = words.get(i).and_then(|x| x.parse::<i32>().ok()).filter(|&y| y >= 1000) {
                        tm.tm_year = y - 1900;
                        i += 1;
                    }
                    continue;
                }
                if next == "am" || next == "pm" {
                    pending_num = Some(n);
                    continue;
                }
            }
            if (1000..=9999).contains(&n) && w.len() == 4 {
                tm.tm_year = n as i32 - 1900;
                continue;
            }
            return Err(bad());
        }
        if let Some((sign, rest)) = w.strip_prefix('+').map(|r| (1, r)).or_else(|| w.strip_prefix('-').map(|r| (-1, r))) {
            // Zone offsets such as +0530 or +05:30.
            let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() == 4 || digits.len() == 2 {
                let h: i64 = digits[..2].parse().unwrap_or(0);
                let m: i64 = if digits.len() == 4 { digits[2..].parse().unwrap_or(0) } else { 0 };
                offset_secs = Some(sign * (h * 3600 + m * 60));
                continue;
            }
        }
        return Err(bad());
    }
    parse_rest(text, now, tm, set_date, set_time, &[], offset_secs, rel, weekday, utc)
}

#[allow(clippy::too_many_arguments)]
fn parse_rest(
    text: &str,
    now: i64,
    mut tm: libc::tm,
    set_date: bool,
    set_time: bool,
    more: &[String],
    mut offset: Option<i64>,
    rel: (i64, i64, i64, i64, i64, i64),
    weekday: Option<(i32, i32)>,
    utc: bool,
) -> Result<i64, String> {
    let bad = || format!("invalid date '{}'", text);
    let mut rel = rel;
    let mut weekday = weekday;
    for w in more {
        if let Some(c) = clock(w) {
            tm.tm_hour = c.0;
            tm.tm_min = c.1;
            tm.tm_sec = c.2;
            if let Some(off) = c.3 {
                offset = Some(off);
            }
        } else if w == "utc" || w == "gmt" || w == "z" {
            offset = Some(0);
        } else if let Ok(n) = w.parse::<i64>() {
            rel.2 += 0 * n;
        } else {
            return Err(bad());
        }
    }
    let _ = (set_date, set_time, &mut weekday);
    tm.tm_year += rel.0 as i32;
    tm.tm_mon += rel.1 as i32;
    tm.tm_mday += rel.2 as i32;
    tm.tm_hour += rel.3 as i32;
    tm.tm_min += rel.4 as i32;
    tm.tm_sec += rel.5 as i32;
    // Normalise first so weekday arithmetic starts from a real date.
    let (use_utc, off) = match offset {
        Some(o) => (true, o),
        None => (utc, 0),
    };
    let mut t = mk(&mut tm, use_utc).ok_or_else(bad)?;
    if let Some((wd, dir)) = weekday {
        let cur = if use_utc { let mut x: libc::tm = unsafe { std::mem::zeroed() }; unsafe { libc::gmtime_r(&t, &mut x) }; x.tm_wday } else { local_tm(t).tm_wday };
        let mut diff = (wd - cur).rem_euclid(7);
        if dir > 0 && diff == 0 {
            diff = 7;
        }
        if dir < 0 {
            diff = -((cur - wd).rem_euclid(7));
            if diff == 0 {
                diff = -7;
            }
        }
        t += diff as i64 * 86400;
    }
    let _ = now;
    Ok(t - off)
}

/// "05:06", "05:06:07", "05:06:07.123", optionally with Z or an offset.
fn clock(w: &str) -> Option<(i32, i32, i32, Option<i64>)> {
    if !w.contains(':') {
        return None;
    }
    let (body, off) = if let Some(b) = w.strip_suffix('z') {
        (b, Some(0))
    } else if let Some(p) = w.rfind(['+', '-']).filter(|&p| p > 3) {
        let digits: String = w[p + 1..].chars().filter(|c| c.is_ascii_digit()).collect();
        let sign = if w.as_bytes()[p] == b'+' { 1 } else { -1 };
        let h: i64 = digits.get(..2)?.parse().ok()?;
        let m: i64 = digits.get(2..).and_then(|x| x.parse().ok()).unwrap_or(0);
        (&w[..p], Some(sign * (h * 3600 + m * 60)))
    } else {
        (w, None)
    };
    let (body, pm) = if let Some(b) = body.strip_suffix("pm") { (b, Some(true)) } else if let Some(b) = body.strip_suffix("am") { (b, Some(false)) } else { (body, None) };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let h: i32 = parts[0].parse().ok()?;
    let m: i32 = parts[1].parse().ok()?;
    let s: i32 = parts.get(2).map(|s| s.split('.').next().unwrap_or("0").parse().ok()).unwrap_or(Some(0))?;
    let h = match pm {
        Some(true) => h % 12 + 12,
        Some(false) => h % 12,
        None => h,
    };
    Some((h, m, s, off))
}

struct Parts {
    tm: libc::tm,
    secs: i64,
    nsec: i64,
    zone: String,
}

fn parts_of(secs: i64, nsec: i64) -> Parts {
    let tm = local_tm(secs);
    let zone = if tm.tm_zone.is_null() { "UTC".into() } else { unsafe { std::ffi::CStr::from_ptr(tm.tm_zone) }.to_string_lossy().into_owned() };
    Parts { tm, secs, nsec, zone }
}

fn iso_week(tm: &libc::tm) -> (i32, i32) {
    let wday = (tm.tm_wday + 6) % 7; // Monday = 0
    let mut year = tm.tm_year + 1900;
    let mut week = (tm.tm_yday - wday + 10) / 7;
    let leap = |y: i32| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    if week < 1 {
        year -= 1;
        let dec31_wday = (wday - tm.tm_yday - 1).rem_euclid(7);
        let days = if leap(year) { 366 } else { 365 };
        week = (days - 1 - ((dec31_wday + 6) % 7) + (tm.tm_yday + days) - days + 10) / 7;
        week = (tm.tm_yday + days - wday + 10) / 7;
    } else if week == 53 {
        let days = if leap(year) { 366 } else { 365 };
        if tm.tm_yday - wday + 3 >= days {
            week = 1;
            year += 1;
        }
    }
    (year, week)
}

pub fn format(secs: i64, nsec: i64, fmt: &str) -> String {
    let p = parts_of(secs, nsec);
    let tm = &p.tm;
    let abbr_day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let full_day = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let abbr_mon = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let full_mon = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut out = String::new();
    let mut it = fmt.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut pad: Option<char> = None; // '-', '_', '0', '^', '#'
        let mut upper = false;
        let mut width: Option<usize> = None;
        loop {
            match it.peek().copied() {
                Some(f @ ('-' | '_' | '0')) if width.is_none() => {
                    pad = Some(f);
                    it.next();
                }
                Some('^') => {
                    upper = true;
                    it.next();
                }
                Some('#') => {
                    it.next();
                }
                Some(d) if d.is_ascii_digit() => {
                    let mut n = 0;
                    while let Some(x) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n * 10 + x as usize;
                        it.next();
                    }
                    width = Some(n);
                }
                _ => break,
            }
        }
        while matches!(it.peek(), Some('E') | Some('O')) {
            it.next();
        }
        let Some(k) = it.next() else {
            out.push('%');
            break;
        };
        // (value, default width, default pad char) for numeric conversions.
        let num = |v: i64, w: usize, pc: char| -> String {
            let w = width.unwrap_or(w);
            match pad {
                Some('-') => v.to_string(),
                Some('_') => format!("{:>w$}", v, w = w),
                Some('0') => format!("{:0w$}", v, w = w),
                _ => if pc == '0' { format!("{:0w$}", v, w = w) } else { format!("{:>w$}", v, w = w) },
            }
        };
        let text = |s: String| -> String {
            let s = if upper { s.to_uppercase() } else { s };
            match width {
                Some(w) if s.chars().count() < w => format!("{}{}", " ".repeat(w - s.chars().count()), s),
                _ => s,
            }
        };
        let h12 = if tm.tm_hour % 12 == 0 { 12 } else { tm.tm_hour % 12 };
        let piece = match k {
            '%' => "%".to_string(),
            'n' => "\n".into(),
            't' => "\t".into(),
            'a' => text(abbr_day[tm.tm_wday as usize].into()),
            'A' => text(full_day[tm.tm_wday as usize].into()),
            'b' | 'h' => text(abbr_mon[tm.tm_mon as usize].into()),
            'B' => text(full_mon[tm.tm_mon as usize].into()),
            'c' => format(secs, nsec, "%a %b %e %H:%M:%S %Y"),
            'C' => num(((tm.tm_year + 1900) / 100) as i64, 2, '0'),
            'd' => num(tm.tm_mday as i64, 2, '0'),
            'D' => format(secs, nsec, "%m/%d/%y"),
            'e' => num(tm.tm_mday as i64, 2, ' '),
            'F' => format(secs, nsec, "%Y-%m-%d"),
            'g' => num((iso_week(tm).0 % 100) as i64, 2, '0'),
            'G' => num(iso_week(tm).0 as i64, 1, '0'),
            'H' => num(tm.tm_hour as i64, 2, '0'),
            'I' => num(h12 as i64, 2, '0'),
            'j' => num(tm.tm_yday as i64 + 1, 3, '0'),
            'k' => num(tm.tm_hour as i64, 2, ' '),
            'l' => num(h12 as i64, 2, ' '),
            'm' => num(tm.tm_mon as i64 + 1, 2, '0'),
            'M' => num(tm.tm_min as i64, 2, '0'),
            'N' => {
                let digits = width.unwrap_or(9).min(9);
                format!("{:09}", nsec)[..digits].to_string()
            }
            'p' => text(if tm.tm_hour >= 12 { "PM" } else { "AM" }.into()),
            'P' => if tm.tm_hour >= 12 { "pm" } else { "am" }.into(),
            'r' => format(secs, nsec, "%I:%M:%S %p"),
            'R' => format(secs, nsec, "%H:%M"),
            's' => p.secs.to_string(),
            'S' => num(tm.tm_sec as i64, 2, '0'),
            'T' => format(secs, nsec, "%H:%M:%S"),
            'u' => num(if tm.tm_wday == 0 { 7 } else { tm.tm_wday } as i64, 1, '0'),
            'U' => num(((tm.tm_yday + 7 - tm.tm_wday) / 7) as i64, 2, '0'),
            'V' => num(iso_week(tm).1 as i64, 2, '0'),
            'w' => num(tm.tm_wday as i64, 1, '0'),
            'W' => num(((tm.tm_yday + 7 - (tm.tm_wday + 6) % 7) / 7) as i64, 2, '0'),
            'x' => format(secs, nsec, "%m/%d/%y"),
            'X' => format(secs, nsec, "%H:%M:%S"),
            'y' => num(((tm.tm_year + 1900) % 100) as i64, 2, '0'),
            'Y' => num(tm.tm_year as i64 + 1900, 1, '0'),
            'z' => {
                let off = tm.tm_gmtoff;
                let sign = if off < 0 { '-' } else { '+' };
                let a = off.abs();
                format!("{}{:02}{:02}", sign, a / 3600, a % 3600 / 60)
            }
            ':' => {
                if it.peek() == Some(&'z') {
                    it.next();
                    let off = tm.tm_gmtoff;
                    format!("{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, off.abs() / 3600, off.abs() % 3600 / 60)
                } else {
                    ":".into()
                }
            }
            'Z' => text(p.zone.clone()),
            other => format!("%{}", other),
        };
        out.push_str(&piece);
    }
    out
}

pub fn run(args: &[String]) -> Res {
    let args = longopts::expand("date", args);
    // `-I` and `--iso-8601` take an optional value: -Iseconds.
    let mut norm: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "-I" {
            if let Some(n) = args.get(i + 1).filter(|n| ["date", "hours", "minutes", "seconds", "ns"].contains(&n.as_str())) {
                norm.push(format!("-I{}", n));
                i += 2;
                continue;
            }
            norm.push("-Idate".into());
        } else if a == "--rfc-3339" {
            norm.push("-3".into());
        } else {
            norm.push(a.clone());
        }
        i += 1;
    }
    let mut utc = false;
    let (mut date_str, mut reference, mut iso, mut rfc2822, mut rfc3339, mut set, mut file) = (None::<String>, None::<String>, None::<String>, false, None::<String>, None::<String>, None::<String>);
    let mut format_arg: Option<String> = None;
    let mut it = norm.iter();
    let mut operands: Vec<String> = Vec::new();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-u" => utc = true,
            "-d" => date_str = Some(it.next().ok_or("option requires an argument -- 'd'")?.clone()),
            "-r" => reference = Some(it.next().ok_or("option requires an argument -- 'r'")?.clone()),
            "-s" => set = Some(it.next().ok_or("option requires an argument -- 's'")?.clone()),
            "-f" => file = Some(it.next().ok_or("option requires an argument -- 'f'")?.clone()),
            "-R" => rfc2822 = true,
            "-3" => rfc3339 = Some(it.next().cloned().unwrap_or_else(|| "seconds".into())),
            s if s.starts_with("-I") => iso = Some(s[2..].to_string()),
            s if s.starts_with("-d") && s.len() > 2 => date_str = Some(s[2..].to_string()),
            s if s.starts_with('+') => format_arg = Some(s[1..].to_string()),
            s if s.starts_with("--date=") => date_str = Some(s[7..].to_string()),
            s if s.starts_with("--rfc-3339=") => rfc3339 = Some(s[11..].to_string()),
            "--" => operands.extend(it.by_ref().cloned()),
            s if s.starts_with('-') && s.len() > 1 => return Err(format!("invalid option -- '{}'", s.trim_start_matches('-'))),
            s => operands.push(s.to_string()),
        }
    }
    if utc {
        // SAFETY: applets run single-threaded.
        unsafe { std::env::set_var("TZ", "UTC0") };
    }
    for o in &operands {
        if let Some(f) = o.strip_prefix('+') {
            format_arg = Some(f.to_string());
        } else if set.is_none() && o.len() >= 8 && o.chars().all(|c| c.is_ascii_digit()) {
            // MMDDhhmm[[CC]YY][.ss] form of setting the clock.
            set = Some(o.clone());
        } else {
            return Err(format!("invalid date '{}'", o));
        }
    }
    let now = now_secs();
    let fmt = if let Some(f) = format_arg {
        f
    } else if rfc2822 {
        "%a, %d %b %Y %H:%M:%S %z".into()
    } else if let Some(r) = &rfc3339 {
        match r.as_str() {
            "date" => "%Y-%m-%d".into(),
            "seconds" => "%Y-%m-%d %H:%M:%S%:z".into(),
            "ns" => "%Y-%m-%d %H:%M:%S.%N%:z".into(),
            _ => return Err(format!("invalid argument '{}' for '--rfc-3339'", r)),
        }
    } else if let Some(i) = &iso {
        match i.as_str() {
            "" | "date" => "%Y-%m-%d".into(),
            "hours" => "%Y-%m-%dT%H%:z".into(),
            "minutes" => "%Y-%m-%dT%H:%M%:z".into(),
            "seconds" => "%Y-%m-%dT%H:%M:%S%:z".into(),
            "ns" => "%Y-%m-%dT%H:%M:%S,%N%:z".into(),
            _ => return Err(format!("invalid argument '{}' for '--iso-8601'", i)),
        }
    } else {
        "%a %b %e %H:%M:%S %Z %Y".into()
    };
    if let Some(text) = &set {
        let when = if text.chars().all(|c| c.is_ascii_digit()) && text.len() >= 8 {
            let mut tm = local_tm(now);
            tm.tm_mon = text[0..2].parse::<i32>().map_err(|_| "invalid date")? - 1;
            tm.tm_mday = text[2..4].parse().map_err(|_| "invalid date")?;
            tm.tm_hour = text[4..6].parse().map_err(|_| "invalid date")?;
            tm.tm_min = text[6..8].parse().map_err(|_| "invalid date")?;
            tm.tm_sec = 0;
            mk(&mut tm, false).ok_or("invalid date")?
        } else {
            parse(text, now)?
        };
        let ts = libc::timespec { tv_sec: when as _, tv_nsec: 0 };
        // SAFETY: pointer to a live timespec.
        if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
            return Err(format!("cannot set date: {}", emsg(&io::Error::last_os_error())));
        }
        println!("{}", format(when, 0, &fmt));
        return Ok(0);
    }
    let mut rc = 0;
    if let Some(f) = file {
        let text = if f == "-" { io::read_to_string(io::stdin()).map_err(|e| emsg(&e))? } else { fs::read_to_string(path(&f)).map_err(|e| format!("{}: {}", f, emsg(&e)))? };
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            match parse(l, now) {
                Ok(t) => println!("{}", format(t, 0, &fmt)),
                Err(e) => {
                    eprintln!("date: {}", e);
                    rc = 1;
                }
            }
        }
        return Ok(rc);
    }
    let (secs, nsec) = if let Some(r) = reference {
        let m = fs::metadata(path(&r)).map_err(|e| format!("{}: {}", r, emsg(&e)))?;
        (m.mtime(), m.mtime_nsec())
    } else if let Some(d) = date_str {
        let d = if d.is_empty() { "now".to_string() } else { d };
        let frac = d.strip_prefix('@').and_then(|e| e.split_once('.')).map(|x| format!("{:0<9}", x.1)[..9].parse::<i64>().unwrap_or(0)).unwrap_or(0);
        (parse(&d, now)?, frac)
    } else {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        (t.as_secs() as i64, t.subsec_nanos() as i64)
    };
    println!("{}", format(secs, nsec, &fmt));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc() {
        // SAFETY: tests of this module set the same value.
        unsafe { std::env::set_var("TZ", "UTC0") };
    }

    #[test]
    fn formats() {
        utc();
        assert_eq!(format(0, 0, "%Y-%m-%d %H:%M:%S %Z"), "1970-01-01 00:00:00 UTC");
        assert_eq!(format(1614834367, 0, "%a %A %b %B %j %U %w %y %e %p %I"), "Thu Thursday Mar March 063 09 4 21  4 AM 05");
        assert_eq!(format(1614834367, 5, "%-d/%-m/%_H %s %3N"), "4/3/ 5 1614834367 000");
        assert_eq!(format(1700000000, 0, "%D %T %k %l %C %g %G %V %u"), "11/14/23 22:13:20 22 10 20 23 2023 46 2");
        assert_eq!(format(0, 0, "%z %:z"), "+0000 +00:00");
    }

    #[test]
    fn parses_gnu_dates() {
        utc();
        let now = 1614834367; // 2021-03-04 05:06:07
        assert_eq!(parse("@86400", now).unwrap(), 86400);
        assert_eq!(parse("2021-03-04 05:06:07", now).unwrap(), 1614834367);
        assert_eq!(parse("2021-03-04T05:06:07Z", now).unwrap(), 1614834367);
        assert_eq!(parse("2021-03-04", now).unwrap(), 1614816000);
        assert_eq!(parse("2021-03-04 +1 day", now).unwrap(), 1614816000 + 86400);
        assert_eq!(parse("2021-01-31 +1 month", now).unwrap(), parse("2021-03-03", now).unwrap());
        assert_eq!(parse("1 hour ago", now).unwrap(), now - 3600);
        assert_eq!(parse("tomorrow 00:00", now).unwrap(), 1614816000 + 86400);
        assert_eq!(parse("yesterday", now).unwrap(), now - 86400);
        assert_eq!(parse("Mar 4 2021", now).unwrap(), 1614816000);
        assert_eq!(parse("4 March 2021 12:00", now).unwrap(), 1614816000 + 43200);
        assert_eq!(parse("2021-03-04 5pm", now).unwrap(), 1614816000 + 17 * 3600);
        assert_eq!(format(parse("next friday", now).unwrap(), 0, "%F"), "2021-03-05");
        assert_eq!(format(parse("last monday", now).unwrap(), 0, "%F"), "2021-03-01");
        assert!(parse("garbage", now).is_err());
    }
}
