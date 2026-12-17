//! Persistent storage: an ext4 filesystem labelled MOOPERSIST keeps changes to /etc and /root,
//! and holds /data and /var/log.

use crate::fsuuid::ext_uuid;
use std::fs;
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use moolux_health::ext4;
use rustix::mount::{mount, mount_bind, mount_remount, unmount, MountFlags, UnmountFlags};

const LABEL: &[u8] = b"MOOPERSIST";
const MOUNT_POINT: &str = "/persist";
const HOST_MOUNT: &str = "/run/moolux-host";
const KEPT: [&str; 2] = ["etc", "root"];
/// Plain directories on the disk: (name there, where it appears).
const BOUND: [(&str, &str); 2] = [("data", "/data"), ("log", "/var/log")];
/// What the superblock said at each boot.
const BOOT_LOG: &str = "/var/log/boot-fs.log";
/// Present while the persistent disk has a problem worth showing: the console banner and
/// the desktop (at login) show its text.
pub const FS_WARNING: &str = "/run/moolux/fs-warning";

fn warn(text: &str) {
    let _ = fs::create_dir_all("/run/moolux");
    let _ = fs::write(FS_WARNING, format!("{}\n", text));
}

fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    moolux_health::utc(secs as i64)
}

/// Before mounting: what the superblock says (a power cut, errors the kernel recorded).
/// The kernel replays the journal itself at mount, so an unclean filesystem is only noted.
fn inspect(device: &str) -> Vec<ext4::Finding> {
    match ext4::read(device) {
        Ok(sb) => sb.findings(false),
        Err(e) => vec![ext4::Finding { serious: true, text: format!("cannot read the superblock: {}", e) }],
    }
}

/// Once /var/log is on the disk: keep what was found, and raise the warning if needed.
fn record(device: &str, findings: &[ext4::Finding]) {
    let mut text = String::new();
    for f in findings {
        text += &format!("{} {}: {}{}\n", now(), device, if f.serious { "WARNING: " } else { "" }, f.text);
    }
    if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(BOOT_LOG) {
        let _ = std::io::Write::write_all(&mut log, text.as_bytes());
    }
    if let Some(serious) = findings.iter().find(|f| f.serious) {
        warn(&format!("persistent disk {}: {}", device, serious.text));
    }
}

/// True if `superblock` (the 1 KiB at offset 1024) is ext2/3/4 with `want` label.
fn has_label(superblock: &[u8], want: &[u8]) -> bool {
    if superblock.len() < 136 || superblock[56..58] != [0x53, 0xEF] {
        return false;
    }
    let label = &superblock[120..136];
    let end = label.iter().position(|&b| b == 0).unwrap_or(label.len());
    &label[..end] == want
}

/// True if `superblock` (the 1 KiB at offset 1024) is ext2/3/4 with our label.
#[cfg(test)]
fn is_ours(superblock: &[u8]) -> bool {
    has_label(superblock, LABEL)
}

fn find_device_by_label(want: &[u8]) -> Option<String> {
    let mut names: Vec<String> = fs::read_dir("/sys/class/block")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().map(|n| format!("/dev/{}", n)).find(|path| {
        let mut superblock = [0u8; 1024];
        fs::File::open(path)
            .and_then(|mut f| {
                f.seek(SeekFrom::Start(1024))?;
                f.read_exact(&mut superblock)
            })
            .is_ok_and(|()| has_label(&superblock, want))
    })
}

fn find_device() -> Option<String> {
    find_device_by_label(LABEL)
}

/// Parse `moolux.persist=<dev|LABEL=name|UUID=id>[:/subdir]` from `/proc/cmdline` for frugal
/// no-repartition dual-boot (e.g. `moolux.persist=nvme0n1p2:/moolux7`).
fn parse_persist(cmdline: &str) -> Option<(String, Option<String>)> {
    let raw = cmdline.split_whitespace().find_map(|w| w.strip_prefix("moolux.persist="))?;
    if raw.is_empty() {
        return None;
    }
    let (dev, sub) = match raw.split_once(':') {
        Some((d, s)) => {
            let clean = s.trim_start_matches('/');
            if clean.is_empty() || clean.split('/').any(|p| p == ".." || p.is_empty()) {
                return None;
            }
            (d, Some(clean.to_string()))
        }
        None => (raw, None),
    };
    if dev.is_empty() {
        return None;
    }
    let spec = if dev.starts_with("LABEL=") || dev.starts_with("UUID=") || dev.starts_with("/dev/") {
        dev.to_string()
    } else {
        format!("/dev/{}", dev)
    };
    Some((spec, sub))
}

fn find_device_by_uuid(want: &str) -> Option<String> {
    let names = fs::read_dir("/sys/class/block").ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    names.map(|n| format!("/dev/{}", n)).find(|path| {
        let mut head = [0u8; 2048];
        fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok_and(|()| ext_uuid(&head).is_some_and(|u| u.eq_ignore_ascii_case(want)))
    })
}

