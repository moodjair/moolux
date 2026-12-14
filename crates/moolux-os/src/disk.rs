//! Block devices and mounts.

use std::ffi::CString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;

pub fn mount(source: &str, target: &str, kind: &str, flags: libc::c_ulong) -> Result<(), String> {
    mount_with_data(source, target, kind, flags, None)
}

pub fn mount_with_data(
    source: &str,
    target: &str,
    kind: &str,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|e| format!("{}: {}", target, e))?;
    let c = |s: &str| CString::new(s).map_err(|_| "path contains NUL".to_string());
    let (s, t, k) = (c(source)?, c(target)?, c(kind)?);
    let d = data.map(c).transpose()?;
    let d_ptr = d.as_ref().map_or(std::ptr::null(), |cs| cs.as_ptr() as *const libc::c_void);
    // SAFETY: all pointers are NUL-terminated strings that outlive the call.
    let r = unsafe { libc::mount(s.as_ptr(), t.as_ptr(), k.as_ptr(), flags, d_ptr) };
    if r != 0 {
        return Err(format!("mount {} ({}): {}", source, kind, io::Error::last_os_error()));
    }
    Ok(())
}

/// Detect common removable-drive filesystems (`exfat`, `ntfs3`, `vfat`, `ext4`) from header bytes.
pub fn detect_fs_kind(head: &[u8]) -> Option<&'static str> {
    if head.len() >= 11 && &head[3..11] == b"EXFAT   " {
        return Some("exfat");
    }
    if head.len() >= 11 && &head[3..11] == b"NTFS    " {
        return Some("ntfs3");
    }
    if head.len() >= 1082 && u16::from_le_bytes([head[1080], head[1081]]) == 0xEF53 {
        return Some("ext4");
    }
    if head.len() >= 512 && head[510] == 0x55 && head[511] == 0xAA {
        return Some("vfat");
    }
    None
}

