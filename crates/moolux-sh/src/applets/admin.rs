//! The administration commands of other Linux systems: some done here, the rest pointing
//! to the MooLux command that does the job.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;

use moolux_health::swap;

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "sysctl" => sysctl(args),
        "mkswap" => mkswap(args),
        "swapon" => swapon(args),
        "swapoff" => swapoff(args),
        "fsck" | "e2fsck" | "fsck.ext4" => fsck(args),
        "mkfs" => Ok(instead(name, "moolux disk format DEVICE ext4|fat32 [LABEL] --yes")),
        "mkfs.ext4" => Ok(instead(name, "moolux disk format DEVICE ext4 [LABEL] --yes")),
        "mkfs.vfat" => Ok(instead(name, "moolux disk format DEVICE fat32 [LABEL] --yes")),
        "iptables" | "ip6tables" | "nft" => Ok(instead(name, "netctl firewall (status, on, allow PORT, ...)")),
        "iw" => Ok(instead(name, "wifi (status, scan, connect)")),
        "at" => Ok(instead(name, "service add NAME --at 02:00 -- COMMAND")),
        "crontab" => crontab(args),
        "fdisk" | "sfdisk" => fdisk(name, args),
        "wipefs" => wipefs(args),
        "blockdev" => blockdev(args),
        "partprobe" => partprobe(args),
        "losetup" => losetup(args),
        "cal" => cal(args),
        "ethtool" => ethtool(args),
        _ => return None,
    })
}

/// Never fail silently: say what does this job here.
fn instead(name: &str, what: &str) -> i32 {
    eprintln!("{}: not part of MooLux; use: {}", name, what);
    1
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

// ── sysctl ─────────────────────────────────────────────────────────

/// `net.ipv4.ip_forward` names a file below /proc/sys.
fn key_path(key: &str) -> Result<PathBuf, String> {
    // A key written with slashes keeps its dots (`net/ipv4/conf/eth0.100/...`).
    let relative = if key.contains('/') { key.to_string() } else { key.replace('.', "/") };
    if relative.split('/').any(|part| part.is_empty() || part == "..") {
        return Err(format!("invalid key '{}'", key));
    }
    Ok(Path::new("/proc/sys").join(relative))
}

fn show(key: &str, path: &Path, values_only: bool) -> io::Result<()> {
    for line in fs::read_to_string(path)?.trim_end_matches('\n').split('\n') {
        if values_only {
            println!("{}", line);
        } else {
            println!("{} = {}", key, line);
        }
    }
    Ok(())
}

fn every_key(dir: &Path, values_only: bool) {
    let mut entries: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            every_key(&path, values_only);
        } else if let Ok(rest) = path.strip_prefix("/proc/sys") {
            // Some can only be written; they are left out.
            let _ = show(&rest.to_string_lossy().replace('/', "."), &path, values_only);
        }
    }
}

fn write_key(key: &str, value: &str, quiet: bool) -> Result<(), String> {
    fs::write(key_path(key)?, format!("{}\n", value)).map_err(|e| format!("{}: {}", key, e))?;
    if !quiet {
        println!("{} = {}", key, value);
    }
    Ok(())
}

fn sysctl(args: &[String]) -> Res {
    let (mut all, mut values, mut quiet, mut write, mut load) = (false, false, false, false, false);
    let mut operands = Vec::new();
    for a in args {
        match a.as_str() {
            "-a" | "--all" => all = true,
            "-n" | "--values" => values = true,
            "-q" | "--quiet" => quiet = true,
            "-w" | "--write" => write = true,
            "-p" | "--load" => load = true,
            s if s.starts_with('-') => return Err(format!("unsupported option '{}'", s)),
            _ => operands.push(a.clone()),
        }
    }
    if all {
        every_key(Path::new("/proc/sys"), values);
        return Ok(0);
    }
    let mut rc = 0;
    if load {
        if operands.is_empty() {
            operands.push("/etc/sysctl.conf".into());
        }
        for file in &operands {
            let text = fs::read_to_string(file).map_err(|e| format!("{}: {}", file, e))?;
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', ';'])) {
                let done = match line.split_once('=') {
                    Some((k, v)) => write_key(k.trim(), v.trim(), quiet),
                    None => Err(format!("{}: not KEY = VALUE: {}", file, line)),
                };
                if let Err(e) = done {
                    eprintln!("sysctl: {}", e);
                    rc = 1;
                }
            }
        }
        return Ok(rc);
    }
    if operands.is_empty() {
        return Err("usage: sysctl [-anq] KEY...  |  sysctl [-w] KEY=VALUE...  |  sysctl -p [FILE]".into());
    }
    for op in &operands {
        let done = match op.split_once('=') {
            Some((k, v)) => write_key(k.trim(), v.trim(), quiet),
            None if write => Err(format!("'{}' must be of the form name=value", op)),
            None => key_path(op).and_then(|p| show(op, &p, values).map_err(|e| format!("{}: {}", op, e))),
        };
        if let Err(e) = done {
            eprintln!("sysctl: {}", e);
            rc = 1;
        }
    }
    Ok(rc)
}

