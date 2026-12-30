//! File and directory applets.

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::system::{fmt_time, user_name};
use super::{path, Opts};
use crate::unicode;
use crate::cmds::{copy_recursive, format_bytes, move_path, remove_path};
use crate::regex::glob_match;

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "ls" => ls(args),
        "cp" => cp(args),
        "mv" => mv(args),
        "rm" => rm(args),
        "mkdir" => mkdir(args),
        "rmdir" => each(name, args, |p| fs::remove_dir(p)),
        "touch" => each(name, args, touch),
        "ln" => ln(args),
        "chmod" => chmod(args),
        "chown" => chown(args),
        "readlink" => readlink(args, false),
        "realpath" => readlink(args, true),
        "basename" => basename(args),
        "dirname" => dirname(args),
        "stat" => each(name, args, stat),
        "du" => crate::applets::du::du(args),
        "find" => find(args),
        _ => return None,
    })
}

/// Apply `f` to every operand, reporting failures individually.
fn each(prog: &str, args: &[String], f: impl Fn(&Path) -> io::Result<()>) -> Res {
    if args.is_empty() {
        return Err("missing operand".into());
    }
    let mut rc = 0;
    for a in args {
        if let Err(e) = f(&path(a)) {
            eprintln!("{}: {}: {}", prog, unicode::shown(a), e);
            rc = 1;
        }
    }
    Ok(rc)
}

pub fn mode_string(m: &fs::Metadata) -> String {
    let t = m.file_type();
    let kind = if t.is_symlink() {
        'l'
    } else if t.is_dir() {
        'd'
    } else if t.is_char_device() {
        'c'
    } else if t.is_block_device() {
        'b'
    } else if t.is_fifo() {
        'p'
    } else if t.is_socket() {
        's'
    } else {
        '-'
    };
    let mode = m.mode();
    let mut s = String::from(kind);
    for (shift, special, mark) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        s.push(if mode >> shift & 4 != 0 { 'r' } else { '-' });
        s.push(if mode >> shift & 2 != 0 { 'w' } else { '-' });
        let x = mode >> shift & 1 != 0;
        s.push(match (mode & special != 0, x) {
            (true, true) => mark,
            (true, false) => mark.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    s
}

struct LsOpts {
    long: bool,
    all: bool,
    almost_all: bool,
    human: bool,
    one: bool,
    recursive: bool,
    by_time: bool,
    by_size: bool,
    reverse: bool,
    dir_itself: bool,
    numeric: bool,
    color: bool,
}

fn ls(args: &[String]) -> Res {
    let o = Opts::parse(args, "laAh1RtSrdFn", "")?;
    let tty = io::stdout().is_terminal();
    let l = LsOpts {
        long: o.has('l') || o.has('n'),
        numeric: o.has('n'),
        all: o.has('a'),
        almost_all: o.has('A'),
        human: o.has('h'),
        one: o.has('1') || !tty,
        recursive: o.has('R'),
        by_time: o.has('t'),
        by_size: o.has('S'),
        reverse: o.has('r'),
        dir_itself: o.has('d'),
        color: tty,
    };
    let targets = if o.args.is_empty() {
        vec![".".to_string()]
    } else {
        o.args.clone()
    };
    let (mut files, mut dirs, mut rc) = (Vec::new(), Vec::new(), 0);
    for t in &targets {
        match fs::symlink_metadata(path(t)) {
            Ok(m) => {
                let is_dir = m.is_dir()
                    || (m.file_type().is_symlink() && !l.long && path(t).is_dir());
                if is_dir && !l.dir_itself {
                    dirs.push(path(t));
                } else {
                    files.push((t.clone(), path(t), m));
                }
            }
            Err(e) => {
                eprintln!("ls: cannot access '{}': {}", unicode::shown(t), e);
                rc = 2;
            }
        }
    }
    let mut printed = !files.is_empty();
    ls_print(&mut files, &l);
    let header = l.recursive || targets.len() > 1;
    dirs.sort();
    // Depth-first: pushed in reverse so listing order stays alphabetical.
    dirs.reverse();
    while let Some(dir) = dirs.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("ls: cannot open '{}': {}", dir.display(), e);
                rc = 2;
                continue;
            }
        };
        let mut entries = Vec::new();
        if l.all {
            for dot in [".", ".."] {
                if let Ok(m) = fs::symlink_metadata(dir.join(dot)) {
                    entries.push((dot.to_string(), dir.join(dot), m));
                }
            }
        }
        for e in rd.flatten() {
            let name = unicode::from_os(&e.file_name());
            if name.starts_with('.') && !l.all && !l.almost_all {
                continue;
            }
            if let Ok(m) = fs::symlink_metadata(e.path()) {
                entries.push((name, e.path(), m));
            }
        }
        if header {
            if printed {
                println!();
            }
            println!("{}:", unicode::shown(&unicode::from_os(dir.as_os_str())));
        }
        printed = true;
        if l.long {
            let blocks: u64 = entries.iter().map(|e| e.2.blocks()).sum::<u64>() / 2;
            println!("total {}", blocks);
        }
        ls_print(&mut entries, &l);
        if l.recursive {
            for (name, path, m) in entries.iter().rev() {
                if m.is_dir() && name != "." && name != ".." {
                    dirs.push(path.clone());
                }
            }
        }
    }
    Ok(rc)
}

