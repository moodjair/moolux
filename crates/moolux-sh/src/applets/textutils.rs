//! Text filters: split, paste, join, nl, fold, tac, rev, shuf, expand, unexpand, column,
//! tsort, factor, numfmt, od, hexdump, xxd.

use std::fs;
use std::io::{self, Read, Write};

use super::{emsg, longopts, path, read_all, Opts};
use crate::regex::Regex;

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "split" => split(args),
        "paste" => paste(args),
        "join" => join(args),
        "nl" => nl(args),
        "fold" => fold(args),
        "tac" => tac(args),
        "rev" => rev(args),
        "shuf" => shuf(args),
        "expand" => expand(args, false),
        "unexpand" => expand(args, true),
        "column" => column(args),
        "tsort" => tsort(args),
        "factor" => factor(args),
        "numfmt" => numfmt(args),
        "od" => od(args),
        "hexdump" => hexdump(args),
        "xxd" => xxd(args),
        _ => return None,
    })
}

/// All operands (or stdin) concatenated; unreadable ones are reported and set `rc`.
fn slurp(prog: &str, files: &[String], rc: &mut i32) -> Vec<u8> {
    let mut all = Vec::new();
    let stdin = ["-".to_string()];
    for f in if files.is_empty() { &stdin[..] } else { files } {
        let r = if f == "-" { io::stdin().lock().read_to_end(&mut all).map(|_| ()) } else { fs::read(path(f)).map(|d| all.extend(d)) };
        if let Err(e) = r {
            eprintln!("{}: {}: {}", prog, f, emsg(&e));
            *rc = 1;
        }
    }
    all
}

fn lines_of(data: &[u8], sep: u8) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = data.split(|&b| b == sep).collect();
    if v.last().map(|l| l.is_empty()).unwrap_or(false) {
        v.pop();
    }
    v
}

pub fn size_arg(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (num, suf) = t.split_at(split);
    let n: u64 = num.parse().map_err(|_| format!("invalid number: '{}'", s))?;
    let mul: u64 = match suf {
        "" | "c" => 1,
        "b" => 512,
        "w" => 2,
        "K" | "k" | "KiB" => 1 << 10,
        "M" | "m" | "MiB" => 1 << 20,
        "G" | "g" | "GiB" => 1 << 30,
        "T" | "TiB" => 1 << 40,
        "KB" | "kB" => 1000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        _ => return Err(format!("invalid number: '{}'", s)),
    };
    Ok(n * mul)
}

// ───────────────────────────── split ─────────────────────────────

fn suffix(n: usize, len: usize, numeric: bool) -> String {
    if numeric {
        format!("{:0w$}", n, w = len)
    } else {
        let mut s = vec![b'a'; len];
        let mut x = n;
        for i in (0..len).rev() {
            s[i] = b'a' + (x % 26) as u8;
            x /= 26;
        }
        String::from_utf8(s).unwrap()
    }
}

fn split(args: &[String]) -> Res {
    let args = longopts::expand("split", args);
    let o = Opts::parse(&args, "dev", "lbCnat13t")?;
    let numeric = o.has('d');
    let data_file = o.args.first().map(String::as_str).unwrap_or("-");
    let prefix = o.args.get(1).cloned().unwrap_or_else(|| "x".into());
    let extra = o.value('1').unwrap_or("").to_string();
    let mut data = Vec::new();
    if data_file == "-" {
        io::stdin().read_to_end(&mut data).map_err(|e| emsg(&e))?;
    } else {
        data = fs::read(path(data_file)).map_err(|e| format!("{}: {}", data_file, emsg(&e)))?;
    }
    let mut chunks: Vec<&[u8]> = Vec::new();
    if let Some(n) = o.value('n') {
        let (kind, count) = match n.rsplit_once('/') {
            Some((k, c)) => (k.to_string(), c.to_string()),
            None => (String::new(), n.to_string()),
        };
        let count: usize = count.parse().map_err(|_| format!("invalid number of chunks: '{}'", n))?;
        if count == 0 {
            return Err(format!("invalid number of chunks: '{}'", n));
        }
        if kind == "l" {
            // Whole lines, each chunk about the same size.
            let total = data.len();
            let mut start = 0;
            for i in 1..=count {
                if start >= total {
                    chunks.push(&data[total..]);
                    continue;
                }
                let target = if i == count { total } else { total * i / count };
                let mut end = target.max(start);
                if i != count {
                    while end < total && (end == 0 || data[end - 1] != b'\n') {
                        end += 1;
                    }
                }
                chunks.push(&data[start..end]);
                start = end;
            }
        } else {
            let total = data.len();
            let (base, rem) = (total / count, total % count);
            let mut start = 0;
            for i in 0..count {
                let len = base + usize::from(i < rem);
                chunks.push(&data[start..start + len]);
                start += len;
            }
        }
    } else if let Some(b) = o.value('b') {
        let n = size_arg(b)? as usize;
        if n == 0 {
            return Err(format!("invalid number of bytes: '{}'", b));
        }
        chunks = data.chunks(n).collect();
    } else if let Some(c) = o.value('C') {
        let n = size_arg(c)? as usize;
        let mut start = 0;
        while start < data.len() {
            let mut end = (start + n).min(data.len());
            if end < data.len() {
                if let Some(p) = data[start..end].iter().rposition(|&b| b == b'\n') {
                    end = start + p + 1;
                }
            }
            chunks.push(&data[start..end]);
            start = end;
        }
    } else {
        let n: usize = match o.value('l') {
            Some(l) => l.parse().map_err(|_| format!("invalid number of lines: '{}'", l))?,
            None => 1000,
        };
        if n == 0 {
            return Err("invalid number of lines: '0'".into());
        }
        let (mut start, mut count) = (0, 0);
        for (i, &b) in data.iter().enumerate() {
            if b == b'\n' {
                count += 1;
                if count == n {
                    chunks.push(&data[start..=i]);
                    start = i + 1;
                    count = 0;
                }
            }
        }
        if start < data.len() {
            chunks.push(&data[start..]);
        }
    }
    let default_len = if o.value('n').is_some() && !numeric { 2 } else { 2 };
    let mut len: usize = match o.value('a') {
        Some(a) => a.parse().map_err(|_| format!("invalid suffix length: '{}'", a))?,
        None => default_len,
    };
    let cap = if numeric { 10usize.pow(len as u32) } else { 26usize.pow(len as u32) };
    if chunks.len() > cap {
        if o.value('a').is_some() {
            return Err("output file suffixes exhausted".into());
        }
        len += 1;
    }
    for (i, c) in chunks.iter().enumerate() {
        if o.has('e') && c.is_empty() {
            continue;
        }
        let name = format!("{}{}{}", prefix, suffix(i, len, numeric), extra);
        fs::write(path(&name), c).map_err(|e| format!("{}: {}", name, emsg(&e)))?;
        if o.has('2') {
            eprintln!("creating file '{}'", name);
        }
    }
    Ok(0)
}

// ───────────────────────────── paste ─────────────────────────────

fn paste_delims(spec: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut it = spec.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push(b"\n".to_vec()),
                Some('t') => out.push(b"\t".to_vec()),
                Some('0') => out.push(Vec::new()),
                Some('\\') => out.push(b"\\".to_vec()),
                Some(o) => out.push(o.to_string().into_bytes()),
                None => out.push(b"\\".to_vec()),
            }
        } else {
            out.push(c.to_string().into_bytes());
        }
    }
    if out.is_empty() {
        out.push(b"\t".to_vec());
    }
    out
}

