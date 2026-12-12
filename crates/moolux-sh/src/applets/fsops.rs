//! cp, mv, rm, ln, touch, mkdir, rmdir with the GNU options and messages.

use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::{emsg, path};
use crate::unicode;

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "cp" => cp(args),
        "mv" => mv(args),
        "rm" => rm(args),
        "ln" => ln(args),
        "touch" => touch(args),
        "mkdir" => mkdir(args),
        "rmdir" => rmdir(args),
        _ => return None,
    })
}

// ───────────── option parsing ─────────────

struct Parsed {
    flags: Vec<(char, Option<String>)>,
    operands: Vec<String>,
}

impl Parsed {
    fn has(&self, c: char) -> bool {
        self.flags.iter().any(|f| f.0 == c)
    }

    fn value(&self, c: char) -> Option<&str> {
        self.flags.iter().rev().find(|f| f.0 == c).and_then(|f| f.1.as_deref())
    }

    fn values(&self, c: char) -> Vec<&str> {
        self.flags.iter().filter(|f| f.0 == c).filter_map(|f| f.1.as_deref()).collect()
    }
}

/// `longs`: (name, letter, takes: 0 none / 1 required / 2 optional).
fn parse(cmd: &str, args: &[String], plain: &str, valued: &str, longs: &[(&str, char, u8)]) -> Result<Parsed, String> {
    let mut flags = Vec::new();
    let mut operands = Vec::new();
    let mut i = 0;
    let bad = |what: String| format!("{}\nTry '{} --help' for more information.", what, cmd);
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "--" {
            operands.extend(args[i..].iter().cloned());
            break;
        }
        if let Some(l) = a.strip_prefix("--") {
            let (name, val) = match l.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (l, None),
            };
            let exact: Vec<_> = longs.iter().filter(|x| x.0 == name).collect();
            let c: Vec<_> = if exact.is_empty() { longs.iter().filter(|x| x.0.starts_with(name)).collect() } else { exact };
            let mut letters: Vec<char> = c.iter().map(|x| x.1).collect();
            letters.dedup();
            if letters.len() != 1 {
                return Err(bad(format!("{} option '--{}'", if letters.is_empty() { "unrecognized" } else { "ambiguous" }, name)));
            }
            let (_, letter, takes) = *c[0];
            let v = match takes {
                1 => Some(match val {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i - 1).cloned().ok_or_else(|| bad(format!("option '--{}' requires an argument", name)))?
                    }
                }),
                2 => val,
                _ => {
                    if val.is_some() {
                        return Err(bad(format!("option '--{}' doesn't allow an argument", name)));
                    }
                    None
                }
            };
            flags.push((letter, v));
        } else if a.starts_with('-') && a.len() > 1 {
            let cs: Vec<char> = a[1..].chars().collect();
            let mut k = 0;
            while k < cs.len() {
                let c = cs[k];
                k += 1;
                if valued.contains(c) {
                    let v = if k < cs.len() {
                        let v: String = cs[k..].iter().collect();
                        k = cs.len();
                        v
                    } else {
                        i += 1;
                        args.get(i - 1).cloned().ok_or_else(|| bad(format!("option requires an argument -- '{}'", c)))?
                    };
                    flags.push((c, Some(v)));
                } else if plain.contains(c) {
                    flags.push((c, None));
                } else {
                    return Err(bad(format!("invalid option -- '{}'", c)));
                }
            }
        } else {
            operands.push(a.clone());
        }
    }
    Ok(Parsed { flags, operands })
}

fn q(s: &str) -> String {
    format!("'{}'", unicode::shown(s))
}

fn confirm(prompt: &str) -> bool {
    eprint!("{}", prompt);
    let _ = io::stderr().flush();
    let mut l = String::new();
    io::stdin().lock().read_line(&mut l).ok();
    l.trim_start().starts_with(['y', 'Y'])
}

// ───────────── backups ─────────────

#[derive(Clone, Copy, PartialEq)]
enum Backup {
    None,
    Simple,
    Numbered,
    Existing,
}

fn backup_mode(p: &Parsed) -> Result<Backup, String> {
    let ctl = p.value('V').map(String::from).or_else(|| p.flags.iter().find(|f| f.0 == 'b').and_then(|f| f.1.clone())).or_else(|| if p.has('b') || p.has('V') { std::env::var("VERSION_CONTROL").ok() } else { None });
    if !p.has('b') && !p.has('V') {
        return Ok(Backup::None);
    }
    Ok(match ctl.as_deref() {
        None | Some("") | Some("existing") | Some("nil") => Backup::Existing,
        Some("none") | Some("off") => Backup::None,
        Some("numbered") | Some("t") => Backup::Numbered,
        Some("simple") | Some("never") => Backup::Simple,
        Some(o) => return Err(format!("invalid argument '{}' for 'backup type'", o)),
    })
}

fn backup_name(dst: &Path, mode: Backup, suffix: &str) -> PathBuf {
    let base = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let numbered = |n: u32| dst.with_file_name(format!("{}.~{}~", base, n));
    let highest = || (1..).take_while(|n| numbered(*n).exists()).last().unwrap_or(0);
    match mode {
        Backup::Numbered => numbered(highest() + 1),
        Backup::Existing if highest() > 0 => numbered(highest() + 1),
        _ => dst.with_file_name(format!("{}{}", base, suffix)),
    }
}

fn make_backup(dst: &Path, mode: Backup, suffix: &str) -> io::Result<()> {
    if mode == Backup::None || fs::symlink_metadata(dst).is_err() {
        return Ok(());
    }
    fs::rename(dst, backup_name(dst, mode, suffix))
}

// ───────────── cp ─────────────

struct CopyCfg {
    recursive: bool,
    force: bool,
    interactive: bool,
    no_clobber: bool,
    update: bool,
    verbose: bool,
    link: bool,
    symlink: bool,
    deref_all: bool,
    deref_cmdline: bool,
    no_deref: bool,
    preserve_mode: bool,
    preserve_own: bool,
    preserve_time: bool,
    preserve_links: bool,
    attrs_only: bool,
    remove_dest: bool,
    one_fs: bool,
    backup: Backup,
    suffix: String,
    parents: bool,
    is_mv: bool,
    seen: std::cell::RefCell<std::collections::HashMap<(u64, u64), PathBuf>>,
}

