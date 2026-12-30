//! `umask`, `ulimit`, `times`, `type`, `command` and `hash`, as bash has them.

use super::*;

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do", "done",
    "in", "function", "time", "{", "}", "!", "[[", "]]", "coproc",
];

/// Option letter, resource, bytes (or items) in one unit, description, unit shown by `-a`.
const LIMITS: &[(char, i32, u64, &str, &str)] = &[
    ('c', libc::RLIMIT_CORE as i32, 1024, "core file size", "blocks"),
    ('d', libc::RLIMIT_DATA as i32, 1024, "data seg size", "kbytes"),
    ('e', libc::RLIMIT_NICE as i32, 1, "scheduling priority", ""),
    ('f', libc::RLIMIT_FSIZE as i32, 1024, "file size", "blocks"),
    ('i', libc::RLIMIT_SIGPENDING as i32, 1, "pending signals", ""),
    ('l', libc::RLIMIT_MEMLOCK as i32, 1024, "max locked memory", "kbytes"),
    ('m', libc::RLIMIT_RSS as i32, 1024, "max memory size", "kbytes"),
    ('n', libc::RLIMIT_NOFILE as i32, 1, "open files", ""),
    // The pipe buffer is fixed: it is shown, not set.
    ('p', -1, 512, "pipe size", "512 bytes"),
    ('q', libc::RLIMIT_MSGQUEUE as i32, 1, "POSIX message queues", "bytes"),
    ('r', libc::RLIMIT_RTPRIO as i32, 1, "real-time priority", ""),
    ('s', libc::RLIMIT_STACK as i32, 1024, "stack size", "kbytes"),
    ('t', libc::RLIMIT_CPU as i32, 1, "cpu time", "seconds"),
    ('u', libc::RLIMIT_NPROC as i32, 1, "max user processes", ""),
    ('v', libc::RLIMIT_AS as i32, 1024, "virtual memory", "kbytes"),
    ('x', libc::RLIMIT_LOCKS as i32, 1, "file locks", ""),
];

fn get_limit(resource: i32) -> libc::rlimit {
    // SAFETY: getrlimit fills the struct it is given.
    unsafe {
        let mut l: libc::rlimit = std::mem::zeroed();
        libc::getrlimit(resource as _, &mut l);
        l
    }
}

fn set_limit(resource: i32, l: &libc::rlimit) -> io::Result<()> {
    // SAFETY: setrlimit only reads the struct.
    if unsafe { libc::setrlimit(resource as _, l) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn current_umask() -> u32 {
    // SAFETY: umask has no memory-safety preconditions; the old mask is put back.
    unsafe {
        let old = libc::umask(0);
        libc::umask(old);
        old as u32
    }
}

/// What a `( ... )` subshell must put back, as it runs in this process.
pub(super) struct ProcessState {
    umask: u32,
    limits: Vec<(i32, libc::rlimit)>,
}

impl ProcessState {
    pub(super) fn save() -> ProcessState {
        let limits = LIMITS.iter().filter(|l| l.1 >= 0).map(|l| (l.1, get_limit(l.1))).collect();
        ProcessState { umask: current_umask(), limits }
    }

    pub(super) fn restore(self) {
        // SAFETY: as in current_umask.
        unsafe { libc::umask(self.umask as _) };
        for (resource, old) in self.limits {
            let now = get_limit(resource);
            if now.rlim_cur != old.rlim_cur || now.rlim_max != old.rlim_max {
                // A lowered hard limit cannot be raised again without rights.
                let _ = set_limit(resource, &old);
            }
        }
    }
}

fn symbolic(mask: u32) -> String {
    let allowed = !mask & 0o777;
    let part = |shift: u32| {
        let bits = allowed >> shift;
        [(4, 'r'), (2, 'w'), (1, 'x')].iter().filter(|(b, _)| bits & b != 0).map(|p| p.1).collect::<String>()
    };
    format!("u={},g={},o={}", part(6), part(3), part(0))
}

/// The mask that `spec` (octal, or `u=rwx,g+w,...`) makes out of `mask`.
fn parse_umask(spec: &str, mask: u32) -> Result<u32, String> {
    if spec.starts_with(|c: char| c.is_ascii_digit()) {
        return u32::from_str_radix(spec, 8)
            .ok()
            .filter(|m| *m <= 0o777)
            .ok_or_else(|| format!("{}: octal number out of range", spec));
    }
    let mut allowed = !mask & 0o777;
    for clause in spec.split(',') {
        let at = clause
            .find(['=', '+', '-'])
            .ok_or_else(|| format!("{}: invalid symbolic mode", spec))?;
        let mut who = 0;
        for c in clause[..at].chars() {
            who |= match c {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                'a' => 0o777,
                _ => return Err(format!("`{}': invalid symbolic mode operator", c)),
            };
        }
        if who == 0 {
            who = 0o777;
        }
        let mut perm = 0;
        for c in clause[at + 1..].chars() {
            perm |= match c {
                'r' => 0o444,
                'w' => 0o222,
                'x' | 'X' => 0o111,
                's' | 't' => 0,
                _ => return Err(format!("`{}': invalid symbolic mode character", c)),
            };
        }
        match &clause[at..at + 1] {
            "=" => allowed = (allowed & !who) | (perm & who),
            "+" => allowed |= perm & who,
            _ => allowed &= !(perm & who),
        }
    }
    Ok(!allowed & 0o777)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Alias,
    Keyword,
    Function,
    Builtin,
    File,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Alias => "alias",
            Kind::Keyword => "keyword",
            Kind::Function => "function",
            Kind::Builtin => "builtin",
            Kind::File => "file",
        }
    }
}

