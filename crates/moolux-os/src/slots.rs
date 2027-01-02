//! Two boot slots on the boot partition. A new version is tried once; GRUB returns to the
//! old one unless the new system confirms that it works.

use std::fs;
use std::io::{self, Read};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::disk::{self, Mounted};
use crate::updater::{self, Release};

const LABEL: &[u8; 11] = b"MOOBOOT    ";
const ENV: &str = "grub/grubenv";
const HEADER: &str = "# GRUB Environment Block\n";
const MEDIA: &str = "/run/moolux/media";
const VENTOY_MEDIA: &str = "/run/moolux/ventoy";
const HEALTH_TIME: Duration = Duration::from_secs(180);
/// With WiFi saved: an access point may refuse a machine that just rebooted for several
/// minutes before letting it back in.
const WIFI_HEALTH_TIME: Duration = Duration::from_secs(420);
/// If the image carries this key, updates must be signed with its private half.
const UPDATE_KEY: &str = "/usr/lib/moolux/update.pub";
/// Limits on a bundle, which is read into memory before its signature can be checked.
/// Two slots share the 512 MiB boot partition.
const MAX_KERNEL: u64 = 64 << 20;
const MAX_INITRD: u64 = 256 << 20;
const MAX_SUMS: u64 = 64 << 10;
const MAX_SIGNATURE: u64 = 4 << 10;
const MAX_RELEASE: u64 = 4 << 10;
/// The whole archive after decompression, headers and unknown entries included.
pub const MAX_BUNDLE: u64 = MAX_KERNEL + MAX_INITRD + (16 << 20);

/// `keys` is one 32 byte public key or several in a row: any of them may have signed. A
/// system built with the next key beside the present one follows a change of keys.
pub fn signed_by(keys: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let Ok(signature) = Signature::from_slice(signature) else { return false };
    let (keys, rest) = keys.as_chunks::<32>();
    rest.is_empty() && keys.iter().any(|k| VerifyingKey::from_bytes(k).is_ok_and(|k| k.verify_strict(message, &signature).is_ok()))
}

/// A file of a payload: in memory, or (for a big update) unpacked into a file on the data disk
/// so that it is never held whole in RAM. Its SHA-256 is counted as it is read.
pub enum Body {
    Mem(Vec<u8>, String),
    File(PathBuf, String),
}

impl Body {
    fn mem(data: Vec<u8>) -> Body {
        let sum = sha256(&data);
        Body::Mem(data, sum)
    }

    fn sum(&self) -> &str {
        match self {
            Body::Mem(_, s) | Body::File(_, s) => s,
        }
    }

    /// Write it to `path`, flush it, and read it back to compare the checksum.
    fn put(&self, path: &Path) -> Result<(), String> {
        let fail = |e: io::Error| format!("{}: {}", path.display(), e);
        let _ = fs::remove_file(path);
        match self {
            Body::Mem(data, _) => fs::write(path, data).map_err(fail)?,
            Body::File(from, _) => {
                let mut src = fs::File::open(from).map_err(|e| format!("{}: {}", from.display(), e))?;
                let mut dst = fs::File::create(path).map_err(fail)?;
                io::copy(&mut src, &mut dst).map_err(fail)?;
            }
        }
        fs::File::open(path).and_then(|f| f.sync_all()).map_err(fail)?;
        let mut file = fs::File::open(path).map_err(fail)?;
        let (mut hasher, mut chunk) = (Sha256::new(), vec![0u8; 1 << 16]);
        loop {
            let n = file.read(&mut chunk).map_err(fail)?;
            if n == 0 {
                break;
            }
            hasher.update(&chunk[..n]);
        }
        if hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect::<String>() != self.sum() {
            return Err(format!("{} did not read back correctly", path.display()));
        }
        Ok(())
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        if let Body::File(path, _) = self {
            let _ = fs::remove_file(path);
        }
    }
}

/// A kernel and initramfs to put into a slot.
pub struct Payload {
    kernel: Body,
    initrd: Body,
    /// Which build this is, from the signed `release` entry of a bundle.
    pub release: Option<Release>,
}

/// The key this system was built with, if it only accepts signed updates.
pub fn pinned_key() -> Option<Vec<u8>> {
    fs::read(UPDATE_KEY).ok()
}

/// Copy everything, counting the SHA-256 and the length on the way.
fn copy_hashing(from: &mut impl Read, to: &mut impl io::Write) -> io::Result<(String, u64)> {
    let (mut hasher, mut chunk, mut total) = (Sha256::new(), vec![0u8; 1 << 16], 0u64);
    loop {
        let n = from.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
        to.write_all(&chunk[..n])?;
        total += n as u64;
    }
    to.flush()?;
    Ok((hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect(), total))
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{:02x}", b)).collect()
}

impl Payload {
    /// A bundle is a tar of `vmlinuz`, `initrd` and `SHA256SUMS`, optionally gzipped.
    pub(crate) fn from_bundle(source: impl Read, key: Option<&[u8]>) -> Result<Payload, String> {
        Self::from_bundle_spooled(source, key, None)
    }

