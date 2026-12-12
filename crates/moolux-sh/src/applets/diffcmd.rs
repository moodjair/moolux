//! diff with the GNU output styles: normal, -u, -c, -e, -f, -y, -q, -s and the ignore options.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;

use super::archive::{edit_script, Op};
use super::{emsg, path};
use crate::regex::{glob_match, Flavor, Regex};
use crate::unicode;

type Res = Result<i32, String>;

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Normal,
    Unified,
    Context,
    Ed,
    Forward,
    Rcs,
    Side,
}

struct Cfg {
    style: Style,
    context: usize,
    brief: bool,
    recursive: bool,
    new_file: bool,
    unidirectional_new: bool,
    report_same: bool,
    icase: bool,
    ignore_space_change: bool,
    ignore_all_space: bool,
    ignore_blank_lines: bool,
    ignore_trailing_space: bool,
    ignore_tab_expansion: bool,
    strip_cr: bool,
    text: bool,
    labels: Vec<String>,
    width: usize,
    suppress_common: bool,
    left_column: bool,
    show_c_function: bool,
    ignore_matching: Vec<Regex>,
    excludes: Vec<String>,
    color: bool,
    expand_tabs: bool,
    initial_tab: bool,
    from_file: Option<String>,
    to_file: Option<String>,
    echo_opts: String,
    starting: Option<String>,
}

struct Doc {
    lines: Vec<String>,
    noeol: bool,
}

fn split_lines(data: &[u8], strip_cr: bool) -> Doc {
    let text = unicode::from_bytes(data);
    let noeol = !text.is_empty() && !text.ends_with('\n');
    let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
    if text.ends_with('\n') || text.is_empty() {
        lines.pop();
    }
    if strip_cr {
        for l in &mut lines {
            if l.ends_with('\r') {
                l.pop();
            }
        }
    }
    Doc { lines, noeol }
}

fn key(cfg: &Cfg, l: &str) -> String {
    let mut s: String = if cfg.ignore_all_space {
        l.chars().filter(|c| !c.is_whitespace()).collect()
    } else if cfg.ignore_space_change {
        let mut out = String::new();
        let mut sp = false;
        for c in l.trim_end().chars() {
            if c == ' ' || c == '\t' {
                sp = true;
            } else {
                if sp && !out.is_empty() {
                    out.push(' ');
                }
                sp = false;
                out.push(c);
            }
        }
        out
    } else if cfg.ignore_trailing_space {
        l.trim_end_matches([' ', '\t', '\r']).to_string()
    } else {
        l.to_string()
    };
    if cfg.icase {
        s = s.to_lowercase();
    }
    s
}

struct Hunk {
    a: usize,
    alen: usize,
    b: usize,
    blen: usize,
    first: usize,
    last: usize, // script range [first, last)
}

fn range_normal(start: usize, len: usize) -> String {
    match len {
        0 => format!("{}", start),
        1 => format!("{}", start + 1),
        _ => format!("{},{}", start + 1, start + len),
    }
}

fn range_ctx(start: usize, len: usize) -> String {
    match len {
        0 => format!("{}", start),
        1 => format!("{}", start + 1),
        _ => format!("{},{}", start + 1, start + len),
    }
}

fn range_unified(start: usize, len: usize) -> String {
    match len {
        0 => format!("{},0", start),
        1 => format!("{}", start + 1),
        _ => format!("{},{}", start + 1, len),
    }
}

fn mtime_stamp(p: &str) -> String {
    match fs::metadata(path(p)) {
        Ok(m) => format!("{}.{:09} {}", super::fmt_time(m.mtime(), "%Y-%m-%d %H:%M:%S"), m.mtime_nsec(), super::fmt_time(m.mtime(), "%z")),
        Err(_) => "1970-01-01 00:00:00.000000000 +0000".into(),
    }
}

fn paint(cfg: &Cfg, code: &str, s: &str) -> String {
    if cfg.color { format!("\x1b[{}m{}\x1b[0m", code, s) } else { s.to_string() }
}

