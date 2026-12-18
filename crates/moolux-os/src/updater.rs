//! Updates from a configured source: a web address or a USB stick that serves a signed
//! manifest and the bundle it names. Everything is checked against the Ed25519 key that was
//! built into this image (`/usr/lib/moolux/update.pub`); an unsigned or older build is
//! refused, the new version goes into the other slot and is tried once (see `slots`).
//!
//! A source holds three files:
//!   manifest       text, see `Manifest`
//!   manifest.sig   the 64 byte Ed25519 signature of `manifest`
//!   BUNDLE         the file the manifest names (a bundle: kernel, initrd, signed checksums)
//! `scripts/make-release.sh` makes them. Progress and the result are left for Settings in
//! `/run/moolux/update.progress` and `/var/log/update.last`.

use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::slots::{self, Payload};

pub const RELEASE: &str = "/usr/lib/moolux/release";
pub const CONF: &str = "/etc/update.conf";
pub const AUTO_CONF: &str = "/etc/update.auto";
pub const UPDATE_CACHE: &str = "/run/moolux.update";

pub fn auto_cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("on") => {
            fs::write(AUTO_CONF, "on\n").map_err(|e| format!("{}: {}", AUTO_CONF, e))?;
            println!("scheduled auto-updates: on");
            Ok(())
        }
        Some("off") => {
            fs::write(AUTO_CONF, "off\n").map_err(|e| format!("{}: {}", AUTO_CONF, e))?;
            println!("scheduled auto-updates: off");
            Ok(())
        }
        None | Some("status") => {
            let st = fs::read_to_string(AUTO_CONF).unwrap_or_else(|_| "off".into());
            println!("scheduled auto-updates: {}", st.trim());
            Ok(())
        }
        _ => Err("usage: moolux update auto <on|off|status>".into()),
    }
}
const PROGRESS: &str = "/run/moolux/update.progress";
const LAST: &str = "/var/log/update.last";
const LOG: &str = "/var/log/update.log";
const MAX_MANIFEST: u64 = 16 << 10;
const MAX_SIGNATURE: u64 = 128;

/// Which build an image is: `version` is for people, `serial` (the UTC time it was built,
/// `YYYYMMDDhhmmss`) is what is compared, so that an old image is never taken for new.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub serial: u64,
}

impl Release {
    pub fn parse(text: &str) -> Option<Release> {
        let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().to_string());
        let version = value("version")?;
        let valid = !version.is_empty() && version.len() <= 32 && version.chars().all(|c| c.is_ascii_alphanumeric() || ".+-_".contains(c));
        let serial: u64 = value("serial")?.parse().ok()?;
        (valid && serial > 0).then_some(Release { version, serial })
    }

    /// What this system is running, when its image says.
    pub fn running() -> Option<Release> {
        Release::parse(&fs::read_to_string(RELEASE).ok()?)
    }

    pub fn show(&self) -> String {
        format!("{} (build {})", self.version, self.serial)
    }
}

/// May `new` replace `running`? Older never; the same build only when asked.
pub fn allowed(running: Option<&Release>, new: &Release, reinstall: bool) -> Result<(), String> {
    let Some(old) = running else { return Ok(()) };
    if new.serial < old.serial {
        return Err(format!(
            "refused: {} is older than the running {}. Downgrades are not accepted (moolux rollback returns to the previous slot)",
            new.show(),
            old.show()
        ));
    }
    if new.serial == old.serial && !reinstall {
        return Err(format!("already running {}", old.show()));
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct Manifest {
    pub release: Release,
    pub bundle: String,
    pub size: u64,
    pub sha256: String,
    /// A smaller bundle with only the userspace layer, for systems whose kernel and base
    /// layer are the ones it was made against. Older systems do not read this.
    pub delta: Option<Item>,
}

/// A file of an update source: its name, size and SHA-256 (from the signed manifest).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl Manifest {
    /// Only text whose signature checked out is ever parsed.
    pub fn verified(text: &[u8], signature: &[u8], key: &[u8]) -> Result<Manifest, String> {
        if !slots::signed_by(key, text, signature) {
            return Err("the update source's manifest is not signed with this system's update key".into());
        }
        let text = String::from_utf8_lossy(text);
        let mut lines = text.lines();
        if lines.next() != Some("moolux-manifest 1") {
            return Err("the manifest is not in a format this system knows".into());
        }
        let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().to_string());
        let bad = || "the manifest is incomplete".to_string();
        let release = Release::parse(&text).ok_or_else(bad)?;
        let bundle = value("bundle").filter(|b| plain_name(b)).ok_or_else(bad)?;
        let size: u64 = value("size").and_then(|v| v.parse().ok()).filter(|s| *s > 0 && *s <= slots::MAX_BUNDLE).ok_or_else(bad)?;
        let sha256 = value("sha256").filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).ok_or_else(bad)?.to_ascii_lowercase();
        // Optional, and only taken whole: a half-written entry is no delta.
        let delta = (|| {
            let name = value("delta").filter(|b| plain_name(b))?;
            let size: u64 = value("delta_size")?.parse().ok().filter(|s| *s > 0 && *s <= slots::MAX_BUNDLE)?;
            let sha256 = value("delta_sha256").filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))?.to_ascii_lowercase();
            Some(Item { name, size, sha256 })
        })();
        Ok(Manifest { release, bundle, size, sha256, delta })
    }
}

/// Where the files are: a web address, or a folder on a stick.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Url(String),
    Dir(PathBuf),
}