fn ls_print(entries: &mut [(String, PathBuf, fs::Metadata)], l: &LsOpts) {
    if entries.is_empty() {
        return;
    }
    entries.sort_by(|a, b| {
        let ord = if l.by_time {
            (b.2.mtime(), b.2.mtime_nsec()).cmp(&(a.2.mtime(), a.2.mtime_nsec()))
        } else if l.by_size {
            b.2.len().cmp(&a.2.len())
        } else {
            std::cmp::Ordering::Equal
        };
        let ord = ord.then_with(|| a.0.cmp(&b.0));
        if l.reverse {
            ord.reverse()
        } else {
            ord
        }
    });
    // On a terminal, names are made safe to show (invalid bytes as U+FFFD, control
    // characters as '?'); into a pipe they go out as their own bytes.
    let paint = |name: &str, m: &fs::Metadata| -> String {
        let name: &str = &if l.color { unicode::shown(name) } else { name.into() };
        let code = if !l.color {
            ""
        } else if m.is_dir() {
            "\x1b[1;34m"
        } else if m.file_type().is_symlink() {
            "\x1b[1;36m"
        } else if m.mode() & 0o111 != 0 {
            "\x1b[1;32m"
        } else {
            ""
        };
        if code.is_empty() {
            name.to_string()
        } else {
            format!("{}{}\x1b[0m", code, name)
        }
    };
    if l.long {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let size = |m: &fs::Metadata| {
            if m.file_type().is_char_device() || m.file_type().is_block_device() {
                let d = m.rdev();
                format!("{}, {}", libc::major(d), libc::minor(d))
            } else if l.human {
                format_bytes(m.len())
            } else {
                m.len().to_string()
            }
        };
        let owner = |id: u32| {
            if l.numeric {
                id.to_string()
            } else {
                user_name(id)
            }
        };
        let w = entries.iter().map(|e| size(&e.2).len()).max().unwrap_or(1);
        for (name, path, m) in entries.iter() {
            let recent = (now - m.mtime()).abs() < 180 * 86400;
            let stamp = fmt_time(m.mtime(), if recent { "%b %e %H:%M" } else { "%b %e  %Y" });
            let mut line = format!(
                "{} {:>2} {:<8} {:<8} {:>w$} {} {}",
                mode_string(m),
                m.nlink(),
                owner(m.uid()),
                owner(m.gid()),
                size(m),
                stamp,
                paint(name, m),
                w = w
            );
            if m.file_type().is_symlink() {
                if let Ok(t) = fs::read_link(path) {
                    let t = unicode::from_os(t.as_os_str());
                    line.push_str(" -> ");
                    line.push_str(&if l.color { unicode::shown(&t) } else { t.as_str().into() });
                }
            }
            out_line(&line);
        }
    } else if l.one {
        for (name, _, m) in entries.iter() {
            out_line(&paint(name, m));
        }
    } else {
        // Column-major layout like coreutils, measured in screen columns so that
        // names with accents or CJK characters still line up.
        let width = crate::term::term_size().0.max(20);
        let widths: Vec<usize> = entries.iter().map(|e| unicode::str_width(&e.0)).collect();
        let (rows, col) = layout(&widths, width);
        for r in 0..rows {
            let mut line = String::new();
            for (i, (name, _, m)) in entries.iter().enumerate().skip(r).step_by(rows) {
                line.push_str(&paint(name, m));
                line.push_str(&" ".repeat(col - widths[i]));
            }
            out_line(line.trim_end());
        }
    }
}

/// Print a line, turning stand-ins for invalid UTF-8 back into the original bytes.
fn out_line(s: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(&unicode::to_bytes(s));
    let _ = out.write_all(b"\n");
}

/// Rows and column width (in screen columns) to show names of these widths in a
/// terminal `width` columns wide, filled column by column.
fn layout(widths: &[usize], width: usize) -> (usize, usize) {
    let col = widths.iter().copied().max().unwrap_or(1) + 2;
    let cols = (width / col).max(1);
    (widths.len().div_ceil(cols).max(1), col)
}

/// Destination for `src` when copying/moving onto `dst`.
fn target_for(src: &Path, dst: &Path) -> PathBuf {
    match src.file_name() {
        Some(n) if dst.is_dir() => dst.join(n),
        _ => dst.to_path_buf(),
    }
}

/// True when `dst` is `src` itself or lies inside it (copying would recurse or destroy data).
fn is_within(src: &Path, dst: &Path) -> bool {
    let Ok(s) = fs::canonicalize(src) else {
        return false;
    };
    let d = fs::canonicalize(dst).or_else(|_| {
        let parent = match dst.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::canonicalize(parent).map(|p| p.join(dst.file_name().unwrap_or_default()))
    });
    d.map(|d| d.starts_with(&s)).unwrap_or(false)
}