    /// With `spool`, the kernel and initramfs are unpacked into files in that folder as they
    /// are read (and removed again when the payload is dropped), not held in memory.
    pub(crate) fn from_bundle_spooled(source: impl Read, key: Option<&[u8]>, spool: Option<&Path>) -> Result<Payload, String> {
        let fail = |e: io::Error| format!("bundle: {}", e);
        let mut source = source;
        let mut head = Vec::new();
        source.by_ref().take(2).read_to_end(&mut head).map_err(fail)?;
        let gzipped = head == [0x1f, 0x8b];
        let raw = io::Cursor::new(head).chain(source);
        let plain: Box<dyn Read + '_> = if gzipped { Box::new(GzDecoder::new(raw)) } else { Box::new(raw) };
        let mut archive = tar::Archive::new(plain.take(MAX_BUNDLE));
        let (mut kernel, mut initrd): (Option<Body>, Option<Body>) = (None, None);
        let (mut sums, mut signature, mut release): (Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>) = (None, None, None);
        // Raw: long-name and pax records, whose sizes the sender chooses, are not gathered.
        for entry in archive.entries().map_err(fail)?.raw(true) {
            let mut entry = entry.map_err(fail)?;
            let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
            let limit = match name.as_str() {
                "vmlinuz" => MAX_KERNEL,
                "initrd" => MAX_INITRD,
                "SHA256SUMS" => MAX_SUMS,
                "SHA256SUMS.sig" => MAX_SIGNATURE,
                "release" => MAX_RELEASE,
                _ => continue,
            };
            let taken = match name.as_str() {
                "vmlinuz" => kernel.is_some(),
                "initrd" => initrd.is_some(),
                "SHA256SUMS" => sums.is_some(),
                "SHA256SUMS.sig" => signature.is_some(),
                _ => release.is_some(),
            };
            let size = entry.size();
            if !entry.header().entry_type().is_file() || taken {
                return Err(format!("bundle: {} is not a single regular file", name));
            }
            if size > limit {
                return Err(format!("bundle: {} is too large", name));
            }
            let big = matches!(name.as_str(), "vmlinuz" | "initrd");
            let ended = || "bundle: it ends too early".to_string();
            if let (true, Some(dir)) = (big, spool) {
                fs::create_dir_all(dir).map_err(fail)?;
                let path = dir.join(format!("{}.unpacked", name));
                let mut out = fs::File::create(&path).map_err(fail)?;
                // From here the file belongs to the Body, which removes it when dropped.
                let mut body = Body::File(path, String::new());
                let (mut hasher, mut chunk, mut total) = (Sha256::new(), vec![0u8; 1 << 16], 0u64);
                loop {
                    let n = entry.read(&mut chunk).map_err(fail)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&chunk[..n]);
                    io::Write::write_all(&mut out, &chunk[..n]).map_err(fail)?;
                    total += n as u64;
                }
                if total != size {
                    return Err(ended());
                }
                if let Body::File(_, sum) = &mut body {
                    *sum = hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect();
                }
                if name == "vmlinuz" { kernel = Some(body) } else { initrd = Some(body) }
                continue;
            }
            let mut data = Vec::new();
            entry.read_to_end(&mut data).map_err(fail)?;
            if data.len() as u64 != size {
                return Err(ended());
            }
            match name.as_str() {
                "vmlinuz" => kernel = Some(Body::mem(data)),
                "initrd" => initrd = Some(Body::mem(data)),
                "SHA256SUMS" => sums = Some(data),
                "SHA256SUMS.sig" => signature = Some(data),
                _ => release = Some(data),
            }
        }
        // Whatever follows is read too, so that a sender on a pipe can finish.
        io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(fail)?;
        let sums = String::from_utf8_lossy(&sums.unwrap_or_default()).into_owned();
        let signature: Vec<u8> = signature.unwrap_or_default();
        let (Some(kernel), Some(initrd)) = (kernel, initrd) else {
            return Err("not a MooLux update bundle".into());
        };
        // The signature covers the checksums, and those cover the files.
        if key.is_some_and(|k| !signed_by(k, sums.as_bytes(), &signature)) {
            return Err("this bundle is not signed with this system's update key; nothing was changed".into());
        }
        for (name, body) in [("vmlinuz", &kernel), ("initrd", &initrd)] {
            let expected = format!("{}  {}", body.sum(), name);
            if !sums.lines().any(|l| l == expected) {
                return Err(format!("the bundle is damaged: checksum of {} does not match", name));
            }
        }
        // The release is covered by the same signature; a system that demands signatures
        // also demands to know what it is installing (no unsigned note about the version).
        let release = match release {
            Some(body) => {
                let expected = format!("{}  release", sha256(&body));
                if !sums.lines().any(|l| l == expected) {
                    return Err("the bundle is damaged: checksum of release does not match".into());
                }
                Some(Release::parse(&String::from_utf8_lossy(&body)).ok_or("the bundle's release information is not valid")?)
            }
            None if key.is_some() => return Err("this bundle has no release information (version and build number), so it cannot be checked against downgrades; make it again with scripts/make-bundle.sh".into()),
            None => None,
        };
        Ok(Payload { kernel, initrd, release })
    }

    /// A bundle that carries only the userspace layer (`userspace`, the head of the initramfs):
    /// the kernel and the base layer (modules, firmware) come from the slot this system runs,
    /// which must be exactly what the signed release note names (`kernel`, `base`, `base_size`).
    /// The composed files are spooled into `spool` and checked like those of a whole bundle.
    pub(crate) fn from_delta(source: impl Read, key: &[u8], spool: &Path, running: &Path) -> Result<Payload, String> {
        let fail = |e: io::Error| format!("bundle: {}", e);
        let mut source = source;
        let mut head = Vec::new();
        source.by_ref().take(2).read_to_end(&mut head).map_err(fail)?;
        let raw = io::Cursor::new(head.clone()).chain(source);
        let plain: Box<dyn Read + '_> = if head == [0x1f, 0x8b] { Box::new(GzDecoder::new(raw)) } else { Box::new(raw) };
        let mut archive = tar::Archive::new(plain.take(MAX_BUNDLE));
        fs::create_dir_all(spool).map_err(fail)?;
        let user_path = spool.join("userspace.part");
        let (mut user, mut sums, mut signature, mut release) = (None::<String>, None::<Vec<u8>>, None::<Vec<u8>>, None::<Vec<u8>>);
        let result = (|| -> Result<Payload, String> {
            for entry in archive.entries().map_err(fail)?.raw(true) {
                let mut entry = entry.map_err(fail)?;
                let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
                let limit = match name.as_str() {
                    "userspace" => MAX_INITRD,
                    "SHA256SUMS" => MAX_SUMS,
                    "SHA256SUMS.sig" => MAX_SIGNATURE,
                    "release" => MAX_RELEASE,
                    _ => continue,
                };
                let size = entry.size();
                if !entry.header().entry_type().is_file() || size > limit {
                    return Err(format!("bundle: {} is not a single regular file of a sensible size", name));
                }
                if name == "userspace" {
                    if user.is_some() {
                        return Err("bundle: userspace twice".into());
                    }
                    let mut out = fs::File::create(&user_path).map_err(fail)?;
                    let (sum, total) = copy_hashing(&mut entry, &mut out).map_err(fail)?;
                    if total != size {
                        return Err("bundle: it ends too early".into());
                    }
                    user = Some(sum);
                    continue;
                }
                let mut data = Vec::new();
                entry.read_to_end(&mut data).map_err(fail)?;
                let slot = match name.as_str() {
                    "SHA256SUMS" => &mut sums,
                    "SHA256SUMS.sig" => &mut signature,
                    _ => &mut release,
                };
                if slot.replace(data).is_some() {
                    return Err(format!("bundle: {} twice", name));
                }
            }
            io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(fail)?;
            let (Some(user), Some(release_body)) = (user, release) else { return Err("not a MooLux userspace update bundle".into()) };
            let sums = String::from_utf8_lossy(&sums.unwrap_or_default()).into_owned();
            if !signed_by(key, sums.as_bytes(), &signature.unwrap_or_default()) {
                return Err("this bundle is not signed with this system's update key; nothing was changed".into());
            }
            for (name, sum) in [("userspace", user.clone()), ("release", sha256(&release_body))] {
                if !sums.lines().any(|l| l == format!("{}  {}", sum, name)) {
                    return Err(format!("the bundle is damaged: checksum of {} does not match", name));
                }
            }
            let text = String::from_utf8_lossy(&release_body).into_owned();
            let parsed = Release::parse(&text).ok_or("the bundle's release information is not valid")?;
            let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(|v| v.trim().to_string());
            let hexed = |v: Option<String>| v.filter(|v| v.len() == 64 && v.chars().all(|c| c.is_ascii_hexdigit()));
            let (Some(kernel_sum), Some(base_sum), Some(base_size)) =
                (hexed(field("kernel")), hexed(field("base")), field("base_size").and_then(|v| v.parse::<u64>().ok()).filter(|n| *n > 0 && *n <= MAX_INITRD))
            else {
                return Err("the bundle names no kernel and base layer: it is not a userspace update".into());
            };
            // What this system runs must be exactly what the signed note was made against.
            let kernel_from = running.join("vmlinuz");
            let kernel_out = spool.join("vmlinuz.unpacked");
            let mut kernel = Body::File(kernel_out.clone(), String::new());
            let (sum, _) = copy_hashing(&mut fs::File::open(&kernel_from).map_err(|e| format!("{}: {}", kernel_from.display(), e))?, &mut fs::File::create(&kernel_out).map_err(fail)?).map_err(fail)?;
            if sum != kernel_sum {
                return Err("this system runs another kernel than the one this userspace update was made for; a whole update is needed".into());
            }
            if let Body::File(_, s) = &mut kernel {
                *s = sum;
            }
            // The initramfs is two layers one after the other: userspace, then the base (modules and
            // firmware), which is the tail of the running one.
            let initrd_from = running.join("initrd");
            let initrd_out = spool.join("initrd.unpacked");
            let mut initrd = Body::File(initrd_out.clone(), String::new());
            let mut out = fs::File::create(&initrd_out).map_err(fail)?;
            io::copy(&mut fs::File::open(&user_path).map_err(fail)?, &mut out).map_err(fail)?;
            let mut old = fs::File::open(&initrd_from).map_err(|e| format!("{}: {}", initrd_from.display(), e))?;
            let length = old.metadata().map_err(fail)?.len();
            let wrong = || "this system's base layer (modules, firmware) is not the one this userspace update was made for; a whole update is needed".to_string();
            if length < base_size {
                return Err(wrong());
            }
            io::Seek::seek(&mut old, io::SeekFrom::Start(length - base_size)).map_err(fail)?;
            let (base_have, copied) = copy_hashing(&mut old, &mut out).map_err(fail)?;
            if copied != base_size || base_have != base_sum {
                return Err(wrong());
            }
            drop(out);
            let (whole, _) = copy_hashing(&mut fs::File::open(&initrd_out).map_err(fail)?, &mut io::sink()).map_err(fail)?;
            if let Body::File(_, s) = &mut initrd {
                *s = whole;
            }
            Ok(Payload { kernel, initrd, release: Some(parsed) })
        })();
        let _ = fs::remove_file(&user_path);
        result
    }

    fn from_directory(dir: &Path) -> Option<Payload> {
        let read = |names: &[&str]| names.iter().find_map(|n| fs::read(dir.join(n)).ok());
        Some(Payload {
            kernel: Body::mem(read(&["bzImage", "vmlinuz"])?),
            initrd: Body::mem(read(&["initramfs.cpio.gz", "initrd"])?),
            release: None,
        })
    }

    /// `--from`, or else the ISO we were booted from (including Ventoy USB ISOs).
    pub fn find(from: Option<&str>, target: &str) -> Result<Payload, String> {
        if let Some(path) = from {
            if Path::new(path).is_dir() {
                return Self::from_directory(Path::new(path))
                    .ok_or_else(|| format!("{}: no kernel and initramfs there", path));
            }
            let file = fs::File::open(path).map_err(|e| format!("{}: {}", path, e))?;
            // Installing is done by someone at the machine, who chose the file.
            return Self::from_bundle(file, None);
        }
        for device in disk::block_devices() {
            if device.starts_with(target) {
                continue;
            }
            if disk::read_at(&device, 32769, 5).as_deref() != Some(b"CD001") {
                continue;
            }
            let Ok(media) = Mounted::new(&device, MEDIA, "iso9660", libc::MS_RDONLY) else {
                continue;
            };
            if let Some(p) = Self::from_directory(&Path::new(&media.0).join("boot")) {
                println!("[install] using the system on {}", device);
                return Ok(p);
            }
        }
        if let Some((source, payload)) = find_ventoy_iso(target) {
            println!("[install] using the ISO {}", source);
            return Ok(payload);
        }
        Err("no installation media found; give --from DIR or --from BUNDLE".into())
    }

    /// Write the files and read them back.
    pub fn write_slot(&self, root: &Path, slot: &str) -> Result<(), String> {
        let dir = root.join(slot);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Not the version of what was there before, should this be cut off half way.
        let _ = fs::remove_file(dir.join(SLOT_RELEASE));
        fs::write(dir.join(UNPROVEN), "").map_err(|e| e.to_string())?;
        for (name, body) in [("vmlinuz", &self.kernel), ("initrd", &self.initrd)] {
            body.put(&dir.join(name))?;
        }
        if let Some(r) = &self.release {
            let _ = fs::write(dir.join(SLOT_RELEASE), release_text(r));
        }
        Ok(())
    }
}

