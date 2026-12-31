//! Archives and differences: `tar`, `gzip`/`gunzip`/`zcat`, `cksum`, `diff`, `patch`.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;

use super::pack::{sniff_reader, Codec};
use super::{emsg, Opts};

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "tar" => tar(args),
        "gzip" => gzip(args, false, false),
        "gunzip" => gzip(args, true, false),
        "zcat" => gzip(args, true, true),
        "cksum" => cksum(args),
        "diff" => diff(args),
        "patch" => patch(args),
        _ => return None,
    })
}

fn input(path: &str) -> io::Result<Box<dyn Read>> {
    Ok(if path == "-" { Box::new(io::stdin()) } else { Box::new(fs::File::open(path)?) })
}

// ───────────── cksum ─────────────

/// The POSIX CRC: the polynomial 0x04C11DB7, then the length, then complemented.
pub fn posix_crc(data: &[u8]) -> u32 {
    fn feed(crc: u32, byte: u8) -> u32 {
        let mut c = crc ^ ((byte as u32) << 24);
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04C1_1DB7 } else { c << 1 };
        }
        c
    }
    let mut crc = data.iter().fold(0u32, |c, &b| feed(c, b));
    let mut len = data.len() as u64;
    while len > 0 {
        crc = feed(crc, (len & 0xff) as u8);
        len >>= 8;
    }
    !crc
}

fn cksum(args: &[String]) -> Res {
    let paths = if args.is_empty() { vec!["-".to_string()] } else { args.to_vec() };
    let mut rc = 0;
    for p in &paths {
        let mut data = Vec::new();
        match input(p).and_then(|mut r| r.read_to_end(&mut data)) {
            Ok(_) if p == "-" => println!("{} {}", posix_crc(&data), data.len()),
            Ok(_) => println!("{} {} {}", posix_crc(&data), data.len(), p),
            Err(e) => {
                eprintln!("cksum: {}: {}", p, e);
                rc = 1;
            }
        }
    }
    Ok(rc)
}

// ───────────── gzip ─────────────

fn gzip(args: &[String], decompress: bool, to_stdout: bool) -> Res {
    let o = Opts::parse(args, "dcfk123456789qv", "").map_err(|e| format!("gzip: {}", e))?;
    let decompress = decompress || o.has('d');
    let to_stdout = to_stdout || o.has('c');
    let level = "123456789".chars().rev().find(|c| o.has(*c)).and_then(|c| c.to_digit(10)).unwrap_or(6);
    let process = |r: &mut dyn Read, w: &mut dyn Write| -> io::Result<()> {
        if decompress {
            io::copy(&mut MultiGzDecoder::new(r), w)?;
        } else {
            let mut enc = GzEncoder::new(w, Compression::new(level));
            io::copy(r, &mut enc)?;
            enc.finish()?;
        }
        Ok(())
    };
    if o.args.is_empty() {
        let (mut i, mut out) = (io::stdin().lock(), io::stdout().lock());
        return process(&mut i, &mut out).map(|()| 0).map_err(|e| format!("gzip: {}", e));
    }
    let mut rc = 0;
    for p in &o.args {
        let result = (|| -> io::Result<()> {
            let mut src = fs::File::open(p)?;
            if to_stdout {
                return process(&mut src, &mut io::stdout().lock());
            }
            let target = if decompress {
                match p.strip_suffix(".gz") {
                    Some(t) => t.to_string(),
                    None => match p.strip_suffix(".tgz") {
                        Some(t) => format!("{}.tar", t),
                        None => return Err(io::Error::other("unknown suffix: ignored")),
                    },
                }
            } else {
                format!("{}.gz", p)
            };
            let mode = src.metadata()?.permissions().mode() & 0o777;
            // A link counts as being there even when it points nowhere.
            if fs::symlink_metadata(&target).is_ok() {
                if !o.has('f') {
                    return Err(io::Error::other(format!("{} already exists (use -f)", target)));
                }
                fs::remove_file(&target)?;
            }
            // Private until the data is in; `create_new` never writes through a link.
            let mut dst = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&target)?;
            let done = process(&mut src, &mut dst)
                .and_then(|()| dst.flush())
                .and_then(|()| dst.set_permissions(fs::Permissions::from_mode(mode)));
            if let Err(e) = done {
                let _ = fs::remove_file(&target);
                return Err(e);
            }
            if !o.has('k') {
                fs::remove_file(p)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("gzip: {}: {}", p, e);
            rc = 1;
        }
    }
    Ok(rc)
}

// ───────────── tar ─────────────

struct TarArgs {
    create: bool,
    extract: bool,
    list: bool,
    append: bool,
    codec: Option<Codec>,
    auto: bool,
    verbose: bool,
    preserve: bool,
    same_owner: bool,
    keep_old: bool,
    to_stdout: bool,
    dereference: bool,
    one_fs: bool,
    touch: bool,
    strip: usize,
    file: Option<String>,
    dir: Option<String>,
    excludes: Vec<String>,
    paths: Vec<(Option<String>, String)>,
    no_recursion: bool,
    remove_files: bool,
    /// `--owner`/`--group`: the id and name stored instead of the file's own.
    owner: Option<(u64, String)>,
    group: Option<(u64, String)>,
    mtime: Option<u64>,
    /// `--one-top-level[=DIR]`: extract everything below one folder.
    top: Option<Option<String>>,
}

fn tar_long(name: &str) -> Option<(&'static str, bool)> {
    const L: &[(&str, bool)] = &[
        ("create", false), ("extract", false), ("get", false), ("list", false), ("append", false), ("update", false),
        ("gzip", false), ("gunzip", false), ("ungzip", false), ("xz", false), ("bzip2", false), ("zstd", false), ("lzma", false),
        ("auto-compress", false), ("preserve-permissions", false), ("same-permissions", false), ("no-same-permissions", false),
        ("same-owner", false), ("no-same-owner", false), ("verbose", false), ("file", true), ("directory", true),
        ("exclude", true), ("exclude-from", true), ("strip-components", true), ("keep-old-files", false),
        ("overwrite", false), ("skip-old-files", false), ("to-stdout", false), ("dereference", false), ("one-file-system", false),
        ("touch", false), ("files-from", true), ("wildcards", false), ("no-wildcards", false), ("numeric-owner", false),
        ("totals", false), ("null", false), ("no-recursion", false), ("preserve", false), ("absolute-names", false),
        ("use-compress-program", true), ("blocking-factor", true), ("format", true), ("delete", false), ("diff", false),
        ("compare", false), ("transform", true), ("owner", true), ("group", true), ("mode", true), ("mtime", true),
        ("sort", true), ("exclude-vcs", false), ("anchored", false), ("no-anchored", false), ("same-order", false),
        ("occurrence", false), ("checkpoint", false), ("remove-files", false), ("one-top-level", false), ("recursion", false), ("posix", false), ("force-local", false),
    ];
    let exact = L.iter().find(|x| x.0 == name);
    if let Some(x) = exact {
        return Some(*x);
    }
    let c: Vec<_> = L.iter().filter(|x| x.0.starts_with(name)).collect();
    (c.len() == 1).then(|| *c[0])
}

fn parse_tar(args: &[String]) -> Result<TarArgs, String> {
    let mut t = TarArgs {
        create: false, extract: false, list: false, append: false, codec: None, auto: false, verbose: false, preserve: false,
        same_owner: false, keep_old: false, to_stdout: false, dereference: false, one_fs: false, touch: false, strip: 0,
        file: None, dir: None, excludes: Vec::new(), paths: Vec::new(), no_recursion: false, remove_files: false,
        owner: None, group: None, mtime: None, top: None,
    };
    let mut null = false;
    let mut cur_dir: Option<String> = None;
    let mut files_from: Vec<String> = Vec::new();
    let mut i = 0;
    let mut first = true;
    let mut end_opts = false;
    let take = |i: &mut usize, what: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| format!("option requires an argument -- '{}'", what))
    };
    while i < args.len() {
        let a = args[i].clone();
        let letters: Option<String> = if end_opts {
            None
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            Some(a[1..].to_string())
        } else if first && !a.starts_with('-') && a.chars().all(|c| "cxtzvfCjJkpOahrudAIm".contains(c)) {
            Some(a.clone())
        } else {
            None
        };
        first = false;
        if a == "--" && !end_opts {
            end_opts = true;
            i += 1;
            continue;
        }
        if let Some(l) = letters {
            let cs: Vec<char> = l.chars().collect();
            let mut k = 0;
            while k < cs.len() {
                let c = cs[k];
                k += 1;
                let mut val = |i: &mut usize| -> Result<String, String> {
                    if k < cs.len() && !a.chars().next().map(|f| f != '-').unwrap_or(false) {
                        let v: String = cs[k..].iter().collect();
                        k = cs.len();
                        Ok(v)
                    } else {
                        take(i, &c.to_string())
                    }
                };
                match c {
                    'c' => t.create = true,
                    'x' => t.extract = true,
                    't' => t.list = true,
                    'r' | 'u' => t.append = true,
                    'A' | 'd' => return Err(format!("operation -{} is not supported", c)),
                    'z' => t.codec = Some(Codec::Gzip),
                    'J' => t.codec = Some(Codec::Xz),
                    'j' => t.codec = Some(Codec::Bzip2),
                    'a' => t.auto = true,
                    'v' => t.verbose = true,
                    'p' => t.preserve = true,
                    'k' => t.keep_old = true,
                    'O' => t.to_stdout = true,
                    'h' => t.dereference = true,
                    'm' => t.touch = true,
                    'P' | 'S' | 'w' | 'W' | 'l' => {}
                    'f' => t.file = Some(val(&mut i)?),
                    'C' => {
                        let d = val(&mut i)?;
                        cur_dir = Some(d.clone());
                        t.dir = Some(d);
                    }
                    'T' | 'X' | 'I' | 'b' | 'H' => {
                        let v = val(&mut i)?;
                        match c {
                            'T' => files_from.push(v),
                            'X' => t.excludes.extend(fs::read_to_string(&v).map_err(|e| format!("{}: {}", v, emsg(&e)))?.lines().map(String::from)),
                            'I' => {
                                t.codec = Some(match v.split_whitespace().next().unwrap_or("") {
                                    "zstd" | "unzstd" => Codec::Zstd,
                                    "xz" => Codec::Xz,
                                    "bzip2" => Codec::Bzip2,
                                    "gzip" | "pigz" => Codec::Gzip,
                                    other => return Err(format!("{}: unsupported compression program", other)),
                                })
                            }
                            _ => {}
                        }
                    }
                    _ => return Err(format!("invalid option -- '{}'", c)),
                }
            }
        } else if let Some(l) = a.strip_prefix("--").filter(|_| !end_opts) {
            let (name, inline) = match l.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (l.to_string(), None),
            };
            let Some((canon, has_val)) = tar_long(&name) else { return Err(format!("unrecognized option '--{}'", name)) };
            let v = if has_val { Some(inline.clone().map(Ok).unwrap_or_else(|| take(&mut i, canon))?) } else { None };
            match canon {
                "create" => t.create = true,
                "extract" | "get" => t.extract = true,
                "list" => t.list = true,
                "append" | "update" => t.append = true,
                "delete" | "diff" | "compare" => return Err(format!("operation --{} is not supported", canon)),
                "gzip" | "gunzip" | "ungzip" => t.codec = Some(Codec::Gzip),
                "xz" | "lzma" => t.codec = Some(Codec::Xz),
                "bzip2" => t.codec = Some(Codec::Bzip2),
                "zstd" => t.codec = Some(Codec::Zstd),
                "auto-compress" => t.auto = true,
                "preserve-permissions" | "same-permissions" | "preserve" => t.preserve = true,
                "no-same-permissions" => t.preserve = false,
                "same-owner" => t.same_owner = true,
                "no-same-owner" => t.same_owner = false,
                "verbose" => t.verbose = true,
                "file" => t.file = v,
                "directory" => {
                    cur_dir = v.clone();
                    t.dir = v;
                }
                "exclude" => t.excludes.push(v.unwrap()),
                "exclude-from" => {
                    let f = v.unwrap();
                    t.excludes.extend(fs::read_to_string(&f).map_err(|e| format!("{}: {}", f, emsg(&e)))?.lines().map(String::from));
                }
                "strip-components" => t.strip = v.unwrap().parse().map_err(|_| "invalid number for --strip-components")?,
                "keep-old-files" | "skip-old-files" => t.keep_old = true,
                "to-stdout" => t.to_stdout = true,
                "dereference" => t.dereference = true,
                "one-file-system" => t.one_fs = true,
                "touch" => t.touch = true,
                "files-from" => files_from.push(v.unwrap()),
                "null" => null = true,
                // Ignoring these would make an archive other than the one asked for.
                "transform" | "mode" | "exclude-vcs" => return Err(format!("option --{} is not supported", canon)),
                "no-recursion" => t.no_recursion = true,
                "recursion" => t.no_recursion = false,
                "remove-files" => t.remove_files = true,
                "owner" => t.owner = Some(account(&v.unwrap(), &super::sysutils::passwd_entries(), "owner")?),
                "group" => t.group = Some(account(&v.unwrap(), &super::sysutils::group_entries(), "group")?),
                "mtime" => t.mtime = Some(fixed_time(&v.unwrap())?),
                "one-top-level" => t.top = Some(inline.clone()),
                "use-compress-program" => {
                    t.codec = Some(match v.unwrap().split_whitespace().next().unwrap_or("") {
                        "zstd" => Codec::Zstd,
                        "xz" => Codec::Xz,
                        "bzip2" => Codec::Bzip2,
                        _ => Codec::Gzip,
                    })
                }
                _ => {}
            }
        } else {
            t.paths.push((cur_dir.clone(), a));
        }
        i += 1;
    }
    for f in files_from {
        let text = if f == "-" { io::read_to_string(io::stdin()).unwrap_or_default() } else { fs::read_to_string(&f).map_err(|e| format!("{}: {}", f, emsg(&e)))? };
        let names = text.split(if null { '\0' } else { '\n' });
        t.paths.extend(names.filter(|l| !l.is_empty()).map(|l| (cur_dir.clone(), l.to_string())));
    }
    if [t.create, t.extract, t.list, t.append].iter().filter(|b| **b).count() != 1 {
        return Err("You must specify one of the '-Acdtrux', '--delete' or '--test-label' options\nTry 'tar --help' for more information.".into());
    }
    Ok(t)
}