fn transfer(prog: &str, srcs: &[String], op: impl Fn(&Path, &Path) -> io::Result<()>) -> Res {
    let Some((dst, srcs)) = srcs.split_last().filter(|(_, s)| !s.is_empty()) else {
        return Err("missing destination operand".into());
    };
    let dst = &path(dst);
    if srcs.len() > 1 && !dst.is_dir() {
        return Err(format!("target '{}' is not a directory", dst.display()));
    }
    let mut rc = 0;
    for s in srcs {
        let src = &path(s);
        let target = target_for(src, dst);
        let res = if fs::symlink_metadata(src).is_ok() && is_within(src, &target) {
            Err(io::Error::other("source and destination are the same"))
        } else {
            op(src, &target)
        };
        if let Err(e) = res {
            eprintln!("{}: {} -> {}: {}", prog, s, target.display(), e);
            rc = 1;
        }
    }
    Ok(rc)
}

fn cp(args: &[String]) -> Res {
    let o = Opts::parse(args, "rRafpv", "")?;
    let recursive = o.has('r') || o.has('R') || o.has('a');
    transfer("cp", &o.args, |src, dst| {
        if src.is_dir() && !recursive {
            return Err(io::Error::other("-r not specified; omitting directory"));
        }
        copy_recursive(src, dst)?;
        if o.has('v') {
            println!("'{}' -> '{}'", src.display(), dst.display());
        }
        Ok(())
    })
}

fn mv(args: &[String]) -> Res {
    let o = Opts::parse(args, "fv", "")?;
    transfer("mv", &o.args, |src, dst| {
        move_path(src, dst)?;
        if o.has('v') {
            println!("renamed '{}' -> '{}'", src.display(), dst.display());
        }
        Ok(())
    })
}

fn rm(args: &[String]) -> Res {
    let o = Opts::parse(args, "rRfvd", "")?;
    let (recursive, force) = (o.has('r') || o.has('R'), o.has('f'));
    if o.args.is_empty() && !force {
        return Err("missing operand".into());
    }
    let mut rc = 0;
    for a in &o.args {
        let p = &path(a);
        let last = a.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if last == "." || last == ".." || fs::canonicalize(p).is_ok_and(|c| c == Path::new("/")) {
            eprintln!("rm: refusing to remove '{}'", a);
            rc = 1;
            continue;
        }
        if p.is_dir() && !p.is_symlink() && !recursive && !o.has('d') {
            eprintln!("rm: cannot remove '{}': Is a directory", a);
            rc = 1;
            continue;
        }
        match remove_path(p, recursive, force) {
            Ok(()) => {
                if o.has('v') {
                    println!("removed '{}'", a);
                }
            }
            Err(e) => {
                eprintln!("rm: {}: {}", a, e);
                rc = 1;
            }
        }
    }
    Ok(rc)
}

fn mkdir(args: &[String]) -> Res {
    let o = Opts::parse(args, "pv", "m")?;
    let mode = o
        .value('m')
        .map(|m| u32::from_str_radix(m, 8).map_err(|_| format!("invalid mode '{}'", m)))
        .transpose()?;
    each("mkdir", &o.args, |p| {
        if o.has('p') {
            fs::create_dir_all(p)?;
        } else {
            fs::create_dir(p)?;
        }
        if let Some(m) = mode {
            fs::set_permissions(p, fs::Permissions::from_mode(m))?;
        }
        Ok(())
    })
}

fn touch(p: &Path) -> io::Result<()> {
    let f = fs::OpenOptions::new().create(true).append(true).open(p);
    match f {
        Ok(f) => f.set_modified(SystemTime::now()),
        // Directories cannot be opened for writing.
        Err(_) if p.is_dir() => fs::File::open(p)?.set_modified(SystemTime::now()),
        Err(e) => Err(e),
    }
}

fn ln(args: &[String]) -> Res {
    let o = Opts::parse(args, "sfnv", "")?;
    let mut ops = o.args.clone();
    if ops.len() == 1 {
        ops.push(".".into());
    }
    let Some((dst, srcs)) = ops.split_last().filter(|(_, s)| !s.is_empty()) else {
        return Err("missing file operand".into());
    };
    let mut rc = 0;
    for s in srcs {
        let target = if o.has('n') && Path::new(dst).is_symlink() {
            PathBuf::from(dst)
        } else {
            target_for(Path::new(s), Path::new(dst))
        };
        if o.has('f') && fs::symlink_metadata(&target).is_ok() {
            // Never delete the source when both names refer to the same entry.
            if fs::canonicalize(s).ok() != fs::canonicalize(&target).ok() || target.is_symlink() {
                let _ = fs::remove_file(&target);
            }
        }
        let res = if o.has('s') {
            symlink(s, &target)
        } else {
            fs::hard_link(s, &target)
        };
        if let Err(e) = res {
            eprintln!("ln: {}: {}", target.display(), e);
            rc = 1;
        }
    }
    Ok(rc)
}

