//! A folder install beside another Linux, with two slots like an installed disk
//! [REC-03]. Nothing is partitioned or formatted and no boot loader is replaced: the
//! files go into one folder of an ext4 partition, the persistent data beside them, and the
//! other system's GRUB gets one entry that reads our menu.

use std::fs;
use std::path::Path;

use crate::disk::{self, Mounted};
use crate::fsuuid::ext_uuid;
use crate::slots::{self, Payload};

const MOUNT: &str = "/run/moolux/frugal";
const USAGE: &str = "usage: moolux frugal setup PARTITION [--dir FOLDER] [--from DIR|BUNDLE] [--serial]";

/// A folder path that can go into a GRUB script and the kernel command line unquoted.
pub fn folder(text: &str) -> Result<String, String> {
    let clean = text.trim_matches('/');
    let good = !clean.is_empty()
        && clean.len() <= 100
        && clean.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)));
    if good {
        Ok(clean.to_string())
    } else {
        Err(format!("'{}' cannot be used as the folder: letters, digits, . _ - and / only", text))
    }
}

/// The entry for the other system's boot loader.
fn host_entry(uuid: &str, dir: &str) -> String {
    format!("menuentry \"MooLux OS\" {{\n    search --no-floppy --fs-uuid --set=root {uuid}\n    configfile /{dir}/boot/grub/grub.cfg\n}}\n")
}

fn setup(args: &[String]) -> Result<(), String> {
    let (mut partition, mut dir, mut from, mut serial) = (None, "moolux".to_string(), None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dir" => dir = it.next().ok_or(USAGE)?.clone(),
            "--from" => from = Some(it.next().ok_or(USAGE)?.clone()),
            "--serial" => serial = true,
            p if partition.is_none() && p.starts_with("/dev/") => partition = Some(p.to_string()),
            _ => return Err(USAGE.into()),
        }
    }
    let partition = partition.ok_or(USAGE)?;
    let dir = folder(&dir)?;
    let uuid = disk::read_at(&partition, 0, 2048).as_deref().and_then(ext_uuid).ok_or_else(|| {
        format!("{} has no ext4 file system. A folder install needs a Linux (ext4) partition; NTFS, btrfs and others are not supported", partition)
    })?;
    let payload = Payload::find(from.as_deref(), &partition)?;
    fs::create_dir_all(MOUNT).map_err(|e| format!("{}: {}", MOUNT, e))?;
    let mounted = Mounted::new(&partition, MOUNT, "ext4", libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC)?;
    let boot = Path::new(&mounted.0).join(&dir).join("boot");
    if boot.join("grub/grubenv").exists() {
        return Err(format!("there is already a folder install in /{} on {}; update it with 'moolux update', or remove /{}/boot first", dir, partition, dir));
    }
    fs::create_dir_all(boot.join("grub")).map_err(|e| format!("{}: {}", boot.display(), e))?;
    payload.write_slot(&boot, "a")?;
    slots::write_env(&boot, "a", None)?;
    slots::write_frugal_menu(&boot, serial, &slots::Frugal { uuid: uuid.clone(), dir: dir.clone() })?;
    drop(mounted);
    println!("[frugal] the system is in /{}/boot on {}; nothing else was changed.", dir, partition);
    println!("[frugal] In the other Linux, add this to /etc/grub.d/40_custom (below the lines already there), then run: sudo update-grub");
    println!();
    print!("{}", host_entry(&uuid, &dir));
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("setup") => setup(&args[1..]),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_that_are_safe_in_a_boot_script() {
        assert_eq!(folder("/moolux/").unwrap(), "moolux");
        assert_eq!(folder("os/moolux-7").unwrap(), "os/moolux-7");
        for bad in ["", "/", "../etc", "a//b", "a b", "x;reboot", "$HOME", "a\"b"] {
            assert!(folder(bad).is_err(), "{}", bad);
        }
    }

    #[test]
    fn the_uuid_as_blkid_writes_it() {
        let mut head = vec![0u8; 2048];
        assert_eq!(ext_uuid(&head), None);
        head[1080..1082].copy_from_slice(&[0x53, 0xEF]);
        head[1128..1144].copy_from_slice(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(ext_uuid(&head).unwrap(), "01234567-89ab-cdef-0001-020304050607");
        assert!(host_entry("u-1", "moolux").contains("configfile /moolux/boot/grub/grub.cfg"));
    }
}