fn paste(args: &[String]) -> Res {
    let args = longopts::expand("paste", args);
    let o = Opts::parse(&args, "sz", "d")?;
    let sep = if o.has('z') { 0u8 } else { b'\n' };
    let delims = paste_delims(o.value('d').unwrap_or("\t"));
    let mut files = o.args.clone();
    if files.is_empty() {
        files.push("-".into());
    }
    let mut rc = 0;
    // Each distinct source is read once; several `-` share the same cursor.
    let mut sources: Vec<(String, Vec<Vec<u8>>)> = Vec::new();
    let mut which = Vec::new();
    for f in &files {
        if let Some(i) = sources.iter().position(|s| s.0 == *f && f == "-") {
            which.push(i);
            continue;
        }
        let mut one = 0;
        let d = slurp("paste", std::slice::from_ref(f), &mut one);
        rc |= one;
        sources.push((f.clone(), lines_of(&d, sep).into_iter().map(|l| l.to_vec()).collect()));
        which.push(sources.len() - 1);
    }
    let mut pos = vec![0usize; sources.len()];
    let mut out = io::stdout().lock();
    if o.has('s') {
        for &w in &which {
            let lines = &sources[w].1;
            let mut line = Vec::new();
            for (i, l) in lines.iter().enumerate() {
                if i > 0 {
                    line.extend_from_slice(&delims[(i - 1) % delims.len()]);
                }
                line.extend_from_slice(l);
            }
            let _ = out.write_all(&line);
            let _ = out.write_all(&[sep]);
        }
        return Ok(rc);
    }
    loop {
        let mut any = false;
        let mut line = Vec::new();
        for (k, &w) in which.iter().enumerate() {
            if let Some(l) = sources[w].1.get(pos[w]) {
                pos[w] += 1;
                any = true;
                line.extend_from_slice(l);
            }
            if k + 1 < which.len() {
                line.extend_from_slice(&delims[k % delims.len()]);
            }
        }
        if !any {
            break;
        }
        let _ = out.write_all(&line);
        let _ = out.write_all(&[sep]);
    }
    Ok(rc)
}

// ───────────────────────────── join ─────────────────────────────

struct JoinLine {
    key: String,
    fields: Vec<String>,
}

fn join(args: &[String]) -> Res {
    let args = longopts::expand("join", args);
    let o = Opts::parse(&args, "iz", "1234jtaveoCNH")?;
    let tab = o.value('t').map(|t| t.to_string());
    let ci = o.has('i');
    let f1: usize = o.value('1').or(o.value('j')).map(|s| s.parse().unwrap_or(1)).unwrap_or(1);
    let f2: usize = o.value('2').or(o.value('j')).map(|s| s.parse().unwrap_or(1)).unwrap_or(1);
    let empty = o.value('e').unwrap_or("").to_string();
    let a_files: Vec<String> = o.values('a');
    let v_files: Vec<String> = o.values('v');
    let (only1, only2) = (a_files.iter().any(|a| a == "1") || v_files.iter().any(|a| a == "1"), a_files.iter().any(|a| a == "2") || v_files.iter().any(|a| a == "2"));
    let suppress_paired = !v_files.is_empty();
    let format: Option<Vec<(usize, usize)>> = o.value('o').filter(|f| *f != "auto").map(|f| {
        f.split([',', ' ']).filter(|s| !s.is_empty()).map(|s| {
            if s == "0" {
                (0, 0)
            } else {
                let (a, b) = s.split_once('.').unwrap_or(("1", "1"));
                (a.parse().unwrap_or(1), b.parse().unwrap_or(1))
            }
        }).collect()
    });
    if o.args.len() != 2 {
        return Err("missing operand".into());
    }
    let mut rc = 0;
    let load = |f: &str, field: usize, rc: &mut i32| -> Vec<JoinLine> {
        let d = slurp("join", &[f.to_string()], rc);
        lines_of(&d, b'\n')
            .into_iter()
            .map(|l| {
                let s = String::from_utf8_lossy(l).into_owned();
                let fields: Vec<String> = match &tab {
                    Some(t) => s.split(t.as_str()).map(String::from).collect(),
                    None => s.split_whitespace().map(String::from).collect(),
                };
                let key = fields.get(field - 1).cloned().unwrap_or_default();
                JoinLine { key, fields }
            })
            .collect()
    };
    let a = load(&o.args[0], f1, &mut rc);
    let b = load(&o.args[1], f2, &mut rc);
    let ofs = tab.clone().unwrap_or_else(|| " ".into());
    let norm = |s: &str| if ci { s.to_lowercase() } else { s.to_string() };
    let rest = |l: &JoinLine, f: usize| -> Vec<String> { l.fields.iter().enumerate().filter(|(i, _)| *i != f - 1).map(|(_, s)| s.clone()).collect() };
    let emit = |l1: Option<&JoinLine>, l2: Option<&JoinLine>| {
        let mut parts: Vec<String> = Vec::new();
        match &format {
            Some(fmt) => {
                for &(file, field) in fmt {
                    let v = match file {
                        0 => l1.map(|l| l.key.clone()).or(l2.map(|l| l.key.clone())).unwrap_or_default(),
                        1 => l1.and_then(|l| l.fields.get(field - 1).cloned()).unwrap_or_else(|| empty.clone()),
                        _ => l2.and_then(|l| l.fields.get(field - 1).cloned()).unwrap_or_else(|| empty.clone()),
                    };
                    parts.push(if v.is_empty() { empty.clone() } else { v });
                }
            }
            None => {
                parts.push(l1.map(|l| l.key.clone()).or(l2.map(|l| l.key.clone())).unwrap_or_default());
                if let Some(l) = l1 {
                    parts.extend(rest(l, f1));
                }
                if let Some(l) = l2 {
                    parts.extend(rest(l, f2));
                }
            }
        }
        println!("{}", parts.join(&ofs));
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i >= a.len() {
            if only2 {
                emit(None, Some(&b[j]));
            }
            j += 1;
            continue;
        }
        if j >= b.len() {
            if only1 {
                emit(Some(&a[i]), None);
            }
            i += 1;
            continue;
        }
        let (ka, kb) = (norm(&a[i].key), norm(&b[j].key));
        match ka.cmp(&kb) {
            std::cmp::Ordering::Less => {
                if only1 {
                    emit(Some(&a[i]), None);
                }
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                if only2 {
                    emit(None, Some(&b[j]));
                }
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                let i_end = (i..a.len()).find(|&x| norm(&a[x].key) != ka).unwrap_or(a.len());
                let j_end = (j..b.len()).find(|&x| norm(&b[x].key) != kb).unwrap_or(b.len());
                if !suppress_paired {
                    for x in i..i_end {
                        for y in j..j_end {
                            emit(Some(&a[x]), Some(&b[y]));
                        }
                    }
                }
                i = i_end;
                j = j_end;
            }
        }
    }
    Ok(rc)
}

// ───────────────────────────── nl ─────────────────────────────

enum NlStyle {
    All,
    NonEmpty,
    None,
    Re(Regex),
}

fn nl_style(spec: &str) -> Result<NlStyle, String> {
    Ok(match spec.chars().next() {
        Some('a') => NlStyle::All,
        Some('t') => NlStyle::NonEmpty,
        Some('n') => NlStyle::None,
        Some('p') => NlStyle::Re(Regex::new(&spec[1..], false, false)?),
        _ => return Err(format!("invalid numbering style: '{}'", spec)),
    })
}