impl Source {
    pub fn parse(text: &str) -> Result<Source, String> {
        let text = text.trim();
        if text.starts_with("https://") || text.starts_with("http://") {
            Ok(Source::Url(text.trim_end_matches('/').to_string()))
        } else if text.starts_with('/') {
            Ok(Source::Dir(PathBuf::from(text)))
        } else {
            Err("the update source is a web address (https://...), a folder, or 'usb'".into())
        }
    }

    fn open(&self, name: &str) -> Result<(Box<dyn Read>, Option<u64>), String> {
        match self {
            Source::Url(base) => {
                let url = format!("{}/{}", base, name);
                let response = moolux_fetch::request(&url, &moolux_fetch::Options::new())?;
                if response.status != 200 {
                    return Err(format!("{}: the server answered {}", url, response.status));
                }
                let length = response.content_length();
                Ok((Box::new(response), length))
            }
            Source::Dir(dir) => {
                let path = dir.join(name);
                let file = fs::File::open(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
                let length = file.metadata().ok().map(|m| m.len());
                Ok((Box::new(file), length))
            }
        }
    }

    /// The file from byte `offset` on; the number says where the reader really starts (0
    /// when the server cannot send a part).
    fn open_from(&self, name: &str, offset: u64) -> Result<(Box<dyn Read>, u64), String> {
        if offset == 0 {
            return Ok((self.open(name)?.0, 0));
        }
        match self {
            Source::Url(base) => {
                let url = format!("{}/{}", base, name);
                let mut options = moolux_fetch::Options::new();
                options.headers.push(("Range".into(), format!("bytes={}-", offset)));
                let response = moolux_fetch::request(&url, &options)?;
                let wanted = format!("bytes {}-", offset);
                match response.status {
                    206 if response.header("content-range").is_some_and(|r| r.starts_with(&wanted)) => Ok((Box::new(response), offset)),
                    200 => Ok((Box::new(response), 0)),
                    // A part that does not fit: take the whole file.
                    206 | 416 => Ok((self.open(name)?.0, 0)),
                    status => Err(format!("{}: the server answered {}", url, status)),
                }
            }
            Source::Dir(dir) => {
                let path = dir.join(name);
                let fail = |e: io::Error| format!("{}: {}", path.display(), e);
                let mut file = fs::File::open(&path).map_err(fail)?;
                io::Seek::seek(&mut file, io::SeekFrom::Start(offset)).map_err(fail)?;
                Ok((Box::new(file), offset))
            }
        }
    }

    fn small(&self, name: &str, limit: u64) -> Result<Vec<u8>, String> {
        let (reader, _) = self.open(name)?;
        let mut out = Vec::new();
        reader.take(limit + 1).read_to_end(&mut out).map_err(|e| format!("{}: {}", name, e))?;
        if out.len() as u64 > limit {
            return Err(format!("{} is too large", name));
        }
        Ok(out)
    }

    fn manifest(&self, key: &[u8]) -> Result<Manifest, String> {
        let text = self.small("manifest", MAX_MANIFEST)?;
        let signature = self.small("manifest.sig", MAX_SIGNATURE)?;
        Manifest::verified(&text, &signature, key)
    }
}

/// `usb` is the first stick with an update folder; the best (newest signed) one wins.
fn stick_sources(mounts: &Path) -> Vec<Source> {
    fs::read_to_string(mounts)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|p| p.replace("\\040", " "))
        .filter(|p| p.starts_with("/media/"))
        .map(|p| Path::new(&p).join("moolux-update"))
        .filter(|d| d.join("manifest").is_file())
        .map(Source::Dir)
        .collect()
}

fn configured(given: Option<&str>) -> Result<Vec<Source>, String> {
    let text = match given {
        Some(g) => g.to_string(),
        None => fs::read_to_string(CONF)
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("source=").map(|v| v.trim().to_string()))
            .unwrap_or_default(),
    };
    match text.as_str() {
        "" | "off" => Err("no update source is set: give a web address or 'usb' in Settings > Update (moolux update source ...)".into()),
        "usb" => {
            let found = stick_sources(Path::new("/proc/mounts"));
            if found.is_empty() {
                Err("no USB stick with a moolux-update folder is plugged in".into())
            } else {
                Ok(found)
            }
        }
        other => Ok(vec![Source::parse(other)?]),
    }
}

/// The newest valid manifest among the candidates.
fn best(sources: Vec<Source>, key: &[u8]) -> Result<(Source, Manifest), String> {
    let mut last = String::from("nothing found");
    let mut found: Option<(Source, Manifest)> = None;
    for s in sources {
        match s.manifest(key) {
            Ok(m) if found.as_ref().is_none_or(|(_, f)| m.release.serial > f.release.serial) => found = Some((s, m)),
            Ok(_) => {}
            Err(e) => last = e,
        }
    }
    found.ok_or(last)
}

pub struct Progress(PathBuf);

impl Progress {
    fn system() -> Progress {
        Progress(PROGRESS.into())
    }

    /// `phase percent text`, replaced in one step so that a reader never sees half.
    /// Also prints live terminal progress when stdout is a TTY.
    fn set(&self, phase: &str, percent: u32, text: &str) {
        if let Some(dir) = self.0.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let temp = self.0.with_extension("new");
        if fs::write(&temp, format!("{} {} {}\n", phase, percent, text)).is_ok() {
            let _ = fs::rename(&temp, &self.0);
        }
        if io::stdout().is_terminal() {
            if phase == "downloading" {
                let filled = ((percent.min(100) as usize) * 20) / 100;
                let bar = format!("{}{}", "#".repeat(filled), "-".repeat(20 - filled));
                print!("\r[update] {} [{}] {:>3}% ({})   ", phase, bar, percent.min(100), text);
                let _ = io::stdout().flush();
            } else if matches!(phase, "verifying" | "writing") {
                println!("\r[update] {}: {}                              ", phase, text);
            } else if matches!(phase, "done" | "failed") {
                println!();
            }
        }
    }
}