fn resolve_persist_device(spec: &str) -> Option<String> {
    if let Some(uuid) = spec.strip_prefix("UUID=") {
        find_device_by_uuid(uuid)
    } else if let Some(label) = spec.strip_prefix("LABEL=") {
        find_device_by_label(label.as_bytes())
    } else if std::path::Path::new(spec).exists() {
        Some(spec.to_string())
    } else {
        None
    }
}

/// Seconds to wait for a slow (USB) disk: `moolux.wait=N` on the kernel command line.
fn wait_time(cmdline: &str) -> Duration {
    let seconds = cmdline
        .split_whitespace()
        .find_map(|w| w.strip_prefix("moolux.wait=")?.parse::<u64>().ok())
        .unwrap_or(1);
    Duration::from_secs(seconds.min(60))
}

fn overlay(name: &str) -> Result<(), String> {
    let upper = format!("{}/overlay/{}", MOUNT_POINT, name);
    let work = format!("{}/work/{}", MOUNT_POINT, name);
    for dir in [&upper, &work] {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir, e))?;
    }
    let target = format!("/{}", name);
    let options = format!("lowerdir={},upperdir={},workdir={}", target, upper, work);
    mount("overlay", &target, "overlay", MountFlags::NODEV, &options)
        .map_err(|e| format!("overlay on {}: {}", target, e))
}

fn find_encrypted_device() -> Option<String> {
    let mut names: Vec<String> = fs::read_dir("/sys/class/block")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().map(|n| format!("/dev/{}", n)).find(|path| {
        let mut magic = [0u8; 9];
        fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok_and(|()| &magic == b"MOOCRYPT1")
    })
}

fn unlock_encrypted_device(dev: &str) -> bool {
    for attempt in 1..=3 {
        print!("Unlock encrypted MooLux disk ({}, attempt {}/3): ", dev, attempt);
        let _ = std::io::stdout().flush();
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        let fd = std::io::stdin().as_raw_fd();
        let raw_ok = unsafe { libc::tcgetattr(fd, &mut t) } == 0;
        if raw_ok {
            let mut noecho = t;
            noecho.c_lflag &= !libc::ECHO;
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &noecho) };
        }
        let mut pass = String::new();
        let read_ok = std::io::stdin().lock().read_line(&mut pass).is_ok();
        if raw_ok {
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) };
            println!();
        }
        if !read_ok {
            return false;
        }
        let Ok(mut child) = Command::new("/bin/moolux")
            .args(["crypt-open", dev])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "{}", pass.trim_end_matches(['\r', '\n']));
        }
        if child.wait().is_ok_and(|s| s.success()) {
            return true;
        }
    }
    false
}

/// Mount the persistent disk if there is one. Returns the device used.
pub fn mount_persistent() -> Option<String> {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    if cmdline.split_whitespace().any(|w| w == "moolux.nopersist") {
        return None;
    }
    let deadline = Instant::now() + wait_time(&cmdline);
    let custom = parse_persist(&cmdline);
    let (device, subdir) = if let Some((spec, sub)) = custom {
        let dev = loop {
            if let Some(d) = resolve_persist_device(&spec) {
                break d;
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(200));
        };
        (dev, sub)
    } else {
        let dev = loop {
            if let Some(d) = find_device() {
                break d;
            }
            if let Some(enc) = find_encrypted_device() {
                if unlock_encrypted_device(&enc) {
                    if let Some(d) = find_device() {
                        break d;
                    }
                }
                return None;
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(200));
        };
        (dev, None)
    };
    let findings = inspect(&device);
    let flags = MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOATIME;
    let result = if let Some(ref sub) = subdir {
        let host_sub = format!("{}/{}", HOST_MOUNT, sub);
        fs::create_dir_all(HOST_MOUNT)
            .and_then(|()| fs::create_dir_all(MOUNT_POINT))
            .map_err(|e| e.to_string())
            .and_then(|()| mount(&device, HOST_MOUNT, "ext4", flags, "").map_err(|e| e.to_string()))
            .and_then(|()| fs::create_dir_all(&host_sub).map_err(|e| format!("{}: {}", host_sub, e)))
            .and_then(|()| mount_bind(&host_sub, MOUNT_POINT).map_err(|e| e.to_string()))
    } else {
        fs::create_dir_all(MOUNT_POINT)
            .map_err(|e| e.to_string())
            .and_then(|()| mount(&device, MOUNT_POINT, "ext4", flags, "").map_err(|e| e.to_string()))
    };
    if let Err(e) = result {
        eprintln!("[init] cannot mount {}: {}", device, e);
        let why = findings.iter().find(|f| f.serious).map_or(String::new(), |f| format!(" ({})", f.text));
        warn(&format!("the persistent disk {} could not be mounted: {}{}; changes are kept in RAM only", device, e, why));
        return None;
    }
    for name in KEPT {
        if let Err(e) = overlay(name) {
            eprintln!("[init] {}", e);
        }
    }
    for (name, target) in BOUND {
        let source = format!("{}/{}", MOUNT_POINT, name);
        let bound = fs::create_dir_all(&source)
            .and_then(|()| fs::create_dir_all(target))
            .map_err(|e| e.to_string())
            .and_then(|()| mount_bind(&source, target).map_err(|e| e.to_string()));
        if let Err(e) = bound {
            eprintln!("[init] {}: {}", target, e);
        }
    }
    record(&device, &findings);
    // `moolux dev` tools: their /usr, shown read-only under the system's own.
    if fs::metadata("/data/dev/usr").is_ok_and(|m| m.is_dir()) {
        if let Err(e) = mount("overlay", "/usr", "overlay", MountFlags::RDONLY | MountFlags::NODEV, "lowerdir=/usr:/data/dev/usr") {
            eprintln!("[init] /usr: {}", e);
        }
    }
    Some(device)
}