/// `NAME`, `ID` or `NAME:ID`, looked up in passwd or group lines split on ':'.
fn account(spec: &str, entries: &[Vec<String>], what: &str) -> Result<(u64, String), String> {
    let bad = || format!("{}: invalid {}", spec, what);
    if let Some((name, id)) = spec.split_once(':') {
        return Ok((id.parse().map_err(|_| bad())?, name.to_string()));
    }
    if let Ok(id) = spec.parse::<u64>() {
        let name = entries.iter().find(|f| f.len() > 2 && f[2] == spec).map(|f| f[0].clone());
        return Ok((id, name.or_else(|| (id == 0).then(|| "root".into())).unwrap_or_default()));
    }
    let id = entries.iter().find(|f| f.len() > 2 && f[0] == spec).and_then(|f| f[2].parse().ok());
    let id = id.or((spec == "root").then_some(0)).ok_or_else(bad)?;
    Ok((id, spec.to_string()))
}

/// The `--mtime` value: a date, `@seconds`, or a file whose time is taken.
fn fixed_time(spec: &str) -> Result<u64, String> {
    if spec.starts_with(['/', '.']) {
        return fs::metadata(spec).map(|m| m.mtime().max(0) as u64).map_err(|e| format!("{}: {}", spec, emsg(&e)));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    super::datecmd::parse(spec, now).map(|t| t.max(0) as u64).map_err(|_| format!("invalid date '{}'", spec))
}

/// GNU --exclude: a pattern may match the whole name, or any trailing part after a '/', or any leading directory.
fn excluded(pats: &[String], name: &str) -> bool {
    if pats.is_empty() {
        return false;
    }
    let name = name.trim_end_matches('/');
    let parts: Vec<&str> = name.split('/').collect();
    for end in 1..=parts.len() {
        for start in 0..end {
            let sub = parts[start..end].join("/");
            if pats.iter().any(|p| crate::regex::glob_match(p, &sub)) {
                return true;
            }
        }
    }
    false
}

fn type_char(t: ::tar::EntryType) -> char {
    use ::tar::EntryType as E;
    match t {
        E::Directory => 'd',
        E::Symlink => 'l',
        E::Link => 'h',
        E::Char => 'c',
        E::Block => 'b',
        E::Fifo => 'p',
        _ => '-',
    }
}

fn perm_string(mode: u32) -> String {
    let mut s = String::new();
    for (i, (r, w, x)) in [(0o400, 0o200, 0o100), (0o040, 0o020, 0o010), (0o004, 0o002, 0o001)].iter().enumerate() {
        s.push(if mode & r != 0 { 'r' } else { '-' });
        s.push(if mode & w != 0 { 'w' } else { '-' });
        let special = [0o4000, 0o2000, 0o1000][i];
        s.push(match (mode & x != 0, mode & special != 0) {
            (true, false) => 'x',
            (false, false) => '-',
            (true, true) => if i == 2 { 't' } else { 's' },
            (false, true) => if i == 2 { 'T' } else { 'S' },
        });
    }
    s
}

fn list_line<R: Read>(e: &::tar::Entry<R>, name: &str) -> String {
    let h = e.header();
    let owner = h.username().ok().flatten().map(String::from).unwrap_or_else(|| h.uid().unwrap_or(0).to_string());
    let group = h.groupname().ok().flatten().map(String::from).unwrap_or_else(|| h.gid().unwrap_or(0).to_string());
    let when = super::fmt_time(h.mtime().unwrap_or(0) as i64, "%Y-%m-%d %H:%M");
    let mut line = format!("{}{} {}/{} {:>7} {} {}", type_char(h.entry_type()), perm_string(h.mode().unwrap_or(0)), owner, group, h.size().unwrap_or(0), when, name);
    if h.entry_type() == ::tar::EntryType::Symlink {
        if let Ok(Some(l)) = e.link_name() {
            line.push_str(&format!(" -> {}", l.display()));
        }
    } else if h.entry_type() == ::tar::EntryType::Link {
        if let Ok(Some(l)) = e.link_name() {
            line.push_str(&format!(" link to {}", l.display()));
        }
    }
    line
}

fn entry_name<R: Read>(e: &::tar::Entry<R>) -> String {
    let raw = e.path_bytes();
    let s = crate::unicode::from_bytes(&raw);
    if e.header().entry_type() == ::tar::EntryType::Directory && !s.ends_with('/') { format!("{}/", s) } else { s }
}

fn tar(args: &[String]) -> Res {
    let t = parse_tar(args)?;
    let name = t.file.clone().unwrap_or_else(|| "-".into());
    let to_out = |s: &str| {
        // With -f - the listing would mix with the archive; GNU then writes it to stderr.
        if name == "-" && t.create { eprintln!("{}", s) } else { println!("{}", s) }
    };
    if t.create || t.append {
        let codec = t.codec.unwrap_or_else(|| Codec::by_name(&name));
        if t.paths.is_empty() {
            return Err("Cowardly refusing to create an empty archive\nTry 'tar --help' for more information.".into());
        }
        let orig_cwd = std::env::current_dir().ok();
        let (sink, own): (Box<dyn Write + Send>, Option<fs::Metadata>) = if name == "-" {
            (Box::new(io::stdout()), fs::metadata("/proc/self/fd/1").ok())
        } else if t.append {
            if codec != Codec::Plain {
                return Err("cannot update compressed archives".into());
            }
            let mut f = fs::OpenOptions::new().read(true).write(true).open(&name).map_err(|e| format!("{}: {}", name, emsg(&e)))?;
            // Cut the end-of-archive zero blocks, then append.
            let len = find_tar_end(&mut f).map_err(|e| format!("{}: {}", name, emsg(&e)))?;
            f.set_len(len).map_err(|e| emsg(&e))?;
            use std::io::Seek;
            f.seek(io::SeekFrom::Start(len)).map_err(|e| emsg(&e))?;
            let meta = f.metadata().ok();
            (Box::new(io::BufWriter::new(f)), meta)
        } else {
            let file = fs::File::create(&name).map_err(|e| format!("{}: Cannot open: {}", name, emsg(&e)))?;
            let meta = file.metadata().map_err(|e| format!("{}: {}", name, emsg(&e)))?;
            (Box::new(io::BufWriter::new(file)), Some(meta))
        };
        let own = own.filter(|m| m.is_file()).map(|m| (m.dev(), m.ino()));
        let sink = codec.writer(sink, if codec == Codec::Bzip2 { 9 } else { 6 }).map_err(|e| format!("{}", e))?;
        let mut b = ::tar::Builder::new(sink);
        b.follow_symlinks(t.dereference);
        let mut rc = 0;
        // What `--remove-files` deletes once the archive is safely written.
        let added = std::cell::RefCell::new(Vec::new());
        for (dir, p) in &t.paths {
            if let Some(d) = dir {
                if let Some(o) = &orig_cwd {
                    let _ = std::env::set_current_dir(o);
                }
                std::env::set_current_dir(d).map_err(|e| format!("{}: Cannot open: {}", d, emsg(&e)))?;
            }
            // Stored without a leading slash, so extracting never writes to an absolute path.
            let stored = p.trim_start_matches('/');
            let stored = if stored.is_empty() { "." } else { stored };
            if let Err(e) = fs::symlink_metadata(p) {
                eprintln!("tar: {}: Cannot stat: {}", p, emsg(&e));
                rc = 2;
                continue;
            }
            let ctx = AddCtx {
                excludes: &t.excludes, verbose: t.verbose, own, one_fs: t.one_fs, deref: t.dereference,
                recurse: !t.no_recursion, owner: t.owner.as_ref(), group: t.group.as_ref(), mtime: t.mtime,
                added: t.remove_files.then_some(&added),
            };
            let dev = fs::metadata(p).map(|m| m.dev()).unwrap_or(0);
            if let Err(e) = add_tree(&mut b, Path::new(p), Path::new(stored), &ctx, dev, &to_out) {
                eprintln!("tar: {}: {}", p, emsg(&e));
                rc = 2;
            }
        }
        let inner = b.into_inner().map_err(|e| format!("{}", e))?;
        inner.done().map_err(|e| format!("{}", e))?;
        // Contents were added after their folder, so go backwards; a folder that still
        // holds something (excluded, or not readable) stays.
        for (path, is_dir) in added.into_inner().into_iter().rev() {
            let gone = if is_dir { fs::remove_dir(&path) } else { fs::remove_file(&path) };
            if let Err(e) = gone {
                eprintln!("tar: {}: Cannot remove: {}", path.display(), emsg(&e));
                rc = 2;
            }
        }
        return Ok(rc);
    }
    // The compression is told by the first bytes, whatever the name or the options say.
    let raw = input(&name).map_err(|e| format!("{}: Cannot open: {}", name, emsg(&e)))?;
    let (codec, raw) = sniff_reader(raw).map_err(|e| format!("{}", e))?;
    let reader = codec.reader(raw).map_err(|e| format!("{}", e))?;
    let mut archive = ::tar::Archive::new(reader);
    let wanted = |path: &str| -> bool {
        if t.paths.is_empty() {
            return true;
        }
        let path = path.trim_end_matches('/');
        t.paths.iter().any(|(_, p)| {
            let p = p.trim_end_matches('/');
            path == p || path.starts_with(&format!("{}/", p)) || crate::regex::glob_match(p, path)
        })
    };
    if t.list {
        for e in archive.entries().map_err(|e| format!("{}", e))? {
            let e = e.map_err(|e| format!("{}", e))?;
            let path = entry_name(&e);
            if !wanted(&path) || excluded(&t.excludes, &path) {
                continue;
            }
            if t.verbose {
                println!("{}", list_line(&e, &path));
            } else {
                println!("{}", path);
            }
        }
        drain(archive)?;
        return Ok(0);
    }
    let mut dest = PathBuf::from(t.dir.clone().unwrap_or_else(|| ".".into()));
    let top = t.top.as_ref().map(|named| {
        named.clone().unwrap_or_else(|| {
            let base = name.rsplit('/').next().unwrap_or(&name);
            base.find(".tar").or_else(|| base.rfind('.')).map_or(base, |i| &base[..i]).to_string()
        })
    });
    if let Some(top) = &top {
        if top.is_empty() || top == "-" || top.contains('/') || top == ".." {
            return Err("--one-top-level needs a folder name".into());
        }
        dest.push(top);
    }
    if !t.to_stdout {
        fs::create_dir_all(&dest).map_err(|e| format!("{}: Cannot open: {}", dest.display(), emsg(&e)))?;
    }
    archive.set_preserve_permissions(true);
    archive.set_mask(if t.preserve { 0 } else { 0o6000 });
    // SAFETY: plain getter.
    let root = unsafe { libc::geteuid() } == 0;
    archive.set_preserve_ownerships(t.same_owner || (root && t.preserve));
    archive.set_preserve_mtime(!t.touch);
    let mut rc = 0;
    for e in archive.entries().map_err(|e| format!("{}", e))? {
        let mut e = e.map_err(|e| format!("{}", e))?;
        let path = entry_name(&e);
        if !wanted(&path) || excluded(&t.excludes, &path) {
            continue;
        }
        if t.verbose {
            println!("{}", path);
        }
        if t.to_stdout {
            if e.header().entry_type().is_file() {
                io::copy(&mut e, &mut io::stdout()).map_err(|e| emsg(&e))?;
            }
            continue;
        }
        // Strip leading components and refuse anything that leaves the destination.
        let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
        if comps.len() <= t.strip {
            continue;
        }
        let mut kept = &comps[t.strip..];
        // Already below the top folder: not put there twice.
        if top.as_deref().is_some_and(|top| kept.first() == Some(&top)) {
            kept = &kept[1..];
        }
        let rel: PathBuf = kept.iter().collect();
        if comps.contains(&"..") {
            eprintln!("tar: {}: Member name contains '..'", path);
            rc = 2;
            continue;
        }
        let target = dest.join(&rel);
        if t.keep_old && fs::symlink_metadata(&target).is_ok() && !e.header().entry_type().is_dir() {
            eprintln!("tar: {}: Cannot open: File exists", rel.display());
            rc = 2;
            continue;
        }
        // A symlink on the way (from this archive or already there) must not lead the
        // member, or the directories made for it, out of the destination.
        if !stays_inside(&dest, &rel) {
            eprintln!("tar: {}: Cannot extract: the path leads outside {}", rel.display(), dest.display());
            rc = 2;
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::symlink_metadata(&target).map(|m| !m.is_dir()).unwrap_or(false) {
            let _ = fs::remove_file(&target);
        }
        // A hard link names another member, so it is found under the destination (and
        // stripped the same way), not under the current directory.
        let unpacked = if e.header().entry_type() == ::tar::EntryType::Link {
            hard_link_member(&e, &dest, t.strip, &target)
        } else {
            e.unpack(&target).map(drop)
        };
        match unpacked {
            Ok(()) => {}
            Err(err) => {
                eprintln!("tar: {}: Cannot extract: {}", rel.display(), emsg(&err));
                rc = 2;
            }
        }
    }
    drain(archive)?;
    Ok(rc)
}

/// Whether the directories above `rel` under `dest` are all really under `dest`.
fn stays_inside(dest: &Path, rel: &Path) -> bool {
    let Ok(root) = fs::canonicalize(dest) else { return false };
    let mut at = root.clone();
    let parents = rel.parent().into_iter().flat_map(Path::components);
    for part in parents {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => match fs::canonicalize(&at) {
                Ok(real) if real.starts_with(&root) => at = real,
                _ => return false,
            },
            Ok(_) => {}
            // Not there yet: it and what is below will be plain directories.
            Err(_) => return true,
        }
    }
    true
}

/// Make the hard link a member asks for, to another file under `dest`.
fn hard_link_member<R: io::Read>(e: &::tar::Entry<R>, dest: &Path, strip: usize, target: &Path) -> io::Result<()> {
    let refused = || io::Error::other("the link leads outside the destination");
    let name = e.link_name()?.ok_or_else(refused)?;
    let comps: Vec<_> = name.components().filter(|c| !matches!(c, std::path::Component::CurDir | std::path::Component::RootDir)).collect();
    if comps.len() <= strip || comps.iter().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(refused());
    }
    let rel: PathBuf = comps[strip..].iter().collect();
    if !stays_inside(dest, &rel) {
        return Err(refused());
    }
    fs::hard_link(dest.join(rel), target)
}