fn say(text: &str) {
    println!("{}", text);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(LOG) {
        let _ = io::Write::write_all(&mut f, format!("{}\n", text).as_bytes());
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{:02x}", b)).collect()
}

/// What `check` found.
#[derive(Debug, PartialEq)]
pub enum Found {
    Available(Release),
    UpToDate(Release),
    Older(Release),
}

fn compare(running: Option<&Release>, new: &Release) -> Found {
    match allowed(running, new, false) {
        Ok(()) => Found::Available(new.clone()),
        Err(_) if running.is_some_and(|r| new.serial == r.serial) => Found::UpToDate(new.clone()),
        Err(_) => Found::Older(new.clone()),
    }
}

pub fn check(args: &[String]) -> Result<(), String> {
    let cache = args.iter().any(|a| a == "--cache");
    let source_arg = args.iter().find(|a| !a.starts_with('-')).map(String::as_str);
    let key = slots::pinned_key().ok_or("this system has no update key built in, so it cannot trust an update source; install a signed file instead")?;
    let source = match configured(source_arg) {
        Ok(s) => s,
        Err(e) => {
            if cache {
                let _ = fs::remove_file(UPDATE_CACHE);
                return Ok(());
            }
            return Err(e);
        }
    };
    let (_, manifest) = match best(source, &key) {
        Ok(m) => m,
        Err(e) if cache => return Err(e),
        Err(e) => return Err(e),
    };
    let running = Release::running();
    match compare(running.as_ref(), &manifest.release) {
        Found::Available(r) => {
            let line = format!("{} ({} MiB)", r.show(), manifest.size >> 20);
            if cache {
                let tmp = format!("{}.new", UPDATE_CACHE);
                if fs::write(&tmp, format!("{}\n", line)).is_ok() {
                    let _ = fs::rename(&tmp, UPDATE_CACHE);
                }
            }
            println!("update available: {}", line);
        }
        Found::UpToDate(r) => {
            if cache {
                let _ = fs::remove_file(UPDATE_CACHE);
            }
            println!("up to date: {}", r.show());
        }
        Found::Older(r) => {
            if cache {
                let _ = fs::remove_file(UPDATE_CACHE);
            }
            println!("the source offers {}, which is older than this system: ignored", r.show());
        }
    }
    Ok(())
}

/// What has arrived of a bundle. It goes to a file on the data disk when there is one, so that
/// the next attempt, also after a restart, goes on from there, and so that a bundle of
/// 150 MiB is not also held in memory; it is held in memory when there is no such disk or it
/// is full. The checksum is counted as the pieces arrive.
struct Held {
    path: Option<PathBuf>,
    file: Option<fs::File>,
    mem: Vec<u8>,
    len: u64,
    hasher: Sha256,
}

impl Held {
    /// Named after the checksum in the signed manifest; parts of other bundles are removed.
    fn open(keep: Option<&Path>, item: &Item) -> Held {
        let mut held = Held { path: None, file: None, mem: Vec::new(), len: 0, hasher: Sha256::new() };
        let Some(dir) = keep else { return held };
        if fs::create_dir_all(dir).is_err() {
            return held;
        }
        let path = dir.join(format!("{}.part", item.sha256));
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.path() != path && entry.path().extension().is_some_and(|e| e == "part") {
                let _ = fs::remove_file(entry.path());
            }
        }
        held.path = Some(path.clone());
        // What an earlier attempt left is counted again, a piece at a time.
        if let Ok(mut old) = fs::File::open(&path) {
            let mut chunk = vec![0u8; 1 << 16];
            let (mut hasher, mut len) = (Sha256::new(), 0u64);
            while let Ok(n) = old.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                hasher.update(&chunk[..n]);
                len += n as u64;
            }
            if len <= item.size {
                (held.hasher, held.len) = (hasher, len);
                held.file = fs::OpenOptions::new().append(true).open(&path).ok();
                if held.file.is_none() {
                    held.restart();
                }
                return held;
            }
        }
        held.restart();
        held
    }

    /// Start again from nothing. A disk that is full only costs resuming.
    fn restart(&mut self) {
        self.len = 0;
        self.hasher = Sha256::new();
        self.mem.clear();
        self.file = self.path.as_ref().and_then(|p| fs::File::create(p).ok());
    }

    fn add(&mut self, chunk: &[u8]) {
        let before = self.len;
        self.hasher.update(chunk);
        self.len += chunk.len() as u64;
        let Some(file) = self.file.as_mut() else {
            self.mem.extend_from_slice(chunk);
            return;
        };
        if io::Write::write_all(file, chunk).is_err() {
            // The disk gave up: go on in memory with what the file holds.
            self.file = None;
            self.mem = self.path.as_ref().and_then(|p| fs::read(p).ok()).unwrap_or_default();
            self.mem.truncate(before as usize);
            self.mem.extend_from_slice(chunk);
            self.remove_file();
        }
    }

    /// The bundle, from the start, for reading it once.
    fn reader(&mut self) -> Result<Box<dyn Read + '_>, String> {
        if let (Some(file), Some(path)) = (self.file.as_mut(), &self.path) {
            let _ = io::Write::flush(file);
            let open = fs::File::open(path).map_err(|e| format!("{}: {}", path.display(), e))?;
            return Ok(Box::new(io::BufReader::new(open)));
        }
        Ok(Box::new(&self.mem[..]))
    }

    fn digest(&self) -> String {
        hex(&self.hasher.clone().finalize())
    }

    fn remove_file(&self) {
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }

    fn remove(&mut self) {
        self.file = None;
        self.mem = Vec::new();
        self.remove_file();
    }
}