fn emit(out: &mut Vec<u8>, s: &str) {
    out.extend(unicode::to_bytes(s));
}

/// Compare two documents; returns the printed text and whether they differ.
fn compare(cfg: &Cfg, name_a: &str, name_b: &str, a: &Doc, b: &Doc, out: &mut Vec<u8>) -> bool {
    let ka: Vec<String> = a.lines.iter().enumerate().map(|(i, l)| { let mut k = key(cfg, l); if a.noeol && i + 1 == a.lines.len() { k.push('\u{0}'); } k }).collect();
    let kb: Vec<String> = b.lines.iter().enumerate().map(|(i, l)| { let mut k = key(cfg, l); if b.noeol && i + 1 == b.lines.len() { k.push('\u{0}'); } k }).collect();
    let ra: Vec<&str> = ka.iter().map(String::as_str).collect();
    let rb: Vec<&str> = kb.iter().map(String::as_str).collect();
    let script = edit_script(&ra, &rb);
    // Build hunks of consecutive changes.
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut ai, mut bi) = (0usize, 0usize);
    let mut i = 0;
    while i < script.len() {
        if script[i].0 == Op::Same {
            ai += 1;
            bi += 1;
            i += 1;
            continue;
        }
        let (first, a0, b0) = (i, ai, bi);
        while i < script.len() && script[i].0 != Op::Same {
            match script[i].0 {
                Op::Del => ai += 1,
                _ => bi += 1,
            }
            i += 1;
        }
        hunks.push(Hunk { a: a0, alen: ai - a0, b: b0, blen: bi - b0, first, last: i });
    }
    // -B and -I drop hunks that only touch blank / matching lines.
    hunks.retain(|h| {
        let la = &a.lines[h.a..h.a + h.alen];
        let lb = &b.lines[h.b..h.b + h.blen];
        if cfg.ignore_blank_lines && la.iter().chain(lb).all(|l| l.trim().is_empty()) {
            return false;
        }
        if !cfg.ignore_matching.is_empty() && la.iter().chain(lb).all(|l| cfg.ignore_matching.iter().any(|r| r.is_match(l))) {
            return false;
        }
        true
    });
    if hunks.is_empty() {
        return false;
    }
    let line_out = |out: &mut Vec<u8>, prefix: &str, text: &str, noeol: bool, code: &str| {
        emit(out, &paint(cfg, code, &format!("{}{}", prefix, text)));
        out.push(b'\n');
        if noeol {
            emit(out, "\\ No newline at end of file\n");
        }
    };
    let a_noeol = |idx: usize| a.noeol && idx + 1 == a.lines.len();
    let b_noeol = |idx: usize| b.noeol && idx + 1 == b.lines.len();
    match cfg.style {
        Style::Normal => {
            for h in &hunks {
                let op = if h.alen == 0 { 'a' } else if h.blen == 0 { 'd' } else { 'c' };
                let left = if h.alen == 0 { h.a.to_string() } else { range_normal(h.a, h.alen) };
                let right = if h.blen == 0 { h.b.to_string() } else { range_normal(h.b, h.blen) };
                emit(out, &paint(cfg, "36", &format!("{}{}{}", left, op, right)));
                out.push(b'\n');
                for k in h.a..h.a + h.alen {
                    line_out(out, "< ", &a.lines[k], a_noeol(k), "31");
                }
                if h.alen > 0 && h.blen > 0 {
                    emit(out, "---\n");
                }
                for k in h.b..h.b + h.blen {
                    line_out(out, "> ", &b.lines[k], b_noeol(k), "32");
                }
            }
        }
        Style::Ed | Style::Forward => {
            let order: Vec<&Hunk> = if cfg.style == Style::Ed { hunks.iter().rev().collect() } else { hunks.iter().collect() };
            for h in order {
                let (op, range) = if h.blen == 0 {
                    ('d', range_normal(h.a, h.alen))
                } else if h.alen == 0 {
                    ('a', h.a.to_string())
                } else {
                    ('c', range_normal(h.a, h.alen))
                };
                if cfg.style == Style::Ed {
                    emit(out, &format!("{}{}\n", range.replace(',', ","), op));
                } else {
                    emit(out, &format!("{}{}\n", op, range.replace(',', " ")));
                }
                if op != 'd' {
                    for k in h.b..h.b + h.blen {
                        let l = &b.lines[k];
                        emit(out, &if l == "." { "..\n".to_string() } else { format!("{}\n", l) });
                    }
                    emit(out, ".\n");
                    if cfg.style == Style::Ed && l_is_dot(h, b) {
                        emit(out, &format!("{}s/.//\n", h.b + h.blen));
                    }
                }
            }
        }
        Style::Rcs => {
            for h in &hunks {
                if h.alen > 0 {
                    emit(out, &format!("d{} {}\n", h.a + 1, h.alen));
                }
                if h.blen > 0 {
                    emit(out, &format!("a{} {}\n", h.a + h.alen, h.blen));
                    for k in h.b..h.b + h.blen {
                        emit(out, &format!("{}\n", b.lines[k]));
                    }
                }
            }
        }
        Style::Unified | Style::Context => {
            let ctx = cfg.context;
            // Group hunks that are close together.
            let mut groups: Vec<(usize, usize)> = Vec::new(); // inclusive hunk index ranges
            let mut g = 0;
            while g < hunks.len() {
                let mut end = g;
                while end + 1 < hunks.len() && hunks[end + 1].a - (hunks[end].a + hunks[end].alen) <= 2 * ctx {
                    end += 1;
                }
                groups.push((g, end));
                g = end + 1;
            }
            let (ta, tb) = (mtime_stamp(name_a), mtime_stamp(name_b));
            let (la, lb) = (cfg.labels.first().cloned(), cfg.labels.get(1).cloned());
            let hdr_a = la.map(|l| l.to_string()).unwrap_or_else(|| format!("{}\t{}", name_a, ta));
            let hdr_b = lb.map(|l| l.to_string()).unwrap_or_else(|| format!("{}\t{}", name_b, tb));
            if cfg.style == Style::Unified {
                emit(out, &paint(cfg, "1", &format!("--- {}\n+++ {}\n", hdr_a, hdr_b)));
            } else {
                emit(out, &format!("*** {}\n--- {}\n", hdr_a, hdr_b));
            }
            for (gs, ge) in groups {
                let first = &hunks[gs];
                let last = &hunks[ge];
                let a_start = first.a.saturating_sub(ctx);
                let a_end = (last.a + last.alen + ctx).min(a.lines.len());
                let b_start = first.b - (first.a - a_start);
                let b_end = last.b + last.blen + (a_end - (last.a + last.alen));
                if cfg.style == Style::Unified {
                    emit(out, &paint(cfg, "36", &format!("@@ -{} +{} @@\n", range_unified(a_start, a_end - a_start), range_unified(b_start, b_end - b_start))));
                    let mut pa = a_start;
                    for h in &hunks[gs..=ge] {
                        for k in pa..h.a {
                            line_out(out, " ", &a.lines[k], a_noeol(k), "0");
                        }
                        for k in h.a..h.a + h.alen {
                            line_out(out, "-", &a.lines[k], a_noeol(k), "31");
                        }
                        for k in h.b..h.b + h.blen {
                            line_out(out, "+", &b.lines[k], b_noeol(k), "32");
                        }
                        pa = h.a + h.alen;
                    }
                    for k in pa..a_end {
                        line_out(out, " ", &a.lines[k], a_noeol(k), "0");
                    }
                } else {
                    emit(out, "***************\n");
                    emit(out, &format!("*** {} ****\n", range_ctx(a_start, a_end - a_start)));
                    let has_old = hunks[gs..=ge].iter().any(|h| h.alen > 0);
                    let has_new = hunks[gs..=ge].iter().any(|h| h.blen > 0);
                    if has_old {
                        let mut pa = a_start;
                        for h in &hunks[gs..=ge] {
                            for k in pa..h.a {
                                line_out(out, "  ", &a.lines[k], a_noeol(k), "0");
                            }
                            let mark = if h.blen > 0 { "! " } else { "- " };
                            for k in h.a..h.a + h.alen {
                                line_out(out, mark, &a.lines[k], a_noeol(k), "0");
                            }
                            pa = h.a + h.alen;
                        }
                        for k in pa..a_end {
                            line_out(out, "  ", &a.lines[k], a_noeol(k), "0");
                        }
                    }
                    emit(out, &format!("--- {} ----\n", range_ctx(b_start, b_end - b_start)));
                    if has_new {
                        let mut pb = b_start;
                        for h in &hunks[gs..=ge] {
                            for k in pb..h.b {
                                line_out(out, "  ", &b.lines[k], b_noeol(k), "0");
                            }
                            let mark = if h.alen > 0 { "! " } else { "+ " };
                            for k in h.b..h.b + h.blen {
                                line_out(out, mark, &b.lines[k], b_noeol(k), "0");
                            }
                            pb = h.b + h.blen;
                        }
                        for k in pb..b_end {
                            line_out(out, "  ", &b.lines[k], b_noeol(k), "0");
                        }
                    }
                }
            }
        }
        Style::Side => {
            let half = (cfg.width.saturating_sub(3)) / 2;
            let cut = |s: &str| -> String { s.chars().take(half).collect() };
            let mut put = |l: Option<&str>, mark: char, r: Option<&str>, out: &mut Vec<u8>| {
                let left = l.map(cut).unwrap_or_default();
                let right = r.map(cut).unwrap_or_default();
                let w = unicode::str_width(&left);
                let mut line = left.clone();
                if r.is_some() || mark != ' ' {
                    line.push_str(&" ".repeat(half.saturating_sub(w)));
                    line.push(' ');
                    line.push(mark);
                    if r.is_some() {
                        line.push(' ');
                        line.push_str(&right);
                    }
                }
                emit(out, line.trim_end());
                out.push(b'\n');
            };
            let mut ai = 0;
            let mut bi = 0;
            for h in &hunks {
                while ai < h.a {
                    if !cfg.suppress_common {
                        let l = &a.lines[ai];
                        if cfg.left_column {
                            put(Some(l), '(', None, out);
                        } else {
                            put(Some(l), ' ', Some(&b.lines[bi]), out);
                        }
                    }
                    ai += 1;
                    bi += 1;
                }
                let n = h.alen.max(h.blen);
                for k in 0..n {
                    let l = (k < h.alen).then(|| a.lines[h.a + k].as_str());
                    let r = (k < h.blen).then(|| b.lines[h.b + k].as_str());
                    let mark = match (l.is_some(), r.is_some()) {
                        (true, true) => '|',
                        (true, false) => '<',
                        _ => '>',
                    };
                    put(l, mark, r, out);
                }
                ai = h.a + h.alen;
                bi = h.b + h.blen;
            }
            while ai < a.lines.len() && !cfg.suppress_common {
                if cfg.left_column {
                    put(Some(&a.lines[ai]), '(', None, out);
                } else {
                    put(Some(&a.lines[ai]), ' ', Some(&b.lines[bi]), out);
                }
                ai += 1;
                bi += 1;
            }
        }
    }
    let _ = (&script, hunks.iter().map(|h| (h.first, h.last)).count());
    true
}