const CP_LONGS: &[(&str, char, u8)] = &[
    ("archive", 'a', 0), ("attributes-only", 'A', 0), ("backup", 'b', 2), ("copy-contents", 'K', 0), ("dereference", 'L', 0),
    ("force", 'f', 0), ("interactive", 'i', 0), ("link", 'l', 0), ("no-clobber", 'n', 0), ("no-dereference", 'P', 0),
    ("no-preserve", 'N', 1), ("no-target-directory", 'T', 0), ("one-file-system", 'x', 0), ("parents", 'R' as char, 0), ("preserve", 'p', 2),
    ("recursive", 'r', 0), ("reflink", 'F', 2), ("remove-destination", 'D', 0), ("sparse", 'S', 1), ("strip-trailing-slashes", 'Z', 0),
    ("suffix", 'S', 1), ("symbolic-link", 's', 0), ("target-directory", 't', 1), ("update", 'u', 2), ("verbose", 'v', 0), ("context", 'z', 2),
    ("help", 'h', 0), ("version", 'W', 0),
];

fn cp(args: &[String]) -> Res {
    // --parents and -R/-r conflict in the letter table above; normalise first.
    let args: Vec<String> = args.iter().map(|a| if a == "--parents" { "--parents-x".into() } else { a.clone() }).collect();
    let longs: Vec<(&str, char, u8)> = CP_LONGS.iter().map(|l| if l.0 == "parents" { ("parents-x", '\u{1}', 0) } else { *l }).collect();
    let p = parse("cp", &args, "adfilnpPrRsuvxHLTbZ", "StV", &longs)?;
    if p.has('W') {
        println!("cp (MooRust coreutils) 9.5");
        return Ok(0);
    }
    let preserve_list: Vec<String> = p.values('p').iter().flat_map(|v| v.split(',').map(String::from)).collect();
    let no_preserve: Vec<String> = p.values('N').iter().flat_map(|v| v.split(',').map(String::from)).collect();
    let archive = p.has('a');
    let long_p = p.flags.iter().any(|f| f.0 == 'p' && f.1.is_some());
    let all = archive || preserve_list.iter().any(|x| x == "all");
    let has = |what: &str| (all || preserve_list.iter().any(|x| x == what) || (p.has('p') && !long_p)) && !no_preserve.iter().any(|x| x == what || x == "all");
    let mut cfg = CopyCfg {
        recursive: p.has('r') || p.has('R') || archive,
        force: p.has('f'),
        interactive: p.has('i'),
        no_clobber: p.has('n'),
        update: p.has('u'),
        verbose: p.has('v'),
        link: p.has('l'),
        symlink: p.has('s'),
        deref_all: p.has('L'),
        deref_cmdline: p.has('H'),
        no_deref: p.has('P') || p.has('d') || archive,
        preserve_mode: has("mode"),
        preserve_own: has("ownership"),
        preserve_time: has("timestamps"),
        preserve_links: has("links") || p.has('d') || archive,
        attrs_only: p.has('A'),
        remove_dest: p.has('D'),
        one_fs: p.has('x'),
        backup: backup_mode(&p)?,
        suffix: p.value('S').map(String::from).or_else(|| std::env::var("SIMPLE_BACKUP_SUFFIX").ok()).unwrap_or_else(|| "~".into()),
        parents: p.has('\u{1}'),
        is_mv: false,
        seen: Default::default(),
    };
    if cfg.recursive && !p.has('L') && !p.has('H') && !p.has('P') {
        cfg.no_deref = true;
    }
    if p.has('L') {
        cfg.no_deref = false;
    }
    let mut ops = p.operands.clone();
    let target_dir = p.value('t').map(String::from);
    let no_target_dir = p.has('T');
    if p.has('Z') {
        for o in &mut ops {
            while o.len() > 1 && o.ends_with('/') {
                o.pop();
            }
        }
    }
    transfer("cp", &mut ops, target_dir, no_target_dir, &cfg, &|s, d, cfg| copy_item(s, d, cfg, true))
}

/// Shared operand handling for cp, mv and ln: SOURCE... DEST, -t, -T.
fn transfer(cmd: &str, ops: &mut Vec<String>, target_dir: Option<String>, no_target_dir: bool, cfg: &CopyCfg, f: &dyn Fn(&str, &Path, &CopyCfg) -> io::Result<()>) -> Res {
    let (sources, dest): (Vec<String>, String) = match target_dir {
        Some(t) => {
            if ops.is_empty() {
                return Err(format!("missing file operand\nTry '{} --help' for more information.", cmd));
            }
            (ops.clone(), t)
        }
        None => {
            if ops.is_empty() {
                return Err(format!("missing file operand\nTry '{} --help' for more information.", cmd));
            }
            if ops.len() == 1 {
                return Err(format!("missing destination file operand after {}\nTry '{} --help' for more information.", q(&ops[0]), cmd));
            }
            let d = ops.pop().unwrap();
            (ops.clone(), d)
        }
    };
    let dest_path = path(&dest);
    let dest_is_dir = fs::metadata(&dest_path).map(|m| m.is_dir()).unwrap_or(false);
    if no_target_dir && sources.len() > 1 {
        return Err(format!("extra operand {}\nTry '{} --help' for more information.", q(&sources[1]), cmd));
    }
    if (sources.len() > 1 || cfg.parents) && !dest_is_dir {
        return Err(format!("target {} is not a directory", q(&dest)));
    }
    let mut rc = 0;
    for s in &sources {
        let target = if dest_is_dir && !no_target_dir {
            if cfg.parents {
                dest_path.join(s.trim_start_matches('/'))
            } else {
                let base = Path::new(s.trim_end_matches('/')).file_name().map(|n| n.to_os_string());
                match base {
                    Some(b) => dest_path.join(b),
                    None => dest_path.join(s),
                }
            }
        } else {
            dest_path.clone()
        };
        if cfg.parents {
            if let Some(par) = target.parent() {
                let _ = fs::create_dir_all(par);
            }
        }
        if let Err(e) = f(s, &target, cfg) {
            let msg = emsg(&e);
            eprintln!("{}: {}", cmd, msg);
            rc = 1;
        }
    }
    Ok(rc)
}

