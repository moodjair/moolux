//! System-facing utilities: dd, printenv, mkfifo, mknod, truncate, fallocate, install, nproc,
//! groups, getent, logname, hostid, nice, renice, tty, stty, chgrp, lsof.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::time::Instant;

use super::{emsg, longopts, path, Opts};

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "dd" => dd(args),
        "printenv" => printenv(args),
        "mkfifo" => mkfifo(args),
        "mknod" => mknod(args),
        "truncate" => truncate(args),
        "fallocate" => fallocate(args),
        "install" => install(args),
        "nproc" => nproc(args),
        "groups" => groups(args),
        "getent" => getent(args),
        "logname" => logname(),
        "hostid" => {
            // SAFETY: plain libc call.
            println!("{:08x}", unsafe { libc::gethostid() } as u32);
            Ok(0)
        }
        "nice" => nice(args),
        "renice" => renice(args),
        "tty" => tty(args),
        "stty" => stty(args),
        "chgrp" => chgrp(args),
        "lsof" => lsof(args),
        _ => return None,
    })
}

// ───────────────────────────── names ─────────────────────────────

pub fn passwd_entries() -> Vec<Vec<String>> {
    fs::read_to_string("/etc/passwd").unwrap_or_default().lines().filter(|l| !l.starts_with('#')).map(|l| l.split(':').map(String::from).collect()).collect()
}

pub fn group_entries() -> Vec<Vec<String>> {
    fs::read_to_string("/etc/group").unwrap_or_default().lines().filter(|l| !l.starts_with('#')).map(|l| l.split(':').map(String::from).collect()).collect()
}

pub fn uid_of(name: &str) -> Option<u32> {
    if let Ok(n) = name.parse() {
        return Some(n);
    }
    passwd_entries().iter().find(|f| f.len() > 2 && f[0] == name).and_then(|f| f[2].parse().ok()).or((name == "root").then_some(0))
}

pub fn gid_of(name: &str) -> Option<u32> {
    if let Ok(n) = name.parse() {
        return Some(n);
    }
    group_entries().iter().find(|f| f.len() > 2 && f[0] == name).and_then(|f| f[2].parse().ok()).or((name == "root").then_some(0))
}

pub fn group_name(gid: u32) -> String {
    group_entries().iter().find(|f| f.len() > 2 && f[2].parse() == Ok(gid)).map(|f| f[0].clone()).unwrap_or_else(|| if gid == 0 { "root".into() } else { gid.to_string() })
}

fn cstr(p: &str) -> Result<CString, String> {
    CString::new(crate::unicode::to_bytes(p)).map_err(|_| "path contains a NUL byte".to_string())
}

fn mode_arg(m: &str) -> Result<u32, String> {
    u32::from_str_radix(m, 8).or_else(|_| super::files::apply_mode(m, 0o666 & !current_umask(), false)).map_err(|_| format!("invalid mode '{}'", m))
}

fn current_umask() -> u32 {
    // SAFETY: umask only swaps the process mask; restored at once.
    unsafe {
        let m = libc::umask(0o022);
        libc::umask(m);
        m
    }
}

// ───────────────────────────── dd ─────────────────────────────

fn dd_num(s: &str) -> Result<u64, String> {
    let mut total: u64 = 1;
    for part in s.split('x') {
        let t = part.trim();
        let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
        let (num, suf) = t.split_at(split);
        let n: u64 = num.parse().map_err(|_| format!("invalid number: '{}'", s))?;
        let mul: u64 = match suf {
            "" | "c" => 1,
            "w" => 2,
            "b" => 512,
            "k" | "K" | "KiB" => 1024,
            "kB" => 1000,
            "M" | "MiB" => 1 << 20,
            "MB" => 1_000_000,
            "G" | "GiB" => 1 << 30,
            "GB" => 1_000_000_000,
            "T" => 1 << 40,
            _ => return Err(format!("invalid number: '{}'", s)),
        };
        total = total.checked_mul(n * mul).ok_or_else(|| format!("invalid number: '{}'", s))?;
    }
    Ok(total)
}

fn human(n: u64, si: bool) -> String {
    let (base, units): (f64, [&str; 7]) = if si { (1000.0, ["B", "kB", "MB", "GB", "TB", "PB", "EB"]) } else { (1024.0, ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]) };
    let mut x = n as f64;
    let mut k = 0;
    while x >= base && k < 6 {
        x /= base;
        k += 1;
    }
    if k == 0 {
        format!("{} B", n)
    } else if x < 10.0 {
        format!("{:.1} {}", x, units[k])
    } else {
        format!("{:.0} {}", x, units[k])
    }
}

fn dd_summary(full_in: u64, part_in: u64, full_out: u64, part_out: u64, bytes: u64, secs: f64) -> String {
    let rate = if secs > 0.0 { format!("{}/s", human((bytes as f64 / secs) as u64, true).replace(" B", " B")) } else { "Infinity B/s".into() };
    format!(
        "{}+{} records in\n{}+{} records out\n{} bytes ({}, {}) copied, {:.5} s, {}",
        full_in, part_in, full_out, part_out, bytes, human(bytes, true), human(bytes, false), secs, rate
    )
}

