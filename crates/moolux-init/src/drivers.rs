//! Drivers and firmware out of memory [REC-01]. The initramfs unpacks into RAM, and most of
//! it is modules and firmware that are read once, if ever. On a system with a data disk
//! they are copied there, checked against the copy in memory, used from the disk, and the
//! memory is given back. Nothing about booting changes: whatever goes wrong here, the files
//! stay in memory as before.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::symlink;
use std::path::Path;

use rustix::mount::{mount_bind, mount_remount, unmount, MountFlags, UnmountFlags};

/// What is moved: (where the system looks for it, its name on the data disk).
const PARTS: [(&str, &str); 2] = [("/lib/firmware", "firmware"), ("/lib/modules", "modules")];
/// Hidden on the data disk, beside `data` and `log`.
const STORE: &str = "/persist/.moolux-drivers";
/// A view of /lib without the mounts on it, to reach the copies in memory.
const VIEW: &str = "/run/moolux/lib-in-memory";
/// Below this it is not worth it.
const WORTH: u64 = 8 << 20;
/// Left free on the disk for everything else.
const SPARE: u64 = 256 << 20;

/// Bytes in the files under `dir`.
fn size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

fn same_file(a: &Path, b: &Path) -> bool {
    let read = |mut f: fs::File, buffer: &mut [u8]| -> io::Result<usize> {
        let mut filled = 0;
        while filled < buffer.len() {
            match f.read(&mut buffer[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        Ok(filled)
    };
    let compare = || -> io::Result<bool> {
        if !fs::symlink_metadata(b)?.is_file() || fs::metadata(a)?.len() != fs::metadata(b)?.len() {
            return Ok(false);
        }
        let (x, y) = (fs::File::open(a)?, fs::File::open(b)?);
        let (mut left, mut right) = (vec![0; 64 << 10], vec![0; 64 << 10]);
        loop {
            let (n, m) = (read(x.try_clone()?, &mut left)?, read(y.try_clone()?, &mut right)?);
            if left[..n] != right[..m] {
                return Ok(false);
            }
            if n == 0 {
                return Ok(true);
            }
        }
    };
    compare().unwrap_or(false)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A cheap fingerprint of a tree, without reading any file: every path with its kind, its
/// size (or link target) and, if asked, its modification time. The initramfs keeps the times
/// of the build, so the copy in memory has the same fingerprint on every boot of one build.
fn shape(dir: &Path, with_time: bool) -> io::Result<u64> {
    fn eat(hash: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *hash = (*hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
        // A separator, so that "ab","c" and "a","bc" differ.
        *hash = (*hash ^ 0xff).wrapping_mul(0x100_0000_01b3);
    }
    fn walk(dir: &Path, rel: &Path, with_time: bool, hash: &mut u64) -> io::Result<()> {
        let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = rel.join(entry.file_name());
            eat(hash, path.as_os_str().as_encoded_bytes());
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                eat(hash, b"d");
                walk(&entry.path(), &path, with_time, hash)?;
            } else if meta.file_type().is_symlink() {
                eat(hash, b"l");
                eat(hash, fs::read_link(entry.path())?.as_os_str().as_encoded_bytes());
            } else {
                eat(hash, b"f");
                eat(hash, &meta.len().to_le_bytes());
                if with_time {
                    use std::os::unix::fs::MetadataExt;
                    eat(hash, &meta.mtime().to_le_bytes());
                }
            }
        }
        Ok(())
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    walk(dir, Path::new(""), with_time, &mut hash)?;
    Ok(hash)
}

fn kernel_release() -> String {
    fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string()
}

/// What a stamp says: the memory copy's fingerprint (with this kernel) and the shape of the
/// copy on the disk once it was complete.
fn stamp_text(source: &Path, stored: &Path) -> io::Result<String> {
    Ok(format!("{} {:016x} {:016x}\n", kernel_release(), shape(source, true)?, shape(stored, false)?))
}

/// `mirror`, unless the stamp from a finished copy of this very build still fits: then the
/// ~135 MiB are not read at all, only listed. The stamp is removed before any change and
/// written after a complete, verified copy, so a power cut leaves no stamp that lies.
/// (Bit rot inside a file of the copy is not looked for on the fast path; `moolux.ramdrivers`
/// or deleting the store forces a full check.)
fn ensure(from: &Path, to: &Path, stamp: &Path) -> io::Result<()> {
    if let (Ok(old), Ok(now)) = (fs::read_to_string(stamp), stamp_text(from, to)) {
        if old == now {
            return Ok(());
        }
    }
    let _ = fs::remove_file(stamp);
    mirror(from, to)?;
    rustix::fs::sync();
    fs::write(stamp, stamp_text(from, to)?)
}

/// Make `to` hold exactly what `from` holds. Files that are already right are only read, so
/// a boot after the first writes nothing.
fn mirror(from: &Path, to: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(to).is_ok_and(|m| m.is_dir()) {
        remove(to)?;
        fs::create_dir_all(to)?;
    }
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        names.insert(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            mirror(&source, &target)?;
        } else if kind.is_symlink() {
            let link = fs::read_link(&source)?;
            if fs::read_link(&target).ok().as_ref() != Some(&link) {
                remove(&target)?;
                symlink(link, &target)?;
            }
        } else if !same_file(&source, &target) {
            remove(&target)?;
            fs::copy(&source, &target)?;
            if !same_file(&source, &target) {
                return Err(io::Error::other(format!("{}: the copy differs", target.display())));
            }
        }
    }
    for entry in fs::read_dir(to)? {
        let entry = entry?;
        if !names.contains(&entry.file_name()) {
            remove(&entry.path())?;
        }
    }
    Ok(())
}

fn free_on(path: &str) -> u64 {
    rustix::fs::statvfs(path).map_or(0, |s| s.f_bavail.saturating_mul(s.f_frsize))
}

/// Serve `place` from the disk and drop the files in memory below it.
fn switch(place: &str, stored: &Path, name: &str) -> Result<(), String> {
    let fail = |what: &str, e: rustix::io::Errno| format!("{}: {}: {}", place, what, e);
    mount_bind(stored, place).map_err(|e| fail("mount", e))?;
    if let Err(e) = mount_remount(place, MountFlags::BIND | MountFlags::RDONLY, "") {
        eprintln!("[init] {}", fail("read-only", e));
    }
    // /lib bound without what is mounted on it shows the directory in memory underneath.
    let under = Path::new(VIEW).join(name);
    let freed = fs::read_dir(&under).and_then(|entries| entries.flatten().try_for_each(|e| remove(&e.path())));
    freed.map_err(|e| format!("{}: freeing the memory: {}", place, e))
}

/// Move what can be moved; says what was done, or why nothing was.
fn release() -> Result<u64, String> {
    let text = |e: io::Error| e.to_string();
    fs::create_dir_all(STORE).map_err(text)?;
    let mut ready = Vec::new();
    for (place, name) in PARTS {
        let bytes = size(Path::new(place));
        if bytes < WORTH {
            continue;
        }
        let stored = Path::new(STORE).join(name);
        if free_on(STORE).saturating_add(size(&stored)) < bytes.saturating_add(SPARE) {
            return Err(format!("not enough room on the data disk for {}", place));
        }
        let stamp = Path::new(STORE).join(format!("{name}.stamp"));
        ensure(Path::new(place), &stored, &stamp).map_err(|e| format!("copying {}: {}", place, e))?;
        ready.push((place, name, stored, bytes));
    }
    if ready.is_empty() {
        return Ok(0);
    }
    rustix::fs::sync();
    fs::create_dir_all(VIEW).map_err(text)?;
    mount_bind("/lib", VIEW).map_err(|e| format!("{}: {}", VIEW, e))?;
    let mut moved = 0;
    let mut result = Ok(());
    for (place, name, stored, bytes) in ready {
        match switch(place, &stored, name) {
            Ok(()) => moved += bytes,
            Err(e) => result = Err(e),
        }
    }
    let _ = unmount(VIEW, UnmountFlags::DETACH);
    result.map(|()| moved)
}

/// Run in the background once the system is up; `moolux.ramdrivers` on the kernel command
/// line keeps everything in memory.
pub fn to_disk() {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    if cmdline.split_whitespace().any(|w| w == "moolux.ramdrivers") {
        return;
    }
    let start = std::time::Instant::now();
    match release() {
        Ok(0) => {}
        // In the kernel log too, beside the other boot marks, to see what the stamp saves.
        Ok(bytes) => crate::mark(&format!("drivers on the data disk, {} MiB of memory freed in {:.1} s", bytes >> 20, start.elapsed().as_secs_f32())),
        Err(e) => crate::mark(&format!("drivers stay in memory: {}", e)),
    }
}

/// Let go of the data disk before it is unmounted.
pub fn detach() {
    for (place, _) in PARTS {
        let _ = unmount(place, UnmountFlags::DETACH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_follows_the_original() {
        let base = std::env::temp_dir().join(format!("moolux-drivers-{}", std::process::id()));
        let (from, to) = (base.join("from"), base.join("to"));
        fs::create_dir_all(from.join("sub")).unwrap();
        fs::write(from.join("sub/a"), vec![7u8; 100_000]).unwrap();
        fs::write(from.join("b"), "b").unwrap();
        symlink("sub/a", from.join("link")).unwrap();
        mirror(&from, &to).unwrap();
        assert!(same_file(&from.join("sub/a"), &to.join("sub/a")));
        assert_eq!(fs::read_link(to.join("link")).unwrap(), Path::new("sub/a"));
        // Same length, one byte changed; something extra; a directory where a file was.
        let mut bad = vec![7u8; 100_000];
        bad[70_000] = 8;
        fs::write(to.join("sub/a"), bad).unwrap();
        fs::write(to.join("extra"), "x").unwrap();
        fs::remove_file(to.join("b")).unwrap();
        fs::create_dir(to.join("b")).unwrap();
        mirror(&from, &to).unwrap();
        assert_eq!(fs::read(to.join("sub/a")).unwrap(), vec![7u8; 100_000]);
        assert!(!to.join("extra").exists());
        assert_eq!(fs::read_to_string(to.join("b")).unwrap(), "b");
        assert_eq!(size(&from), 100_001);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_matching_stamp_skips_the_copy_and_any_change_brings_it_back() {
        let base = std::env::temp_dir().join(format!("moolux-drivers-stamp-{}", std::process::id()));
        let (from, to, stamp) = (base.join("from"), base.join("to"), base.join("to.stamp"));
        fs::create_dir_all(from.join("sub")).unwrap();
        fs::write(from.join("sub/a"), vec![1u8; 5000]).unwrap();
        ensure(&from, &to, &stamp).unwrap();
        assert!(stamp.exists());
        // Tamper with the copy without changing its shape: the fast path does not look.
        fs::write(to.join("sub/a"), vec![2u8; 5000]).unwrap();
        ensure(&from, &to, &stamp).unwrap();
        assert_eq!(fs::read(to.join("sub/a")).unwrap()[0], 2);
        // A file missing from the copy, or the memory tree changing: a full copy follows.
        fs::remove_file(to.join("sub/a")).unwrap();
        ensure(&from, &to, &stamp).unwrap();
        assert_eq!(fs::read(to.join("sub/a")).unwrap()[0], 1);
        fs::write(from.join("new"), "n").unwrap();
        ensure(&from, &to, &stamp).unwrap();
        assert_eq!(fs::read_to_string(to.join("new")).unwrap(), "n");
        // No stamp, full check again (and the tampered byte is repaired).
        fs::write(to.join("sub/a"), vec![2u8; 5000]).unwrap();
        fs::remove_file(&stamp).unwrap();
        ensure(&from, &to, &stamp).unwrap();
        assert_eq!(fs::read(to.join("sub/a")).unwrap()[0], 1);
        let _ = fs::remove_dir_all(&base);
    }
}