/// Offset of the first of the two trailing zero blocks of an uncompressed archive.
fn find_tar_end(f: &mut fs::File) -> io::Result<u64> {
    use std::io::Seek;
    let len = f.metadata()?.len();
    f.seek(io::SeekFrom::Start(0))?;
    let mut off = 0u64;
    let mut hdr = [0u8; 512];
    while off + 512 <= len {
        f.read_exact(&mut hdr)?;
        if hdr.iter().all(|&b| b == 0) {
            return Ok(off);
        }
        let size = std::str::from_utf8(&hdr[124..136]).ok().and_then(|s| u64::from_str_radix(s.trim_matches(|c: char| c == '\0' || c == ' '), 8).ok()).unwrap_or(0);
        let skip = size.div_ceil(512) * 512;
        off += 512 + skip;
        f.seek(io::SeekFrom::Start(off))?;
    }
    Ok(off.min(len))
}

/// Read to the very end, where the compressed stream has its checksum.
fn drain(archive: ::tar::Archive<Box<dyn Read>>) -> Result<(), String> {
    io::copy(&mut archive.into_inner(), &mut io::sink()).map(drop).map_err(|e| format!("{}", e))
}

struct AddCtx<'a> {
    excludes: &'a [String],
    verbose: bool,
    own: Option<(u64, u64)>,
    one_fs: bool,
    deref: bool,
    recurse: bool,
    owner: Option<&'a (u64, String)>,
    group: Option<&'a (u64, String)>,
    mtime: Option<u64>,
    added: Option<&'a std::cell::RefCell<Vec<(PathBuf, bool)>>>,
}