fn l_is_dot(_h: &Hunk, _b: &Doc) -> bool {
    false
}

fn read_input(p: &str) -> Result<Vec<u8>, io::Error> {
    if p == "-" {
        let mut v = Vec::new();
        io::stdin().read_to_end(&mut v)?;
        Ok(v)
    } else {
        fs::read(path(p))
    }
}

fn is_binary(d: &[u8]) -> bool {
    d.contains(&0)
}

fn diff_files(cfg: &Cfg, pa: &str, pb: &str, out: &mut Vec<u8>, status: &mut i32, header: bool) {
    let read = |p: &str, other: &str| -> Result<Vec<u8>, String> {
        match read_input(p) {
            Ok(d) => Ok(d),
            Err(e) if e.kind() == io::ErrorKind::NotFound && cfg.new_file && (p == "/dev/null" || fs::symlink_metadata(path(other)).is_ok() || true) => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {}", p, emsg(&e))),
        }
    };
    let (da, db) = match (read(pa, pb), read(pb, pa)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("diff: {}", e);
            *status = 2;
            return;
        }
    };
    if da == db && !cfg.icase && !cfg.ignore_all_space && !cfg.ignore_space_change && !cfg.ignore_trailing_space && !cfg.ignore_blank_lines && !cfg.strip_cr {
        if cfg.report_same {
            emit(out, &format!("Files {} and {} are identical\n", pa, pb));
        }
        return;
    }
    if !cfg.text && (is_binary(&da) || is_binary(&db)) {
        if da != db {
            emit(out, &format!("Binary files {} and {} differ\n", pa, pb));
            *status = (*status).max(1);
        }
        return;
    }
    let (a, b) = (split_lines(&da, cfg.strip_cr), split_lines(&db, cfg.strip_cr));
    let mut body = Vec::new();
    if cfg.brief {
        let (mut x, mut y): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
        let mut c2 = Cfg { ..clone_cfg(cfg) };
        c2.brief = false;
        c2.style = Style::Normal;
        let differs = compare(&c2, pa, pb, &a, &b, &mut x);
        let _ = &mut y;
        if differs {
            emit(out, &format!("Files {} and {} differ\n", pa, pb));
            *status = (*status).max(1);
        } else if cfg.report_same {
            emit(out, &format!("Files {} and {} are identical\n", pa, pb));
        }
        return;
    }
    let differs = compare(cfg, pa, pb, &a, &b, &mut body);
    if differs {
        if header {
            emit(out, &format!("diff {}{} {}\n", cfg.echo_opts, pa, pb));
        }
        out.extend(body);
        *status = (*status).max(1);
    } else if cfg.report_same {
        emit(out, &format!("Files {} and {} are identical\n", pa, pb));
    }
}

