//! GNU-compatible versions of xargs, stat, id, env, seq, wc and cat.

use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use super::system::fmt_time;
use super::{emsg, longopts, path, Opts};
use crate::unicode;

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "xargs" => xargs(args),
        "stat" => stat(args),
        "id" => id(args),
        "env" => env(args),
        "seq" => seq(args),
        "wc" => wc(args),
        "cat" => cat(args),
        _ => return None,
    })
}

/// Look the program up the way execvp does, in `path_var` (default /bin:/usr/bin).
fn find_program(cmd: &str, path_var: Option<&str>) -> PathBuf {
    if cmd.contains('/') {
        return PathBuf::from(unicode::to_os(cmd));
    }
    let pv = path_var.map(String::from).or_else(|| std::env::var("PATH").ok()).unwrap_or_else(|| "/bin:/usr/bin".into());
    for d in pv.split(':') {
        let p = PathBuf::from(if d.is_empty() { "." } else { d }).join(cmd);
        if fs::metadata(&p).map(|m| m.is_file() && m.mode() & 0o111 != 0).unwrap_or(false) {
            return p;
        }
    }
    PathBuf::from(cmd)
}

// ───────────────────────────── xargs ─────────────────────────────

/// Split input into arguments: blanks and newlines separate, quotes and backslashes protect.
fn xargs_words(text: &str, eof: Option<&str>) -> Result<Vec<Vec<String>>, String> {
    // Returns one Vec per input line (needed for -L).
    let mut lines: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut it = text.chars().peekable();
    let mut stopped = false;
    macro_rules! end_word {
        () => {
            if in_word {
                if Some(word.as_str()) == eof && eof.is_some() {
                    stopped = true;
                } else {
                    cur.push(std::mem::take(&mut word));
                }
                word.clear();
                in_word = false;
            }
        };
    }
    while let Some(c) = it.next() {
        if stopped {
            break;
        }
        match c {
            '\n' => {
                end_word!();
                lines.push(std::mem::take(&mut cur));
            }
            ' ' | '\t' => end_word!(),
            '\'' | '"' => {
                in_word = true;
                let mut closed = false;
                for d in it.by_ref() {
                    if d == c {
                        closed = true;
                        break;
                    }
                    if d == '\n' {
                        break;
                    }
                    word.push(d);
                }
                if !closed {
                    return Err(format!("unmatched {} quote; by default quotes are special to xargs unless you use the -0 option", if c == '"' { "double" } else { "single" }));
                }
            }
            '\\' => {
                in_word = true;
                if let Some(d) = it.next() {
                    word.push(d);
                }
            }
            o => {
                in_word = true;
                word.push(o);
            }
        }
    }
    end_word!();
    if !cur.is_empty() {
        lines.push(cur);
    }
    Ok(lines)
}

fn unescape_delim(d: &str) -> Option<u8> {
    match d {
        "\\n" => Some(b'\n'),
        "\\t" => Some(b'\t'),
        "\\0" => Some(0),
        "\\\\" => Some(b'\\'),
        s if s.len() == 1 => Some(s.as_bytes()[0]),
        _ => None,
    }
}