impl AddCtx<'_> {
    fn added(&self, disk: &Path, is_dir: bool) -> io::Result<()> {
        if let Some(list) = self.added {
            // Absolute, as a later `-C` changes where relative names point.
            list.borrow_mut().push((std::path::absolute(disk)?, is_dir));
        }
        Ok(())
    }

    /// The header for `meta` with what `--owner`, `--group` and `--mtime` replace.
    fn header(&self, meta: &fs::Metadata) -> ::tar::Header {
        let mut h = ::tar::Header::new_gnu();
        h.set_metadata(meta);
        let own = Some((meta.uid() as u64, super::user_name(meta.uid()))).filter(|(id, n)| *n != id.to_string());
        let group = Some((meta.gid() as u64, super::sysutils::group_name(meta.gid()))).filter(|(id, n)| *n != id.to_string());
        if let Some((id, name)) = self.owner.cloned().or(own) {
            h.set_uid(id);
            let _ = h.set_username(&name);
        }
        if let Some((id, name)) = self.group.cloned().or(group) {
            h.set_gid(id);
            let _ = h.set_groupname(&name);
        }
        if let Some(t) = self.mtime {
            h.set_mtime(t);
        }
        h
    }
}

/// Store one entry under `name` exactly as given (the tar crate would drop a leading
/// "./"), with the long-name records GNU tar uses when it does not fit the header.
fn store<W: Write>(tar: &mut ::tar::Builder<W>, mut h: ::tar::Header, name: &str, link: Option<PathBuf>, data: impl Read) -> io::Result<()> {
    if name.len() < 100 && link.as_ref().is_none_or(|l| l.as_os_str().len() < 100) {
        let old = h.as_old_mut();
        old.name = [0; 100];
        old.name[..name.len()].copy_from_slice(name.as_bytes());
        if let Some(l) = link {
            h.set_link_name(l)?;
        }
        h.set_cksum();
        return tar.append(&h, data);
    }
    match link {
        Some(l) => tar.append_link(&mut h, name, l),
        None => tar.append_data(&mut h, name, data),
    }
}

/// Add `disk` and everything below it as `stored`; links are not followed unless asked.
fn add_tree<W: Write>(tar: &mut ::tar::Builder<W>, disk: &Path, stored: &Path, cx: &AddCtx, dev: u64, say: &dyn Fn(&str)) -> io::Result<()> {
    let meta = if cx.deref { fs::metadata(disk).or_else(|_| fs::symlink_metadata(disk))? } else { fs::symlink_metadata(disk)? };
    if cx.own == Some((meta.dev(), meta.ino())) {
        eprintln!("tar: {}: file is the archive; not dumped", disk.display());
        return Ok(());
    }
    let sname = stored.to_string_lossy().to_string();
    if excluded(cx.excludes, &sname) {
        return Ok(());
    }
    let kind = meta.file_type();
    let replaced = cx.owner.is_some() || cx.group.is_some() || cx.mtime.is_some();
    if !meta.is_dir() {
        if cx.verbose {
            say(&sname);
        }
        let dotted = sname.starts_with("./") && sname.len() < 100;
        if kind.is_symlink() && (replaced || dotted) {
            store(tar, cx.header(&meta), &sname, Some(fs::read_link(disk)?), io::empty())?;
        } else if meta.is_file() && (replaced || dotted) {
            store(tar, cx.header(&meta), &sname, None, fs::File::open(disk)?)?;
        } else if replaced {
            // A pipe or a device: nothing to read, only the numbers.
            use std::os::unix::fs::FileTypeExt;
            let mut h = cx.header(&meta);
            if kind.is_block_device() || kind.is_char_device() {
                h.set_device_major(libc::major(meta.rdev()))?;
                h.set_device_minor(libc::minor(meta.rdev()))?;
            }
            store(tar, h, &sname, None, io::empty())?;
        } else {
            tar.append_path_with_name(disk, stored)?;
        }
        return cx.added(disk, false);
    }
    if cx.verbose {
        say(&format!("{}/", sname.trim_end_matches('/')));
    }
    // Directories are stored with a trailing slash, as GNU tar does.
    let slashed = format!("{}/", sname.trim_end_matches('/'));
    store(tar, cx.header(&meta), &slashed, None, io::empty())?;
    cx.added(disk, true)?;
    if !cx.recurse {
        return Ok(());
    }
    if cx.one_fs && meta.dev() != dev {
        return Ok(());
    }
    let mut names = fs::read_dir(disk)?.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>()?;
    names.sort();
    for n in names {
        if let Err(e) = add_tree(tar, &disk.join(&n), &stored.join(&n), cx, dev, say) {
            eprintln!("tar: {}: {}", disk.join(&n).display(), emsg(&e));
        }
    }
    Ok(())
}

// ───────────── diff ─────────────

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Op {
    Same,
    Del,
    Add,
}

/// The shortest edit script between two lists of lines.
pub(super) fn edit_script(a: &[&str], b: &[&str]) -> Vec<(Op, usize)> {
    let (mut pre, mut post) = (0, 0);
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    while post < a.len() - pre && post < b.len() - pre && a[a.len() - 1 - post] == b[b.len() - 1 - post] {
        post += 1;
    }
    let (ma, mb) = (&a[pre..a.len() - post], &b[pre..b.len() - post]);
    let mut script: Vec<(Op, usize)> = (0..pre).map(|i| (Op::Same, i)).collect();
    let (n, m) = (ma.len(), mb.len());
    if n * m > 25_000_000 {
        // Too big for the table: show the middle as replaced.
        script.extend((0..n).map(|i| (Op::Del, pre + i)));
        script.extend((0..m).map(|j| (Op::Add, pre + j)));
    } else {
        let w = m + 1;
        let mut t = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * w + j] = if ma[i] == mb[j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && ma[i] == mb[j] {
                script.push((Op::Same, pre + i));
                i += 1;
                j += 1;
            } else if i < n && (j == m || t[(i + 1) * w + j] >= t[i * w + j + 1]) {
                script.push((Op::Del, pre + i));
                i += 1;
            } else {
                script.push((Op::Add, pre + j));
                j += 1;
            }
        }
    }
    script.extend((0..post).map(|k| (Op::Same, a.len() - post + k)));
    script
}