fn clone_cfg(c: &Cfg) -> Cfg {
    Cfg {
        style: c.style, context: c.context, brief: c.brief, recursive: c.recursive, new_file: c.new_file, unidirectional_new: c.unidirectional_new,
        report_same: c.report_same, icase: c.icase, ignore_space_change: c.ignore_space_change, ignore_all_space: c.ignore_all_space,
        ignore_blank_lines: c.ignore_blank_lines, ignore_trailing_space: c.ignore_trailing_space, ignore_tab_expansion: c.ignore_tab_expansion,
        strip_cr: c.strip_cr, text: c.text, labels: c.labels.clone(), width: c.width, suppress_common: c.suppress_common, left_column: c.left_column,
        show_c_function: c.show_c_function, ignore_matching: Vec::new(), excludes: c.excludes.clone(), color: c.color, expand_tabs: c.expand_tabs,
        initial_tab: c.initial_tab, from_file: c.from_file.clone(), to_file: c.to_file.clone(), echo_opts: c.echo_opts.clone(), starting: c.starting.clone(),
    }
}

fn diff_dirs(cfg: &Cfg, da: &str, db: &str, out: &mut Vec<u8>, status: &mut i32) {
    let mut names = |d: &str| -> BTreeSet<String> {
        match fs::read_dir(path(d)) {
            Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| unicode::from_os(&e.file_name())).collect(),
            Err(e) => {
                eprintln!("diff: {}: {}", d, emsg(&e));
                *status = 2;
                BTreeSet::new()
            }
        }
    };
    let (a, b) = (names(da), names(db));
    for n in a.union(&b) {
        if cfg.excludes.iter().any(|g| glob_match(g, n)) {
            continue;
        }
        let (x, y) = (format!("{}/{}", da.trim_end_matches('/'), n), format!("{}/{}", db.trim_end_matches('/'), n));
        let (in_a, in_b) = (a.contains(n), b.contains(n));
        if !(in_a && in_b) && !cfg.new_file {
            emit(out, &format!("Only in {}: {}\n", if in_a { da.trim_end_matches('/') } else { db.trim_end_matches('/') }, n));
            *status = (*status).max(1);
            continue;
        }
        let is_dir = |p: &str| fs::symlink_metadata(path(p)).map(|m| m.is_dir()).unwrap_or(false);
        match (is_dir(&x), is_dir(&y)) {
            (true, true) if cfg.recursive => diff_dirs(cfg, &x, &y, out, status),
            (true, true) => emit(out, &format!("Common subdirectories: {} and {}\n", x, y)),
            (true, false) | (false, true) if in_a && in_b => {
                emit(out, &format!("File {} is a directory while file {} is a regular file\n", x, y));
                *status = (*status).max(1);
            }
            (ad, bd) if ad || bd => {
                // -N with a directory on one side: walk it against nothing.
                let (dir, other_missing) = if ad { (&x, &y) } else { (&y, &x) };
                let _ = other_missing;
                let mut sub = BTreeSet::new();
                if let Ok(rd) = fs::read_dir(path(dir)) {
                    sub.extend(rd.filter_map(|e| e.ok()).map(|e| unicode::from_os(&e.file_name())));
                }
                for s in sub {
                    let (p1, p2) = (format!("{}/{}", x, s), format!("{}/{}", y, s));
                    diff_files(cfg, &p1, &p2, out, status, true);
                }
            }
            _ => diff_files(cfg, &x, &y, out, status, cfg.recursive),
        }
    }
}