fn xargs(args: &[String]) -> Res {
    // Options come first; attached values (-n1, -I{}, -L2, -P4, -s100, -d,) are accepted.
    let args = longopts::expand("xargs", args);
    let (mut nul, mut no_empty, mut verbose, mut interactive, mut exit_on_size) = (false, false, false, false, false);
    let (mut per, mut lines_per, mut procs): (Option<usize>, Option<usize>, usize) = (None, None, 1);
    let (mut replace, mut eof, mut delim, mut arg_file, mut max_size): (Option<String>, Option<String>, Option<u8>, Option<String>, Option<usize>) = (None, None, None, None, None);
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a == "--" {
            i += 1;
            break;
        }
        if !a.starts_with('-') || a.len() == 1 {
            break;
        }
        let cs: Vec<char> = a[1..].chars().collect();
        let mut k = 0;
        while k < cs.len() {
            let c = cs[k];
            k += 1;
            let mut value = |k: &mut usize, i: &mut usize| -> Result<String, String> {
                if *k < cs.len() {
                    let v: String = cs[*k..].iter().collect();
                    *k = cs.len();
                    Ok(v)
                } else {
                    *i += 1;
                    args.get(*i).cloned().ok_or_else(|| format!("option requires an argument -- '{}'", c))
                }
            };
            match c {
                '0' => nul = true,
                'r' => no_empty = true,
                't' => verbose = true,
                'p' => {
                    interactive = true;
                    verbose = true;
                }
                'x' => exit_on_size = true,
                'o' | 'l' => {}
                'n' => per = Some(value(&mut k, &mut i)?.parse().ok().filter(|&n: &usize| n > 0).ok_or("invalid number for -n option")?),
                'L' => lines_per = Some(value(&mut k, &mut i)?.parse().ok().filter(|&n: &usize| n > 0).ok_or("invalid number for -L option")?),
                'P' => procs = value(&mut k, &mut i)?.parse().map_err(|_| "invalid number for -P option")?,
                's' => max_size = Some(value(&mut k, &mut i)?.parse().map_err(|_| "invalid number for -s option")?),
                'I' => replace = Some(value(&mut k, &mut i)?),
                'i' => {
                    let rest: String = cs[k..].iter().collect();
                    k = cs.len();
                    replace = Some(if rest.is_empty() { "{}".into() } else { rest });
                }
                'E' => eof = Some(value(&mut k, &mut i)?),
                'e' => {
                    let rest: String = cs[k..].iter().collect();
                    k = cs.len();
                    eof = if rest.is_empty() { None } else { Some(rest) };
                }
                'd' => {
                    let v = value(&mut k, &mut i)?;
                    delim = Some(unescape_delim(&v).ok_or_else(|| format!("invalid delimiter '{}'", v))?);
                }
                'a' => arg_file = Some(value(&mut k, &mut i)?),
                _ => return Err(format!("invalid option -- '{}'", c)),
            }
        }
        i += 1;
    }
    if replace.is_some() && per.is_some() {
        eprintln!("xargs: warning: options --max-args and --replace/-I/-i are mutually exclusive, ignoring previous --max-args value");
        per = None;
    }
    let mut base: Vec<String> = args[i..].to_vec();
    if base.is_empty() {
        base.push("echo".into());
    }
    let mut data = Vec::new();
    match &arg_file {
        Some(f) => data = fs::read(path(f)).map_err(|e| format!("{}: {}", f, emsg(&e)))?,
        None => {
            io::stdin().read_to_end(&mut data).map_err(|e| emsg(&e))?;
        }
    }
    let delim = if nul { Some(0) } else { delim };
    let items: Vec<Vec<String>> = if let Some(d) = delim {
        let mut v: Vec<&[u8]> = data.split(|&b| b == d).collect();
        if v.last().map(|l| l.is_empty()).unwrap_or(false) {
            v.pop();
        }
        v.into_iter().map(|b| vec![unicode::from_bytes(b)]).collect()
    } else if replace.is_some() {
        // With -I every line is one argument; leading blanks are ignored.
        let text = unicode::from_bytes(&data);
        text.lines().map(|l| l.trim_start_matches([' ', '\t']).to_string()).filter(|l| !l.is_empty()).map(|l| vec![l]).collect()
    } else {
        xargs_words(&unicode::from_bytes(&data), eof.as_deref().filter(|_| !nul))?
    };
    // Group into invocations.
    let mut batches: Vec<Vec<String>> = Vec::new();
    let limit = max_size.unwrap_or(128 * 1024);
    if let Some(r) = &replace {
        for it in items.iter().flatten() {
            batches.push(base.iter().map(|b| b.replace(r.as_str(), it)).collect());
        }
    } else {
        let flat: Vec<Vec<String>> = if let Some(n) = lines_per {
            items.chunks(n).map(|c| c.iter().flatten().cloned().collect()).collect()
        } else {
            vec![items.iter().flatten().cloned().collect()]
        };
        let base_len: usize = base.iter().map(|b| b.len() + 1).sum();
        for group in flat {
            let mut cur: Vec<String> = Vec::new();
            let mut size = base_len;
            for a in group {
                let need = a.len() + 1;
                if !cur.is_empty() && (size + need > limit || per.map(|n| cur.len() >= n).unwrap_or(false)) {
                    if exit_on_size && size + need > limit {
                        return Err("argument line too long".into());
                    }
                    batches.push(base.iter().cloned().chain(std::mem::take(&mut cur)).collect());
                    size = base_len;
                }
                size += need;
                cur.push(a);
            }
            if !cur.is_empty() || (!no_empty && items.is_empty() && batches.is_empty()) {
                batches.push(base.iter().cloned().chain(cur).collect());
            }
        }
    }
    if items.is_empty() && no_empty {
        return Ok(0);
    }
    let mut rc = 0;
    let mut running: Vec<Child> = Vec::new();
    let max_procs = if procs == 0 { 64 } else { procs };
    let mut reap = |running: &mut Vec<Child>, rc: &mut i32, all: bool| -> bool {
        while running.len() >= max_procs || (all && !running.is_empty()) {
            let mut c = running.remove(0);
            match c.wait() {
                Ok(st) => match st.code() {
                    Some(0) => {}
                    Some(255) => {
                        eprintln!("xargs: {}: exited with status 255; aborting", "command");
                        *rc = 124;
                        return false;
                    }
                    Some(_) => *rc = if *rc == 0 { 123 } else { *rc },
                    None => {
                        eprintln!("xargs: command terminated by signal {}", st.signal().unwrap_or(0));
                        *rc = 125;
                        return false;
                    }
                },
                Err(_) => *rc = 1,
            }
        }
        true
    };
    for argv in batches {
        if verbose {
            eprint!("{}", argv.join(" "));
            if interactive {
                eprint!(" ?...");
                let mut ans = String::new();
                let tty = fs::File::open("/dev/tty");
                match tty {
                    Ok(t) => {
                        let _ = io::BufReader::new(t).read_line(&mut ans);
                    }
                    Err(e) => return Err(format!("failed to open /dev/tty for reading: {}", emsg(&e))),
                }
                if !ans.trim_start().starts_with(['y', 'Y']) {
                    continue;
                }
            } else {
                eprintln!();
            }
        }
        let prog = find_program(&argv[0], None);
        let child = Command::new(&prog).arg0(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).spawn();
        match child {
            Ok(c) => running.push(c),
            Err(e) => {
                eprintln!("xargs: {}: {}", argv[0], emsg(&e));
                reap(&mut running, &mut rc, true);
                return Ok(if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 });
            }
        }
        if !reap(&mut running, &mut rc, false) {
            return Ok(rc);
        }
    }
    reap(&mut running, &mut rc, true);
    Ok(rc)
}

// ───────────────────────────── stat ─────────────────────────────

fn file_type_name(m: &fs::Metadata) -> &'static str {
    let t = m.file_type();
    if t.is_dir() {
        "directory"
    } else if t.is_symlink() {
        "symbolic link"
    } else if t.is_char_device() {
        "character special file"
    } else if t.is_block_device() {
        "block special file"
    } else if t.is_fifo() {
        "fifo"
    } else if t.is_socket() {
        "socket"
    } else if m.len() == 0 {
        "regular empty file"
    } else {
        "regular file"
    }
}