fn dd(args: &[String]) -> Res {
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for a in args {
        if a == "--help" || a == "--version" {
            println!("dd [if=FILE] [of=FILE] [bs=N] [ibs=N] [obs=N] [count=N] [skip=N] [seek=N] [conv=...] [status=...]");
            return Ok(0);
        }
        match a.split_once('=') {
            Some((k, v)) => {
                kv.insert(k, v);
            }
            None => return Err(format!("unrecognized operand '{}'", a)),
        }
    }
    for k in kv.keys() {
        if !["if", "of", "bs", "ibs", "obs", "cbs", "count", "skip", "seek", "iseek", "oseek", "conv", "status", "iflag", "oflag"].contains(k) {
            return Err(format!("unrecognized operand '{}={}'", k, kv[k]));
        }
    }
    let bs = kv.get("bs").map(|v| dd_num(v)).transpose()?;
    let ibs = bs.or(kv.get("ibs").map(|v| dd_num(v)).transpose()?).unwrap_or(512) as usize;
    let obs = bs.or(kv.get("obs").map(|v| dd_num(v)).transpose()?).unwrap_or(512) as usize;
    if ibs == 0 || obs == 0 {
        return Err("invalid number: '0'".into());
    }
    let count = kv.get("count").map(|v| dd_num(v)).transpose()?;
    let skip = kv.get("skip").or(kv.get("iseek")).map(|v| dd_num(v)).transpose()?.unwrap_or(0);
    let seek = kv.get("seek").or(kv.get("oseek")).map(|v| dd_num(v)).transpose()?.unwrap_or(0);
    let conv: Vec<&str> = kv.get("conv").map(|c| c.split(',').collect()).unwrap_or_default();
    for c in &conv {
        if !["notrunc", "sync", "noerror", "ucase", "lcase", "swab", "excl", "nocreat", "fsync", "fdatasync", "block", "unblock", "sparse"].contains(c) {
            return Err(format!("invalid conversion: '{}'", c));
        }
    }
    let status = kv.get("status").copied().unwrap_or("");
    let oflag = kv.get("oflag").copied().unwrap_or("");
    let iflag = kv.get("iflag").copied().unwrap_or("");
    let mut input: Box<dyn Read> = match kv.get("if") {
        Some(f) => Box::new(fs::File::open(path(f)).map_err(|e| format!("failed to open '{}': {}", f, emsg(&e)))?),
        None => Box::new(io::stdin()),
    };
    let mut seekable_out = false;
    let mut output: Box<dyn Write> = match kv.get("of") {
        Some(f) => {
            let mut oo = fs::OpenOptions::new();
            oo.write(true);
            if conv.contains(&"excl") {
                oo.create_new(true);
            } else if !conv.contains(&"nocreat") {
                oo.create(true);
            }
            if oflag.contains("append") {
                oo.append(true);
            }
            if oflag.contains("sync") {
                oo.custom_flags(libc::O_SYNC);
            }
            let mut file = oo.open(path(f)).map_err(|e| format!("failed to open '{}': {}", f, emsg(&e)))?;
            let is_reg = file.metadata().map(|m| m.is_file()).unwrap_or(false);
            if seek > 0 || (!conv.contains(&"notrunc") && is_reg) {
                let pos = seek * obs as u64;
                if file.seek(SeekFrom::Start(pos)).is_ok() {
                    seekable_out = true;
                }
                if !conv.contains(&"notrunc") && is_reg {
                    let _ = file.set_len(pos);
                }
            }
            Box::new(file)
        }
        None => {
            let mut so = io::stdout();
            if seek > 0 {
                let _ = so.flush();
            }
            Box::new(so)
        }
    };
    let _ = (seekable_out, iflag);
    // Skip input: seek when possible, otherwise read and discard.
    if skip > 0 {
        let n = skip * ibs as u64;
        let mut left = n;
        let mut buf = vec![0u8; ibs.max(4096)];
        while left > 0 {
            let want = (left as usize).min(buf.len());
            match input.read(&mut buf[..want]) {
                Ok(0) | Err(_) => break,
                Ok(k) => left -= k as u64,
            }
        }
    }
    let start = Instant::now();
    let (mut full_in, mut part_in, mut full_out, mut part_out, mut bytes) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut pending: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; ibs];
    let mut last_report = Instant::now();
    let mut blocks = 0u64;
    let mut write_block = |data: &[u8], output: &mut Box<dyn Write>, full_out: &mut u64, part_out: &mut u64, bytes: &mut u64| -> Result<(), String> {
        output.write_all(data).map_err(|e| format!("writing to output: {}", emsg(&e)))?;
        *bytes += data.len() as u64;
        if data.len() == obs {
            *full_out += 1;
        } else {
            *part_out += 1;
        }
        Ok(())
    };
    loop {
        if let Some(c) = count {
            if blocks >= c {
                break;
            }
        }
        let n = match input.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("dd: error reading input: {}", emsg(&e));
                if conv.contains(&"noerror") {
                    0
                } else {
                    return Ok(1);
                }
            }
        };
        if n == 0 {
            break;
        }
        blocks += 1;
        let mut chunk = buf[..n].to_vec();
        if n == ibs {
            full_in += 1;
        } else {
            part_in += 1;
            if conv.contains(&"sync") {
                chunk.resize(ibs, 0);
            }
        }
        if conv.contains(&"ucase") {
            chunk.make_ascii_uppercase();
        }
        if conv.contains(&"lcase") {
            chunk.make_ascii_lowercase();
        }
        if conv.contains(&"swab") {
            for p in chunk.chunks_exact_mut(2) {
                p.swap(0, 1);
            }
        }
        pending.extend_from_slice(&chunk);
        while pending.len() >= obs {
            let rest = pending.split_off(obs);
            write_block(&pending, &mut output, &mut full_out, &mut part_out, &mut bytes)?;
            pending = rest;
        }
        if status == "progress" && last_report.elapsed().as_secs_f64() >= 1.0 {
            eprint!("\r{} bytes ({}, {}) copied, {:.0} s, {}/s", bytes, human(bytes, true), human(bytes, false), start.elapsed().as_secs_f64(), human((bytes as f64 / start.elapsed().as_secs_f64()) as u64, true));
            last_report = Instant::now();
        }
    }
    if !pending.is_empty() {
        write_block(&pending, &mut output, &mut full_out, &mut part_out, &mut bytes)?;
    }
    let _ = output.flush();
    if conv.contains(&"fsync") || conv.contains(&"fdatasync") {
        // SAFETY: sync(2) takes no arguments.
        unsafe { libc::sync() };
    }
    let secs = start.elapsed().as_secs_f64();
    match status {
        "none" => {}
        "noxfer" => eprintln!("{}+{} records in\n{}+{} records out", full_in, part_in, full_out, part_out),
        "progress" => eprintln!("\r{}", dd_summary(full_in, part_in, full_out, part_out, bytes, secs)),
        _ => eprintln!("{}", dd_summary(full_in, part_in, full_out, part_out, bytes, secs)),
    }
    Ok(0)
}

// ───────────────────────────── small ones ─────────────────────────────

fn printenv(args: &[String]) -> Res {
    let args = longopts::expand("printenv", args);
    let o = Opts::parse(&args, "0", "")?;
    let end = if o.has('0') { '\0' } else { '\n' };
    if o.args.is_empty() {
        for (k, v) in std::env::vars_os() {
            print!("{}={}{}", crate::unicode::from_os(&k), crate::unicode::from_os(&v), end);
        }
        return Ok(0);
    }
    let mut rc = 0;
    for name in &o.args {
        match std::env::var_os(crate::unicode::to_os(name)) {
            Some(v) if !name.contains('=') => print!("{}{}", crate::unicode::from_os(&v), end),
            _ => rc = 1,
        }
    }
    Ok(rc)
}

fn mkfifo(args: &[String]) -> Res {
    let args = longopts::expand("mkfifo", args);
    let o = Opts::parse(&args, "v", "m")?;
    if o.args.is_empty() {
        return Err("missing operand".into());
    }
    let mode = o.value('m').map(mode_arg).transpose()?.unwrap_or(0o666);
    let mut rc = 0;
    for f in &o.args {
        let c = cstr(f)?;
        // SAFETY: valid NUL-terminated path.
        if unsafe { libc::mkfifo(c.as_ptr(), mode as libc::mode_t) } != 0 {
            eprintln!("mkfifo: cannot create fifo '{}': {}", f, emsg(&io::Error::last_os_error()));
            rc = 1;
        } else {
            if o.value('m').is_some() {
                let _ = fs::set_permissions(path(f), fs::Permissions::from_mode(mode));
            }
            if o.has('v') {
                println!("mkfifo: created fifo '{}'", f);
            }
        }
    }
    Ok(rc)
}