fn nl(args: &[String]) -> Res {
    let args = longopts::expand("nl", args);
    let o = Opts::parse(&args, "p", "bhfnwsvild")?;
    let body = nl_style(o.value('b').unwrap_or("t"))?;
    let header = nl_style(o.value('h').unwrap_or("n"))?;
    let footer = nl_style(o.value('f').unwrap_or("n"))?;
    let fmt = o.value('n').unwrap_or("rn");
    let width: usize = o.value('w').and_then(|w| w.parse().ok()).unwrap_or(6);
    let sep = o.value('s').unwrap_or("\t");
    let start: i64 = o.value('v').and_then(|w| w.parse().ok()).unwrap_or(1);
    let inc: i64 = o.value('i').and_then(|w| w.parse().ok()).unwrap_or(1);
    let blank_join: usize = o.value('l').and_then(|w| w.parse().ok()).unwrap_or(1);
    let delim = o.value('d').unwrap_or("\\:").to_string();
    let renumber = !o.has('p');
    let mut rc = 0;
    let data = slurp("nl", &o.args, &mut rc);
    let (d1, d2, d3) = (delim.repeat(3), delim.repeat(2), delim.clone());
    let mut n = start;
    let mut cur = &body;
    let mut blanks = 0;
    let mut out = io::stdout().lock();
    for raw in lines_of(&data, b'\n') {
        let line = String::from_utf8_lossy(raw);
        if line == d1 || line == d2 || line == d3 {
            cur = if line == d1 { &header } else if line == d2 { &body } else { &footer };
            if renumber && line == d1 {
                n = start;
            }
            let _ = writeln!(out);
            continue;
        }
        let numbered = match cur {
            NlStyle::All => {
                if line.is_empty() {
                    blanks += 1;
                    blanks >= blank_join && {
                        blanks = 0;
                        true
                    }
                } else {
                    blanks = 0;
                    true
                }
            }
            NlStyle::NonEmpty => !line.is_empty(),
            NlStyle::None => false,
            NlStyle::Re(r) => r.is_match(&line),
        };
        if numbered {
            let num = match fmt {
                "ln" => format!("{:<w$}", n, w = width),
                "rz" => {
                    if n < 0 {
                        format!("-{:0w$}", -n, w = width - 1)
                    } else {
                        format!("{:0w$}", n, w = width)
                    }
                }
                _ => format!("{:>w$}", n, w = width),
            };
            let _ = writeln!(out, "{}{}{}", num, sep, line);
            n += inc;
        } else {
            let _ = writeln!(out, "{}{}", " ".repeat(width + sep.chars().count()), line);
        }
    }
    Ok(rc)
}

// ───────────────────────────── fold ─────────────────────────────

fn fold(args: &[String]) -> Res {
    let args = longopts::expand("fold", args);
    // `fold -20` means width 20.
    let args: Vec<String> = args
        .iter()
        .map(|a| if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| c.is_ascii_digit()) { format!("-w{}", &a[1..]) } else { a.clone() })
        .collect();
    let o = Opts::parse(&args, "bs", "w")?;
    let width: usize = match o.value('w') {
        Some(w) => w.parse().map_err(|_| format!("invalid number of columns: '{}'", w))?,
        None => 80,
    };
    let (bytes, spaces) = (o.has('b'), o.has('s'));
    let mut rc = 0;
    let data = slurp("fold", &o.args, &mut rc);
    let text = String::from_utf8_lossy(&data);
    let mut out = String::new();
    let advance = |col: usize, c: char| -> usize {
        if bytes {
            col + c.len_utf8()
        } else {
            match c {
                '\t' => (col / 8 + 1) * 8,
                '\x08' => col.saturating_sub(1),
                '\r' => 0,
                _ => col + 1,
            }
        }
    };
    let mut line = String::new();
    let mut col = 0;
    for c in text.chars() {
        if c == '\n' {
            out.push_str(&line);
            out.push('\n');
            line.clear();
            col = 0;
            continue;
        }
        let next = advance(col, c);
        if next > width && col > 0 && !matches!(c, '\r' | '\x08') {
            if spaces {
                if let Some(p) = line.rfind(|ch: char| ch == ' ' || ch == '\t') {
                    let tail = line[p + 1..].to_string();
                    out.push_str(&line[..=p]);
                    out.push('\n');
                    line = tail;
                    col = line.chars().fold(0, advance);
                    let n2 = advance(col, c);
                    col = n2;
                    line.push(c);
                    continue;
                }
            }
            out.push_str(&line);
            out.push('\n');
            line.clear();
            col = advance(0, c);
            line.push(c);
            continue;
        }
        col = next;
        line.push(c);
    }
    out.push_str(&line);
    print!("{}", out);
    Ok(rc)
}

// ───────────────────────────── tac, rev ─────────────────────────────

fn tac(args: &[String]) -> Res {
    let args = longopts::expand("tac", args);
    let o = Opts::parse(&args, "br", "s")?;
    let sep = o.value('s').unwrap_or("\n").as_bytes().to_vec();
    let mut rc = 0;
    let data = slurp("tac", &o.args, &mut rc);
    let mut records: Vec<&[u8]> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + sep.len() <= data.len() && !sep.is_empty() {
        if data[i..i + sep.len()] == sep[..] {
            if o.has('b') {
                if i > start {
                    records.push(&data[start..i]);
                    start = i;
                }
                i += sep.len();
            } else {
                records.push(&data[start..i + sep.len()]);
                i += sep.len();
                start = i;
            }
        } else {
            i += 1;
        }
    }
    if start < data.len() {
        records.push(&data[start..]);
    }
    let mut out = io::stdout().lock();
    for r in records.iter().rev() {
        let _ = out.write_all(r);
    }
    Ok(rc)
}

fn rev(args: &[String]) -> Res {
    let o = Opts::parse(args, "", "")?;
    let mut rc = 0;
    let data = slurp("rev", &o.args, &mut rc);
    let mut out = io::stdout().lock();
    let mut parts: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    let last_partial = parts.last().map(|l| !l.is_empty()).unwrap_or(false);
    if parts.last().map(|l| l.is_empty()).unwrap_or(false) {
        parts.pop();
    }
    let n = parts.len();
    for (i, l) in parts.into_iter().enumerate() {
        let s = String::from_utf8_lossy(l);
        let r: String = s.chars().rev().collect();
        let _ = out.write_all(r.as_bytes());
        if i + 1 < n || !last_partial {
            let _ = out.write_all(b"\n");
        }
    }
    Ok(rc)
}

// ───────────────────────────── shuf ─────────────────────────────

struct Rng(Box<dyn Read>);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut b = [0u8; 8];
        if self.0.read_exact(&mut b).is_err() {
            return 0;
        }
        u64::from_le_bytes(b)
    }

    fn below(&mut self, n: usize) -> usize {
        if n <= 1 {
            return 0;
        }
        (self.next() % n as u64) as usize
    }
}

