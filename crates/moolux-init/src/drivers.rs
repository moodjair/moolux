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
        mirror(Path::new(place), &stored).map_err(|e| format!("copying {}: {}", place, e))?;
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
    match release() {
        Ok(0) => {}
        Ok(bytes) => eprintln!("[init] drivers and firmware are used from the data disk: {} MiB of memory freed", bytes >> 20),
        Err(e) => eprintln!("[init] drivers stay in memory: {}", e),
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
}