/// Octal (`755`) or symbolic (`u+x,go-w`) mode applied to `old`.
pub fn apply_mode(spec: &str, old: u32, is_dir: bool) -> Result<u32, String> {
    let bad = || format!("invalid mode: '{}'", spec);
    if spec.chars().all(|c| c.is_digit(8)) && !spec.is_empty() {
        return u32::from_str_radix(spec, 8)
            .ok()
            .filter(|m| *m <= 0o7777)
            .ok_or_else(bad);
    }
    let mut mode = old & 0o7777;
    for clause in spec.split(',') {
        let who_len = clause.find(['+', '-', '=']).ok_or_else(bad)?;
        let (who, rest) = clause.split_at(who_len);
        let mut mask = 0;
        for c in who.chars() {
            mask |= match c {
                'u' => 0o4700,
                'g' => 0o2070,
                'o' => 0o1007,
                'a' => 0o7777,
                _ => return Err(bad()),
            };
        }
        if mask == 0 {
            mask = 0o7777;
        }
        let mut chars = rest.chars();
        let op = chars.next().ok_or_else(bad)?;
        let mut bits = 0;
        for c in chars {
            bits |= match c {
                'r' => 0o444,
                'w' => 0o222,
                'x' => 0o111,
                'X' if is_dir || old & 0o111 != 0 => 0o111,
                'X' => 0,
                's' => 0o6000,
                't' => 0o1000,
                _ => return Err(bad()),
            };
        }
        match op {
            '+' => mode |= bits & mask,
            '-' => mode &= !(bits & mask),
            _ => mode = (mode & !mask) | (bits & mask),
        }
    }
    Ok(mode)
}

/// Visit `root` and, if requested, everything below it (symlinks are not followed).
fn walk(root: &Path, recursive: bool, f: &mut dyn FnMut(&Path, &fs::Metadata)) -> io::Result<()> {
    let m = fs::symlink_metadata(root)?;
    f(root, &m);
    if recursive && m.is_dir() {
        for e in fs::read_dir(root)?.flatten() {
            if let Err(err) = walk(&e.path(), true, f) {
                eprintln!("{}: {}", e.path().display(), err);
            }
        }
    }
    Ok(())
}

/// The options of chmod and chown. A mode such as `-x` is an operand, not an option.
#[derive(Default)]
struct OwnerOptions {
    recursive: bool,
    verbose: bool,
    changes: bool,
    quiet: bool,
    reference: Option<String>,
    from: Option<String>,
    operands: Vec<String>,
}

fn owner_options(cmd: &str, args: &[String], flags: &str) -> Result<OwnerOptions, String> {
    let args = super::longopts::expand(cmd, args);
    let mut o = OwnerOptions::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            o.operands.extend(it.by_ref().cloned());
            break;
        }
        match a.strip_prefix('-') {
            Some(body) if !body.is_empty() && body.chars().all(|c| flags.contains(c) || c == 'r' && a.len() == 2) => {
                for c in body.chars() {
                    match c {
                        'R' => o.recursive = true,
                        'v' => o.verbose = true,
                        'c' => o.changes = true,
                        'f' if cmd == "chmod" || cmd == "chown" => o.quiet = true,
                        'r' => o.reference = it.next().cloned(),
                        'F' => o.from = it.next().cloned(),
                        _ => {}
                    }
                }
            }
            // `-F SPEC` and `-r FILE` as longopts leaves them.
            _ if a == "-F" => o.from = it.next().cloned(),
            _ => o.operands.push(a.clone()),
        }
    }
    Ok(o)
}

/// What went wrong, without Rust's `(os error N)`.
fn reason(e: &io::Error) -> String {
    let text = e.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_string()
}

fn chmod(args: &[String]) -> Res {
    let mut o = owner_options("chmod", args, "Rvcf")?;
    let reference = match &o.reference {
        Some(f) => Some(fs::metadata(path(f)).map_err(|e| format!("failed to get attributes of '{}': {}", f, reason(&e)))?.mode() & 0o7777),
        None => None,
    };
    let spec = match reference {
        Some(mode) => format!("{:o}", mode),
        None if o.operands.is_empty() => return Err("usage: chmod [-Rvcf] MODE FILE...".into()),
        None => o.operands.remove(0),
    };
    if o.operands.is_empty() {
        return Err("usage: chmod [-Rvcf] MODE FILE...".into());
    }
    apply_mode(&spec, 0, false)?;
    // `=rw` without saying whom leaves out what the umask takes away.
    let umask = {
        // SAFETY: umask has no memory-safety preconditions; the old mask is put back.
        unsafe {
            let m = libc::umask(0);
            libc::umask(m);
            m as u32
        }
    };
    let bare = spec.starts_with(['=', '+', '-']);
    let mut rc = 0;
    for file in &o.operands {
        // A symlink given directly is followed; links found while recursing are skipped.
        let root = fs::canonicalize(path(file)).unwrap_or_else(|_| path(file));
        let res = walk(&root, o.recursive, &mut |p, m| {
            if m.file_type().is_symlink() {
                return;
            }
            let Ok(mut mode) = apply_mode(&spec, m.mode(), m.is_dir()) else { return };
            if bare {
                mode &= !(umask & !(m.mode() & 0o777));
                if spec.starts_with('=') {
                    mode &= !umask;
                }
            }
            let old = m.mode() & 0o7777;
            let shown = if p == root { file.clone() } else { p.display().to_string() };
            if let Err(e) = fs::set_permissions(p, fs::Permissions::from_mode(mode)) {
                if !o.quiet {
                    eprintln!("chmod: changing permissions of '{}': {}", shown, reason(&e));
                }
                rc = 1;
                return;
            }
            let symbols = |mode: u32| mode_bits(mode);
            if old != mode && (o.verbose || o.changes) {
                println!("mode of '{}' changed from {:04o} ({}) to {:04o} ({})", shown, old, symbols(old), mode, symbols(mode));
            } else if o.verbose {
                println!("mode of '{}' retained as {:04o} ({})", shown, mode, symbols(mode));
            }
        });
        if let Err(e) = res {
            if !o.quiet {
                eprintln!("chmod: cannot access '{}': {}", file, reason(&e));
            }
            rc = 1;
        }
    }
    Ok(rc)
}

