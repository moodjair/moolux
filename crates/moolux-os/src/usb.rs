//! `moolux usb-data`: use the rest of a live USB stick for persistent data.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use flate2::read::GzDecoder;

use crate::disk::{self, Mounted};
use crate::gpt::{self, SECTOR};
use crate::install;

/// Where the data partition always starts: 256 MiB. Writing a newer ISO over the stick
/// stays below this, so the data can be found again.
const DATA_START: u64 = 256 * 1024 * 1024 / SECTOR;

fn is_iso(device: &str) -> bool {
    disk::read_at(device, 32769, 5).as_deref() == Some(b"CD001")
}

pub(crate) fn is_data(device: &str, offset: u64) -> bool {
    disk::read_at(device, offset + 1024, 1024).is_some_and(|sb| {
        sb[56..58] == [0x53, 0xef] && sb[120..131] == *b"MOOPERSIST\0"
    })
}

/// The stick the live system was started from: a whole disk (not a CD drive) with our ISO.
fn find_stick() -> Result<String, String> {
    let found: Vec<String> = disk::block_devices()
        .into_iter()
        .filter(|d| {
            let name = d.trim_start_matches("/dev/");
            !name.starts_with("sr") && Path::new("/sys/block").join(name).is_dir() && is_iso(d)
        })
        .collect();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("no USB stick with MooLux found. Write the ISO as a disk image \
                   (in Rufus choose \"DD Image mode\")"
            .into()),
        many => Err(format!("more than one MooLux stick; name one: {}", many.join(" "))),
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (mut device, mut yes) = (None, false);
    for a in args {
        match a.as_str() {
            "--yes" => yes = true,
            d if d.starts_with("/dev/") => device = Some(d.to_string()),
            other => return Err(format!("unknown argument '{}'", other)),
        }
    }
    let device = match device {
        Some(d) if is_iso(&d) => d,
        Some(d) => return Err(format!("{} does not hold a MooLux ISO", d)),
        None => find_stick()?,
    };
    // Also refuses partitions, mounted disks and unusual sector sizes.
    install::check_unused(&device)?;
    if let Some(d) = disk::block_devices().into_iter().find(|d| is_data(d, 0)) {
        return Err(format!("persistent data already exists on {}", d));
    }

    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&device)
        .map_err(|e| format!("{}: {}", device, e))?;
    let size = disk::size_in_bytes(&file)?;
    // An older data filesystem at the usual place is reattached, never formatted.
    let found = is_data(&device, DATA_START * SECTOR);
    if found {
        println!("Existing MooLux data was found on {}; it will be kept.", device);
    } else {
        println!(
            "The free space of {} ({:.1} GB) will become the data partition.",
            device,
            size as f64 / 1e9
        );
    }
    if !yes && !install::typed_name(&device)? {
        return Err("cancelled; nothing was changed".into());
    }
    let image = if found { None } else { Some(install::part_file("data.ext4.gz")?) };

    let number = gpt::append(&mut file, size / SECTOR, DATA_START)?;
    file.sync_all().map_err(|e| e.to_string())?;
    disk::reread_partitions(&file)?;
    drop(file);
    let partition = disk::partition(&device, number);
    for _ in 0..50 {
        if Path::new(&partition).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    if let Some(image) = image {
        let mut out = fs::OpenOptions::new()
            .write(true)
            .open(&partition)
            .map_err(|e| format!("{}: {}", partition, e))?;
        io::copy(&mut GzDecoder::new(&image[..]), &mut out)
            .and_then(|_| out.flush())
            .and_then(|()| out.sync_all())
            .map_err(|e| format!("{}: {}", partition, e))?;
        drop(out);
        let mounted = Mounted::new(&partition, "/run/moolux/data", "ext4", 0)?;
        install::grow(&mounted.0, &partition)?;
        install::keep_settings(&mounted.0, false)?;
    }
    println!("moolux: {} is ready. Run: reboot", partition);
    Ok(())
}

/// Create a portable bootable Live-USB with an automatic persistent `/data` partition (`moolux live-usb`).
pub fn live_usb(args: &[String]) -> Result<(), String> {
    let mut device: Option<String> = None;
    let mut iso_path: Option<String> = None;
    let mut yes = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--yes" => yes = true,
            "--iso" => {
                i += 1;
                iso_path = Some(args.get(i).ok_or("--iso requires a path")?.clone());
            }
            d if d.starts_with("/dev/") => device = Some(d.to_string()),
            other => return Err(format!("unknown argument '{}'", other)),
        }
        i += 1;
    }
    let device = device.ok_or("usage: moolux live-usb /dev/sdX --iso MOOLUX.iso [--yes]")?;
    let iso_path = iso_path.ok_or("usage: moolux live-usb /dev/sdX --iso MOOLUX.iso [--yes]")?;
    install::check_unused(&device)?;
    if !is_iso(&iso_path) {
        return Err(format!("{}: not a bootable ISO9660 image", iso_path));
    }
    if !yes && !install::typed_name(&device)? {
        return Err("cancelled; nothing was changed".into());
    }

    println!("Writing {} to {}...", iso_path, device);
    let mut src = fs::File::open(&iso_path).map_err(|e| format!("{}: {}", iso_path, e))?;
    let mut dst = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&device)
        .map_err(|e| format!("{}: {}", device, e))?;
    io::copy(&mut src, &mut dst).map_err(|e| format!("write {}: {}", device, e))?;
    dst.flush().and_then(|()| dst.sync_all()).map_err(|e| e.to_string())?;
    disk::reread_partitions(&dst)?;
    drop(dst);

    run(&[device, "--yes".to_string()])
}