fn shuf(args: &[String]) -> Res {
    let args = longopts::expand("shuf", args);
    let o = Opts::parse(&args, "erz", "ino1")?;
    let sep = if o.has('z') { b'\0' } else { b'\n' };
    let mut items: Vec<Vec<u8>> = if o.has('e') {
        o.args.iter().map(|a| a.as_bytes().to_vec()).collect()
    } else if let Some(r) = o.value('i') {
        let (lo, hi) = r.split_once('-').ok_or_else(|| format!("invalid input range: '{}'", r))?;
        let (lo, hi): (i64, i64) = (lo.parse().map_err(|_| format!("invalid input range: '{}'", r))?, hi.parse().map_err(|_| format!("invalid input range: '{}'", r))?);
        (lo..=hi).map(|n| n.to_string().into_bytes()).collect()
    } else {
        let mut rc = 0;
        let d = slurp("shuf", &o.args, &mut rc);
        lines_of(&d, sep).into_iter().map(|l| l.to_vec()).collect()
    };
    let src: Box<dyn Read> = match o.value('1') {
        Some(f) => Box::new(fs::File::open(path(f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?),
        None => Box::new(fs::File::open("/dev/urandom").map_err(|e| emsg(&e))?),
    };
    let mut rng = Rng(src);
    let count = o.value('n').map(|n| n.parse::<usize>().map_err(|_| format!("invalid line count: '{}'", n))).transpose()?;
    let mut out: Box<dyn Write> = match o.value('o') {
        Some(f) => Box::new(fs::File::create(path(f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?),
        None => Box::new(io::stdout().lock()),
    };
    if o.has('r') {
        if items.is_empty() {
            return Err("no lines to repeat".into());
        }
        for _ in 0..count.unwrap_or(usize::MAX) {
            let i = rng.below(items.len());
            let _ = out.write_all(&items[i]);
            let _ = out.write_all(&[sep]);
        }
        return Ok(0);
    }
    let n = items.len();
    for i in (1..n).rev() {
        let j = rng.below(i + 1);
        items.swap(i, j);
    }
    for it in items.iter().take(count.unwrap_or(n)) {
        let _ = out.write_all(it);
        let _ = out.write_all(&[sep]);
    }
    Ok(0)
}

// ───────────────────────────── expand, unexpand ─────────────────────────────

fn tab_stops(spec: &str) -> Result<(Vec<usize>, usize), String> {
    let mut stops: Vec<usize> = Vec::new();
    for p in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        stops.push(p.parse().map_err(|_| format!("tab size contains invalid character(s): '{}'", p))?);
    }
    if stops.len() == 1 {
        let n = stops[0];
        if n == 0 {
            return Err("tab size cannot be 0".into());
        }
        return Ok((Vec::new(), n));
    }
    Ok((stops, 8))
}

fn next_stop(col: usize, stops: &[usize], regular: usize) -> usize {
    if stops.is_empty() {
        return (col / regular + 1) * regular;
    }
    stops.iter().copied().find(|&s| s > col).unwrap_or(col + 1)
}

fn expand(args: &[String], un: bool) -> Res {
    let name = if un { "unexpand" } else { "expand" };
    let args = longopts::expand(name, args);
    // `-4` is shorthand for `-t 4`.
    let args: Vec<String> = args.iter().map(|a| if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| c.is_ascii_digit()) { format!("-t{}", &a[1..]) } else { a.clone() }).collect();
    let o = Opts::parse(&args, "iaf", "t")?;
    let (stops, regular) = tab_stops(o.value('t').unwrap_or("8"))?;
    let mut rc = 0;
    let data = slurp(name, &o.args, &mut rc);
    let text = String::from_utf8_lossy(&data).into_owned();
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        if !un {
            let initial_only = o.has('i');
            let mut col = 0;
            let mut seen_non_blank = false;
            for c in body.chars() {
                if c == '\t' && !(initial_only && seen_non_blank) {
                    let n = next_stop(col, &stops, regular);
                    out.push_str(&" ".repeat(n - col));
                    col = n;
                } else {
                    if c != ' ' && c != '\t' {
                        seen_non_blank = true;
                    }
                    out.push(c);
                    col = if c == '\x08' { col.saturating_sub(1) } else { col + 1 };
                }
            }
        } else {
            let all = o.has('a') && !o.has('f') || o.value('t').is_some() && !o.has('f');
            // Convert runs of blanks that end on a tab stop into tabs.
            let chars: Vec<char> = body.chars().collect();
            let mut i = 0;
            let mut col = 0;
            let mut initial = true;
            while i < chars.len() {
                if chars[i] == ' ' || chars[i] == '\t' {
                    if !initial && !all {
                        out.push(chars[i]);
                        col = if chars[i] == '\t' { next_stop(col, &stops, regular) } else { col + 1 };
                        i += 1;
                        continue;
                    }
                    let start_col = col;
                    let mut j = i;
                    let mut c2 = col;
                    while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                        c2 = if chars[j] == '\t' { next_stop(c2, &stops, regular) } else { c2 + 1 };
                        j += 1;
                    }
                    // Replace blanks from start_col to c2 by tabs plus spaces.
                    let mut cur = start_col;
                    let single_space = j - i == 1 && chars[i] == ' ' && next_stop(cur, &stops, regular) != c2;
                    if single_space {
                        out.push(' ');
                        cur = c2;
                    }
                    loop {
                        let n = next_stop(cur, &stops, regular);
                        if n <= c2 && cur < c2 && !(n - cur == 1 && chars[i] == ' ' && j - i == 1 && false) {
                            out.push('\t');
                            cur = n;
                        } else {
                            break;
                        }
                    }
                    out.push_str(&" ".repeat(c2 - cur));
                    col = c2;
                    i = j;
                } else {
                    initial = false;
                    out.push(chars[i]);
                    col += 1;
                    i += 1;
                }
            }
        }
        out.push_str(nl);
    }
    print!("{}", out);
    Ok(rc)
}

// ───────────────────────────── column ─────────────────────────────

fn column(args: &[String]) -> Res {
    let args = longopts::expand("column", args);
    let o = Opts::parse(&args, "tx", "soc")?;
    let mut rc = 0;
    let data = slurp("column", &o.args, &mut rc);
    let text = String::from_utf8_lossy(&data).into_owned();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if o.has('t') {
        let seps = o.value('s').map(|s| s.to_string());
        let osep = o.value('o').unwrap_or("  ");
        let rows: Vec<Vec<String>> = lines
            .iter()
            .map(|l| match &seps {
                Some(s) => l.split(|c| s.contains(c)).map(String::from).collect(),
                None => l.split_whitespace().map(String::from).collect(),
            })
            .collect();
        let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let widths: Vec<usize> = (0..ncols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|s| crate::unicode::str_width(s)).max().unwrap_or(0)).collect();
        for r in &rows {
            let mut line = String::new();
            for (c, cell) in r.iter().enumerate() {
                line.push_str(cell);
                if c + 1 < r.len() {
                    line.push_str(&" ".repeat(widths[c] - crate::unicode::str_width(cell)));
                    line.push_str(osep);
                }
            }
            println!("{}", line);
        }
        return Ok(rc);
    }
    let total: usize = o.value('c').and_then(|c| c.parse().ok()).unwrap_or(80);
    let w = (lines.iter().map(|l| crate::unicode::str_width(l)).max().unwrap_or(0) / 8 + 1) * 8;
    let cols = (total / w).max(1);
    let nrows = lines.len().div_ceil(cols);
    for r in 0..nrows {
        let mut line = String::new();
        let mut c = 0;
        loop {
            let idx = if o.has('x') { r * cols + c } else { c * nrows + r };
            if c >= cols || idx >= lines.len() {
                break;
            }
            let cell = lines[idx];
            line.push_str(cell);
            let next = if o.has('x') { r * cols + c + 1 } else { (c + 1) * nrows + r };
            if c + 1 < cols && next < lines.len() {
                let used = crate::unicode::str_width(cell);
                line.push_str(&"\t".repeat((w - used).div_ceil(8)));
            }
            c += 1;
        }
        println!("{}", line);
    }
    Ok(rc)
}