/// Filesystems that live on a device, newest mount first: (device, mount point).
fn disk_mounts(table: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = table
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (source, target) = (f.next()?, f.next()?);
            (source.starts_with("/dev/") && target != "/").then(|| (source.to_string(), target.replace("\\040", " ")))
        })
        .collect();
    found.reverse();
    found
}

/// Detach everything so the disk is clean at power off. Callers have stopped all processes.
pub fn unmount_persistent() {
    // A swap file keeps its filesystem busy.
    moolux_health::swap::stop_files();
    // Drivers and firmware may be served from the disk.
    crate::drivers::detach();
    // The `moolux dev` overlay holds files on the disk.
    let _ = unmount("/usr", UnmountFlags::DETACH);
    for (_, target) in BOUND {
        let _ = unmount(target, UnmountFlags::empty());
    }
    for name in KEPT {
        let _ = unmount(format!("/{}", name), UnmountFlags::empty());
    }
    if let Err(e) = unmount(MOUNT_POINT, UnmountFlags::empty()) {
        if e != rustix::io::Errno::INVAL && e != rustix::io::Errno::NOENT {
            eprintln!("[init] unmount {}: {}", MOUNT_POINT, e);
        }
    }
    let _ = unmount(HOST_MOUNT, UnmountFlags::empty());
    // Whatever else is still mounted from a disk (USB sticks, leftovers of the above): take
    // it off, or at least make it read-only, so that the journal is closed and the next
    // boot finds the filesystem clean.
    for (device, target) in disk_mounts(&fs::read_to_string("/proc/self/mounts").unwrap_or_default()) {
        if unmount(target.as_str(), UnmountFlags::empty()).is_ok() {
            continue;
        }
        match mount_remount(target.as_str(), MountFlags::RDONLY, "") {
            Ok(()) => eprintln!("[init] {} ({}) is busy: made read-only", target, device),
            Err(e) => eprintln!("[init] {} ({}) is busy and stays writable: {}", target, device, e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_detection() {
        let mut sb = [0u8; 1024];
        sb[56] = 0x53;
        sb[57] = 0xEF;
        sb[120..130].copy_from_slice(LABEL);
        assert!(is_ours(&sb));
        sb[130] = b'X';
        assert!(!is_ours(&sb));
        sb[130] = 0;
        sb[56] = 0;
        assert!(!is_ours(&sb));
    }

    #[test]
    fn mounts_to_detach() {
        let table = "rootfs / rootfs rw 0 0\nproc /proc proc rw 0 0\n/dev/vda /persist ext4 rw 0 0\n/dev/vda /data ext4 rw 0 0\n/dev/sdb1 /media/my\\040stick vfat rw 0 0\n/dev/sda1 / ext4 rw 0 0\n";
        assert_eq!(
            disk_mounts(table),
            [
                ("/dev/sdb1".to_string(), "/media/my stick".to_string()),
                ("/dev/vda".to_string(), "/data".to_string()),
                ("/dev/vda".to_string(), "/persist".to_string()),
            ]
        );
    }

    #[test]
    fn wait_option() {
        assert_eq!(wait_time("console=ttyS0").as_secs(), 1);
        assert_eq!(wait_time("a moolux.wait=7 b").as_secs(), 7);
        assert_eq!(wait_time("moolux.wait=999").as_secs(), 60);
    }

    #[test]
    fn persist_option() {
        assert_eq!(parse_persist("quiet moolux.persist=nvme0n1p2:/moolux7"), Some(("/dev/nvme0n1p2".into(), Some("moolux7".into()))));
        assert_eq!(parse_persist("moolux.persist=/dev/nvme0n1p2:/a/b"), Some(("/dev/nvme0n1p2".into(), Some("a/b".into()))));
        assert_eq!(parse_persist("moolux.persist=LABEL=root:/moolux7"), Some(("LABEL=root".into(), Some("moolux7".into()))));
        assert_eq!(parse_persist("moolux.persist=nvme0n1p3"), Some(("/dev/nvme0n1p3".into(), None)));
        assert_eq!(parse_persist("moolux.persist=nvme0n1p2:/../etc"), None);
        assert_eq!(parse_persist("quiet loglevel=3"), None);
    }
}