fn stat_time(secs: i64, nsec: i64) -> String {
    format!("{}.{:09} {}", fmt_time(secs, "%Y-%m-%d %H:%M:%S"), nsec, fmt_time(secs, "%z"))
}

fn fs_type_name(t: i64) -> &'static str {
    match t as u64 {
        0xEF53 => "ext2/ext3",
        0x01021994 => "tmpfs",
        0x9fa0 => "proc",
        0x62656572 => "sysfs",
        0x858458f6 => "ramfs",
        0x794c7630 => "overlayfs",
        0x58465342 => "xfs",
        0x9123683E => "btrfs",
        0x6969 => "nfs",
        0x4d44 => "msdos",
        0x1cd1 => "devpts",
        0x64626720 => "debugfs",
        0xcafe4a11 => "bpf",
        0x73717368 => "squashfs",
        0x65735546 => "fuseblk",
        _ => "UNKNOWN",
    }
}

fn expand_escapes(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('f') => out.push('\x0c'),
            Some('v') => out.push('\x0b'),
            Some('e') => out.push('\x1b'),
            Some('\\') => out.push('\\'),
            Some('0') => {
                let mut v = 0;
                for _ in 0..3 {
                    match it.peek().and_then(|d| d.to_digit(8)) {
                        Some(d) => {
                            v = v * 8 + d;
                            it.next();
                        }
                        None => break,
                    }
                }
                out.push(char::from_u32(v).unwrap_or('\0'));
            }
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn stat_format(fmt: &str, name: &str, m: &fs::Metadata, p: &std::path::Path) -> String {
    let mut out = String::new();
    let mut it = fmt.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        // Optional flags and width: %-10n %010s
        let mut flags = String::new();
        while let Some(&d) = it.peek() {
            if "-0 #+".contains(d) || d.is_ascii_digit() {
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
        let body = match k {
            '%' => "%".to_string(),
            'a' => format!("{:o}", m.mode() & 0o7777),
            'A' => super::files::mode_string(m),
            'b' => m.blocks().to_string(),
            'B' => "512".into(),
            'C' => "?".into(),
            'd' => m.dev().to_string(),
            'D' => format!("{:x}", m.dev()),
            'f' => format!("{:x}", m.mode()),
            'F' => file_type_name(m).into(),
            'g' => m.gid().to_string(),
            'G' => super::sysutils::group_name(m.gid()),
            'h' => m.nlink().to_string(),
            'i' => m.ino().to_string(),
            'm' => {
                let mut cur = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
                let dev = m.dev();
                while let Some(parent) = cur.parent() {
                    if fs::metadata(parent).map(|pm| pm.dev() != dev).unwrap_or(true) {
                        break;
                    }
                    cur = parent.to_path_buf();
                }
                cur.display().to_string()
            }
            'n' => name.to_string(),
            'N' => {
                if m.file_type().is_symlink() {
                    format!("'{}' -> '{}'", name, fs::read_link(p).map(|t| t.display().to_string()).unwrap_or_default())
                } else {
                    format!("'{}'", name)
                }
            }
            'o' => m.blksize().to_string(),
            's' => m.len().to_string(),
            't' => format!("{:x}", libc::major(m.rdev())),
            'T' => format!("{:x}", libc::minor(m.rdev())),
            'u' => m.uid().to_string(),
            'U' => super::user_name(m.uid()),
            'w' | 'W' => match m.created() {
                Ok(t) => {
                    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                    if k == 'W' { d.as_secs().to_string() } else { stat_time(d.as_secs() as i64, d.subsec_nanos() as i64) }
                }
                Err(_) => if k == 'W' { "0".into() } else { "-".into() },
            },
            'x' => stat_time(m.atime(), m.atime_nsec()),
            'X' => m.atime().to_string(),
            'y' => stat_time(m.mtime(), m.mtime_nsec()),
            'Y' => m.mtime().to_string(),
            'z' => stat_time(m.ctime(), m.ctime_nsec()),
            'Z' => m.ctime().to_string(),
            other => format!("%{}", other),
        };
        let left = flags.contains('-');
        let zero = flags.starts_with('0') || flags.contains("00");
        let width: usize = flags.trim_start_matches(['-', '0', ' ', '#', '+']).parse().unwrap_or(0);
        let w = unicode::str_width(&body);
        if w < width {
            let pad = width - w;
            if left {
                out.push_str(&body);
                out.push_str(&" ".repeat(pad));
            } else {
                out.push_str(&(if zero { "0" } else { " " }).repeat(pad));
                out.push_str(&body);
            }
        } else {
            out.push_str(&body);
        }
    }
    out
}

fn stat_fs_format(fmt: &str, name: &str, p: &std::path::Path) -> Result<String, String> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).map_err(|_| "bad name")?;
    // SAFETY: statfs fills a zeroed struct.
    let mut sf: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut sf) } != 0 {
        return Err(emsg(&io::Error::last_os_error()));
    }
    let mut out = String::new();
    let mut it = fmt.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push_str(name),
            Some('i') => {
                // SAFETY: fsid_t is two 32-bit words.
                let w: [u32; 2] = unsafe { std::mem::transmute_copy(&sf.f_fsid) };
                out.push_str(&format!("{:x}{:08x}", w[0], w[1]))
            },
            Some('l') => out.push_str(&sf.f_namelen.to_string()),
            Some('s') | Some('S') => out.push_str(&sf.f_bsize.to_string()),
            Some('t') => out.push_str(&format!("{:x}", sf.f_type)),
            Some('T') => out.push_str(fs_type_name(sf.f_type as i64)),
            Some('b') => out.push_str(&sf.f_blocks.to_string()),
            Some('f') => out.push_str(&sf.f_bfree.to_string()),
            Some('a') => out.push_str(&sf.f_bavail.to_string()),
            Some('c') => out.push_str(&sf.f_files.to_string()),
            Some('d') => out.push_str(&sf.f_ffree.to_string()),
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                out.push(o)
            }
            None => out.push('%'),
        }
    }
    Ok(out)
}