// ───────────────────────────── tsort ─────────────────────────────

fn tsort(args: &[String]) -> Res {
    let o = Opts::parse(args, "", "")?;
    let mut rc = 0;
    let data = slurp("tsort", &o.args, &mut rc);
    let text = String::from_utf8_lossy(&data).into_owned();
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.len() % 2 != 0 {
        return Err("input contains an odd number of tokens".into());
    }
    let mut names: Vec<&str> = Vec::new();
    let mut index = std::collections::HashMap::new();
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for pair in tokens.chunks(2) {
        let mut ids = [0usize; 2];
        for (k, t) in pair.iter().enumerate() {
            ids[k] = *index.entry(*t).or_insert_with(|| {
                names.push(t);
                names.len() - 1
            });
        }
        if ids[0] != ids[1] {
            edges.push((ids[0], ids[1]));
        }
    }
    let n = names.len();
    let mut indeg = vec![0usize; n];
    let mut adj = vec![Vec::new(); n];
    for &(a, b) in &edges {
        adj[a].push(b);
        indeg[b] += 1;
    }
    let mut done = vec![false; n];
    let mut order = Vec::new();
    loop {
        let Some(next) = (0..n).find(|&i| !done[i] && indeg[i] == 0) else { break };
        done[next] = true;
        order.push(next);
        for &b in &adj[next] {
            indeg[b] -= 1;
        }
    }
    for &i in &order {
        println!("{}", names[i]);
    }
    if order.len() < n {
        eprintln!("tsort: -: input contains a loop:");
        for i in 0..n {
            if !done[i] {
                eprintln!("tsort: {}", names[i]);
            }
        }
        return Ok(1);
    }
    Ok(rc)
}

// ───────────────────────────── factor ─────────────────────────────

fn mulmod(a: u64, b: u64, m: u64) -> u64 {
    (a as u128 * b as u128 % m as u128) as u64
}

fn powmod(mut b: u64, mut e: u64, m: u64) -> u64 {
    let mut r = 1u64;
    b %= m;
    while e > 0 {
        if e & 1 == 1 {
            r = mulmod(r, b, m);
        }
        b = mulmod(b, b, m);
        e >>= 1;
    }
    r
}

fn is_prime(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    for p in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        if n % p == 0 {
            return n == p;
        }
    }
    let (mut d, mut s) = (n - 1, 0);
    while d % 2 == 0 {
        d /= 2;
        s += 1;
    }
    'w: for a in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        let mut x = powmod(a, d, n);
        if x == 1 || x == n - 1 {
            continue;
        }
        for _ in 0..s - 1 {
            x = mulmod(x, x, n);
            if x == n - 1 {
                continue 'w;
            }
        }
        return false;
    }
    true
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn rho(n: u64) -> u64 {
    if n % 2 == 0 {
        return 2;
    }
    let mut c = 1u64;
    loop {
        let (mut x, mut y, mut d) = (2u64, 2u64, 1u64);
        let f = |v: u64| (mulmod(v, v, n) + c) % n;
        while d == 1 {
            x = f(x);
            y = f(f(y));
            d = gcd(x.abs_diff(y), n);
        }
        if d != n {
            return d;
        }
        c += 1;
    }
}

fn factors(n: u64, out: &mut Vec<u64>) {
    if n == 1 {
        return;
    }
    if is_prime(n) {
        out.push(n);
        return;
    }
    let mut m = n;
    for p in [2u64, 3, 5, 7, 11, 13] {
        while m % p == 0 {
            out.push(p);
            m /= p;
        }
    }
    if m != n {
        factors(m, out);
        return;
    }
    let d = rho(n);
    factors(d, out);
    factors(n / d, out);
}

fn factor(args: &[String]) -> Res {
    let mut nums: Vec<String> = args.iter().filter(|a| *a != "--").cloned().collect();
    if nums.is_empty() {
        let mut s = String::new();
        io::stdin().read_to_string(&mut s).map_err(|e| emsg(&e))?;
        nums = s.split_whitespace().map(String::from).collect();
    }
    let mut rc = 0;
    for a in nums {
        let t = a.trim_start_matches('+');
        match t.parse::<u128>() {
            Ok(n) if n <= u64::MAX as u128 => {
                let n = n as u64;
                let mut f = Vec::new();
                if n > 1 {
                    factors(n, &mut f);
                }
                f.sort();
                let list: String = f.iter().map(|p| format!(" {}", p)).collect();
                println!("{}:{}", n, list);
            }
            Ok(_) => {
                eprintln!("factor: '{}' is too large", a);
                rc = 1;
            }
            Err(_) => {
                eprintln!("factor: '{}' is not a valid positive integer", a);
                rc = 1;
            }
        }
    }
    Ok(rc)
}

// ───────────────────────────── numfmt ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Scale {
    None,
    Si,
    Iec,
    IecI,
    Auto,
}

fn scale_of(s: &str) -> Result<Scale, String> {
    Ok(match s {
        "none" => Scale::None,
        "si" => Scale::Si,
        "iec" => Scale::Iec,
        "iec-i" => Scale::IecI,
        "auto" => Scale::Auto,
        _ => return Err(format!("invalid unit size: '{}'", s)),
    })
}

fn parse_scaled(tok: &str, from: Scale) -> Result<f64, String> {
    let split = tok.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(tok.len());
    let (num, suf) = tok.split_at(split);
    let n: f64 = num.parse().map_err(|_| format!("invalid number: '{}'", tok))?;
    if suf.is_empty() {
        return Ok(n);
    }
    let (letter, i) = match suf.strip_suffix('i') {
        Some(l) => (l, true),
        None => (suf, false),
    };
    let pos = "KMGTPEZY".find(letter.to_uppercase().as_str()).filter(|_| letter.len() == 1).ok_or_else(|| format!("invalid suffix in input: '{}'", tok))?;
    let base: f64 = match from {
        Scale::None => return Err(format!("invalid suffix in input: '{}'", tok)),
        Scale::Si => 1000.0,
        Scale::Iec | Scale::IecI => 1024.0,
        Scale::Auto => {
            if i {
                1024.0
            } else {
                1000.0
            }
        }
    };
    Ok(n * base.powi(pos as i32 + 1))
}

fn format_scaled(n: f64, to: Scale) -> String {
    let (base, suffixes): (f64, &[&str]) = match to {
        Scale::None | Scale::Auto => return if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{}", n) },
        Scale::Si => (1000.0, &["", "K", "M", "G", "T", "P", "E", "Z", "Y"]),
        Scale::Iec => (1024.0, &["", "K", "M", "G", "T", "P", "E", "Z", "Y"]),
        Scale::IecI => (1024.0, &["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"]),
    };
    let mut x = n.abs();
    let mut k = 0;
    while x >= base && k + 1 < suffixes.len() {
        x /= base;
        k += 1;
    }
    let sign = if n < 0.0 { "-" } else { "" };
    if k == 0 {
        return format!("{}{}", sign, (x).ceil());
    }
    // GNU rounds up: 1.0K for 1000, 1.5M, 13K for 12345.
    let rounded = (x * 10.0).ceil() / 10.0;
    if x < 10.0 && rounded < 10.0 {
        format!("{}{:.1}{}", sign, rounded, suffixes[k])
    } else {
        format!("{}{}{}", sign, x.ceil(), suffixes[k])
    }
}