/// `rwxr-sr-t` for the permission bits.
fn mode_bits(mode: u32) -> String {
    let mut s: Vec<char> = (0..9).map(|i| if mode & (0o400 >> i) != 0 { "rwx".as_bytes()[i % 3] as char } else { '-' }).collect();
    for (bit, at, c) in [(0o4000, 2, 's'), (0o2000, 5, 's'), (0o1000, 8, 't')] {
        if mode & bit != 0 {
            s[at] = if s[at] == 'x' { c } else { c.to_ascii_uppercase() };
        }
    }
    s.into_iter().collect()
}

/// `USER[:GROUP]` as chown takes it: names (from passwd/group lines split on ':') or
/// numbers; `USER:` is the user's own login group, `:GROUP` changes only the group.
fn owner_spec(spec: &str, users: &[Vec<String>], groups: &[Vec<String>]) -> Result<(Option<u32>, Option<u32>), String> {
    let id_in = |entries: &[Vec<String>], name: &str| -> Option<u32> {
        name.parse().ok().or_else(|| entries.iter().find(|f| f.len() > 2 && f[0] == name).and_then(|f| f[2].parse().ok())).or((name == "root").then_some(0))
    };
    let (u, g) = match spec.split_once(':') {
        Some((u, g)) => (u, Some(g)),
        None => (spec, None),
    };
    let uid = match u {
        "" => None,
        name => Some(id_in(users, name).ok_or_else(|| format!("invalid user: '{}'", name))?),
    };
    let gid = match g {
        None => None,
        // `USER:`: the group the account logs in with.
        Some("") if !u.is_empty() => {
            let login = users.iter().find(|f| f.len() > 3 && (f[0] == u || f[2] == u)).and_then(|f| f[3].parse().ok());
            Some(login.or(uid.filter(|&n| n == 0)).ok_or_else(|| format!("invalid user: '{}'", u))?)
        }
        Some("") => None,
        Some(name) => Some(id_in(groups, name).ok_or_else(|| format!("invalid group: '{}'", name))?),
    };
    if uid.is_none() && gid.is_none() {
        return Err(format!("invalid owner: '{}'", spec));
    }
    Ok((uid, gid))
}

fn chown(args: &[String]) -> Res {
    let mut o = owner_options("chown", args, "RvcfhHLP")?;
    let (users, groups) = (super::sysutils::passwd_entries(), super::sysutils::group_entries());
    let (uid, gid) = match &o.reference {
        Some(f) => {
            let m = fs::metadata(path(f)).map_err(|e| format!("failed to get attributes of '{}': {}", f, reason(&e)))?;
            (Some(m.uid()), Some(m.gid()))
        }
        None => {
            if o.operands.is_empty() {
                return Err("usage: chown [-R] USER[:GROUP] FILE...".into());
            }
            let mut spec = o.operands.remove(0);
            // The old `user.group` spelling.
            if !spec.contains(':') && spec.contains('.') && !users.iter().any(|f| f.first() == Some(&spec)) {
                eprintln!("chown: warning: '.' should be ':': '{}'", spec);
                spec = spec.replacen('.', ":", 1);
            }
            owner_spec(&spec, &users, &groups)?
        }
    };
    let from = match &o.from {
        Some(f) => Some(owner_spec(f, &users, &groups)?),
        None => None,
    };
    if o.operands.is_empty() {
        return Err("usage: chown [-R] USER[:GROUP] FILE...".into());
    }
    let mut rc = 0;
    for file in &o.operands {
        let res = walk(&path(file), o.recursive, &mut |p, m| {
            if from.is_some_and(|(u, g)| u.is_some_and(|u| u != m.uid()) || g.is_some_and(|g| g != m.gid())) {
                return;
            }
            if let Err(e) = std::os::unix::fs::lchown(p, uid, gid) {
                if !o.quiet {
                    eprintln!("chown: changing ownership of '{}': {}", p.display(), reason(&e));
                }
                rc = 1;
                return;
            }
            let changed = uid.is_some_and(|u| u != m.uid()) || gid.is_some_and(|g| g != m.gid());
            if o.verbose || (o.changes && changed) {
                let how = if changed { "changed ownership of" } else { "ownership of" };
                let tail = if changed { "" } else { " retained" };
                println!("{} '{}'{}", how, p.display(), tail);
            }
        });
        if let Err(e) = res {
            if !o.quiet {
                eprintln!("chown: cannot access '{}': {}", file, reason(&e));
            }
            rc = 1;
        }
    }
    Ok(rc)
}