fn mknod(args: &[String]) -> Res {
    let args = longopts::expand("mknod", args);
    let o = Opts::parse(&args, "", "m")?;
    let mode = o.value('m').map(mode_arg).transpose()?.unwrap_or(0o666);
    let [name, kind, rest @ ..] = &o.args[..] else { return Err("missing operand".into()) };
    let c = cstr(name)?;
    let (ftype, dev) = match kind.as_str() {
        "p" => (libc::S_IFIFO, 0),
        "b" | "c" | "u" => {
            let [maj, min] = rest else { return Err(format!("missing operand after '{}'", kind)) };
            let (maj, min): (u32, u32) = (maj.parse().map_err(|_| "invalid major device number")?, min.parse().map_err(|_| "invalid minor device number")?);
            (if kind == "b" { libc::S_IFBLK } else { libc::S_IFCHR }, libc::makedev(maj, min))
        }
        _ => return Err(format!("invalid device type '{}'", kind)),
    };
    // SAFETY: valid path and constants.
    if unsafe { libc::mknod(c.as_ptr(), ftype | mode as libc::mode_t, dev) } != 0 {
        return Err(format!("{}: {}", name, emsg(&io::Error::last_os_error())));
    }
    Ok(0)
}

fn truncate(args: &[String]) -> Res {
    let args = longopts::expand("truncate", args);
    let o = Opts::parse(&args, "co", "sr")?;
    if o.args.is_empty() {
        return Err("missing file operand".into());
    }
    let size = o.value('s');
    let reference = o.value('r');
    if size.is_none() && reference.is_none() {
        return Err("you must specify either '--size' or '--reference'".into());
    }
    let mut rc = 0;
    for f in &o.args {
        let p = path(f);
        let cur = fs::metadata(&p).map(|m| m.len()).ok();
        let base = match reference {
            Some(r) => fs::metadata(path(r)).map_err(|e| format!("cannot stat '{}': {}", r, emsg(&e)))?.len(),
            None => cur.unwrap_or(0),
        };
        let target = match size {
            None => base,
            Some(s) => {
                let (op, rest) = match s.chars().next() {
                    Some(c @ ('+' | '-' | '<' | '>' | '/' | '%')) => (c, &s[1..]),
                    _ => ('=', s),
                };
                let n = super::textutils_size(rest)?;
                match op {
                    '+' => base + n,
                    '-' => base.saturating_sub(n),
                    '<' => base.min(n),
                    '>' => base.max(n),
                    '/' => base / n.max(1) * n,
                    '%' => base.div_ceil(n.max(1)) * n,
                    _ => n,
                }
            }
        };
        if cur.is_none() && o.has('c') {
            continue;
        }
        let r = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&p).and_then(|f| f.set_len(target));
        if let Err(e) = r {
            eprintln!("truncate: cannot open '{}' for writing: {}", f, emsg(&e));
            rc = 1;
        }
    }
    Ok(rc)
}

fn fallocate(args: &[String]) -> Res {
    let args = longopts::expand("fallocate", args);
    let o = Opts::parse(&args, "np", "lo")?;
    let len = super::textutils_size(o.value('l').ok_or("no length argument specified")?)?;
    let off = o.value('o').map(super::textutils_size).transpose()?.unwrap_or(0);
    let Some(f) = o.args.first() else { return Err("no filename specified".into()) };
    let file = fs::OpenOptions::new().write(true).create(true).truncate(false).open(path(f)).map_err(|e| format!("cannot open {}: {}", f, emsg(&e)))?;
    use std::os::fd::AsRawFd;
    let mode = if o.has('p') { libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE } else if o.has('n') { libc::FALLOC_FL_KEEP_SIZE } else { 0 };
    // SAFETY: fd is open; offsets are plain numbers.
    let r = unsafe { libc::fallocate(file.as_raw_fd(), mode, off as i64, len as i64) };
    if r != 0 {
        // Filesystems without fallocate (tmpfs old kernels, overlay): extend with a hole instead.
        if mode == 0 && file.set_len(off + len).is_ok() {
            return Ok(0);
        }
        return Err(format!("fallocate failed: {}", emsg(&io::Error::last_os_error())));
    }
    Ok(0)
}

fn install(args: &[String]) -> Res {
    let args = longopts::expand("install", args);
    let o = Opts::parse(&args, "dDvpsCc", "mogtTSb")?;
    let mode = match o.value('m') {
        Some(m) => u32::from_str_radix(m, 8).or_else(|_| super::files::apply_mode(m, 0o755, false)).map_err(|_| format!("invalid mode '{}'", m))? & 0o7777,
        None => 0o755,
    };
    let uid = o.value('o').map(|u| uid_of(u).ok_or_else(|| format!("invalid user '{}'", u))).transpose()?;
    let gid = o.value('g').map(|g| gid_of(g).ok_or_else(|| format!("invalid group '{}'", g))).transpose()?;
    let chown = |p: &std::path::Path| {
        if uid.is_some() || gid.is_some() {
            let c = CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: valid path; -1 leaves an id unchanged.
            unsafe { libc::chown(c.as_ptr(), uid.unwrap_or(u32::MAX), gid.unwrap_or(u32::MAX)) };
        }
    };
    if o.has('d') {
        if o.args.is_empty() {
            return Err("missing file operand".into());
        }
        for d in &o.args {
            fs::create_dir_all(path(d)).map_err(|e| format!("cannot create directory '{}': {}", d, emsg(&e)))?;
            fs::set_permissions(path(d), fs::Permissions::from_mode(mode)).map_err(|e| emsg(&e))?;
            chown(&path(d));
            if o.has('v') {
                println!("install: creating directory '{}'", d);
            }
        }
        return Ok(0);
    }
    let (sources, dest): (Vec<String>, String) = match o.value('t') {
        Some(t) => (o.args.clone(), t.to_string()),
        None => {
            let mut a = o.args.clone();
            let Some(d) = a.pop() else { return Err("missing file operand".into()) };
            if a.is_empty() {
                return Err(format!("missing destination file operand after '{}'", d));
            }
            (a, d)
        }
    };
    let dest_is_dir = !o.has('T') && path(&dest).is_dir();
    if sources.len() > 1 && !dest_is_dir {
        return Err(format!("target '{}' is not a directory", dest));
    }
    let mut rc = 0;
    for s in &sources {
        let sp = path(s);
        let target = if dest_is_dir { path(&dest).join(sp.file_name().unwrap_or_default()) } else { path(&dest) };
        if o.has('D') {
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let _ = fs::remove_file(&target);
        match fs::copy(&sp, &target) {
            Ok(_) => {
                let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
                chown(&target);
                if o.has('p') {
                    if let Ok(m) = fs::metadata(&sp) {
                        let times = [libc::timespec { tv_sec: m.atime(), tv_nsec: m.atime_nsec() }, libc::timespec { tv_sec: m.mtime(), tv_nsec: m.mtime_nsec() }];
                        let c = CString::new(target.as_os_str().as_encoded_bytes()).unwrap();
                        // SAFETY: valid path and timespec pair.
                        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) };
                    }
                }
                if o.has('v') {
                    println!("'{}' -> '{}'", s, target.display());
                }
            }
            Err(e) => {
                eprintln!("install: cannot create regular file '{}': {}", target.display(), emsg(&e));
                rc = 1;
            }
        }
    }
    Ok(rc)
}