fn stat(args: &[String]) -> Res {
    let args = longopts::expand("stat", args);
    let o = Opts::parse(&args, "Lft", "cP")?;
    if o.args.is_empty() {
        return Err("missing operand".into());
    }
    let fmt = o.value('c').map(|f| (format!("{}\n", f), false)).or_else(|| o.value('P').map(|f| (expand_escapes(f), true)));
    let mut rc = 0;
    for f in &o.args {
        let p = path(f);
        if o.has('f') {
            let default = "  File: \"%n\"\n    ID: %i Namelen: %l    Type: %T\nBlock size: %s       Fundamental block size: %S\nBlocks: Total: %b      Free: %f      Available: %a\nInodes: Total: %c      Free: %d\n";
            let f2 = fmt.as_ref().map(|x| x.0.as_str()).unwrap_or(default);
            match stat_fs_format(f2, f, &p) {
                Ok(s) => print!("{}", s),
                Err(e) => {
                    eprintln!("stat: cannot read file system information for '{}': {}", f, e);
                    rc = 1;
                }
            }
            continue;
        }
        let m = if o.has('L') { fs::metadata(&p) } else { fs::symlink_metadata(&p) };
        let m = match m {
            Ok(m) => m,
            Err(e) => {
                eprintln!("stat: cannot statx '{}': {}", unicode::shown(f), emsg(&e));
                rc = 1;
                continue;
            }
        };
        if let Some((fmt, _)) = &fmt {
            let _ = io::stdout().write_all(&unicode::to_bytes(&stat_format(fmt, f, &m, &p)));
        } else if o.has('t') {
            println!(
                "{} {} {} {:x} {} {} {:x} {} {} {:x} {:x} {} {} {} 0 {}",
                f, m.len(), m.blocks(), m.mode(), m.uid(), m.gid(), m.dev(), m.ino(), m.nlink(), libc::major(m.rdev()), libc::minor(m.rdev()), m.atime(), m.mtime(), m.ctime(), m.blksize()
            );
        } else {
            let tgt = if m.file_type().is_symlink() { format!("{} -> {}", unicode::shown(f), fs::read_link(&p).map(|t| t.display().to_string()).unwrap_or_default()) } else { unicode::shown(f).into_owned() };
            println!("  File: {}", tgt);
            println!("  Size: {:<10}\tBlocks: {:<10} IO Block: {:<6} {}", m.len(), m.blocks(), m.blksize(), file_type_name(&m));
            let dev = m.dev();
            println!("Device: {},{}\tInode: {:<10} Links: {}", libc::major(dev), libc::minor(dev), m.ino(), m.nlink());
            println!(
                "Access: ({:04o}/{})  Uid: ({:5}/{:>8})   Gid: ({:5}/{:>8})",
                m.mode() & 0o7777, super::files::mode_string(&m), m.uid(), super::user_name(m.uid()), m.gid(), super::sysutils::group_name(m.gid())
            );
            println!("Access: {}", stat_time(m.atime(), m.atime_nsec()));
            println!("Modify: {}", stat_time(m.mtime(), m.mtime_nsec()));
            println!("Change: {}", stat_time(m.ctime(), m.ctime_nsec()));
            match m.created() {
                Ok(t) => {
                    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                    println!(" Birth: {}", stat_time(d.as_secs() as i64, d.subsec_nanos() as i64));
                }
                Err(_) => println!(" Birth: -"),
            }
        }
    }
    Ok(rc)
}

// ───────────────────────────── id ─────────────────────────────

fn id(args: &[String]) -> Res {
    let args = longopts::expand("id", args);
    let o = Opts::parse(&args, "ugGnrzaZ", "")?;
    if o.has('Z') {
        return Err("--context (-Z) works only on an SELinux/SMACK-enabled kernel".into());
    }
    let passwd = super::sysutils::passwd_entries();
    // SAFETY: plain libc calls.
    let (mut uid, mut gid, mut euid, mut egid) = unsafe { (libc::getuid(), libc::getgid(), libc::geteuid(), libc::getegid()) };
    let mut groups: Vec<u32>;
    if let Some(user) = o.args.first() {
        let ent = passwd.iter().find(|f| f.len() > 3 && (f[0] == *user || f[2] == *user));
        match ent {
            Some(f) => {
                uid = f[2].parse().unwrap_or(0);
                gid = f[3].parse().unwrap_or(0);
            }
            None if user == "root" => {
                uid = 0;
                gid = 0;
            }
            None => return Err(format!("'{}': no such user", user)),
        }
        euid = uid;
        egid = gid;
        let name = passwd.iter().find(|f| f.len() > 2 && f[2] == uid.to_string()).map(|f| f[0].clone()).unwrap_or_else(|| user.clone());
        groups = super::sysutils::group_entries().iter().filter(|g| g.len() > 3 && g[3].split(',').any(|m| m == name)).filter_map(|g| g[2].parse().ok()).collect();
        groups.insert(0, gid);
    } else {
        let mut buf = [0 as libc::gid_t; 512];
        // SAFETY: getgroups with a sized buffer.
        let n = unsafe { libc::getgroups(512, buf.as_mut_ptr()) };
        groups = buf[..n.max(0) as usize].to_vec();
        if !groups.contains(&egid) {
            groups.insert(0, egid);
        }
    }
    groups.dedup();
    let (show_u, show_g, show_gs) = (o.has('u'), o.has('g'), o.has('G'));
    if (o.has('n') || o.has('r')) && !(show_u || show_g || show_gs) {
        return Err("cannot print only names or real IDs in default format".into());
    }
    if o.has('z') && !(show_u || show_g || show_gs) {
        return Err("option --zero not permitted in default format".into());
    }
    let uname = |id: u32| super::user_name(id);
    let gname = |id: u32| super::sysutils::group_name(id);
    let end = if o.has('z') { "\0" } else { "\n" };
    let (u, g) = if o.has('r') { (uid, gid) } else { (euid, egid) };
    if show_u {
        print!("{}{}", if o.has('n') { uname(u) } else { u.to_string() }, end);
    } else if show_g {
        print!("{}{}", if o.has('n') { gname(g) } else { g.to_string() }, end);
    } else if show_gs {
        let mut ids = vec![gid];
        ids.extend(groups.iter().copied().filter(|&x| x != gid));
        let sep = if o.has('z') { "\0" } else { " " };
        let s: Vec<String> = ids.iter().map(|&x| if o.has('n') { gname(x) } else { x.to_string() }).collect();
        print!("{}{}", s.join(sep), end);
    } else {
        let mut ids = vec![gid];
        ids.extend(groups.iter().copied().filter(|&x| x != gid));
        let gl: Vec<String> = ids.iter().map(|&x| format!("{}({})", x, gname(x))).collect();
        let mut line = format!("uid={}({}) gid={}({})", uid, uname(uid), gid, gname(gid));
        if euid != uid {
            line.push_str(&format!(" euid={}({})", euid, uname(euid)));
        }
        if egid != gid {
            line.push_str(&format!(" egid={}({})", egid, gname(egid)));
        }
        line.push_str(&format!(" groups={}", gl.join(",")));
        println!("{}", line);
    }
    Ok(0)
}