const LONG: &[(&str, &str, bool)] = &[
    ("normal", "--normal", false), ("brief", "q", false), ("report-identical-files", "s", false), ("context", "C", true),
    ("unified", "U", true), ("ed", "e", false), ("rcs", "n", false), ("side-by-side", "y", false), ("width", "W", true),
    ("left-column", "--left-column", false), ("suppress-common-lines", "--suppress-common-lines", false),
    ("show-c-function", "p", false), ("show-function-line", "F", true), ("label", "L", true), ("expand-tabs", "t", false),
    ("initial-tab", "T", false), ("tabsize", "--tabsize", true), ("suppress-blank-empty", "--suppress-blank-empty", false),
    ("paginate", "l", false), ("recursive", "r", false), ("no-dereference", "--no-dereference", false),
    ("new-file", "N", false), ("unidirectional-new-file", "--unidirectional-new-file", false), ("ignore-file-name-case", "--ifnc", false),
    ("no-ignore-file-name-case", "--nifnc", false), ("exclude", "x", true), ("exclude-from", "X", true), ("starting-file", "S", true),
    ("from-file", "--from-file", true), ("to-file", "--to-file", true), ("ignore-case", "i", false), ("ignore-tab-expansion", "E", false),
    ("ignore-trailing-space", "Z", false), ("ignore-space-change", "b", false), ("ignore-all-space", "w", false),
    ("ignore-blank-lines", "B", false), ("ignore-matching-lines", "I", true), ("text", "a", false), ("strip-trailing-cr", "--strip-trailing-cr", false),
    ("minimal", "d", false), ("speed-large-files", "--speed-large-files", false), ("horizon-lines", "--horizon-lines", true),
    ("color", "--color", false), ("palette", "--palette", true), ("help", "--help", false), ("version", "v", false),
    ("line-format", "--line-format", true), ("old-line-format", "--old-line-format", true), ("new-line-format", "--new-line-format", true),
    ("unchanged-line-format", "--unchanged-line-format", true), ("old-group-format", "--old-group-format", true), ("new-group-format", "--new-group-format", true),
    ("changed-group-format", "--changed-group-format", true), ("unchanged-group-format", "--unchanged-group-format", true), ("GTYPE-group-format", "--gtype", true),
];