fn nproc(args: &[String]) -> Res {
    let args = longopts::expand("nproc", args);
    let o = Opts::parse(&args, "a", "i")?;
    let n = if o.has('a') {
        // SAFETY: sysconf is always safe.
        unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) as usize }
    } else {
        std::env::var("OMP_NUM_THREADS").ok().and_then(|v| v.parse().ok()).filter(|&n: &usize| n > 0).unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1))
    };
    let ignore: usize = o.value('i').and_then(|v| v.parse().ok()).unwrap_or(0);
    println!("{}", n.saturating_sub(ignore).max(1));
    Ok(0)
}

fn groups_of_user(name: &str) -> Vec<u32> {
    let primary = passwd_entries().iter().find(|f| f.len() > 3 && f[0] == name).and_then(|f| f[3].parse::<u32>().ok());
    let mut v: Vec<u32> = primary.into_iter().collect();
    for g in group_entries() {
        if g.len() > 3 && g[3].split(',').any(|m| m == name) {
            if let Ok(id) = g[2].parse() {
                if !v.contains(&id) {
                    v.push(id);
                }
            }
        }
    }
    v
}

fn groups(args: &[String]) -> Res {
    if args.is_empty() {
        // SAFETY: getgroups with a sized buffer.
        let mut buf = [0 as libc::gid_t; 256];
        let n = unsafe { libc::getgroups(256, buf.as_mut_ptr()) };
        let egid = unsafe { libc::getegid() };
        let mut ids: Vec<u32> = vec![egid];
        ids.extend(buf[..n.max(0) as usize].iter().copied().filter(|&g| g != egid));
        println!("{}", ids.iter().map(|&g| group_name(g)).collect::<Vec<_>>().join(" "));
        return Ok(0);
    }
    let mut rc = 0;
    for u in args {
        if uid_of(u).is_none() || passwd_entries().iter().all(|f| f.first() != Some(u) && f.get(2) != Some(u)) && u != "root" {
            eprintln!("groups: '{}': no such user", u);
            rc = 1;
            continue;
        }
        let name = passwd_entries().iter().find(|f| f.get(2) == Some(u)).map(|f| f[0].clone()).unwrap_or_else(|| u.clone());
        let ids = groups_of_user(&name);
        let names: Vec<String> = ids.iter().map(|&g| group_name(g)).collect();
        println!("{} : {}", name, if names.is_empty() { name.clone() } else { names.join(" ") });
    }
    Ok(rc)
}

fn getent(args: &[String]) -> Res {
    let Some((db, keys)) = args.split_first() else { return Err("Wrong number of arguments".into()) };
    let mut rc = 0;
    match db.as_str() {
        "passwd" | "group" | "shadow" => {
            let file = format!("/etc/{}", db);
            let lines: Vec<String> = fs::read_to_string(&file).unwrap_or_default().lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
            if keys.is_empty() {
                for l in &lines {
                    println!("{}", l);
                }
            }
            for k in keys {
                match lines.iter().find(|l| {
                    let f: Vec<&str> = l.split(':').collect();
                    f.first() == Some(&k.as_str()) || (db != "shadow" && f.get(2) == Some(&k.as_str()))
                }) {
                    Some(l) => println!("{}", l),
                    None => rc = 2,
                }
            }
        }
        "hosts" | "ahosts" | "ahostsv4" => {
            let hosts = fs::read_to_string("/etc/hosts").unwrap_or_default();
            if keys.is_empty() {
                for l in hosts.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    println!("{:<15} {}", f[0], f[1..].join(" "));
                }
            }
            for k in keys {
                let found = hosts.lines().filter(|l| !l.starts_with('#')).map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f.len() > 1 && (f[1..].contains(&k.as_str()) || f[0] == k));
                match found {
                    Some(f) => println!("{:<15} {}", f[0], f[1..].join(" ")),
                    None => {
                        use std::net::ToSocketAddrs;
                        match (k.as_str(), 0).to_socket_addrs().ok().and_then(|mut a| a.next()) {
                            Some(a) => println!("{:<15} {}", a.ip(), k),
                            None => rc = 2,
                        }
                    }
                }
            }
        }
        "services" | "protocols" => {
            let text = fs::read_to_string(format!("/etc/{}", db)).unwrap_or_default();
            for k in keys {
                match text.lines().find(|l| l.split_whitespace().any(|w| w == k || w.split('/').next() == Some(k))) {
                    Some(l) => println!("{}", l.split('#').next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")),
                    None => rc = 2,
                }
            }
        }
        _ => return Err(format!("Unknown database: {}", db)).map_err(|e| {
            eprintln!("getent: {}", e);
            String::new()
        }).or(Ok(1)),
    }
    Ok(rc)
}

fn logname() -> Res {
    // SAFETY: plain libc calls.
    let uid = unsafe { libc::getuid() };
    let name = std::env::var("LOGNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| super::user_name(uid));
    println!("{}", name);
    Ok(0)
}

fn spawn_with(cmd: &str, args: &[String], nice_by: Option<i32>) -> Res {
    let mut c = std::process::Command::new(cmd);
    c.args(args);
    if let Some(n) = nice_by {
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            c.pre_exec(move || {
                *libc::__errno_location() = 0;
                let cur = libc::getpriority(libc::PRIO_PROCESS, 0);
                libc::setpriority(libc::PRIO_PROCESS, 0, (cur + n).clamp(-20, 19));
                Ok(())
            });
        }
    }
    match c.status() {
        Ok(s) => Ok(s.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&s).unwrap_or(0))),
        Err(e) => {
            eprintln!("{}: {}: {}", "nice", cmd, emsg(&e));
            Ok(if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 })
        }
    }
}