// ───────────────────────────── env ─────────────────────────────

/// Split a -S string the way env does (quotes and backslashes protect blanks).
fn split_string(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            '\'' => {
                has = true;
                for d in it.by_ref() {
                    if d == '\'' {
                        break;
                    }
                    cur.push(d);
                }
            }
            '"' => {
                has = true;
                while let Some(d) = it.next() {
                    match d {
                        '"' => break,
                        '\\' => {
                            if let Some(e) = it.next() {
                                cur.push(e)
                            }
                        }
                        _ => cur.push(d),
                    }
                }
            }
            '\\' => {
                has = true;
                if let Some(e) = it.next() {
                    cur.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        o => o,
                    })
                }
            }
            o => {
                has = true;
                cur.push(o);
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

fn env(args: &[String]) -> Res {
    let mut vars: Vec<(String, String)> = std::env::vars_os().map(|(k, v)| (unicode::from_os(&k), unicode::from_os(&v))).collect();
    let mut chdir: Option<String> = None;
    let (mut nul, mut debug) = (false, false);
    let mut i = 0;
    let mut args: Vec<String> = args.to_vec();
    while let Some(a) = args.get(i).cloned() {
        match a.as_str() {
            "-i" | "--ignore-environment" | "-" => vars.clear(),
            "-0" | "--null" => nul = true,
            "-v" | "--debug" => debug = true,
            "-u" | "--unset" => {
                i += 1;
                let n = args.get(i).ok_or("option requires an argument -- 'u'")?.clone();
                vars.retain(|x| x.0 != n);
            }
            "-C" | "--chdir" => {
                i += 1;
                chdir = Some(args.get(i).ok_or("option requires an argument -- 'C'")?.clone());
            }
            "-S" | "--split-string" => {
                i += 1;
                let s = args.get(i).ok_or("option requires an argument -- 'S'")?.clone();
                let parts = split_string(&s);
                args.splice(i + 1..i + 1, parts);
            }
            "--" => {
                i += 1;
                break;
            }
            s if s.starts_with("--unset=") => {
                let n = &s[8..];
                vars.retain(|x| x.0 != n);
            }
            s if s.starts_with("--chdir=") => chdir = Some(s[8..].to_string()),
            s if s.starts_with("-u") && s.len() > 2 => {
                let n = &s[2..];
                vars.retain(|x| x.0 != n);
            }
            s if s.starts_with("-S") && s.len() > 2 => {
                let parts = split_string(&s[2..]);
                args.splice(i + 1..i + 1, parts);
            }
            s if s.starts_with("-C") && s.len() > 2 => chdir = Some(s[2..].to_string()),
            s if s.starts_with('-') && s.len() > 1 && !s.contains('=') => return Err(format!("invalid option -- '{}'", s.trim_start_matches('-'))),
            s => {
                if let Some((k, v)) = s.split_once('=') {
                    if k.is_empty() {
                        return Err(format!("warning: no name specified for value '{}'", v));
                    }
                    vars.retain(|x| x.0 != k);
                    vars.push((k.into(), v.into()));
                } else {
                    break;
                }
            }
        }
        i += 1;
    }
    let Some(cmd) = args.get(i) else {
        let end = if nul { '\0' } else { '\n' };
        let mut out = io::stdout().lock();
        for (k, v) in vars {
            let _ = out.write_all(&unicode::to_bytes(&format!("{}={}{}", k, v, end)));
        }
        return Ok(0);
    };
    let path_var = vars.iter().find(|x| x.0 == "PATH").map(|x| x.1.clone());
    let prog = find_program(cmd, path_var.as_deref().or(std::env::var("PATH").ok().as_deref()));
    if debug {
        eprintln!("executing: {}", cmd);
        for (n, a) in args[i..].iter().enumerate() {
            eprintln!("   arg[{}]= '{}'", n, a);
        }
    }
    let mut c = Command::new(&prog);
    c.arg0(cmd).args(args[i + 1..].iter().map(|a| unicode::to_os(a))).env_clear();
    for (k, v) in &vars {
        c.env(unicode::to_os(k), unicode::to_os(v));
    }
    if let Some(d) = &chdir {
        c.current_dir(path(d));
    }
    let e = c.exec();
    eprintln!("env: '{}': {}", cmd, emsg(&e));
    Ok(if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 })
}

