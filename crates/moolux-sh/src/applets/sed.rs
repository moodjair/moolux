//! sed: the GNU stream editor (addresses and ranges, all commands, hold space, branching,
//! -i/-n/-E/-s/-z/-f, `s` flags and case conversion).

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::process::{Command, Stdio};

use super::{emsg, path};
use crate::regex::{Flavor, Regex};
use crate::unicode;

type Res = Result<i32, String>;

#[derive(Clone)]
enum Addr {
    Line(usize),
    Last,
    Re(Option<usize>),
    Step(usize, usize),
    Zero,
}

#[derive(Clone)]
enum End {
    None,
    Addr(Addr),
    Plus(usize),
    Multiple(usize),
}

struct Subst {
    re: Option<usize>,
    repl: Vec<Piece>,
    global: bool,
    print: usize,
    nth: usize,
    eval: bool,
    wfile: Option<String>,
}

#[derive(Clone)]
enum Piece {
    Lit(String),
    Group(usize),
    Case(char),
}

enum Cmd {
    Block(usize),
    EndBlock,
    Eq,
    Append(String),
    Insert(String),
    Change(String),
    Branch(String),
    BranchIf(String),
    BranchIfNot(String),
    Label,
    Delete,
    DeleteFirst,
    Exec(String),
    FileName,
    Get,
    GetAppend,
    Hold,
    HoldAppend,
    List(Option<usize>),
    Next,
    NextAppend,
    Print,
    PrintFirst,
    Quit(i32),
    QuitSilent(i32),
    ReadFile(String),
    ReadLine(String),
    Subst(Box<Subst>),
    Translate(HashMap<char, char>),
    Write(String),
    WriteFirst(String),
    Exchange,
    Zap,
    Nop,
}

struct Rule {
    start: Option<Addr>,
    end: End,
    negate: bool,
    cmd: Cmd,
    label: String,
    active: bool,
    range_end_line: usize,
}

struct Script {
    rules: Vec<Rule>,
    regexes: Vec<Regex>,
}

fn err(pos: usize, msg: &str) -> String {
    format!("-e expression #1, char {}: {}", pos, msg)
}

struct P<'a> {
    s: &'a [char],
    i: usize,
    ere: bool,
    posix: bool,
    regexes: &'a mut Vec<Regex>,
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn skip_blanks(&mut self) {
        while matches!(self.peek(), Some(' ') | Some('\t')) {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Option<usize> {
        let st = self.i;
        let mut n = 0usize;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            n = n.saturating_mul(10).saturating_add(d as usize);
            self.i += 1;
        }
        (self.i > st).then_some(n)
    }

    /// Text up to the unescaped delimiter; `\delim` becomes `delim`, other escapes stay.
    fn delimited(&mut self, delim: char, what: &str, is_regex: bool) -> Result<String, String> {
        let mut out = String::new();
        let mut in_set = false;
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == '\\' {
                let n = self.peek().ok_or_else(|| err(self.i, what))?;
                self.i += 1;
                if n == delim && !(is_regex && delim == '\n') {
                    // `s|a\|b|X|` : the escaped delimiter is a literal delimiter character.
                    if is_regex && "|+?(){}".contains(delim) && !self.ere {
                        out.push(delim);
                    } else {
                        out.push(n);
                    }
                } else if n == '\n' && !is_regex {
                    out.push('\n');
                } else {
                    out.push('\\');
                    out.push(n);
                }
            } else if is_regex && c == '[' && !in_set {
                in_set = true;
                out.push(c);
                // A leading ] or ^] belong to the set.
                if self.peek() == Some('^') {
                    out.push('^');
                    self.i += 1;
                }
                if self.peek() == Some(']') {
                    out.push(']');
                    self.i += 1;
                }
            } else if is_regex && c == '[' && in_set && self.peek() == Some(':') {
                out.push(c);
            } else if is_regex && c == ']' && in_set {
                in_set = false;
                out.push(c);
            } else if c == delim && !in_set {
                return Ok(out);
            } else if c == '\n' && is_regex && false {
                return Err(err(self.i, what));
            } else {
                out.push(c);
            }
        }
        Err(err(self.i, what))
    }

    fn compile(&mut self, pat: &str, icase: bool) -> Result<Option<usize>, String> {
        if pat.is_empty() {
            return Ok(None);
        }
        let re = Regex::with(pat, Flavor { ere: self.ere, icase, sed: true, perl: false }).map_err(|e| err(self.i, &e))?;
        self.regexes.push(re);
        Ok(Some(self.regexes.len() - 1))
    }

    fn address(&mut self) -> Result<Option<Addr>, String> {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let n = self.number().unwrap();
                if self.peek() == Some('~') {
                    self.i += 1;
                    let step = self.number().unwrap_or(0);
                    return Ok(Some(Addr::Step(n, step)));
                }
                Ok(Some(if n == 0 { Addr::Zero } else { Addr::Line(n) }))
            }
            Some('$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some(c @ ('/' | '\\')) => {
                self.i += 1;
                let delim = if c == '\\' {
                    let d = self.peek().ok_or_else(|| err(self.i, "unexpected `,'"))?;
                    self.i += 1;
                    d
                } else {
                    '/'
                };
                let pat = self.delimited(delim, "unterminated address regex", true)?;
                let mut icase = false;
                loop {
                    match self.peek() {
                        Some('I') => icase = true,
                        Some('M') => {}
                        _ => break,
                    }
                    self.i += 1;
                }
                Ok(Some(Addr::Re(self.compile(&pat, icase)?)))
            }
            _ => Ok(None),
        }
    }

    fn label(&mut self, branch: bool) -> String {
        self.skip_blanks();
        let st = self.i;
        while let Some(c) = self.peek() {
            if c == '\n' || c == ';' || (branch && (c == '}' || c == ' ')) {
                break;
            }
            self.i += 1;
        }
        self.s[st..self.i].iter().collect::<String>().trim_end().to_string()
    }

    fn filename(&mut self) -> String {
        self.skip_blanks();
        let st = self.i;
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.i += 1;
        }
        self.s[st..self.i].iter().collect()
    }

    /// The text of a, i and c: one-liner or after a backslash, with continuation lines.
    fn text(&mut self) -> Result<String, String> {
        self.skip_blanks();
        if self.peek() == Some('\\') {
            self.i += 1;
            self.skip_blanks();
            if self.peek() == Some('\n') {
                self.i += 1;
            }
        } else if self.peek().is_none() || self.peek() == Some('\n') {
            return Err(err(self.i, "expected \\ after `a', `c' or `i'"));
        }
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == '\\' {
                match self.peek() {
                    Some('\n') => {
                        out.push('\n');
                        self.i += 1;
                    }
                    Some('t') => {
                        out.push('\t');
                        self.i += 1;
                    }
                    Some(o) => {
                        out.push(o);
                        self.i += 1;
                    }
                    None => {}
                }
            } else if c == '\n' {
                break;
            } else {
                out.push(c);
            }
        }
        Ok(out)
    }
}