// ── swap and filesystems ───────────────────────────────────────────

fn mkswap(args: &[String]) -> Res {
    let (mut label, mut device) = (String::new(), None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-L" => label = it.next().cloned().ok_or("-L needs a label")?,
            "-f" => {}
            s if s.starts_with('-') => return Err(format!("unsupported option '{}'", s)),
            _ => device = Some(a.clone()),
        }
    }
    let device = device.ok_or("usage: mkswap [-L LABEL] DEVICE-OR-FILE")?;
    let mounted = read("/proc/mounts").lines().any(|l| l.split(' ').next() == Some(device.as_str()));
    if mounted || read("/proc/swaps").lines().any(|l| l.split(' ').next() == Some(device.as_str())) {
        return Err(format!("{} is in use", device));
    }
    let mut f = File::open(&device).map_err(|e| format!("{}: {}", device, e))?;
    let size = io::Seek::seek(&mut f, io::SeekFrom::End(0)).map_err(|e| format!("{}: {}", device, e))?;
    if size < 40 * 1024 {
        return Err(format!("{}: too small for swap", device));
    }
    swap::mkswap(&device, size, &label)?;
    println!("Setting up swapspace version 1, size = {} KiB", size / 1024);
    Ok(0)
}

fn swapon(args: &[String]) -> Res {
    let mut priority = -1;
    let mut devices = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-s" | "--summary" | "--show" => {
                println!("{}", read("/proc/swaps"));
                return Ok(0);
            }
            "-p" | "--priority" => priority = it.next().and_then(|p| p.parse().ok()).ok_or("-p needs a number")?,
            s if s.starts_with('-') => return Err(format!("unsupported option '{}' (see also: moolux swap)", s)),
            _ => devices.push(a),
        }
    }
    if devices.is_empty() {
        println!("{}", read("/proc/swaps"));
    }
    for d in devices {
        swap::swapon(d, priority)?;
    }
    Ok(0)
}

fn swapoff(args: &[String]) -> Res {
    let all = args.iter().any(|a| a == "-a");
    let devices: Vec<String> = if all {
        read("/proc/swaps").lines().skip(1).filter_map(|l| l.split_whitespace().next().map(String::from)).collect()
    } else {
        args.to_vec()
    };
    if devices.is_empty() && !all {
        return Err("usage: swapoff -a | DEVICE...".into());
    }
    for d in &devices {
        swap::swapoff(d)?;
    }
    Ok(0)
}

fn fsck(args: &[String]) -> Res {
    // Repair options mean nothing: `moolux fsck` only reads.
    let status = Command::new("/bin/moolux")
        .arg("fsck")
        .args(args.iter().filter(|a| !a.starts_with('-')))
        .status()
        .map_err(|e| format!("/bin/moolux: {}", e))?;
    Ok(status.code().unwrap_or(1))
}

fn crontab(args: &[String]) -> Res {
    if args.iter().any(|a| a == "-l") {
        // As `service`: under the name `svc` the same program knows no `timers`.
        let status = Command::new("/bin/service").arg("timers").status().map_err(|e| format!("/bin/service: {}", e))?;
        return Ok(status.code().unwrap_or(1));
    }
    Ok(instead("crontab", "service add NAME --cron 'M H DOM MON DOW' -- COMMAND (list: service timers)"))
}

// ── disks (reading only) ───────────────────────────────────────────

/// Whole disks as the kernel lists them: name and size in 512-byte sectors.
fn disks() -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = fs::read_dir("/sys/block")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .map(|n| {
            let size = read(format!("/sys/block/{}/size", n)).parse().unwrap_or(0);
            (n, size)
        })
        .filter(|(n, size)| *size > 0 && !["ram", "loop", "zram"].iter().any(|p| n.starts_with(p)))
        .collect();
    out.sort();
    out
}

/// Partitions of a disk: name, first sector, sectors.
fn partitions(disk: &str) -> Vec<(String, u64, u64)> {
    let mut out: Vec<(String, u64, u64)> = fs::read_dir(format!("/sys/block/{}", disk))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("partition").exists())
        .map(|p| {
            let number = |f: &str| read(p.join(f)).parse().unwrap_or(0);
            (p.file_name().unwrap_or_default().to_string_lossy().into_owned(), number("start"), number("size"))
        })
        .collect();
    out.sort_by_key(|p| p.1);
    out
}