// ───────────────────────────── seq ─────────────────────────────

fn decimals(s: &str) -> usize {
    let t = s.trim_start_matches(['+', '-']);
    if t.contains(['e', 'E']) || t.starts_with("0x") {
        return 0;
    }
    t.split_once('.').map(|x| x.1.len()).unwrap_or(0)
}

/// printf-style formatting of one float with a user format such as `%03g` or `n=%.2f`.
fn seq_format(fmt: &str, v: f64) -> String {
    let mut out = String::new();
    let mut it = fmt.chars().peekable();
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
        if conv == '%' {
            out.push('%');
            continue;
        }
        let left = spec.contains('-');
        let zero = spec.starts_with('0') || spec.contains("+0") ;
        let plus = spec.contains('+');
        let body_spec = spec.trim_start_matches(['-', '+', ' ', '#', '0']);
        let (w, prec) = match body_spec.split_once('.') {
            Some((w, p)) => (w.parse().unwrap_or(0usize), Some(p.parse().unwrap_or(0usize))),
            None => (body_spec.parse().unwrap_or(0usize), None),
        };
        let mut body = match conv {
            'f' | 'F' => format!("{:.*}", prec.unwrap_or(6), v),
            'e' | 'E' => {
                let s = format!("{:.*e}", prec.unwrap_or(6), v);
                let (m, e) = s.split_once('e').unwrap();
                let e: i32 = e.parse().unwrap();
                let r = format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.abs());
                if conv == 'E' { r.to_uppercase() } else { r }
            }
            'g' | 'G' => {
                let p = prec.unwrap_or(6).max(1);
                if v == 0.0 {
                    "0".into()
                } else {
                    let exp = v.abs().log10().floor() as i32;
                    if exp < -4 || exp >= p as i32 {
                        let s = format!("{:.*e}", p - 1, v);
                        let (m, e) = s.split_once('e').unwrap();
                        let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
                        let e: i32 = e.parse().unwrap();
                        format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.abs())
                    } else {
                        let s = format!("{:.*}", (p as i32 - 1 - exp).max(0) as usize, v);
                        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
                    }
                }
            }
            _ => format!("{}", v),
        };
        if plus && v >= 0.0 {
            body.insert(0, '+');
        }
        if body.len() < w {
            let pad = w - body.len();
            if left {
                body.push_str(&" ".repeat(pad));
            } else if zero {
                let neg = body.starts_with(['-', '+']);
                let at = usize::from(neg);
                body.insert_str(at, &"0".repeat(pad));
            } else {
                body.insert_str(0, &" ".repeat(pad));
            }
        }
        out.push_str(&body);
    }
    out
}

fn seq(args: &[String]) -> Res {
    let args = longopts::expand("seq", args);
    // Negative numbers are operands, not options.
    let mut flags: Vec<String> = Vec::new();
    let mut nums: Vec<String> = Vec::new();
    let mut i = 0;
    let (mut sep, mut fmt, mut equal) = ("\n".to_string(), None::<String>, false);
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-s" => {
                i += 1;
                sep = args.get(i).cloned().ok_or("option requires an argument -- 's'")?;
            }
            "-f" => {
                i += 1;
                fmt = Some(args.get(i).cloned().ok_or("option requires an argument -- 'f'")?);
            }
            "-w" => equal = true,
            "--" => {
                nums.extend(args[i + 1..].iter().cloned());
                break;
            }
            s if s.starts_with("-s") && s.len() > 2 => sep = s[2..].to_string(),
            s if s.starts_with("-f") && s.len() > 2 => fmt = Some(s[2..].to_string()),
            s if s.starts_with('-') && s.len() > 1 && s[1..].parse::<f64>().is_err() && !s[1..].starts_with('.') => {
                return Err(format!("invalid option -- '{}'\nTry 'seq --help' for more information.", &s[1..2]));
            }
            _ => nums.push(a.clone()),
        }
        i += 1;
    }
    let _ = &mut flags;
    if nums.is_empty() {
        return Err("missing operand\nTry 'seq --help' for more information.".into());
    }
    if nums.len() > 3 {
        return Err(format!("extra operand '{}'\nTry 'seq --help' for more information.", nums[3]));
    }
    let parse = |s: &str| -> Result<f64, String> { s.trim().parse::<f64>().map_err(|_| format!("invalid floating point argument: '{}'\nTry 'seq --help' for more information.", s)) };
    let (first, inc, last) = match nums.len() {
        1 => ("1".to_string(), "1".to_string(), nums[0].clone()),
        2 => (nums[0].clone(), "1".to_string(), nums[1].clone()),
        _ => (nums[0].clone(), nums[1].clone(), nums[2].clone()),
    };
    let (f, s, l) = (parse(&first)?, parse(&inc)?, parse(&last)?);
    if s == 0.0 {
        return Err(format!("invalid Zero increment value: '{}'\nTry 'seq --help' for more information.", inc));
    }
    let prec = decimals(&first).max(decimals(&inc)).max(decimals(&last));
    let integer = prec == 0 && f.fract() == 0.0 && s.fract() == 0.0;
    let render = |v: f64| -> String {
        match &fmt {
            Some(fm) => seq_format(fm, v),
            None if integer => format!("{}", v as i128),
            None => format!("{:.*}", prec, v),
        }
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut vals: Vec<String> = Vec::new();
    let mut n = 0u64;
    loop {
        let v = f + s * n as f64;
        if (s > 0.0 && v > l + s.abs() * 1e-9) || (s < 0.0 && v < l - s.abs() * 1e-9) {
            break;
        }
        vals.push(render(v));
        n += 1;
        if !equal {
            let _ = out.write_all(unicode::to_bytes(vals.last().unwrap()).as_slice());
            let _ = out.write_all(sep.as_bytes());
            vals.clear();
        }
    }
    if equal {
        let w = vals.iter().map(|v| v.len()).max().unwrap_or(0);
        for v in &vals {
            let neg = v.starts_with('-');
            let body = if neg { &v[1..] } else { &v[..] };
            let pad = w - v.len();
            let s = format!("{}{}{}", if neg { "-" } else { "" }, "0".repeat(pad), body);
            let _ = out.write_all(s.as_bytes());
            let _ = out.write_all(sep.as_bytes());
        }
    }
    if !integer || fmt.is_some() || sep != "\n" {
        // GNU ends the output with a newline after a custom separator, too.
    }
    if sep != "\n" && n > 0 {
        let _ = out.write_all(b"\n");
    }
    // The separator was written after every item; the last one is replaced by a newline.
    Ok(0)
}