fn parse_replacement(r: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut it = r.chars().peekable();
    let flush = |lit: &mut String, out: &mut Vec<Piece>| {
        if !lit.is_empty() {
            out.push(Piece::Lit(std::mem::take(lit)));
        }
    };
    while let Some(c) = it.next() {
        match c {
            '&' => {
                flush(&mut lit, &mut out);
                out.push(Piece::Group(0));
            }
            '\\' => match it.next() {
                Some(d) if d.is_ascii_digit() => {
                    flush(&mut lit, &mut out);
                    out.push(Piece::Group(d as usize - '0' as usize));
                }
                Some('n') => lit.push('\n'),
                Some('t') => lit.push('\t'),
                Some('r') => lit.push('\r'),
                Some('f') => lit.push('\x0c'),
                Some('v') => lit.push('\x0b'),
                Some('a') => lit.push('\x07'),
                Some(k @ ('L' | 'U' | 'l' | 'u' | 'E')) => {
                    flush(&mut lit, &mut out);
                    out.push(Piece::Case(k));
                }
                Some('x') => {
                    let mut v = 0;
                    let mut n = 0;
                    while n < 2 {
                        match it.peek().and_then(|c| c.to_digit(16)) {
                            Some(d) => {
                                v = v * 16 + d;
                                it.next();
                                n += 1;
                            }
                            None => break,
                        }
                    }
                    lit.push(char::from_u32(v).unwrap_or('\0'));
                }
                Some(o) => lit.push(o),
                None => lit.push('\\'),
            },
            o => lit.push(o),
        }
    }
    flush(&mut lit, &mut out);
    out
}