/// How often in a row a connection may give nothing before the download is given up.
const TRIES: u32 = 5;

/// Download one file of the source into `held` (going on from what it has), and check its
/// length and checksum against the signed manifest.
fn download(source: &Source, item: &Item, held: &mut Held, progress: &Progress) -> Result<(), String> {
    let mut chunk = vec![0u8; 1 << 16];
    let mut shown = 101;
    let mut failures = 0;
    while held.len < item.size {
        let before = held.len;
        let problem = match source.open_from(&item.name, before) {
            Ok((mut reader, start)) => {
                if start != before {
                    held.restart();
                }
                loop {
                    let n = match reader.by_ref().take(item.size + 1 - held.len).read(&mut chunk) {
                        Ok(0) => break "the connection ended early".to_string(),
                        Ok(n) => n,
                        Err(e) => break e.to_string(),
                    };
                    held.add(&chunk[..n]);
                    let percent = (held.len * 100 / item.size).min(100) as u32;
                    if percent != shown {
                        shown = percent;
                        progress.set("downloading", percent, &format!("{} of {} MiB", held.len >> 20, item.size >> 20));
                    }
                    if held.len > item.size {
                        break String::new();
                    }
                }
            }
            Err(e) => e,
        };
        if held.len >= item.size {
            break;
        }
        failures = if held.len > before { 1 } else { failures + 1 };
        if failures >= TRIES {
            return Err(format!("download: {} ({} of {} bytes; run it again to go on from there)", problem, held.len, item.size));
        }
        std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 1 } else { 2000 * failures as u64 }));
    }
    if held.len != item.size {
        held.remove();
        return Err(format!("the download has {} bytes, the manifest says {}", held.len, item.size));
    }
    progress.set("verifying", 100, "checking the signature");
    if held.digest() != item.sha256 {
        held.remove();
        return Err("the download does not match the manifest's checksum; nothing was changed".into());
    }
    Ok(())
}

/// Download, check and stage. `stage` puts the checked payload where it boots from; `keep`
/// is where a part of a download may wait. `base` gives the slot this system runs: when the
/// manifest offers a userspace-only bundle it is tried first (a few MiB instead of ~150), and
/// if it does not fit this system the whole bundle is fetched as before.
fn fetch(
    source: &Source,
    manifest: &Manifest,
    key: &[u8],
    running: Option<&Release>,
    keep: Option<&Path>,
    progress: &Progress,
    base: &dyn Fn() -> Option<slots::Running>,
    stage: &mut dyn FnMut(&Payload) -> Result<String, String>,
) -> Result<String, String> {
    allowed(running, &manifest.release, false)?;
    // The kernel and initramfs are unpacked into files beside the download, not into memory.
    let spool = keep.map(|d| d.join("unpack"));
    if let Some(dir) = &spool {
        let _ = fs::remove_dir_all(dir);
    }
    let mut payload = None;
    if let (Some(delta), Some(spool)) = (&manifest.delta, &spool) {
        if let Some(slot) = base() {
            let mut held = Held::open(keep, delta);
            let tried = download(source, delta, &mut held, progress).and_then(|()| Payload::from_delta(held.reader()?, key, spool, slot.dir()));
            held.remove();
            match tried {
                Ok(p) => payload = Some(p),
                // Not fatal: the whole bundle works for every system.
                Err(e) => progress.set("downloading", 0, &format!("userspace update not used ({}); fetching the whole one", e)),
            }
        }
    }
    let payload = match payload {
        Some(p) => p,
        None => {
            let whole = Item { name: manifest.bundle.clone(), size: manifest.size, sha256: manifest.sha256.clone() };
            let mut held = Held::open(keep, &whole);
            download(source, &whole, &mut held, progress)?;
            let p = Payload::from_bundle_spooled(held.reader()?, Some(key), spool.as_deref())?;
            // The bundle is unpacked now; the download is of no more use.
            held.remove();
            p
        }
    };
    // The bundle must be the build the signed manifest promised, not another signed one.
    if payload.release.as_ref() != Some(&manifest.release) {
        return Err("the bundle is not the build the manifest names; nothing was changed".into());
    }
    progress.set("writing", 100, "writing the other slot and reading it back");
    let staged = stage(&payload);
    drop(payload);
    if let Some(dir) = &spool {
        let _ = fs::remove_dir_all(dir);
    }
    let slot = staged?;
    Ok(format!("{} is ready in slot {}; restart to try it (the old version returns by itself if it does not come up)", manifest.release.show(), slot))
}

/// A folder on the data disk; without one `/data` is memory and nothing is kept there.
fn keep_dir() -> Option<PathBuf> {
    let mounts = fs::read_to_string("/proc/mounts").ok()?;
    mounts.lines().any(|l| l.split_whitespace().nth(1) == Some("/data")).then(|| PathBuf::from("/data/.moolux-update"))
}

