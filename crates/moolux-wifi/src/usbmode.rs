//! Many Realtek USB adapters first pose as a CD holding Windows drivers (0bda:1a2b).
//! Ejecting that "CD" makes the device come back as a wireless adapter.

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub const DRIVER_CD: (&str, &str) = ("0bda", "1a2b");

const SG_IO: libc::c_ulong = 0x2285;
const SG_DXFER_NONE: i32 = -1;

/// The kernel's sg_io_hdr, to send a SCSI command as it is.
#[repr(C)]
struct SgIo {
    interface_id: i32,
    dxfer_direction: i32,
    cmd_len: u8,
    mx_sb_len: u8,
    iovec_count: u16,
    dxfer_len: u32,
    dxferp: *mut u8,
    cmdp: *const u8,
    sbp: *mut u8,
    timeout: u32,
    flags: u32,
    pack_id: i32,
    usr_ptr: *mut u8,
    status: u8,
    masked_status: u8,
    msg_status: u8,
    sb_len_wr: u8,
    host_status: u16,
    driver_status: u16,
    resid: i32,
    duration: u32,
    info: u32,
}

fn command(fd: i32, cdb: &[u8; 6]) -> bool {
    let mut sense = [0u8; 32];
    // SAFETY: an all-zero header is valid; the pointers stay alive during the call.
    let mut io: SgIo = unsafe { std::mem::zeroed() };
    io.interface_id = 'S' as i32;
    io.dxfer_direction = SG_DXFER_NONE;
    io.cmd_len = cdb.len() as u8;
    io.cmdp = cdb.as_ptr();
    io.sbp = sense.as_mut_ptr();
    io.mx_sb_len = sense.len() as u8;
    io.timeout = 10_000;
    // SAFETY: SG_IO reads and writes the header given.
    let sent = unsafe { libc::ioctl(fd, SG_IO as _, &mut io) } == 0;
    sent && io.status == 0 && io.host_status == 0
}

fn belongs_to(block: &Path, id: (&str, &str)) -> bool {
    // Walk up from the drive to the USB device that carries it.
    let Ok(mut dir) = fs::canonicalize(block.join("device")) else {
        return false;
    };
    let read = |p: &Path| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    while dir.pop() {
        if dir.join("idVendor").exists() {
            return read(&dir.join("idVendor")) == id.0 && read(&dir.join("idProduct")) == id.1;
        }
    }
    false
}

/// Eject every drive of the given USB device. Returns true if one was told to.
/// Kernels that list the device as one to ignore (as the Alpine lts kernel does for
/// 0bda:1a2b) make no drive of it: then the same commands go over USB directly.
pub fn eject(id: (&str, &str)) -> bool {
    eject_drives(id) || eject_over_usb(id)
}

fn eject_drives(id: (&str, &str)) -> bool {
    let Ok(blocks) = fs::read_dir("/sys/class/block") else {
        return false;
    };
    let mut found = false;
    for entry in blocks.flatten() {
        if !belongs_to(&entry.path(), id) {
            continue;
        }
        let device = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(Path::new("/dev").join(entry.file_name()));
        match device {
            Ok(d) => {
                // Allow removal, then "stop unit and eject". The device may vanish before
                // it answers, so a failed second command is not conclusive.
                command(d.as_raw_fd(), &[0x1e, 0, 0, 0, 0, 0]);
                command(d.as_raw_fd(), &[0x1b, 0, 0, 0, 0x02, 0]);
                found = true;
            }
            Err(e) => eprintln!("wifi: cannot open the driver CD: {}", e),
        }
    }
    found
}

// From <linux/usbdevice_fs.h>, x86_64: _IOR('U', 15, u32), _IOR('U', 16, u32) and
// _IOWR('U', 2, struct usbdevfs_bulktransfer), which is 24 bytes there.
const USBDEVFS_CLAIMINTERFACE: libc::c_ulong = 0x8004_550f;
const USBDEVFS_RELEASEINTERFACE: libc::c_ulong = 0x8004_5510;
const USBDEVFS_BULK: libc::c_ulong = 0xc018_5502;

#[repr(C)]
struct BulkTransfer {
    ep: u32,
    len: u32,
    timeout: u32,
    data: *mut u8,
}

/// A USB Mass Storage "command block wrapper" carrying a 6-byte SCSI command that moves no
/// data, for logical unit `lun`.
fn command_block(tag: u32, lun: u8, cdb: &[u8; 6]) -> [u8; 31] {
    let mut cbw = [0u8; 31];
    cbw[..4].copy_from_slice(b"USBC");
    cbw[4..8].copy_from_slice(&tag.to_le_bytes());
    // Data length 0 and direction flags 0 (bytes 8..13).
    cbw[13] = lun;
    cbw[14] = cdb.len() as u8;
    cbw[15..21].copy_from_slice(cdb);
    cbw
}