fn parse(script: &str, ere: bool, posix: bool, regexes: &mut Vec<Regex>) -> Result<Vec<Rule>, String> {
    let chars: Vec<char> = script.chars().collect();
    let mut p = P { s: &chars, i: 0, ere, posix, regexes };
    let _ = p.posix;
    let mut rules: Vec<Rule> = Vec::new();
    let mut blocks: Vec<usize> = Vec::new();
    // `#n` on the first line acts like -n (handled by the caller).
    loop {
        while matches!(p.peek(), Some(' ') | Some('\t') | Some('\n') | Some(';')) {
            p.i += 1;
        }
        if p.peek().is_none() {
            break;
        }
        if p.peek() == Some('#') {
            while let Some(c) = p.peek() {
                if c == '\n' {
                    break;
                }
                p.i += 1;
            }
            continue;
        }
        let start = p.address()?;
        let mut end = End::None;
        if start.is_some() {
            p.skip_blanks();
            if p.peek() == Some(',') {
                p.i += 1;
                p.skip_blanks();
                end = match p.peek() {
                    Some('+') => {
                        p.i += 1;
                        End::Plus(p.number().ok_or_else(|| err(p.i, "expected number"))?)
                    }
                    Some('~') => {
                        p.i += 1;
                        End::Multiple(p.number().ok_or_else(|| err(p.i, "expected number"))?)
                    }
                    _ => End::Addr(p.address()?.ok_or_else(|| err(p.i, "unexpected `,'"))?),
                };
            }
        }
        p.skip_blanks();
        let mut negate = false;
        while p.peek() == Some('!') {
            negate = true;
            p.i += 1;
            p.skip_blanks();
        }
        let Some(c) = p.peek() else { return Err(err(p.i, "missing command")) };
        p.i += 1;
        let mut label = String::new();
        let cmd = match c {
            '{' => {
                blocks.push(rules.len());
                Cmd::Block(0)
            }
            '}' => {
                let Some(open) = blocks.pop() else { return Err(err(p.i, "unexpected `}'")) };
                let here = rules.len();
                rules[open].cmd = Cmd::Block(here);
                Cmd::EndBlock
            }
            '=' => Cmd::Eq,
            'a' => Cmd::Append(p.text()?),
            'i' => Cmd::Insert(p.text()?),
            'c' => Cmd::Change(p.text()?),
            ':' => {
                if start.is_some() {
                    return Err(err(p.i, ": doesn't want any addresses"));
                }
                label = p.label(false);
                if label.is_empty() {
                    return Err(err(p.i, "\":\" lacks a label"));
                }
                Cmd::Label
            }
            'b' => Cmd::Branch(p.label(true)),
            't' => Cmd::BranchIf(p.label(true)),
            'T' => Cmd::BranchIfNot(p.label(true)),
            'd' => Cmd::Delete,
            'D' => Cmd::DeleteFirst,
            'e' => {
                p.skip_blanks();
                let st = p.i;
                while p.peek().map(|c| c != '\n').unwrap_or(false) {
                    p.i += 1;
                }
                Cmd::Exec(p.s[st..p.i].iter().collect())
            }
            'F' => Cmd::FileName,
            'g' => Cmd::Get,
            'G' => Cmd::GetAppend,
            'h' => Cmd::Hold,
            'H' => Cmd::HoldAppend,
            'l' => {
                p.skip_blanks();
                Cmd::List(p.number())
            }
            'n' => Cmd::Next,
            'N' => Cmd::NextAppend,
            'p' => Cmd::Print,
            'P' => Cmd::PrintFirst,
            'q' | 'Q' => {
                p.skip_blanks();
                let code = p.number().unwrap_or(0) as i32;
                if c == 'q' { Cmd::Quit(code) } else { Cmd::QuitSilent(code) }
            }
            'r' => Cmd::ReadFile(p.filename()),
            'R' => Cmd::ReadLine(p.filename()),
            'w' => Cmd::Write(p.filename()),
            'W' => Cmd::WriteFirst(p.filename()),
            'x' => Cmd::Exchange,
            'z' => Cmd::Zap,
            'v' => {
                p.label(true);
                Cmd::Nop
            }
            's' => {
                let delim = p.peek().ok_or_else(|| err(p.i, "unterminated `s' command"))?;
                if delim == '\n' || delim == '\\' {
                    return Err(err(p.i, "unterminated `s' command"));
                }
                p.i += 1;
                let pat = p.delimited(delim, "unterminated `s' command", true)?;
                let repl = p.delimited(delim, "unterminated `s' command", false)?;
                let mut sub = Subst { re: None, repl: parse_replacement(&repl), global: false, print: 0, nth: 0, eval: false, wfile: None };
                let mut icase = false;
                loop {
                    match p.peek() {
                        Some('g') => sub.global = true,
                        Some('p') => sub.print += 1,
                        Some('i') | Some('I') => icase = true,
                        Some('m') | Some('M') => {}
                        Some('e') => sub.eval = true,
                        Some(d) if d.is_ascii_digit() => {
                            let n = p.number().unwrap();
                            if n == 0 {
                                return Err(err(p.i, "number option to `s' command may not be zero"));
                            }
                            sub.nth = n;
                            continue;
                        }
                        Some('w') => {
                            p.i += 1;
                            sub.wfile = Some(p.filename());
                            break;
                        }
                        _ => break,
                    }
                    p.i += 1;
                }
                sub.re = p.compile(&pat, icase)?;
                Cmd::Subst(Box::new(sub))
            }
            'y' => {
                let delim = p.peek().ok_or_else(|| err(p.i, "unterminated `y' command"))?;
                p.i += 1;
                let a = p.delimited(delim, "unterminated `y' command", false)?;
                let b = p.delimited(delim, "unterminated `y' command", false)?;
                let unesc = |s: &str| -> Vec<char> {
                    let mut v = Vec::new();
                    let mut it = s.chars();
                    while let Some(c) = it.next() {
                        if c == '\\' {
                            match it.next() {
                                Some('n') => v.push('\n'),
                                Some('t') => v.push('\t'),
                                Some('\\') => v.push('\\'),
                                Some(o) => {
                                    v.push('\\');
                                    v.push(o)
                                }
                                None => v.push('\\'),
                            }
                        } else {
                            v.push(c)
                        }
                    }
                    v
                };
                let (a, b) = (unesc(&a), unesc(&b));
                if a.len() != b.len() {
                    return Err(err(p.i, "strings for `y' command are different lengths"));
                }
                Cmd::Translate(a.into_iter().zip(b).collect())
            }
            other => return Err(err(p.i, &format!("unknown command: `{}'", other))),
        };
        // After a command only blanks, `;`, `}` or newline may follow.
        if !matches!(cmd, Cmd::Block(_) | Cmd::EndBlock | Cmd::Append(_) | Cmd::Insert(_) | Cmd::Change(_) | Cmd::Label | Cmd::Branch(_) | Cmd::BranchIf(_) | Cmd::BranchIfNot(_) | Cmd::ReadFile(_) | Cmd::ReadLine(_) | Cmd::Write(_) | Cmd::WriteFirst(_) | Cmd::Exec(_)) {
            p.skip_blanks();
            match p.peek() {
                None | Some('\n') | Some(';') | Some('}') | Some('#') => {}
                Some(_) => return Err(err(p.i + 1, "extra characters after command")),
            }
        }
        rules.push(Rule { start, end, negate, cmd, label, active: false, range_end_line: 0 });
    }
    if !blocks.is_empty() {
        return Err(err(0, "unmatched `{'"));
    }
    Ok(rules)
}

// ───────────────────────────── execution ─────────────────────────────

struct Input {
    files: Vec<String>,
    next_file: usize,
    cur: Option<Box<dyn BufRead>>,
    cur_name: String,
    peeked: Option<(Vec<u8>, bool)>,
    sep: u8,
    rc: i32,
}