/// Beside the kernel of a slot: which build it is.
const SLOT_RELEASE: &str = "release";
/// In a slot whose version has never been confirmed: not yet tried, or tried and failed.
const UNPROVEN: &str = "unproven";
/// What `moolux rollback` would return to, for the desktop (which may not look itself):
/// `slot version serial`. Gone while the other slot holds something newer to be tried.
const PREVIOUS: &str = "/run/moolux/previous";

fn release_text(r: &Release) -> String {
    format!("version={}\nserial={}\n", r.version, r.serial)
}

fn slot_release(root: &Path, slot: &str) -> Option<Release> {
    Release::parse(&fs::read_to_string(root.join(slot).join(SLOT_RELEASE)).ok()?)
}

/// At boot: write down what the running slot is (older versions did not), and what the
/// other one has to go back to.
fn note_releases(s: &State) {
    let root = s.root.as_path();
    if let Some(r) = Release::running() {
        if slot_release(root, s.booted).as_ref() != Some(&r) {
            let _ = fs::write(root.join(s.booted).join(SLOT_RELEASE), release_text(&r));
        }
    }
    let before = other(s.booted);
    let slot = root.join(before);
    if s.trial.is_some() || slot.join(UNPROVEN).exists() || !slot.join("vmlinuz").exists() {
        let _ = fs::remove_file(PREVIOUS);
        return;
    }
    let what = slot_release(root, before).map_or_else(|| "? 0".into(), |r| format!("{} {}", r.version, r.serial));
    let _ = fs::create_dir_all("/run/moolux");
    let _ = fs::write(PREVIOUS, format!("{} {}\n", before, what));
}

fn is_esp(sector: &[u8]) -> bool {
    sector.len() >= 90 && &sector[82..87] == b"FAT32" && &sector[71..82] == LABEL
}

fn find_esp() -> Result<String, String> {
    disk::block_devices()
        .into_iter()
        .find(|d| disk::read_at(d, 0, 512).is_some_and(|s| is_esp(&s)))
        .ok_or_else(|| "this system was not installed with 'moolux install'".into())
}