fn nice(args: &[String]) -> Res {
    let mut n = 10;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "-n" || a == "--adjustment" {
            n = args.get(i + 1).and_then(|v| v.parse().ok()).ok_or("option requires an argument -- 'n'")?;
            i += 2;
        } else if let Some(v) = a.strip_prefix("--adjustment=").or_else(|| a.strip_prefix("-n")).filter(|v| !v.is_empty()) {
            n = v.parse().map_err(|_| format!("invalid adjustment '{}'", v))?;
            i += 1;
        } else if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| c.is_ascii_digit()) {
            n = a[1..].parse().unwrap();
            i += 1;
        } else if a == "--" {
            i += 1;
            break;
        } else {
            break;
        }
    }
    let rest = &args[i..];
    let Some((cmd, cargs)) = rest.split_first() else {
        // SAFETY: plain libc call.
        println!("{}", unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) });
        return Ok(0);
    };
    spawn_with(cmd, cargs, Some(n))
}

fn renice(args: &[String]) -> Res {
    let mut which = libc::PRIO_PROCESS;
    let mut prio: Option<i32> = None;
    let mut ids: Vec<String> = Vec::new();
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-n" | "--priority" => prio = it.next().and_then(|v| v.parse().ok()),
            "-p" | "--pid" => which = libc::PRIO_PROCESS,
            "-g" | "--pgrp" => which = libc::PRIO_PGRP,
            "-u" | "--user" => which = libc::PRIO_USER,
            v if prio.is_none() && v.parse::<i32>().is_ok() => prio = v.parse().ok(),
            v => ids.push(v.to_string()),
        }
    }
    let prio = prio.ok_or("no priority specified")?;
    let mut rc = 0;
    for id in ids {
        let n: u32 = if which == libc::PRIO_USER { uid_of(&id).ok_or_else(|| format!("unknown user {}", id))? } else { id.parse().map_err(|_| format!("bad value {}", id))? };
        // SAFETY: plain libc calls.
        let old = unsafe { libc::getpriority(which, n) };
        if unsafe { libc::setpriority(which, n, prio) } != 0 {
            eprintln!("renice: failed to set priority for {}: {}", n, emsg(&io::Error::last_os_error()));
            rc = 1;
        } else {
            println!("{} (process ID) old priority {}, new priority {}", n, old, prio);
        }
    }
    Ok(rc)
}

fn tty(args: &[String]) -> Res {
    let silent = args.iter().any(|a| a == "-s" || a == "--silent" || a == "--quiet");
    // SAFETY: ttyname on fd 0; the result is copied at once.
    let p = unsafe { libc::ttyname(0) };
    if p.is_null() {
        if !silent {
            println!("not a tty");
        }
        return Ok(1);
    }
    if !silent {
        // SAFETY: non-null NUL-terminated string.
        println!("{}", unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy());
    }
    Ok(0)
}

// ───────────────────────────── stty ─────────────────────────────

struct Flag {
    name: &'static str,
    set: fn(&mut libc::termios) -> &mut libc::tcflag_t,
    bit: libc::tcflag_t,
}

macro_rules! flag {
    ($n:expr, $f:ident, $b:expr) => {
        Flag { name: $n, set: |t| &mut t.$f, bit: $b as libc::tcflag_t }
    };
}

fn flags() -> Vec<Flag> {
    vec![
        flag!("parenb", c_cflag, libc::PARENB),
        flag!("parodd", c_cflag, libc::PARODD),
        flag!("cread", c_cflag, libc::CREAD),
        flag!("hupcl", c_cflag, libc::HUPCL),
        flag!("cstopb", c_cflag, libc::CSTOPB),
        flag!("clocal", c_cflag, libc::CLOCAL),
        flag!("ignbrk", c_iflag, libc::IGNBRK),
        flag!("brkint", c_iflag, libc::BRKINT),
        flag!("ignpar", c_iflag, libc::IGNPAR),
        flag!("parmrk", c_iflag, libc::PARMRK),
        flag!("inpck", c_iflag, libc::INPCK),
        flag!("istrip", c_iflag, libc::ISTRIP),
        flag!("inlcr", c_iflag, libc::INLCR),
        flag!("igncr", c_iflag, libc::IGNCR),
        flag!("icrnl", c_iflag, libc::ICRNL),
        flag!("ixon", c_iflag, libc::IXON),
        flag!("ixoff", c_iflag, libc::IXOFF),
        flag!("iuclc", c_iflag, libc::IUCLC),
        flag!("ixany", c_iflag, libc::IXANY),
        flag!("imaxbel", c_iflag, libc::IMAXBEL),
        flag!("iutf8", c_iflag, libc::IUTF8),
        flag!("opost", c_oflag, libc::OPOST),
        flag!("olcuc", c_oflag, libc::OLCUC),
        flag!("ocrnl", c_oflag, libc::OCRNL),
        flag!("onlcr", c_oflag, libc::ONLCR),
        flag!("onocr", c_oflag, libc::ONOCR),
        flag!("onlret", c_oflag, libc::ONLRET),
        flag!("isig", c_lflag, libc::ISIG),
        flag!("icanon", c_lflag, libc::ICANON),
        flag!("iexten", c_lflag, libc::IEXTEN),
        flag!("echo", c_lflag, libc::ECHO),
        flag!("echoe", c_lflag, libc::ECHOE),
        flag!("echok", c_lflag, libc::ECHOK),
        flag!("echonl", c_lflag, libc::ECHONL),
        flag!("noflsh", c_lflag, libc::NOFLSH),
        flag!("tostop", c_lflag, libc::TOSTOP),
        flag!("echoctl", c_lflag, libc::ECHOCTL),
        flag!("echoke", c_lflag, libc::ECHOKE),
    ]
}

fn ctrl_name(c: u8) -> String {
    match c {
        0 => "<undef>".into(),
        127 => "^?".into(),
        1..=31 => format!("^{}", (c + 64) as char),
        _ => (c as char).to_string(),
    }
}

fn parse_ctrl(s: &str) -> Option<u8> {
    if s == "^-" || s == "undef" {
        return Some(0);
    }
    if s == "^?" {
        return Some(127);
    }
    if let Some(r) = s.strip_prefix('^') {
        return r.bytes().next().map(|b| b.to_ascii_uppercase().wrapping_sub(64));
    }
    s.bytes().next()
}

fn speed_of(t: &libc::termios) -> u32 {
    // SAFETY: reading the speed from a valid termios.
    match unsafe { libc::cfgetospeed(t) } {
        libc::B0 => 0,
        libc::B50 => 50,
        libc::B110 => 110,
        libc::B300 => 300,
        libc::B600 => 600,
        libc::B1200 => 1200,
        libc::B2400 => 2400,
        libc::B4800 => 4800,
        libc::B9600 => 9600,
        libc::B19200 => 19200,
        libc::B38400 => 38400,
        libc::B57600 => 57600,
        libc::B115200 => 115200,
        libc::B230400 => 230400,
        libc::B460800 => 460800,
        libc::B921600 => 921600,
        libc::B1000000 => 1000000,
        _ => 0,
    }
}