impl Input {
    fn open_next(&mut self) -> bool {
        while self.next_file < self.files.len() {
            let f = self.files[self.next_file].clone();
            self.next_file += 1;
            let r: io::Result<Box<dyn BufRead>> = if f == "-" { Ok(Box::new(io::BufReader::new(io::stdin()))) } else { fs::File::open(path(&f)).map(|x| Box::new(io::BufReader::new(x)) as Box<dyn BufRead>) };
            match r {
                Ok(r) => {
                    if f != "-" && fs::metadata(path(&f)).map(|m| m.is_dir()).unwrap_or(false) {
                        eprintln!("sed: couldn't edit {}: not a regular file", f);
                        self.rc = 2;
                        continue;
                    }
                    self.cur = Some(r);
                    self.cur_name = f;
                    return true;
                }
                Err(e) => {
                    eprintln!("sed: can't read {}: {}", f, emsg(&e));
                    self.rc = 2;
                }
            }
        }
        false
    }

    /// The next line (without separator) and whether it ended with one.
    fn raw(&mut self) -> Option<(Vec<u8>, bool)> {
        loop {
            if self.cur.is_none() && !self.open_next() {
                return None;
            }
            let mut buf = Vec::new();
            let n = self.cur.as_mut().unwrap().read_until(self.sep, &mut buf).unwrap_or(0);
            if n == 0 {
                self.cur = None;
                continue;
            }
            let had = buf.last() == Some(&self.sep);
            if had {
                buf.pop();
            }
            return Some((buf, had));
        }
    }

    fn read(&mut self) -> Option<(String, bool)> {
        let r = match self.peeked.take() {
            Some(p) => Some(p),
            None => self.raw(),
        };
        r.map(|(b, nl)| (unicode::from_bytes(&b), nl))
    }

    fn is_last(&mut self) -> bool {
        if self.peeked.is_none() {
            self.peeked = self.raw();
        }
        self.peeked.is_none()
    }
}

struct Machine<'a> {
    sc: &'a mut Script,
    quiet: bool,
    sep: u8,
    last_re: Option<usize>,
    hold: String,
    out: Box<dyn Write + 'a>,
    wfiles: HashMap<String, Box<dyn Write>>,
    rfiles: HashMap<String, Box<dyn BufRead>>,
    append: Vec<Append>,
    line_wrap: usize,
    separate: bool,
    sandbox: bool,
}

enum Append {
    Text(String),
    File(String),
    Line(String),
}

fn case_convert(out: &mut String, text: &str, mode: &mut (char, char)) {
    // mode.0: persistent (L/U/E as ' '), mode.1: one-shot (l/u or ' ')
    for ch in text.chars() {
        let mut piece: String = match (mode.1, mode.0) {
            ('u', _) => ch.to_uppercase().collect(),
            ('l', _) => ch.to_lowercase().collect(),
            (_, 'U') => ch.to_uppercase().collect(),
            (_, 'L') => ch.to_lowercase().collect(),
            _ => ch.to_string(),
        };
        mode.1 = ' ';
        out.push_str(&std::mem::take(&mut piece));
    }
}

impl<'a> Machine<'a> {
    fn regex(&mut self, idx: Option<usize>) -> Result<usize, String> {
        match idx {
            Some(i) => {
                self.last_re = Some(i);
                Ok(i)
            }
            None => self.last_re.ok_or_else(|| "no previous regular expression".to_string()),
        }
    }

    fn matches(&mut self, a: &Addr, line_no: usize, last: bool, ps: &str) -> Result<bool, String> {
        Ok(match a {
            Addr::Line(n) => *n == line_no,
            Addr::Last => last,
            Addr::Zero => false,
            Addr::Step(first, step) => {
                if *step == 0 {
                    line_no == *first
                } else {
                    line_no >= *first && (line_no - first) % step == 0
                }
            }
            Addr::Re(idx) => {
                let i = self.regex(*idx)?;
                let t: Vec<char> = ps.chars().collect();
                self.sc.regexes[i].find_at(&t, 0).is_some()
            }
        })
    }

