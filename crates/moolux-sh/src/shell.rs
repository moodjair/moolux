//! MooLux shell core: lexer, parser, expansion and executor (POSIX-sh subset).

mod lex;
pub(crate) use lex::*;
mod parse;
use parse::*;
mod expand;
use expand::*;
mod arith;
use arith::*;
mod builtins;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::applets;
use crate::unicode;
use crate::regex::glob_match;

// ───────────────────────────── Executor ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum Flow {
    None,
    /// Ctrl+C in an interactive shell: unwind to the prompt.
    Interrupt,
    Break(u32),
    Continue(u32),
    Return(i32),
    Exit(i32),
}

/// Set by the SIGINT handler of an interactive shell.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// A caught (not ignored) signal reverts to the default action across `exec`.
pub fn catch_sigint() {
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        libc::signal(libc::SIGINT, on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        libc::signal(libc::SIGTSTP, libc::SIG_IGN);
    }
}

/// A background process: either spawned or forked from the shell itself.
pub enum Proc {
    Child(Child),
    Pid(i32),
}

impl Proc {
    fn id(&self) -> i32 {
        match self {
            Proc::Child(c) => c.id() as i32,
            Proc::Pid(p) => *p,
        }
    }

    fn wait(&mut self) -> i32 {
        match self {
            Proc::Child(c) => c.wait().map(status_of).unwrap_or(1),
            Proc::Pid(p) => wait_pid(*p, 0).unwrap_or(1),
        }
    }

    fn try_wait(&mut self) -> Option<i32> {
        match self {
            Proc::Child(c) => c.try_wait().ok().flatten().map(status_of),
            Proc::Pid(p) => wait_pid(*p, libc::WNOHANG),
        }
    }
}

fn wait_pid(pid: i32, options: i32) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    let mut raw = 0;
    loop {
        // SAFETY: `raw` is a valid out-pointer.
        let r = unsafe { libc::waitpid(pid, &mut raw, options) };
        if r == pid {
            return Some(status_of(std::process::ExitStatus::from_raw(raw)));
        }
        if r == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return None;
        }
    }
}

pub struct Job {
    pub id: usize,
    pub child: Proc,
    pub cmd: String,
}

#[derive(Default)]
pub struct Fds {
    f: [Option<OwnedFd>; 3],
}

struct Prepared {
    argv: Vec<String>,
    envs: Vec<(String, String)>,
    redirs: Vec<(i32, RKind, String)>,
}

pub struct Shell {
    pub vars: HashMap<String, String>,
    exported: HashSet<String>,
    pub status: i32,
    pub positional: Vec<String>,
    pub argv0: String,
    funcs: HashMap<String, Rc<Node>>,
    pub aliases: HashMap<String, String>,
    pub jobs: Vec<Job>,
    next_job: usize,
    pub interactive: bool,
    flow: Flow,
    pub history: Vec<String>,
    locals: Vec<HashMap<String, Option<String>>>,
    errexit: bool,
    xtrace: bool,
    last_bg: i32,
    exit_trap: Option<String>,
    depth: usize,
    rng: u64,
    /// The pipe ends of the `<(...)` and `>(...)` in use, closed with their command.
    procsubs: Vec<OwnedFd>,
    /// Their processes, reaped once they are done.
    procsub_pids: Vec<i32>,
    /// What `hash` was told to remember.
    hashed: HashMap<String, String>,
}

const STATEFUL: &[&str] = &[
    "cd", "export", "unset", "set", "shift", "alias", "unalias", "exit", "logout", "source", ".", "eval", "read", "return", "break", "continue", "history", "jobs", "wait", "fg", "bg", "type", "command", "local", "trap", "umask", "ulimit", "times", "time", "exec", "help", ":", "readonly", "hash", "getopts",
];
const PURE: &[&str] = &["echo", "pwd", "printf", "true", "false", "test", "["];

pub fn stateful_builtins() -> &'static [&'static str] {
    STATEFUL
}

fn status_of(st: std::process::ExitStatus) -> i32 {
    st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0))
}

fn self_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/bin/sh"))
}

impl Shell {
    pub fn new(interactive: bool) -> Shell {
        // vars() would panic on a value that is not UTF-8; keep its bytes instead.
        let mut vars: HashMap<String, String> = std::env::vars_os().map(|(k, v)| (unicode::from_os(&k), unicode::from_os(&v))).collect();
        let mut exported: HashSet<String> = vars.keys().cloned().collect();
        let defaults = [
            ("PATH", "/bin:/sbin:/usr/bin:/usr/sbin"),
            ("HOME", "/root"),
            ("USER", "root"),
            ("LOGNAME", "root"),
            ("SHELL", "/bin/sh"),
            ("TERM", "linux"),
            // Text is UTF-8 everywhere; programs from bundles (Python, Node, Chrome)
            // read this to decide, and fall back to ASCII without it.
            ("LANG", "C.UTF-8"),
            // Colours as in Ubuntu: user@host green, directory blue.
            ("PS1", "\\[\\e[1;32m\\]\\u@\\h\\[\\e[0m\\]:\\[\\e[1;34m\\]\\w\\[\\e[0m\\]\\$ "),
            ("PS2", "> "),
            ("IFS", " \t\n"),
            ("UID", "0"),
            ("EUID", "0"),
            ("PPID", "1"),
        ];
        for (k, v) in defaults {
            if !vars.contains_key(k) {
                vars.insert(k.to_string(), v.to_string());
                if !matches!(k, "PS1" | "PS2" | "IFS" | "UID" | "EUID" | "PPID") {
                    exported.insert(k.to_string());
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            vars.insert("PWD".into(), cwd.display().to_string());
            exported.insert("PWD".into());
        }
        let host = rustix::system::uname().nodename().to_string_lossy().into_owned();
        vars.insert("HOSTNAME".into(), host);
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
        Shell {
            vars,
            exported,
            status: 0,
            positional: Vec::new(),
            argv0: "sh".into(),
            funcs: HashMap::new(),
            aliases: HashMap::new(),
            jobs: Vec::new(),
            next_job: 1,
            interactive,
            flow: Flow::None,
            history: Vec::new(),
            locals: Vec::new(),
            errexit: false,
            xtrace: false,
            last_bg: 0,
            exit_trap: None,
            depth: 0,
            rng: seed,
            procsubs: Vec::new(),
            procsub_pids: Vec::new(),
            hashed: HashMap::new(),
        }
    }

    pub fn exit_requested(&self) -> Option<i32> {
        if let Flow::Exit(c) = self.flow {
            Some(c)
        } else {
            None
        }
    }

    pub fn run_exit_trap(&mut self) {
        if let Some(t) = self.exit_trap.take() {
            self.flow = Flow::None;
            self.run_str(&t);
        }
    }

    fn get_var(&mut self, name: &str) -> String {
        match name {
            "?" => self.status.to_string(),
            "$" => std::process::id().to_string(),
            "#" => self.positional.len().to_string(),
            "!" => self.last_bg.to_string(),
            "0" => self.argv0.clone(),
            "@" | "*" => self.positional.join(" "),
            "-" => String::new(),
            "RANDOM" => {
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 7;
                self.rng ^= self.rng << 17;
                (self.rng % 32768).to_string()
            }
            "SECONDS" => std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split('.').next().map(|x| x.to_string())).unwrap_or_default(),
            n if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
                let idx: usize = n.parse().unwrap_or(0);
                self.positional.get(idx - 1).cloned().unwrap_or_default()
            }
            n => self.vars.get(n).cloned().unwrap_or_default(),
        }
    }

    fn is_set(&self, name: &str) -> bool {
        self.vars.contains_key(name) || matches!(name, "?" | "$" | "#" | "!" | "0" | "@" | "*" | "RANDOM") || name.parse::<usize>().map(|i| i >= 1 && i <= self.positional.len()).unwrap_or(false)
    }

    pub fn set_var(&mut self, name: &str, val: String) {
        self.vars.insert(name.to_string(), val);
    }