/// Unified diff text; empty when the inputs are equal.
pub fn unified(old_name: &str, new_name: &str, old: &str, new: &str, context: usize) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let script = edit_script(&a, &b);
    if script.iter().all(|s| s.0 == Op::Same) {
        return String::new();
    }
    // Where each script step sits in the old and the new file.
    let (mut ai, mut bi) = (0usize, 0usize);
    let pos: Vec<(usize, usize)> = script
        .iter()
        .map(|s| {
            let p = (ai, bi);
            match s.0 {
                Op::Same => (ai, bi) = (ai + 1, bi + 1),
                Op::Del => ai += 1,
                Op::Add => bi += 1,
            }
            p
        })
        .collect();
    let changes: Vec<usize> = (0..script.len()).filter(|&i| script[i].0 != Op::Same).collect();
    let mut out = format!("--- {}\n+++ {}\n", old_name, new_name);
    let mut k = 0;
    while k < changes.len() {
        let start = changes[k].saturating_sub(context);
        let mut end = changes[k];
        // Changes closer than twice the context share one hunk.
        while k + 1 < changes.len() && changes[k + 1] <= end + 2 * context + 1 {
            k += 1;
            end = changes[k];
        }
        let stop = (end + context + 1).min(script.len());
        let (mut old_len, mut new_len) = (0, 0);
        let mut body = String::new();
        for (op, idx) in &script[start..stop] {
            match op {
                Op::Same => {
                    old_len += 1;
                    new_len += 1;
                    body.push_str(&format!(" {}\n", a[*idx]));
                }
                Op::Del => {
                    old_len += 1;
                    body.push_str(&format!("-{}\n", a[*idx]));
                }
                Op::Add => {
                    new_len += 1;
                    body.push_str(&format!("+{}\n", b[*idx]));
                }
            }
        }
        let range = |from: usize, len: usize| match len {
            0 => format!("{},0", from),
            1 => format!("{}", from + 1),
            _ => format!("{},{}", from + 1, len),
        };
        let (os, ns) = pos[start];
        out.push_str(&format!("@@ -{} +{} @@\n{}", range(os, old_len), range(ns, new_len), body));
        k += 1;
    }
    out
}

fn diff(args: &[String]) -> Res {
    let mut options = Diff { context: 3, brief: false, recursive: false };
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-u" | "--unified" => {}
            "-q" | "--brief" => options.brief = true,
            "-r" | "--recursive" => options.recursive = true,
            "-ru" | "-ur" => options.recursive = true,
            "-rq" | "-qr" => (options.recursive, options.brief) = (true, true),
            "-U" => options.context = it.next().and_then(|v| v.parse().ok()).ok_or("diff: -U needs a number")?,
            s if s.starts_with("-U") => options.context = s[2..].parse().map_err(|_| "diff: -U needs a number")?,
            s if s.starts_with('-') && s != "-" => return Err(format!("diff: unknown option {} (only unified output is available)", s)),
            s => files.push(s.to_string()),
        }
    }
    let [old, new] = files.as_slice() else {
        return Err("usage: diff [-r] [-q] [-U N] FILE1 FILE2".into());
    };
    if std::path::Path::new(old).is_dir() && std::path::Path::new(new).is_dir() {
        return options.directories(old, new);
    }
    options.files(old, new)
}

struct Diff {
    context: usize,
    brief: bool,
    recursive: bool,
}

impl Diff {
    /// Compare two files: 0 when they are the same, 1 when they differ.
    fn files(&self, old: &str, new: &str) -> Res {
        let bytes = |path: &str| {
            let mut data = Vec::new();
            input(path).and_then(|mut r| r.read_to_end(&mut data)).map_err(|e| format!("diff: {}: {}", path, e))?;
            Ok::<_, String>(data)
        };
        let (a, b) = (bytes(old)?, bytes(new)?);
        if a == b {
            return Ok(0);
        }
        let binary = |d: &[u8]| d.contains(&0) || std::str::from_utf8(d).is_err();
        if self.brief {
            println!("Files {} and {} differ", old, new);
        } else if binary(&a) || binary(&b) {
            println!("Binary files {} and {} differ", old, new);
        } else {
            print!("{}", unified(old, new, &String::from_utf8_lossy(&a), &String::from_utf8_lossy(&b), self.context));
        }
        Ok(1)
    }

    /// Compare what two directories hold; below them too with -r. Links to directories
    /// are not followed, so a loop cannot trap the walk.
    fn directories(&self, old: &str, new: &str) -> Res {
        let names = |dir: &str| {
            let mut out = std::collections::BTreeSet::new();
            for entry in std::fs::read_dir(dir).map_err(|e| format!("diff: {}: {}", dir, e))? {
                out.insert(entry.map_err(|e| format!("diff: {}: {}", dir, e))?.file_name().to_string_lossy().into_owned());
            }
            Ok::<_, String>(out)
        };
        let (a, b) = (names(old)?, names(new)?);
        let mut status = 0;
        for name in a.union(&b) {
            if !b.contains(name) || !a.contains(name) {
                println!("Only in {}: {}", if a.contains(name) { old } else { new }, name);
                status = 1;
                continue;
            }
            let (x, y) = (format!("{}/{}", old.trim_end_matches('/'), name), format!("{}/{}", new.trim_end_matches('/'), name));
            let real_dir = |p: &str| std::fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false);
            let found = match (real_dir(&x), real_dir(&y)) {
                (true, true) if self.recursive => self.directories(&x, &y)?,
                (true, true) => {
                    println!("Common subdirectories: {} and {}", x, y);
                    0
                }
                (false, false) => self.files(&x, &y)?,
                _ => {
                    println!("File {} and {} are of different types", x, y);
                    1
                }
            };
            status = status.max(found);
        }
        Ok(status)
    }
}

// ───────────── patch ─────────────

struct Hunk {
    old_start: usize,
    old: Vec<String>,
    new: Vec<String>,
}

struct FilePatch {
    old_name: String,
    new_name: String,
    hunks: Vec<Hunk>,
}

fn parse_patch(text: &str) -> Result<Vec<FilePatch>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut files = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        // Context diff: "*** old" / "--- new" / "***************" / "*** a,b ****" ...
        if lines[i].starts_with("*** ") && i + 1 < lines.len() && lines[i + 1].starts_with("--- ") {
            let name = |l: &str| l[4..].split('\t').next().unwrap_or("").trim().to_string();
            let mut fp = FilePatch { old_name: name(lines[i]), new_name: name(lines[i + 1]), hunks: Vec::new() };
            i += 2;
            while i < lines.len() && lines[i] == "***************" {
                i += 1;
                let head = lines.get(i).copied().unwrap_or("");
                let r = head.trim_start_matches("*** ").trim_end_matches(" ****");
                let start: usize = r.split(',').next().and_then(|x| x.parse().ok()).ok_or("**** Only garbage was found in the patch input.")?;
                i += 1;
                let (mut old_sec, mut new_sec): (Vec<(char, String)>, Vec<(char, String)>) = (Vec::new(), Vec::new());
                while i < lines.len() && !lines[i].starts_with("--- ") {
                    let l = lines[i];
                    if l.starts_with('\\') {
                        i += 1;
                        continue;
                    }
                    old_sec.push((l.chars().next().unwrap_or(' '), l.get(2..).unwrap_or("").to_string()));
                    i += 1;
                }
                i += 1; // "--- c,d ----"
                while i < lines.len() && !lines[i].starts_with("***************") && !lines[i].starts_with("*** ") {
                    let l = lines[i];
                    if l.starts_with('\\') {
                        i += 1;
                        continue;
                    }
                    new_sec.push((l.chars().next().unwrap_or(' '), l.get(2..).unwrap_or("").to_string()));
                    i += 1;
                }
                let ctx = |sec: &Vec<(char, String)>| sec.iter().filter(|x| x.0 == ' ').map(|x| x.1.clone()).collect::<Vec<_>>();
                let old: Vec<String> = if old_sec.is_empty() { ctx(&new_sec) } else { old_sec.iter().filter(|x| x.0 != '+').map(|x| x.1.clone()).collect() };
                let new: Vec<String> = if new_sec.is_empty() { ctx(&old_sec) } else { new_sec.iter().filter(|x| x.0 != '-').map(|x| x.1.clone()).collect() };
                fp.hunks.push(Hunk { old_start: start.max(1), old, new });
            }
            files.push(fp);
            continue;
        }
        // Normal diff: "3c3" / "2a3,4" / "5,6d4" with "< " and "> " lines (no file names).
        let normal = |l: &str| -> Option<(usize, char)> {
            let pos = l.find(['a', 'c', 'd'])?;
            let (a, rest) = (&l[..pos], &l[pos + 1..]);
            let ok = |x: &str| !x.is_empty() && x.split(',').all(|p| p.parse::<usize>().is_ok());
            if ok(a) && ok(rest) { Some((a.split(',').next()?.parse().ok()?, l.as_bytes()[pos] as char)) } else { None }
        };
        if let Some((start, op)) = normal(lines[i]) {
            let mut fp = FilePatch { old_name: String::new(), new_name: String::new(), hunks: Vec::new() };
            while i < lines.len() {
                let Some((st, op2)) = normal(lines[i]) else { break };
                let _ = (start, op);
                i += 1;
                let (mut old, mut new) = (Vec::new(), Vec::new());
                while i < lines.len() && (lines[i].starts_with("< ") || lines[i] == "---" || lines[i].starts_with("> ") || lines[i].starts_with('\\')) {
                    let l = lines[i];
                    if let Some(x) = l.strip_prefix("< ") {
                        old.push(x.to_string());
                    } else if let Some(x) = l.strip_prefix("> ") {
                        new.push(x.to_string());
                    }
                    i += 1;
                }
                fp.hunks.push(Hunk { old_start: if op2 == 'a' { st + 1 } else { st }, old, new });
            }
            files.push(fp);
            continue;
        }
        if !(lines[i].starts_with("--- ") && i + 1 < lines.len() && lines[i + 1].starts_with("+++ ")) {
            i += 1;
            continue;
        }
        let name = |l: &str| l[4..].split('\t').next().unwrap_or("").trim().to_string();
        let mut fp = FilePatch { old_name: name(lines[i]), new_name: name(lines[i + 1]), hunks: Vec::new() };
        i += 2;
        while i < lines.len() && lines[i].starts_with("@@ ") {
            let head = lines[i];
            let old_part = head.split_whitespace().nth(1).ok_or("patch: bad hunk header")?;
            let (start, len) = parse_range(old_part.trim_start_matches('-'))?;
            let new_len = parse_range(head.split_whitespace().nth(2).ok_or("patch: bad hunk header")?.trim_start_matches('+'))?.1;
            let mut h = Hunk { old_start: if len == 0 { start + 1 } else { start }, old: Vec::new(), new: Vec::new() };
            i += 1;
            while i < lines.len() && (h.old.len() < len || h.new.len() < new_len) {
                let l = lines[i];
                match l.chars().next() {
                    Some('\\') => {}
                    Some('+') => h.new.push(l[1..].to_string()),
                    Some('-') => h.old.push(l[1..].to_string()),
                    Some(' ') | None => {
                        let s = l.get(1..).unwrap_or("").to_string();
                        h.old.push(s.clone());
                        h.new.push(s);
                    }
                    _ => return Err(format!("patch: unexpected line in a hunk: {}", l)),
                }
                i += 1;
            }
            while i < lines.len() && lines[i].starts_with('\\') {
                i += 1;
            }
            fp.hunks.push(h);
        }
        files.push(fp);
    }
    if files.is_empty() {
        return Err("**** Only garbage was found in the patch input.".into());
    }
    Ok(files)
}