fn stty(args: &[String]) -> Res {
    let args = longopts::expand("stty", args);
    let mut dev: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-F" {
            dev = it.next().cloned();
        } else {
            rest.push(a.clone());
        }
    }
    let fd = match &dev {
        Some(d) => {
            use std::os::fd::IntoRawFd;
            fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path(d)).map_err(|e| format!("{}: {}", d, emsg(&e)))?.into_raw_fd()
        }
        None => 0,
    };
    // SAFETY: tcgetattr into a zeroed struct.
    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
        return Err(format!("{}: {}", dev.as_deref().unwrap_or("standard input"), emsg(&io::Error::last_os_error())));
    }
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ fills a winsize.
    let have_ws = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0;
    let table = flags();
    if rest.is_empty() || rest.iter().all(|a| a == "-a" || a == "--all" || a == "-g" || a == "--save") {
        if rest.iter().any(|a| a == "-g" || a == "--save") {
            println!("{:x}:{:x}:{:x}:{:x}", t.c_iflag, t.c_oflag, t.c_cflag, t.c_lflag);
            return Ok(0);
        }
        let all = !rest.is_empty();
        let mut head = format!("speed {} baud;", speed_of(&t));
        if have_ws {
            head.push_str(&format!(" rows {}; columns {};", ws.ws_row, ws.ws_col));
        }
        println!("{}", head);
        let cc = |i: usize| ctrl_name(t.c_cc[i]);
        println!(
            "intr = {}; quit = {}; erase = {}; kill = {}; eof = {}; eol = {}; eol2 = {}; swtch = <undef>;\nstart = {}; stop = {}; susp = {}; rprnt = {}; werase = {}; lnext = {}; discard = {}; min = {}; time = {};",
            cc(libc::VINTR), cc(libc::VQUIT), cc(libc::VERASE), cc(libc::VKILL), cc(libc::VEOF), cc(libc::VEOL), cc(libc::VEOL2),
            cc(libc::VSTART), cc(libc::VSTOP), cc(libc::VSUSP), cc(libc::VREPRINT), cc(libc::VWERASE), cc(libc::VLNEXT), cc(libc::VDISCARD),
            t.c_cc[libc::VMIN], t.c_cc[libc::VTIME]
        );
        let mut by_field: Vec<Vec<String>> = vec![Vec::new(); 4];
        for f in &table {
            let mut tt = t;
            let field = (f.set)(&mut tt);
            let on = *field & f.bit != 0;
            let idx = match f.name {
                "parenb" | "parodd" | "cread" | "hupcl" | "cstopb" | "clocal" => 0,
                "opost" | "olcuc" | "ocrnl" | "onlcr" | "onocr" | "onlret" => 2,
                "isig" | "icanon" | "iexten" | "echo" | "echoe" | "echok" | "echonl" | "noflsh" | "tostop" | "echoctl" | "echoke" => 3,
                _ => 1,
            };
            by_field[idx].push(format!("{}{}", if on { "" } else { "-" }, f.name));
        }
        let cs = match t.c_cflag & libc::CSIZE {
            libc::CS5 => "cs5",
            libc::CS6 => "cs6",
            libc::CS7 => "cs7",
            _ => "cs8",
        };
        by_field[0].insert(0, cs.to_string());
        for l in by_field {
            if all || !l.is_empty() {
                println!("{}", l.join(" "));
            }
        }
        return Ok(0);
    }
    let mut i = 0;
    let mut changed = false;
    while i < rest.len() {
        let a = rest[i].as_str();
        match a {
            "size" => {
                if !have_ws {
                    return Err(format!("{}: Inappropriate ioctl for device", dev.as_deref().unwrap_or("standard input")));
                }
                println!("{} {}", ws.ws_row, ws.ws_col);
            }
            "speed" => println!("{}", speed_of(&t)),
            "sane" => {
                t.c_iflag |= libc::BRKINT | libc::ICRNL | libc::IMAXBEL | libc::IXON | libc::IUTF8;
                t.c_iflag &= !(libc::IGNBRK | libc::INLCR | libc::IGNCR | libc::IXOFF | libc::IUCLC | libc::IXANY | libc::PARMRK | libc::ISTRIP);
                t.c_oflag |= libc::OPOST | libc::ONLCR;
                t.c_oflag &= !(libc::OLCUC | libc::OCRNL | libc::ONOCR | libc::ONLRET);
                t.c_cflag |= libc::CREAD;
                t.c_lflag |= libc::ISIG | libc::ICANON | libc::IEXTEN | libc::ECHO | libc::ECHOE | libc::ECHOK | libc::ECHOCTL | libc::ECHOKE;
                t.c_lflag &= !(libc::ECHONL | libc::NOFLSH | libc::TOSTOP);
                t.c_cc[libc::VINTR] = 3;
                t.c_cc[libc::VQUIT] = 28;
                t.c_cc[libc::VERASE] = 127;
                t.c_cc[libc::VKILL] = 21;
                t.c_cc[libc::VEOF] = 4;
                t.c_cc[libc::VMIN] = 1;
                t.c_cc[libc::VTIME] = 0;
                changed = true;
            }
            "raw" | "-cooked" => {
                // SAFETY: cfmakeraw edits the struct only.
                unsafe { libc::cfmakeraw(&mut t) };
                changed = true;
            }
            "cooked" | "-raw" => {
                t.c_iflag |= libc::BRKINT | libc::IGNPAR | libc::ISTRIP | libc::ICRNL | libc::IXON;
                t.c_oflag |= libc::OPOST;
                t.c_lflag |= libc::ISIG | libc::ICANON | libc::ECHO;
                t.c_cc[libc::VMIN] = 1;
                t.c_cc[libc::VTIME] = 0;
                changed = true;
            }
            "rows" | "cols" | "columns" | "min" | "time" | "ispeed" | "ospeed" => {
                i += 1;
                let v: u32 = rest.get(i).and_then(|v| v.parse().ok()).ok_or_else(|| format!("missing argument to '{}'", a))?;
                match a {
                    "rows" => ws.ws_row = v as u16,
                    "cols" | "columns" => ws.ws_col = v as u16,
                    "min" => t.c_cc[libc::VMIN] = v as u8,
                    "time" => t.c_cc[libc::VTIME] = v as u8,
                    _ => {
                        let b = [(9600, libc::B9600), (19200, libc::B19200), (38400, libc::B38400), (57600, libc::B57600), (115200, libc::B115200)].iter().find(|x| x.0 == v).map(|x| x.1).ok_or_else(|| format!("invalid speed '{}'", v))?;
                        // SAFETY: valid termios and speed constant.
                        unsafe {
                            libc::cfsetispeed(&mut t, b);
                            libc::cfsetospeed(&mut t, b);
                        }
                    }
                }
                if a == "rows" || a == "cols" || a == "columns" {
                    // SAFETY: TIOCSWINSZ with a valid winsize.
                    unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &ws) };
                } else {
                    changed = true;
                }
            }
            "intr" | "quit" | "erase" | "kill" | "eof" | "eol" | "susp" | "start" | "stop" | "werase" | "lnext" | "rprnt" => {
                i += 1;
                let c = rest.get(i).and_then(|v| parse_ctrl(v)).ok_or_else(|| format!("missing argument to '{}'", a))?;
                let idx = match a {
                    "intr" => libc::VINTR,
                    "quit" => libc::VQUIT,
                    "erase" => libc::VERASE,
                    "kill" => libc::VKILL,
                    "eof" => libc::VEOF,
                    "eol" => libc::VEOL,
                    "susp" => libc::VSUSP,
                    "start" => libc::VSTART,
                    "stop" => libc::VSTOP,
                    "werase" => libc::VWERASE,
                    "lnext" => libc::VLNEXT,
                    _ => libc::VREPRINT,
                };
                t.c_cc[idx] = c;
                changed = true;
            }
            "cs5" | "cs6" | "cs7" | "cs8" => {
                t.c_cflag &= !libc::CSIZE;
                t.c_cflag |= match a {
                    "cs5" => libc::CS5,
                    "cs6" => libc::CS6,
                    "cs7" => libc::CS7,
                    _ => libc::CS8,
                };
                changed = true;
            }
            "evenp" | "parity" => {
                t.c_cflag |= libc::PARENB;
                t.c_cflag &= !(libc::PARODD | libc::CSIZE);
                t.c_cflag |= libc::CS7;
                changed = true;
            }
            "oddp" => {
                t.c_cflag |= libc::PARENB | libc::PARODD;
                t.c_cflag &= !libc::CSIZE;
                t.c_cflag |= libc::CS7;
                changed = true;
            }
            _ => {
                let (neg, name) = match a.strip_prefix('-') {
                    Some(n) => (true, n),
                    None => (false, a),
                };
                let Some(f) = table.iter().find(|f| f.name == name) else {
                    return Err(format!("invalid argument '{}'", a));
                };
                let field = (f.set)(&mut t);
                if neg {
                    *field &= !f.bit;
                } else {
                    *field |= f.bit;
                }
                changed = true;
            }
        }
        i += 1;
    }
    if changed {
        // SAFETY: applying a termios obtained from tcgetattr.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) } != 0 {
            return Err(emsg(&io::Error::last_os_error()));
        }
    }
    Ok(0)
}