fn err_at(what: &str, name: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{} {}: {}", what, q(&unicode::from_os(name.as_os_str())), emsg(&e)))
}

fn copy_item(src: &str, dst: &Path, cfg: &CopyCfg, top: bool) -> io::Result<()> {
    let sp = path(src);
    let follow = cfg.deref_all || (top && cfg.deref_cmdline) || !cfg.no_deref;
    let sm = if follow { fs::metadata(&sp) } else { fs::symlink_metadata(&sp) };
    let sm = match sm {
        Ok(m) => m,
        Err(e) => {
            // A dangling link may still be copied as a link.
            if follow && fs::symlink_metadata(&sp).is_ok() && !cfg.deref_all {
                fs::symlink_metadata(&sp)?
            } else {
                return Err(err_at("cannot stat", &sp, e));
            }
        }
    };
    let dm = fs::symlink_metadata(dst).ok();
    if let Some(d) = &dm {
        if d.dev() == sm.dev() && d.ino() == sm.ino() && !(cfg.is_mv && false) {
            if sm.file_type().is_symlink() && !follow || cfg.backup != Backup::None && false {
                // fall through
            } else if cfg.backup == Backup::None {
                return Err(io::Error::other(format!("{} and {} are the same file", q(src), q(&unicode::from_os(dst.as_os_str())))));
            }
        }
    }
    if sm.is_dir() {
        if !cfg.recursive {
            eprintln!("cp: -r not specified; omitting directory {}", q(src));
            return Err(io::Error::other("\u{0}skip"));
        }
        match &dm {
            Some(d) if !d.is_dir() => {
                return Err(io::Error::other(format!("cannot overwrite non-directory {} with directory {}", q(&unicode::from_os(dst.as_os_str())), q(src))));
            }
            Some(_) => {}
            None => {
                fs::create_dir(dst).map_err(|e| err_at("cannot create directory", dst, e))?;
            }
        }
        if cfg.verbose {
            println!("{} -> {}", q(src), q(&unicode::from_os(dst.as_os_str())));
        }
        let mut names: Vec<_> = fs::read_dir(&sp).map_err(|e| err_at("cannot access", &sp, e))?.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        names.sort();
        let mut first_err: Option<io::Error> = None;
        for n in names {
            let child_src = format!("{}/{}", src.trim_end_matches('/'), unicode::from_os(&n));
            if cfg.one_fs && fs::metadata(path(&child_src)).map(|m| m.dev() != sm.dev()).unwrap_or(false) {
                continue;
            }
            if let Err(e) = copy_item(&child_src, &dst.join(&n), cfg, false) {
                if e.to_string() != "\u{0}skip" {
                    eprintln!("cp: {}", emsg(&e));
                }
                first_err.get_or_insert(e);
            }
        }
        apply_attrs(&sm, dst, cfg, true);
        return match first_err {
            Some(_) => Err(io::Error::other("\u{0}skip")),
            None => Ok(()),
        };
    }
    // Existing destination handling.
    if let Some(d) = &dm {
        if d.is_dir() && !sm.is_dir() {
            return Err(io::Error::other(format!("cannot overwrite directory {} with non-directory", q(&unicode::from_os(dst.as_os_str())))));
        }
        if cfg.no_clobber {
            return Ok(());
        }
        if cfg.update && d.mtime() >= sm.mtime() && (d.mtime(), d.mtime_nsec()) >= (sm.mtime(), sm.mtime_nsec()) {
            return Ok(());
        }
        if cfg.interactive && !confirm(&format!("cp: overwrite {}? ", q(&unicode::from_os(dst.as_os_str())))) {
            return Err(io::Error::other("\u{0}skip"));
        }
        if cfg.backup != Backup::None {
            make_backup(dst, cfg.backup, &cfg.suffix).map_err(|e| err_at("cannot backup", dst, e))?;
        } else if cfg.remove_dest {
            let _ = fs::remove_file(dst);
        }
    }
    // Hard-link bookkeeping for -d / -a.
    if cfg.preserve_links && sm.nlink() > 1 && !sm.file_type().is_symlink() {
        let key = (sm.dev(), sm.ino());
        if let Some(first) = cfg.seen.borrow().get(&key) {
            let _ = fs::remove_file(dst);
            fs::hard_link(first, dst).map_err(|e| err_at("cannot create hard link", dst, e))?;
            if cfg.verbose {
                println!("{} -> {}", q(src), q(&unicode::from_os(dst.as_os_str())));
            }
            return Ok(());
        }
        cfg.seen.borrow_mut().insert(key, dst.to_path_buf());
    }
    if cfg.verbose {
        let dname = unicode::from_os(dst.as_os_str());
        if cfg.backup != Backup::None && dm.is_some() {
            println!("{} -> {} (backup: {})", q(src), q(&dname), q(&unicode::from_os(backup_name(dst, cfg.backup, &cfg.suffix).as_os_str())));
        } else {
            println!("{} -> {}", q(src), q(&dname));
        }
    }
    if cfg.link {
        let _ = fs::remove_file(dst);
        return fs::hard_link(&sp, dst).map_err(|e| err_at("cannot create hard link", dst, e));
    }
    if cfg.symlink {
        let _ = fs::remove_file(dst);
        let target = if sp.is_absolute() { sp.clone() } else { std::env::current_dir()?.join(&sp) };
        return symlink(&target, dst).map_err(|e| err_at("cannot create symbolic link", dst, e));
    }
    let ft = sm.file_type();
    if ft.is_symlink() {
        let t = fs::read_link(&sp)?;
        if dm.is_some() {
            let _ = fs::remove_file(dst);
        }
        return symlink(&t, dst).map_err(|e| err_at("cannot create symbolic link", dst, e));
    }
    if ft.is_fifo() || ft.is_char_device() || ft.is_block_device() || ft.is_socket() {
        if !cfg.recursive {
            // Copy the data of a device/fifo like a regular file.
            return copy_data(&sp, dst, &sm, cfg, dm.is_some());
        }
        let c = std::ffi::CString::new(dst.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mknod with a valid path.
        let r = unsafe { libc::mknod(c.as_ptr(), sm.mode(), sm.rdev()) };
        if r != 0 {
            return Err(err_at("cannot create special file", dst, io::Error::last_os_error()));
        }
        return Ok(());
    }
    copy_data(&sp, dst, &sm, cfg, dm.is_some())
}

fn copy_data(sp: &Path, dst: &Path, sm: &fs::Metadata, cfg: &CopyCfg, existed: bool) -> io::Result<()> {
    let mut input = fs::File::open(sp).map_err(|e| err_at("cannot open", sp, e))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true);
    if cfg.attrs_only {
        opts.create(true);
    } else {
        opts.create(true).truncate(true);
    }
    // New files get the source mode minus the umask; with -p the whole mode.
    use std::os::unix::fs::OpenOptionsExt;
    opts.mode(sm.mode() & 0o7777);
    let mut out = match opts.open(dst) {
        Ok(f) => f,
        Err(e) if cfg.force && existed => {
            let _ = fs::remove_file(dst);
            opts.open(dst).map_err(|e2| err_at("cannot create regular file", dst, if e2.kind() == io::ErrorKind::NotFound { e } else { e2 }))?
        }
        Err(e) => return Err(err_at("cannot create regular file", dst, e)),
    };
    if !cfg.attrs_only {
        io::copy(&mut input, &mut out).map_err(|e| err_at("error writing", dst, e))?;
    }
    drop(out);
    apply_attrs(sm, dst, cfg, !existed);
    Ok(())
}