fn fdisk(name: &str, args: &[String]) -> Res {
    if !args.iter().any(|a| a == "-l" || a == "--list") {
        return Ok(instead(name, "moolux disk format DEVICE ext4|fat32 --yes (only listing with -l here)"));
    }
    let wanted: Vec<&str> = args.iter().filter(|a| !a.starts_with('-')).map(|a| a.trim_start_matches("/dev/")).collect();
    let mut found = false;
    for (disk, sectors) in disks() {
        if !wanted.is_empty() && !wanted.contains(&disk.as_str()) {
            continue;
        }
        found = true;
        println!("Disk /dev/{}: {}, {} bytes, {} sectors", disk, crate::cmds::format_bytes(sectors * 512), sectors * 512, sectors);
        let parts = partitions(&disk);
        if !parts.is_empty() {
            println!("{:<16} {:>12} {:>12} {:>12} {:>8}", "Device", "Start", "End", "Sectors", "Size");
            for (part, start, size) in parts {
                let end = start + size.saturating_sub(1);
                println!("{:<16} {:>12} {:>12} {:>12} {:>8}", format!("/dev/{}", part), start, end, size, crate::cmds::format_bytes(size * 512));
            }
        }
        println!();
    }
    Ok(i32::from(!found && !wanted.is_empty()))
}

fn wipefs(args: &[String]) -> Res {
    if args.iter().any(|a| a.starts_with('-') && a != "-n") || args.iter().all(|a| a.starts_with('-')) {
        return Ok(instead("wipefs", "moolux disk format DEVICE ext4|fat32 --yes (wipefs DEVICE only shows)"));
    }
    let status = Command::new("/bin/blkid")
        .args(args.iter().filter(|a| !a.starts_with('-')))
        .status()
        .map_err(|e| format!("/bin/blkid: {}", e))?;
    Ok(status.code().unwrap_or(1))
}

fn open_device(path: &str) -> Result<File, String> {
    File::open(path).map_err(|e| format!("{}: {}", path, e))
}

fn blockdev(args: &[String]) -> Res {
    let [what, device] = args else {
        return Err("usage: blockdev --getsize64|--getsize|--getsz|--getss|--getro DEVICE".into());
    };
    let name = fs::canonicalize(device).map_err(|e| format!("{}: {}", device, e))?;
    let name = name.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let sys = PathBuf::from("/sys/class/block").join(&name);
    if !sys.exists() {
        return Err(format!("{}: not a block device", device));
    }
    let sectors: u64 = read(sys.join("size")).parse().unwrap_or(0);
    match what.as_str() {
        "--getsize64" => println!("{}", sectors * 512),
        "--getsize" | "--getsz" => println!("{}", sectors),
        "--getss" => {
            // A partition has no queue of its own: it is its disk's.
            let mut size = read(sys.join("queue/logical_block_size"));
            if size.is_empty() {
                size = read(sys.join("../queue/logical_block_size"));
            }
            println!("{}", size);
        }
        "--getro" => println!("{}", read(sys.join("ro"))),
        other => return Err(format!("unsupported option '{}'", other)),
    }
    Ok(0)
}

fn partprobe(args: &[String]) -> Res {
    /// _IO(0x12, 95): read the partition table again.
    const BLKRRPART: u64 = 0x125f;
    let mut devices: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
    let all = devices.is_empty();
    if all {
        devices = disks().into_iter().map(|d| format!("/dev/{}", d.0)).collect();
    }
    let mut rc = 0;
    for d in devices {
        let f = open_device(&d)?;
        // SAFETY: BLKRRPART takes no argument.
        if unsafe { libc::ioctl(f.as_raw_fd(), BLKRRPART as _) } != 0 && !all {
            eprintln!("partprobe: {}: {}", d, io::Error::last_os_error());
            rc = 1;
        }
    }
    Ok(rc)
}

fn losetup(args: &[String]) -> Res {
    if args.iter().any(|a| a != "-a" && a != "-l" && a != "--list") {
        return Ok(instead("losetup", "mount -o loop IMAGE DIR (losetup only lists here)"));
    }
    let mut names: Vec<String> = fs::read_dir("/sys/block")
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("loop"))
        .collect();
    names.sort();
    for n in names {
        let file = read(format!("/sys/block/{}/loop/backing_file", n));
        if !file.is_empty() {
            println!("/dev/{}: ({})", n, file);
        }
    }
    Ok(0)
}