    fn child_env(&self, extra: &[(String, String)]) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = self.exported.iter().filter_map(|k| self.vars.get(k).map(|v| (k.clone(), v.clone()))).collect();
        env.extend(extra.iter().cloned());
        env
    }

    // ───────────── command substitution ─────────────

    /// Run `f` in a forked copy of the shell so it sees every variable and function.
    fn fork_run(
        &mut self,
        fds: Fds,
        close_in_child: Option<i32>,
        background: bool,
        f: impl FnOnce(&mut Self) -> i32,
    ) -> Result<i32, String> {
        let _ = io::stdout().flush();
        // SAFETY: the shell is single-threaded, so the child may keep running Rust code.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(format!("fork: {}", io_err(&io::Error::last_os_error())));
        }
        if pid > 0 {
            return Ok(pid);
        }
        // SAFETY: plain syscalls on descriptors owned by this child.
        unsafe {
            if background {
                libc::setpgid(0, 0);
            }
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            for (n, fd) in fds.f.iter().enumerate() {
                if let Some(fd) = fd {
                    libc::dup2(fd.as_raw_fd(), n as i32);
                }
            }
            if let Some(fd) = close_in_child {
                libc::close(fd);
            }
        }
        drop(fds);
        self.interactive = false;
        self.exit_trap = None;
        let st = f(self);
        let code = self.exit_requested().unwrap_or(st);
        self.run_exit_trap();
        let _ = io::stdout().flush();
        // SAFETY: skip destructors that belong to the parent.
        unsafe { libc::_exit(code) }
    }

    fn command_subst(&mut self, cmd: &str) -> String {
        let Ok((mut reader, writer)) = std::io::pipe() else {
            return String::new();
        };
        let mut fds = Fds::default();
        fds.f[1] = Some(writer.into());
        let close = Some(reader.as_raw_fd());
        let pid = match self.fork_run(fds, close, false, |s| s.run_str(cmd)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{}: {}", self.argv0, e);
                return String::new();
            }
        };
        let mut out = Vec::new();
        let _ = io::Read::read_to_end(&mut reader, &mut out);
        self.status = wait_pid(pid, 0).unwrap_or(1);
        let mut s = unicode::from_bytes(&out);
        while s.ends_with('\n') {
            s.pop();
        }
        s
    }

    /// Start `cmd` on a pipe and name our end of it, for the command being expanded.
    fn process_subst(&mut self, cmd: &str, reads: bool) -> String {
        let Ok((reader, writer)) = std::io::pipe() else {
            eprintln!("{}: cannot make a pipe", self.argv0);
            return String::new();
        };
        let (ours, theirs): (OwnedFd, OwnedFd) =
            if reads { (reader.into(), writer.into()) } else { (writer.into(), reader.into()) };
        // Above the descriptors redirections use, and open across exec.
        // SAFETY: F_DUPFD on a descriptor we own gives a new one that is ours.
        let high = unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_DUPFD, 10) };
        if high < 0 {
            eprintln!("{}: cannot make a pipe: {}", self.argv0, io_err(&io::Error::last_os_error()));
            return String::new();
        }
        drop(ours);
        // SAFETY: `high` was just made and nothing else holds it.
        let ours = unsafe { OwnedFd::from_raw_fd(high) };
        let mut fds = Fds::default();
        fds.f[if reads { 1 } else { 0 }] = Some(theirs);
        let started = self.fork_run(fds, Some(high), false, |s| {
            // The other substitutions must see their end of file.
            s.procsubs.clear();
            s.run_str(cmd)
        });
        match started {
            Ok(pid) => {
                self.procsub_pids.push(pid);
                self.procsubs.push(ours);
                format!("/proc/self/fd/{}", high)
            }
            Err(e) => {
                eprintln!("{}: {}", self.argv0, e);
                String::new()
            }
        }
    }

    // ───────────── arithmetic ─────────────

    fn arith(&mut self, expr: &str) -> i64 {
        let expanded = self.expand_text_str(expr, true);
        let toks: Vec<char> = expanded.chars().collect();
        let mut p = ArithParser { t: toks, i: 0, sh: self };
        p.parse_expr(0)
    }

    // ───────────── parameter / word expansion ─────────────

    fn expand_param(&mut self, inner: &str) -> String {
        let chars: Vec<char> = inner.chars().collect();
        if chars.first() == Some(&'#') && chars.len() > 1 {
            let name: String = chars[1..].iter().collect();
            if name == "@" || name == "*" {
                return self.positional.len().to_string();
            }
            return self.get_var(&name).chars().count().to_string();
        }
        let mut i = 0;
        if i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '?' | '$' | '#' | '@' | '*' | '!' | '-')) {
            if chars[i].is_ascii_digit() {
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            } else {
                i += 1;
            }
        } else {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
        }
        let name: String = chars[..i].iter().collect();
        let rest: String = chars[i..].iter().collect();
        let val = self.get_var(&name);
        let set = self.is_set(&name);
        if rest.is_empty() {
            return val;
        }
        let (op, arg) = if let Some(r) = rest.strip_prefix(":-") {
            (":-", r)
        } else if let Some(r) = rest.strip_prefix(":=") {
            (":=", r)
        } else if let Some(r) = rest.strip_prefix(":+") {
            (":+", r)
        } else if let Some(r) = rest.strip_prefix(":?") {
            (":?", r)
        } else if let Some(r) = rest.strip_prefix("##") {
            ("##", r)
        } else if let Some(r) = rest.strip_prefix("%%") {
            ("%%", r)
        } else if let Some(r) = rest.strip_prefix("//") {
            ("//", r)
        } else if let Some(r) = rest.strip_prefix('-') {
            ("-", r)
        } else if let Some(r) = rest.strip_prefix('=') {
            ("=", r)
        } else if let Some(r) = rest.strip_prefix('+') {
            ("+", r)
        } else if let Some(r) = rest.strip_prefix('?') {
            ("?", r)
        } else if let Some(r) = rest.strip_prefix('#') {
            ("#", r)
        } else if let Some(r) = rest.strip_prefix('%') {
            ("%", r)
        } else if let Some(r) = rest.strip_prefix('/') {
            ("/", r)
        } else if let Some(r) = rest.strip_prefix(':') {
            (":", r)
        } else {
            return val;
        };
        let colon = op.starts_with(':') && op.len() == 2;
        let unset_or_null = if colon { val.is_empty() } else { !set };
        match op {
            ":-" | "-" => {
                if unset_or_null {
                    self.expand_text_str(arg, false)
                } else {
                    val
                }
            }
            ":=" | "=" => {
                if unset_or_null {
                    let v = self.expand_text_str(arg, false);
                    self.set_var(&name, v.clone());
                    v
                } else {
                    val
                }
            }
            ":+" | "+" => {
                if unset_or_null {
                    String::new()
                } else {
                    self.expand_text_str(arg, false)
                }
            }
            ":?" | "?" => {
                if unset_or_null {
                    let m = self.expand_text_str(arg, false);
                    eprintln!("sh: {}: {}", name, if m.is_empty() { "parameter null or not set".to_string() } else { m });
                    self.flow = Flow::Exit(1);
                    String::new()
                } else {
                    val
                }
            }
            "#" | "##" | "%" | "%%" => {
                let pat = self.expand_pattern_str(arg);
                let vc: Vec<char> = val.chars().collect();
                let n = vc.len();
                match op {
                    "#" => {
                        for k in 0..=n {
                            if glob_match(&pat, &vc[..k].iter().collect::<String>()) {
                                return vc[k..].iter().collect();
                            }
                        }
                        val
                    }
                    "##" => {
                        for k in (0..=n).rev() {
                            if glob_match(&pat, &vc[..k].iter().collect::<String>()) {
                                return vc[k..].iter().collect();
                            }
                        }
                        val
                    }
                    "%" => {
                        for k in (0..=n).rev() {
                            if glob_match(&pat, &vc[k..].iter().collect::<String>()) {
                                return vc[..k].iter().collect();
                            }
                        }
                        val
                    }
                    _ => {
                        for k in 0..=n {
                            if glob_match(&pat, &vc[k..].iter().collect::<String>()) {
                                return vc[..k].iter().collect();
                            }
                        }
                        val
                    }
                }
            }
            "/" | "//" => {
                let (pat_raw, rep_raw) = match arg.split_once('/') {
                    Some((a, b)) => (a, b),
                    None => (arg, ""),
                };
                let pat = self.expand_pattern_str(pat_raw);
                let rep = self.expand_text_str(rep_raw, false);
                let vc: Vec<char> = val.chars().collect();
                let mut out = String::new();
                let mut i = 0;
                let mut replaced = false;
                while i < vc.len() {
                    if !replaced || op == "//" {
                        let mut best = None;
                        for k in (i + 1..=vc.len()).rev() {
                            if glob_match(&pat, &vc[i..k].iter().collect::<String>()) {
                                best = Some(k);
                                break;
                            }
                        }
                        if let Some(k) = best {
                            out.push_str(&rep);
                            i = k;
                            replaced = true;
                            continue;
                        }
                    }
                    out.push(vc[i]);
                    i += 1;
                }
                out
            }
            ":" => {
                let parts: Vec<&str> = arg.splitn(2, ':').collect();
                let off: i64 = self.arith(parts[0]);
                let vc: Vec<char> = val.chars().collect();
                let start = if off < 0 { (vc.len() as i64 + off).max(0) as usize } else { (off as usize).min(vc.len()) };
                let end = if parts.len() > 1 {
                    let len = self.arith(parts[1]).max(0) as usize;
                    (start + len).min(vc.len())
                } else {
                    vc.len()
                };
                vc[start..end].iter().collect()
            }
            _ => val,
        }
    }

    /// Expand `$var`, `${..}`, `$(..)`, `$((..))`, and backticks in `text`. No splitting/globbing.
    fn expand_text_str(&mut self, text: &str, _arith: bool) -> String {
        let mut f = FieldBuilder::new();
        self.expand_into(text, Kind::Dq, &mut f);
        f.finish_one()
    }

    fn expand_pattern_str(&mut self, text: &str) -> String {
        // Parse quotes inside parameter-expansion patterns without IFS splitting:
        // quoted segments escape glob metachars, unquoted segments keep them.
        let mut fb = FieldBuilder::new();
        let c: Vec<char> = text.chars().collect();
        let mut i = 0;
        let mut unq = String::new();
        while i < c.len() {
            match c[i] {
                '\'' => {
                    if !unq.is_empty() {
                        self.expand_into_mode(&unq, Kind::Unq, false, &mut fb);
                        unq.clear();
                    }
                    let mut j = i + 1;
                    while j < c.len() && c[j] != '\'' {
                        j += 1;
                    }
                    let lit: String = c[i + 1..j].iter().collect();
                    fb.push(&lit, true);
                    i = if j < c.len() { j + 1 } else { j };
                }
                '"' => {
                    if !unq.is_empty() {
                        self.expand_into_mode(&unq, Kind::Unq, false, &mut fb);
                        unq.clear();
                    }
                    let mut j = i + 1;
                    while j < c.len() && c[j] != '"' {
                        if c[j] == '\\' && j + 1 < c.len() {
                            j += 2;
                        } else if c[j] == '$' && c.get(j + 1) == Some(&'(') {
                            j = scan_balanced(&c, j + 1, '(', ')').unwrap_or(c.len());
                        } else if c[j] == '$' && c.get(j + 1) == Some(&'{') {
                            j = scan_balanced(&c, j + 1, '{', '}').unwrap_or(c.len());
                        } else {
                            j += 1;
                        }
                    }
                    let dq: String = c[i + 1..j].iter().collect();
                    self.expand_into_mode(&dq, Kind::Dq, false, &mut fb);
                    i = if j < c.len() { j + 1 } else { j };
                }
                '\\' if i + 1 < c.len() => {
                    if !unq.is_empty() {
                        self.expand_into_mode(&unq, Kind::Unq, false, &mut fb);
                        unq.clear();
                    }
                    let ch = c[i + 1];
                    if ch != '\n' {
                        fb.push(&ch.to_string(), true);
                    }
                    i += 2;
                }
                '$' if c.get(i + 1) == Some(&'(') => {
                    let end = scan_balanced(&c, i + 1, '(', ')').unwrap_or(c.len());
                    unq.extend(&c[i..end]);
                    i = end;
                }
                '$' if c.get(i + 1) == Some(&'{') => {
                    let end = scan_balanced(&c, i + 1, '{', '}').unwrap_or(c.len());
                    unq.extend(&c[i..end]);
                    i = end;
                }
                ch => {
                    unq.push(ch);
                    i += 1;
                }
            }
        }
        if !unq.is_empty() {
            self.expand_into_mode(&unq, Kind::Unq, false, &mut fb);
        }
        fb.cur.pat
    }

    fn expand_into(&mut self, text: &str, kind: Kind, fb: &mut FieldBuilder) {
        self.expand_into_mode(text, kind, true, fb);
    }

    fn expand_into_mode(&mut self, text: &str, kind: Kind, split: bool, fb: &mut FieldBuilder) {
        let c: Vec<char> = text.chars().collect();
        let mut i = 0;
        let quoted = kind == Kind::Dq;
        while i < c.len() {
            let ch = c[i];
            if ch == '\\' && quoted {
                if let Some(&n) = c.get(i + 1) {
                    if matches!(n, '$' | '`' | '"' | '\\' | '\n') {
                        if n != '\n' {
                            fb.push(&n.to_string(), true);
                        }
                        i += 2;
                        continue;
                    }
                }
                fb.push("\\", true);
                i += 1;
                continue;
            }
            if ch == '`' {
                if let Some(end) = c[i + 1..].iter().position(|&x| x == '`') {
                    let cmd: String = c[i + 1..i + 1 + end].iter().collect();
                    let out = self.command_subst(&cmd);
                    if split { fb.push_value(&out, quoted, &self.ifs()); } else { fb.push(&out, quoted); }
                    i += end + 2;
                    continue;
                }
            }
            if ch == '$' && i + 1 < c.len() {
                let n = c[i + 1];
                if n == '(' {
                    if let Some(end) = scan_balanced(&c, i + 1, '(', ')') {
                        let inner: String = c[i + 2..end - 1].iter().collect();
                        if inner.starts_with('(') && inner.ends_with(')') {
                            let expr = &inner[1..inner.len() - 1];
                            let v = self.arith(expr);
                            fb.push(&v.to_string(), true);
                        } else {
                            let out = self.command_subst(&inner);
                            if split { fb.push_value(&out, quoted, &self.ifs()); } else { fb.push(&out, quoted); }
                        }
                        i = end;
                        continue;
                    }
                }
                if n == '{' {
                    if let Some(end) = scan_balanced(&c, i + 1, '{', '}') {
                        let inner: String = c[i + 2..end - 1].iter().collect();
                        if (inner == "@" || inner == "*") && quoted {
                            fb.push_positional(&self.positional.clone());
                        } else {
                            let v = self.expand_param(&inner);
                            if split { fb.push_value(&v, quoted, &self.ifs()); } else { fb.push(&v, quoted); }
                        }
                        i = end;
                        continue;
                    }
                }
                if n == '@' && quoted {
                    fb.push_positional(&self.positional.clone());
                    i += 2;
                    continue;
                }
                if n.is_ascii_alphabetic() || n == '_' {
                    let mut j = i + 1;
                    while j < c.len() && (c[j].is_ascii_alphanumeric() || c[j] == '_') {
                        j += 1;
                    }
                    let name: String = c[i + 1..j].iter().collect();
                    let v = self.get_var(&name);
                    if split { fb.push_value(&v, quoted, &self.ifs()); } else { fb.push(&v, quoted); }
                    i = j;
                    continue;
                }
                if n.is_ascii_digit() || matches!(n, '?' | '$' | '#' | '@' | '*' | '!' | '-') {
                    let v = self.get_var(&n.to_string());
                    if split { fb.push_value(&v, quoted, &self.ifs()); } else { fb.push(&v, quoted); }
                    i += 2;
                    continue;
                }
            }
            fb.push(&ch.to_string(), quoted);
            i += 1;
        }
    }

    fn ifs(&self) -> String {
        self.vars.get("IFS").cloned().unwrap_or_else(|| " \t\n".into())
    }

    fn home(&self) -> String {
        self.vars.get("HOME").cloned().unwrap_or_else(|| "/".into())
    }

    pub fn expand_word(&mut self, w: &Word) -> Vec<String> {
        // brace expansion for simple single-segment words
        if w.len() == 1 && w[0].kind == Kind::Unq && w[0].text.contains('{') && !w[0].text.contains("${") {
            let variants = brace_expand(&w[0].text);
            if variants.len() > 1 {
                let mut out = Vec::new();
                for v in variants {
                    out.extend(self.expand_word_nobrace(&vec![Seg { text: v, kind: Kind::Unq }]));
                }
                return out;
            }
        }
        self.expand_word_nobrace(w)
    }

    fn expand_word_nobrace(&mut self, w: &Word) -> Vec<String> {
        let mut fb = FieldBuilder::new();
        for (idx, seg) in w.iter().enumerate() {
            match seg.kind {
                Kind::Sq => fb.push(&seg.text, true),
                Kind::ProcIn | Kind::ProcOut => {
                    let name = self.process_subst(&seg.text, seg.kind == Kind::ProcIn);
                    fb.push(&name, true);
                }
                Kind::Dq => {
                    fb.started = true;
                    self.expand_into(&seg.text, Kind::Dq, &mut fb);
                }
                Kind::Unq => {
                    let mut text = seg.text.clone();
                    if idx == 0 && text.starts_with('~') {
                        let end = text.find('/').unwrap_or(text.len());
                        let user = &text[1..end];
                        let home = if user.is_empty() {
                            Some(self.home())
                        } else if user == "root" {
                            Some("/root".to_string())
                        } else {
                            None
                        };
                        if let Some(h) = home {
                            text = format!("{}{}", h, &text[end..]);
                            let end2 = h.len();
                            fb.push(&text[..end2], true);
                            text = text[end2..].to_string();
                        }
                    }
                    self.expand_into(&text, Kind::Unq, &mut fb);
                }
            }
        }
        let mut out = Vec::new();
        for f in fb.into_fields() {
            if f.glob {
                let m = glob_expand(&f.pat);
                if m.is_empty() {
                    out.push(f.text);
                } else {
                    out.extend(m);
                }
            } else {
                out.push(f.text);
            }
        }
        out
    }

    pub fn expand_one(&mut self, w: &Word) -> String {
        let mut fb = FieldBuilder::new();
        for seg in w {
            match seg.kind {
                Kind::Sq => fb.push(&seg.text, true),
                Kind::ProcIn | Kind::ProcOut => {
                    let name = self.process_subst(&seg.text, seg.kind == Kind::ProcIn);
                    fb.push(&name, true);
                }
                _ => {
                    self.expand_into(&seg.text, Kind::Dq, &mut fb);
                }
            }
        }
        fb.finish_one()
    }

    fn expand_pattern(&mut self, w: &Word) -> String {
        let mut fb = FieldBuilder::new();
        for seg in w {
            match seg.kind {
                Kind::Sq => fb.push(&seg.text, true),
                Kind::Dq => {
                    fb.started = true;
                    self.expand_into_mode(&seg.text, Kind::Dq, false, &mut fb);
                }
                Kind::Unq => self.expand_into_mode(&seg.text, Kind::Unq, false, &mut fb),
                // A pattern has no use for a file: the text stands as written.
                Kind::ProcIn => fb.push(&format!("<({})", seg.text), true),
                Kind::ProcOut => fb.push(&format!(">({})", seg.text), true),
            }
        }
        fb.cur.pat
    }

    // ───────────── redirections & fds ─────────────

    fn resolve_redirs(&mut self, redirs: &[Redir]) -> Vec<(i32, RKind, String)> {
        redirs
            .iter()
            .map(|r| {
                let t = if r.kind == RKind::Here {
                    // heredoc body: expansion already encoded in kind of seg (Dq => expand)
                    self.expand_heredoc(&r.target)
                } else {
                    self.expand_one(&r.target)
                };
                (r.fd, r.kind, t)
            })
            .collect()
    }

    fn expand_heredoc(&mut self, w: &Word) -> String {
        let mut out = String::new();
        for seg in w {
            match seg.kind {
                Kind::Sq => out.push_str(&seg.text),
                _ => {
                    let mut fb = FieldBuilder::new();
                    self.expand_into(&seg.text, Kind::Dq, &mut fb);
                    out.push_str(&fb.finish_one());
                }
            }
        }
        out
    }

    fn apply_redirs(&mut self, redirs: &[(i32, RKind, String)], fds: &mut Fds) -> Result<(), String> {
        for (fd, kind, target) in redirs {
            let n = *fd as usize;
            if n > 2 {
                continue;
            }
            match kind {
                RKind::In => {
                    let f = File::open(unicode::to_os(target)).map_err(|e| format!("{}: {}", target, io_err(&e)))?;
                    fds.f[n] = Some(f.into());
                }
                RKind::Out | RKind::Append => {
                    let mut oo = OpenOptions::new();
                    oo.write(true).create(true);
                    if *kind == RKind::Append {
                        oo.append(true);
                    } else {
                        oo.truncate(true);
                    }
                    let f = oo.open(unicode::to_os(target)).map_err(|e| format!("{}: {}", target, io_err(&e)))?;
                    fds.f[n] = Some(f.into());
                }
                RKind::DupOut | RKind::DupIn => {
                    if target == "-" {
                        let f = File::open("/dev/null").map_err(|e| e.to_string())?;
                        fds.f[n] = Some(f.into());
                        continue;
                    }
                    let m: usize = target.parse().map_err(|_| format!("{}: ambiguous redirect", target))?;
                    if m > 2 {
                        return Err(format!("{}: Bad file descriptor", m));
                    }
                    let dup = match &fds.f[m] {
                        Some(o) => o.try_clone().map_err(|e| e.to_string())?,
                        None => {
                            let r = unsafe { libc::dup(m as i32) };
                            if r < 0 {
                                return Err(format!("{}: Bad file descriptor", m));
                            }
                            unsafe { OwnedFd::from_raw_fd(r) }
                        }
                    };
                    fds.f[n] = Some(dup);
                }
                RKind::Here | RKind::HereStr => {
                    let body = if *kind == RKind::HereStr { format!("{}\n", target) } else { target.clone() };
                    let (r, mut w) = std::io::pipe().map_err(|e| e.to_string())?;
                    if body.len() <= 60000 {
                        let _ = w.write_all(body.as_bytes());
                        drop(w);
                        fds.f[n] = Some(r.into());
                    } else {
                        let path = format!("/tmp/.moolux-here-{}", std::process::id());
                        fs::write(&path, body.as_bytes()).map_err(|e| e.to_string())?;
                        let f = File::open(&path).map_err(|e| e.to_string())?;
                        let _ = fs::remove_file(&path);
                        fds.f[n] = Some(f.into());
                    }
                }
            }
        }
        Ok(())
    }

    fn with_redirected<R>(&mut self, fds: Fds, f: impl FnOnce(&mut Self) -> R) -> R {
        let mut saved = [-1i32; 3];
        for n in 0..3usize {
            if let Some(fd) = &fds.f[n] {
                let _ = io::stdout().flush();
                unsafe {
                    saved[n] = libc::dup(n as i32);
                    libc::dup2(fd.as_raw_fd(), n as i32);
                }
            }
        }
        let r = f(self);
        let _ = io::stdout().flush();
        for n in 0..3usize {
            if saved[n] >= 0 {
                unsafe {
                    libc::dup2(saved[n], n as i32);
                    libc::close(saved[n]);
                }
            }
        }
        r
    }

    // ───────────── running ─────────────

    pub fn run_str(&mut self, src: &str) -> i32 {
        match self.parse(src) {
            Ok(node) => {
                let st = self.run_node(&node);
                self.status = st;
                st
            }
            Err(ParseErr::Incomplete) => {
                eprintln!("{}: syntax error: unexpected end of input", self.argv0);
                self.status = 2;
                2
            }
            Err(ParseErr::Syntax(m)) => {
                eprintln!("{}: {}", self.argv0, m);
                self.status = 2;
                2
            }
        }
    }

    pub fn parse(&self, src: &str) -> Result<Node, ParseErr> {
        let toks = lex(src)?;
        Parser::new(toks).parse_program()
    }

    fn trace(&self, argv: &[String]) {
        if self.xtrace {
            eprintln!("+ {}", argv.join(" "));
        }
    }

    /// Forget a pending Ctrl+C before running the next command line.
    pub fn clear_interrupt(&mut self) {
        INTERRUPTED.store(false, Ordering::SeqCst);
        if self.flow == Flow::Interrupt {
            self.flow = Flow::None;
        }
    }

    pub fn run_node(&mut self, node: &Node) -> i32 {
        if self.interactive && INTERRUPTED.load(Ordering::SeqCst) {
            self.flow = Flow::Interrupt;
            self.status = 130;
        }
        if self.flow != Flow::None {
            return self.status;
        }
        let substitutions = self.procsubs.len();
        let st = match node {
            Node::Simple(sc) => self.run_simple(sc),
            Node::Pipeline(neg, cmds) => {
                let s = if cmds.len() == 1 { self.run_node(&cmds[0]) } else { self.run_pipeline(cmds) };
                if *neg {
                    if s == 0 {
                        1
                    } else {
                        0
                    }
                } else {
                    s
                }
            }
            Node::AndOr(first, rest) => {
                let mut s = self.run_node(first);
                for (op, n) in rest {
                    if self.flow != Flow::None {
                        break;
                    }
                    match op {
                        AoOp::And => {
                            if s == 0 {
                                s = self.run_node(n);
                            }
                        }
                        AoOp::Or => {
                            if s != 0 {
                                s = self.run_node(n);
                            }
                        }
                    }
                }
                s
            }
            Node::List(items) => {
                let mut s = 0;
                for (n, bg) in items {
                    s = if *bg { self.run_background(n) } else { self.run_node(n) };
                    self.status = s;
                    if self.flow != Flow::None {
                        break;
                    }
                    if self.errexit && s != 0 && !matches!(n, Node::AndOr(..) | Node::If(..) | Node::While(..)) {
                        self.flow = Flow::Exit(s);
                        break;
                    }
                }
                s
            }
            Node::If(conds, else_b) => {
                let mut result = None;
                for (c, b) in conds {
                    let cs = self.run_node(c);
                    if self.flow != Flow::None {
                        return self.status;
                    }
                    if cs == 0 {
                        result = Some(self.run_node(b));
                        break;
                    }
                }
                match result {
                    Some(s) => s,
                    None => match else_b {
                        Some(b) => self.run_node(b),
                        None => 0,
                    },
                }
            }
            Node::While(cond, body, until) => {
                let mut s = 0;
                loop {
                    let cs = self.run_node(cond);
                    if self.flow != Flow::None {
                        break;
                    }
                    if (cs == 0) == *until {
                        break;
                    }
                    s = self.run_node(body);
                    if self.loop_flow() {
                        break;
                    }
                }
                s
            }
            Node::For(var, items, body) => {
                let list: Vec<String> = match items {
                    Some(ws) => {
                        let mut v = Vec::new();
                        for w in ws {
                            v.extend(self.expand_word(w));
                        }
                        v
                    }
                    None => self.positional.clone(),
                };
                let mut s = 0;
                for item in list {
                    self.set_var(var, item);
                    s = self.run_node(body);
                    if self.loop_flow() {
                        break;
                    }
                }
                s
            }
            Node::Case(w, arms) => {
                let word = self.expand_one(w);
                let mut s = 0;
                'arms: for (pats, body) in arms {
                    for p in pats {
                        let pat = self.expand_pattern(p);
                        if glob_match(&pat, &word) {
                            s = self.run_node(body);
                            break 'arms;
                        }
                    }
                }
                s
            }
            Node::Group(b) => self.run_node(b),
            Node::Subshell(b) => {
                let saved_vars = self.vars.clone();
                let saved_exp = self.exported.clone();
                let saved_pos = self.positional.clone();
                let cwd = std::env::current_dir().ok();
                let process = builtins::ProcessState::save();
                let s = self.run_node(b);
                process.restore();
                if let Flow::Exit(_) = self.flow {
                    self.flow = Flow::None;
                }
                self.vars = saved_vars;
                self.exported = saved_exp;
                self.positional = saved_pos;
                if let Some(c) = cwd {
                    let _ = std::env::set_current_dir(c);
                }
                s
            }
            Node::FuncDef(name, body) => {
                self.funcs.insert(name.clone(), body.clone());
                0
            }
            Node::Redirected(inner, redirs) => {
                let resolved = self.resolve_redirs(redirs);
                let mut fds = Fds::default();
                if let Err(e) = self.apply_redirs(&resolved, &mut fds) {
                    eprintln!("{}: {}", self.argv0, e);
                    return 1;
                }
                self.with_redirected(fds, |s| s.run_node(inner))
            }
        };
        self.procsubs.truncate(substitutions);
        // Not waited for: `true <(sleep 60)` does not take a minute.
        // SAFETY: WNOHANG on our own children.
        self.procsub_pids.retain(|&pid| unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) } == 0);
        self.status = st;
        st
    }

    /// Returns true if the enclosing loop must stop.
    fn loop_flow(&mut self) -> bool {
        match self.flow {
            Flow::None => false,
            Flow::Break(n) => {
                self.flow = if n > 1 { Flow::Break(n - 1) } else { Flow::None };
                true
            }
            Flow::Continue(n) => {
                if n > 1 {
                    self.flow = Flow::Continue(n - 1);
                    true
                } else {
                    self.flow = Flow::None;
                    false
                }
            }
            _ => true,
        }
    }

    fn prepare(&mut self, sc: &SimpleCmd) -> Result<Prepared, i32> {
        let mut argv: Vec<String> = Vec::new();
        for w in &sc.words {
            argv.extend(self.expand_word(w));
        }
        // alias expansion on the command word
        let mut depth = 0;
        while depth < 8 {
            let first_literal = sc.words.first().map(|w| w.len() == 1 && w[0].kind == Kind::Unq).unwrap_or(false);
            if !first_literal || argv.is_empty() {
                break;
            }
            let Some(val) = self.aliases.get(&argv[0]).cloned() else { break };
            let rest: Vec<String> = argv.drain(1..).collect();
            let Ok(toks) = lex(&val) else { break };
            let mut newv = Vec::new();
            for t in toks {
                if let Tok::Word(w) = t {
                    newv.extend(self.expand_word(&w));
                }
            }
            newv.extend(rest);
            if newv.first() == argv.first() {
                argv = newv;
                break;
            }
            argv = newv;
            depth += 1;
            if !self.aliases.contains_key(&argv[0]) {
                break;
            }
        }
        let mut envs = Vec::new();
        for (n, w) in &sc.assigns {
            let v = self.expand_one(w);
            envs.push((n.clone(), v));
        }
        let redirs = self.resolve_redirs(&sc.redirs);
        let _ = &mut argv;
        Ok(Prepared { argv, envs, redirs })
    }

    fn run_simple(&mut self, sc: &SimpleCmd) -> i32 {
        let p = match self.prepare(sc) {
            Ok(p) => p,
            Err(c) => return c,
        };
        if p.argv.is_empty() {
            for (n, v) in &p.envs {
                self.set_var(n, v.clone());
            }
            if !p.redirs.is_empty() {
                let mut fds = Fds::default();
                if let Err(e) = self.apply_redirs(&p.redirs, &mut fds) {
                    eprintln!("{}: {}", self.argv0, e);
                    return 1;
                }
            }
            return self.status_after_assign();
        }
        self.trace(&p.argv);
        let mut fds = Fds::default();
        if let Err(e) = self.apply_redirs(&p.redirs, &mut fds) {
            eprintln!("{}: {}", self.argv0, e);
            return 1;
        }
        self.exec_prepared(&p, fds)
    }

    fn status_after_assign(&self) -> i32 {
        0
    }

    fn exec_prepared(&mut self, p: &Prepared, fds: Fds) -> i32 {
        let name = p.argv[0].as_str();
        let args = &p.argv[1..];
        if let Some(body) = self.funcs.get(name).cloned() {
            let saved_pos = std::mem::replace(&mut self.positional, args.to_vec());
            self.locals.push(HashMap::new());
            for (n, v) in &p.envs {
                self.set_var(n, v.clone());
            }
            self.depth += 1;
            let s = if self.depth > 200 {
                eprintln!("sh: {}: maximum function nesting exceeded", name);
                1
            } else {
                self.with_redirected(fds, |s| s.run_node(&body))
            };
            self.depth -= 1;
            if let Some(l) = self.locals.pop() {
                for (k, v) in l {
                    match v {
                        Some(v) => {
                            self.vars.insert(k, v);
                        }
                        None => {
                            self.vars.remove(&k);
                        }
                    }
                }
            }
            self.positional = saved_pos;
            let s = if let Flow::Return(c) = self.flow {
                self.flow = Flow::None;
                c
            } else {
                s
            };
            return s;
        }
        if STATEFUL.contains(&name) {
            let saved: Vec<(String, Option<String>)> = p.envs.iter().map(|(n, _)| (n.clone(), self.vars.get(n).cloned())).collect();
            for (n, v) in &p.envs {
                self.set_var(n, v.clone());
            }
            let name_owned = name.to_string();
            let args_owned = args.to_vec();
            let r = self.with_redirected(fds, |s| s.run_builtin(&name_owned, &args_owned));
            for (n, old) in saved {
                match old {
                    Some(v) => {
                        self.vars.insert(n, v);
                    }
                    None => {
                        self.vars.remove(&n);
                    }
                }
            }
            return r;
        }
        if PURE.contains(&name) {
            let name_owned = name.to_string();
            let args_owned = args.to_vec();
            return self.with_redirected(fds, |_| applets::run(&name_owned, &args_owned).unwrap_or(127));
        }
        // external command or multi-call applet
        match self.spawn_external(&p.argv, &p.envs, fds, false) {
            Ok(mut child) => match child.wait() {
                Ok(st) => status_of(st),
                Err(_) => 1,
            },
            Err(code) => code,
        }
    }

    pub fn find_in_path(&self, name: &str) -> Option<PathBuf> {
        if name.contains('/') {
            let p = PathBuf::from(name);
            return if p.is_file() { Some(p) } else { None };
        }
        let path = self.vars.get("PATH").cloned().unwrap_or_else(|| "/bin:/sbin".into());
        for dir in path.split(':') {
            let d = if dir.is_empty() { "." } else { dir };
            let p = Path::new(d).join(name);
            if let Ok(m) = fs::metadata(&p) {
                use std::os::unix::fs::PermissionsExt;
                if m.is_file() && m.permissions().mode() & 0o111 != 0 {
                    return Some(p);
                }
            }
        }
        None
    }

    fn spawn_external(&mut self, argv: &[String], envs: &[(String, String)], fds: Fds, background: bool) -> Result<Child, i32> {
        let name = &argv[0];
        let (prog, arg0): (PathBuf, String) = if name.contains('/') {
            if !Path::new(name).exists() {
                eprintln!("{}: {}: No such file or directory", self.argv0, name);
                return Err(127);
            }
            (PathBuf::from(name), name.clone())
        } else if let Some(p) = self.find_in_path(name) {
            (p, name.clone())
        } else if applets::is_applet(name) {
            (self_exe(), name.clone())
        } else {
            eprintln!("{}: {}: not found", self.argv0, name);
            return Err(127);
        };
        let env = self.child_env(envs);
        let build = |prog: &Path, arg0: &str, rest: &[String], fds_in: [Option<OwnedFd>; 3]| {
            let mut cmd = Command::new(prog);
            // Names with invalid UTF-8 go out as the bytes they came in as.
            cmd.arg0(unicode::to_os(arg0)).args(rest.iter().map(|a| unicode::to_os(a))).env_clear().envs(env.iter().cloned());
            let [i, o, e] = fds_in;
            if let Some(f) = i {
                cmd.stdin(Stdio::from(f));
            }
            if let Some(f) = o {
                cmd.stdout(Stdio::from(f));
            }
            if let Some(f) = e {
                cmd.stderr(Stdio::from(f));
            }
            if background {
                cmd.process_group(0);
            }
            unsafe {
                cmd.pre_exec(|| {
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                    libc::signal(libc::SIGTSTP, libc::SIG_DFL);
                    libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                    Ok(())
                });
            }
            cmd.spawn()
        };
        let rest = &argv[1..];
        let dup_fds = |f: &Fds| -> [Option<OwnedFd>; 3] { [f.f[0].as_ref().and_then(|o| o.try_clone().ok()), f.f[1].as_ref().and_then(|o| o.try_clone().ok()), f.f[2].as_ref().and_then(|o| o.try_clone().ok())] };
        let _ = io::stdout().flush();
        match build(&prog, &arg0, rest, dup_fds(&fds)) {
            Ok(c) => Ok(c),
            Err(e) if e.raw_os_error() == Some(libc::ENOEXEC) => {
                let mut a = vec![prog.display().to_string()];
                a.extend(rest.iter().cloned());
                build(&self_exe(), "sh", &a, dup_fds(&fds)).map_err(|e| {
                    eprintln!("{}: {}: {}", self.argv0, name, io_err(&e));
                    126
                })
            }
            Err(e) => {
                eprintln!("{}: {}: {}", self.argv0, name, io_err(&e));
                Err(if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 })
            }
        }
    }

    fn add_job(&mut self, child: Proc, cmd: String) {
        let id = self.next_job;
        self.next_job += 1;
        self.last_bg = child.id();
        if self.interactive {
            eprintln!("[{}] {}", id, child.id());
        }
        self.jobs.push(Job { id, child, cmd });
    }

    fn run_background(&mut self, node: &Node) -> i32 {
        let mut fds = Fds::default();
        if let Ok(f) = File::open("/dev/null") {
            fds.f[0] = Some(f.into());
        }
        if let Node::Simple(sc) = node {
            let Ok(p) = self.prepare(sc) else { return 1 };
            let external = p.argv.first().is_some_and(|a| {
                !STATEFUL.contains(&a.as_str()) && !self.funcs.contains_key(a)
            });
            if external {
                if let Err(e) = self.apply_redirs(&p.redirs, &mut fds) {
                    eprintln!("{}: {}", self.argv0, e);
                    return 1;
                }
                return match self.spawn_external(&p.argv, &p.envs, fds, true) {
                    Ok(child) => {
                        self.add_job(Proc::Child(child), p.argv.join(" "));
                        0
                    }
                    Err(code) => code,
                };
            }
        }
        match self.fork_run(fds, None, true, |s| s.run_node(node)) {
            Ok(pid) => {
                self.add_job(Proc::Pid(pid), "(shell job)".into());
                0
            }
            Err(e) => {
                eprintln!("{}: {}", self.argv0, e);
                1
            }
        }
    }

    pub fn reap_jobs(&mut self) {
        let mut done = Vec::new();
        for (i, j) in self.jobs.iter_mut().enumerate() {
            if let Some(st) = j.child.try_wait() {
                done.push((i, st));
            }
        }
        for (i, st) in done.into_iter().rev() {
            let j = self.jobs.remove(i);
            if self.interactive {
                eprintln!("[{}]+  {}  {}", j.id, if st == 0 { "Done".to_string() } else { format!("Exit {}", st) }, j.cmd);
            }
        }
    }

    /// Start one pipeline stage; external commands are spawned, anything else is forked.
    fn start_stage(&mut self, node: &Node, mut fds: Fds, close: Option<i32>) -> Result<Proc, i32> {
        let fail = |sh: &Shell, e: String| {
            eprintln!("{}: {}", sh.argv0, e);
            1
        };
        let prepared = match node {
            Node::Simple(sc) => Some(self.prepare(sc)?),
            _ => None,
        };
        match prepared.filter(|p| !p.argv.is_empty()) {
            Some(p) => {
                self.trace(&p.argv);
                self.apply_redirs(&p.redirs, &mut fds)
                    .map_err(|e| fail(self, e))?;
                let name = p.argv[0].as_str();
                if !STATEFUL.contains(&name) && !self.funcs.contains_key(name) {
                    return self
                        .spawn_external(&p.argv, &p.envs, fds, false)
                        .map(Proc::Child);
                }
                self.fork_run(fds, close, false, |s| s.exec_prepared(&p, Fds::default()))
                    .map(Proc::Pid)
                    .map_err(|e| fail(self, e))
            }
            None => self
                .fork_run(fds, close, false, |s| s.run_node(node))
                .map(Proc::Pid)
                .map_err(|e| fail(self, e)),
        }
    }

    fn run_pipeline(&mut self, cmds: &[Node]) -> i32 {
        let mut procs = Vec::new();
        let mut prev_read: Option<OwnedFd> = None;
        let mut status = 0;
        for (i, node) in cmds.iter().enumerate() {
            let last = i + 1 == cmds.len();
            let mut fds = Fds::default();
            fds.f[0] = prev_read.take();
            if !last {
                match std::io::pipe() {
                    Ok((r, w)) => {
                        fds.f[1] = Some(w.into());
                        prev_read = Some(r.into());
                    }
                    Err(e) => {
                        eprintln!("{}: pipe: {}", self.argv0, e);
                        status = 1;
                        break;
                    }
                }
            }
            let close = prev_read.as_ref().map(|f| f.as_raw_fd());
            match self.start_stage(node, fds, close) {
                Ok(p) => procs.push((last, p)),
                Err(code) if last => status = code,
                Err(_) => {}
            }
        }
        drop(prev_read);
        for (last, mut p) in procs {
            let st = p.wait();
            if last {
                status = st;
            }
        }
        status
    }

    // ───────────── builtins ─────────────

    fn run_builtin(&mut self, name: &str, args: &[String]) -> i32 {
        match name {
            ":" | "readonly" | "getopts" => 0,
            "hash" => self.builtin_hash(args),
            "umask" => self.builtin_umask(args),
            "ulimit" => self.builtin_ulimit(args),
            "times" => self.builtin_times(),
            "cd" => {
                let target = match args.first().map(String::as_str) {
                    None => self.home(),
                    Some("-") => self.vars.get("OLDPWD").cloned().unwrap_or_else(|| self.home()),
                    Some(t) => t.to_string(),
                };
                let old = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
                match std::env::set_current_dir(unicode::to_os(&target)) {
                    Ok(()) => {
                        if args.first().map(String::as_str) == Some("-") {
                            println!("{}", target);
                        }
                        let new = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or(target);
                        self.set_var("OLDPWD", old);
                        self.exported.insert("OLDPWD".into());
                        self.set_var("PWD", new);
                        0
                    }
                    Err(e) => {
                        eprintln!("cd: {}: {}", target, io_err(&e));
                        1
                    }
                }
            }
            "export" => {
                if args.is_empty() || args == ["-p"] {
                    let mut names: Vec<&String> = self.exported.iter().collect();
                    names.sort();
                    for n in names {
                        if let Some(v) = self.vars.get(n.as_str()) {
                            println!("export {}=\"{}\"", n, v);
                        }
                    }
                    return 0;
                }
                for a in args {
                    if let Some((k, v)) = a.split_once('=') {
                        self.set_var(k, v.to_string());
                        self.exported.insert(k.to_string());
                    } else {
                        self.exported.insert(a.clone());
                    }
                }
                0
            }
            "unset" => {
                for a in args {
                    if a == "-f" || a == "-v" {
                        continue;
                    }
                    self.vars.remove(a);
                    self.exported.remove(a);
                    self.funcs.remove(a);
                }
                0
            }
            "local" => {
                for a in args {
                    let (k, v) = match a.split_once('=') {
                        Some((k, v)) => (k.to_string(), Some(v.to_string())),
                        None => (a.clone(), None),
                    };
                    let old = self.vars.get(&k).cloned();
                    if let Some(l) = self.locals.last_mut() {
                        l.entry(k.clone()).or_insert(old);
                    }
                    match v {
                        Some(v) => {
                            self.vars.insert(k, v);
                        }
                        None => {
                            self.vars.insert(k, String::new());
                        }
                    }
                }
                0
            }
            "set" => {
                if args.is_empty() {
                    let mut ks: Vec<&String> = self.vars.keys().collect();
                    ks.sort();
                    for k in ks {
                        println!("{}='{}'", k, self.vars[k]);
                    }
                    return 0;
                }
                let mut i = 0;
                while i < args.len() {
                    let a = &args[i];
                    if a == "--" {
                        self.positional = args[i + 1..].to_vec();
                        return 0;
                    }
                    if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
                        let on = a.starts_with('-');
                        for ch in a[1..].chars() {
                            match ch {
                                'e' => self.errexit = on,
                                'x' => self.xtrace = on,
                                _ => {}
                            }
                        }
                        i += 1;
                    } else {
                        self.positional = args[i..].to_vec();
                        return 0;
                    }
                }
                0
            }
            "shift" => {
                let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(1);
                if n > self.positional.len() {
                    return 1;
                }
                self.positional.drain(..n);
                0
            }
            "alias" => {
                if args.is_empty() {
                    let mut v: Vec<_> = self.aliases.iter().collect();
                    v.sort();
                    for (k, val) in v {
                        println!("alias {}='{}'", k, val);
                    }
                    return 0;
                }
                let mut rc = 0;
                for a in args {
                    if let Some((k, v)) = a.split_once('=') {
                        self.aliases.insert(k.to_string(), v.to_string());
                    } else if let Some(v) = self.aliases.get(a) {
                        println!("alias {}='{}'", a, v);
                    } else {
                        eprintln!("alias: {}: not found", a);
                        rc = 1;
                    }
                }
                rc
            }
            "unalias" => {
                if args.first().map(String::as_str) == Some("-a") {
                    self.aliases.clear();
                } else {
                    for a in args {
                        self.aliases.remove(a);
                    }
                }
                0
            }
            "exit" | "logout" => {
                let code = args.first().and_then(|s| s.parse().ok()).unwrap_or(self.status);
                self.flow = Flow::Exit(code);
                code
            }
            "return" => {
                let code = args.first().and_then(|s| s.parse().ok()).unwrap_or(self.status);
                self.flow = Flow::Return(code);
                code
            }
            "break" => {
                self.flow = Flow::Break(args.first().and_then(|s| s.parse().ok()).unwrap_or(1));
                0
            }
            "continue" => {
                self.flow = Flow::Continue(args.first().and_then(|s| s.parse().ok()).unwrap_or(1));
                0
            }
            "source" | "." => {
                let Some(file) = args.first() else {
                    eprintln!("{}: filename argument required", name);
                    return 2;
                };
                let path = if file.contains('/') { Some(PathBuf::from(file)) } else { self.find_in_path(file).or_else(|| Some(PathBuf::from(file))) };
                match fs::read_to_string(path.unwrap()) {
                    Ok(src) => {
                        let saved = if args.len() > 1 { Some(std::mem::replace(&mut self.positional, args[1..].to_vec())) } else { None };
                        let s = self.run_str(&src);
                        if let Flow::Return(c) = self.flow {
                            self.flow = Flow::None;
                            if let Some(p) = saved {
                                self.positional = p;
                            }
                            return c;
                        }
                        if let Some(p) = saved {
                            self.positional = p;
                        }
                        s
                    }
                    Err(e) => {
                        eprintln!("{}: {}: {}", name, file, io_err(&e));
                        1
                    }
                }
            }
            "eval" => {
                let src = args.join(" ");
                self.run_str(&src)
            }
            "read" => self.builtin_read(args),
            "history" => {
                if args.first().map(String::as_str) == Some("-c") {
                    self.history.clear();
                    return 0;
                }
                for (i, h) in self.history.iter().enumerate() {
                    println!("{:>5}  {}", i + 1, h);
                }
                0
            }
            "jobs" => {
                for j in &self.jobs {
                    println!("[{}]+  Running   {}", j.id, j.cmd);
                }
                0
            }
            "wait" => {
                if let Some(a) = args.first() {
                    let pid: i32 = a.trim_start_matches('%').parse().unwrap_or(0);
                    if let Some(i) = self.jobs.iter().position(|j| j.child.id() == pid || j.id as i32 == pid) {
                        let mut j = self.jobs.remove(i);
                        return j.child.wait();
                    }
                    return 127;
                }
                let mut last = 0;
                while let Some(mut j) = self.jobs.pop() {
                    last = j.child.wait();
                }
                last
            }
            "fg" => {
                let idx = match args.first() {
                    Some(a) => {
                        let id: usize = a.trim_start_matches('%').parse().unwrap_or(0);
                        self.jobs.iter().position(|j| j.id == id)
                    }
                    None => self.jobs.len().checked_sub(1),
                };
                match idx {
                    Some(i) => {
                        let mut j = self.jobs.remove(i);
                        println!("{}", j.cmd);
                        j.child.wait()
                    }
                    None => {
                        eprintln!("fg: no current job");
                        1
                    }
                }
            }
            "bg" => 0,
            "trap" => {
                if args.len() >= 2 && (args[1..].iter().any(|s| s == "EXIT" || s == "0")) {
                    self.exit_trap = Some(args[0].clone());
                }
                0
            }
            "type" => self.builtin_type(args),
            "command" => self.builtin_command(args),
            "time" => {
                if args.is_empty() {
                    return 0;
                }
                let start = std::time::Instant::now();
                let p = Prepared { argv: args.to_vec(), envs: vec![], redirs: vec![] };
                let r = self.exec_prepared(&p, Fds::default());
                let d = start.elapsed();
                eprintln!("\nreal\t{}m{:.3}s\nuser\t0m0.000s\nsys\t0m0.000s", d.as_secs() / 60, (d.as_secs() % 60) as f64 + d.subsec_millis() as f64 / 1000.0);
                r
            }
            "exec" => {
                if args.is_empty() {
                    return 0;
                }
                let env = self.child_env(&[]);
                let name_ = &args[0];
                let prog = self.find_in_path(name_).unwrap_or_else(|| if applets::is_applet(name_) { self_exe() } else { PathBuf::from(name_) });
                let e = Command::new(prog).arg0(unicode::to_os(name_)).args(args[1..].iter().map(|a| unicode::to_os(a))).env_clear().envs(env).exec();
                eprintln!("exec: {}: {}", name_, io_err(&e));
                126
            }
            "help" => {
                if args.is_empty() {
                    crate::print_help();
                    0
                } else {
                    crate::help_pages::man(args)
                }
            }
            _ => 127,
        }
    }

    fn builtin_read(&mut self, args: &[String]) -> i32 {
        let mut vars: Vec<&String> = Vec::new();
        let mut prompt = None;
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "-r" | "-s" => {}
                "-p" => {
                    prompt = args.get(i + 1).cloned();
                    i += 1;
                }
                _ => vars.push(&args[i]),
            }
            i += 1;
        }
        if let Some(p) = prompt {
            eprint!("{}", p);
            let _ = io::stderr().flush();
        }
        let mut line = Vec::new();
        let mut b = [0u8; 1];
        let mut eof = false;
        loop {
            match rustix::io::read(rustix::stdio::stdin(), &mut b) {
                Ok(0) | Err(_) => {
                    eof = true;
                    break;
                }
                Ok(_) => {
                    if b[0] == b'\n' {
                        break;
                    }
                    line.push(b[0]);
                }
            }
        }
        let text = unicode::from_bytes(&line);
        let names: Vec<String> = if vars.is_empty() { vec!["REPLY".to_string()] } else { vars.iter().map(|s| s.to_string()).collect() };
        if vars.is_empty() {
            self.set_var("REPLY", text);
        } else {
            let mut rest = text.trim_start().to_string();
            for (idx, n) in names.iter().enumerate() {
                if idx + 1 == names.len() {
                    self.set_var(n, rest.trim_end().to_string());
                } else {
                    let (a, b2) = match rest.find(char::is_whitespace) {
                        Some(p) => (rest[..p].to_string(), rest[p..].trim_start().to_string()),
                        None => (rest.clone(), String::new()),
                    };
                    self.set_var(n, a);
                    rest = b2;
                }
            }
        }
        if eof && line.is_empty() {
            1
        } else {
            0
        }
    }

    // ───────────── interactive helpers ─────────────

    pub fn prompt(&mut self, ps2: bool) -> String {
        let raw = self.vars.get(if ps2 { "PS2" } else { "PS1" }).cloned().unwrap_or_else(|| if ps2 { "> ".into() } else { "$ ".into() });
        let mut out = String::new();
        let c: Vec<char> = raw.chars().collect();
        let mut i = 0;
        while i < c.len() {
            if c[i] == '\\' && i + 1 < c.len() {
                i += 1;
                match c[i] {
                    'u' => out.push_str(&self.vars.get("USER").cloned().unwrap_or_else(|| "root".into())),
                    'h' => out.push_str(&self.vars.get("HOSTNAME").cloned().unwrap_or_default().split('.').next().unwrap_or("").to_string()),
                    'H' => out.push_str(&self.vars.get("HOSTNAME").cloned().unwrap_or_default()),
                    'w' | 'W' => {
                        let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_else(|_| "?".into());
                        let home = self.home();
                        let mut shown = if cwd == home { "~".to_string() } else if home != "/" && cwd.starts_with(&format!("{}/", home)) { format!("~{}", &cwd[home.len()..]) } else { cwd };
                        if c[i] == 'W' && shown != "/" && shown != "~" {
                            shown = shown.rsplit('/').next().unwrap_or("").to_string();
                        }
                        out.push_str(&shown);
                    }
                    '$' => out.push(if unsafe { libc::geteuid() } == 0 { '#' } else { '$' }),
                    'n' => out.push('\n'),
                    't' | 'T' | 'A' | '@' => {
                        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                        out.push_str(&format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60));
                    }
                    '\\' => out.push('\\'),
                    'e' => out.push('\x1b'),
                    '[' | ']' => {}
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(c[i]);
            }
            i += 1;
        }
        out
    }

    /// Where this shell keeps its history between runs.
    pub fn history_file(&self) -> std::path::PathBuf {
        crate::history::path(self.vars.get("HISTFILE").map(String::as_str), self.vars.get("HOME").map(String::as_str))
    }

    /// For a shell with a person at the keyboard: the history of the shells before it, the
    /// sizes, and the usual `ll`/`la`/`l` (an alias already made by a profile stays).
    pub fn init_interactive(&mut self) {
        self.set_var("HISTSIZE", crate::history::SIZE.to_string());
        self.set_var("HISTFILESIZE", crate::history::FILE_SIZE.to_string());
        self.history = crate::history::load(&self.history_file());
        for (name, value) in [("ll", "ls -alF"), ("la", "ls -A"), ("l", "ls -CF")] {
            self.aliases.entry(name.to_string()).or_insert_with(|| value.to_string());
        }
    }

    pub fn init_login(&mut self) {
        // Source /etc/profile and ~/.profile / ~/.shrc for interactive shells.
        for f in ["/etc/profile", "/root/.profile", "/root/.shrc"] {
            if let Ok(src) = fs::read_to_string(f) {
                self.run_str(&src);
                self.flow = Flow::None;
            }
        }
    }
}