fn apply_attrs(sm: &fs::Metadata, dst: &Path, cfg: &CopyCfg, created: bool) {
    let c = match std::ffi::CString::new(dst.as_os_str().as_encoded_bytes()) {
        Ok(c) => c,
        Err(_) => return,
    };
    if cfg.preserve_own {
        // SAFETY: chown on a valid path.
        unsafe { libc::lchown(c.as_ptr(), sm.uid(), sm.gid()) };
    }
    if cfg.preserve_mode {
        let _ = fs::set_permissions(dst, fs::Permissions::from_mode(sm.mode() & 0o7777));
    } else if created && sm.is_dir() {
        // New directories follow the source permissions through the umask.
        let _ = fs::set_permissions(dst, fs::Permissions::from_mode(sm.mode() & 0o7777 & !umask()));
    }
    if cfg.preserve_time {
        let ts = [libc::timespec { tv_sec: sm.atime(), tv_nsec: sm.atime_nsec() }, libc::timespec { tv_sec: sm.mtime(), tv_nsec: sm.mtime_nsec() }];
        // SAFETY: utimensat with two valid timespecs.
        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    }
}

fn umask() -> u32 {
    // SAFETY: umask(0) then restore.
    unsafe {
        let m = libc::umask(0);
        libc::umask(m);
        m as u32
    }
}

// ───────────── mv ─────────────

fn mv(args: &[String]) -> Res {
    let p = parse(
        "mv", args, "finuvbTZ", "StV",
        &[("backup", 'b', 2), ("force", 'f', 0), ("interactive", 'i', 0), ("no-clobber", 'n', 0), ("no-target-directory", 'T', 0), ("suffix", 'S', 1),
          ("target-directory", 't', 1), ("update", 'u', 2), ("verbose", 'v', 0), ("strip-trailing-slashes", 'Z', 0), ("help", 'h', 0), ("version", 'W', 0)],
    )?;
    let cfg = CopyCfg {
        recursive: true, force: p.has('f'), interactive: p.has('i') && !p.has('f') && !p.has('n'), no_clobber: p.has('n'), update: p.has('u'), verbose: p.has('v'),
        link: false, symlink: false, deref_all: false, deref_cmdline: false, no_deref: true, preserve_mode: true, preserve_own: true, preserve_time: true,
        preserve_links: true, attrs_only: false, remove_dest: false, one_fs: false, backup: backup_mode(&p)?,
        suffix: p.value('S').map(String::from).or_else(|| std::env::var("SIMPLE_BACKUP_SUFFIX").ok()).unwrap_or_else(|| "~".into()),
        parents: false, is_mv: true, seen: Default::default(),
    };
    let mut ops = p.operands.clone();
    if p.has('Z') {
        for o in &mut ops {
            while o.len() > 1 && o.ends_with('/') {
                o.pop();
            }
        }
    }
    let r = transfer("mv", &mut ops, p.value('t').map(String::from), p.has('T'), &cfg, &|s, d, cfg| move_item(s, d, cfg));
    r
}