impl Shell {
    pub(super) fn builtin_umask(&mut self, args: &[String]) -> i32 {
        let (mut symbols, mut as_command, mut spec) = (false, false, None);
        for a in args {
            match a.strip_prefix('-') {
                Some(flags) if !flags.is_empty() => {
                    for c in flags.chars() {
                        match c {
                            'S' => symbols = true,
                            'p' => as_command = true,
                            _ => {
                                eprintln!("umask: -{}: invalid option", c);
                                return 2;
                            }
                        }
                    }
                }
                _ => spec = Some(a),
            }
        }
        if let Some(spec) = spec {
            match parse_umask(spec, current_umask()) {
                // SAFETY: umask has no memory-safety preconditions.
                Ok(mask) => unsafe {
                    libc::umask(mask as _);
                },
                Err(e) => {
                    eprintln!("umask: {}", e);
                    return 1;
                }
            }
            if !symbols {
                return 0;
            }
        }
        let mask = current_umask();
        let prefix = match (as_command && spec.is_none(), symbols) {
            (false, _) => "",
            (true, false) => "umask ",
            (true, true) => "umask -S ",
        };
        if symbols {
            println!("{}{}", prefix, symbolic(mask));
        } else {
            println!("{}{:04o}", prefix, mask);
        }
        0
    }

    pub(super) fn builtin_ulimit(&mut self, args: &[String]) -> i32 {
        let (mut hard, mut soft, mut all) = (false, false, false);
        let mut wanted: Vec<char> = Vec::new();
        let mut value = None;
        for a in args {
            match a.strip_prefix('-') {
                Some(flags) if !flags.is_empty() => {
                    for c in flags.chars() {
                        match c {
                            'H' => hard = true,
                            'S' => soft = true,
                            'a' => all = true,
                            _ if LIMITS.iter().any(|l| l.0 == c) => wanted.push(c),
                            _ => {
                                eprintln!("ulimit: -{}: invalid option", c);
                                return 2;
                            }
                        }
                    }
                }
                _ => value = Some(a.as_str()),
            }
        }
        if wanted.is_empty() {
            wanted.push('f');
        }
        if all {
            wanted = LIMITS.iter().map(|l| l.0).collect();
        }
        let shown = |l: &(char, i32, u64, &str, &str)| {
            if l.1 < 0 {
                return "8".to_string();
            }
            let now = get_limit(l.1);
            let v = if hard && !soft { now.rlim_max } else { now.rlim_cur };
            if v == libc::RLIM_INFINITY {
                "unlimited".to_string()
            } else {
                (v as u64 / l.2).to_string()
            }
        };
        let many = wanted.len() > 1;
        for c in wanted {
            let Some(limit) = LIMITS.iter().find(|l| l.0 == c) else { continue };
            let Some(text) = value.filter(|_| !all) else {
                if many {
                    let unit = if limit.4.is_empty() { format!("(-{})", c) } else { format!("({}, -{})", limit.4, c) };
                    println!("{:<20}{:>20} {}", limit.3, unit, shown(limit));
                } else {
                    println!("{}", shown(limit));
                }
                continue;
            };
            if limit.1 < 0 {
                eprintln!("ulimit: {}: cannot modify limit: Invalid argument", limit.3);
                return 1;
            }
            let mut now = get_limit(limit.1);
            let new = match text {
                "unlimited" => libc::RLIM_INFINITY,
                "hard" => now.rlim_max,
                "soft" => now.rlim_cur,
                n => match n.parse::<u64>() {
                    Ok(n) => n.saturating_mul(limit.2) as libc::rlim_t,
                    Err(_) => {
                        eprintln!("ulimit: {}: invalid number", n);
                        return 1;
                    }
                },
            };
            // With neither -H nor -S both are set.
            if soft || !hard {
                now.rlim_cur = new;
            }
            if hard || !soft {
                now.rlim_max = new;
            }
            if let Err(e) = set_limit(limit.1, &now) {
                eprintln!("ulimit: {}: cannot modify limit: {}", limit.3, io_err(&e));
                return 1;
            }
        }
        0
    }