// ───────────────────────────── chgrp ─────────────────────────────

fn chgrp(args: &[String]) -> Res {
    let args = longopts::expand("chgrp", args);
    let o = Opts::parse(&args, "RvcfhHLP", "rF")?;
    let (group, files): (Option<u32>, &[String]) = match o.value('r') {
        Some(r) => (Some(fs::metadata(path(r)).map_err(|e| format!("failed to get attributes of '{}': {}", r, emsg(&e)))?.gid()), &o.args[..]),
        None => {
            let Some((g, f)) = o.args.split_first() else { return Err("missing operand".into()) };
            (Some(gid_of(g).ok_or_else(|| format!("invalid group: '{}'", g))?), f)
        }
    };
    if files.is_empty() {
        return Err("missing operand after group".into());
    }
    let mut rc = 0;
    let mut apply = |p: &std::path::Path| {
        let c = CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: valid path; uid -1 keeps the owner.
        let r = if o.has('h') { unsafe { libc::lchown(c.as_ptr(), u32::MAX, group.unwrap()) } } else { unsafe { libc::chown(c.as_ptr(), u32::MAX, group.unwrap()) } };
        if r != 0 {
            if !o.has('f') {
                eprintln!("chgrp: changing group of '{}': {}", p.display(), emsg(&io::Error::last_os_error()));
            }
            rc = 1;
        } else if o.has('v') {
            println!("group of '{}' changed to {}", p.display(), group_name(group.unwrap()));
        }
    };
    for f in files {
        let p = path(f);
        if o.has('R') {
            let mut stack = vec![p];
            while let Some(cur) = stack.pop() {
                apply(&cur);
                if fs::symlink_metadata(&cur).map(|m| m.is_dir()).unwrap_or(false) {
                    if let Ok(rd) = fs::read_dir(&cur) {
                        stack.extend(rd.flatten().map(|e| e.path()));
                    }
                }
            }
        } else {
            apply(&p);
        }
    }
    Ok(rc)
}

// ───────────────────────────── lsof ─────────────────────────────

struct Row {
    cmd: String,
    pid: u32,
    user: String,
    fd: String,
    kind: &'static str,
    node: u64,
    size: String,
    name: String,
}

fn socket_table() -> HashMap<u64, (String, &'static str)> {
    let mut m = HashMap::new();
    for (file, proto, v6) in [("tcp", "TCP", false), ("tcp6", "TCP", true), ("udp", "UDP", false), ("udp6", "UDP", true)] {
        let Ok(text) = fs::read_to_string(format!("/proc/net/{}", file)) else { continue };
        for l in text.lines().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10 {
                continue;
            }
            let addr = |s: &str| -> String {
                let (ip, port) = s.split_once(':').unwrap_or((s, "0"));
                let port = u16::from_str_radix(port, 16).unwrap_or(0);
                let ip = if v6 {
                    if ip == "00000000000000000000000000000000" { "*".to_string() } else if ip.ends_with("01000000") && ip.starts_with("000000000000000000000000") { "[::1]".into() } else { format!("[{}]", ip) }
                } else {
                    let n = u32::from_str_radix(ip, 16).unwrap_or(0).to_le_bytes();
                    if n == [0; 4] { "*".to_string() } else { format!("{}.{}.{}.{}", n[0], n[1], n[2], n[3]) }
                };
                format!("{}:{}", ip, if port == 0 { "*".to_string() } else { port.to_string() })
            };
            let state = if proto == "TCP" {
                match f[3] {
                    "0A" => " (LISTEN)",
                    "01" => " (ESTABLISHED)",
                    "06" => " (TIME_WAIT)",
                    "08" => " (CLOSE_WAIT)",
                    _ => "",
                }
            } else {
                ""
            };
            let name = if proto == "TCP" && state != " (LISTEN)" { format!("{}->{}{}", addr(f[1]), addr(f[2]), state) } else { format!("{}{}", addr(f[1]), state) };
            if let Ok(ino) = f[9].parse() {
                m.insert(ino, (name, if v6 { "IPv6" } else { "IPv4" }));
            }
        }
    }
    m
}

