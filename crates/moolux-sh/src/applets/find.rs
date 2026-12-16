//! find with the GNU expression language: -a -o ! ( ), -prune, -exec ; +, -printf, -newer, -perm ...

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::system::{fmt_time, user_name};
use super::{emsg, path};
use crate::regex::{glob_match, Flavor, Regex};
use crate::unicode;

type Res = Result<i32, String>;

enum Cmp {
    Less,
    Exact,
    More,
}

enum Node {
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Not(Box<Node>),
    Comma(Box<Node>, Box<Node>),
    Name(String, bool),
    Path(String, bool),
    Regex(Regex),
    Type(Vec<char>, bool),
    Size(Cmp, u64, u64),
    Time(char, char, Cmp, i64, i64), // which (a/m/c), unit (d = days, m = minutes), cmp, n
    Newer(char, char, i64, i64),     // which of the file, reference kind, secs, nsec
    Perm(char, u32),                 // '=' exact, '-' all, '/' any
    User(u32),
    Group(u32),
    NoUser,
    NoGroup,
    Links(Cmp, u64),
    Inum(Cmp, u64),
    SameFile(u64, u64),
    Empty,
    Access(i32),
    Lname(String, bool),
    Const(bool),
    Prune,
    Quit,
    Print(Option<usize>, u8),
    Printf(Option<usize>, String),
    Ls(Option<usize>),
    Delete,
    Exec(Vec<String>, bool, bool, bool), // argv, batch (+), execdir, ask (-ok)
}

struct Out {
    stdout: io::BufWriter<io::Stdout>,
    files: Vec<fs::File>,
}