fn move_item(src: &str, dst: &Path, cfg: &CopyCfg) -> io::Result<()> {
    let sp = path(src);
    let sm = fs::symlink_metadata(&sp).map_err(|e| err_at("cannot stat", &sp, e))?;
    let dm = fs::symlink_metadata(dst).ok();
    if let Some(d) = &dm {
        if d.dev() == sm.dev() && d.ino() == sm.ino() {
            return Err(io::Error::other(format!("{} and {} are the same file", q(src), q(&unicode::from_os(dst.as_os_str())))));
        }
        if cfg.no_clobber {
            return Ok(());
        }
        if cfg.update && (d.mtime(), d.mtime_nsec()) >= (sm.mtime(), sm.mtime_nsec()) {
            return Ok(());
        }
        if d.is_dir() && !sm.is_dir() {
            return Err(io::Error::other(format!("cannot overwrite directory {} with non-directory", q(&unicode::from_os(dst.as_os_str())))));
        }
        if sm.is_dir() && !d.is_dir() {
            return Err(io::Error::other(format!("cannot overwrite non-directory {} with directory {}", q(&unicode::from_os(dst.as_os_str())), q(src))));
        }
        let writable = d.file_type().is_symlink() || d.mode() & 0o222 != 0;
        let tty = io::IsTerminal::is_terminal(&io::stdin());
        if cfg.interactive || (!cfg.force && !writable && tty) {
            let prompt = if cfg.interactive { format!("mv: overwrite {}? ", q(&unicode::from_os(dst.as_os_str()))) } else { format!("mv: replace {}, overriding mode {:04o} ({})? ", q(&unicode::from_os(dst.as_os_str())), d.mode() & 0o7777, super::files::mode_string(d)) };
            if !confirm(&prompt) {
                return Ok(());
            }
        }
        if cfg.backup != Backup::None {
            make_backup(dst, cfg.backup, &cfg.suffix).map_err(|e| err_at("cannot backup", dst, e))?;
        }
    }
    let dname = unicode::from_os(dst.as_os_str());
    match fs::rename(&sp, dst) {
        Ok(()) => {
            if cfg.verbose {
                if cfg.backup != Backup::None && dm.is_some() {
                    println!("renamed {} -> {} (backup: {})", q(src), q(&dname), q(&unicode::from_os(backup_name(dst, cfg.backup, &cfg.suffix).as_os_str())));
                } else {
                    println!("renamed {} -> {}", q(src), q(&dname));
                }
            }
            Ok(())
        }
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            let mut c2 = CopyCfg { seen: Default::default(), ..clone_cfg(cfg) };
            c2.verbose = false;
            c2.interactive = false;
            c2.backup = Backup::None;
            if dm.as_ref().map(|d| d.is_dir()).unwrap_or(false) && sm.is_dir() {
                // moving a directory over an empty directory
            }
            copy_item(src, dst, &c2, true)?;
            remove_all(&sp)?;
            if cfg.verbose {
                println!("copied {} -> {}", q(src), q(&dname));
            }
            Ok(())
        }
        Err(e) => Err(io::Error::new(e.kind(), format!("cannot move {} to {}: {}", q(src), q(&dname), emsg(&e)))),
    }
}

fn clone_cfg(c: &CopyCfg) -> CopyCfg {
    CopyCfg {
        recursive: c.recursive, force: c.force, interactive: c.interactive, no_clobber: c.no_clobber, update: c.update, verbose: c.verbose, link: c.link,
        symlink: c.symlink, deref_all: c.deref_all, deref_cmdline: c.deref_cmdline, no_deref: c.no_deref, preserve_mode: c.preserve_mode,
        preserve_own: c.preserve_own, preserve_time: c.preserve_time, preserve_links: c.preserve_links, attrs_only: c.attrs_only, remove_dest: c.remove_dest,
        one_fs: c.one_fs, backup: c.backup, suffix: c.suffix.clone(), parents: c.parents, is_mv: c.is_mv, seen: Default::default(),
    }
}