fn parse_range(s: &str) -> Result<(usize, usize), String> {
    let bad = || format!("patch: bad range '{}'", s);
    match s.split_once(',') {
        Some((a, b)) => Ok((a.parse().map_err(|_| bad())?, b.parse().map_err(|_| bad())?)),
        None => Ok((s.parse().map_err(|_| bad())?, 1)),
    }
}

/// Apply the hunks to `lines`, looking near where each says it belongs.
fn apply(lines: &mut Vec<String>, hunks: &[Hunk], reverse: bool) -> Vec<usize> {
    apply_noisy(lines, hunks, reverse, true, &mut Vec::new())
}

/// Like `apply`, also telling where hunks landed away from their place.
fn apply_noisy(lines: &mut Vec<String>, hunks: &[Hunk], reverse: bool, _quiet: bool, notes: &mut Vec<String>) -> Vec<usize> {
    let mut failed = Vec::new();
    let mut shift: isize = 0;
    for (n, h) in hunks.iter().enumerate() {
        let (from, to) = if reverse { (&h.new, &h.old) } else { (&h.old, &h.new) };
        let expect = (h.old_start as isize - 1 + shift).max(0) as usize;
        let fits = |at: usize| at + from.len() <= lines.len() && lines[at..at + from.len()] == from[..];
        let found = (0..=lines.len()).find_map(|d| {
            [expect.checked_sub(d), Some(expect + d)].into_iter().flatten().find(|&at| fits(at))
        });
        match found {
            Some(at) => {
                let off = at as isize - expect as isize;
                if off != 0 {
                    notes.push(format!("Hunk #{} succeeded at {} (offset {} line{}).", n + 1, at + 1, off, if off.abs() == 1 { "" } else { "s" }));
                }
                lines.splice(at..at + from.len(), to.iter().cloned());
                shift = at as isize - (h.old_start as isize - 1) + (to.len() as isize - from.len() as isize);
            }
            None => failed.push(n + 1),
        }
    }
    failed
}

/// A file name taken from a patch, which is not to be trusted: it must stay below `root`,
/// by its spelling and without passing through (or being) a symbolic link.
fn patch_path(root: &Path, name: &str) -> Result<PathBuf, &'static str> {
    let mut path = root.to_path_buf();
    let mut named = false;
    for c in Path::new(name).components() {
        match c {
            Component::CurDir => {}
            Component::Normal(part) => {
                path.push(part);
                named = true;
                if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err("it goes through a symbolic link");
                }
            }
            Component::ParentDir => return Err("'..' is not allowed"),
            Component::RootDir | Component::Prefix(_) => return Err("it is an absolute path"),
        }
    }
    if named {
        Ok(path)
    } else {
        Err("it names no file")
    }
}

struct PatchOpts {
    strip: usize,
    reverse: bool,
    dry: bool,
    /// The FILE argument: the user's own choice, so taken as it is.
    file: Option<String>,
    quiet: bool,
    backup: bool,
    numbered: bool,
    skip_applied: bool,
    out: Option<String>,
}

/// Apply each file's hunks; names from the patch are looked up under `root`.
fn patch_files(root: &Path, files: &[FilePatch], o: &PatchOpts) -> Res {
    let mut status = 0;
    for fp in files {
        let pick = |n: &str| -> String { n.split('/').skip(o.strip).collect::<Vec<_>>().join("/") };
        // Reversed, the patch goes from the "new" side to the "old" one.
        let (before, after) = if o.reverse { (&fp.new_name, &fp.old_name) } else { (&fp.old_name, &fp.new_name) };
        let creating = before == "/dev/null";
        let deleting = after == "/dev/null";
        let name = match &o.file {
            Some(f) => f.clone(),
            None if deleting => pick(before),
            None if creating => pick(after),
            None => {
                let (po, pn) = (pick(&fp.old_name), pick(&fp.new_name));
                if root.join(&po).exists() || !root.join(&pn).exists() { po } else { pn }
            }
        };
        if name.is_empty() {
            return Err(format!("patch: cannot work out the file name from '{}' (try -p1)", fp.new_name));
        }
        if fp.hunks.is_empty() {
            eprintln!("patch: {}: no hunks, skipped", name);
            status = 1;
            continue;
        }
        let path = match &o.file {
            Some(f) => root.join(f),
            None => match patch_path(root, &name) {
                Ok(p) => p,
                Err(why) => {
                    eprintln!("patch: {}: refused ({})", name, why);
                    status = 1;
                    continue;
                }
            },
        };
        if creating && fs::symlink_metadata(&path).is_ok() {
            eprintln!("patch: {}: already exists, not created over", name);
            status = 1;
            continue;
        }
        let original = if creating { String::new() } else { fs::read_to_string(&path).map_err(|e| format!("{}: {}", name, emsg(&e)))? };
        let mut lines: Vec<String> = original.lines().map(String::from).collect();
        if !o.quiet {
            println!("{} file {}{}", if o.dry { "checking" } else { "patching" }, o.out.as_deref().unwrap_or(&name), o.out.as_ref().map(|_| format!(" (read from {})", name)).unwrap_or_default());
        }
        let mut notes = Vec::new();
        let before_lines = lines.clone();
        let failed = apply_noisy(&mut lines, &fp.hunks, o.reverse, o.quiet, &mut notes);
        if !failed.is_empty() {
            // Already applied (or reversed)?
            let mut probe = before_lines.clone();
            let flipped = apply_noisy(&mut probe, &fp.hunks, !o.reverse, true, &mut Vec::new());
            if flipped.is_empty() {
                if o.skip_applied {
                    println!("Reversed (or previously applied) patch detected!  Skipping patch.");
                } else {
                    println!("Reversed (or previously applied) patch detected!  {} -R? [n] ", if o.reverse { "Ignore" } else { "Assume" });
                    println!("Apply anyway? [n] ");
                    println!("Skipping patch.");
                }
                println!("{} out of {} hunk{} ignored -- saving rejects to file {}.rej", fp.hunks.len(), fp.hunks.len(), if fp.hunks.len() == 1 { "" } else { "s" }, name);
                status = 1;
                continue;
            }
        }
        if !o.quiet {
            for n in &notes {
                println!("{}", n);
            }
        }
        if !failed.is_empty() {
            status = 1;
            let mut rej = String::new();
            for h in &failed {
                println!("Hunk #{} FAILED at {}.", h, fp.hunks[h - 1].old_start);
                rej.push_str(&format!("***************\n*** {},{} ****\n", fp.hunks[h - 1].old_start, fp.hunks[h - 1].old.len()));
                for l in &fp.hunks[h - 1].old {
                    rej.push_str(&format!("- {}\n", l));
                }
                for l in &fp.hunks[h - 1].new {
                    rej.push_str(&format!("+ {}\n", l));
                }
            }
            println!("{} out of {} hunk{} FAILED -- saving rejects to file {}.rej", failed.len(), fp.hunks.len(), if fp.hunks.len() == 1 { "" } else { "s" }, name);
            if !o.dry {
                let _ = fs::write(format!("{}.rej", path.display()), rej);
            }
            continue;
        }
        if deleting && !lines.is_empty() {
            eprintln!("patch: {}: not deleted, it holds more than the patch removes", name);
            status = 1;
        }
        if o.dry {
            continue;
        }
        if deleting && lines.is_empty() {
            fs::remove_file(&path).map_err(|e| format!("patch: {}: {}", name, e))?;
            continue;
        }
        let mut out = lines.join("\n");
        if !lines.is_empty() && (original.ends_with('\n') || original.is_empty()) {
            out.push('\n');
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| format!("patch: {}: {}", dir.display(), e))?;
        }
        if o.backup && !creating && o.out.is_none() {
            let mut n = 1;
            let backup = if o.numbered {
                while path.with_file_name(format!("{}.~{}~", path.file_name().unwrap().to_string_lossy(), n)).exists() {
                    n += 1;
                }
                path.with_file_name(format!("{}.~{}~", path.file_name().unwrap().to_string_lossy(), n))
            } else {
                path.with_file_name(format!("{}.orig", path.file_name().unwrap().to_string_lossy()))
            };
            let _ = fs::copy(&path, &backup);
        }
        let path = match &o.out {
            Some(f) => PathBuf::from(f),
            None => path,
        };
        let written = if creating && o.out.is_none() {
            fs::OpenOptions::new().write(true).create_new(true).open(&path).and_then(|mut f| f.write_all(out.as_bytes()))
        } else {
            fs::write(&path, out)
        };
        written.map_err(|e| format!("patch: {}: {}", name, e))?;
    }
    Ok(status)
}