    pub(super) fn builtin_times(&mut self) -> i32 {
        for who in [libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN] {
            // SAFETY: getrusage fills the struct it is given.
            let usage = unsafe {
                let mut u: libc::rusage = std::mem::zeroed();
                libc::getrusage(who, &mut u);
                u
            };
            let show = |t: libc::timeval| {
                format!("{}m{}.{:03}s", t.tv_sec / 60, t.tv_sec % 60, t.tv_usec / 1000)
            };
            println!("{} {}", show(usage.ru_utime), show(usage.ru_stime));
        }
        0
    }

    /// Where a program is: the PATH, else the applet built into this shell.
    fn program(&self, name: &str) -> Option<String> {
        self.find_in_path(name)
            .map(|p| p.display().to_string())
            .or_else(|| applets::is_applet(name).then(|| format!("/bin/{}", name)))
    }

    /// Everything `name` can mean, in the order the shell tries it.
    fn meanings(&self, name: &str) -> Vec<Kind> {
        let mut found = Vec::new();
        if self.aliases.contains_key(name) {
            found.push(Kind::Alias);
        }
        if KEYWORDS.contains(&name) {
            found.push(Kind::Keyword);
        }
        if self.funcs.contains_key(name) {
            found.push(Kind::Function);
        }
        if STATEFUL.contains(&name) || PURE.contains(&name) {
            found.push(Kind::Builtin);
        }
        if self.program(name).is_some() {
            found.push(Kind::File);
        }
        found
    }

    fn describe(&self, name: &str, kind: Kind) -> String {
        match kind {
            Kind::Alias => format!("{} is aliased to `{}'", name, self.aliases[name]),
            Kind::Keyword => format!("{} is a shell keyword", name),
            Kind::Function => format!("{} is a function", name),
            Kind::Builtin => format!("{} is a shell builtin", name),
            Kind::File => match self.hashed.get(name) {
                Some(path) => format!("{} is hashed ({})", name, path),
                None => format!("{} is {}", name, self.program(name).unwrap_or_default()),
            },
        }
    }

    pub(super) fn builtin_type(&mut self, args: &[String]) -> i32 {
        let (mut word, mut all, mut path, mut force) = (false, false, false, false);
        let mut names = args;
        while let Some(flags) = names.first().and_then(|a| a.strip_prefix('-')).filter(|f| !f.is_empty()) {
            for c in flags.chars() {
                match c {
                    't' => word = true,
                    'a' => all = true,
                    'p' => path = true,
                    'P' => force = true,
                    'f' => {}
                    _ => {
                        eprintln!("type: -{}: invalid option", c);
                        return 2;
                    }
                }
            }
            names = &names[1..];
        }
        let mut rc = 0;
        for name in names {
            let mut found = self.meanings(name);
            if force {
                found.retain(|k| *k == Kind::File);
            }
            if !all {
                found.truncate(1);
            }
            if found.is_empty() {
                if !word && !path && !force {
                    eprintln!("type: {}: not found", name);
                }
                rc = 1;
            }
            for kind in found {
                if path || force {
                    if kind == Kind::File {
                        println!("{}", self.program(name).unwrap_or_default());
                    }
                } else if word {
                    println!("{}", kind.word());
                } else {
                    println!("{}", self.describe(name, kind));
                }
            }
        }
        rc
    }