fn numfmt(args: &[String]) -> Res {
    let args = longopts::expand("numfmt", args);
    let o = Opts::parse(&args, "", "123456789dfAB")?;
    let to = scale_of(o.value('1').unwrap_or("none"))?;
    let from = scale_of(o.value('2').unwrap_or("none"))?;
    let suffix = o.value('3').unwrap_or("").to_string();
    let padding: i64 = o.value('4').and_then(|p| p.parse().ok()).unwrap_or(0);
    let field: usize = o.value('f').and_then(|p| p.parse().ok()).unwrap_or(1);
    let delim = o.value('d').map(String::from);
    let header: usize = match o.value('5') {
        Some(n) => n.parse().unwrap_or(1),
        None if args.iter().any(|a| a == "--header") => 1,
        None => 0,
    };
    let mut items: Vec<String> = o.args.clone();
    if items.is_empty() {
        let mut s = String::new();
        io::stdin().read_to_string(&mut s).map_err(|e| emsg(&e))?;
        items = s.lines().map(String::from).collect();
    }
    let mut rc = 0;
    for (i, line) in items.iter().enumerate() {
        if i < header {
            println!("{}", line);
            continue;
        }
        let parts: Vec<String> = match &delim {
            Some(d) => line.split(d.as_str()).map(String::from).collect(),
            None => {
                // Keep leading whitespace and the original spacing.
                let mut v = Vec::new();
                let mut cur = String::new();
                let mut prev_space = true;
                for ch in line.chars() {
                    if ch.is_whitespace() != prev_space && !cur.is_empty() {
                        v.push(std::mem::take(&mut cur));
                    }
                    prev_space = ch.is_whitespace();
                    cur.push(ch);
                }
                v.push(cur);
                v
            }
        };
        let words: Vec<usize> = parts.iter().enumerate().filter(|(_, p)| delim.is_some() || !p.trim().is_empty()).map(|(i, _)| i).collect();
        let Some(&wi) = words.get(field - 1) else {
            println!("{}", line);
            continue;
        };
        let tok = parts[wi].trim().to_string();
        let tok = tok.strip_suffix(&suffix as &str).unwrap_or(&tok).to_string();
        match parse_scaled(&tok, from) {
            Ok(v) => {
                let mut s = format_scaled(v, to);
                s.push_str(&suffix);
                if padding > 0 {
                    s = format!("{:>w$}", s, w = padding as usize);
                } else if padding < 0 {
                    s = format!("{:<w$}", s, w = (-padding) as usize);
                }
                let mut p = parts.clone();
                p[wi] = s;
                println!("{}", p.concat());
            }
            Err(e) => {
                eprintln!("numfmt: {}", e);
                rc = 2;
            }
        }
    }
    Ok(rc)
}

// ───────────────────────────── od ─────────────────────────────

#[derive(Clone, Copy)]
enum Kind {
    Named,
    Char,
    Signed,
    Unsigned,
    Octal,
    Hex,
    Float,
}

struct Fmt {
    kind: Kind,
    size: usize,
    text: bool,
}

fn parse_od_type(spec: &str) -> Result<Vec<Fmt>, String> {
    let mut out = Vec::new();
    let mut it = spec.chars().peekable();
    while let Some(c) = it.next() {
        let kind = match c {
            'a' => Kind::Named,
            'c' => Kind::Char,
            'd' => Kind::Signed,
            'u' => Kind::Unsigned,
            'o' => Kind::Octal,
            'x' => Kind::Hex,
            'f' => Kind::Float,
            _ => return Err(format!("invalid type string '{}'", spec)),
        };
        let mut num = String::new();
        while let Some(d) = it.peek().filter(|d| d.is_ascii_digit()) {
            num.push(*d);
            it.next();
        }
        let mut size = match (kind, num.as_str()) {
            (Kind::Named | Kind::Char, _) => 1,
            (Kind::Float, "") => 8,
            (_, "") => 4,
            (_, "1") | (_, "2") | (_, "4") | (_, "8") => num.parse().unwrap(),
            (_, "C") => 1,
            _ => return Err(format!("invalid type string '{}'", spec)),
        };
        if let Kind::Float = kind {
            if size != 4 && size != 8 {
                size = 8;
            }
        }
        let text = it.peek() == Some(&'z');
        if text {
            it.next();
        }
        out.push(Fmt { kind, size, text });
    }
    Ok(out)
}

fn od_field(f: &Fmt, chunk: &[u8]) -> String {
    let mut buf = [0u8; 8];
    buf[..chunk.len()].copy_from_slice(chunk);
    let u = u64::from_le_bytes(buf);
    let bits = f.size * 8;
    match f.kind {
        Kind::Named => {
            const NAMES: [&str; 33] = ["nul", "soh", "stx", "etx", "eot", "enq", "ack", "bel", "bs", "ht", "nl", "vt", "ff", "cr", "so", "si", "dle", "dc1", "dc2", "dc3", "dc4", "nak", "syn", "etb", "can", "em", "sub", "esc", "fs", "gs", "rs", "us", "sp"];
            let b = chunk[0] & 0x7f;
            let s = if b <= 32 { NAMES[b as usize].to_string() } else if b == 127 { "del".into() } else { (b as char).to_string() };
            format!("{:>4}", s)
        }
        Kind::Char => {
            let b = chunk[0];
            let s = match b {
                0 => "\\0".into(),
                7 => "\\a".into(),
                8 => "\\b".into(),
                9 => "\\t".into(),
                10 => "\\n".into(),
                11 => "\\v".into(),
                12 => "\\f".into(),
                13 => "\\r".into(),
                32..=126 => (b as char).to_string(),
                _ => format!("{:03o}", b),
            };
            format!("{:>4}", s)
        }
        Kind::Signed => {
            let v = ((u << (64 - bits)) as i64) >> (64 - bits);
            let w = [4, 7, 12, 21][f.size.trailing_zeros() as usize];
            format!("{:>w$}", v, w = w)
        }
        Kind::Unsigned => {
            let w = [4, 6, 11, 21][f.size.trailing_zeros() as usize];
            format!("{:>w$}", u, w = w)
        }
        Kind::Octal => {
            let w = [4, 7, 12, 23][f.size.trailing_zeros() as usize];
            let digits = [3, 6, 11, 22][f.size.trailing_zeros() as usize];
            format!("{:>w$}", format!("{:0d$o}", u, d = digits), w = w)
        }
        Kind::Hex => {
            let w = [3, 5, 9, 17][f.size.trailing_zeros() as usize];
            format!("{:>w$}", format!("{:0d$x}", u, d = f.size * 2), w = w)
        }
        Kind::Float => {
            if f.size == 4 {
                format!("{:>15}", fmt_g(f32::from_bits(u as u32) as f64, 9))
            } else {
                format!("{:>24}", fmt_g(f64::from_bits(u), 17))
            }
        }
    }
}

fn fmt_g(v: f64, prec: usize) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let exp = v.abs().log10().floor() as i32;
    if exp < -4 || exp >= prec as i32 {
        let s = format!("{:.*e}", prec - 1, v);
        let (m, e) = s.split_once('e').unwrap();
        let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
        let e: i32 = e.parse().unwrap();
        format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.abs())
    } else {
        let s = format!("{:.*}", (prec as i32 - 1 - exp).max(0) as usize, v);
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
    }
}