fn remove_all(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    if m.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

// ───────────── rm ─────────────

fn rm(args: &[String]) -> Res {
    let p = parse(
        "rm", args, "fiIrRdv", "",
        &[("force", 'f', 0), ("interactive", 'i', 2), ("recursive", 'r', 0), ("dir", 'd', 0), ("verbose", 'v', 0), ("one-file-system", 'x', 0),
          ("preserve-root", 'P', 2), ("no-preserve-root", 'N', 0), ("help", 'h', 0), ("version", 'W', 0)],
    )?;
    let force = p.has('f');
    let mut interactive = p.has('i') && !force;
    let mut once = p.has('I');
    if let Some(v) = p.flags.iter().find(|f| f.0 == 'i').and_then(|f| f.1.clone()) {
        match v.as_str() {
            "never" | "no" | "none" => interactive = false,
            "once" => once = true,
            _ => interactive = true,
        }
    }
    let recursive = p.has('r') || p.has('R');
    if p.operands.is_empty() {
        if force {
            return Ok(0);
        }
        return Err("missing operand\nTry 'rm --help' for more information.".into());
    }
    let cfg = RmCfg { force, interactive, recursive, dirs: p.has('d'), verbose: p.has('v'), no_preserve_root: p.has('N'), one_fs: p.has('x') };
    if once && (p.operands.len() > 3 || recursive) {
        let what = if recursive { format!("rm: remove {} argument{} recursively? ", p.operands.len(), if p.operands.len() == 1 { "" } else { "s" }) } else { format!("rm: remove {} arguments? ", p.operands.len()) };
        if !confirm(&what) {
            return Ok(0);
        }
    }
    let mut rc = 0;
    for o in &p.operands {
        if rm_one(&path(o), o, &cfg, true, None) == 1 {
            rc = 1;
        }
    }
    Ok(rc)
}

struct RmCfg {
    force: bool,
    interactive: bool,
    recursive: bool,
    dirs: bool,
    verbose: bool,
    no_preserve_root: bool,
    one_fs: bool,
}

/// Returns 0 on success, 1 on error, 2 when the user declined.
fn rm_one(p: &Path, shown: &str, cfg: &RmCfg, top: bool, dev: Option<u64>) -> i32 {
    let m = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) => {
            if cfg.force && e.kind() == io::ErrorKind::NotFound {
                return 0;
            }
            eprintln!("rm: cannot remove {}: {}", q(shown), emsg(&e));
            return 1;
        }
    };
    if top && shown.trim_end_matches('/').is_empty() && shown.starts_with('/') && !cfg.no_preserve_root && m.is_dir() && cfg.recursive {
        eprintln!("rm: it is dangerous to operate recursively on '/'\nrm: use --no-preserve-root to override this failsafe");
        return 1;
    }
    if m.is_dir() {
        if !cfg.recursive {
            if cfg.dirs {
                if cfg.interactive && !confirm(&format!("rm: remove directory {}? ", q(shown))) {
                    return 2;
                }
                return match fs::remove_dir(p) {
                    Ok(()) => {
                        if cfg.verbose {
                            println!("removed directory {}", q(shown));
                        }
                        0
                    }
                    Err(e) => {
                        eprintln!("rm: cannot remove {}: {}", q(shown), emsg(&e));
                        1
                    }
                };
            }
            eprintln!("rm: cannot remove {}: Is a directory", q(shown));
            return 1;
        }
        if matches!(p.file_name().map(|n| n.to_string_lossy().to_string()).as_deref(), Some(".") | Some("..")) || shown.ends_with("/.") || shown.ends_with("/..") || shown == "." || shown == ".." {
            eprintln!("rm: refusing to remove '.' or '..' directory: skipping {}", q(shown));
            return 1;
        }
        if cfg.interactive && !confirm(&format!("rm: descend into directory {}? ", q(shown))) {
            return 2;
        }
        if cfg.one_fs && dev.map(|d| d != m.dev()).unwrap_or(false) {
            eprintln!("rm: skipping {}, since it's on a different device", q(shown));
            return 1;
        }
        let mut rc = 0;
        let mut names: Vec<_> = match fs::read_dir(p) {
            Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect(),
            Err(e) => {
                eprintln!("rm: cannot remove {}: {}", q(shown), emsg(&e));
                return 1;
            }
        };
        names.sort();
        for n in names {
            let child_shown = if shown.ends_with('/') { format!("{}{}", shown, unicode::from_os(&n)) } else { format!("{}/{}", shown, unicode::from_os(&n)) };
            let r = rm_one(&p.join(&n), &child_shown, cfg, false, Some(m.dev()));
            if r == 1 {
                rc = 1;
            } else if r == 2 {
                rc = rc.max(2);
            }
        }
        if rc != 0 {
            return rc.min(1).max(if rc == 2 { 2 } else { 0 });
        }
        if cfg.interactive && !confirm(&format!("rm: remove directory {}? ", q(shown))) {
            return 2;
        }
        return match fs::remove_dir(p) {
            Ok(()) => {
                if cfg.verbose {
                    println!("removed directory {}", q(shown));
                }
                0
            }
            Err(e) => {
                eprintln!("rm: cannot remove {}: {}", q(shown), emsg(&e));
                1
            }
        };
    }
    let kind = if m.file_type().is_symlink() { "symbolic link" } else if m.len() == 0 && m.is_file() { "regular empty file" } else if m.is_file() { "regular file" } else if m.file_type().is_fifo() { "fifo" } else if m.file_type().is_socket() { "socket" } else if m.file_type().is_char_device() { "character special file" } else { "block special file" };
    let writable = m.file_type().is_symlink() || m.mode() & 0o200 != 0;
    let tty = io::IsTerminal::is_terminal(&io::stdin());
    if cfg.interactive {
        if !confirm(&format!("rm: remove {} {}? ", kind, q(shown))) {
            return 2;
        }
    } else if !cfg.force && !writable && tty && !confirm(&format!("rm: remove write-protected {} {}? ", kind, q(shown))) {
        return 2;
    }
    match fs::remove_file(p) {
        Ok(()) => {
            if cfg.verbose {
                println!("removed {}", q(shown));
            }
            0
        }
        Err(e) => {
            eprintln!("rm: cannot remove {}: {}", q(shown), emsg(&e));
            1
        }
    }
}

// ───────────── ln ─────────────

fn ln(args: &[String]) -> Res {
    let p = parse(
        "ln", args, "sfinvbrTLPd", "StV",
        &[("symbolic", 's', 0), ("force", 'f', 0), ("interactive", 'i', 0), ("no-dereference", 'n', 0), ("verbose", 'v', 0), ("backup", 'b', 2),
          ("relative", 'r', 0), ("no-target-directory", 'T', 0), ("logical", 'L', 0), ("physical", 'P', 0), ("suffix", 'S', 1),
          ("target-directory", 't', 1), ("directory", 'F', 0), ("help", 'h', 0), ("version", 'W', 0)],
    )?;
    let mut ops = p.operands.clone();
    let target_dir = p.value('t').map(String::from);
    let symbolic = p.has('s');
    let backup = backup_mode(&p)?;
    let suffix = p.value('S').map(String::from).unwrap_or_else(|| "~".into());
    let (force, interactive, verbose, relative, nodref) = (p.has('f'), p.has('i') && !p.has('f'), p.has('v'), p.has('r'), p.has('n'));
    if ops.is_empty() {
        return Err("missing file operand\nTry 'ln --help' for more information.".into());
    }
    // `ln TARGET` links into the current directory.
    if ops.len() == 1 && target_dir.is_none() {
        ops.push(".".into());
    }
    let (sources, dest) = match target_dir {
        Some(t) => (ops.clone(), t),
        None => {
            let d = ops.pop().unwrap();
            (ops.clone(), d)
        }
    };
    let dest_path = path(&dest);
    let dest_is_dir = if nodref { fs::symlink_metadata(&dest_path).map(|m| m.is_dir()).unwrap_or(false) } else { fs::metadata(&dest_path).map(|m| m.is_dir()).unwrap_or(false) };
    if p.has('T') && sources.len() > 1 {
        return Err(format!("extra operand {}\nTry 'ln --help' for more information.", q(&sources[1])));
    }
    if sources.len() > 1 && !dest_is_dir {
        return Err(format!("target {} is not a directory", q(&dest)));
    }
    let mut rc = 0;
    for s in &sources {
        let target = if dest_is_dir && !p.has('T') {
            match Path::new(s.trim_end_matches('/')).file_name() {
                Some(b) => dest_path.join(b),
                None => dest_path.join(s),
            }
        } else {
            dest_path.clone()
        };
        let tname = unicode::from_os(target.as_os_str());
        let res = (|| -> io::Result<()> {
            if fs::symlink_metadata(&target).is_ok() {
                if interactive && !confirm(&format!("ln: replace {}? ", q(&tname))) {
                    return Ok(());
                }
                if !force && !interactive && backup == Backup::None {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("failed to create {} link {}: File exists", if symbolic { "symbolic" } else { "hard" }, q(&tname))));
                }
                if backup != Backup::None {
                    make_backup(&target, backup, &suffix)?;
                } else if fs::symlink_metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
                    return Err(io::Error::other(format!("{}: cannot overwrite directory", q(&tname))));
                } else {
                    fs::remove_file(&target)?;
                }
            }
            if symbolic {
                let content: PathBuf = if relative {
                    let abs_src = fs::canonicalize(path(s)).unwrap_or_else(|_| std::env::current_dir().unwrap_or_default().join(path(s)));
                    let tdir = target.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
                    let abs_dir = fs::canonicalize(&tdir).unwrap_or(tdir);
                    relpath(&abs_src, &abs_dir)
                } else {
                    path(s)
                };
                symlink(&content, &target).map_err(|e| io::Error::new(e.kind(), format!("failed to create symbolic link {}: {}", q(&tname), emsg(&e))))?;
            } else {
                let sp = path(s);
                let sp = if p.has('P') || !p.has('L') { sp } else { fs::canonicalize(&sp).unwrap_or(sp) };
                fs::hard_link(&sp, &target).map_err(|e| {
                    let why = if e.kind() == io::ErrorKind::NotFound && fs::symlink_metadata(&sp).is_err() { format!("failed to access {}: No such file or directory", q(s)) } else { format!("failed to create hard link {} => {}: {}", q(&tname), q(s), emsg(&e)) };
                    io::Error::new(e.kind(), why)
                })?;
            }
            if verbose {
                println!("{} {} {}", q(&tname), if symbolic { "->" } else { "=>" }, q(s));
            }
            Ok(())
        })();
        if let Err(e) = res {
            eprintln!("ln: {}", emsg(&e));
            rc = 1;
        }
    }
    Ok(rc)
}