// ───────────────────────────── wc ─────────────────────────────

#[derive(Default, Clone, Copy)]
struct Counts {
    lines: u64,
    words: u64,
    chars: u64,
    bytes: u64,
    maxw: u64,
}

fn count(data: &[u8]) -> Counts {
    let mut c = Counts { bytes: data.len() as u64, ..Default::default() };
    let text = String::from_utf8_lossy(data);
    c.chars = match std::str::from_utf8(data) {
        Ok(s) => s.chars().count() as u64,
        Err(_) => text.chars().filter(|&ch| ch != '\u{fffd}').count() as u64 + data.iter().filter(|&&b| b >= 0x80 && b < 0xc0 && false).count() as u64,
    };
    let (mut in_word, mut col, mut maxw) = (false, 0u64, 0u64);
    for ch in text.chars() {
        match ch {
            '\n' => {
                c.lines += 1;
                maxw = maxw.max(col);
                col = 0;
            }
            '\t' => col = (col / 8 + 1) * 8,
            '\r' | '\x0c' => {
                maxw = maxw.max(col);
                col = 0;
            }
            c2 => col += unicode::char_width(c2) as u64,
        }
        let ws = ch.is_whitespace() || ch == '\u{a0}' && false;
        if ws {
            in_word = false;
        } else if !in_word {
            in_word = true;
            c.words += 1;
        }
    }
    c.maxw = maxw.max(col);
    c
}