fn od(args: &[String]) -> Res {
    let args = longopts::expand("od", args);
    let o = Opts::parse(&args, "abcdfilosxvT", "AjNtwSE")?;
    let radix = o.value('A').unwrap_or("o").to_string();
    let mut formats: Vec<Fmt> = Vec::new();
    for t in o.values('t') {
        formats.extend(parse_od_type(&t)?);
    }
    for (flag, spec) in [('a', "a"), ('b', "o1"), ('c', "c"), ('d', "u2"), ('f', "f4"), ('i', "d4"), ('l', "d8"), ('o', "o2"), ('s', "d2"), ('x', "x2")] {
        if o.has(flag) {
            formats.extend(parse_od_type(spec)?);
        }
    }
    if formats.is_empty() {
        formats = parse_od_type("o2")?;
    }
    let skip = o.value('j').map(size_arg).transpose()?.unwrap_or(0) as usize;
    let limit = o.value('N').map(size_arg).transpose()?.map(|n| n as usize);
    let width: usize = o.value('w').and_then(|w| w.parse().ok()).unwrap_or(16);
    let mut rc = 0;
    let all = slurp("od", &o.args, &mut rc);
    let mut data: &[u8] = if skip < all.len() { &all[skip..] } else { &[] };
    if let Some(l) = limit {
        data = &data[..l.min(data.len())];
    }
    let addr = |n: usize| -> String {
        match radix.as_str() {
            "d" => format!("{:07}", n),
            "x" => format!("{:06x}", n),
            "n" => String::new(),
            _ => format!("{:07o}", n),
        }
    };
    let mut out = io::stdout().lock();
    let mut prev: Option<&[u8]> = None;
    let mut starred = false;
    let mut off = 0;
    while off < data.len() {
        let end = (off + width).min(data.len());
        let chunk = &data[off..end];
        if !o.has('v') && prev == Some(chunk) && chunk.len() == width {
            if !starred {
                let _ = writeln!(out, "*");
                starred = true;
            }
            off = end;
            continue;
        }
        starred = false;
        prev = Some(chunk);
        for (k, f) in formats.iter().enumerate() {
            let mut line = if k == 0 { addr(off + skip) } else if radix == "n" { String::new() } else { " ".repeat(addr(0).len()) };
            for piece in chunk.chunks(f.size) {
                if piece.len() < f.size {
                    // A short tail is padded with zeros, as GNU does.
                    let mut p = piece.to_vec();
                    p.resize(f.size, 0);
                    line.push_str(&od_field(f, &p));
                } else {
                    line.push_str(&od_field(f, piece));
                }
            }
            if f.text {
                let per = width.div_ceil(f.size);
                let have = chunk.len().div_ceil(f.size);
                let fw = od_field(f, &vec![0u8; f.size]).len();
                line.push_str(&" ".repeat((per - have) * fw));
                line.push_str("  >");
                line.extend(chunk.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }));
                line.push('<');
            }
            let _ = writeln!(out, "{}", line);
        }
        off = end;
    }
    if radix != "n" {
        let _ = writeln!(out, "{}", addr(skip + data.len()));
    }
    Ok(rc)
}

// ───────────────────────────── hexdump, xxd ─────────────────────────────

fn canonical(data: &[u8], base: usize, all: bool, out: &mut dyn Write) {
    let mut prev: Option<&[u8]> = None;
    let mut starred = false;
    let mut off = 0;
    while off < data.len() {
        let end = (off + 16).min(data.len());
        let chunk = &data[off..end];
        if !all && prev == Some(chunk) && chunk.len() == 16 {
            if !starred {
                let _ = writeln!(out, "*");
                starred = true;
            }
            off = end;
            continue;
        }
        starred = false;
        prev = Some(chunk);
        let mut line = format!("{:08x} ", base + off);
        for i in 0..16 {
            if i == 8 {
                line.push(' ');
            }
            match chunk.get(i) {
                Some(b) => line.push_str(&format!(" {:02x}", b)),
                None => line.push_str("   "),
            }
        }
        line.push_str("  |");
        line.extend(chunk.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }));
        line.push('|');
        let _ = writeln!(out, "{}", line);
        off = end;
    }
    let _ = writeln!(out, "{:08x}", base + data.len());
}

fn hexdump(args: &[String]) -> Res {
    let o = Opts::parse(args, "CvbcdoxX", "nse")?;
    let mut rc = 0;
    let all = slurp("hexdump", &o.args, &mut rc);
    let skip = o.value('s').map(size_arg).transpose()?.unwrap_or(0) as usize;
    let mut data: &[u8] = if skip < all.len() { &all[skip..] } else { &[] };
    if let Some(n) = o.value('n') {
        data = &data[..(size_arg(n)? as usize).min(data.len())];
    }
    let mut out = io::stdout().lock();
    if o.has('C') {
        canonical(data, skip, o.has('v'), &mut out);
        return Ok(rc);
    }
    let formats = o.values('e');
    if !formats.is_empty() {
        for f in &formats {
            hexdump_format(f, data, &mut out)?;
        }
        return Ok(rc);
    }
    // Default: 16-bit words in hex, the same as `od -x` with a 7-digit hex address.
    let mut prev: Option<&[u8]> = None;
    let mut starred = false;
    let mut off = 0;
    let word = if o.has('b') { 1 } else { 2 };
    while off < data.len() {
        let end = (off + 16).min(data.len());
        let chunk = &data[off..end];
        if !o.has('v') && prev == Some(chunk) && chunk.len() == 16 {
            if !starred {
                let _ = writeln!(out, "*");
                starred = true;
            }
            off = end;
            continue;
        }
        starred = false;
        prev = Some(chunk);
        let mut line = format!("{:07x}", skip + off);
        for p in chunk.chunks(word) {
            if word == 1 {
                line.push_str(&format!(" {:03o}", p[0]));
            } else {
                let v = p[0] as u16 | (*p.get(1).unwrap_or(&0) as u16) << 8;
                line.push_str(&format!(" {:04x}", v));
            }
        }
        // util-linux pads a short last line to the width of a full one.
        if word == 2 && line.len() < 7 + 8 * 5 {
            line.push_str(&" ".repeat(7 + 8 * 5 - line.len()));
        }
        let _ = writeln!(out, "{}", line);
        off = end;
    }
    let _ = writeln!(out, "{:07x}", skip + data.len());
    Ok(rc)
}

