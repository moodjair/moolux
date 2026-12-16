//! Tiny backtracking regex engine (BRE/ERE subset) used by grep, sed, find and the shell.

#[derive(Debug, Clone)]
enum Re {
    Empty,
    Lit(char),
    Any,
    Set(Vec<(char, char)>, bool),
    Bol,
    Eol,
    WordB,
    NotWordB,
    WordStart,
    WordEnd,
    TextStart,
    TextEnd,
    Look(Box<Re>, bool, bool),
    Keep,
    Cat(Vec<Re>),
    Alt(Vec<Re>),
    Rep(Box<Re>, usize, usize, bool),
    Group(Box<Re>, usize),
    Backref(usize),
}

pub type Caps = Vec<Option<(usize, usize)>>;

pub struct Regex {
    re: Re,
    pub ngroups: usize,
    icase: bool,
}

/// How a pattern is read: POSIX BRE/ERE, GNU sed (escapes in brackets), or Perl (grep -P).
#[derive(Clone, Copy, Default)]
pub struct Flavor {
    pub ere: bool,
    pub icase: bool,
    pub perl: bool,
    pub sed: bool,
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    ere: bool,
    ngroups: usize,
    perl: bool,
    sed: bool,
    icase_flag: bool,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn at_alt(&self) -> bool {
        if self.ere {
            self.peek() == Some('|')
        } else {
            self.peek() == Some('\\') && self.s.get(self.i + 1) == Some(&'|')
        }
    }

    fn at_close(&self) -> bool {
        if self.ere {
            self.peek() == Some(')')
        } else {
            self.peek() == Some('\\') && self.s.get(self.i + 1) == Some(&')')
        }
    }

    fn parse_alt(&mut self, depth: usize) -> Result<Re, String> {
        let mut alts = vec![self.parse_cat(depth)?];
        while self.at_alt() {
            self.i += if self.ere { 1 } else { 2 };
            alts.push(self.parse_cat(depth)?);
        }
        Ok(if alts.len() == 1 { alts.pop().unwrap() } else { Re::Alt(alts) })
    }

    fn parse_cat(&mut self, depth: usize) -> Result<Re, String> {
        let mut items = Vec::new();
        while self.i < self.s.len() && !self.at_alt() && !(depth > 0 && self.at_close()) {
            let atom = self.parse_atom(items.is_empty())?;
            let atom = self.parse_quant(atom)?;
            items.push(atom);
        }
        Ok(if items.len() == 1 { items.pop().unwrap() } else if items.is_empty() { Re::Empty } else { Re::Cat(items) })
    }

    /// Perl: a `?` after a quantifier makes it lazy (and `+` possessive, treated as greedy).
    fn take_lazy(&mut self) -> bool {
        if self.perl {
            match self.peek() {
                Some('?') => {
                    self.i += 1;
                    return true;
                }
                Some('+') => self.i += 1,
                _ => {}
            }
        }
        false
    }

    fn parse_quant(&mut self, mut atom: Re) -> Result<Re, String> {
        loop {
            let c = match self.peek() {
                Some(c) => c,
                None => break,
            };
            let (min, max, adv) = if c == '*' {
                (0, usize::MAX, 1)
            } else if self.ere && c == '+' {
                (1, usize::MAX, 1)
            } else if self.ere && c == '?' {
                (0, 1, 1)
            } else if !self.ere && c == '\\' && self.s.get(self.i + 1) == Some(&'+') {
                (1, usize::MAX, 2)
            } else if !self.ere && c == '\\' && self.s.get(self.i + 1) == Some(&'?') {
                (0, 1, 2)
            } else if (self.ere && c == '{') || (!self.ere && c == '\\' && self.s.get(self.i + 1) == Some(&'{')) {
                let start = self.i + if self.ere { 1 } else { 2 };
                let mut j = start;
                let mut body = String::new();
                let mut closed = false;
                while j < self.s.len() {
                    if self.ere && self.s[j] == '}' {
                        closed = true;
                        j += 1;
                        break;
                    }
                    if !self.ere && self.s[j] == '\\' && self.s.get(j + 1) == Some(&'}') {
                        closed = true;
                        j += 2;
                        break;
                    }
                    body.push(self.s[j]);
                    j += 1;
                }
                if !closed {
                    if self.ere {
                        break; // treat '{' as literal handled by atom
                    }
                    return Err("unmatched \\{".into());
                }
                let (a, b) = match body.split_once(',') {
                    Some((a, b)) => (a.trim().parse().unwrap_or(0), if b.trim().is_empty() { usize::MAX } else { b.trim().parse().unwrap_or(usize::MAX) }),
                    None => {
                        let n = body.trim().parse().unwrap_or(1);
                        (n, n)
                    }
                };
                self.i = j;
                let greedy = !self.take_lazy();
                atom = Re::Rep(Box::new(atom), a, b, greedy);
                continue;
            } else {
                break;
            };
            self.i += adv;
            let greedy = !self.take_lazy();
            atom = Re::Rep(Box::new(atom), min, max, greedy);
        }
        Ok(atom)
    }