fn parse_apply_args(args: &[String]) -> Result<(bool, Option<&str>), String> {
    let mut reboot = false;
    let mut source = None;
    for a in args {
        if a == "--reboot" {
            reboot = true;
        } else if source.is_none() {
            source = Some(a.as_str());
        } else {
            return Err("usage: moolux update apply [--reboot] [SOURCE]".into());
        }
    }
    Ok((reboot, source))
}

/// `moolux update apply [--reboot] [SOURCE]`: for Settings and for scripts.
pub fn apply(args: &[String]) -> Result<(), String> {
    let (reboot, source_arg) = parse_apply_args(args)?;
    let progress = Progress::system();
    let result = (|| {
        let key = slots::pinned_key().ok_or("this system has no update key built in, so it cannot trust an update source; install a signed file instead")?;
        progress.set("checking", 0, "reading the update source");
        slots::can_stage()?;
        let (source, manifest) = best(configured(source_arg)?, &key)?;
        fetch(&source, &manifest, &key, Release::running().as_ref(), keep_dir().as_deref(), &progress, &slots::running_slot, &mut |p| slots::stage(p).map(String::from))
    })();
    match &result {
        Ok(text) => {
            progress.set("done", 100, text);
            let _ = fs::write(LAST, format!("ok {}\n", text));
            say(&format!("[update] {}", text));
            if reboot {
                slots::reboot_soon()?;
            }
        }
        Err(e) => {
            progress.set("failed", 0, e);
            let _ = fs::write(LAST, format!("failed {}\n", e));
            say(&format!("[update] failed: {}", e));
        }
    }
    result.map(drop)
}