fn relpath(target: &Path, from_dir: &Path) -> PathBuf {
    let t: Vec<_> = target.components().collect();
    let f: Vec<_> = from_dir.components().collect();
    let common = t.iter().zip(&f).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..f.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

// ───────────── touch ─────────────

fn parse_t_stamp(s: &str) -> Option<i64> {
    // [[CC]YY]MMDDhhmm[.ss]
    let (main, secs) = match s.split_once('.') {
        Some((m, sec)) => (m, sec.parse::<i32>().ok()?),
        None => (s, 0),
    };
    if !main.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let now = super::system::now_secs();
    // SAFETY: localtime_r and mktime on plain data.
    unsafe {
        super::system::load_zone();
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        let n = main.len();
        let (year, rest) = match n {
            12 => (main[..4].parse::<i32>().ok()?, &main[4..]),
            10 => {
                let y: i32 = main[..2].parse().ok()?;
                (if y < 69 { 2000 + y } else { 1900 + y }, &main[2..])
            }
            8 => (tm.tm_year + 1900, main),
            _ => return None,
        };
        tm.tm_year = year - 1900;
        tm.tm_mon = rest[0..2].parse::<i32>().ok()? - 1;
        tm.tm_mday = rest[2..4].parse().ok()?;
        tm.tm_hour = rest[4..6].parse().ok()?;
        tm.tm_min = rest[6..8].parse().ok()?;
        tm.tm_sec = secs;
        tm.tm_isdst = -1;
        let t = libc::mktime(&mut tm);
        (t != -1).then_some(t as i64)
    }
}

fn touch(args: &[String]) -> Res {
    let p = parse(
        "touch", args, "acfmh", "dtrT",
        &[("time", 'T', 1), ("no-create", 'c', 0), ("date", 'd', 1), ("reference", 'r', 1), ("no-dereference", 'h', 0), ("help", 'H', 0), ("version", 'W', 0)],
    )?;
    if p.operands.is_empty() {
        return Err("missing file operand\nTry 'touch --help' for more information.".into());
    }
    let (mut set_a, mut set_m) = (p.has('a'), p.has('m'));
    if let Some(w) = p.value('T') {
        match w {
            "atime" | "access" | "use" => set_a = true,
            "mtime" | "modify" => set_m = true,
            _ => return Err(format!("invalid argument '{}' for '--time'", w)),
        }
    }
    if !set_a && !set_m {
        set_a = true;
        set_m = true;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let mut stamp: (i64, i64) = (now.as_secs() as i64, now.subsec_nanos() as i64);
    let mut explicit = false;
    if let Some(r) = p.value('r') {
        let m = fs::metadata(path(r)).map_err(|e| format!("failed to get attributes of {}: {}", q(r), emsg(&e)))?;
        stamp = (m.mtime(), m.mtime_nsec());
        explicit = true;
    }
    let mut ref_both: Option<((i64, i64), (i64, i64))> = None;
    if let Some(r) = p.value('r') {
        let m = fs::metadata(path(r)).map_err(|e| format!("failed to get attributes of {}: {}", q(r), emsg(&e)))?;
        ref_both = Some(((m.atime(), m.atime_nsec()), (m.mtime(), m.mtime_nsec())));
    }
    if let Some(d) = p.value('d') {
        let nsec = d.strip_prefix('@').and_then(|e| e.split_once('.')).map(|x| format!("{:0<9}", x.1)[..9].parse::<i64>().unwrap_or(0)).unwrap_or(0);
        let secs = super::datecmd::parse(d, stamp.0).map_err(|_| format!("invalid date format {}", q(d)))?;
        stamp = (secs, nsec);
        explicit = true;
        ref_both = None;
    }
    if let Some(t) = p.value('t') {
        let secs = parse_t_stamp(t).ok_or_else(|| format!("invalid date format {}", q(t)))?;
        stamp = (secs, 0);
        explicit = true;
        ref_both = None;
    }
    let _ = explicit;
    let mut rc = 0;
    for f in &p.operands {
        let pb = if f == "-" { PathBuf::from("/dev/stdout") } else { path(f) };
        let exists = fs::symlink_metadata(&pb).is_ok();
        if !exists {
            if p.has('c') {
                continue;
            }
            if let Err(e) = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&pb) {
                eprintln!("touch: cannot touch {}: {}", q(f), emsg(&e));
                rc = 1;
                continue;
            }
        }
        let (a, m) = match ref_both {
            Some((a, m)) => (a, m),
            None => (stamp, stamp),
        };
        let omit = libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT };
        let ts = [
            if set_a { libc::timespec { tv_sec: a.0 as _, tv_nsec: a.1 as _ } } else { omit },
            if set_m { libc::timespec { tv_sec: m.0 as _, tv_nsec: m.1 as _ } } else { omit },
        ];
        let c = std::ffi::CString::new(pb.as_os_str().as_encoded_bytes()).unwrap_or_default();
        let flag = if p.has('h') { libc::AT_SYMLINK_NOFOLLOW } else { 0 };
        // SAFETY: utimensat with a valid path and two timespecs.
        if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), flag) } != 0 {
            let e = io::Error::last_os_error();
            eprintln!("touch: setting times of {}: {}", q(f), emsg(&e));
            rc = 1;
        }
    }
    Ok(rc)
}