pub fn run(args: &[String]) -> Res {
    let mut cfg = Cfg {
        style: Style::Normal, context: 3, brief: false, recursive: false, new_file: false, unidirectional_new: false, report_same: false,
        icase: false, ignore_space_change: false, ignore_all_space: false, ignore_blank_lines: false, ignore_trailing_space: false,
        ignore_tab_expansion: false, strip_cr: false, text: false, labels: Vec::new(), width: 130, suppress_common: false, left_column: false,
        show_c_function: false, ignore_matching: Vec::new(), excludes: Vec::new(), color: false, expand_tabs: false, initial_tab: false,
        from_file: None, to_file: None, echo_opts: String::new(), starting: None,
    };
    let mut files: Vec<String> = Vec::new();
    let mut i = 0;
    let mut echo: Vec<String> = Vec::new();
    let mut end_opts = false;
    // Numeric context "-3" style is a (rare) option too.
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if end_opts || !a.starts_with('-') || a == "-" {
            files.push(a.clone());
            continue;
        }
        if a == "--" {
            end_opts = true;
            continue;
        }
        let mut items: Vec<(String, Option<String>)> = Vec::new();
        if let Some(l) = a.strip_prefix("--") {
            let (name, val) = match l.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (l, None),
            };
            let c: Vec<_> = LONG.iter().filter(|x| x.0 == name).collect();
            let c = if c.is_empty() { LONG.iter().filter(|x| x.0.starts_with(name)).collect::<Vec<_>>() } else { c };
            if c.is_empty() || c.iter().map(|x| x.1).collect::<BTreeSet<_>>().len() > 1 {
                return Err(format!("unrecognized option '--{}'\nTry 'diff --help' for more information.", name));
            }
            let (_, short, takes) = *c[0];
            let val = if takes && val.is_none() && short != "--color" {
                i += 1;
                Some(args.get(i - 1).cloned().ok_or_else(|| format!("option '--{}' requires an argument", name))?)
            } else {
                val
            };
            items.push((short.to_string(), val));
        } else {
            let cs: Vec<char> = a[1..].chars().collect();
            let mut k = 0;
            while k < cs.len() {
                let c = cs[k];
                k += 1;
                if "CUWLxXSIFD".contains(c) || (c == 'U') {
                    let v = if k < cs.len() {
                        let v: String = cs[k..].iter().collect();
                        k = cs.len();
                        v
                    } else {
                        i += 1;
                        args.get(i - 1).cloned().ok_or_else(|| format!("option requires an argument -- '{}'", c))?
                    };
                    items.push((c.to_string(), Some(v)));
                } else if c.is_ascii_digit() {
                    let n: String = cs[k - 1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                    k += n.len() - 1;
                    items.push(("C".into(), Some(n)));
                } else if "uceqsfnyprNiEZbwBatTdlv".contains(c) {
                    items.push((c.to_string(), None));
                } else {
                    return Err(format!("invalid option -- '{}'\nTry 'diff --help' for more information.", c));
                }
            }
        }
        echo.push(a.clone());
        for (k, v) in items {
            match k.as_str() {
                "u" => {
                    cfg.style = Style::Unified;
                    cfg.context = 3;
                }
                "U" => {
                    cfg.style = Style::Unified;
                    cfg.context = v.unwrap().parse().map_err(|_| "invalid context length")?;
                }
                "c" => cfg.style = Style::Context,
                "C" if args_digit_only(&v) => {
                    if cfg.style == Style::Normal {
                        cfg.style = Style::Context;
                    }
                    cfg.context = v.unwrap().parse().map_err(|_| "invalid context length")?;
                }
                "C" => {
                    cfg.style = Style::Context;
                    cfg.context = v.unwrap().parse().map_err(|_| "invalid context length")?;
                }
                "e" => cfg.style = Style::Ed,
                "f" => cfg.style = Style::Forward,
                "n" => cfg.style = Style::Rcs,
                "y" => cfg.style = Style::Side,
                "--normal" => cfg.style = Style::Normal,
                "W" => cfg.width = v.unwrap().parse().map_err(|_| "invalid width")?,
                "q" => cfg.brief = true,
                "s" => cfg.report_same = true,
                "r" => cfg.recursive = true,
                "N" => cfg.new_file = true,
                "--unidirectional-new-file" => cfg.unidirectional_new = true,
                "i" => cfg.icase = true,
                "b" => cfg.ignore_space_change = true,
                "w" => cfg.ignore_all_space = true,
                "B" => cfg.ignore_blank_lines = true,
                "Z" => cfg.ignore_trailing_space = true,
                "E" => cfg.ignore_tab_expansion = true,
                "--strip-trailing-cr" => cfg.strip_cr = true,
                "a" => cfg.text = true,
                "t" => cfg.expand_tabs = true,
                "T" => cfg.initial_tab = true,
                "p" => cfg.show_c_function = true,
                "L" => cfg.labels.push(v.unwrap()),
                "x" => cfg.excludes.push(v.unwrap()),
                "X" => {
                    let f = v.unwrap();
                    cfg.excludes.extend(fs::read_to_string(path(&f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?.lines().map(String::from));
                }
                "S" => cfg.starting = v,
                "I" => cfg.ignore_matching.push(Regex::with(&v.unwrap(), Flavor { ere: false, ..Default::default() }).map_err(|e| e.to_string())?),
                "--suppress-common-lines" => cfg.suppress_common = true,
                "--left-column" => cfg.left_column = true,
                "--from-file" => cfg.from_file = v,
                "--to-file" => cfg.to_file = v,
                "--color" => {
                    cfg.color = match v.as_deref() {
                        None | Some("always") => true,
                        Some("auto") => false,
                        _ => false,
                    }
                }
                "v" => {
                    println!("diff (MooRust diffutils) 3.10");
                    return Ok(0);
                }
                "--help" => {
                    println!("Usage: diff [OPTION]... FILES\nCompare FILES line by line.");
                    return Ok(0);
                }
                _ => {}
            }
        }
    }
    let opts: Vec<&String> = echo.iter().collect();
    cfg.echo_opts = opts.iter().map(|o| format!("{} ", o)).collect();
    if let Some(f) = cfg.from_file.clone() {
        files = files.into_iter().flat_map(|x| [f.clone(), x]).collect();
    } else if let Some(t) = cfg.to_file.clone() {
        files = files.into_iter().flat_map(|x| [x, t.clone()]).collect();
    }
    if files.len() != 2 {
        return Err(match files.len() {
            0 => "missing operand after 'diff'\nTry 'diff --help' for more information.".to_string(),
            1 => format!("missing operand after '{}'\nTry 'diff --help' for more information.", files[0]),
            _ => format!("extra operand '{}'\nTry 'diff --help' for more information.", files[2]),
        });
    }
    let mut out = Vec::new();
    let mut status = 0;
    let (pa, pb) = (files[0].clone(), files[1].clone());
    let (da, db) = (path(&pa).is_dir(), path(&pb).is_dir());
    if da && db {
        diff_dirs(&cfg, &pa, &pb, &mut out, &mut status);
    } else if da != db && pa != "-" && pb != "-" {
        // diff DIR FILE compares DIR/FILE with FILE.
        let (d, f) = if da { (&pa, &pb) } else { (&pb, &pa) };
        let base = f.trim_end_matches('/').rsplit('/').next().unwrap_or(f);
        let joined = format!("{}/{}", d.trim_end_matches('/'), base);
        if da {
            diff_files(&cfg, &joined, &pb, &mut out, &mut status, false);
        } else {
            diff_files(&cfg, &pa, &joined, &mut out, &mut status, false);
        }
    } else {
        diff_files(&cfg, &pa, &pb, &mut out, &mut status, false);
    }
    let mut so = io::stdout().lock();
    let _ = so.write_all(&out);
    let _ = so.flush();
    Ok(status)
}

fn args_digit_only(v: &Option<String>) -> bool {
    false && v.is_some()
}