fn wc(args: &[String]) -> Res {
    let args = longopts::expand("wc", args);
    let o = Opts::parse(&args, "lwcmL", "TF")?;
    let (mut l, mut w, mut c, mut m, mut lw) = (o.has('l'), o.has('w'), o.has('c'), o.has('m'), o.has('L'));
    if !(l || w || c || m || lw) {
        l = true;
        w = true;
        c = true;
    }
    let total_mode = o.value('T').unwrap_or("auto").to_string();
    let mut files = o.args.clone();
    if let Some(f0) = o.value('F') {
        let data = if f0 == "-" { let mut v = Vec::new(); io::stdin().read_to_end(&mut v).ok(); v } else { fs::read(path(f0)).map_err(|e| format!("cannot open '{}' for reading: {}", f0, emsg(&e)))? };
        files = data.split(|&b| b == 0).filter(|s| !s.is_empty()).map(unicode::from_bytes).collect();
    }
    let stdin_mode = files.is_empty();
    if stdin_mode {
        files.push("-".into());
    }
    let mut results: Vec<(String, Counts)> = Vec::new();
    let mut rc = 0;
    for f in &files {
        let data = if f == "-" {
            let mut v = Vec::new();
            io::stdin().lock().read_to_end(&mut v).map(|_| v)
        } else if path(f).is_dir() {
            eprintln!("wc: {}: Is a directory", f);
            results.push((f.clone(), Counts::default()));
            rc = 1;
            continue;
        } else {
            fs::read(path(f))
        };
        match data {
            Ok(d) => results.push((f.clone(), count(&d))),
            Err(e) => {
                eprintln!("wc: {}: {}", unicode::shown(f), emsg(&e));
                rc = 1;
            }
        }
    }
    let mut total = Counts::default();
    for (_, k) in &results {
        total.lines += k.lines;
        total.words += k.words;
        total.chars += k.chars;
        total.bytes += k.bytes;
        total.maxw = total.maxw.max(k.maxw);
    }
    let n_cols = [l, w, m, c, lw].iter().filter(|&&x| x).count();
    let show_total = match total_mode.as_str() {
        "always" | "only" => true,
        "never" => false,
        _ => results.len() > 1,
    };
    // Width: digits of the biggest total, or 7 when reading standard input.
    let width = if results.len() == 1 && n_cols == 1 && total_mode != "always" {
        1
    } else if stdin_mode || files.iter().any(|f| f == "-") {
        7
    } else {
        let sum: u64 = files.iter().filter_map(|f| fs::metadata(path(f)).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
        sum.to_string().len().max(1)
    };
    let fmt_line = |k: &Counts, name: Option<&str>| -> String {
        let mut parts: Vec<String> = Vec::new();
        for (on, v) in [(l, k.lines), (w, k.words), (m, k.chars), (c, k.bytes), (lw, k.maxw)] {
            if on {
                parts.push(format!("{:>w$}", v, w = width));
            }
        }
        let mut s = parts.join(" ");
        if let Some(n) = name {
            if !(stdin_mode && n == "-") {
                s.push(' ');
                s.push_str(n);
            }
        }
        s
    };
    let mut out = io::stdout().lock();
    if total_mode != "only" {
        for (name, k) in &results {
            let _ = out.write_all(&unicode::to_bytes(&fmt_line(k, Some(name))));
            let _ = out.write_all(b"\n");
        }
    }
    if show_total {
        let _ = writeln!(out, "{}", if total_mode == "only" { fmt_line(&total, None) } else { fmt_line(&total, Some("total")) });
    }
    Ok(rc)
}

// ───────────────────────────── cat ─────────────────────────────

fn cat(args: &[String]) -> Res {
    let args = longopts::expand("cat", args);
    let o = Opts::parse(&args, "nbsETvAetu", "")?;
    let show_ends = o.has('E') || o.has('A') || o.has('e');
    let show_tabs = o.has('T') || o.has('A') || o.has('t');
    let nonprint = o.has('v') || o.has('A') || o.has('e') || o.has('t');
    let number_nb = o.has('b');
    let number = o.has('n') || number_nb;
    let squeeze = o.has('s');
    let plain = !(show_ends || show_tabs || nonprint || number || squeeze);
    let mut files = o.args.clone();
    if files.is_empty() {
        files.push("-".into());
    }
    let mut rc = 0;
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut line_no = 0u64;
    let mut prev_blank = false;
    for f in &files {
        let mut input: Box<dyn Read> = if f == "-" {
            Box::new(io::stdin())
        } else {
            match fs::File::open(path(f)) {
                Ok(h) => {
                    if h.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                        eprintln!("cat: {}: Is a directory", unicode::shown(f));
                        rc = 1;
                        continue;
                    }
                    Box::new(h)
                }
                Err(e) => {
                    eprintln!("cat: {}: {}", unicode::shown(f), emsg(&e));
                    rc = 1;
                    continue;
                }
            }
        };
        if plain {
            let mut buf = [0u8; 65536];
            loop {
                match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if out.write_all(&buf[..n]).is_err() {
                            return Ok(rc);
                        }
                        if o.has('u') {
                            let _ = out.flush();
                        }
                    }
                    Err(e) => {
                        eprintln!("cat: {}: {}", f, emsg(&e));
                        rc = 1;
                        break;
                    }
                }
            }
            continue;
        }
        let mut data = Vec::new();
        if let Err(e) = input.read_to_end(&mut data) {
            eprintln!("cat: {}: {}", f, emsg(&e));
            rc = 1;
            continue;
        }
        let mut pos = 0;
        while pos < data.len() {
            let end = data[pos..].iter().position(|&b| b == b'\n').map(|p| pos + p + 1).unwrap_or(data.len());
            let has_nl = data[end - 1] == b'\n';
            let body = &data[pos..if has_nl { end - 1 } else { end }];
            pos = end;
            let blank = body.is_empty();
            if squeeze && blank && prev_blank {
                continue;
            }
            prev_blank = blank;
            if number && !(number_nb && blank) {
                line_no += 1;
                let _ = write!(out, "{:>6}\t", line_no);
            }
            for &b in body {
                match b {
                    b'\t' if show_tabs => {
                        let _ = out.write_all(b"^I");
                    }
                    b'\t' => {
                        let _ = out.write_all(b"\t");
                    }
                    0..=31 if nonprint => {
                        let _ = out.write_all(&[b'^', b + 64]);
                    }
                    127 if nonprint => {
                        let _ = out.write_all(b"^?");
                    }
                    128..=255 if nonprint => {
                        let c = b - 128;
                        let _ = out.write_all(b"M-");
                        match c {
                            0..=31 => {
                                let _ = out.write_all(&[b'^', c + 64]);
                            }
                            127 => {
                                let _ = out.write_all(b"^?");
                            }
                            _ => {
                                let _ = out.write_all(&[c]);
                            }
                        }
                    }
                    _ => {
                        let _ = out.write_all(&[b]);
                    }
                }
            }
            if show_ends && has_nl {
                let _ = out.write_all(b"$");
            }
            if has_nl {
                let _ = out.write_all(b"\n");
            }
        }
    }
    let _ = out.flush();
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn xargs_splits_quotes() {
        let w = xargs_words("a 'b c' \"d e\" f\\ g\nh\n", None).unwrap();
        assert_eq!(w, vec![v(&["a", "b c", "d e", "f g"]), v(&["h"])]);
        assert!(xargs_words("'oops", None).is_err());
        assert_eq!(xargs_words("a b STOP c", Some("STOP")).unwrap(), vec![v(&["a", "b"])]);
    }

    #[test]
    fn seq_formats() {
        assert_eq!(seq_format("%03g", 1.0), "001");
        assert_eq!(seq_format("n=%.2f", 1.5), "n=1.50");
        assert_eq!(decimals("0.25"), 2);
        assert_eq!(decimals("10"), 0);
    }

    #[test]
    fn stat_format_fields() {
        let m = fs::metadata("/").unwrap();
        assert_eq!(stat_format("%F", "/", &m, std::path::Path::new("/")), "directory");
        assert_eq!(stat_format("%%|%n", "x", &m, std::path::Path::new("/")), "%|x");
        assert_eq!(stat_format("%5s|%-4h|", "x", &m, std::path::Path::new("/")).chars().count(), 5 + 1 + 4 + 1 + (m.len().to_string().len().max(5) - 5));
    }

    #[test]
    fn word_counts() {
        let c = count(b"hello world\nfoo\tbar\n");
        assert_eq!((c.lines, c.words, c.bytes), (2, 4, 20));
        assert_eq!(c.maxw, 11);
        assert_eq!(count("日本語\n".as_bytes()).maxw, 6);
    }

    #[test]
    fn env_splitting() {
        assert_eq!(split_string("a 'b c' d"), v(&["a", "b c", "d"]));
    }
}