    fn selected(&mut self, r: usize, line_no: usize, last: bool, ps: &str) -> Result<bool, String> {
        let (start, end) = (self.sc.rules[r].start.clone(), self.sc.rules[r].end.clone());
        let Some(start) = start else { return Ok(true) };
        if matches!(end, End::None) {
            return self.matches(&start, line_no, last, ps);
        }
        if self.sc.rules[r].active {
            let done = match &end {
                End::Addr(Addr::Line(n)) => line_no >= *n,
                End::Addr(a) => self.matches(&a.clone(), line_no, last, ps)?,
                End::Plus(_) | End::Multiple(_) => line_no >= self.sc.rules[r].range_end_line,
                End::None => true,
            };
            if done {
                self.sc.rules[r].active = false;
            }
            return Ok(true);
        }
        // 0,/re/ : the end regex may match on line 1 itself.
        let zero = matches!(start, Addr::Zero);
        if zero && line_no == 1 {
            if let End::Addr(a) = &end {
                self.sc.rules[r].active = !self.matches(&a.clone(), line_no, last, ps)?;
                return Ok(true);
            }
        }
        if zero {
            return Ok(false);
        }
        if self.matches(&start, line_no, last, ps)? {
            match &end {
                End::Addr(Addr::Line(n)) => self.sc.rules[r].active = *n > line_no,
                End::Addr(_) => self.sc.rules[r].active = true,
                End::Plus(n) => {
                    self.sc.rules[r].range_end_line = line_no + n;
                    self.sc.rules[r].active = *n > 0;
                }
                End::Multiple(m) => {
                    let target = if *m == 0 { line_no } else { line_no.div_ceil(*m) * m };
                    self.sc.rules[r].range_end_line = target;
                    self.sc.rules[r].active = target > line_no;
                }
                End::None => {}
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn emit(&mut self, text: &str, newline: bool) {
        let _ = self.out.write_all(&unicode::to_bytes(text));
        if newline {
            let _ = self.out.write_all(&[self.sep]);
        }
    }

    fn wfile(&mut self, name: &str) -> &mut Box<dyn Write> {
        if !self.wfiles.contains_key(name) {
            let w: Box<dyn Write> = match name {
                "/dev/stdout" => Box::new(io::stdout()),
                "/dev/stderr" => Box::new(io::stderr()),
                _ => match fs::File::create(path(name)) {
                    Ok(f) => Box::new(f),
                    Err(e) => {
                        eprintln!("sed: couldn't open file {}: {}", name, emsg(&e));
                        std::process::exit(4);
                    }
                },
            };
            self.wfiles.insert(name.to_string(), w);
        }
        self.wfiles.get_mut(name).unwrap()
    }

    fn flush_appends(&mut self) {
        for a in std::mem::take(&mut self.append) {
            match a {
                Append::Text(t) => self.emit(&t, true),
                Append::File(f) => {
                    if let Ok(d) = fs::read(path(&f)) {
                        let _ = self.out.write_all(&d);
                    }
                }
                Append::Line(f) => {
                    if !self.rfiles.contains_key(&f) {
                        if let Ok(h) = fs::File::open(path(&f)) {
                            self.rfiles.insert(f.clone(), Box::new(io::BufReader::new(h)));
                        }
                    }
                    if let Some(r) = self.rfiles.get_mut(&f) {
                        let mut buf = Vec::new();
                        if r.read_until(b'\n', &mut buf).unwrap_or(0) > 0 {
                            if buf.last() == Some(&b'\n') {
                                buf.pop();
                            }
                            let _ = self.out.write_all(&buf);
                            let _ = self.out.write_all(&[self.sep]);
                        }
                    }
                }
            }
        }
    }

    fn substitute(&mut self, sub: &Subst, ps: &mut String) -> Result<bool, String> {
        let ri = self.regex(sub.re)?;
        let chars: Vec<char> = ps.chars().collect();
        let mut out = String::new();
        let mut pos = 0;
        let mut copied = 0;
        let mut count = 0;
        let mut changed = false;
        let mut prev_end: Option<usize> = None;
        while pos <= chars.len() {
            let Some(caps) = self.sc.regexes[ri].find_at(&chars, pos) else { break };
            let (s, e) = caps[0].unwrap();
            // An empty match right after the previous match does not count.
            if s == e && Some(s) == prev_end {
                if s >= chars.len() {
                    break;
                }
                pos = s + 1;
                continue;
            }
            count += 1;
            prev_end = Some(e);
            if count >= sub.nth.max(1) {
                out.extend(&chars[copied..s]);
                let mut mode = (' ', ' ');
                for piece in &sub.repl {
                    match piece {
                        Piece::Lit(t) => case_convert(&mut out, t, &mut mode),
                        Piece::Group(g) => {
                            if let Some(Some((a, b))) = caps.get(*g) {
                                let t: String = chars[*a..*b].iter().collect();
                                case_convert(&mut out, &t, &mut mode);
                            }
                        }
                        Piece::Case(k) => match k {
                            'L' | 'U' => mode.0 = *k,
                            'E' => mode = (' ', ' '),
                            other => mode.1 = *other,
                        },
                    }
                }
                copied = e;
                changed = true;
                if !sub.global {
                    break;
                }
            }
            pos = if e == s { e + 1 } else { e };
            if e == s && s < chars.len() && count >= sub.nth.max(1) {
                out.push(chars[s]);
                copied = s + 1;
            }
            if s == e && s >= chars.len() {
                break;
            }
        }
        if !changed {
            return Ok(false);
        }
        out.extend(&chars[copied.min(chars.len())..]);
        *ps = out;
        if sub.eval {
            let o = Command::new("sh").arg("-c").arg(ps.as_str()).stdin(Stdio::null()).stderr(Stdio::inherit()).output().map_err(|e| emsg(&e))?;
            let mut text = unicode::from_bytes(&o.stdout);
            if text.ends_with('\n') {
                text.pop();
            }
            *ps = text;
        }
        Ok(true)
    }

    fn list(&mut self, ps: &str, width: Option<usize>) {
        let width = width.unwrap_or(self.line_wrap);
        let mut line = String::new();
        let mut cur = 0;
        let mut flush_out = String::new();
        for b in unicode::to_bytes(ps) {
            let piece = match b {
                b'\\' => "\\\\".to_string(),
                7 => "\\a".into(),
                8 => "\\b".into(),
                12 => "\\f".into(),
                b'\n' => "\\n".into(),
                b'\r' => "\\r".into(),
                b'\t' => "\\t".into(),
                11 => "\\v".into(),
                32..=126 => (b as char).to_string(),
                _ => format!("\\{:03o}", b),
            };
            if width > 1 && cur + piece.len() > width - 1 {
                flush_out.push_str(&line);
                flush_out.push_str("\\\n");
                line.clear();
                cur = 0;
            }
            cur += piece.len();
            line.push_str(&piece);
        }
        flush_out.push_str(&line);
        flush_out.push_str("$\n");
        let _ = self.out.write_all(flush_out.as_bytes());
    }
}

/// Run the script over all inputs. Returns the exit status.
fn execute(sc: &mut Script, input: &mut Input, quiet: bool, out: Box<dyn Write + '_>, line_wrap: usize, separate: bool, sandbox: bool, mut no: usize) -> Result<(i32, usize), String> {
    let mut m = Machine { sc, quiet, sep: input.sep, last_re: None, hold: String::new(), out, wfiles: HashMap::new(), rfiles: HashMap::new(), append: Vec::new(), line_wrap, separate, sandbox };
    let _ = (m.separate, m.sandbox);
    let labels: HashMap<String, usize> = m.sc.rules.iter().enumerate().filter(|(_, r)| matches!(r.cmd, Cmd::Label)).map(|(i, r)| (r.label.clone(), i)).collect();
    let mut exit: Option<i32> = None;
    let mut ps = String::new();
    let mut ps_nl = true;
    let mut restart_without_read = false;
    'cycle: loop {
        if !restart_without_read {
            match input.read() {
                Some((l, nl)) => {
                    ps = l;
                    ps_nl = nl;
                    no += 1;
                }
                None => break,
            }
        }
        restart_without_read = false;
        let mut substituted = false;
        let mut pc = 0;
        let n_rules = m.sc.rules.len();
        let mut autoprint = !m.quiet;
        while pc < n_rules {
            let last = input.is_last();
            let sel = {
                let r = &m.sc.rules[pc];
                if matches!(r.cmd, Cmd::Label | Cmd::EndBlock) { true } else {
                    let hit = m.selected(pc, no, last, &ps)?;
                    hit != m.sc.rules[pc].negate
                }
            };
            if !sel {
                if let Cmd::Block(end) = m.sc.rules[pc].cmd {
                    pc = end + 1;
                } else {
                    pc += 1;
                }
                continue;
            }
            let rule_ptr: *const Cmd = &m.sc.rules[pc].cmd;
            // SAFETY: the rules vector is not modified while commands run; this only lets
            // `m` be borrowed mutably by helpers while the command is read.
            let cmd: &Cmd = unsafe { &*rule_ptr };
            pc += 1;
            match cmd {
                Cmd::Block(_) | Cmd::EndBlock | Cmd::Label | Cmd::Nop => {}
                Cmd::Eq => {
                    let t = format!("{}\n", no);
                    let _ = m.out.write_all(t.as_bytes());
                }
                Cmd::Append(t) => m.append.push(Append::Text(t.clone())),
                Cmd::Insert(t) => m.emit(t, true),
                Cmd::Change(t) => {
                    let r = &m.sc.rules[pc - 1];
                    let in_range = r.start.is_some() && !matches!(r.end, End::None);
                    if !in_range || !r.active || r.negate {
                        m.emit(t, true);
                    }
                    autoprint = false;
                    m.flush_appends();
                    continue 'cycle;
                }
                Cmd::Branch(l) | Cmd::BranchIf(l) | Cmd::BranchIfNot(l) => {
                    let take = match cmd {
                        Cmd::Branch(_) => true,
                        Cmd::BranchIf(_) => std::mem::take(&mut substituted),
                        _ => !std::mem::take(&mut substituted),
                    };
                    if take {
                        pc = if l.is_empty() { n_rules } else { *labels.get(l).ok_or_else(|| format!("can't find label for jump to `{}'", l))? };
                    }
                }
                Cmd::Delete => {
                    autoprint = false;
                    break;
                }
                Cmd::DeleteFirst => {
                    match ps.find('\n') {
                        Some(i) => {
                            ps = ps[i + 1..].to_string();
                            m.flush_appends();
                            restart_without_read = true;
                            continue 'cycle;
                        }
                        None => {
                            autoprint = false;
                            break;
                        }
                    }
                }
                Cmd::Exec(c) => {
                    let _ = m.out.flush();
                    if c.is_empty() {
                        let o = Command::new("sh").arg("-c").arg(&ps).stdin(Stdio::null()).output().map_err(|e| emsg(&e))?;
                        ps = unicode::from_bytes(&o.stdout).trim_end_matches('\n').to_string();
                    } else {
                        let o = Command::new("sh").arg("-c").arg(c).stdin(Stdio::null()).output().map_err(|e| emsg(&e))?;
                        let _ = m.out.write_all(&o.stdout);
                    }
                }
                Cmd::FileName => {
                    let t = format!("{}\n", input.cur_name);
                    let _ = m.out.write_all(t.as_bytes());
                }
                Cmd::Get => ps = m.hold.clone(),
                Cmd::GetAppend => {
                    ps.push('\n');
                    ps.push_str(&m.hold);
                }
                Cmd::Hold => m.hold = ps.clone(),
                Cmd::HoldAppend => {
                    m.hold.push('\n');
                    m.hold.push_str(&ps);
                }
                Cmd::Exchange => std::mem::swap(&mut ps, &mut m.hold),
                Cmd::Zap => ps.clear(),
                Cmd::List(w) => m.list(&ps, *w),
                Cmd::Next => {
                    if input.is_last() {
                        // GNU prints the pattern space and exits without running the rest.
                        break;
                    }
                    if !m.quiet {
                        m.emit(&ps, true);
                    }
                    m.flush_appends();
                    if let Some((l, nl)) = input.read() {
                        ps = l;
                        ps_nl = nl;
                        no += 1;
                    }
                }
                Cmd::NextAppend => {
                    if input.is_last() {
                        break;
                    }
                    m.flush_appends();
                    if let Some((l, nl)) = input.read() {
                        ps.push('\n');
                        ps.push_str(&l);
                        ps_nl = nl;
                        no += 1;
                    }
                }
                Cmd::Print => m.emit(&ps, true),
                Cmd::PrintFirst => {
                    let first = ps.split('\n').next().unwrap_or("").to_string();
                    m.emit(&first, true);
                }
                Cmd::Quit(code) => {
                    exit = Some(*code);
                    break;
                }
                Cmd::QuitSilent(code) => {
                    exit = Some(*code);
                    autoprint = false;
                    break;
                }
                Cmd::ReadFile(f) => m.append.push(Append::File(f.clone())),
                Cmd::ReadLine(f) => m.append.push(Append::Line(f.clone())),
                Cmd::Write(f) => {
                    let text = unicode::to_bytes(&ps);
                    let w = m.wfile(f);
                    let _ = w.write_all(&text);
                    let _ = w.write_all(b"\n");
                }
                Cmd::WriteFirst(f) => {
                    let first = unicode::to_bytes(ps.split('\n').next().unwrap_or(""));
                    let w = m.wfile(f);
                    let _ = w.write_all(&first);
                    let _ = w.write_all(b"\n");
                }
                Cmd::Translate(map) => ps = ps.chars().map(|c| *map.get(&c).unwrap_or(&c)).collect(),
                Cmd::Subst(sub) => {
                    if m.substitute(sub, &mut ps)? {
                        substituted = true;
                        for _ in 0..sub.print {
                            m.emit(&ps, true);
                        }
                        if let Some(f) = &sub.wfile {
                            let text = unicode::to_bytes(&ps);
                            let w = m.wfile(f);
                            let _ = w.write_all(&text);
                            let _ = w.write_all(b"\n");
                        }
                    }
                }
            }
        }
        if autoprint {
            // The last line keeps a missing trailing newline.
            let nl = ps_nl || !input.is_last();
            m.emit(&ps, nl);
        }
        m.flush_appends();
        if exit.is_some() {
            break;
        }
    }
    let _ = m.out.flush();
    for w in m.wfiles.values_mut() {
        let _ = w.flush();
    }
    Ok((exit.unwrap_or(input.rc), no))
}

fn read_script_file(f: &str) -> Result<String, String> {
    let mut text = String::new();
    let r = if f == "-" { io::stdin().read_to_string(&mut text) } else { fs::File::open(path(f)).and_then(|mut h| h.read_to_string(&mut text)) };
    r.map_err(|e| format!("couldn't open file {}: {}", f, emsg(&e)))?;
    if text.ends_with('\n') {
        text.pop();
    }
    Ok(text)
}

pub fn run(args: &[String]) -> Res {
    let mut scripts: Vec<String> = Vec::new();
    let (mut quiet, mut ere, mut separate, mut zero, mut posix, mut sandbox) = (false, false, false, false, false, false);
    let mut inplace: Option<String> = None;
    let mut line_wrap = 70usize;
    let mut operands: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "--" {
            operands.extend(args[i..].iter().cloned());
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, val) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (long, None),
            };
            let mut take = |i: &mut usize| -> Result<String, String> {
                match &val {
                    Some(v) => Ok(v.clone()),
                    None => {
                        *i += 1;
                        args.get(*i - 1).cloned().ok_or_else(|| format!("option '--{}' requires an argument", name))
                    }
                }
            };
            match name {
                "quiet" | "silent" => quiet = true,
                "expression" => scripts.push(take(&mut i)?),
                "file" => scripts.push(read_script_file(&take(&mut i)?)?),
                "regexp-extended" => ere = true,
                "in-place" => inplace = Some(val.unwrap_or_default()),
                "separate" => separate = true,
                "null-data" => zero = true,
                "posix" => posix = true,
                "sandbox" => sandbox = true,
                "unbuffered" | "debug" | "follow-symlinks" | "binary" | "line-buffered" => {}
                "line-length" => line_wrap = take(&mut i)?.parse().map_err(|_| "invalid line length".to_string())?,
                "version" => {
                    println!("sed (MooLux) 4.9");
                    return Ok(0);
                }
                "help" => {
                    println!("Usage: sed [OPTION]... {{script-only-if-no-other-script}} [input-file]...");
                    return Ok(0);
                }
                _ => return Err(format!("unrecognized option '--{}'", name)),
            }
            continue;
        }
        if a.len() > 1 && a.starts_with('-') {
            let cs: Vec<char> = a[1..].chars().collect();
            let mut k = 0;
            while k < cs.len() {
                let c = cs[k];
                k += 1;
                match c {
                    'n' => quiet = true,
                    'r' | 'E' => ere = true,
                    's' => separate = true,
                    'z' => zero = true,
                    'u' | 'b' => {}
                    'i' => {
                        inplace = Some(cs[k..].iter().collect());
                        k = cs.len();
                    }
                    'e' | 'f' | 'l' => {
                        let rest: String = cs[k..].iter().collect();
                        k = cs.len();
                        let v = if rest.is_empty() {
                            i += 1;
                            args.get(i - 1).cloned().ok_or_else(|| format!("option requires an argument -- '{}'", c))?
                        } else {
                            rest
                        };
                        match c {
                            'e' => scripts.push(v),
                            'f' => scripts.push(read_script_file(&v)?),
                            _ => line_wrap = v.parse().map_err(|_| "invalid line length".to_string())?,
                        }
                    }
                    _ => return Err(format!("invalid option -- '{}'", c)),
                }
            }
        } else {
            operands.push(a.clone());
        }
    }
    if scripts.is_empty() {
        if operands.is_empty() {
            return Err("usage: sed [-nEsz] [-i[SUFFIX]] [-e SCRIPT] [-f FILE] [SCRIPT] [FILE...]".into());
        }
        scripts.push(operands.remove(0));
    }
    let script = scripts.join("\n");
    if script.starts_with("#n\n") || script == "#n" {
        quiet = true;
    }
    let mut regexes = Vec::new();
    let rules = parse(&script, ere, posix, &mut regexes)?;
    let mut sc = Script { rules, regexes };
    let files = if operands.is_empty() { vec!["-".to_string()] } else { operands };
    let sep = if zero { 0u8 } else { b'\n' };
    if let Some(suffix) = inplace {
        let mut rc = 0;
        for f in &files {
            let mut input = Input { files: vec![f.clone()], next_file: 0, cur: None, cur_name: f.clone(), peeked: None, sep, rc: 0 };
            let mut buf: Vec<u8> = Vec::new();
            for r in sc.rules.iter_mut() {
                r.active = false;
            }
            let res = execute(&mut sc, &mut input, quiet, Box::new(&mut buf), line_wrap, true, sandbox, 0)?;
            if input.rc != 0 {
                rc = input.rc;
                continue;
            }
            rc = rc.max(res.0);
            let p = path(f);
            if !suffix.is_empty() {
                let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let bname = if suffix.contains('*') { suffix.replace('*', &base) } else { format!("{}{}", base, suffix) };
                let bpath = if bname.contains('/') { std::path::PathBuf::from(bname) } else { p.with_file_name(bname) };
                let _ = fs::copy(&p, bpath);
            }
            // Keep the file's mode and owner by writing in place.
            fs::write(&p, buf).map_err(|e| format!("couldn't edit {}: {}", f, emsg(&e)))?;
        }
        return Ok(rc);
    }
    let stdout = io::stdout();
    if separate {
        let mut rc = 0;
        for f in &files {
            let mut input = Input { files: vec![f.clone()], next_file: 0, cur: None, cur_name: f.clone(), peeked: None, sep, rc: 0 };
            for r in sc.rules.iter_mut() {
                r.active = false;
            }
            let res = execute(&mut sc, &mut input, quiet, Box::new(io::BufWriter::new(stdout.lock())), line_wrap, true, sandbox, 0)?;
            rc = rc.max(res.0).max(input.rc);
            if res.0 != 0 && res.0 != input.rc {
                break;
            }
        }
        return Ok(rc);
    }
    let mut input = Input { files, next_file: 0, cur: None, cur_name: "-".into(), peeked: None, sep, rc: 0 };
    let (rc, _) = execute(&mut sc, &mut input, quiet, Box::new(io::BufWriter::new(stdout.lock())), line_wrap, false, sandbox, 0)?;
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sed(script: &str, input: &str) -> String {
        let mut regexes = Vec::new();
        let rules = parse(script, false, false, &mut regexes).unwrap();
        let mut sc = Script { rules, regexes };
        let mut buf = Vec::new();
        let dir = std::env::temp_dir().join(format!("sed-test-{}-{}", std::process::id(), script.len() * 31 + input.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("in");
        std::fs::write(&f, input).unwrap();
        let mut inp = Input { files: vec![f.display().to_string()], next_file: 0, cur: None, cur_name: "in".into(), peeked: None, sep: b'\n', rc: 0 };
        execute(&mut sc, &mut inp, false, Box::new(&mut buf), 70, false, false, 0).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn substitutions() {
        assert_eq!(sed("s/a/X/g", "banana\n"), "bXnXnX\n");
        assert_eq!(sed("s/\\(an\\)/[\\1]/2", "banana\n"), "ban[an]a\n");
        assert_eq!(sed("s/x*/-/g", "ab\n"), "-a-b-\n");
        assert_eq!(sed("s/hello/\\U&/", "hello world\n"), "HELLO world\n");
        assert_eq!(sed("s/\\w\\+/\\L\\u&/g", "hELLO wORLD\n"), "Hello World\n");
    }

    #[test]
    fn addresses_and_ranges() {
        assert_eq!(sed("2,3d", "1\n2\n3\n4\n"), "1\n4\n");
        assert_eq!(sed("2~2d", "1\n2\n3\n4\n"), "1\n3\n");
        assert_eq!(sed("/2/,+1d", "1\n2\n3\n4\n"), "1\n4\n");
        assert_eq!(sed("$!d", "1\n2\n3\n"), "3\n");
        assert_eq!(sed("0,/1/d", "1\n1\n2\n"), "1\n2\n");
    }

    #[test]
    fn hold_space_and_joins() {
        assert_eq!(sed("1!G;h;$!d", "1\n2\n3\n"), "3\n2\n1\n");
        assert_eq!(sed(":a;N;$!ba;s/\\n/,/g", "1\n2\n3\n"), "1,2,3\n");
        assert_eq!(sed("$!N;P;D", "1\n2\n3\n"), "1\n2\n3\n");
        assert_eq!(sed("n;d", "1\n2\n3\n"), "1\n3\n");
    }

    #[test]
    fn text_commands_and_blocks() {
        assert_eq!(sed("1a\\\nX", "a\nb\n"), "a\nX\nb\n");
        assert_eq!(sed("$a end", "1\n2\n"), "1\n2\nend\n");
        assert_eq!(sed("2{s/2/two/;s/o/0/}", "1\n2\n"), "1\ntw0\n");
        assert_eq!(sed("1c\\changed", "a\nb\n"), "changed\nb\n");
        assert_eq!(sed("y/abc/xyz/", "aabbcc\n"), "xxyyzz\n");
        assert_eq!(sed("/b/!s/$/!/", "a\nb\n"), "a!\nb\n");
        assert_eq!(sed("2q", "1\n2\n3\n"), "1\n2\n");
        assert_eq!(sed("2Q", "1\n2\n3\n"), "1\n");
    }
}
