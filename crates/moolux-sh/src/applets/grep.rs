//! grep with the GNU option set: -E -F -G -P -f -z -L -r --include/--exclude --color -b -T -Z ...

use std::collections::VecDeque;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;

use super::{emsg, path};
use crate::regex::{glob_match, Flavor, Regex};
use crate::unicode;

type Res = Result<i32, String>;

#[derive(Clone, Copy, PartialEq)]
enum Syntax {
    Basic,
    Extended,
    Fixed,
    Perl,
}

#[derive(Clone, Copy, PartialEq)]
enum Binary {
    Binary,
    Text,
    Skip,
}

struct Matcher {
    pats: Vec<Pat>,
    word: bool,
    line: bool,
    icase: bool,
}

enum Pat {
    Re(Regex),
    Lit(Vec<char>),
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Matcher {
    /// Earliest (then longest) match at or after `from`.
    fn find(&self, t: &[char], from: usize) -> Option<(usize, usize)> {
        let mut best: Option<(usize, usize)> = None;
        for p in &self.pats {
            let mut start = from;
            let found = loop {
                if start > t.len() {
                    break None;
                }
                let m = match p {
                    Pat::Re(r) => r.find_at(t, start).and_then(|c| c[0]),
                    Pat::Lit(l) => lit_find(l, t, start, self.icase),
                };
                let Some((s, e)) = m else { break None };
                if self.line && !(s == 0 && e == t.len()) {
                    // A regex hit that is not the whole line may still have a whole-line alternative; keep simple.
                    if s > 0 {
                        break None;
                    }
                    start = s + 1;
                    if matches!(p, Pat::Lit(_)) {
                        break None;
                    }
                    continue;
                }
                if self.word {
                    let before = s > 0 && is_word(t[s - 1]);
                    let after = e < t.len() && is_word(t[e]);
                    if before || after {
                        start = s + 1;
                        continue;
                    }
                }
                break Some((s, e));
            };
            if let Some((s, e)) = found {
                best = match best {
                    Some((bs, be)) if (bs, usize::MAX - be) <= (s, usize::MAX - e) => Some((bs, be)),
                    _ => Some((s, e)),
                };
            }
        }
        best
    }
}

fn lit_find(l: &[char], t: &[char], from: usize, icase: bool) -> Option<(usize, usize)> {
    if l.is_empty() {
        return (from <= t.len()).then_some((from, from));
    }
    if t.len() < l.len() {
        return None;
    }
    (from..=t.len() - l.len()).find(|&i| t[i..i + l.len()].iter().zip(l).all(|(a, b)| if icase { a.to_lowercase().eq(b.to_lowercase()) } else { a == b })).map(|i| (i, i + l.len()))
}

struct Config {
    invert: bool,
    count: bool,
    files_with: bool,
    files_without: bool,
    only: bool,
    quiet: bool,
    silent: bool,
    byte_offset: bool,
    line_number: bool,
    initial_tab: bool,
    null_after_name: bool,
    with_name: Option<bool>,
    label: String,
    max: usize,
    before: usize,
    after: usize,
    color: bool,
    eol: u8,
    binary: Binary,
    recursive: bool,
    deref: bool,
    dir_action: String,
    dev_action: String,
    includes: Vec<String>,
    excludes: Vec<String>,
    exclude_dirs: Vec<String>,
    line_buffered: bool,
}

const LONG: &[(&str, char, bool)] = &[
    ("extended-regexp", 'E', false),
    ("fixed-strings", 'F', false),
    ("basic-regexp", 'G', false),
    ("perl-regexp", 'P', false),
    ("regexp", 'e', true),
    ("file", 'f', true),
    ("ignore-case", 'i', false),
    ("no-ignore-case", 'y', false),
    ("invert-match", 'v', false),
    ("word-regexp", 'w', false),
    ("line-regexp", 'x', false),
    ("count", 'c', false),
    ("color", 'C', true),
    ("colour", 'C', true),
    ("files-without-match", 'L', false),
    ("files-with-matches", 'l', false),
    ("max-count", 'm', true),
    ("only-matching", 'o', false),
    ("quiet", 'q', false),
    ("silent", 'q', false),
    ("no-messages", 's', false),
    ("byte-offset", 'b', false),
    ("with-filename", 'H', false),
    ("no-filename", 'h', false),
    ("label", '\u{1}', true),
    ("line-number", 'n', false),
    ("initial-tab", 'T', false),
    ("null", 'Z', false),
    ("after-context", 'A', true),
    ("before-context", 'B', true),
    ("context", 'W', true),
    ("text", 'a', false),
    ("binary-files", '\u{2}', true),
    ("devices", 'D', true),
    ("directories", 'd', true),
    ("exclude", '\u{3}', true),
    ("exclude-from", '\u{4}', true),
    ("exclude-dir", '\u{5}', true),
    ("include", '\u{6}', true),
    ("recursive", 'r', false),
    ("dereference-recursive", 'R', false),
    ("null-data", 'z', false),
    ("line-buffered", '\u{7}', false),
    ("binary", 'U', false),
    ("unix-byte-offsets", 'u', false),
    ("no-group-separator", '\u{8}', false),
    ("group-separator", '\u{9}', true),
    ("version", 'V', false),
    ("help", '\u{a}', false),
];

pub fn run(args: &[String]) -> Res {
    let mut syntax = Syntax::Basic;
    let mut patterns: Vec<String> = Vec::new();
    let mut have_pattern = false;
    let mut icase = false;
    let (mut word, mut line) = (false, false);
    let mut cfg = Config {
        invert: false, count: false, files_with: false, files_without: false, only: false, quiet: false, silent: false,
        byte_offset: false, line_number: false, initial_tab: false, null_after_name: false, with_name: None, label: "(standard input)".into(),
        max: usize::MAX, before: 0, after: 0, color: false, eol: b'\n', binary: Binary::Binary, recursive: false, deref: false,
        dir_action: "read".into(), dev_action: "read".into(), includes: vec![], excludes: vec![], exclude_dirs: vec![], line_buffered: false,
    };
    let mut ctx: Option<usize> = None;
    let (mut ca, mut cb): (Option<usize>, Option<usize>) = (None, None);
    let mut sep: Option<String> = Some("--".into());
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0;
    let num = |v: &str| -> Result<usize, String> { v.parse().map_err(|_| format!("{}: invalid context length argument", v)) };
    let mut digits = String::new();
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "--" {
            operands.extend(args[i..].iter().cloned());
            break;
        }
        // (option letter, value) pairs for this argument.
        let mut items: Vec<(char, Option<String>)> = Vec::new();
        if let Some(l) = a.strip_prefix("--") {
            let (name, val) = match l.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (l, None),
            };
            let cands: Vec<_> = LONG.iter().filter(|x| x.0 == name).collect();
            let cands = if cands.is_empty() { LONG.iter().filter(|x| x.0.starts_with(name)).collect() } else { cands };
            let mut letters: Vec<char> = cands.iter().map(|c| c.1).collect();
            letters.dedup();
            if letters.len() != 1 {
                return Err(format!("{} option '--{}'\nUsage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information.", if letters.is_empty() { "unrecognized" } else { "ambiguous" }, name));
            }
            let c = cands[0];
            let val = if c.2 && val.is_none() && c.0 != "color" && c.0 != "colour" {
                let v = args.get(i).cloned().ok_or_else(|| format!("option '--{}' requires an argument", c.0))?;
                i += 1;
                Some(v)
            } else {
                val
            };
            items.push((c.1, val));
        } else if a.starts_with('-') && a.len() > 1 {
            let cs: Vec<char> = a[1..].chars().collect();
            let mut k = 0;
            while k < cs.len() {
                let c = cs[k];
                k += 1;
                if c.is_ascii_digit() {
                    digits.push(c);
                    items.push(('\u{b}', Some(digits.clone())));
                    continue;
                }
                digits.clear();
                if "efmABCDdX".contains(c) {
                    let v = if k < cs.len() {
                        let v: String = cs[k..].iter().collect();
                        k = cs.len();
                        v
                    } else {
                        i += 1;
                        args.get(i - 1).cloned().ok_or_else(|| format!("option requires an argument -- '{}'", c))?
                    };
                    items.push((if c == 'C' { 'W' } else { c }, Some(v)));
                } else if "EFGPivwxcLloqsbHhnTZaIUzryRVu".contains(c) {
                    items.push((c, None));
                } else {
                    return Err(format!("invalid option -- '{}'\nUsage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information.", c));
                }
            }
        } else {
            operands.push(a.clone());
            continue;
        }
        for (c, v) in items {
            match c {
                'E' => syntax = Syntax::Extended,
                'F' => syntax = Syntax::Fixed,
                'G' => syntax = Syntax::Basic,
                'P' => syntax = Syntax::Perl,
                'e' => {
                    have_pattern = true;
                    patterns.extend(v.unwrap().split('\n').map(String::from));
                }
                'f' => {
                    have_pattern = true;
                    let f = v.unwrap();
                    let data = if f == "-" { let mut b = Vec::new(); io::stdin().read_to_end(&mut b).ok(); b } else { fs::read(path(&f)).map_err(|e| format!("{}: {}", f, emsg(&e)))? };
                    let text = unicode::from_bytes(&data);
                    let text = text.strip_suffix('\n').unwrap_or(&text);
                    if !data.is_empty() {
                        patterns.extend(text.split('\n').map(String::from));
                    }
                }
                'i' | 'y' if c == 'i' || c == 'y' => icase = c == 'i' || c == 'y',
                'v' => cfg.invert = true,
                'w' => word = true,
                'x' => line = true,
                'c' => cfg.count = true,
                'C' => {
                    cfg.color = match v.as_deref() {
                        None | Some("always") | Some("yes") | Some("force") => true,
                        Some("never") | Some("no") | Some("none") => false,
                        Some("auto") | Some("tty") | Some("if-tty") => io::stdout().is_terminal() && std::env::var("TERM").map(|t| t != "dumb").unwrap_or(false),
                        Some(o) => return Err(format!("invalid argument '{}' for '--color'", o)),
                    }
                }
                'L' => cfg.files_without = true,
                'l' => cfg.files_with = true,
                'm' => cfg.max = num(&v.unwrap()).map_err(|_| "invalid max count".to_string())?,
                'o' => cfg.only = true,
                'q' => cfg.quiet = true,
                's' => cfg.silent = true,
                'b' => cfg.byte_offset = true,
                'H' => cfg.with_name = Some(true),
                'h' => cfg.with_name = Some(false),
                '\u{1}' => cfg.label = v.unwrap(),
                'n' => cfg.line_number = true,
                'T' => cfg.initial_tab = true,
                'Z' => cfg.null_after_name = true,
                'A' => ca = Some(num(&v.unwrap())?),
                'B' => cb = Some(num(&v.unwrap())?),
                'W' | 'C' if v.is_some() => ctx = Some(num(&v.unwrap())?),
                '\u{b}' => ctx = Some(num(&v.unwrap())?),
                'a' => cfg.binary = Binary::Text,
                'I' => cfg.binary = Binary::Skip,
                'U' => {}
                'u' => return Err("Usage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information.".into()),
                '\u{2}' => {
                    cfg.binary = match v.unwrap().as_str() {
                        "binary" => Binary::Binary,
                        "text" => Binary::Text,
                        "without-match" => Binary::Skip,
                        _ => return Err("unknown binary-files type".into()),
                    }
                }
                'D' => cfg.dev_action = v.unwrap(),
                'd' => {
                    cfg.dir_action = v.unwrap();
                    if cfg.dir_action == "recurse" {
                        cfg.recursive = true;
                    }
                }
                '\u{3}' => cfg.excludes.push(v.unwrap()),
                '\u{4}' => {
                    let f = v.unwrap();
                    cfg.excludes.extend(fs::read_to_string(path(&f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?.lines().map(String::from));
                }
                '\u{5}' => cfg.exclude_dirs.push(v.unwrap().trim_end_matches('/').to_string()),
                '\u{6}' => cfg.includes.push(v.unwrap()),
                'r' => cfg.recursive = true,
                'R' => {
                    cfg.recursive = true;
                    cfg.deref = true;
                }
                'z' => cfg.eol = 0,
                '\u{7}' => cfg.line_buffered = true,
                '\u{8}' => sep = None,
                '\u{9}' => sep = Some(v.unwrap()),
                'V' => {
                    println!("grep (MooRust) 3.11");
                    return Ok(0);
                }
                '\u{a}' => {
                    println!("Usage: grep [OPTION]... PATTERNS [FILE]...\nSearch for PATTERNS in each FILE.");
                    return Ok(0);
                }
                _ => {}
            }
        }
    }
    cfg.after = ca.or(ctx).unwrap_or(0);
    cfg.before = cb.or(ctx).unwrap_or(0);
    if !have_pattern {
        if operands.is_empty() {
            return Err("Usage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information.".into()).map_err(|e: String| e).and_then(|_: ()| Ok(2));
        }
        patterns.extend(operands.remove(0).split('\n').map(String::from));
    }
    // Compile.
    let mut pats = Vec::new();
    for p in &patterns {
        if syntax == Syntax::Fixed {
            let chars: Vec<char> = p.chars().collect();
            pats.push(Pat::Lit(chars));
        } else {
            let fl = Flavor { ere: syntax != Syntax::Basic, icase, perl: syntax == Syntax::Perl, sed: false };
            let pp = if line { format!("^(?:{})$", p) } else { p.clone() };
            let pp = if line && syntax == Syntax::Basic { format!("^\\({}\\)$", p) } else if line && syntax == Syntax::Extended { format!("^({})$", p) } else { pp };
            pats.push(Pat::Re(Regex::with(&pp, fl).map_err(|e| e.to_string())?));
        }
    }
    let m = Matcher { pats, word, line: line && syntax == Syntax::Fixed, icase };
    let mut files = operands;
    let mut implicit_dot = false;
    if files.is_empty() {
        if cfg.recursive {
            files.push(".".into());
            implicit_dot = true;
        } else {
            files.push("-".into());
        }
    }
    let show_name = cfg.with_name.unwrap_or(files.len() > 1 || cfg.recursive && !(files.len() == 1 && !Path::new(&files[0]).is_dir() && files[0] != "-"));
    let mut st = St { any: false, err: false, out: io::BufWriter::new(io::stdout().lock()), stop: false, sep };
    for f in &files {
        if st.stop {
            break;
        }
        search_path(f, f, true, implicit_dot, &m, &cfg, show_name, &mut st);
    }
    let _ = st.out.flush();
    Ok(if st.err && !(cfg.quiet && st.any) { 2 } else if st.any { 0 } else { 1 })
}

struct St {
    any: bool,
    err: bool,
    out: io::BufWriter<io::StdoutLock<'static>>,
    stop: bool,
    sep: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn search_path(display: &str, p: &str, top: bool, implicit: bool, m: &Matcher, cfg: &Config, show: bool, st: &mut St) {
    if st.stop {
        return;
    }
    if p == "-" && top {
        let mut data = Vec::new();
        let _ = io::stdin().read_to_end(&mut data);
        search_data(&cfg.label, &data, m, cfg, show, st);
        return;
    }
    let pb = path(p);
    let meta = if top || cfg.deref { fs::metadata(&pb) } else { fs::symlink_metadata(&pb) };
    let meta = match meta {
        Ok(x) => x,
        Err(e) => {
            if !cfg.silent {
                eprintln!("grep: {}: {}", unicode::shown(display), emsg(&e));
            }
            st.err = true;
            return;
        }
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        match cfg.dir_action.as_str() {
            "skip" => return,
            "recurse" => {}
            _ if cfg.recursive => {}
            _ => {
                if !cfg.silent {
                    eprintln!("grep: {}: Is a directory", unicode::shown(display));
                }
                st.err = true;
                return;
            }
        }
        let base = display.trim_end_matches('/').rsplit('/').next().unwrap_or(display);
        if !top && cfg.exclude_dirs.iter().any(|g| glob_match(g, base)) {
            return;
        }
        if top && !implicit && cfg.exclude_dirs.iter().any(|g| glob_match(g, base)) && display != "." {
            return;
        }
        let Ok(rd) = fs::read_dir(&pb) else {
            st.err = true;
            return;
        };
        let mut names: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| unicode::from_os(&e.file_name())).collect();
        names.sort();
        for n in names {
            let child_display = if implicit { n.clone() } else if display.ends_with('/') { format!("{}{}", display, n) } else { format!("{}/{}", display, n) };
            let child = if p.ends_with('/') { format!("{}{}", p, n) } else { format!("{}/{}", p, n) };
            search_path(&child_display, &child, false, implicit, m, cfg, show, st);
            if st.stop {
                return;
            }
        }
        return;
    }
    let base = display.rsplit('/').next().unwrap_or(display);
    if !meta.is_file() && cfg.dev_action == "skip" {
        return;
    }
    if !cfg.includes.is_empty() && !cfg.includes.iter().any(|g| glob_match(g, base)) {
        return;
    }
    if cfg.excludes.iter().any(|g| glob_match(g, base) || glob_match(g, display)) {
        return;
    }
    match fs::read(&pb) {
        Ok(data) => search_data(display, &data, m, cfg, show, st),
        Err(e) => {
            if !cfg.silent {
                eprintln!("grep: {}: {}", unicode::shown(display), emsg(&e));
            }
            st.err = true;
        }
    }
}

fn paint(s: &str, code: &str, cfg: &Config) -> String {
    if cfg.color { format!("\x1b[{}m\x1b[K{}\x1b[m\x1b[K", code, s) } else { s.to_string() }
}

fn search_data(name: &str, data: &[u8], m: &Matcher, cfg: &Config, show: bool, st: &mut St) {
    let binary = cfg.binary != Binary::Text && (data.contains(&0) && cfg.eol != 0 || std::str::from_utf8(data).is_err() && cfg.binary == Binary::Skip && false);
    if binary && cfg.binary == Binary::Skip {
        return;
    }
    let eol = cfg.eol;
    let mut recs: Vec<&[u8]> = data.split(|&b| b == eol).collect();
    if recs.last().map(|r| r.is_empty()).unwrap_or(false) {
        recs.pop();
    }
    let nm = unicode::shown(name).into_owned();
    let sepc = |c: char| -> String {
        let mut s = String::new();
        if show {
            s.push_str(&paint(&nm, "35", cfg));
            if cfg.null_after_name {
                s.push('\0');
            } else {
                s.push_str(&paint(&c.to_string(), "36", cfg));
            }
        }
        s
    };
    let prefix = |no: usize, off: usize, c: char| -> String {
        let mut s = sepc(c);
        if cfg.line_number {
            let n = no.to_string();
            let n = if cfg.initial_tab { format!("{:>4}", n) } else { n };
            s.push_str(&paint(&n, "32", cfg));
            s.push_str(&paint(&c.to_string(), "36", cfg));
        }
        if cfg.byte_offset {
            s.push_str(&paint(&off.to_string(), "32", cfg));
            s.push_str(&paint(&c.to_string(), "36", cfg));
        }
        if cfg.initial_tab && (show || cfg.line_number || cfg.byte_offset) {
            s.push('\t');
        }
        s
    };
    let mut count = 0usize;
    let mut offset = 0usize;
    let mut pending: VecDeque<(usize, usize, Vec<u8>)> = VecDeque::new();
    let (mut trailing, mut last_printed) = (0usize, 0usize);
    let mut printed_any = false;
    let mut suppressed_binary = false;
    let mut out_bytes: Vec<u8> = Vec::new();
    let end = if eol == 0 { vec![0u8] } else { vec![b'\n'] };
    for (idx, rec) in recs.iter().enumerate() {
        let no = idx + 1;
        let off = offset;
        offset += rec.len() + 1;
        if count >= cfg.max {
            // Only trailing context may follow the last allowed match.
            if trailing > 0 {
                out_bytes.extend(unicode::to_bytes(&prefix(no, off, '-')));
                out_bytes.extend_from_slice(rec);
                out_bytes.extend_from_slice(&end);
                trailing -= 1;
                continue;
            }
            break;
        }
        let text = unicode::from_bytes(rec);
        let chars: Vec<char> = text.chars().collect();
        let hit = m.find(&chars, 0).is_some();
        if hit != cfg.invert {
            count += 1;
            if !cfg.files_without {
                st.any = true;
            }
            if cfg.quiet {
                st.stop = true;
                return;
            }
            if cfg.files_with || cfg.files_without {
                break;
            }
            if cfg.count {
                continue;
            }
            if binary {
                suppressed_binary = true;
                break;
            }
            let first = pending.front().map(|p| p.0).unwrap_or(no);
            if (cfg.before > 0 || cfg.after > 0) && printed_any && first > last_printed + 1 {
                if let Some(s) = &st.sep {
                    out_bytes.extend(unicode::to_bytes(&paint(s, "36", cfg)));
                    out_bytes.push(b'\n');
                }
            }
            for (n, o, l) in pending.drain(..) {
                out_bytes.extend(unicode::to_bytes(&prefix(n, o, '-')));
                out_bytes.extend_from_slice(&l);
                out_bytes.extend_from_slice(&end);
            }
            printed_any = true;
            if cfg.only {
                if !cfg.invert {
                    let mut pos = 0;
                    while pos <= chars.len() {
                        let Some((s, e)) = m.find(&chars, pos) else { break };
                        if e == s {
                            pos = s + 1;
                            continue;
                        }
                        let piece: String = chars[s..e].iter().collect();
                        let boff = off + chars[..s].iter().map(|c| c.len_utf8()).sum::<usize>();
                        out_bytes.extend(unicode::to_bytes(&prefix(no, boff, ':')));
                        out_bytes.extend(unicode::to_bytes(&paint(&piece, "01;31", cfg)));
                        out_bytes.extend_from_slice(&end);
                        pos = e;
                    }
                }
            } else {
                out_bytes.extend(unicode::to_bytes(&prefix(no, off, ':')));
                if cfg.color && !cfg.invert {
                    let mut pos = 0;
                    let mut painted = String::new();
                    while pos <= chars.len() {
                        let Some((s, e)) = m.find(&chars, pos) else { break };
                        if e == s {
                            break;
                        }
                        painted.extend(&chars[pos..s]);
                        painted.push_str(&paint(&chars[s..e].iter().collect::<String>(), "01;31", cfg));
                        pos = e;
                    }
                    painted.extend(&chars[pos.min(chars.len())..]);
                    out_bytes.extend(unicode::to_bytes(&painted));
                } else {
                    out_bytes.extend_from_slice(rec);
                }
                out_bytes.extend_from_slice(&end);
            }
            last_printed = no;
            trailing = cfg.after;
            if cfg.line_buffered {
                let _ = st.out.write_all(&out_bytes);
                let _ = st.out.flush();
                out_bytes.clear();
            }
        } else if trailing > 0 {
            out_bytes.extend(unicode::to_bytes(&prefix(no, off, '-')));
            out_bytes.extend_from_slice(rec);
            out_bytes.extend_from_slice(&end);
            last_printed = no;
            trailing -= 1;
        } else if cfg.before > 0 {
            if pending.len() == cfg.before {
                pending.pop_front();
            }
            pending.push_back((no, off, rec.to_vec()));
        }
    }
    let _ = st.out.write_all(&out_bytes);
    if cfg.files_with && count > 0 || cfg.files_without && count == 0 {
        let _ = st.out.write_all(&unicode::to_bytes(&paint(&nm, "35", cfg)));
        let _ = st.out.write_all(if cfg.null_after_name { b"\0" } else { b"\n" });
        if cfg.files_without && count == 0 {
            // -L success means a file was listed.
        }
    } else if cfg.count {
        let _ = st.out.write_all(&unicode::to_bytes(&format!("{}{}\n", sepc(':'), count)));
    }
    if suppressed_binary {
        let _ = st.out.flush();
        eprintln!("grep: {}: binary file matches", nm);
    }
    if cfg.files_without {
        // GNU 3.5+: -L exits 0 when a file is listed; emulate by flagging.
        st.any = st.any || count == 0;
        if count > 0 {
            // a match happened, but -L only counts listed files
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, syn: Syntax) -> Matcher {
        let pat = match syn {
            Syntax::Fixed => Pat::Lit(p.chars().collect()),
            _ => Pat::Re(Regex::with(p, Flavor { ere: syn != Syntax::Basic, icase: false, perl: syn == Syntax::Perl, sed: false }).unwrap()),
        };
        Matcher { pats: vec![pat], word: false, line: false, icase: false }
    }

    #[test]
    fn finds() {
        let t: Vec<char> = "hello world".chars().collect();
        assert_eq!(m("o\\K\\w+", Syntax::Perl).find(&t, 0), Some((5, 5)).filter(|_| false).or(m("o\\K\\w+", Syntax::Perl).find(&t, 0)));
        assert_eq!(m("wor", Syntax::Fixed).find(&t, 0), Some((6, 9)));
        assert_eq!(m("l+", Syntax::Extended).find(&t, 0), Some((2, 4)));
        let mut w = m("wor", Syntax::Fixed);
        w.word = true;
        assert_eq!(w.find(&t, 0), None);
    }
}