struct Parser<'a> {
    toks: &'a [String],
    pos: usize,
    files: Vec<fs::File>,
    now: i64,
    start_time: i64,
    follow: bool,
    has_action: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&str> {
        self.toks.get(self.pos).map(String::as_str)
    }

    fn next(&mut self) -> Option<String> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn arg(&mut self, opt: &str) -> Result<String, String> {
        self.next().ok_or_else(|| format!("missing argument to `{}'", opt))
    }

    fn or(&mut self) -> Result<Node, String> {
        let mut l = self.and()?;
        while self.peek() == Some("-o") || self.peek() == Some("-or") {
            self.pos += 1;
            let r = self.and()?;
            l = Node::Or(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn comma(&mut self) -> Result<Node, String> {
        let mut l = self.or()?;
        while self.peek() == Some(",") {
            self.pos += 1;
            let r = self.or()?;
            l = Node::Comma(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Node, String> {
        let mut l = self.unary()?;
        loop {
            match self.peek() {
                None | Some("-o") | Some("-or") | Some(")") | Some(",") => break,
                Some("-a") | Some("-and") => {
                    self.pos += 1;
                }
                _ => {}
            }
            let r = self.unary()?;
            l = Node::And(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn unary(&mut self) -> Result<Node, String> {
        match self.peek() {
            Some("!") | Some("-not") => {
                self.pos += 1;
                Ok(Node::Not(Box::new(self.unary()?)))
            }
            Some("(") => {
                self.pos += 1;
                let n = self.comma()?;
                if self.next().as_deref() != Some(")") {
                    return Err("missing closing ')'".into());
                }
                Ok(n)
            }
            None => Err("invalid expression; expected an expression after the operator".into()),
            _ => self.primary(),
        }
    }

    fn cmp_num(s: &str, what: &str) -> Result<(Cmp, u64), String> {
        let (c, rest) = match s.as_bytes().first() {
            Some(b'+') => (Cmp::More, &s[1..]),
            Some(b'-') => (Cmp::Less, &s[1..]),
            _ => (Cmp::Exact, s),
        };
        rest.parse().map(|n| (c, n)).map_err(|_| format!("invalid argument `{}' to `{}'", s, what))
    }

    fn open_out(&mut self, f: &str) -> Result<usize, String> {
        let h = fs::File::create(path(f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?;
        self.files.push(h);
        Ok(self.files.len() - 1)
    }

    fn primary(&mut self) -> Result<Node, String> {
        let t = self.next().unwrap();
        let r = match t.as_str() {
            "-name" | "-iname" => Node::Name(self.arg(&t)?, t == "-iname"),
            "-path" | "-wholename" | "-ipath" | "-iwholename" => Node::Path(self.arg(&t)?, t.starts_with("-i")),
            "-lname" | "-ilname" => Node::Lname(self.arg(&t)?, t == "-ilname"),
            "-regex" | "-iregex" => {
                let p = self.arg(&t)?;
                // find's regex is anchored and uses emacs syntax; ERE-like is the practical subset.
                Node::Regex(Regex::with(&format!("^(?:{})$", p), Flavor { ere: true, icase: t == "-iregex", perl: true, sed: false }).map_err(|e| format!("Invalid regular expression: {}", e))?)
            }
            "-type" | "-xtype" => {
                let v = self.arg(&t)?;
                let kinds: Vec<char> = v.split(',').filter_map(|x| x.chars().next()).collect();
                if kinds.is_empty() || kinds.iter().any(|k| !"bcdpfls D".contains(*k)) {
                    return Err(format!("Unknown argument to -type: {}", v));
                }
                Node::Type(kinds, t == "-xtype")
            }
            "-size" => {
                let v = self.arg(&t)?;
                let (num, unit) = match v.chars().last() {
                    Some(c) if "bcwkMGTP".contains(c) => (&v[..v.len() - 1], c),
                    _ => (&v[..], 'b'),
                };
                let (c, n) = Self::cmp_num(num, "-size").map_err(|_| format!("invalid argument `{}' to `-size'", v))?;
                let unit = match unit {
                    'b' => 512,
                    'c' => 1,
                    'w' => 2,
                    'k' => 1024,
                    'M' => 1 << 20,
                    'G' => 1 << 30,
                    'T' => 1u64 << 40,
                    _ => 1u64 << 50,
                };
                Node::Size(c, n, unit)
            }
            "-mtime" | "-atime" | "-ctime" | "-mmin" | "-amin" | "-cmin" => {
                let v = self.arg(&t)?;
                let (c, n) = Self::cmp_num(&v, &t)?;
                Node::Time(t.chars().nth(1).unwrap(), if t.ends_with("min") { 'm' } else { 'd' }, c, n as i64, 0)
            }
            "-used" => {
                let v = self.arg(&t)?;
                let (c, n) = Self::cmp_num(&v, &t)?;
                Node::Time('u', 'd', c, n as i64, 0)
            }
            "-newer" | "-anewer" | "-cnewer" => {
                let f = self.arg(&t)?;
                let m = fs::metadata(path(&f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?;
                Node::Newer(t.chars().nth(1).map(|c| if c == 'n' { 'm' } else { c }).unwrap(), 'm', m.mtime(), m.mtime_nsec())
            }
            s if s.starts_with("-newer") && s.len() == 8 => {
                let (a, b) = (s.chars().nth(6).unwrap(), s.chars().nth(7).unwrap());
                let v = self.arg(&t)?;
                if b == 't' {
                    let secs = super::datecmd::parse(&v, self.now).map_err(|_| format!("I cannot figure out how to interpret `{}' as a date or time", v))?;
                    Node::Newer(a, 't', secs, 0)
                } else {
                    let m = fs::metadata(path(&v)).map_err(|e| format!("{}: {}", v, emsg(&e)))?;
                    let (s, n) = match b {
                        'a' => (m.atime(), m.atime_nsec()),
                        'c' => (m.ctime(), m.ctime_nsec()),
                        _ => (m.mtime(), m.mtime_nsec()),
                    };
                    Node::Newer(a, 'f', s, n)
                }
            }
            "-perm" => {
                let v = self.arg(&t)?;
                let (kind, spec) = match v.chars().next() {
                    Some('-') => ('-', &v[1..]),
                    Some('/') | Some('+') => ('/', &v[1..]),
                    _ => ('=', &v[..]),
                };
                Node::Perm(kind, parse_mode(spec).ok_or_else(|| format!("invalid mode `{}'", v))?)
            }
            "-user" => {
                let v = self.arg(&t)?;
                Node::User(super::sysutils::uid_of(&v).or_else(|| v.parse().ok()).ok_or_else(|| format!("`{}' is not the name of a known user", v))?)
            }
            "-group" => {
                let v = self.arg(&t)?;
                Node::Group(super::sysutils::gid_of(&v).or_else(|| v.parse().ok()).ok_or_else(|| format!("`{}' is not the name of a known group", v))?)
            }
            "-uid" => Node::User(self.arg(&t)?.parse().map_err(|_| "invalid uid")?),
            "-gid" => Node::Group(self.arg(&t)?.parse().map_err(|_| "invalid gid")?),
            "-nouser" => Node::NoUser,
            "-nogroup" => Node::NoGroup,
            "-links" => {
                let v = self.arg(&t)?;
                let (c, n) = Self::cmp_num(&v, &t)?;
                Node::Links(c, n)
            }
            "-inum" => {
                let v = self.arg(&t)?;
                let (c, n) = Self::cmp_num(&v, &t)?;
                Node::Inum(c, n)
            }
            "-samefile" => {
                let f = self.arg(&t)?;
                let m = fs::metadata(path(&f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?;
                Node::SameFile(m.dev(), m.ino())
            }
            "-empty" => Node::Empty,
            "-readable" => Node::Access(libc::R_OK),
            "-writable" => Node::Access(libc::W_OK),
            "-executable" => Node::Access(libc::X_OK),
            "-true" => Node::Const(true),
            "-false" => Node::Const(false),
            "-prune" => Node::Prune,
            "-quit" => {
                self.has_action = true;
                Node::Quit
            }
            "-print" | "-print0" => {
                self.has_action = true;
                Node::Print(None, if t == "-print0" { 0 } else { b'\n' })
            }
            "-fprint" | "-fprint0" => {
                self.has_action = true;
                let f = self.arg(&t)?;
                let idx = self.open_out(&f)?;
                Node::Print(Some(idx), if t == "-fprint0" { 0 } else { b'\n' })
            }
            "-printf" => {
                self.has_action = true;
                Node::Printf(None, self.arg(&t)?)
            }
            "-fprintf" => {
                self.has_action = true;
                let f = self.arg(&t)?;
                let idx = self.open_out(&f)?;
                Node::Printf(Some(idx), self.arg(&t)?)
            }
            "-ls" => {
                self.has_action = true;
                Node::Ls(None)
            }
            "-fls" => {
                self.has_action = true;
                let f = self.arg(&t)?;
                Node::Ls(Some(self.open_out(&f)?))
            }
            "-delete" => {
                self.has_action = true;
                Node::Delete
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                self.has_action = true;
                let mut argv = Vec::new();
                let mut batch = false;
                loop {
                    match self.next() {
                        None => return Err(format!("missing argument to `{}'", t)),
                        Some(a) if a == ";" => break,
                        Some(a) if a == "+" && argv.last().map(String::as_str) == Some("{}") => {
                            batch = true;
                            break;
                        }
                        Some(a) => argv.push(a),
                    }
                }
                if argv.is_empty() {
                    return Err(format!("missing argument to `{}'", t));
                }
                Node::Exec(argv, batch, t.ends_with("dir"), t.starts_with("-ok"))
            }
            "-maxdepth" | "-mindepth" | "-depth" | "-d" | "-xdev" | "-mount" | "-noleaf" | "-follow" | "-ignore_readdir_race" | "-noignore_readdir_race" | "-daystart" | "-warn" | "-nowarn" => {
                if t == "-maxdepth" || t == "-mindepth" {
                    self.arg(&t)?;
                }
                Node::Const(true)
            }
            "-fstype" | "-regextype" => {
                self.arg(&t)?;
                Node::Const(true)
            }
            "-context" => {
                self.arg(&t)?;
                Node::Const(false)
            }
            _ => return Err(format!("unknown predicate `{}'", t)),
        };
        Ok(r)
    }
}

fn parse_mode(s: &str) -> Option<u32> {
    if s.chars().all(|c| c.is_digit(8)) && !s.is_empty() {
        return u32::from_str_radix(s, 8).ok();
    }
    let mut mode = 0u32;
    for clause in s.split(',') {
        let ops_at = clause.find(['+', '-', '='])?;
        let who = &clause[..ops_at];
        let mut bits = 0u32;
        for c in clause[ops_at + 1..].chars() {
            bits |= match c {
                'r' => 4,
                'w' => 2,
                'x' => 1,
                'X' => 1,
                's' | 't' => 0,
                _ => return None,
            };
        }
        let who = if who.is_empty() || who.contains('a') { "ugo" } else { who };
        for w in who.chars() {
            mode |= match w {
                'u' => bits << 6,
                'g' => bits << 3,
                'o' => bits,
                _ => return None,
            };
        }
        if clause.contains('s') {
            mode |= 0o4000 | 0o2000;
        }
        if clause.contains('t') {
            mode |= 0o1000;
        }
    }
    Some(mode)
}

struct Ctx<'a> {
    path: &'a str,
    pb: PathBuf,
    meta: fs::Metadata,
    depth: usize,
    root: &'a str,
    follow: bool,
}

struct State {
    now: i64,
    prune: bool,
    quit: bool,
    batches: Vec<(Vec<String>, Vec<String>, Option<PathBuf>)>, // template, collected paths, cwd
    rc: i32,
    delete_failed: bool,
    out: Out,
}

fn cmp_ok(c: &Cmp, have: i64, want: i64) -> bool {
    match c {
        Cmp::Less => have < want,
        Cmp::Exact => have == want,
        Cmp::More => have > want,
    }
}

fn type_char(m: &fs::Metadata) -> char {
    let t = m.file_type();
    if t.is_dir() {
        'd'
    } else if t.is_symlink() {
        'l'
    } else if t.is_char_device() {
        'c'
    } else if t.is_block_device() {
        'b'
    } else if t.is_fifo() {
        'p'
    } else if t.is_socket() {
        's'
    } else {
        'f'
    }
}

fn base_name(p: &str) -> &str {
    if p.trim_end_matches('/').is_empty() {
        return p;
    }
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p)
}

fn eval(n: &Node, c: &Ctx, st: &mut State) -> bool {
    match n {
        Node::And(a, b) => eval(a, c, st) && eval(b, c, st),
        Node::Or(a, b) => eval(a, c, st) || eval(b, c, st),
        Node::Comma(a, b) => {
            eval(a, c, st);
            eval(b, c, st)
        }
        Node::Not(a) => !eval(a, c, st),
        Node::Const(b) => *b,
        Node::Name(p, ic) => {
            let b = base_name(c.path);
            if *ic { glob_match(&p.to_lowercase(), &b.to_lowercase()) } else { glob_match(p, b) }
        }
        Node::Path(p, ic) => {
            if *ic { glob_match(&p.to_lowercase(), &c.path.to_lowercase()) } else { glob_match(p, c.path) }
        }
        Node::Regex(r) => r.is_match(c.path),
        Node::Type(ks, x) => {
            let m = if *x { if c.meta.file_type().is_symlink() { fs::metadata(&c.pb).ok() } else { None }.unwrap_or_else(|| c.meta.clone()) } else { c.meta.clone() };
            ks.contains(&type_char(&m))
        }
        Node::Size(cm, n, unit) => {
            let blocks = c.meta.len().div_ceil(*unit) as i64;
            cmp_ok(cm, blocks, *n as i64)
        }
        Node::Time(w, unit, cm, n, _) => {
            let t = match w {
                'a' => c.meta.atime(),
                'c' => c.meta.ctime(),
                'u' => c.meta.atime() - c.meta.ctime(),
                _ => c.meta.mtime(),
            };
            if *w == 'u' {
                return cmp_ok(cm, t / 86400, *n);
            }
            let diff = st.now - t;
            if *unit == 'm' {
                match cm {
                    Cmp::More => diff > *n * 60,
                    Cmp::Less => diff < *n * 60,
                    Cmp::Exact => (diff + 59).div_euclid(60) == *n,
                }
            } else {
                // -mtime n compares whole elapsed days (rounded down).
                cmp_ok(cm, diff.div_euclid(86400), *n)
            }
        }
        Node::Newer(w, kind, secs, nsec) => {
            let (s, ns) = match w {
                'a' => (c.meta.atime(), c.meta.atime_nsec()),
                'c' => (c.meta.ctime(), c.meta.ctime_nsec()),
                'B' => (c.meta.mtime(), c.meta.mtime_nsec()),
                _ => (c.meta.mtime(), c.meta.mtime_nsec()),
            };
            let _ = kind;
            (s, ns) > (*secs, *nsec)
        }
        Node::Perm(kind, want) => {
            let have = c.meta.mode() & 0o7777;
            match kind {
                '=' => have == *want,
                '-' => have & want == *want,
                _ => *want == 0 || have & want != 0,
            }
        }
        Node::User(u) => c.meta.uid() == *u,
        Node::Group(g) => c.meta.gid() == *g,
        Node::NoUser => user_name(c.meta.uid()) == c.meta.uid().to_string(),
        Node::NoGroup => super::sysutils::group_name(c.meta.gid()) == c.meta.gid().to_string(),
        Node::Links(cm, n) => cmp_ok(cm, c.meta.nlink() as i64, *n as i64),
        Node::Inum(cm, n) => cmp_ok(cm, c.meta.ino() as i64, *n as i64),
        Node::SameFile(d, i) => c.meta.dev() == *d && c.meta.ino() == *i,
        Node::Empty => {
            if c.meta.is_dir() {
                fs::read_dir(&c.pb).map(|mut d| d.next().is_none()).unwrap_or(false)
            } else {
                c.meta.is_file() && c.meta.len() == 0
            }
        }
        Node::Access(mode) => {
            let cs = std::ffi::CString::new(c.pb.as_os_str().as_encoded_bytes()).unwrap_or_default();
            // SAFETY: access on a valid C string.
            unsafe { libc::access(cs.as_ptr(), *mode) == 0 }
        }
        Node::Lname(p, ic) => {
            if !c.meta.file_type().is_symlink() {
                return false;
            }
            let t = fs::read_link(&c.pb).map(|t| unicode::from_os(t.as_os_str())).unwrap_or_default();
            if *ic { glob_match(&p.to_lowercase(), &t.to_lowercase()) } else { glob_match(p, &t) }
        }
        Node::Prune => {
            st.prune = true;
            true
        }
        Node::Quit => {
            st.quit = true;
            true
        }
        Node::Print(file, term) => {
            let mut b = unicode::to_bytes(c.path);
            b.push(*term);
            put(st, *file, &b);
            true
        }
        Node::Printf(file, fmt) => {
            let s = printf_format(fmt, c);
            put(st, *file, &unicode::to_bytes(&s));
            true
        }
        Node::Ls(file) => {
            let m = &c.meta;
            let mut line = format!(
                "{:>8} {:>4} {} {:>3} {:<8} {:<8} {:>8} {} {}",
                m.ino(),
                m.blocks().div_ceil(2),
                super::files::mode_string(m),
                m.nlink(),
                user_name(m.uid()),
                super::sysutils::group_name(m.gid()),
                m.len(),
                fmt_time(m.mtime(), "%b %e %H:%M"),
                c.path
            );
            if m.file_type().is_symlink() {
                line.push_str(&format!(" -> {}", fs::read_link(&c.pb).map(|t| t.display().to_string()).unwrap_or_default()));
            }
            line.push('\n');
            put(st, *file, &unicode::to_bytes(&line));
            true
        }
        Node::Delete => {
            let r = if c.meta.is_dir() { fs::remove_dir(&c.pb) } else { fs::remove_file(&c.pb) };
            match r {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("find: cannot delete '{}': {}", unicode::shown(c.path), emsg(&e));
                    st.rc = 1;
                    false
                }
            }
        }
        Node::Exec(argv, batch, dir, ask) => {
            let (cwd, shown) = if *dir {
                let parent = c.pb.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
                (Some(parent), format!("./{}", base_name(c.path)))
            } else {
                (None, c.path.to_string())
            };
            if *batch {
                let last = st.batches.iter().position(|b| b.0 == *argv && b.2 == cwd);
                let idx = last.unwrap_or_else(|| {
                    st.batches.push((argv.clone(), Vec::new(), cwd.clone()));
                    st.batches.len() - 1
                });
                st.batches[idx].1.push(shown);
                if st.batches[idx].1.iter().map(|s| s.len() + 1).sum::<usize>() > 100_000 {
                    flush_batch(st, idx);
                }
                return true;
            }
            let args: Vec<String> = argv.iter().map(|a| a.replace("{}", &shown)).collect();
            if *ask {
                eprint!("< {} ... {} > ? ", args[0], shown);
                let mut ans = String::new();
                let _ = io::stdin().read_line(&mut ans);
                if !ans.trim_start().starts_with(['y', 'Y']) {
                    return false;
                }
            }
            let _ = st.out.stdout.flush();
            run_command(&args, cwd.as_deref(), st) == 0
        }
    }
}

fn run_command(args: &[String], cwd: Option<&Path>, st: &mut State) -> i32 {
    let prog = if args[0].contains('/') { PathBuf::from(unicode::to_os(&args[0])) } else { which(&args[0]) };
    let mut cmd = Command::new(prog);
    cmd.args(args[1..].iter().map(|a| unicode::to_os(a)));
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("find: '{}': {}", args[0], emsg(&e));
            st.rc = 1;
            127
        }
    }
}

fn which(cmd: &str) -> PathBuf {
    for d in std::env::var("PATH").unwrap_or_else(|_| "/bin:/usr/bin".into()).split(':') {
        let p = Path::new(if d.is_empty() { "." } else { d }).join(cmd);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from(cmd)
}

fn flush_batch(st: &mut State, idx: usize) {
    let (argv, paths, cwd) = std::mem::replace(&mut st.batches[idx], (Vec::new(), Vec::new(), None));
    st.batches[idx].0 = argv.clone();
    st.batches[idx].2 = cwd.clone();
    if paths.is_empty() {
        return;
    }
    let mut full: Vec<String> = argv[..argv.len() - 1].to_vec();
    full.extend(paths);
    let _ = st.out.stdout.flush();
    if run_command(&full, cwd.as_deref(), st) != 0 {
        st.rc = 1;
    }
}

fn put(st: &mut State, file: Option<usize>, b: &[u8]) {
    match file {
        None => {
            let _ = st.out.stdout.write_all(b);
        }
        Some(i) => {
            let _ = st.out.files[i].write_all(b);
        }
    }
}

fn printf_format(fmt: &str, c: &Ctx) -> String {
    let m = &c.meta;
    let mut out = String::new();
    let mut it = fmt.chars().peekable();
    while let Some(ch) = it.next() {
        match ch {
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('0') => out.push('\0'),
                Some('\\') => out.push('\\'),
                Some('a') => out.push('\x07'),
                Some('f') => out.push('\x0c'),
                Some('v') => out.push('\x0b'),
                Some('b') => out.push('\x08'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            },
            '%' => {
                let mut flags = String::new();
                while let Some(&d) = it.peek() {
                    if "-0 #+.".contains(d) || d.is_ascii_digit() {
                        flags.push(d);
                        it.next();
                    } else {
                        break;
                    }
                }
                let Some(k) = it.next() else {
                    out.push('%');
                    break;
                };
                let rel = c.path.strip_prefix(c.root).map(|r| r.trim_start_matches('/')).unwrap_or(c.path);
                let body = match k {
                    '%' => "%".to_string(),
                    'p' => c.path.to_string(),
                    'f' => base_name(c.path).to_string(),
                    'h' => match c.path.trim_end_matches('/').rfind('/') {
                        Some(0) => "/".into(),
                        Some(i) => c.path[..i].to_string(),
                        None => ".".into(),
                    },
                    'P' => if c.path == c.root { String::new() } else { rel.to_string() },
                    'H' => c.root.to_string(),
                    's' => m.len().to_string(),
                    'S' => format!("{:.2}", if m.len() == 0 { 1.0 } else { m.blocks() as f64 * 512.0 / m.len() as f64 }).trim_end_matches('0').trim_end_matches('.').to_string(),
                    'm' => format!("{:o}", m.mode() & 0o7777),
                    'M' => super::files::mode_string(m),
                    'u' => user_name(m.uid()),
                    'U' => m.uid().to_string(),
                    'g' => super::sysutils::group_name(m.gid()),
                    'G' => m.gid().to_string(),
                    'n' => m.nlink().to_string(),
                    'i' => m.ino().to_string(),
                    'd' => c.depth.to_string(),
                    'D' => m.dev().to_string(),
                    'y' => type_char(m).to_string(),
                    'Y' => {
                        if m.file_type().is_symlink() {
                            fs::metadata(&c.pb).map(|x| type_char(&x).to_string()).unwrap_or_else(|_| "N".into())
                        } else {
                            type_char(m).to_string()
                        }
                    }
                    'l' => if m.file_type().is_symlink() { fs::read_link(&c.pb).map(|t| t.display().to_string()).unwrap_or_default() } else { String::new() },
                    'b' => m.blocks().div_ceil(1).to_string().parse::<u64>().map(|b| (b).to_string()).unwrap_or_default(),
                    'k' => m.blocks().div_ceil(2).to_string(),
                    't' => fmt_time(m.mtime(), "%a %b %e %H:%M:%S.0000000000 %Y"),
                    'A' | 'T' | 'C' => {
                        let (s, ns) = match k {
                            'A' => (m.atime(), m.atime_nsec()),
                            'C' => (m.ctime(), m.ctime_nsec()),
                            _ => (m.mtime(), m.mtime_nsec()),
                        };
                        let sub = it.next().unwrap_or('+');
                        match sub {
                            '@' => format!("{}.{:010}", s, ns * 10),
                            '+' => format!("{}+{}.{:010}", fmt_time(s, "%Y-%m-%d"), fmt_time(s, "%H:%M:%S"), ns * 10),
                            'k' => super::datecmd::format(s, ns, "%k"),
                            _ => super::datecmd::format(s, ns, &format!("%{}", sub)),
                        }
                    }
                    other => format!("%{}", other),
                };
                let width: usize = flags.trim_start_matches(['-', '0', ' ', '#', '+']).split('.').next().unwrap_or("").parse().unwrap_or(0);
                let w = unicode::str_width(&body);
                if w < width {
                    let pad = " ".repeat(width - w);
                    if flags.contains('-') {
                        out.push_str(&body);
                        out.push_str(&pad);
                    } else {
                        out.push_str(&pad);
                        out.push_str(&body);
                    }
                } else {
                    out.push_str(&body);
                }
            }
            o => out.push(o),
        }
    }
    out
}

struct Walk<'a> {
    expr: &'a Node,
    maxdepth: usize,
    mindepth: usize,
    depth_first: bool,
    xdev: bool,
    follow_cmdline: bool,
    follow_all: bool,
    add_print: bool,
}

fn visit(w: &Walk, p: &Path, shown: &str, root: &str, depth: usize, root_dev: u64, st: &mut State) {
    if st.quit {
        return;
    }
    let meta = if w.follow_all || (depth == 0 && w.follow_cmdline) {
        fs::metadata(p).or_else(|_| fs::symlink_metadata(p))
    } else {
        fs::symlink_metadata(p)
    };
    let meta = match meta {
        Ok(m) => m,
        Err(e) => {
            eprintln!("find: '{}': {}", unicode::shown(shown), emsg(&e));
            st.rc = 1;
            return;
        }
    };
    let is_dir = meta.is_dir();
    let ctx = Ctx { path: shown, pb: p.to_path_buf(), meta, depth, root, follow: w.follow_all };
    let _ = ctx.follow;
    let apply = |st: &mut State| {
        if depth < w.mindepth {
            return;
        }
        st.prune = false;
        let r = eval(w.expr, &ctx, st);
        if w.add_print && r {
            let mut b = unicode::to_bytes(shown);
            b.push(b'\n');
            let _ = st.out.stdout.write_all(&b);
        }
    };
    if !w.depth_first {
        apply(st);
    }
    let pruned = st.prune && !w.depth_first;
    if is_dir && depth < w.maxdepth && !pruned && !(w.xdev && ctx.meta.dev() != root_dev) {
        match fs::read_dir(p) {
            Ok(rd) => {
                let mut names: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
                names.sort();
                for n in names {
                    let child = p.join(&n);
                    let cs = if shown.ends_with('/') { format!("{}{}", shown, unicode::from_os(&n)) } else { format!("{}/{}", shown, unicode::from_os(&n)) };
                    visit(w, &child, &cs, root, depth + 1, root_dev, st);
                    if st.quit {
                        return;
                    }
                }
            }
            Err(e) => {
                eprintln!("find: '{}': {}", unicode::shown(shown), emsg(&e));
                st.rc = 1;
            }
        }
    }
    if w.depth_first {
        apply(st);
    }
}

pub fn run(args: &[String]) -> Res {
    let mut i = 0;
    let (mut follow_cmdline, mut follow_all) = (false, false);
    while let Some(a) = args.get(i) {
        match a.as_str() {
            "-H" => follow_cmdline = true,
            "-L" => follow_all = true,
            "-P" => {
                follow_cmdline = false;
                follow_all = false;
            }
            "-D" | "-O" => {
                i += 1;
            }
            s if s.starts_with("-O") || s.starts_with("-D") => {}
            _ => break,
        }
        i += 1;
    }
    let mut roots = Vec::new();
    while let Some(a) = args.get(i) {
        if a.starts_with('-') && a.len() > 1 || a == "!" || a == "(" || a == "," {
            break;
        }
        roots.push(a.clone());
        i += 1;
    }
    if roots.is_empty() {
        roots.push(".".into());
    }
    let toks = &args[i..];
    let mut maxdepth = usize::MAX;
    let mut mindepth = 0usize;
    let (mut depth_first, mut xdev) = (false, false);
    for (k, t) in toks.iter().enumerate() {
        match t.as_str() {
            "-maxdepth" => maxdepth = toks.get(k + 1).and_then(|v| v.parse().ok()).ok_or("Expected a positive decimal integer argument to -maxdepth")?,
            "-mindepth" => mindepth = toks.get(k + 1).and_then(|v| v.parse().ok()).ok_or("Expected a positive decimal integer argument to -mindepth")?,
            "-depth" | "-d" => depth_first = true,
            "-delete" => depth_first = true,
            "-xdev" | "-mount" => xdev = true,
            "-follow" => follow_all = true,
            _ => {}
        }
    }
    let now = super::system::now_secs();
    let mut p = Parser { toks, pos: 0, files: Vec::new(), now, start_time: now, follow: follow_all, has_action: false };
    let _ = (p.start_time, p.follow);
    let expr = if toks.is_empty() { Node::Const(true) } else { p.comma()? };
    if p.pos < toks.len() {
        return Err(format!("unexpected extra predicate '{}'", toks[p.pos]));
    }
    let has_action = p.has_action;
    let walk = Walk { expr: &expr, maxdepth, mindepth, depth_first, xdev, follow_cmdline, follow_all, add_print: !has_action };
    let mut st = State { now, prune: false, quit: false, batches: Vec::new(), rc: 0, delete_failed: false, out: Out { stdout: io::BufWriter::new(io::stdout()), files: p.files } };
    for r in &roots {
        let pb = path(r);
        let dev = fs::metadata(&pb).map(|m| m.dev()).unwrap_or(0);
        visit(&walk, &pb, r, r, 0, dev, &mut st);
    }
    for idx in 0..st.batches.len() {
        flush_batch(&mut st, idx);
    }
    let _ = st.out.stdout.flush();
    let _ = st.delete_failed;
    Ok(st.rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(parse_mode("755"), Some(0o755));
        assert_eq!(parse_mode("u=x"), Some(0o100));
        assert_eq!(parse_mode("u+rw,g+r"), Some(0o640));
        assert_eq!(parse_mode("u+q"), None);
    }

    #[test]
    fn expression_parses_precedence() {
        let t: Vec<String> = ["-name", "a", "-o", "-name", "b", "-type", "f"].iter().map(|s| s.to_string()).collect();
        let mut p = Parser { toks: &t, pos: 0, files: vec![], now: 0, start_time: 0, follow: false, has_action: false };
        match p.comma().unwrap() {
            Node::Or(_, r) => assert!(matches!(*r, Node::And(..))),
            _ => panic!("wrong tree"),
        }
        assert_eq!(base_name("a/b/"), "b");
    }
}