pub fn format_esp(device: &str) -> Result<(), String> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)
        .map_err(|e| format!("{}: {}", device, e))?;
    let options = fatfs::FormatVolumeOptions::new()
        .fat_type(fatfs::FatType::Fat32)
        .volume_label(*LABEL);
    fatfs::format_volume(&mut file, options).map_err(|e| format!("format {}: {}", device, e))?;
    file.sync_all().map_err(|e| e.to_string())
}

pub fn mount_esp(device: &str) -> Result<Mounted, String> {
    Mounted::new(device, "/run/moolux/boot", "vfat", libc::MS_NOEXEC | libc::MS_NOSUID)
}

/// GRUB's environment block is exactly 1024 bytes, padded with '#'.
fn env_block(default: &str, trial: Option<&str>) -> Vec<u8> {
    let mut out = format!("{}default_slot={}\n", HEADER, default);
    if let Some(t) = trial {
        out.push_str(&format!("try_slot={}\n", t));
    }
    let mut out = out.into_bytes();
    out.resize(1024, b'#');
    out
}

fn env_value<'a>(block: &'a str, key: &str) -> Option<&'a str> {
    block
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .filter(|v| !v.is_empty())
}

pub fn write_env(root: &Path, default: &str, trial: Option<&str>) -> Result<(), String> {
    let path = root.join(ENV);
    fs::write(&path, env_block(default, trial))
        .and_then(|()| fs::File::open(&path)?.sync_all())
        .map_err(|e| format!("{}: {}", path.display(), e))
}

/// A folder install: where its files are, for the boot loader and the kernel.
#[derive(Debug, PartialEq)]
pub struct Frugal {
    pub uuid: String,
    pub dir: String,
}

/// The folder install this command line belongs to.
fn frugal_of(cmdline: &str) -> Option<Frugal> {
    let words = || cmdline.split_whitespace();
    words().find(|w| *w == "moolux.frugal")?;
    let (uuid, dir) = words().find_map(|w| w.strip_prefix("moolux.persist=UUID="))?.split_once(":/")?;
    Some(Frugal { uuid: uuid.to_string(), dir: crate::frugal::folder(dir).ok()? })
}

fn frugal() -> Option<Frugal> {
    frugal_of(&fs::read_to_string("/proc/cmdline").ok()?)
}

/// Init mounts the folder of a folder install here.
const FRUGAL_BOOT: &str = "/persist/boot";

/// Kernel parameters added to the menu by hand (such as `video=HDMI-A-1:1280x720@60D` for a
/// screen the kernel does not find by itself): the words of the main entry's `linux` line
/// that the menu does not write itself. Rewriting the menu keeps them, or a machine that
/// needed one loses its screen after an update.
fn added_by_hand(cfg: &str) -> String {
    let Some(line) = cfg.lines().map(str::trim_start).find(|l| l.starts_with("linux ")) else { return String::new() };
    const OURS: [&str; 8] = ["console=", "init=", "panic=", "psi=", "pci=", "moolux.wait=", "moolux.slot=", "moolux.persist="];
    const WORDS: [&str; 7] = ["moolux.frugal", "quiet", "loglevel=3", "nomodeset", "moolux.text", "moolux.rescue", "moolux.nopersist"];
    let mut kept: Vec<&str> = Vec::new();
    for word in line.split_whitespace().skip(2) {
        if !OURS.iter().any(|p| word.starts_with(p)) && !WORDS.contains(&word) && !kept.contains(&word) {
            kept.push(word);
        }
    }
    kept.iter().map(|w| format!(" {}", w)).collect()
}