/// `p` made absolute with `.` and `..` worked out by name alone.
fn tidy(p: &Path) -> PathBuf {
    let full = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::from("/");
    for part in full.components() {
        match part {
            std::path::Component::Normal(n) => out.push(n),
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// Follow every link there is; what does not exist is kept as named.
fn resolve_missing(p: &Path) -> PathBuf {
    let full = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::from("/");
    for part in full.components() {
        match part {
            std::path::Component::Normal(n) => {
                out.push(n);
                if let Ok(real) = fs::canonicalize(&out) {
                    out = real;
                }
            }
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// `target` as seen from the directory `from`.
fn relative(target: &Path, from: &Path) -> PathBuf {
    let (t, f): (Vec<_>, Vec<_>) = (target.components().collect(), from.components().collect());
    let same = t.iter().zip(&f).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in same..f.len() {
        out.push("..");
    }
    for part in &t[same..] {
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

fn readlink(args: &[String], always_canonical: bool) -> Res {
    let cmd = if always_canonical { "realpath" } else { "readlink" };
    let args = super::longopts::expand(cmd, args);
    let o = Opts::parse(&args, "femnqsvzLP", "12")?;
    if o.args.is_empty() {
        return Err("missing operand".into());
    }
    let mut rc = 0;
    let base = o.value('2').map(|d| resolve_missing(&path(d)));
    let from = o.value('1').map(|d| resolve_missing(&path(d))).or_else(|| base.clone());
    for a in &o.args {
        let name = path(a);
        let res = if o.has('s') {
            Ok(tidy(&name))
        } else if o.has('m') {
            Ok(resolve_missing(&name))
        } else if o.has('e') {
            fs::canonicalize(&name)
        } else if o.has('f') || always_canonical {
            // Only the last part may be missing.
            fs::canonicalize(&name).or_else(|e| {
                let parent = name.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
                match (name.file_name(), fs::canonicalize(parent)) {
                    (Some(last), Ok(dir)) => Ok(dir.join(last)),
                    _ => Err(e),
                }
            })
        } else {
            fs::read_link(&name)
        };
        match res {
            Ok(mut p) => {
                if let Some(from) = &from {
                    // --relative-base leaves what lies outside it absolute.
                    if base.as_ref().is_none_or(|b| p.starts_with(b)) {
                        p = relative(&p, from);
                    }
                }
                let end = if o.has('n') { "" } else if o.has('z') { "\0" } else { "\n" };
                print!("{}{}", p.display(), end);
            }
            Err(e) => {
                if (always_canonical && !o.has('q')) || o.has('v') {
                    eprintln!("{}: {}: {}", cmd, a, reason(&e));
                }
                rc = 1;
            }
        }
    }
    Ok(rc)
}

fn base_of(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { "" } else { "/" };
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn basename(args: &[String]) -> Res {
    let args = super::longopts::expand("basename", args);
    let o = Opts::parse(&args, "az", "s")?;
    let many = o.has('a') || o.value('s').is_some();
    let (names, suffix) = match (many, o.args.as_slice()) {
        (_, []) => return Err("missing operand".into()),
        (true, names) => (names, o.value('s').map(str::to_string)),
        (false, [name]) => (std::slice::from_ref(name), None),
        (false, [name, suffix]) => (std::slice::from_ref(name), Some(suffix.clone())),
        (false, [_, _, extra, ..]) => return Err(format!("extra operand '{}'", extra)),
    };
    let end = if o.has('z') { '\0' } else { '\n' };
    for name in names {
        let base = base_of(name);
        let base = suffix.as_deref().and_then(|s| base.strip_suffix(s)).filter(|s| !s.is_empty()).unwrap_or(base);
        print!("{}{}", base, end);
    }
    Ok(0)
}

fn dirname(args: &[String]) -> Res {
    let args = super::longopts::expand("dirname", args);
    let o = Opts::parse(&args, "z", "")?;
    if o.args.is_empty() {
        return Err("missing operand".into());
    }
    let end = if o.has('z') { '\0' } else { '\n' };
    for path in &o.args {
        let t = path.trim_end_matches('/');
        let dir = match t.rfind('/') {
            Some(i) => {
                let above = t[..i].trim_end_matches('/');
                if above.is_empty() { "/" } else { above }
            }
            // Nothing but slashes is the root; a plain name lives here.
            None if t.is_empty() && !path.is_empty() => "/",
            None => ".",
        };
        print!("{}{}", dir, end);
    }
    Ok(0)
}

fn stat(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    let kind = match mode_string(&m).chars().next() {
        Some('d') => "directory",
        Some('l') => "symbolic link",
        Some('c') => "character special file",
        Some('b') => "block special file",
        Some('p') => "fifo",
        Some('s') => "socket",
        _ => "regular file",
    };
    println!("  File: {}", p.display());
    println!(
        "  Size: {:<10} Blocks: {:<7} IO Block: {:<6} {}",
        m.len(),
        m.blocks(),
        m.blksize(),
        kind
    );
    println!(
        "Device: {:<12} Inode: {:<11} Links: {}",
        m.dev(),
        m.ino(),
        m.nlink()
    );
    println!(
        "Access: ({:04o}/{})  Uid: ({}/{})  Gid: ({}/{})",
        m.mode() & 0o7777,
        mode_string(&m),
        m.uid(),
        user_name(m.uid()),
        m.gid(),
        user_name(m.gid())
    );
    for (label, t) in [("Access", m.atime()), ("Modify", m.mtime()), ("Change", m.ctime())] {
        println!("{}: {}", label, fmt_time(t, "%Y-%m-%d %H:%M:%S"));
    }
    Ok(())
}

enum Test {
    Name(String, bool),
    Type(char),
    Size(char, u64),
    Mtime(char, i64),
    Empty,
}

fn signed(v: &str) -> (char, &str) {
    match v.chars().next() {
        Some(c @ ('+' | '-')) => (c, &v[1..]),
        _ => ('=', v),
    }
}

fn compare(sign: char, actual: i64, wanted: i64) -> bool {
    match sign {
        '+' => actual > wanted,
        '-' => actual < wanted,
        _ => actual == wanted,
    }
}

fn find(args: &[String]) -> Res {
    let split = args
        .iter()
        .position(|a| a.starts_with('-') || a == "!")
        .unwrap_or(args.len());
    let roots = if split == 0 {
        vec![".".to_string()]
    } else {
        args[..split].to_vec()
    };
    let mut tests: Vec<(bool, Test)> = Vec::new();
    let (mut maxdepth, mut mindepth) = (usize::MAX, 0);
    let (mut delete, mut print0, mut exec) = (false, false, None);
    let mut negate = false;
    let mut it = args[split..].iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("missing argument to '{}'", a))
        };
        let test = match a.as_str() {
            "!" | "-not" => {
                negate = !negate;
                continue;
            }
            "-name" => Test::Name(value()?, false),
            "-iname" => Test::Name(value()?.to_lowercase(), true),
            "-type" => Test::Type(value()?.chars().next().unwrap_or('f')),
            "-size" => {
                let v = value()?;
                let (sign, rest) = signed(&v);
                let (num, unit) = match rest.chars().last() {
                    Some('c') => (&rest[..rest.len() - 1], 1),
                    Some('k') => (&rest[..rest.len() - 1], 1 << 10),
                    Some('M') => (&rest[..rest.len() - 1], 1 << 20),
                    Some('G') => (&rest[..rest.len() - 1], 1 << 30),
                    _ => (rest, 512),
                };
                let n: u64 = num.parse().map_err(|_| format!("invalid size '{}'", v))?;
                Test::Size(sign, n * unit)
            }
            "-mtime" => {
                let v = value()?;
                let (sign, rest) = signed(&v);
                Test::Mtime(sign, rest.parse().map_err(|_| format!("invalid time '{}'", v))?)
            }
            "-empty" => Test::Empty,
            "-maxdepth" => {
                maxdepth = value()?.parse().map_err(|_| "invalid depth")?;
                continue;
            }
            "-mindepth" => {
                mindepth = value()?.parse().map_err(|_| "invalid depth")?;
                continue;
            }
            "-print" => continue,
            "-print0" => {
                print0 = true;
                continue;
            }
            "-delete" => {
                delete = true;
                continue;
            }
            "-exec" => {
                let mut cmd = Vec::new();
                loop {
                    match it.next() {
                        Some(x) if x == ";" => break,
                        Some(x) => cmd.push(x.clone()),
                        None => return Err("-exec: missing terminating ';'".into()),
                    }
                }
                if cmd.is_empty() {
                    return Err("-exec: missing command".into());
                }
                exec = Some(cmd);
                continue;
            }
            // Rejecting unknown predicates matters: ignoring one could widen a -delete.
            other => return Err(format!("unknown predicate '{}'", other)),
        };
        tests.push((negate, test));
        negate = false;
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let matches = |p: &Path, m: &fs::Metadata| {
        tests.iter().all(|(neg, t)| {
            let hit = match t {
                Test::Name(pat, icase) => {
                    let n = unicode::from_os(p.file_name().unwrap_or(p.as_os_str()));
                    if *icase {
                        glob_match(pat, &n.to_lowercase())
                    } else {
                        glob_match(pat, &n)
                    }
                }
                Test::Type(c) => {
                    let k = mode_string(m).chars().next().unwrap_or('-');
                    k == *c || (*c == 'f' && k == '-')
                }
                Test::Size(s, bytes) => compare(*s, m.len() as i64, *bytes as i64),
                Test::Mtime(s, days) => compare(*s, (now - m.mtime()) / 86400, *days),
                Test::Empty => {
                    if m.is_dir() {
                        fs::read_dir(p).is_ok_and(|mut d| d.next().is_none())
                    } else {
                        m.is_file() && m.len() == 0
                    }
                }
            };
            hit != *neg
        })
    };

    let mut rc = 0;
    let mut stack: Vec<(PathBuf, usize)> = roots.iter().rev().map(|r| (path(r), 0)).collect();
    let mut doomed: Vec<(PathBuf, bool)> = Vec::new();
    while let Some((p, depth)) = stack.pop() {
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("find: '{}': {}", p.display(), e);
                rc = 1;
                continue;
            }
        };
        if m.is_dir() && depth < maxdepth {
            match fs::read_dir(&p) {
                Ok(rd) => {
                    let mut kids: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                    kids.sort();
                    stack.extend(kids.into_iter().rev().map(|k| (k, depth + 1)));
                }
                Err(e) => {
                    eprintln!("find: '{}': {}", p.display(), e);
                    rc = 1;
                }
            }
        }
        if depth < mindepth || !matches(&p, &m) {
            continue;
        }
        if let Some(cmd) = &exec {
            let argv: Vec<String> = cmd
                .iter()
                .map(|c| c.replace("{}", &unicode::from_os(p.as_os_str())))
                .collect();
            let _ = io::stdout().flush();
            let os: Vec<_> = argv.iter().map(|a| unicode::to_os(a)).collect();
            if let Err(e) = std::process::Command::new(&os[0]).args(&os[1..]).status() {
                eprintln!("find: {}: {}", argv[0], e);
                rc = 1;
            }
        } else if delete {
            doomed.push((p, m.is_dir()));
        } else {
            // The name's own bytes, so `find | xargs rm` reaches names that are not UTF-8.
            let mut out = io::stdout().lock();
            let _ = out.write_all(p.as_os_str().as_bytes());
            let _ = out.write_all(if print0 { b"\0" } else { b"\n" });
        }
    }
    // Children were discovered after their parents, so delete in reverse.
    for (p, is_dir) in doomed.into_iter().rev() {
        let res = if is_dir {
            fs::remove_dir(&p)
        } else {
            fs::remove_file(&p)
        };
        if let Err(e) = res {
            eprintln!("find: cannot delete '{}': {}", p.display(), e);
            rc = 1;
        }
    }
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_columns_count_screen_columns() {
        let names = ["a", "café-日本.txt", "b"];
        let widths: Vec<usize> = names.iter().map(|n| unicode::str_width(n)).collect();
        // The CJK name is 13 columns (11 characters): columns of 15 fit 5 in 80.
        assert_eq!(layout(&widths, 80), (1, 15));
        assert_eq!(layout(&widths, 30), (2, 15));
        assert_eq!(layout(&widths, 10), (3, 15));
        assert_eq!(layout(&[], 80), (1, 3));
    }

    #[test]
    fn modes() {
        assert_eq!(apply_mode("755", 0, false).unwrap(), 0o755);
        assert_eq!(apply_mode("u+x", 0o644, false).unwrap(), 0o744);
        assert_eq!(apply_mode("go-r,u=rwx", 0o644, false).unwrap(), 0o700);
        assert_eq!(apply_mode("a+X", 0o644, false).unwrap(), 0o644);
        assert!(apply_mode("zz", 0, false).is_err());
    }
}

#[cfg(test)]
mod chown_tests {
    use super::owner_spec;

    fn lines(text: &str) -> Vec<Vec<String>> {
        text.lines().map(|l| l.split(':').map(String::from).collect()).collect()
    }

    #[test]
    fn chown_takes_names_numbers_and_the_login_group() {
        let users = lines("root:x:0:0::/root:/bin/sh\nmoodjair:x:1000:1000::/data/home/moodjair:/bin/sh\ntester:x:1001:1001::/data/home/tester:/bin/sh");
        let groups = lines("root:x:0:\nmoodjair:x:1000:\nwheel:x:10:moodjair");
        let spec = |s: &str| owner_spec(s, &users, &groups);
        assert_eq!(spec("moodjair"), Ok((Some(1000), None)));
        assert_eq!(spec("tester:moodjair"), Ok((Some(1001), Some(1000))));
        assert_eq!(spec("1001:1001"), Ok((Some(1001), Some(1001))));
        assert_eq!(spec("root:root"), Ok((Some(0), Some(0))));
        // The login group, even when it has no line in /etc/group (adduser's accounts).
        assert_eq!(spec("tester:"), Ok((Some(1001), Some(1001))));
        assert_eq!(spec(":wheel"), Ok((None, Some(10))));
        assert_eq!(spec("nobody-here"), Err("invalid user: 'nobody-here'".into()));
        assert_eq!(spec("tester:nogroup"), Err("invalid group: 'nogroup'".into()));
        assert!(spec(":").is_err());
        assert!(spec("").is_err());
    }
}