fn io_err(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "No such file or directory".into(),
        io::ErrorKind::PermissionDenied => "Permission denied".into(),
        io::ErrorKind::AlreadyExists => "File exists".into(),
        _ => {
            let s = e.to_string();
            match s.find(" (os error") {
                Some(p) => s[..p].to_string(),
                None => s,
            }
        }
    }
}

#[cfg(test)]
mod brace_tests {
    use super::brace_expand;

    #[test]
    fn a_huge_brace_range_stays_as_written() {
        assert_eq!(brace_expand("x{1..9999999999999}"), vec!["x{1..9999999999999}".to_string()]);
        assert_eq!(brace_expand("{-9223372036854775808..9223372036854775807}").len(), 1);
        assert_eq!(brace_expand("a{1..3}"), vec!["a1", "a2", "a3"]);
        assert_eq!(brace_expand("{03..05}"), vec!["03", "04", "05"]);
    }

    #[test]
    fn param_pattern_quotes_and_newlines_do_not_loop() {
        let mut sh = super::Shell::new(false);
        let script = r#"
newline='
'
left="/data/home/moodjair${newline}/opt${newline}"
out=""
n=0
while [ -n "$left" ]; do
  n=$((n + 1))
  [ "$n" -gt 10 ] && break
  k="${left%%"$newline"*}"
  left="${left#*"$newline"}"
  out="${out}[$k]"
done
keep="${newline}/${newline}/data/home/moodjair${newline}"
case "$keep" in
  *"$newline/data/home/moodjair$newline"*) hit=yes;;
  *) hit=no;;
esac
program="/data/home/moodjair/.claude/rm-guard/rm"
own="/data/home/moodjair/.claude/rm-guard"
stripped="${program#"$own"/}"
"#;
        sh.run_str(script);
        assert_eq!(sh.get_var("n"), "2");
        assert_eq!(sh.get_var("out"), "[/data/home/moodjair][/opt]");
        assert_eq!(sh.get_var("hit"), "yes");
        assert_eq!(sh.get_var("stripped"), "rm");
    }
}