fn menu(serial: bool, has_other: bool, windows: bool, frugal: Option<&Frugal>, kept: &str) -> String {
    // The last console= gets the shell. `init=/init` makes a broken /init a panic (and so a
    // reboot into the old version) instead of letting the kernel fall back to /bin/sh.
    let console = if serial {
        "console=tty0 console=ttyS0,115200"
    } else {
        "console=ttyS0,115200 console=tty0"
    };
    // A folder install is read from the other system's GRUB: everything is named in full.
    let (base, place) = match frugal {
        Some(f) => (format!("/{}/boot", f.dir), format!(" moolux.frugal moolux.persist=UUID={}:/{}", f.uuid, f.dir)),
        None => (String::new(), String::new()),
    };
    let entry = |indent: &str, title: &str, slot: &str, extra: &str| {
        format!(
            "{indent}menuentry \"{title}\" {{\n{indent}    linux {base}/{slot}/vmlinuz {console} init=/init panic=10 psi=1 pci=noaer moolux.wait=5 moolux.slot={slot}{place}{extra}\n{indent}    initrd {base}/{slot}/initrd\n{indent}}}\n"
        )
    };
    let mut out = String::from(
        "set timeout=2
set default=0
insmod all_video
if [ \"$grub_platform\" = pc ]; then
    set gfxpayload=1024x768x32,auto
else
    set gfxpayload=keep
fi
if serial --unit=0 --speed=115200; then
    terminal_input console serial
    terminal_output console serial
fi
set default_slot=a
set try_slot=
load_env -f $prefix/grubenv
set slot=$default_slot
if [ -n \"$try_slot\" ]; then
    set slot=$try_slot
    set try_slot=
    # Forget the trial before booting it: a failure then falls back by itself.
    save_env -f $prefix/grubenv try_slot
fi
if [ \"$slot\" = \"b\" ]; then set prev_slot=a; else set prev_slot=b; fi
",
    );
    if has_other {
        out.push_str("# If the chosen entry cannot even be loaded, boot the previous slot.\nset fallback=1\n");
    }
    if let Some(f) = frugal {
        let env = format!("{}/grub/grubenv", base);
        out = out.replace("$prefix/grubenv", &env);
        // A boot loader that cannot write here could never forget a trial, and a version
        // that does not come up would be tried for ever: then it is not tried at all.
        out = out.replace(
            &format!("    set slot=$try_slot\n    set try_slot=\n    # Forget the trial before booting it: a failure then falls back by itself.\n    save_env -f {env} try_slot\n"),
            &format!("    set trial=$try_slot\n    set try_slot=\n    # Forget the trial before booting it: a failure then falls back by itself.\n    if save_env -f {env} try_slot; then set slot=$trial; fi\n"),
        );
        out = out.replace("set default_slot=a\n", &format!("search --no-floppy --fs-uuid --set=root {}\nset default_slot=a\n", f.uuid));
    }
    let quiet = format!("{kept}{}", if serial { "" } else { " quiet loglevel=3" });
    out.push_str(&entry("", "MooLux OS", "$slot", &quiet));
    if has_other {
        out.push_str(&entry("", "MooLux OS (previous version)", "$prev_slot", &quiet));
    }
    out.push_str("submenu \"Advanced options\" {\n");
    out.push_str(&entry("    ", "MooLux OS (safe graphics, no video driver)", "$slot", " nomodeset"));
    // A folder install lives on the persistent disk: without it nothing could be updated.
    if frugal.is_none() {
        out.push_str(&entry("    ", "MooLux OS (ignore the persistent disk)", "$slot", " moolux.nopersist"));
    }
    out.push_str(&entry("    ", "MooLux OS (text console, no desktop)", "$slot", " moolux.text"));
    out.push_str(&entry("    ", "MooLux Rescue (recovery shell)", "$slot", " moolux.rescue"));
    out.push_str(&entry("    ", "MooLux OS: slot a", "a", kept));
    out.push_str(&entry("    ", "MooLux OS: slot b", "b", kept));
    out.push_str("}\n");
    if windows {
        out.push_str("menuentry \"Windows Boot Manager\" {\n    search --file --no-floppy --set=root /EFI/Microsoft/Boot/bootmgfw.efi\n    chainloader /EFI/Microsoft/Boot/bootmgfw.efi\n}\n");
    }
    out
}

fn has_other_slot(root: &Path, active: &str) -> bool {
    root.join(other(active)).join("vmlinuz").is_file()
}

pub fn write_menu_with_windows(root: &Path, serial: bool, windows: bool) -> Result<(), String> {
    let has_other = root.join("a/vmlinuz").is_file() && root.join("b/vmlinuz").is_file();
    replace_menu(root, &menu(serial, has_other, windows, None, ""))
}

pub fn write_frugal_menu(root: &Path, serial: bool, frugal: &Frugal) -> Result<(), String> {
    replace_menu(root, &menu(serial, false, false, Some(frugal), ""))
}

fn replace_menu(root: &Path, text: &str) -> Result<(), String> {
    let path = root.join("grub/grub.cfg");
    let tmp = root.join("grub/grub.cfg.new");
    fs::write(&tmp, text)
        .and_then(|()| fs::File::open(&tmp)?.sync_all())
        .and_then(|()| fs::rename(&tmp, &path))
        .map_err(|e| format!("grub.cfg: {}", e))
}

fn serial_from_cfg_or_cmdline(root: &Path) -> bool {
    if let Ok(cfg) = fs::read_to_string(root.join("grub/grub.cfg")) {
        return cfg.contains("console=tty0 console=ttyS0,115200");
    }
    fs::read_to_string("/proc/cmdline").is_ok_and(|c| c.contains("console=tty0 console=ttyS0,115200"))
}

fn sync_menu(root: &Path, active: &str) -> Result<(), String> {
    let windows = root.join("EFI/Microsoft/Boot/bootmgfw.efi").is_file()
        || fs::read_to_string(root.join("grub/grub.cfg")).is_ok_and(|c| c.contains("Windows Boot Manager"));
    let current = fs::read_to_string(root.join("grub/grub.cfg")).unwrap_or_default();
    let desired = menu(serial_from_cfg_or_cmdline(root), has_other_slot(root, active), windows, frugal().as_ref(), &added_by_hand(&current));
    if current == desired {
        return Ok(());
    }
    replace_menu(root, &desired)
}

fn booted_slot() -> Option<&'static str> {
    let cmdline = fs::read_to_string("/proc/cmdline").ok()?;
    cmdline.split_whitespace().find_map(|w| match w {
        "moolux.slot=a" => Some("a"),
        "moolux.slot=b" => Some("b"),
        _ => None,
    })
}

fn other(slot: &str) -> &'static str {
    if slot == "a" {
        "b"
    } else {
        "a"
    }
}

struct State {
    /// Where the slots are: the ESP, or the folder of a folder install.
    root: PathBuf,
    _esp: Option<Mounted>,
    booted: &'static str,
    default: String,
    trial: Option<String>,
}

fn state() -> Result<State, String> {
    let booted = booted_slot().ok_or("this system did not boot from an installed disk")?;
    let (root, esp) = if frugal().is_some() {
        (PathBuf::from(FRUGAL_BOOT), None)
    } else {
        let esp = mount_esp(&find_esp()?)?;
        (PathBuf::from(&esp.0), Some(esp))
    };
    let env = fs::read_to_string(root.join(ENV)).map_err(|e| format!("grubenv: {}", e))?;
    Ok(State {
        booted,
        default: env_value(&env, "default_slot").unwrap_or("a").to_string(),
        trial: env_value(&env, "try_slot").map(str::to_string),
        root,
        _esp: esp,
    })
}

/// The slot this system booted from, while its files may be read (the boot partition stays
/// mounted as long as this is held).
pub struct Running {
    dir: PathBuf,
    _state: Option<State>,
}

impl Running {
    pub fn at(dir: PathBuf) -> Running {
        Running { dir, _state: None }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// The booted slot, if this is an installed system whose slot holds a kernel and initramfs.
pub fn running_slot() -> Option<Running> {
    let s = state().ok()?;
    let dir = s.root.join(s.booted);
    (dir.join("vmlinuz").is_file() && dir.join("initrd").is_file()).then(|| Running { dir, _state: Some(s) })
}

pub fn status() -> Result<(), String> {
    let s = state()?;
    println!("running slot : {}", s.booted);
    println!("default slot : {}", s.default);
    if let Some(t) = &s.trial {
        println!("next boot    : slot {} (new version, on trial)", t);
    }
    let rest = other(s.booted);
    let what = match slot_release(&s.root, rest) {
        Some(r) if s.root.join(rest).join(UNPROVEN).exists() => format!("{}, never confirmed", r.show()),
        Some(r) => r.show(),
        None if s.root.join(rest).join("vmlinuz").exists() => "version not recorded".into(),
        None => "empty".into(),
    };
    println!("other slot   : {}, {}", rest, what);
    Ok(())
}

/// Put a payload in the unused slot and set it for the next boot (once, on trial).
/// Returns the slot's name. Nothing changes unless every file was written and read back.
pub fn stage(payload: &Payload) -> Result<&'static str, String> {
    let s = state()?;
    // Never overwrite the only slot known to work.
    if s.booted != s.default {
        return Err("the running version is not confirmed yet; try again in a few minutes".into());
    }
    let target = other(s.booted);
    let root = s.root.as_path();
    write_env(root, s.booted, None)?;
    let _ = fs::remove_file(PREVIOUS);
    payload.write_slot(root, target)?;
    write_env(root, s.booted, Some(target))?;
    Ok(target)
}

/// Could a staging work right now (installed system, running version confirmed)?
pub fn can_stage() -> Result<(), String> {
    let s = state()?;
    if s.booted != s.default {
        return Err("the running version is not confirmed yet; try again in a few minutes".into());
    }
    Ok(())
}

pub fn reboot_soon() -> Result<(), String> {
    // Fully detached, so that an SSH session can report success and close first.
    Command::new("/bin/sh")
        .args(["-c", "sleep 3; reboot"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot schedule the reboot: {}", e))
}

pub fn update(args: &[String]) -> Result<(), String> {
    let mut source = None;
    let (mut reboot, mut unsigned, mut reinstall) = (false, false, false);
    for a in args {
        match a.as_str() {
            "--reboot" => reboot = true,
            "--unsigned" => unsigned = true,
            "--reinstall" => reinstall = true,
            path => source = Some(path),
        }
    }
    let source = source.ok_or("usage: moolux update BUNDLE|URL|- [--reboot] [--unsigned] [--reinstall]\n       moolux update check|apply|source ...   (a configured update source, see README)")?;
    can_stage()?;
    let key = if unsigned { None } else { pinned_key() };
    let key = key.as_deref();
    let payload = if source == "-" {
        Payload::from_bundle(io::stdin(), key)?
    } else if source.starts_with("http://") || source.starts_with("https://") {
        println!("moolux: downloading {}", source);
        let response = moolux_fetch::request(source, &moolux_fetch::Options::new())?;
        if response.status != 200 {
            return Err(format!("the server answered {}", response.status));
        }
        Payload::from_bundle(response, key)?
    } else {
        Payload::from_bundle(fs::File::open(source).map_err(|e| format!("{}: {}", source, e))?, key)?
    };
    // Older builds are refused even when correctly signed: that is how an old, known
    // flawed image would otherwise be put back.
    if let Some(new) = &payload.release {
        updater::allowed(Release::running().as_ref(), new, reinstall)?;
    }
    let target = stage(&payload)?;
    println!("moolux: new version is in slot {}; it will be tried at the next boot", target);
    println!("moolux: if it does not come up properly, slot {} returns", other(target));
    if reboot {
        reboot_soon()?;
    }
    Ok(())
}

/// `moolux rollback`: the slot that is not running boots from now on. While a new version is
/// on trial that is the one before it, too. `--force`: also into a version that has never
/// been confirmed.
pub fn rollback(args: &[String]) -> Result<(), String> {
    let s = state()?;
    let target = other(s.booted);
    let root = s.root.as_path();
    if s.trial.as_deref() == Some(target) {
        return Err(format!("slot {} holds a new version that has not run yet, not an earlier one", target));
    }
    if root.join(target).join(UNPROVEN).exists() && !args.iter().any(|a| a == "--force") {
        return Err(format!("the version in slot {} was tried and did not work, or never ran; add --force to boot it anyway", target));
    }
    if !root.join(target).join("vmlinuz").exists() {
        return Err(format!("slot {} is empty", target));
    }
    write_env(root, target, None)?;
    let what = slot_release(root, target).map_or_else(String::new, |r| format!(" ({})", r.show()));
    println!("moolux: slot {}{} will boot from now on; run: reboot", target, what);
    Ok(())
}

/// Reachable for administration: SSH answers, an interface has an address and, when
/// there is a default route, the router answers (an address alone is not a connection).
fn healthy() -> Result<(), &'static str> {
    let ssh = SocketAddr::from(([127, 0, 0, 1], 22));
    if TcpStream::connect_timeout(&ssh, Duration::from_secs(2)).is_err() {
        return Err("SSH does not answer");
    }
    // A route table with an entry beyond the header means an interface is configured.
    if !fs::read_to_string("/proc/net/route").is_ok_and(|r| r.lines().count() > 1) {
        return Err("no network interface has an address");
    }
    if crate::gateway::answers(None) == Some(false) {
        return Err("the router (default gateway) does not answer");
    }
    Ok(())
}

/// `moolux health`: would a new version be kept if it ran like this?
pub fn health() -> Result<(), String> {
    healthy().map_err(|p| format!("not healthy: {}", p))?;
    println!("healthy: SSH answers, an address is set and the router answers");
    Ok(())
}

/// On the console, and in /var/log/update.log for later.
fn say(text: &str) {
    println!("{}", text);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open("/var/log/update.log") {
        let _ = io::Write::write_all(&mut f, format!("{}\n", text).as_bytes());
    }
}

pub fn confirm() -> Result<(), String> {
    let Some(booted) = booted_slot() else {
        return Ok(());
    };
    let s = state()?;
    note_releases(&s);
    if s.default == booted {
        // The first version of an installation has no trial, and one chosen by hand neither.
        let _ = fs::remove_file(s.root.join(booted).join(UNPROVEN));
        return Ok(());
    }
    drop(s);
    say(&format!("[update] new version on trial in slot {}", booted));
    let limit = if Path::new("/etc/wifi.conf").exists() { WIFI_HEALTH_TIME } else { HEALTH_TIME };
    let end = Instant::now() + limit;
    let mut good = 0;
    let mut problem = "";
    while Instant::now() < end {
        // Stay healthy for a while, not just for an instant.
        good = match healthy() {
            Ok(()) => good + 1,
            Err(p) => {
                if p != problem {
                    say(&format!("[update] not yet: {}", p));
                    problem = p;
                }
                0
            }
        };
        if good >= 10 {
            let s = state()?;
            let root = s.root.as_path();
            write_env(root, booted, None)?;
            let _ = fs::remove_file(root.join(booted).join(UNPROVEN));
            let _ = sync_menu(root, booted);
            say(&format!("[update] slot {} works and is now the default", booted));
            return Ok(());
        }
        thread::sleep(Duration::from_secs(1));
    }
    say(&format!("[update] slot {} is not reachable ({}); rebooting into the previous version", booted, problem));
    let _ = Command::new("/bin/reboot").status();
    Ok(())
}

struct LoopDevice(fs::File);

impl LoopDevice {
    fn attach(iso: &fs::File) -> Option<(String, Self)> {
        use std::os::fd::AsRawFd;
        const LOOP_CTL_GET_FREE: libc::c_ulong = 0x4C82;
        const LOOP_SET_FD: libc::c_ulong = 0x4C00;
        let ctl = fs::OpenOptions::new().read(true).write(true).open("/dev/loop-control").ok()?;
        // SAFETY: LOOP_CTL_GET_FREE takes no argument and returns the free loop index.
        let idx = unsafe { libc::ioctl(ctl.as_raw_fd(), LOOP_CTL_GET_FREE as _) };
        if idx < 0 {
            return None;
        }
        let dev_path = format!("/dev/loop{}", idx);
        let dev = fs::OpenOptions::new().read(true).write(true).open(&dev_path).ok()?;
        // SAFETY: LOOP_SET_FD attaches an open regular file descriptor to the loop device.
        if unsafe { libc::ioctl(dev.as_raw_fd(), LOOP_SET_FD as _, iso.as_raw_fd()) } < 0 {
            return None;
        }
        Some((dev_path, LoopDevice(dev)))
    }
}

impl Drop for LoopDevice {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        const LOOP_CLR_FD: libc::c_ulong = 0x4C01;
        // SAFETY: LOOP_CLR_FD detaches the backing file on close.
        unsafe { libc::ioctl(self.0.as_raw_fd(), LOOP_CLR_FD as _) };
    }
}

fn find_iso_files(dir: &Path, depth: u8, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() && depth > 0 {
            find_iso_files(&path, depth - 1, out);
        } else if path.is_file() {
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("moolux") && lower.ends_with(".iso") {
                out.push(path);
            }
        }
    }
}

fn find_ventoy_iso(target: &str) -> Option<(String, Payload)> {
    for device in disk::block_devices() {
        if device.starts_with(target) {
            continue;
        }
        for fstype in ["vfat", "exfat", "ntfs3", "ext4"] {
            let Ok(part) = Mounted::new(&device, VENTOY_MEDIA, fstype, libc::MS_RDONLY) else {
                continue;
            };
            let mut isos = Vec::new();
            find_iso_files(Path::new(&part.0), 2, &mut isos);
            for iso_path in isos {
                let Ok(file) = fs::File::open(&iso_path) else { continue };
                let Some((loop_dev, _loop_guard)) = LoopDevice::attach(&file) else { continue };
                let Ok(media) = Mounted::new(&loop_dev, MEDIA, "iso9660", libc::MS_RDONLY) else {
                    continue;
                };
                if let Some(p) = Payload::from_directory(&Path::new(&media.0).join("boot")) {
                    return Some((iso_path.display().to_string(), p));
                }
            }
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_menu_of_a_folder_install() {
        let line = "init=/init moolux.slot=b moolux.frugal moolux.persist=UUID=ab-cd:/os/moolux";
        let f = super::frugal_of(line).unwrap();
        assert_eq!(f, super::Frugal { uuid: "ab-cd".into(), dir: "os/moolux".into() });
        assert_eq!(super::frugal_of("moolux.slot=a moolux.persist=UUID=ab:/x"), None, "made by hand: no slots");
        let m = super::menu(false, true, false, Some(&f), "");
        assert!(m.contains("search --no-floppy --fs-uuid --set=root ab-cd\n"));
        assert!(m.contains("linux /os/moolux/boot/$slot/vmlinuz"));
        assert!(m.contains("initrd /os/moolux/boot/$prev_slot/initrd"));
        assert!(m.contains("moolux.frugal moolux.persist=UUID=ab-cd:/os/moolux"));
        assert!(m.contains("load_env -f /os/moolux/boot/grub/grubenv"));
        // A trial is booted only when it could be forgotten first.
        assert!(m.contains("if save_env -f /os/moolux/boot/grub/grubenv try_slot; then set slot=$trial; fi"));
        assert!(!m.contains("$prefix") && !m.contains("moolux.nopersist"));
        assert_eq!(super::frugal_of(m.lines().find(|l| l.contains("linux /")).unwrap()), Some(f));
    }

    #[test]
    fn menu_has_a_picture_on_bios_and_a_safe_graphics_entry() {
        for serial in [false, true] {
            let m = super::menu(serial, true, false, None, "");
            assert!(m.contains("if [ \"$grub_platform\" = pc ]; then\n    set gfxpayload=1024x768x32,auto\n"));
            assert!(m.contains("menuentry \"MooLux OS\" {\n"));
            assert!(m.contains("menuentry \"MooLux OS (previous version)\" {\n"));
            assert!(m.contains("set fallback=1\n"));
            assert!(m.contains("submenu \"Advanced options\" {\n"));
            assert!(m.contains("moolux.slot=$slot nomodeset\n"));
            assert!(m.contains("moolux.slot=$slot moolux.rescue\n"));
            let top = m.find("menuentry \"MooLux OS\"").unwrap();
            let prev = m.find("menuentry \"MooLux OS (previous version)").unwrap();
            let adv = m.find("submenu \"Advanced options\"").unwrap();
            let safe = m.find("safe graphics").unwrap();
            assert!(top < prev && prev < adv && adv < safe);
        }
    }

    #[test]
    fn a_rewritten_menu_keeps_what_was_added_by_hand() {
        let f = super::Frugal { uuid: "ab-cd".into(), dir: "moolux7".into() };
        // The 7978 case: video= added by hand, psi=1 doubled by a hand edit.
        let by_hand = super::menu(false, true, false, Some(&f), "")
            .replace(" moolux.frugal moolux.persist=", " moolux.frugal video=HDMI-A-1:1280x720@60D moolux.persist=")
            .replace(" psi=1 ", " psi=1 psi=1 ");
        let kept = super::added_by_hand(&by_hand);
        assert_eq!(kept, " video=HDMI-A-1:1280x720@60D");
        let m = super::menu(false, true, false, Some(&f), &kept);
        let lines: Vec<&str> = m.lines().filter(|l| l.trim_start().starts_with("linux ")).collect();
        let with = |w: &str| lines.iter().filter(|l| l.contains(w)).count();
        // Main, previous, slot a, slot b; not safe graphics, text or rescue.
        assert_eq!(with("video=HDMI-A-1:1280x720@60D"), 4);
        assert!(lines.iter().all(|l| l.matches("psi=1").count() == 1));
        assert!(!lines.iter().any(|l| l.contains("nomodeset") && l.contains("video=")));
        // Rewriting it again changes nothing.
        assert_eq!(super::menu(false, true, false, Some(&f), &super::added_by_hand(&m)), m);
        // A menu of our own keeps nothing extra, serial or not.
        for serial in [false, true] {
            assert_eq!(super::added_by_hand(&super::menu(serial, true, false, None, "")), "");
        }
    }

    #[test]
    fn menu_without_other_slot_omits_previous_and_fallback() {
        let m = super::menu(false, false, false, None, "");
        assert!(m.contains("menuentry \"MooLux OS\" {\n"));
        assert!(!m.contains("previous version"));
        assert!(!m.contains("set fallback=1"));
        assert!(m.contains("submenu \"Advanced options\" {\n"));
        let w = super::menu(false, false, true, None, "");
        assert!(w.contains("Windows Boot Manager"));
        assert!(w.contains("/EFI/Microsoft/Boot/bootmgfw.efi"));
    }

    const TEST_KEY: &str = "f237ca0bee5db8f47300f9b70444565ce5e33f828686a9a92fb35d24b444a75d";
    const TEST_SIGNATURE: &str = "2418ba6d0fc0b9f5212308eb80d3aa0ef68bbc3305644f46cc0182f896abf623f80c4606b3c5be26dbc4d369f53eed74d131c32ac0f22ac8cb351c01c9a1660c";
    use super::*;

    #[test]
    fn environment_block() {
        let b = env_block("a", Some("b"));
        assert_eq!(b.len(), 1024);
        let text = String::from_utf8(b).unwrap();
        assert_eq!(env_value(&text, "default_slot"), Some("a"));
        assert_eq!(env_value(&text, "try_slot"), Some("b"));
        let text = String::from_utf8(env_block("b", None)).unwrap();
        assert_eq!(env_value(&text, "try_slot"), None);
    }

    fn bundle(sums: &str) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, body) in [("vmlinuz", "K"), ("initrd", "I"), ("SHA256SUMS", sums)] {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            builder.append_data(&mut h, name, body.as_bytes()).unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// A header alone, claiming `size` bytes that need not follow.
    fn header(name: &str, size: u64, kind: tar::EntryType) -> Vec<u8> {
        let mut h = tar::Header::new_gnu();
        h.set_path(name).unwrap();
        h.set_size(size);
        h.set_entry_type(kind);
        h.set_cksum();
        h.as_bytes().to_vec()
    }

    #[test]
    fn bundle_limits() {
        let error = |data: &[u8]| Payload::from_bundle(data, None).err().unwrap();
        for (name, limit) in [("vmlinuz", MAX_KERNEL), ("initrd", MAX_INITRD), ("SHA256SUMS", MAX_SUMS), ("SHA256SUMS.sig", MAX_SIGNATURE)] {
            let e = error(&header(name, limit + 1, tar::EntryType::Regular));
            assert!(e.contains("too large"), "{}", e);
        }
        assert!(error(&header("vmlinuz", 0, tar::EntryType::Symlink)).contains("regular"));
        let twice = [header("vmlinuz", 0, tar::EntryType::Regular), header("vmlinuz", 0, tar::EntryType::Regular)].concat();
        assert!(error(&twice).contains("single"));
        assert!(error(&header("initrd", 100, tar::EntryType::Regular)).contains("early"));
        // Gzipped bundles are read as a stream.
        let good = format!("{}  vmlinuz\n{}  initrd\n", sha256(b"K"), sha256(b"I"));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        io::Write::write_all(&mut gz, &bundle(&good)).unwrap();
        assert!(Payload::from_bundle(&gz.finish().unwrap()[..], None).is_ok());
    }

    #[test]
    fn bundle_checksums() {
        // A signature made by `openssl pkeyutl -sign -rawin` over "abc".
        let unhex = |t: &str| (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let (key, signature) = (unhex(TEST_KEY), unhex(TEST_SIGNATURE));
        assert!(signed_by(&key, b"abc", &signature));
        assert!(!signed_by(&key, b"abd", &signature));
        assert!(!signed_by(&key, b"abc", &[]));
        // Several keys: the signer may be any of them; a broken key file trusts nothing.
        let other = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]).verifying_key().to_bytes();
        let both = [&other[..], &key[..]].concat();
        assert!(signed_by(&both, b"abc", &signature));
        assert!(!signed_by(&other, b"abc", &signature));
        assert!(!signed_by(&both[..40], b"abc", &signature));
        assert!(!signed_by(&[], b"abc", &signature));
        let good = format!("{}  vmlinuz\n{}  initrd\n", sha256(b"K"), sha256(b"I"));
        assert!(Payload::from_bundle(&bundle(&good)[..], None).is_ok());
        let bad = format!("{}  vmlinuz\n{}  initrd\n", sha256(b"K"), sha256(b"X"));
        assert!(Payload::from_bundle(&bundle(&bad)[..], None).is_err());
    }

    #[test]
    fn a_spooled_bundle_is_unpacked_to_files_checked_and_cleaned_up() {
        let dir = std::env::temp_dir().join(format!("spool-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let good = format!("{}  vmlinuz\n{}  initrd\n", sha256(b"K"), sha256(b"I"));
        let payload = Payload::from_bundle_spooled(&bundle(&good)[..], None, Some(&dir.join("unpack"))).unwrap();
        assert!(matches!(payload.kernel, Body::File(..)) && matches!(payload.initrd, Body::File(..)));
        assert_eq!(fs::read(dir.join("unpack/vmlinuz.unpacked")).unwrap(), b"K");
        // It is written to the slot from those files and read back by checksum.
        payload.write_slot(&dir.join("boot"), "b").unwrap();
        assert_eq!(fs::read(dir.join("boot/b/vmlinuz")).unwrap(), b"K");
        assert_eq!(fs::read(dir.join("boot/b/initrd")).unwrap(), b"I");
        // Dropping it removes the unpacked files.
        drop(payload);
        assert!(!dir.join("unpack/vmlinuz.unpacked").exists() && !dir.join("unpack/initrd.unpacked").exists());
        // A bundle whose checksum does not match is refused and leaves nothing behind.
        let bad = format!("{}  vmlinuz\n{}  initrd\n", sha256(b"K"), sha256(b"X"));
        assert!(Payload::from_bundle_spooled(&bundle(&bad)[..], None, Some(&dir.join("unpack"))).is_err());
        assert!(!dir.join("unpack/vmlinuz.unpacked").exists() && !dir.join("unpack/initrd.unpacked").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_userspace_bundle_is_joined_to_the_running_kernel_and_base_layer() {
        let dir = std::env::temp_dir().join(format!("delta-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let slot = dir.join("running");
        fs::create_dir_all(&slot).unwrap();
        fs::write(slot.join("vmlinuz"), b"KERNEL").unwrap();
        fs::write(slot.join("initrd"), b"-OLD-USERBASE-LAYER").unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]);
        let public = key.verifying_key().to_bytes();
        let make = |kernel: &[u8], base: &[u8], user: &[u8]| {
            let note = format!("version=1.0\nserial=5\nkernel={}\nbase={}\nbase_size={}\n", sha256(kernel), sha256(base), base.len());
            let sums = format!("{}  userspace\n{}  release\n", sha256(user), sha256(note.as_bytes()));
            let mut builder = tar::Builder::new(Vec::new());
            for (n, b) in [("userspace", user.to_vec()), ("release", note.into_bytes()), ("SHA256SUMS", sums.clone().into_bytes()), ("SHA256SUMS.sig", ed25519_dalek::Signer::sign(&key, sums.as_bytes()).to_bytes().to_vec())] {
                let mut h = tar::Header::new_gnu();
                h.set_size(b.len() as u64);
                h.set_mode(0o644);
                builder.append_data(&mut h, n, &b[..]).unwrap();
            }
            builder.into_inner().unwrap()
        };
        let payload = Payload::from_delta(&make(b"KERNEL", b"BASE-LAYER", b"-NEW")[..], &public, &dir.join("spool"), &slot).unwrap();
        payload.write_slot(&dir.join("boot"), "b").unwrap();
        assert_eq!(fs::read(dir.join("boot/b/vmlinuz")).unwrap(), b"KERNEL");
        assert_eq!(fs::read(dir.join("boot/b/initrd")).unwrap(), b"-NEWBASE-LAYER");
        assert_eq!(payload.release.as_ref().unwrap().serial, 5);
        drop(payload);
        assert!(!dir.join("spool/initrd.unpacked").exists() && !dir.join("spool/userspace.part").exists());
        // A base or kernel that is not the one it was made against: refused, nothing left over.
        for bundle in [make(b"KERNEL", b"BASE-LAYER-X", b"-NEW"), make(b"OTHER", b"BASE-LAYER", b"-NEW")] {
            let e = Payload::from_delta(&bundle[..], &public, &dir.join("spool"), &slot).err().unwrap();
            assert!(e.contains("whole update is needed"), "{}", e);
        }
        // Another key's signature does not do.
        let other = ed25519_dalek::SigningKey::from_bytes(&[6u8; 32]).verifying_key().to_bytes();
        assert!(Payload::from_delta(&make(b"KERNEL", b"BASE-LAYER", b"-NEW")[..], &other, &dir.join("spool"), &slot).err().unwrap().contains("not signed"));
        let _ = fs::remove_dir_all(&dir);
    }
}