fn lsof(args: &[String]) -> Res {
    let o = Opts::parse(args, "nPtlRMV", "piuaFcd")?;
    let want_pids: Vec<u32> = o.values('p').iter().flat_map(|s| s.split(',').filter_map(|p| p.parse().ok()).collect::<Vec<_>>()).collect();
    let users: Vec<String> = o.values('u');
    let inet = o.has('i') || args.iter().any(|a| a == "-i" || a.starts_with("-i"));
    let inet_filter = o.value('i').map(String::from);
    let files: Vec<String> = o.args.clone();
    let sockets = socket_table();
    let mut rows: Vec<Row> = Vec::new();
    let pids: Vec<u32> = if want_pids.is_empty() {
        let mut v: Vec<u32> = fs::read_dir("/proc").map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect()).unwrap_or_default();
        v.sort();
        v
    } else {
        want_pids.clone()
    };
    for pid in pids {
        let Ok(comm) = fs::read_to_string(format!("/proc/{}/comm", pid)) else { continue };
        let cmd = comm.trim().to_string();
        let uid = fs::metadata(format!("/proc/{}", pid)).map(|m| m.uid()).unwrap_or(0);
        let user = super::user_name(uid);
        if !users.is_empty() && !users.iter().any(|u| *u == user || u.parse() == Ok(uid)) {
            continue;
        }
        let mut add = |fd: &str, target: String, meta: Option<fs::Metadata>| {
            let (kind, node, size, name) = if let Some(rest) = target.strip_prefix("socket:[") {
                let ino: u64 = rest.trim_end_matches(']').parse().unwrap_or(0);
                match sockets.get(&ino) {
                    Some((n, k)) => (*k, ino, "0t0".to_string(), n.clone()),
                    None => ("sock", ino, "0t0".to_string(), "protocol: UNIX".to_string()),
                }
            } else if target.starts_with("pipe:[") {
                ("FIFO", target[6..].trim_end_matches(']').parse().unwrap_or(0), "0t0".into(), "pipe".to_string())
            } else if target.starts_with("anon_inode:") {
                ("a_inode", 0, "0".into(), target.clone())
            } else {
                match &meta {
                    Some(m) => {
                        let ft = m.file_type();
                        (if ft.is_dir() { "DIR" } else if ft.is_char_device() { "CHR" } else if ft.is_block_device() { "BLK" } else if ft.is_fifo() { "FIFO" } else { "REG" }, m.ino(), m.len().to_string(), target.clone())
                    }
                    None => ("unknown", 0, String::new(), target.clone()),
                }
            };
            rows.push(Row { cmd: cmd.clone(), pid, user: user.clone(), fd: fd.into(), kind, node, size, name });
        };
        for (fd, link) in [("cwd", "cwd"), ("rtd", "root"), ("txt", "exe")] {
            if let Ok(t) = fs::read_link(format!("/proc/{}/{}", pid, link)) {
                let m = fs::metadata(format!("/proc/{}/{}", pid, link)).ok();
                add(fd, t.display().to_string(), m);
            }
        }
        if let Ok(rd) = fs::read_dir(format!("/proc/{}/fd", pid)) {
            let mut fds: Vec<(u32, String)> = rd.flatten().filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e.path().display().to_string()))).collect();
            fds.sort();
            for (n, p) in fds {
                if let Ok(t) = fs::read_link(&p) {
                    let flags = fs::read_to_string(format!("/proc/{}/fdinfo/{}", pid, n)).ok().and_then(|s| s.lines().find(|l| l.starts_with("flags:"))?.split_whitespace().nth(1).and_then(|f| u32::from_str_radix(f, 8).ok())).unwrap_or(0);
                    let mode = match flags & 3 {
                        0 => 'r',
                        1 => 'w',
                        _ => 'u',
                    };
                    let m = fs::metadata(&p).ok();
                    add(&format!("{}{}", n, mode), t.display().to_string(), m);
                }
            }
        }
    }
    if inet {
        rows.retain(|r| r.kind == "IPv4" || r.kind == "IPv6");
        if let Some(f) = &inet_filter {
            let port = f.rsplit(':').next().unwrap_or("");
            if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                rows.retain(|r| r.name.contains(&format!(":{}", port)));
            }
        }
    }
    if !files.is_empty() {
        let wanted: Vec<String> = files.iter().map(|f| fs::canonicalize(path(f)).map(|p| p.display().to_string()).unwrap_or_else(|_| f.clone())).collect();
        rows.retain(|r| wanted.iter().any(|w| r.name == *w));
    }
    if rows.is_empty() {
        return Ok(1);
    }
    if o.has('t') {
        let mut seen = Vec::new();
        for r in &rows {
            if !seen.contains(&r.pid) {
                seen.push(r.pid);
                println!("{}", r.pid);
            }
        }
        return Ok(0);
    }
    println!("{:<9} {:>5} {:<8} {:>4} {:>7} {:>8} {:>9} {}", "COMMAND", "PID", "USER", "FD", "TYPE", "SIZE/OFF", "NODE", "NAME");
    for r in rows {
        println!("{:<9.9} {:>5} {:<8.8} {:>4} {:>7} {:>8} {:>9} {}", r.cmd, r.pid, r.user, r.fd, r.kind, r.size, r.node, r.name);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dd_numbers() {
        assert_eq!(dd_num("1k").unwrap(), 1024);
        assert_eq!(dd_num("2x3").unwrap(), 6);
        assert_eq!(dd_num("1M").unwrap(), 1 << 20);
        assert!(dd_num("x").is_err());
    }

    #[test]
    fn dd_human() {
        assert_eq!(human(512, true), "512 B");
        assert_eq!(human(1_500_000, true), "1.5 MB");
        assert_eq!(human(1_048_576, false), "1.0 MiB");
    }

    #[test]
    fn control_chars() {
        assert_eq!(ctrl_name(3), "^C");
        assert_eq!(ctrl_name(127), "^?");
        assert_eq!(parse_ctrl("^D"), Some(4));
    }

    #[test]
    fn dd_copies_with_skip_and_count() {
        let dir = std::env::temp_dir().join(format!("dd-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (i, o) = (dir.join("in"), dir.join("out"));
        fs::write(&i, b"0123456789abcdef").unwrap();
        let a = |v: Vec<String>| v;
        let rc = dd(&a(vec![format!("if={}", i.display()), format!("of={}", o.display()), "bs=4".into(), "skip=1".into(), "count=2".into(), "status=none".into()])).unwrap();
        assert_eq!(rc, 0);
        assert_eq!(fs::read(&o).unwrap(), b"456789ab");
        dd(&a(vec![format!("if={}", i.display()), format!("of={}", o.display()), "bs=1".into(), "count=2".into(), "seek=1".into(), "conv=notrunc".into(), "status=none".into()])).unwrap();
        assert_eq!(fs::read(&o).unwrap(), b"401789ab");
        fs::remove_dir_all(dir).unwrap();
    }
}