    pub(super) fn builtin_command(&mut self, args: &[String]) -> i32 {
        let (mut brief, mut verbose) = (false, false);
        let mut names = args;
        while let Some(flags) = names.first().and_then(|a| a.strip_prefix('-')).filter(|f| !f.is_empty()) {
            names = &names[1..];
            if flags == "-" {
                break;
            }
            for c in flags.chars() {
                match c {
                    'v' => brief = true,
                    'V' => verbose = true,
                    'p' => {}
                    _ => {
                        eprintln!("command: -{}: invalid option", c);
                        return 2;
                    }
                }
            }
        }
        if !brief && !verbose {
            if names.is_empty() {
                return 0;
            }
            // Run it, not the function of that name.
            let p = Prepared { argv: names.to_vec(), envs: vec![], redirs: vec![] };
            let saved = self.funcs.remove(&p.argv[0]);
            let r = self.exec_prepared(&p, Fds::default());
            if let Some(f) = saved {
                self.funcs.insert(p.argv[0].clone(), f);
            }
            return r;
        }
        let mut rc = 0;
        for name in names {
            match self.meanings(name).first().copied() {
                Some(kind) if verbose => println!("{}", self.describe(name, kind)),
                Some(Kind::Alias) => println!("alias {}='{}'", name, self.aliases[name]),
                Some(Kind::File) => println!("{}", self.program(name).unwrap_or_default()),
                Some(_) => println!("{}", name),
                None => {
                    if verbose {
                        eprintln!("command: {}: not found", name);
                    }
                    rc = 1;
                }
            }
        }
        rc
    }

    /// Only `hash NAME` fills the table: commands are looked up every time.
    pub(super) fn builtin_hash(&mut self, args: &[String]) -> i32 {
        let (mut list, mut forget) = (false, false);
        let mut names = args;
        while let Some(flags) = names.first().and_then(|a| a.strip_prefix('-')).filter(|f| !f.is_empty()) {
            names = &names[1..];
            for c in flags.chars() {
                match c {
                    'r' => self.hashed.clear(),
                    't' => list = true,
                    'd' => forget = true,
                    'l' => {}
                    'p' => {
                        if let [path, name, ..] = names {
                            self.hashed.insert(name.clone(), path.clone());
                            return 0;
                        }
                        eprintln!("hash: -p: option requires an argument");
                        return 2;
                    }
                    _ => {
                        eprintln!("hash: -{}: invalid option", c);
                        return 2;
                    }
                }
            }
        }
        if names.is_empty() {
            if args.is_empty() {
                if self.hashed.is_empty() {
                    println!("hash: hash table empty");
                }
                for (name, path) in &self.hashed {
                    println!("{}\t{}", name, path);
                }
            }
            return 0;
        }
        let mut rc = 0;
        for name in names {
            let ok = if list {
                match self.hashed.get(name) {
                    Some(path) => {
                        println!("{}", path);
                        true
                    }
                    None => false,
                }
            } else if forget {
                self.hashed.remove(name).is_some()
            } else if self.funcs.contains_key(name) || STATEFUL.contains(&name.as_str()) || PURE.contains(&name.as_str()) {
                true
            } else if let Some(path) = self.program(name) {
                self.hashed.insert(name.clone(), path);
                true
            } else {
                false
            };
            if !ok {
                eprintln!("hash: {}: not found", name);
                rc = 1;
            }
        }
        rc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn umask_spellings() {
        assert_eq!(symbolic(0o022), "u=rwx,g=rx,o=rx");
        assert_eq!(parse_umask("22", 0), Ok(0o022));
        assert_eq!(parse_umask("u=rwx,g=rx,o=rx", 0o077), Ok(0o022));
        assert_eq!(parse_umask("g+w,o-r", 0o022), Ok(0o006));
        assert!(parse_umask("9999", 0).is_err());
        assert!(parse_umask("abc", 0).is_err());
    }
}