/// The device's interface 0 with its bulk endpoints (out, in), from sysfs.
fn bulk_endpoints(interface: &Path) -> Option<(u8, u8)> {
    let read = |p: &Path| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let (mut out, mut inp) = (None, None);
    for entry in fs::read_dir(interface).ok()?.flatten() {
        let dir = entry.path();
        if !entry.file_name().to_string_lossy().starts_with("ep_") || read(&dir.join("type")) != "Bulk" {
            continue;
        }
        let address = u8::from_str_radix(&read(&dir.join("bEndpointAddress")), 16).ok()?;
        match read(&dir.join("direction")).as_str() {
            "out" => out = Some(address),
            "in" => inp = Some(address),
            _ => {}
        }
    }
    Some((out?, inp?))
}

fn bulk(fd: i32, ep: u8, buffer: &mut [u8]) -> bool {
    let mut transfer = BulkTransfer { ep: ep.into(), len: buffer.len() as u32, timeout: 3000, data: buffer.as_mut_ptr() };
    // SAFETY: the buffer outlives the call and its length is given.
    unsafe { libc::ioctl(fd, USBDEVFS_BULK as _, &mut transfer) >= 0 }
}

/// Send "allow removal" and "eject" to the device itself, through /dev/bus/usb, as
/// usb_modeswitch's StandardEject does. Only when no driver holds its interface.
fn eject_over_usb(id: (&str, &str)) -> bool {
    let Ok(devices) = fs::read_dir("/sys/bus/usb/devices") else { return false };
    let read = |p: &Path| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let mut found = false;
    for entry in devices.flatten() {
        let dir = entry.path();
        if read(&dir.join("idVendor")) != id.0 || read(&dir.join("idProduct")) != id.1 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let interface = dir.join(format!("{}:1.0", name));
        if interface.join("driver").exists() {
            continue;
        }
        let (Some((out, inp)), Ok(bus), Ok(dev)) = (bulk_endpoints(&interface), read(&dir.join("busnum")).parse::<u32>(), read(&dir.join("devnum")).parse::<u32>()) else {
            continue;
        };
        let Ok(file) = fs::OpenOptions::new().read(true).write(true).open(format!("/dev/bus/usb/{:03}/{:03}", bus, dev)) else {
            continue;
        };
        let fd = file.as_raw_fd();
        let zero: libc::c_uint = 0;
        // SAFETY: the ioctl reads one unsigned int, the interface number.
        if unsafe { libc::ioctl(fd, USBDEVFS_CLAIMINTERFACE as _, &zero) } < 0 {
            eprintln!("wifi: cannot claim USB device {}: {}", name, std::io::Error::last_os_error());
            continue;
        }
        for (tag, cdb) in [(1u32, [0x1eu8, 0, 0, 0, 0, 0]), (2, [0x1b, 0, 0, 0, 0x02, 0])] {
            let mut cbw = command_block(tag, 0, &cdb);
            if !bulk(fd, out, &mut cbw) {
                break;
            }
            // The status; the device may already be gone after the eject.
            let mut csw = [0u8; 13];
            let _ = bulk(fd, inp, &mut csw);
        }
        // SAFETY: as above.
        unsafe { libc::ioctl(fd, USBDEVFS_RELEASEINTERFACE as _, &zero) };
        eprintln!("wifi: told USB device {} ({}:{}) to leave its CD mode", name, id.0, id.1);
        found = true;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_block_as_usb_modeswitch_sends_it() {
        let cbw = command_block(2, 0, &[0x1b, 0, 0, 0, 0x02, 0]);
        // "USBC", tag 2, no data, LUN 0, a 6-byte command: START STOP UNIT, eject.
        let mut expected = [0u8; 31];
        expected[..15].copy_from_slice(&[0x55, 0x53, 0x42, 0x43, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6]);
        expected[15..21].copy_from_slice(&[0x1b, 0, 0, 0, 0x02, 0]);
        assert_eq!(cbw, expected);
    }

    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        // _IOC(dir, 'U', nr, size): dir << 30 | size << 16 | 'U' << 8 | nr.
        let ioc = |dir: libc::c_ulong, nr: libc::c_ulong, size: usize| dir << 30 | (size as libc::c_ulong) << 16 | 0x55 << 8 | nr;
        assert_eq!(std::mem::size_of::<BulkTransfer>(), 24);
        assert_eq!(USBDEVFS_BULK, ioc(3, 2, std::mem::size_of::<BulkTransfer>()));
        assert_eq!(USBDEVFS_CLAIMINTERFACE, ioc(2, 15, 4));
        assert_eq!(USBDEVFS_RELEASEINTERFACE, ioc(2, 16, 4));
    }

    #[test]
    fn bulk_endpoints_come_from_sysfs() {
        let dir = std::env::temp_dir().join(format!("usbmode-{}", std::process::id()));
        for (ep, kind, direction, address) in [("ep_0b", "Bulk", "out", "0b"), ("ep_8a", "Bulk", "in", "8a"), ("ep_81", "Interrupt", "in", "81")] {
            fs::create_dir_all(dir.join(ep)).unwrap();
            fs::write(dir.join(ep).join("type"), format!("{}\n", kind)).unwrap();
            fs::write(dir.join(ep).join("direction"), format!("{}\n", direction)).unwrap();
            fs::write(dir.join(ep).join("bEndpointAddress"), format!("{}\n", address)).unwrap();
        }
        assert_eq!(bulk_endpoints(&dir), Some((0x0b, 0x8a)));
        let _ = fs::remove_dir_all(&dir);
    }
}