// ───────────── mkdir / rmdir ─────────────

fn mkdir(args: &[String]) -> Res {
    let p = parse("mkdir", args, "pvZ", "m", &[("parents", 'p', 0), ("verbose", 'v', 0), ("mode", 'm', 1), ("context", 'Z', 2), ("help", 'h', 0), ("version", 'W', 0)])?;
    if p.operands.is_empty() {
        return Err("missing operand\nTry 'mkdir --help' for more information.".into());
    }
    let mode = match p.value('m') {
        Some(m) => Some(u32::from_str_radix(m, 8).or_else(|_| super::files::apply_mode(m, 0o777 & !umask(), true)).map_err(|_| format!("invalid mode {}", q(m)))?),
        None => None,
    };
    let mut rc = 0;
    for d in &p.operands {
        let pb = path(d);
        let res = (|| -> io::Result<()> {
            if p.has('p') {
                let mut cur = PathBuf::new();
                let comps: Vec<_> = pb.components().collect();
                for (i, c) in comps.iter().enumerate() {
                    cur.push(c);
                    if cur.is_dir() {
                        continue;
                    }
                    fs::create_dir(&cur)?;
                    if p.has('v') {
                        println!("mkdir: created directory {}", q(&unicode::from_os(cur.as_os_str())));
                    }
                    if i + 1 == comps.len() {
                        if let Some(m) = mode {
                            fs::set_permissions(&cur, fs::Permissions::from_mode(m))?;
                        }
                    }
                }
                Ok(())
            } else {
                fs::create_dir(&pb)?;
                if let Some(m) = mode {
                    fs::set_permissions(&pb, fs::Permissions::from_mode(m))?;
                }
                if p.has('v') {
                    println!("mkdir: created directory {}", q(d));
                }
                Ok(())
            }
        })();
        if let Err(e) = res {
            eprintln!("mkdir: cannot create directory {}: {}", q(d), emsg(&e));
            rc = 1;
        }
    }
    Ok(rc)
}

fn rmdir(args: &[String]) -> Res {
    let p = parse("rmdir", args, "pv", "", &[("parents", 'p', 0), ("verbose", 'v', 0), ("ignore-fail-on-non-empty", 'i', 0), ("help", 'h', 0), ("version", 'W', 0)])?;
    if p.operands.is_empty() {
        return Err("missing operand\nTry 'rmdir --help' for more information.".into());
    }
    let mut rc = 0;
    for d in &p.operands {
        let mut cur = d.trim_end_matches('/').to_string();
        if cur.is_empty() {
            cur = "/".into();
        }
        loop {
            let pb = path(&cur);
            if p.has('v') {
                println!("rmdir: removing directory, {}", q(&cur));
            }
            if let Err(e) = fs::remove_dir(&pb) {
                let ignore = p.has('i') && matches!(e.raw_os_error(), Some(libc::ENOTEMPTY) | Some(libc::EEXIST));
                if !ignore {
                    eprintln!("rmdir: failed to remove {}: {}", q(&cur), emsg(&e));
                    rc = 1;
                }
                break;
            }
            if !p.has('p') {
                break;
            }
            match cur.rfind('/') {
                Some(i) if i > 0 => cur.truncate(i),
                _ => break,
            }
        }
    }
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn option_parsing() {
        let p = parse("cp", &s(&["-rv", "--target-directory=d", "a", "b"]), "rv", "", &[("target-directory", 't', 1)]).unwrap();
        assert!(p.has('r') && p.has('v'));
        assert_eq!(p.value('t'), Some("d"));
        assert_eq!(p.operands, s(&["a", "b"]));
        assert!(parse("x", &s(&["--bogus"]), "", "", &[]).is_err());
    }

    #[test]
    fn t_stamps() {
        unsafe { std::env::set_var("TZ", "UTC0") };
        assert_eq!(parse_t_stamp("202001020304"), Some(1577934240));
        assert_eq!(parse_t_stamp("202001020304.05"), Some(1577934245));
        assert_eq!(parse_t_stamp("2001020304"), Some(1577934240));
    }

    #[test]
    fn relative_links() {
        assert_eq!(relpath(Path::new("/a/b/c"), Path::new("/a/d")), PathBuf::from("../b/c"));
        assert_eq!(relpath(Path::new("/a"), Path::new("/a")), PathBuf::from("."));
    }

    #[test]
    fn backups() {
        let d = std::env::temp_dir().join(format!("fsops-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let f = d.join("x");
        fs::write(&f, "1").unwrap();
        make_backup(&f, Backup::Numbered, "~").unwrap();
        assert!(d.join("x.~1~").exists());
        fs::write(&f, "2").unwrap();
        make_backup(&f, Backup::Existing, "~").unwrap();
        assert!(d.join("x.~2~").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