// ── cal and ethtool ────────────────────────────────────────────────

fn leap(year: i64) -> bool {
    year % 4 == 0 && year % 100 != 0 || year % 400 == 0
}

/// The weekday (0 = Sunday) a month begins on, and its length. Gregorian throughout.
fn month_shape(year: i64, month: u32) -> (u32, u32) {
    let days = [31, 28 + leap(year) as u32, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let y = year - 1;
    let before: u32 = days[..month as usize - 1].iter().sum();
    let first = (y + y / 4 - y / 100 + y / 400 + before as i64 + 1).rem_euclid(7);
    (first as u32, days[month as usize - 1])
}

/// A month as eight lines of twenty columns.
fn month_lines(year: i64, month: u32, with_year: bool) -> Vec<String> {
    const NAMES: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    let title = if with_year { format!("{} {}", NAMES[month as usize - 1], year) } else { NAMES[month as usize - 1].into() };
    let (first, length) = month_shape(year, month);
    let mut lines = vec![format!("{:^20}", title), "Su Mo Tu We Th Fr Sa".to_string()];
    let mut week: Vec<String> = vec!["  ".into(); first as usize];
    for day in 1..=length {
        week.push(format!("{:>2}", day));
        if week.len() == 7 {
            lines.push(week.join(" "));
            week.clear();
        }
    }
    if !week.is_empty() {
        lines.push(week.join(" "));
    }
    lines.resize(8, String::new());
    lines.iter().map(|l| format!("{:<20}", l)).collect()
}

fn cal(args: &[String]) -> Res {
    // SAFETY: time(2) with a null pointer only returns the time.
    let now = super::datecmd::local_tm(unsafe { libc::time(std::ptr::null_mut()) } as i64);
    let number = |s: &str, what: &str, max: i64| {
        s.parse::<i64>().ok().filter(|n| (1..=max).contains(n)).ok_or_else(|| format!("illegal {} value: '{}'", what, s))
    };
    let (month, year) = match args {
        [] => (Some(now.tm_mon as u32 + 1), now.tm_year as i64 + 1900),
        [y] if y == "-y" => (None, now.tm_year as i64 + 1900),
        [y] => (None, number(y, "year", 9999)?),
        [m, y] => (Some(number(m, "month", 12)? as u32), number(y, "year", 9999)?),
        _ => return Err("usage: cal [[MONTH] YEAR]".into()),
    };
    match month {
        Some(m) => {
            for line in month_lines(year, m, true) {
                println!("{}", line.trim_end());
            }
        }
        None => {
            println!("{:^66}", year);
            for quarter in 0..4 {
                let months: Vec<_> = (1..=3).map(|i| month_lines(year, quarter * 3 + i, false)).collect();
                for row in 0..8 {
                    let line = format!("{}   {}   {}", months[0][row], months[1][row], months[2][row]);
                    println!("{}", line.trim_end());
                }
            }
        }
    }
    Ok(0)
}

fn ethtool(args: &[String]) -> Res {
    let [iface] = args else {
        return Err("usage: ethtool INTERFACE (shows speed and link; settings: netctl)".into());
    };
    let sys = PathBuf::from("/sys/class/net").join(iface);
    if iface.starts_with('-') || iface.contains('/') || !sys.exists() {
        return Err(format!("{}: no such interface", iface));
    }
    let known = |s: String| if s.is_empty() || s == "-1" { "Unknown!".to_string() } else { s };
    let speed = known(read(sys.join("speed")));
    let duplex = known(read(sys.join("duplex")));
    println!("Settings for {}:", iface);
    println!("\tSpeed: {}{}", speed, if speed == "Unknown!" { "" } else { "Mb/s" });
    println!("\tDuplex: {}{}", duplex[..1].to_ascii_uppercase(), &duplex[1..]);
    println!("\tLink detected: {}", if read(sys.join("carrier")) == "1" { "yes" } else { "no" });
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_shapes() {
        assert_eq!(month_shape(2026, 1), (4, 31));
        assert_eq!(month_shape(2024, 2), (4, 29));
        assert_eq!(month_shape(2000, 3), (3, 31));
        assert_eq!(month_lines(2026, 2, true)[2], " 1  2  3  4  5  6  7");
    }

    #[test]
    fn sysctl_keys_stay_below_proc_sys() {
        assert_eq!(key_path("net.ipv4.ip_forward").unwrap(), Path::new("/proc/sys/net/ipv4/ip_forward"));
        assert!(key_path("../etc/passwd").is_err());
        assert!(key_path("a/../../etc").is_err());
    }
}
