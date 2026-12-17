use super::*;

// ───────────── field builder (word splitting & globbing support) ─────────────

#[derive(Default, Clone)]
pub(super) struct Field {
    pub(super) text: String,
    pub(super) pat: String,
    pub(super) glob: bool,
}

pub(super) struct FieldBuilder {
    pub(super) fields: Vec<Field>,
    pub(super) cur: Field,
    pub(super) started: bool,
}

impl FieldBuilder {
    pub(super) fn new() -> Self {
        FieldBuilder { fields: Vec::new(), cur: Field::default(), started: false }
    }

    pub(super) fn push(&mut self, s: &str, quoted: bool) {
        self.started = true;
        for ch in s.chars() {
            self.cur.text.push(ch);
            if quoted {
                if matches!(ch, '*' | '?' | '[' | ']' | '\\') {
                    self.cur.pat.push('\\');
                }
                self.cur.pat.push(ch);
            } else {
                if matches!(ch, '*' | '?' | '[') {
                    self.cur.glob = true;
                }
                self.cur.pat.push(ch);
            }
        }
    }

    pub(super) fn end_field(&mut self) {
        if self.started {
            self.fields.push(std::mem::take(&mut self.cur));
        }
        self.cur = Field::default();
        self.started = false;
    }

    pub(super) fn push_value(&mut self, v: &str, quoted: bool, ifs: &str) {
        if quoted {
            self.push(v, true);
            return;
        }
        // unquoted: split on IFS whitespace
        let mut pending = false;
        let mut buf = String::new();
        let mut leading = true;
        for ch in v.chars() {
            if ifs.contains(ch) {
                if !buf.is_empty() {
                    self.push(&buf, false);
                    buf.clear();
                    pending = true;
                } else if leading {
                    // leading separator ends current field
                    self.end_field();
                }
                leading = false;
                if pending {
                    self.end_field();
                    pending = false;
                }
            } else {
                buf.push(ch);
                leading = false;
            }
        }
        if !buf.is_empty() {
            self.push(&buf, false);
        }
        let _ = leading;
    }

    pub(super) fn push_positional(&mut self, args: &[String]) {
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                self.end_field();
            }
            self.push(a, true);
        }
        if args.is_empty() {
            // "$@" with no args expands to nothing
        }
    }

    pub(super) fn into_fields(mut self) -> Vec<Field> {
        if self.started {
            self.fields.push(std::mem::take(&mut self.cur));
        }
        self.fields
    }

    pub(super) fn finish_one(mut self) -> String {
        // join all fields with a space (used for non-splitting contexts)
        let mut parts: Vec<String> = Vec::new();
        for f in self.fields.drain(..) {
            parts.push(f.text);
        }
        parts.push(self.cur.text);
        parts.join(" ")
    }
}

// ───────────── glob / brace ─────────────

pub(super) fn has_meta(s: &str) -> bool {
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' {
            esc = true;
        } else if matches!(ch, '*' | '?' | '[') {
            return true;
        }
    }
    false
}

pub(super) fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            out.push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn glob_expand(pat: &str) -> Vec<String> {
    let absolute = pat.starts_with('/');
    let comps: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    let mut cur: Vec<String> = vec![if absolute { "/".to_string() } else { String::new() }];
    for (ci, comp) in comps.iter().enumerate() {
        let last = ci + 1 == comps.len();
        let mut next = Vec::new();
        for base in &cur {
            if has_meta(comp) {
                let dir = if base.is_empty() { ".".to_string() } else { base.clone() };
                if let Ok(rd) = fs::read_dir(&dir) {
                    let mut names: Vec<String> = rd.flatten().map(|e| unicode::from_os(&e.file_name())).collect();
                    names.sort();
                    for n in names {
                        if n.starts_with('.') && !comp.starts_with('.') {
                            continue;
                        }
                        if glob_match(comp, &n) {
                            let full = if base.is_empty() { n.clone() } else if base.ends_with('/') { format!("{}{}", base, n) } else { format!("{}/{}", base, n) };
                            if last || Path::new(&unicode::to_os(&full)).is_dir() {
                                next.push(full);
                            }
                        }
                    }
                }
            } else {
                let n = unescape(comp);
                let full = if base.is_empty() { n } else if base.ends_with('/') { format!("{}{}", base, n) } else { format!("{}/{}", base, n) };
                if Path::new(&unicode::to_os(&full)).exists() || fs::symlink_metadata(unicode::to_os(&full)).is_ok() {
                    next.push(full);
                }
            }
        }
        cur = next;
        if cur.is_empty() {
            break;
        }
    }
    cur
}

/// The most words one `{a..b}` may make.
pub(super) const BRACE_LIMIT: i128 = 100_000;

pub fn brace_expand(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    // find first top-level '{' with matching '}' containing ',' or '..'
    let mut i = 0;
    while i < c.len() {
        if c[i] == '{' {
            let mut depth = 0;
            let mut j = i;
            let mut commas = Vec::new();
            while j < c.len() {
                match c[j] {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    ',' if depth == 1 => commas.push(j),
                    _ => {}
                }
                j += 1;
            }
            if j < c.len() && depth == 0 {
                let prefix: String = c[..i].iter().collect();
                let suffix: String = c[j + 1..].iter().collect();
                let inner: String = c[i + 1..j].iter().collect();
                let mut variants: Vec<String> = Vec::new();
                if !commas.is_empty() {
                    let mut start = i + 1;
                    for &cm in &commas {
                        variants.push(c[start..cm].iter().collect());
                        start = cm + 1;
                    }
                    variants.push(c[start..j].iter().collect());
                } else if let Some((a, b)) = inner.split_once("..") {
                    if let (Ok(x), Ok(y)) = (a.parse::<i64>(), b.parse::<i64>()) {
                        let width = if a.starts_with('0') && a.len() > 1 { a.len() } else { 0 };
                        // A range of billions is left as written instead of filling the memory.
                        if (i128::from(x) - i128::from(y)).abs() < BRACE_LIMIT {
                            let range: Vec<i64> = if x <= y { (x..=y).collect() } else { (y..=x).rev().collect() };
                            variants = range.iter().map(|n| format!("{:0w$}", n, w = width)).collect();
                        }
                    } else if a.chars().count() == 1 && b.chars().count() == 1 {
                        let (x, y) = (a.chars().next().unwrap() as u32, b.chars().next().unwrap() as u32);
                        let range: Vec<u32> = if x <= y { (x..=y).collect() } else { (y..=x).rev().collect() };
                        variants = range.iter().filter_map(|&n| char::from_u32(n)).map(|ch| ch.to_string()).collect();
                    }
                }
                if variants.len() > 1 {
                    let mut out = Vec::new();
                    for v in variants {
                        out.extend(brace_expand(&format!("{}{}{}", prefix, v, suffix)));
                    }
                    return out;
                }
            }
        }
        i += 1;
    }
    vec![s.to_string()]
}