/// `moolux update source URL|usb|off`
pub fn source(args: &[String]) -> Result<(), String> {
    let [value] = args else {
        let text = fs::read_to_string(CONF).unwrap_or_default();
        println!("{}", text.lines().find(|l| l.starts_with("source=")).unwrap_or("source=off"));
        return Ok(());
    };
    if value != "off" && value != "usb" {
        Source::parse(value)?;
    }
    if value.contains('\n') {
        return Err("bad source".into());
    }
    fs::write(CONF, format!("source={}\n", value)).map_err(|e| format!("{}: {}", CONF, e))?;
    println!("moolux: update source is {}", value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn release(serial: u64) -> Release {
        Release { version: "1.0.0".into(), serial }
    }

    #[test]
    fn older_is_refused_newer_is_taken() {
        let run = release(20260101000000);
        assert!(allowed(Some(&run), &release(20260102000000), false).is_ok());
        assert!(allowed(Some(&run), &release(20251231235959), false).unwrap_err().contains("older"));
        assert!(allowed(Some(&run), &release(20251231235959), true).is_err());
        assert!(allowed(Some(&run), &run, false).unwrap_err().contains("already"));
        assert!(allowed(Some(&run), &run, true).is_ok());
        assert!(allowed(None, &run, false).is_ok());
        assert_eq!(compare(Some(&run), &run), Found::UpToDate(run.clone()));
        assert_eq!(Release::parse(&run.show()), None);
        assert_eq!(Release::parse("version=0.9.1\nserial=20261212010203\n").unwrap().serial, 20261212010203);
        for bad in ["serial=1", "version=x y\nserial=1", "version=1\nserial=abc", "version=1\nserial=0"] {
            assert!(Release::parse(bad).is_none(), "{}", bad);
        }
    }

    struct Fixture {
        dir: PathBuf,
        key: SigningKey,
        public: Vec<u8>,
    }

    fn bundle(key: &SigningKey, release: &Release) -> Vec<u8> {
        let rel = format!("version={}\nserial={}\n", release.version, release.serial);
        let files = [("vmlinuz", "K".to_string()), ("initrd", "I".to_string()), ("release", rel)];
        let sums: String = files.iter().map(|(n, b)| format!("{}  {}\n", hex(&Sha256::digest(b.as_bytes())), n)).collect();
        let mut builder = tar::Builder::new(Vec::new());
        let signature = key.sign(sums.as_bytes()).to_bytes();
        let all: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, b)| (*n, b.clone().into_bytes())).chain([("SHA256SUMS", sums.into_bytes()), ("SHA256SUMS.sig", signature.to_vec())]).collect();
        for (name, body) in all {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            builder.append_data(&mut h, name, &body[..]).unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// A source folder with a signed manifest for `release`.
    fn fixture(name: &str, release: &Release) -> Fixture {
        let dir = std::env::temp_dir().join(format!("updater-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = key.verifying_key().to_bytes().to_vec();
        let bytes = bundle(&key, release);
        fs::write(dir.join("moolux-test.bundle"), &bytes).unwrap();
        let manifest = format!(
            "moolux-manifest 1\nversion={}\nserial={}\nbundle=moolux-test.bundle\nsize={}\nsha256={}\n",
            release.version,
            release.serial,
            bytes.len(),
            hex(&Sha256::digest(&bytes))
        );
        fs::write(dir.join("manifest"), &manifest).unwrap();
        fs::write(dir.join("manifest.sig"), key.sign(manifest.as_bytes()).to_bytes()).unwrap();
        Fixture { dir, key, public }
    }

    fn run(f: &Fixture, running: Option<&Release>) -> (Result<String, String>, usize) {
        let source = Source::Dir(f.dir.clone());
        let manifest = match source.manifest(&f.public) {
            Ok(m) => m,
            Err(e) => return (Err(e), 0),
        };
        let progress = Progress(f.dir.join("progress"));
        let mut staged = 0;
        let r = fetch(&source, &manifest, &f.public, running, Some(&f.dir.join("keep")), &progress, &|| None, &mut |_| {
            staged += 1;
            Ok("b".into())
        });
        (r, staged)
    }

    /// A web server for one folder that stops after `most` bytes of an answer, and sends
    /// parts when asked to (and when `ranges`).
    fn flaky_server(dir: PathBuf, most: usize, ranges: bool) -> (String, std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut lines = io::BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                let name = lines.next().and_then(|l| l.split(' ').nth(1).map(str::to_string)).unwrap_or_default();
                let mut from = 0;
                for line in lines.by_ref().take_while(|l| !l.is_empty()) {
                    if let Some(range) = line.strip_prefix("Range: bytes=") {
                        from = range.trim_end_matches('-').parse().unwrap();
                    }
                }
                log.lock().unwrap().push(from);
                let body = fs::read(dir.join(name.trim_start_matches('/'))).unwrap();
                let from = if ranges { from } else { 0 };
                let head = if from > 0 {
                    format!("HTTP/1.1 206 Partial\r\nContent-Range: bytes {}-{}/{}\r\n", from, body.len() - 1, body.len())
                } else {
                    "HTTP/1.1 200 OK\r\n".to_string()
                };
                let mut stream = stream;
                let _ = write!(stream, "{}Content-Length: {}\r\nConnection: close\r\n\r\n", head, body.len() - from);
                let _ = stream.write_all(&body[from..body.len().min(from + most)]);
            }
        });
        (address, asked)
    }

    #[test]
    fn a_download_is_kept_on_disk_and_counted_as_it_comes() {
        let dir = std::env::temp_dir().join(format!("held-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let manifest = Item { size: data.len() as u64, sha256: hex(&Sha256::digest(&data)), name: "b".into() };
        let mut held = Held::open(Some(&dir), &manifest);
        held.add(&data[..100_000]);
        // On disk, not in memory.
        assert!(held.mem.is_empty() && held.file.is_some());
        assert_eq!(fs::metadata(dir.join(format!("{}.part", manifest.sha256))).unwrap().len(), 100_000);
        // A new attempt (also after a restart) counts what the file holds and goes on.
        drop(held);
        let mut held = Held::open(Some(&dir), &manifest);
        assert_eq!(held.len, 100_000);
        held.add(&data[100_000..]);
        assert_eq!(held.digest(), manifest.sha256);
        let mut all = Vec::new();
        held.reader().unwrap().read_to_end(&mut all).unwrap();
        assert_eq!(all, data);
        held.remove();
        assert!(!dir.join(format!("{}.part", manifest.sha256)).exists());
        // With no place to keep it, it is held in memory, and the result is the same.
        let mut held = Held::open(None, &manifest);
        held.add(&data);
        assert_eq!(held.digest(), manifest.sha256);
        assert_eq!(held.mem, data);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_download_goes_on_where_it_stopped() {
        let new = release(20260202000000);
        let f = fixture("flaky", &new);
        let size = fs::metadata(f.dir.join("moolux-test.bundle")).unwrap().len() as usize;
        let manifest = Source::Dir(f.dir.clone()).manifest(&f.public).unwrap();
        let progress = Progress(f.dir.join("progress"));
        let keep = f.dir.join("keep");
        let (address, asked) = flaky_server(f.dir.clone(), size / 3 + 1, true);
        let r = fetch(&Source::Url(address), &manifest, &f.public, None, Some(&keep), &progress, &|| None, &mut |_| Ok("b".into()));
        assert!(r.is_ok(), "{:?}", r);
        assert_eq!(*asked.lock().unwrap(), [0, size / 3 + 1, 2 * (size / 3 + 1)]);
        assert_eq!(fs::read_dir(&keep).unwrap().count(), 0, "the part is removed when done");
        // A part from before, also one of another bundle: only what is missing is asked for.
        let bytes = fs::read(f.dir.join("moolux-test.bundle")).unwrap();
        fs::write(keep.join(format!("{}.part", manifest.sha256)), &bytes[..1000]).unwrap();
        fs::write(keep.join("0000.part"), "old").unwrap();
        let (address, asked) = flaky_server(f.dir.clone(), size, true);
        assert!(fetch(&Source::Url(address), &manifest, &f.public, None, Some(&keep), &progress, &|| None, &mut |_| Ok("b".into())).is_ok());
        assert_eq!(*asked.lock().unwrap(), [1000]);
        assert_eq!(fs::read_dir(&keep).unwrap().count(), 0);
        // A server that sends no parts: from the start again. A wrong part: thrown away.
        fs::write(keep.join(format!("{}.part", manifest.sha256)), &bytes[..1000]).unwrap();
        let (address, _) = flaky_server(f.dir.clone(), size, false);
        assert!(fetch(&Source::Url(address), &manifest, &f.public, None, Some(&keep), &progress, &|| None, &mut |_| Ok("b".into())).is_ok());
        fs::write(keep.join(format!("{}.part", manifest.sha256)), vec![0u8; 1000]).unwrap();
        let (address, _) = flaky_server(f.dir.clone(), size, true);
        let r = fetch(&Source::Url(address), &manifest, &f.public, None, Some(&keep), &progress, &|| None, &mut |_| Ok("b".into()));
        assert!(r.unwrap_err().contains("checksum"));
        assert_eq!(fs::read_dir(&keep).unwrap().count(), 0);
        // Nothing comes at all: given up, and said so.
        let (address, asked) = flaky_server(f.dir.clone(), 0, true);
        let r = fetch(&Source::Url(address), &manifest, &f.public, None, Some(&keep), &progress, &|| None, &mut |_| Ok("b".into()));
        assert!(r.unwrap_err().contains("run it again"));
        assert_eq!(asked.lock().unwrap().len(), TRIES as usize);
        let _ = fs::remove_dir_all(&f.dir);
    }

    /// A userspace-only bundle made against `kernel` and `base`, signed with the fixture's key.
    fn delta_bundle(key: &SigningKey, release: &Release, kernel: &[u8], base: &[u8], user: &[u8]) -> Vec<u8> {
        let note = format!(
            "version={}\nserial={}\nkernel={}\nbase={}\nbase_size={}\n",
            release.version,
            release.serial,
            hex(&Sha256::digest(kernel)),
            hex(&Sha256::digest(base)),
            base.len()
        );
        let sums = format!("{}  userspace\n{}  release\n", hex(&Sha256::digest(user)), hex(&Sha256::digest(note.as_bytes())));
        let signature = key.sign(sums.as_bytes()).to_bytes();
        let mut builder = tar::Builder::new(Vec::new());
        for (name, body) in [("userspace", user.to_vec()), ("release", note.into_bytes()), ("SHA256SUMS", sums.into_bytes()), ("SHA256SUMS.sig", signature.to_vec())] {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            builder.append_data(&mut h, name, &body[..]).unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// A source with a delta beside the whole bundle, and a slot of the running system.
    fn delta_fixture(name: &str, new: &Release, base_in_slot: &[u8]) -> (Fixture, PathBuf) {
        let f = fixture(name, new);
        let (kernel, base) = (b"KERNEL".to_vec(), b"BASE-LAYER".to_vec());
        let delta = delta_bundle(&f.key, new, &kernel, &base, b"-NEW-USERSPACE");
        fs::write(f.dir.join("moolux-test.delta.bundle"), &delta).unwrap();
        let text = fs::read_to_string(f.dir.join("manifest")).unwrap()
            + &format!("delta=moolux-test.delta.bundle\ndelta_size={}\ndelta_sha256={}\n", delta.len(), hex(&Sha256::digest(&delta)));
        fs::write(f.dir.join("manifest"), &text).unwrap();
        fs::write(f.dir.join("manifest.sig"), f.key.sign(text.as_bytes()).to_bytes()).unwrap();
        let slot = f.dir.join("running");
        fs::create_dir_all(&slot).unwrap();
        fs::write(slot.join("vmlinuz"), &kernel).unwrap();
        fs::write(slot.join("initrd"), [b"OLD-USERSPACE-".as_slice(), base_in_slot].concat()).unwrap();
        (f, slot)
    }

    fn run_with_base(f: &Fixture, slot: &Path) -> Result<String, String> {
        let source = Source::Dir(f.dir.clone());
        let manifest = source.manifest(&f.public)?;
        assert!(manifest.delta.is_some());
        let progress = Progress(f.dir.join("progress"));
        let slot = slot.to_path_buf();
        fetch(&source, &manifest, &f.public, Some(&release(1)), Some(&f.dir.join("keep")), &progress, &|| Some(slots::Running::at(slot.clone())), &mut |_| Ok("b".into()))
    }

    #[test]
    fn a_userspace_update_replaces_the_whole_download_when_the_base_fits() {
        let new = release(20260303000000);
        let (f, slot) = delta_fixture("delta-ok", &new, b"BASE-LAYER");
        // Without the whole bundle on the source, only the delta can have worked.
        fs::remove_file(f.dir.join("moolux-test.bundle")).unwrap();
        assert!(run_with_base(&f, &slot).unwrap().contains("slot b"));
        assert!(!f.dir.join("keep/unpack").exists(), "nothing is left in the spool");
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn another_base_or_kernel_falls_back_to_the_whole_bundle() {
        let new = release(20260303000001);
        let (f, slot) = delta_fixture("delta-other-base", &new, b"OTHER-BASE");
        // The whole bundle is there: the update still works, by the longer way.
        assert!(run_with_base(&f, &slot).unwrap().contains("slot b"));
        // And with no whole bundle to fall back to, it fails instead of installing a mismatch.
        fs::remove_file(f.dir.join("moolux-test.bundle")).unwrap();
        assert!(run_with_base(&f, &slot).is_err());
        let _ = fs::remove_dir_all(&f.dir);
        let (f, slot) = delta_fixture("delta-other-kernel", &release(20260303000002), b"BASE-LAYER");
        fs::write(slot.join("vmlinuz"), b"ANOTHER-KERNEL").unwrap();
        fs::remove_file(f.dir.join("moolux-test.bundle")).unwrap();
        assert!(run_with_base(&f, &slot).is_err());
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_delta_the_manifest_does_not_vouch_for_is_not_used() {
        let new = release(20260303000003);
        let (f, slot) = delta_fixture("delta-tampered", &new, b"BASE-LAYER");
        // The delta changed on the way: its checksum is not the signed manifest's.
        let mut bytes = fs::read(f.dir.join("moolux-test.delta.bundle")).unwrap();
        bytes[600] ^= 1;
        fs::write(f.dir.join("moolux-test.delta.bundle"), bytes).unwrap();
        fs::remove_file(f.dir.join("moolux-test.bundle")).unwrap();
        assert!(run_with_base(&f, &slot).is_err());
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_newer_signed_update_is_staged_with_progress() {
        let new = release(20260202000000);
        let f = fixture("good", &new);
        let (r, staged) = run(&f, Some(&release(20260101000000)));
        assert!(r.unwrap().contains("slot b"));
        assert_eq!(staged, 1);
        assert!(fs::read_to_string(f.dir.join("progress")).unwrap().starts_with("writing 100"));
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_downgrade_or_the_same_build_is_not_staged() {
        let f = fixture("old", &release(20260101000000));
        for running in [release(20260202000000), release(20260101000000)] {
            let (r, staged) = run(&f, Some(&running));
            assert!(r.is_err());
            assert_eq!(staged, 0);
        }
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn unsigned_or_altered_things_are_rejected() {
        let new = release(20260202000000);
        let f = fixture("bad", &new);
        let run_old = Some(release(20260101000000));
        // Another key signs the manifest.
        let mallory = SigningKey::from_bytes(&[9u8; 32]);
        let manifest = fs::read(f.dir.join("manifest")).unwrap();
        fs::write(f.dir.join("manifest.sig"), mallory.sign(&manifest).to_bytes()).unwrap();
        assert!(run(&f, run_old.as_ref()).0.unwrap_err().contains("not signed"));
        // A manifest edited after signing (a newer serial for an old bundle).
        let good = f.key.sign(&manifest).to_bytes();
        fs::write(f.dir.join("manifest.sig"), good).unwrap();
        let edited = String::from_utf8(manifest.clone()).unwrap().replace("20260202000000", "20990101000000");
        fs::write(f.dir.join("manifest"), edited).unwrap();
        assert!(run(&f, run_old.as_ref()).0.unwrap_err().contains("not signed"));
        fs::write(f.dir.join("manifest"), &manifest).unwrap();
        // The bundle is replaced by another one (same size is not needed to be caught).
        let bundle_path = f.dir.join("moolux-test.bundle");
        let mut bytes = fs::read(&bundle_path).unwrap();
        let at = bytes.len() / 2;
        bytes[at] ^= 1;
        fs::write(&bundle_path, bytes).unwrap();
        let (r, staged) = run(&f, run_old.as_ref());
        assert!(r.unwrap_err().contains("checksum"));
        assert_eq!(staged, 0);
        // A bundle signed with the right key but for an older build, behind a manifest
        // for a newer one (the manifest's signature alone must not be enough).
        let older = bundle(&f.key, &release(20250101000000));
        fs::write(&bundle_path, &older).unwrap();
        let man = format!(
            "moolux-manifest 1\nversion=1.0.0\nserial=20260202000000\nbundle=moolux-test.bundle\nsize={}\nsha256={}\n",
            older.len(),
            hex(&Sha256::digest(&older))
        );
        fs::write(f.dir.join("manifest"), &man).unwrap();
        fs::write(f.dir.join("manifest.sig"), f.key.sign(man.as_bytes()).to_bytes()).unwrap();
        let (r, staged) = run(&f, run_old.as_ref());
        assert!(r.unwrap_err().contains("not the build"));
        assert_eq!(staged, 0);
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_bundle_for_a_keyed_system_needs_its_release() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = key.verifying_key().to_bytes();
        // Signed, but without a release entry.
        let sums = format!("{}  vmlinuz\n{}  initrd\n", hex(&Sha256::digest(b"K")), hex(&Sha256::digest(b"I")));
        let mut builder = tar::Builder::new(Vec::new());
        let signature = key.sign(sums.as_bytes()).to_bytes();
        for (name, body) in [("vmlinuz", b"K".to_vec()), ("initrd", b"I".to_vec()), ("SHA256SUMS", sums.into_bytes()), ("SHA256SUMS.sig", signature.to_vec())] {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            builder.append_data(&mut h, name, &body[..]).unwrap();
        }
        let tarball = builder.into_inner().unwrap();
        assert!(Payload::from_bundle(&tarball[..], Some(&public)).err().unwrap().contains("no release"));
        assert!(Payload::from_bundle(&tarball[..], None).is_ok());
        let ok = bundle(&key, &release(5));
        assert_eq!(Payload::from_bundle(&ok[..], Some(&public)).ok().unwrap().release, Some(release(5)));
    }

    #[test]
    fn manifest_names_and_sources() {
        for bad in ["../x", "a/b", ".hidden", "", "a b"] {
            assert!(!plain_name(bad), "{}", bad);
        }
        assert!(plain_name("moolux-0.9.0.bundle"));
        assert_eq!(Source::parse("https://example.org/m/").unwrap(), Source::Url("https://example.org/m".into()));
        assert!(Source::parse("ftp://x").is_err());
        let mounts = std::env::temp_dir().join(format!("mounts-{}", std::process::id()));
        fs::write(&mounts, "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /media/NOT\\040HERE vfat rw 0 0\n").unwrap();
        assert!(stick_sources(&mounts).is_empty());
        let _ = fs::remove_file(&mounts);
    }

    #[test]
    fn apply_parses_reboot_and_optional_source() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(parse_apply_args(&s(&[])), Ok((false, None)));
        assert_eq!(parse_apply_args(&s(&["--reboot"])), Ok((true, None)));
        assert_eq!(parse_apply_args(&s(&["usb", "--reboot"])), Ok((true, Some("usb"))));
        assert_eq!(parse_apply_args(&s(&["--reboot", "https://example.org"])), Ok((true, Some("https://example.org"))));
        assert!(parse_apply_args(&s(&["a", "b"])).is_err());
    }
}