fn patch(args: &[String]) -> Res {
    // Long options are turned into the short ones before the letters are read.
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let mut rest: Vec<String> = Vec::new();
    let mut dry = false;
    let mut numbered = false;
    for (i, a) in args.iter().enumerate() {
        if i >= end {
            rest.push(a.clone());
            continue;
        }
        let m = match a.as_str() {
            "--dry-run" => {
                dry = true;
                continue;
            }
            "--reverse" => "-R".to_string(),
            "--quiet" | "--silent" => "-s".into(),
            "--forward" => "-N".into(),
            "--unified" | "--force" | "--batch" | "--ignore-whitespace" | "--remove-empty-files" | "--no-backup-if-mismatch" | "--posix" => continue,
            "--backup" => "-b".into(),
            "--version-control=numbered" | "--version-control=t" => {
                numbered = true;
                continue;
            }
            s if s.starts_with("--strip=") => format!("-p{}", &s[8..]),
            s if s.starts_with("--input=") => format!("-i{}", &s[8..]),
            s if s.starts_with("--output=") => format!("-o{}", &s[9..]),
            s if s.starts_with("--directory=") => format!("-d{}", &s[12..]),
            s if s.starts_with("--fuzz=") => format!("-F{}", &s[7..]),
            s if s.starts_with("--version-control=") => continue,
            "--strip" | "--input" | "--output" | "--directory" | "--fuzz" => format!("-{}", &a[2..3].replace('s', "p")),
            _ => a.clone(),
        };
        rest.push(m);
    }
    let o = Opts::parse(&rest, "RuNsbfElt", "ipoVdFrB").map_err(|e| e.to_string())?;
    if o.value('V').map(|v| v == "numbered" || v == "t").unwrap_or(false) {
        numbered = true;
    }
    let opts = PatchOpts {
        strip: o.value('p').and_then(|v| v.parse().ok()).unwrap_or(0),
        reverse: o.has('R'),
        dry,
        file: o.args.first().cloned(),
        quiet: o.has('s'),
        backup: o.has('b') || numbered,
        numbered,
        skip_applied: o.has('N'),
        out: o.value('o').map(String::from),
    };
    let mut text = String::new();
    let patch_file = o.value('i').map(String::from).or_else(|| o.args.get(1).cloned()).unwrap_or_else(|| "-".to_string());
    input(&patch_file)
        .and_then(|mut r| r.read_to_string(&mut text))
        .map_err(|e| format!("{}: {}", patch_file, emsg(&e)))?;
    let root = o.value('d').map(PathBuf::from).unwrap_or_default();
    patch_files(&root, &parse_patch(&text)?, &opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc() {
        assert_eq!(posix_crc(b"abc"), 1219131554);
        assert_eq!(posix_crc(b""), 4294967295);
    }

    #[test]
    fn diff_and_patch_roundtrip() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
        let new = "a\nb\nC\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\n";
        let d = unified("x", "y", old, new, 3);
        assert!(d.contains("-c\n+C\n"), "{}", d);
        assert!(d.contains("+m\n"));
        assert_eq!(unified("x", "y", old, old, 3), "");
        let files = parse_patch(&d).unwrap();
        let mut lines: Vec<String> = old.lines().map(String::from).collect();
        assert!(apply(&mut lines, &files[0].hunks, false).is_empty());
        assert_eq!(lines.join("\n") + "\n", new);
        // And back again.
        assert!(apply(&mut lines, &files[0].hunks, true).is_empty());
        assert_eq!(lines.join("\n") + "\n", old);
    }

    #[test]
    fn patch_finds_moved_hunks() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n";
        let new = "1\n2\n3\nX\n5\n6\n7\n8\n";
        let d = unified("a", "b", old, new, 1);
        let shifted: Vec<String> = ["new0", "new1", "new2"].iter().map(|s| s.to_string()).chain(old.lines().map(String::from)).collect();
        let mut lines = shifted;
        let files = parse_patch(&d).unwrap();
        assert!(apply(&mut lines, &files[0].hunks, false).is_empty());
        assert!(lines.contains(&"X".to_string()) && !lines.contains(&"4".to_string()));
        let mut other: Vec<String> = vec!["completely".into(), "different".into()];
        assert_eq!(apply(&mut other, &files[0].hunks, false), vec![1]);
    }

    #[test]
    fn insertion_into_empty_range() {
        let d = unified("a", "b", "", "one\n", 3);
        assert!(d.contains("@@ -0,0 +1 @@"), "{}", d);
    }

    #[test]
    fn gzip_roundtrip_in_memory() {
        let mut enc = GzEncoder::new(Vec::new(), Compression::new(6));
        enc.write_all(b"hello hello hello").unwrap();
        let z = enc.finish().unwrap();
        let mut back = String::new();
        MultiGzDecoder::new(&z[..]).read_to_string(&mut back).unwrap();
        assert_eq!(back, "hello hello hello");
    }

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("sh-archive-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    fn patched(root: &Path, text: &str, strip: usize, reverse: bool) -> i32 {
        let o = PatchOpts { strip, reverse, dry: false, file: None, quiet: false, backup: false, numbered: false, skip_applied: false, out: None };
        patch_files(root, &parse_patch(text).unwrap(), &o).unwrap()
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn patch_keeps_names_inside_the_folder() {
        let base = scratch("patch-escape");
        let (root, outside) = (base.join("root"), base.join("outside"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let victim = outside.join("victim");
        fs::write(&victim, "keep\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("dir")).unwrap();
        std::os::unix::fs::symlink(&victim, root.join("file")).unwrap();
        std::os::unix::fs::symlink(outside.join("nothing"), root.join("dangling")).unwrap();
        let absolute = victim.to_string_lossy().into_owned();
        for name in [absolute.as_str(), "../outside/victim", "x/../../outside/victim", "dir/victim", "./dir/victim", "file"] {
            let change = format!("--- {0}\n+++ {0}\n@@ -1 +1 @@\n-keep\n+owned\n", name);
            assert_eq!(patched(&root, &change, 0, false), 1, "{}", name);
            let delete = format!("--- {}\n+++ /dev/null\n@@ -1 +0,0 @@\n-keep\n", name);
            assert_eq!(patched(&root, &delete, 0, false), 1, "{}", name);
            assert_eq!(read(&victim), "keep\n", "{}", name);
        }
        for name in ["dir/new", "dangling", "../outside/new", "a//outside/new"] {
            let create = format!("--- /dev/null\n+++ {}\n@@ -0,0 +1 @@\n+owned\n", name);
            assert_eq!(patched(&root, &create, usize::from(name.starts_with("a//")), false), 1, "{}", name);
        }
        assert!(!outside.join("new").exists() && !outside.join("nothing").exists());
        // A FILE argument is the user's own choice and is not checked.
        let o = PatchOpts { strip: 0, reverse: false, dry: false, file: Some(absolute), quiet: false, backup: false, numbered: false, skip_applied: false, out: None };
        let files = parse_patch("--- ../x\n+++ ../x\n@@ -1 +1 @@\n-keep\n+chosen\n").unwrap();
        assert_eq!(patch_files(&root, &files, &o).unwrap(), 0);
        assert_eq!(read(&victim), "chosen\n");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn patch_creates_and_deletes_with_care() {
        let root = scratch("patch-files");
        let f = root.join("sub/new.txt");
        let create = "--- /dev/null\n+++ b/sub/new.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n";
        let delete = "--- a/sub/new.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n";
        let change = "--- a/sub/new.txt\n+++ b/sub/new.txt\n@@ -2 +2 @@\n-two\n+2\n";
        assert_eq!(patched(&root, create, 1, false), 0);
        assert_eq!(read(&f), "one\ntwo\n");
        assert_eq!(patched(&root, change, 1, false), 0);
        assert_eq!(read(&f), "one\n2\n");
        assert_eq!(patched(&root, change, 1, true), 0);
        // Creating over a file that is there is refused.
        assert_eq!(patched(&root, create, 1, false), 1);
        assert_eq!(read(&f), "one\ntwo\n");
        // Without hunks nothing is removed or made.
        assert_eq!(patched(&root, "--- a/sub/new.txt\n+++ /dev/null\n", 1, false), 1);
        assert_eq!(patched(&root, "--- /dev/null\n+++ b/empty\n", 1, false), 1);
        assert!(f.exists() && !root.join("empty").exists());
        // A deletion that would leave lines behind keeps the file.
        fs::write(&f, "one\ntwo\nthree\n").unwrap();
        assert_eq!(patched(&root, delete, 1, false), 1);
        assert_eq!(read(&f), "three\n");
        fs::write(&f, "one\ntwo\n").unwrap();
        assert_eq!(patched(&root, delete, 1, false), 0);
        assert!(!f.exists());
        // Reversed, a deletion creates and a creation deletes.
        assert_eq!(patched(&root, delete, 1, true), 0);
        assert_eq!(read(&f), "one\ntwo\n");
        assert_eq!(patched(&root, create, 1, true), 0);
        assert!(!f.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn gzip_does_not_write_through_links_and_keeps_the_mode() {
        let base = scratch("gzip-link");
        let path = |n: &str| base.join(n).to_string_lossy().into_owned();
        let run = |flags: &[&str], name: &str, unzip: bool| {
            let mut a: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
            a.push(path(name));
            gzip(&a, unzip, false).unwrap()
        };
        let (data, packed, victim) = (base.join("data"), base.join("data.gz"), base.join("victim"));
        fs::write(&data, "secret\n").unwrap();
        fs::set_permissions(&data, fs::Permissions::from_mode(0o640)).unwrap();
        // A link to nowhere at the output name.
        std::os::unix::fs::symlink(&victim, &packed).unwrap();
        assert_eq!(run(&["-k"], "data", false), 1);
        assert!(!victim.exists() && data.exists());
        // With -f the link is replaced, not followed.
        assert_eq!(run(&["-kf"], "data", false), 0);
        assert!(!victim.exists());
        assert!(fs::symlink_metadata(&packed).unwrap().is_file());
        assert_eq!(mode(&packed), 0o640);
        // The same going back, with a link to a file that is there.
        fs::remove_file(&data).unwrap();
        fs::write(&victim, "keep\n").unwrap();
        std::os::unix::fs::symlink(&victim, &data).unwrap();
        assert_eq!(run(&[], "data.gz", true), 1);
        assert_eq!(run(&["-f"], "data.gz", true), 0);
        assert_eq!(read(&victim), "keep\n");
        assert_eq!(read(&data), "secret\n");
        assert_eq!(mode(&data), 0o640);
        assert!(!packed.exists());
        let _ = fs::remove_dir_all(&base);
    }

    fn run_tar(a: &[&str]) -> Res {
        tar(&a.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    fn special(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn tar_extracts_without_setuid_unless_asked() {
        let base = scratch("tar-suid");
        let file = base.join("a.tar");
        let mut b = ::tar::Builder::new(fs::File::create(&file).unwrap());
        for (name, mode) in [("suid", 0o4755), ("sgid", 0o2750)] {
            let mut h = ::tar::Header::new_gnu();
            h.set_size(1);
            h.set_mode(mode);
            // Somebody else: only wanted with --same-owner.
            h.set_uid(12345);
            h.set_gid(12345);
            b.append_data(&mut h, name, &b"x"[..]).unwrap();
        }
        b.into_inner().unwrap();
        let (file, plain, kept) = (file.to_str().unwrap(), base.join("plain"), base.join("kept"));
        assert_eq!(run_tar(&["-xf", file, "-C", plain.to_str().unwrap()]).unwrap(), 0);
        assert_eq!((special(&plain.join("suid")), special(&plain.join("sgid"))), (0o755, 0o750));
        assert_eq!(fs::metadata(plain.join("suid")).unwrap().uid(), fs::metadata(&base).unwrap().uid());
        assert_eq!(run_tar(&["-xpf", file, "-C", kept.to_str().unwrap()]).unwrap(), 0);
        assert_eq!((special(&kept.join("suid")), special(&kept.join("sgid"))), (0o4755, 0o2750));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn tar_reports_a_refused_entry() {
        let base = scratch("tar-refused");
        let file = base.join("a.tar");
        let mut b = ::tar::Builder::new(fs::File::create(&file).unwrap());
        let mut h = ::tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..7].copy_from_slice(b"../evil");
        h.set_size(1);
        h.set_mode(0o644);
        h.set_cksum();
        b.append(&h, &b"x"[..]).unwrap();
        b.into_inner().unwrap();
        let out = base.join("out");
        assert_eq!(run_tar(&["-xf", file.to_str().unwrap(), "-C", out.to_str().unwrap()]).unwrap(), 2);
        assert!(!base.join("evil").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn tar_extracts_hard_links_inside_the_destination() {
        let base = scratch("tar-hard");
        let file = base.join("h.tar");
        let mut b = ::tar::Builder::new(fs::File::create(&file).unwrap());
        let mut h = ::tar::Header::new_gnu();
        h.set_size(1);
        h.set_mode(0o644);
        h.set_entry_type(::tar::EntryType::Regular);
        b.append_data(&mut h, "d/one", &b"x"[..]).unwrap();
        h.set_size(0);
        h.set_entry_type(::tar::EntryType::Link);
        b.append_link(&mut h, "d/two", "d/one").unwrap();
        b.into_inner().unwrap();
        for (strip, two) in [("0", "d/two"), ("1", "two")] {
            let out = base.join(format!("out{}", strip));
            let strip = format!("--strip-components={}", strip);
            assert_eq!(run_tar(&["-xf", file.to_str().unwrap(), "-C", out.to_str().unwrap(), &strip]).unwrap(), 0);
            assert_eq!(fs::read(out.join(two)).unwrap(), b"x");
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn tar_does_not_write_through_a_link_that_leads_outside() {
        let base = scratch("tar-escape");
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let file = base.join("e.tar");
        let mut b = ::tar::Builder::new(fs::File::create(&file).unwrap());
        let mut h = ::tar::Header::new_gnu();
        h.set_mode(0o644);
        h.set_size(0);
        h.set_entry_type(::tar::EntryType::Symlink);
        b.append_link(&mut h, "way", &outside).unwrap();
        h.set_size(1);
        h.set_entry_type(::tar::EntryType::Regular);
        b.append_data(&mut h, "way/planted", &b"x"[..]).unwrap();
        b.append_data(&mut h, "way/deeper/planted", &b"x"[..]).unwrap();
        b.into_inner().unwrap();
        let out = base.join("out");
        assert_eq!(run_tar(&["-xf", file.to_str().unwrap(), "-C", out.to_str().unwrap()]).unwrap(), 2);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn tar_does_not_pack_itself() {
        let base = scratch("tar-self");
        fs::write(base.join("data"), "x").unwrap();
        let file = base.join("self.tar");
        // Through another name too: it is the file that counts.
        fs::write(&file, "").unwrap();
        fs::hard_link(&file, base.join("alias")).unwrap();
        assert_eq!(run_tar(&["-cf", file.to_str().unwrap(), base.to_str().unwrap()]).unwrap(), 0);
        let mut a = ::tar::Archive::new(fs::File::open(&file).unwrap());
        let names: Vec<String> = a.entries().unwrap().map(|e| e.unwrap().path().unwrap().file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert!(names.contains(&"data".to_string()), "{:?}", names);
        assert!(!names.contains(&"self.tar".to_string()) && !names.contains(&"alias".to_string()), "{:?}", names);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn patch_dry_run_changes_nothing() {
        let base = scratch("patch-dry");
        let (file, change) = (base.join("f"), base.join("c.diff"));
        fs::write(&file, "a\n").unwrap();
        fs::write(&change, "--- f\n+++ f\n@@ -1 +1 @@\n-a\n+b\n").unwrap();
        let args: Vec<String> = ["--dry-run", "-i", change.to_str().unwrap(), file.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
        assert_eq!(patch(&args).unwrap(), 0);
        assert_eq!(read(&file), "a\n");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn tar_options() {
        let a = |s: &[&str]| parse_tar(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        let t = a(&["czf", "x.tgz", "dir"]).unwrap();
        assert!(t.create && t.codec == Some(Codec::Gzip) && t.file.as_deref() == Some("x.tgz") && t.paths == vec![(None, "dir".to_string())]);
        let t = a(&["-xf", "x.tar", "-C", "/tmp"]).unwrap();
        assert!(t.extract && t.dir.as_deref() == Some("/tmp"));
        assert!(a(&["-cx", "f"]).is_err());
        assert_eq!(a(&["cJf", "x.txz", "d"]).unwrap().codec, Some(Codec::Xz));
        assert_eq!(a(&["-cjf", "x.tbz2", "d"]).unwrap().codec, Some(Codec::Bzip2));
        assert_eq!(a(&["-c", "--zstd", "-f", "x", "d"]).unwrap().codec, Some(Codec::Zstd));
        assert_eq!(a(&["-caf", "x.tar.xz", "d"]).unwrap().codec, None);
    }
}