/// Mount an external USB/SD partition (`exfat`, `ntfs3`, `vfat`, `ext4`) with UTF-8 filenames and user ownership.
pub fn mount_external(source: &str, target: &str, uid: u32, gid: u32) -> Result<&'static str, String> {
    let detected = read_at(source, 0, 1088).and_then(|b| detect_fs_kind(&b));
    let candidates: Vec<&'static str> = if let Some(k) = detected {
        vec![k]
    } else {
        vec!["vfat", "exfat", "ntfs3", "ext4"]
    };
    let mut last_err = String::from("unknown filesystem");
    for kind in candidates {
        let opts = match kind {
            "vfat" => Some(format!("iocharset=utf8,uid={},gid={},umask=022", uid, gid)),
            "exfat" | "ntfs3" => Some(format!("iocharset=utf8,uid={},gid={},umask=022", uid, gid)),
            _ => None,
        };
        match mount_with_data(source, target, kind, 0, opts.as_deref()) {
            Ok(()) => return Ok(kind),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Flush buffers and cleanly unmount a removable drive mountpoint.
pub fn eject(target: &str) -> Result<(), String> {
    let t = CString::new(target).map_err(|_| "path contains NUL".to_string())?;
    // SAFETY: sync takes no arguments; umount2 gets a NUL-terminated path.
    unsafe {
        libc::sync();
        if libc::umount2(t.as_ptr(), 0) != 0 {
            return Err(format!("umount {}: {}", target, io::Error::last_os_error()));
        }
    }
    Ok(())
}

pub fn mount_ext_cli(args: &[String]) -> Result<(), String> {
    if args.len() < 2 {
        return Err("usage: moolux mount-ext DEVICE TARGET [UID] [GID]".into());
    }
    let uid = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let gid = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    let kind = mount_external(&args[0], &args[1], uid, gid)?;
    println!("mounted {} ({}) on {}", args[0], kind, args[1]);
    Ok(())
}

pub fn eject_cli(args: &[String]) -> Result<(), String> {
    let target = args.first().ok_or("usage: moolux eject TARGET")?;
    eject(target)?;
    println!("Safe to remove {}", target);
    Ok(())
}

pub fn mount_smb_cli(args: &[String]) -> Result<(), String> {
    if args.len() < 2 {
        return Err("usage: moolux mount-smb //HOST/SHARE TARGET [user=...,pass=...]".into());
    }
    let share = &args[0];
    let target = &args[1];
    let host = share
        .trim_start_matches('/')
        .split('/')
        .next()
        .filter(|h| !h.is_empty())
        .ok_or("invalid SMB share path (expected //HOST/SHARE)")?;
    use std::net::ToSocketAddrs;
    let ip = format!("{}:445", host)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {}: {}", host, e))?
        .find(|a| a.is_ipv4())
        .map(|a| a.ip().to_string())
        .ok_or_else(|| format!("no IPv4 address for {}", host))?;
    let extra = args.get(2).map(String::as_str).unwrap_or("guest");
    let opts = format!("ip={},iocharset=utf8,{}", ip, extra);
    mount_with_data(share, target, "cifs", 0, Some(&opts))?;
    println!("mounted {} on {}", share, target);
    Ok(())
}

/// A mounted filesystem that is released when dropped.
pub struct Mounted(pub String);

impl Mounted {
    pub fn new(source: &str, target: &str, kind: &str, flags: libc::c_ulong) -> Result<Self, String> {
        mount(source, target, kind, flags)?;
        Ok(Mounted(target.to_string()))
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        // SAFETY: sync takes no arguments; umount2 gets a NUL-terminated path.
        unsafe {
            libc::sync();
            if let Ok(t) = CString::new(self.0.as_str()) {
                libc::umount2(t.as_ptr(), 0);
            }
        }
    }
}

pub fn block_devices() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir("/sys/class/block")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().map(|n| format!("/dev/{}", n)).collect()
}

pub fn read_at(device: &str, offset: u64, length: usize) -> Option<Vec<u8>> {
    let mut f = fs::File::open(device).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0; length];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// /dev/sda -> /dev/sda2, /dev/nvme0n1 -> /dev/nvme0n1p2
pub fn partition(disk: &str, number: u32) -> String {
    let gap = if disk.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
    format!("{}{}{}", disk, gap, number)
}

pub fn size_in_bytes(file: &fs::File) -> Result<u64, String> {
    let mut f = file;
    f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())
}

/// Ask the kernel to read the new partition table.
pub fn reread_partitions(file: &fs::File) -> Result<(), String> {
    const BLKRRPART: libc::c_int = 0x125f;
    // SAFETY: this ioctl takes no argument.
    if unsafe { libc::ioctl(file.as_raw_fd(), BLKRRPART as _) } != 0 {
        return Err(format!(
            "the kernel did not accept the new partition table: {} (is the disk in use?)",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_names() {
        assert_eq!(partition("/dev/vda", 2), "/dev/vda2");
        assert_eq!(partition("/dev/nvme0n1", 3), "/dev/nvme0n1p3");
    }

    #[test]
    fn detects_external_filesystems() {
        let mut exfat = vec![0u8; 512];
        exfat[3..11].copy_from_slice(b"EXFAT   ");
        assert_eq!(detect_fs_kind(&exfat), Some("exfat"));

        let mut ntfs = vec![0u8; 512];
        ntfs[3..11].copy_from_slice(b"NTFS    ");
        assert_eq!(detect_fs_kind(&ntfs), Some("ntfs3"));

        let mut vfat = vec![0u8; 512];
        vfat[510] = 0x55;
        vfat[511] = 0xAA;
        assert_eq!(detect_fs_kind(&vfat), Some("vfat"));

        let mut ext4 = vec![0u8; 1088];
        ext4[1080..1082].copy_from_slice(&0xEF53u16.to_le_bytes());
        assert_eq!(detect_fs_kind(&ext4), Some("ext4"));
    }
}