/// A subset of hexdump's -e: `N/B "FORMAT"` units, repeated for every block of the input.
fn hexdump_format(spec: &str, data: &[u8], out: &mut dyn Write) -> Result<(), String> {
    // Parse units: [count/bytes] "text with %conversions"
    let mut units: Vec<(usize, usize, String)> = Vec::new();
    let mut rest = spec.trim();
    while !rest.is_empty() {
        let (count, bytes);
        let (head, tail) = rest.split_once('"').ok_or("bad format string")?;
        let head = head.trim();
        if head.is_empty() {
            (count, bytes) = (1, 1);
        } else if let Some((c, b)) = head.split_once('/') {
            count = c.trim().parse().map_err(|_| "bad format string")?;
            bytes = b.trim().parse().map_err(|_| "bad format string")?;
        } else {
            count = head.parse().map_err(|_| "bad format string")?;
            bytes = 1;
        }
        let end = tail.find('"').ok_or("bad format string")?;
        units.push((count, bytes, tail[..end].to_string()));
        rest = tail[end + 1..].trim();
    }
    let block: usize = units.iter().map(|u| u.0 * u.1).sum();
    if block == 0 {
        return Ok(());
    }
    let mut off = 0;
    let mut line = String::new();
    while off < data.len() {
        for (count, bytes, f) in &units {
            for _ in 0..*count {
                if off + bytes > data.len() {
                    break;
                }
                let mut buf = [0u8; 8];
                buf[..*bytes].copy_from_slice(&data[off..off + bytes]);
                let v = u64::from_le_bytes(buf);
                line.push_str(&render_printf(f, v, &data[off..off + bytes]));
                off += bytes;
            }
        }
    }
    let _ = out.write_all(line.replace("\\n", "\n").replace("\\t", "\t").as_bytes());
    Ok(())
}

fn render_printf(f: &str, v: u64, bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut it = f.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut spec = String::new();
        while let Some(&d) = it.peek() {
            if d.is_ascii_alphabetic() || d == '%' {
                break;
            }
            spec.push(d);
            it.next();
        }
        let conv = it.next().unwrap_or('%');
        let zero = spec.starts_with('0');
        let left = spec.contains('-');
        let width: usize = spec.trim_start_matches(['0', '-']).split('.').next().and_then(|w| w.parse().ok()).unwrap_or(0);
        let body = match conv {
            'x' => format!("{:x}", v),
            'X' => format!("{:X}", v),
            'o' => format!("{:o}", v),
            'd' | 'i' => format!("{}", match bytes.len() { 1 => v as u8 as i8 as i64, 2 => v as u16 as i16 as i64, 4 => v as u32 as i32 as i64, _ => v as i64 }),
            'u' => format!("{}", v),
            'c' => (v as u8 as char).to_string(),
            's' => String::from_utf8_lossy(bytes).into_owned(),
            '%' => "%".into(),
            _ => String::new(),
        };
        if body.len() < width {
            if left {
                out.push_str(&body);
                out.push_str(&" ".repeat(width - body.len()));
            } else if zero {
                out.push_str(&"0".repeat(width - body.len()));
                out.push_str(&body);
            } else {
                out.push_str(&" ".repeat(width - body.len()));
                out.push_str(&body);
            }
        } else {
            out.push_str(&body);
        }
    }
    out
}

fn xxd(args: &[String]) -> Res {
    let o = Opts::parse(args, "prui", "lscg")?;
    let mut rc = 0;
    if o.has('r') {
        let data = slurp("xxd", &o.args, &mut rc);
        let text = String::from_utf8_lossy(&data);
        let mut out = Vec::new();
        for line in text.lines() {
            let body = if o.has('p') { line } else { line.split_once(':').map(|x| x.1).unwrap_or(line) };
            let body = if o.has('p') { body } else { body.split("  ").next().unwrap_or(body) };
            let hex: String = body.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            for p in hex.as_bytes().chunks(2) {
                if p.len() == 2 {
                    out.push(u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap_or(0));
                }
            }
        }
        let _ = io::stdout().write_all(&out);
        return Ok(rc);
    }
    let all = slurp("xxd", &o.args, &mut rc);
    let seek = o.value('s').and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
    let mut data: &[u8] = if seek < all.len() { &all[seek..] } else { &[] };
    if let Some(l) = o.value('l').and_then(|l| l.parse::<usize>().ok()) {
        data = &data[..l.min(data.len())];
    }
    let upper = o.has('u');
    let hex = |b: u8| if upper { format!("{:02X}", b) } else { format!("{:02x}", b) };
    let mut out = io::stdout().lock();
    if o.has('p') {
        let cols: usize = o.value('c').and_then(|c| c.parse().ok()).unwrap_or(30);
        for chunk in data.chunks(cols) {
            let _ = writeln!(out, "{}", chunk.iter().map(|&b| hex(b)).collect::<String>());
        }
        return Ok(rc);
    }
    if o.has('i') {
        let cols = o.value('c').and_then(|c| c.parse().ok()).unwrap_or(12);
        let name = o.args.first().map(|n| n.replace(['.', '/', '-'], "_"));
        if let Some(n) = &name {
            let _ = writeln!(out, "unsigned char {}[] = {{", n);
        }
        for (i, chunk) in data.chunks(cols).enumerate() {
            let items: Vec<String> = chunk.iter().map(|b| format!("0x{}", hex(*b))).collect();
            let comma = if (i + 1) * cols < data.len() { "," } else { "" };
            let _ = writeln!(out, "  {}{}", items.join(", "), comma);
        }
        if let Some(n) = &name {
            let _ = writeln!(out, "}};\nunsigned int {}_len = {};", n, data.len());
        }
        return Ok(rc);
    }
    let cols: usize = o.value('c').and_then(|c| c.parse().ok()).unwrap_or(16);
    let group: usize = o.value('g').and_then(|c| c.parse().ok()).unwrap_or(2);
    for (i, chunk) in data.chunks(cols).enumerate() {
        let mut line = format!("{:08x}: ", seek + i * cols);
        for g in 0..cols.div_ceil(group) {
            let part = chunk.get(g * group..).map(|c| &c[..c.len().min(group)]).unwrap_or(&[]);
            for k in 0..group {
                match part.get(k) {
                    Some(b) => line.push_str(&hex(*b)),
                    None => line.push_str("  "),
                }
            }
            line.push(' ');
        }
        line.push(' ');
        line.extend(chunk.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }));
        let _ = writeln!(out, "{}", line);
    }
    let _ = read_all;
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factors_numbers() {
        let mut f = Vec::new();
        factors(600851475143, &mut f);
        f.sort();
        assert_eq!(f, vec![71, 839, 1471, 6857]);
        let mut g = Vec::new();
        factors(18446744073709551557, &mut g);
        assert_eq!(g, vec![18446744073709551557]);
    }

    #[test]
    fn numfmt_scales() {
        assert_eq!(format_scaled(1000.0, Scale::Si), "1.0K");
        assert_eq!(format_scaled(1500000.0, Scale::Si), "1.5M");
        assert_eq!(format_scaled(12345.0, Scale::Si), "13K");
        assert_eq!(format_scaled(2048.0, Scale::IecI), "2.0Ki");
        assert_eq!(parse_scaled("2M", Scale::Si).unwrap(), 2_000_000.0);
        assert_eq!(parse_scaled("1Ki", Scale::Iec).unwrap(), 1024.0);
    }

    #[test]
    fn suffixes() {
        assert_eq!(suffix(0, 2, false), "aa");
        assert_eq!(suffix(27, 2, false), "bb");
        assert_eq!(suffix(5, 2, true), "05");
        assert_eq!(size_arg("2K").unwrap(), 2048);
    }

    #[test]
    fn od_fields() {
        let f = parse_od_type("x1").unwrap();
        assert_eq!(od_field(&f[0], &[0x4a]), " 4a");
        let c = parse_od_type("c").unwrap();
        assert_eq!(od_field(&c[0], b"\n"), "  \\n");
        assert_eq!(fmt_g(1.5, 9), "1.5");
    }

    #[test]
    fn tab_handling() {
        assert_eq!(next_stop(0, &[], 8), 8);
        assert_eq!(next_stop(3, &[4, 10], 8), 4);
    }
}