    fn parse_atom(&mut self, first: bool) -> Result<Re, String> {
        let c = self.peek().ok_or("unexpected end")?;
        self.i += 1;
        match c {
            '.' => Ok(Re::Any),
            '^' if self.ere || first => Ok(Re::Bol),
            '$' if self.ere || self.i >= self.s.len() || self.at_alt() || self.at_close() => Ok(Re::Eol),
            '*' if first && !self.perl => Ok(Re::Lit('*')),
            '[' => self.parse_set(),
            '(' if self.ere && self.perl && self.peek() == Some('?') => self.parse_special_group(),
            '(' if self.ere => {
                self.ngroups += 1;
                let idx = self.ngroups;
                let inner = self.parse_alt(1)?;
                if self.peek() != Some(')') {
                    return Err("unmatched (".into());
                }
                self.i += 1;
                Ok(Re::Group(Box::new(inner), idx))
            }
            '\\' => {
                let n = self.peek().ok_or("trailing backslash")?;
                self.i += 1;
                match n {
                    '(' if !self.ere => {
                        self.ngroups += 1;
                        let idx = self.ngroups;
                        let inner = self.parse_alt(1)?;
                        if !self.at_close() {
                            return Err("unmatched \\(".into());
                        }
                        self.i += 2;
                        Ok(Re::Group(Box::new(inner), idx))
                    }
                    'd' => Ok(Re::Set(vec![('0', '9')], false)),
                    'D' => Ok(Re::Set(vec![('0', '9')], true)),
                    'w' => Ok(Re::Set(vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], false)),
                    'W' => Ok(Re::Set(vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], true)),
                    's' => Ok(Re::Set(vec![(' ', ' '), ('\t', '\t'), ('\n', '\n'), ('\r', '\r')], false)),
                    'S' => Ok(Re::Set(vec![(' ', ' '), ('\t', '\t'), ('\n', '\n'), ('\r', '\r')], true)),
                    'b' => Ok(Re::WordB),
                    'B' => Ok(Re::NotWordB),
                    '<' => Ok(Re::WordStart),
                    '>' => Ok(Re::WordEnd),
                    '`' => Ok(Re::TextStart),
                    '\'' => Ok(Re::TextEnd),
                    'A' if self.perl => Ok(Re::TextStart),
                    'z' | 'Z' if self.perl => Ok(Re::TextEnd),
                    'K' if self.perl => Ok(Re::Keep),
                    'r' if self.perl || self.sed => Ok(Re::Lit('\r')),
                    'f' if self.perl || self.sed => Ok(Re::Lit('\x0c')),
                    'v' if self.perl || self.sed => Ok(Re::Lit('\x0b')),
                    'e' if self.perl => Ok(Re::Lit('\x1b')),
                    'a' if self.perl => Ok(Re::Lit('\x07')),
                    'h' if self.perl => Ok(Re::Set(vec![(' ', ' '), ('\t', '\t')], false)),
                    'x' if self.perl || self.sed => {
                        let mut v = 0u32;
                        let braced = self.peek() == Some('{');
                        if braced {
                            self.i += 1;
                        }
                        let mut n = 0;
                        while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                            if !braced && n == 2 {
                                break;
                            }
                            v = v * 16 + d;
                            self.i += 1;
                            n += 1;
                        }
                        if braced && self.peek() == Some('}') {
                            self.i += 1;
                        }
                        Ok(Re::Lit(char::from_u32(v).unwrap_or('\0')))
                    }
                    'n' => Ok(Re::Lit('\n')),
                    't' => Ok(Re::Lit('\t')),
                    '1'..='9' => Ok(Re::Backref(n as usize - '0' as usize)),
                    other => Ok(Re::Lit(other)),
                }
            }
            other => Ok(Re::Lit(other)),
        }
    }

    /// Perl `(?...)` groups: non-capturing, lookaround, inline flags, named captures.
    fn parse_special_group(&mut self) -> Result<Re, String> {
        self.i += 1; // the '?'
        let c = self.peek().ok_or("unmatched (")?;
        let close = |p: &mut Self| -> Result<(), String> {
            if p.peek() != Some(')') {
                return Err("unmatched (".into());
            }
            p.i += 1;
            Ok(())
        };
        match c {
            ':' => {
                self.i += 1;
                let inner = self.parse_alt(1)?;
                close(self)?;
                Ok(inner)
            }
            '=' | '!' => {
                self.i += 1;
                let inner = self.parse_alt(1)?;
                close(self)?;
                Ok(Re::Look(Box::new(inner), c == '!', true))
            }
            '<' if matches!(self.s.get(self.i + 1), Some('=') | Some('!')) => {
                let neg = self.s[self.i + 1] == '!';
                self.i += 2;
                let inner = self.parse_alt(1)?;
                close(self)?;
                Ok(Re::Look(Box::new(inner), neg, false))
            }
            '<' | 'P' | '\'' => {
                // Named group: (?<name>...), (?P<name>...), (?'name'...)
                while let Some(ch) = self.peek() {
                    self.i += 1;
                    if ch == '>' || (c == '\'' && ch == '\'' && self.i > 2) {
                        break;
                    }
                }
                self.ngroups += 1;
                let idx = self.ngroups;
                let inner = self.parse_alt(1)?;
                close(self)?;
                Ok(Re::Group(Box::new(inner), idx))
            }
            _ => {
                // Inline flags such as (?i) or (?i:...).
                let mut on = true;
                while let Some(ch) = self.peek() {
                    self.i += 1;
                    match ch {
                        'i' => self.icase_flag = on,
                        '-' => on = false,
                        ')' => return Ok(Re::Empty),
                        ':' => {
                            let inner = self.parse_alt(1)?;
                            close(self)?;
                            return Ok(inner);
                        }
                        _ => {}
                    }
                }
                Err("unmatched (".into())
            }
        }
    }

    fn parse_set(&mut self) -> Result<Re, String> {
        let mut neg = false;
        if self.peek() == Some('^') {
            neg = true;
            self.i += 1;
        }
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or("unmatched [")?;
            self.i += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            if c == '[' && self.peek() == Some(':') {
                let rest: String = self.s[self.i + 1..].iter().collect();
                if let Some(end) = rest.find(":]") {
                    let name = &rest[..end];
                    match name {
                        "alpha" => ranges.extend([('a', 'z'), ('A', 'Z')]),
                        "digit" => ranges.push(('0', '9')),
                        "alnum" => ranges.extend([('a', 'z'), ('A', 'Z'), ('0', '9')]),
                        "upper" => ranges.push(('A', 'Z')),
                        "lower" => ranges.push(('a', 'z')),
                        "space" => ranges.extend([(' ', ' '), ('\t', '\r')]),
                        "blank" => ranges.extend([(' ', ' '), ('\t', '\t')]),
                        "cntrl" => ranges.extend([('\0', '\x1f'), ('\x7f', '\x7f')]),
                        "graph" => ranges.push(('!', '~')),
                        "print" => ranges.push((' ', '~')),
                        "word" => ranges.extend([('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')]),
                        "punct" => ranges.extend([('!', '/'), (':', '@'), ('[', '`'), ('{', '~')]),
                        "xdigit" => ranges.extend([('0', '9'), ('a', 'f'), ('A', 'F')]),
                        _ => {}
                    }
                    self.i += 1 + end + 2;
                    continue;
                }
            }
            if c == '\\' && (self.perl || self.sed) {
                let n = self.peek().ok_or("unmatched [")?;
                let class: Option<&[(char, char)]> = match n {
                    'd' if self.perl => Some(&[('0', '9')]),
                    'w' if self.perl => Some(&[('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')]),
                    's' if self.perl => Some(&[(' ', ' '), ('\t', '\r')]),
                    _ => None,
                };
                if let Some(cl) = class {
                    self.i += 1;
                    ranges.extend_from_slice(cl);
                    continue;
                }
            }
            let lo = if c == '\\' && (self.ere || self.sed || self.perl) {
                let n = self.peek().ok_or("unmatched [")?;
                if self.sed && !self.perl && !matches!(n, 'n' | 't' | 'r' | 'f' | 'v' | ']' | '\\') {
                    c
                } else {
                    self.i += 1;
                    match n {
                        'n' if self.perl || self.sed => '\n',
                        't' if self.perl || self.sed => '\t',
                        'r' if self.perl || self.sed => '\r',
                        'f' if self.perl || self.sed => '\x0c',
                        'v' if self.perl || self.sed => '\x0b',
                        other => other,
                    }
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.s.get(self.i + 1).map(|&x| x != ']').unwrap_or(false) {
                self.i += 1;
                let hi = self.peek().unwrap();
                self.i += 1;
                ranges.push((lo, hi));
            } else {
                ranges.push((lo, lo));
            }
        }
        Ok(Re::Set(ranges, neg))
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Regex {
    pub fn new(pat: &str, ere: bool, icase: bool) -> Result<Regex, String> {
        Regex::with(pat, Flavor { ere, icase, ..Flavor::default() })
    }

    pub fn with(pat: &str, f: Flavor) -> Result<Regex, String> {
        let chars: Vec<char> = pat.chars().collect();
        let mut p = Parser { s: &chars, i: 0, ere: f.ere || f.perl, ngroups: 0, perl: f.perl, sed: f.sed, icase_flag: false };
        let re = p.parse_alt(0)?;
        if p.i < chars.len() {
            return Err("unmatched )".into());
        }
        Ok(Regex { re, ngroups: p.ngroups, icase: f.icase || p.icase_flag })
    }

    fn eq(&self, a: char, b: char) -> bool {
        if self.icase {
            a.to_lowercase().eq(b.to_lowercase())
        } else {
            a == b
        }
    }

    fn m(&self, node: &Re, t: &[char], pos: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
        match node {
            Re::Empty => k(pos, caps),
            Re::Lit(c) => pos < t.len() && self.eq(t[pos], *c) && k(pos + 1, caps),
            Re::Any => pos < t.len() && k(pos + 1, caps),
            Re::Set(r, neg) => {
                if pos >= t.len() {
                    return false;
                }
                let ch = t[pos];
                let mut hit = r.iter().any(|&(lo, hi)| ch >= lo && ch <= hi);
                if !hit && self.icase {
                    let lc = ch.to_ascii_lowercase();
                    let uc = ch.to_ascii_uppercase();
                    hit = r.iter().any(|&(lo, hi)| (lc >= lo && lc <= hi) || (uc >= lo && uc <= hi));
                }
                hit != *neg && k(pos + 1, caps)
            }
            Re::Bol => pos == 0 && k(pos, caps),
            Re::Eol => pos == t.len() && k(pos, caps),
            Re::WordB => {
                let before = pos > 0 && is_word(t[pos - 1]);
                let after = pos < t.len() && is_word(t[pos]);
                before != after && k(pos, caps)
            }
            Re::NotWordB => {
                let before = pos > 0 && is_word(t[pos - 1]);
                let after = pos < t.len() && is_word(t[pos]);
                before == after && k(pos, caps)
            }
            Re::WordStart => {
                let before = pos > 0 && is_word(t[pos - 1]);
                let after = pos < t.len() && is_word(t[pos]);
                !before && after && k(pos, caps)
            }
            Re::WordEnd => {
                let before = pos > 0 && is_word(t[pos - 1]);
                let after = pos < t.len() && is_word(t[pos]);
                before && !after && k(pos, caps)
            }
            Re::TextStart => pos == 0 && k(pos, caps),
            Re::TextEnd => pos == t.len() && k(pos, caps),
            Re::Keep => {
                let old = caps[0];
                caps[0] = Some((pos, pos));
                if k(pos, caps) {
                    true
                } else {
                    caps[0] = old;
                    false
                }
            }
            Re::Look(inner, neg, ahead) => {
                let mut scratch = caps.clone();
                let found = if *ahead {
                    self.m(inner, t, pos, &mut scratch, &mut |_, _| true)
                } else {
                    (0..=pos).rev().any(|s| self.m(inner, t, s, &mut scratch, &mut |e, _| e == pos))
                };
                found != *neg && k(pos, caps)
            }
            Re::Cat(items) => self.cat(items, t, pos, caps, k),
            Re::Alt(alts) => {
                for a in alts {
                    if self.m(a, t, pos, caps, k) {
                        return true;
                    }
                }
                false
            }
            Re::Group(inner, idx) => {
                let idx = *idx;
                let old = caps[idx];
                let r = self.m(inner, t, pos, caps, &mut |e, c: &mut Caps| {
                    let prev = c[idx];
                    c[idx] = Some((pos, e));
                    if k(e, c) {
                        true
                    } else {
                        c[idx] = prev;
                        false
                    }
                });
                if !r {
                    caps[idx] = old;
                }
                r
            }
            Re::Backref(n) => {
                if let Some(Some((s, e))) = caps.get(*n).copied() {
                    let len = e - s;
                    if pos + len <= t.len() && (0..len).all(|i| self.eq(t[s + i], t[pos + i])) {
                        return k(pos + len, caps);
                    }
                }
                false
            }
            Re::Rep(inner, min, max, greedy) => self.rep(inner, *min, *max, *greedy, 0, t, pos, caps, k),
        }
    }

    fn cat(&self, items: &[Re], t: &[char], pos: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
        match items.split_first() {
            None => k(pos, caps),
            Some((first, rest)) => self.m(first, t, pos, caps, &mut |p, c: &mut Caps| self.cat(rest, t, p, c, k)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rep(&self, inner: &Re, min: usize, max: usize, greedy: bool, count: usize, t: &[char], pos: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
        if !greedy && count >= min && k(pos, caps) {
            return true;
        }
        if count < max {
            let matched = self.m(inner, t, pos, caps, &mut |p, c: &mut Caps| {
                if p == pos && count >= min {
                    return false; // empty iteration guard
                }
                self.rep(inner, min, max, greedy, count + 1, t, p, c, k)
            });
            if matched {
                return true;
            }
        }
        greedy && count >= min && k(pos, caps)
    }

    /// Find leftmost match at or after `start`. Returns capture vector (index 0 = whole match).
    pub fn find_at(&self, t: &[char], start: usize) -> Option<Caps> {
        for s in start..=t.len() {
            let mut caps: Caps = vec![None; self.ngroups + 1];
            let mut end = None;
            if self.m(&self.re, t, s, &mut caps, &mut |e, _c: &mut Caps| {
                end = Some(e);
                true
            }) {
                let begin = caps[0].map(|c| c.0).unwrap_or(s);
                caps[0] = Some((begin, end.unwrap()));
                return Some(caps);
            }
        }
        None
    }

    pub fn is_match(&self, s: &str) -> bool {
        let t: Vec<char> = s.chars().collect();
        self.find_at(&t, 0).is_some()
    }
}

/// Shell-style glob matching (`*`, `?`, `[...]`).
pub fn glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    fn go(p: &[char], t: &[char]) -> bool {
        match p.first() {
            None => t.is_empty(),
            Some('*') => (0..=t.len()).any(|i| go(&p[1..], &t[i..])),
            Some('?') => !t.is_empty() && go(&p[1..], &t[1..]),
            Some('[') => {
                if t.is_empty() {
                    return false;
                }
                let mut i = 1;
                let mut neg = false;
                if i < p.len() && (p[i] == '!' || p[i] == '^') {
                    neg = true;
                    i += 1;
                }
                let mut hit = false;
                let mut first = true;
                while i < p.len() && (p[i] != ']' || first) {
                    first = false;
                    if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
                        if t[0] >= p[i] && t[0] <= p[i + 2] {
                            hit = true;
                        }
                        i += 3;
                    } else {
                        if t[0] == p[i] {
                            hit = true;
                        }
                        i += 1;
                    }
                }
                if i >= p.len() {
                    return t[0] == '[' && go(&p[1..], &t[1..]);
                }
                hit != neg && go(&p[i + 1..], &t[1..])
            }
            Some('\\') if p.len() > 1 => !t.is_empty() && t[0] == p[1] && go(&p[2..], &t[1..]),
            Some(c) => !t.is_empty() && t[0] == *c && go(&p[1..], &t[1..]),
        }
    }
    go(&p, &t)
}
