//! Pure-Rust USB MTP (Media Transfer Protocol) client via `/dev/bus/usb/*` bulk ioctls.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::Path;

const USBDEVFS_BULK: libc::c_ulong = 0xc018_5502;
const USBDEVFS_CLAIMINTERFACE: libc::c_ulong = 0x8004_550f;
const USBDEVFS_RELEASEINTERFACE: libc::c_ulong = 0x8004_5510;

const PTP_KIND_CMD: u16 = 1;
const PTP_KIND_DATA: u16 = 2;
const PTP_KIND_RESP: u16 = 3;

const PTP_OP_OPEN_SESSION: u16 = 0x1002;
const PTP_OP_CLOSE_SESSION: u16 = 0x1003;
const PTP_OP_GET_STORAGE_IDS: u16 = 0x1004;
const PTP_OP_GET_OBJECT_HANDLES: u16 = 0x1007;
const PTP_OP_GET_OBJECT_INFO: u16 = 0x1008;
const PTP_OP_GET_OBJECT: u16 = 0x1009;
const PTP_OP_SEND_OBJECT_INFO: u16 = 0x100c;
const PTP_OP_SEND_OBJECT: u16 = 0x100d;
const PTP_RC_OK: u16 = 0x2001;
const PTP_RC_SESSION_ALREADY_OPEN: u16 = 0x201e;

#[repr(C)]
struct UsbdevfsBulkTransfer {
    ep: libc::c_uint,
    len: libc::c_uint,
    timeout: libc::c_uint,
    data: *mut libc::c_void,
}

#[derive(Debug, Clone)]
pub struct MtpDevice {
    pub bus: u8,
    pub dev: u8,
    pub dev_path: String,
    pub product: String,
    pub iface: u8,
    pub ep_in: u8,
    pub ep_out: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    pub storage_id: u32,
    pub format: u16,
    pub size: u32,
    pub parent: u32,
    pub name: String,
}

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("list") => {
            let devs = discover_devices();
            if devs.is_empty() {
                println!("No USB MTP devices found.");
            } else {
                for d in devs {
                    println!(
                        "{} (bus {:03} dev {:03}, iface {}, in=0x{:02x}, out=0x{:02x}): {}",
                        d.dev_path, d.bus, d.dev, d.iface, d.ep_in, d.ep_out, d.product
                    );
                }
            }
            Ok(())
        }
        Some("ls") => {
            let parent = args
                .get(1)
                .and_then(|s| parse_u32(s).ok())
                .unwrap_or(0xffff_ffff);
            let dev = first_device()?;
            let mut sess = Session::open(&dev)?;
            let storages = sess.get_storage_ids()?;
            for sid in storages {
                let handles = sess.get_object_handles(sid, parent)?;
                for h in handles {
                    if let Ok(info) = sess.get_object_info(h) {
                        let kind = if info.format == 0x3001 { "dir " } else { "file" };
                        println!("0x{:08x}  {}  {:>10}  {}", h, kind, info.size, info.name);
                    }
                }
            }
            Ok(())
        }
        Some("get") => {
            if args.len() < 3 {
                return Err("usage: moolux mtp get HANDLE DEST".into());
            }
            let handle = parse_u32(&args[1])?;
            let dev = first_device()?;
            let mut sess = Session::open(&dev)?;
            let data = sess.get_object(handle)?;
            fs::write(&args[2], &data).map_err(|e| format!("{}: {}", args[2], e))?;
            println!("saved {} bytes to {}", data.len(), args[2]);
            Ok(())
        }
        Some("put") => {
            if args.len() < 2 {
                return Err("usage: moolux mtp put SRC [PARENT_HANDLE]".into());
            }
            let src = Path::new(&args[1]);
            let data = fs::read(src).map_err(|e| format!("{}: {}", src.display(), e))?;
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .ok_or("invalid source filename")?;
            let parent = args.get(2).and_then(|s| parse_u32(s).ok()).unwrap_or(0);
            let dev = first_device()?;
            let mut sess = Session::open(&dev)?;
            let sid = *sess.get_storage_ids()?.first().ok_or("no MTP storage found")?;
            let handle = sess.send_object(sid, parent, &name, &data)?;
            println!("uploaded {} ({} bytes) as handle 0x{:08x}", name, data.len(), handle);
            Ok(())
        }
        _ => Err("usage: moolux mtp <list | ls [PARENT] | get HANDLE DEST | put SRC [PARENT]>".into()),
    }
}

fn parse_u32(s: &str) -> Result<u32, String> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).map_err(|_| format!("invalid hex '{}'", s))
    } else {
        s.parse::<u32>().map_err(|_| format!("invalid id '{}'", s))
    }
}

fn first_device() -> Result<MtpDevice, String> {
    discover_devices()
        .into_iter()
        .next()
        .ok_or_else(|| "no USB MTP device connected".to_string())
}

/// Discover USB devices exposing a PTP/MTP bulk interface via `/sys/bus/usb/devices/*`.
pub fn discover_devices() -> Vec<MtpDevice> {
    let Ok(rd) = fs::read_dir("/sys/bus/usb/devices") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(bus_s) = fs::read_to_string(p.join("busnum")) else {
            continue;
        };
        let Ok(dev_s) = fs::read_to_string(p.join("devnum")) else {
            continue;
        };
        let (Ok(bus), Ok(dev)) = (bus_s.trim().parse::<u8>(), dev_s.trim().parse::<u8>()) else {
            continue;
        };
        let Ok(desc) = fs::read(p.join("descriptors")) else {
            continue;
        };
        let Some((iface, ep_in, ep_out)) = find_mtp_endpoints(&desc) else {
            continue;
        };
        let mfg = fs::read_to_string(p.join("manufacturer")).unwrap_or_default();
        let prod = fs::read_to_string(p.join("product")).unwrap_or_default();
        let label = format!("{} {}", mfg.trim(), prod.trim()).trim().to_string();
        out.push(MtpDevice {
            bus,
            dev,
            dev_path: format!("/dev/bus/usb/{:03}/{:03}", bus, dev),
            product: if label.is_empty() { "USB MTP Device".into() } else { label },
            iface,
            ep_in,
            ep_out,
        });
    }
    out
}

/// Parse raw USB descriptor bytes to locate an MTP/PTP interface (`bInterfaceClass == 6` or `0xff` with 2 bulk endpoints).
pub fn find_mtp_endpoints(desc: &[u8]) -> Option<(u8, u8, u8)> {
    let mut pos = 0usize;
    let mut cur_iface: Option<u8> = None;
    let mut ep_in = None;
    let mut ep_out = None;

    while pos + 2 <= desc.len() {
        let len = desc[pos] as usize;
        if len < 2 || pos + len > desc.len() {
            break;
        }
        let dtype = desc[pos + 1];
        if dtype == 4 && len >= 9 {
            // Interface descriptor
            if let (Some(iface), Some(ein), Some(eout)) = (cur_iface, ep_in, ep_out) {
                return Some((iface, ein, eout));
            }
            let iclass = desc[pos + 5];
            let isub = desc[pos + 6];
            let iproto = desc[pos + 7];
            let is_ptp = iclass == 6 && isub == 1 && iproto == 1;
            let is_vendor_mtp = iclass == 0xff && isub == 0xff && iproto == 0x00;
            if is_ptp || is_vendor_mtp {
                cur_iface = Some(desc[pos + 2]);
            } else {
                cur_iface = None;
            }
            ep_in = None;
            ep_out = None;
        } else if dtype == 5 && len >= 7 && cur_iface.is_some() {
            // Endpoint descriptor: Bulk == 2
            let addr = desc[pos + 2];
            let attrs = desc[pos + 3];
            if (attrs & 0x03) == 2 {
                if (addr & 0x80) != 0 {
                    ep_in.get_or_insert(addr);
                } else {
                    ep_out.get_or_insert(addr);
                }
            }
        }
        pos += len;
    }
    if let (Some(iface), Some(ein), Some(eout)) = (cur_iface, ep_in, ep_out) {
        Some((iface, ein, eout))
    } else {
        None
    }
}

struct Session {
    file: File,
    iface: u8,
    ep_in: u8,
    ep_out: u8,
    tx_id: u32,
}

impl Session {
    fn open(dev: &MtpDevice) -> Result<Self, String> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&dev.dev_path)
            .map_err(|e| format!("{}: {}", dev.dev_path, e))?;
        let iface_arg: libc::c_uint = dev.iface as libc::c_uint;
        // SAFETY: USBDEVFS_CLAIMINTERFACE takes a pointer to an interface number.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), USBDEVFS_CLAIMINTERFACE as _, &iface_arg) };
        if rc < 0 {
            return Err(format!(
                "claim interface {}: {}",
                dev.iface,
                std::io::Error::last_os_error()
            ));
        }
        let mut s = Self {
            file,
            iface: dev.iface,
            ep_in: dev.ep_in,
            ep_out: dev.ep_out,
            tx_id: 1,
        };
        let (code, _) = s.cmd(PTP_OP_OPEN_SESSION, &[1], None)?;
        if code != PTP_RC_OK && code != PTP_RC_SESSION_ALREADY_OPEN {
            return Err(format!("MTP OpenSession failed: 0x{:04x}", code));
        }
        Ok(s)
    }

    fn bulk_out(&self, data: &[u8]) -> Result<(), String> {
        let mut buf = data.to_vec();
        let mut xfer = UsbdevfsBulkTransfer {
            ep: self.ep_out as libc::c_uint,
            len: buf.len() as libc::c_uint,
            timeout: 5000,
            data: buf.as_mut_ptr() as *mut libc::c_void,
        };
        // SAFETY: xfer points to valid mutable buffer for duration of ioctl.
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_BULK as _, &mut xfer) };
        if rc < 0 {
            return Err(format!("USB bulk out: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn bulk_in(&self, max_len: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; max_len];
        let mut xfer = UsbdevfsBulkTransfer {
            ep: self.ep_in as libc::c_uint,
            len: buf.len() as libc::c_uint,
            timeout: 5000,
            data: buf.as_mut_ptr() as *mut libc::c_void,
        };
        // SAFETY: xfer points to valid mutable buffer for duration of ioctl.
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_BULK as _, &mut xfer) };
        if rc < 0 {
            return Err(format!("USB bulk in: {}", std::io::Error::last_os_error()));
        }
        buf.truncate(rc as usize);
        Ok(buf)
    }

    fn cmd(&mut self, op: u16, params: &[u32], send_data: Option<&[u8]>) -> Result<(u16, Vec<u8>), String> {
        let tx = self.tx_id;
        self.tx_id = self.tx_id.wrapping_add(1).max(1);
        let pkt = encode_container(PTP_KIND_CMD, op, tx, params, &[]);
        self.bulk_out(&pkt)?;
        if let Some(payload) = send_data {
            let dpkt = encode_container(PTP_KIND_DATA, op, tx, &[], payload);
            self.bulk_out(&dpkt)?;
        }
        let mut data_out = Vec::new();
        loop {
            let chunk = self.bulk_in(16384)?;
            let (kind, code, _, body) = decode_container_header(&chunk)?;
            if kind == PTP_KIND_DATA {
                data_out.extend_from_slice(body);
                let total_expected = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as usize;
                while data_out.len() + 12 < total_expected {
                    let more = self.bulk_in(65536)?;
                    if more.is_empty() {
                        break;
                    }
                    data_out.extend_from_slice(&more);
                }
            } else if kind == PTP_KIND_RESP {
                return Ok((code, data_out));
            } else {
                return Err(format!("unexpected MTP container kind {}", kind));
            }
        }
    }

    fn get_storage_ids(&mut self) -> Result<Vec<u32>, String> {
        let (code, data) = self.cmd(PTP_OP_GET_STORAGE_IDS, &[], None)?;
        if code != PTP_RC_OK {
            return Err(format!("GetStorageIDs failed: 0x{:04x}", code));
        }
        Ok(decode_u32_array(&data))
    }

    fn get_object_handles(&mut self, storage_id: u32, parent: u32) -> Result<Vec<u32>, String> {
        let (code, data) = self.cmd(PTP_OP_GET_OBJECT_HANDLES, &[storage_id, 0, parent], None)?;
        if code != PTP_RC_OK {
            return Err(format!("GetObjectHandles failed: 0x{:04x}", code));
        }
        Ok(decode_u32_array(&data))
    }

    fn get_object_info(&mut self, handle: u32) -> Result<ObjectInfo, String> {
        let (code, data) = self.cmd(PTP_OP_GET_OBJECT_INFO, &[handle], None)?;
        if code != PTP_RC_OK {
            return Err(format!("GetObjectInfo failed: 0x{:04x}", code));
        }
        parse_object_info(&data)
    }

    fn get_object(&mut self, handle: u32) -> Result<Vec<u8>, String> {
        let (code, data) = self.cmd(PTP_OP_GET_OBJECT, &[handle], None)?;
        if code != PTP_RC_OK {
            return Err(format!("GetObject failed: 0x{:04x}", code));
        }
        Ok(data)
    }

    fn send_object(&mut self, storage_id: u32, parent: u32, name: &str, data: &[u8]) -> Result<u32, String> {
        let mut info = vec![0u8; 52];
        info[0..4].copy_from_slice(&storage_id.to_le_bytes());
        info[4..6].copy_from_slice(&0x3000u16.to_le_bytes()); // Undefined/generic file
        info[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        info[38..42].copy_from_slice(&parent.to_le_bytes());
        // Filename as PTP string (u8 char count + UTF-16LE + NUL)
        let utf16: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        info.push(utf16.len().min(255) as u8);
        for c in utf16.iter().take(255) {
            info.extend_from_slice(&c.to_le_bytes());
        }
        info.extend_from_slice(&[0u8; 3]); // capture/mod date + keywords empty

        let (code, _) = self.cmd(PTP_OP_SEND_OBJECT_INFO, &[storage_id, parent], Some(&info))?;
        if code != PTP_RC_OK {
            return Err(format!("SendObjectInfo failed: 0x{:04x}", code));
        }
        let (code2, _) = self.cmd(PTP_OP_SEND_OBJECT, &[], Some(data))?;
        if code2 != PTP_RC_OK {
            return Err(format!("SendObject failed: 0x{:04x}", code2));
        }
        Ok(0)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.cmd(PTP_OP_CLOSE_SESSION, &[], None);
        let iface_arg: libc::c_uint = self.iface as libc::c_uint;
        // SAFETY: releasing claimed USB interface.
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), USBDEVFS_RELEASEINTERFACE as _, &iface_arg);
        }
        let _ = Read::bytes(&self.file);
    }
}

pub fn encode_container(kind: u16, code: u16, tx_id: u32, params: &[u32], payload: &[u8]) -> Vec<u8> {
    let total_len = (12 + params.len() * 4 + payload.len()) as u32;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&tx_id.to_le_bytes());
    for &p in params {
        out.extend_from_slice(&p.to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

pub fn decode_container_header(pkt: &[u8]) -> Result<(u16, u16, u32, &[u8]), String> {
    if pkt.len() < 12 {
        return Err("truncated MTP container".into());
    }
    let kind = u16::from_le_bytes([pkt[4], pkt[5]]);
    let code = u16::from_le_bytes([pkt[6], pkt[7]]);
    let tx_id = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
    Ok((kind, code, tx_id, &pkt[12..]))
}

fn decode_u32_array(data: &[u8]) -> Vec<u32> {
    if data.len() < 4 {
        return Vec::new();
    }
    let count = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    data[4..]
        .chunks_exact(4)
        .take(count)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

pub fn parse_object_info(data: &[u8]) -> Result<ObjectInfo, String> {
    if data.len() < 53 {
        return Err("truncated ObjectInfo".into());
    }
    let storage_id = u32::from_le_bytes(data[0..4].try_into().unwrap());
    let format = u16::from_le_bytes(data[4..6].try_into().unwrap());
    let size = u32::from_le_bytes(data[8..12].try_into().unwrap());
    let parent = u32::from_le_bytes(data[38..42].try_into().unwrap());
    let str_len = data[52] as usize;
    let mut utf16 = Vec::new();
    let mut pos = 53;
    for _ in 0..str_len {
        if pos + 2 > data.len() {
            break;
        }
        let ch = u16::from_le_bytes([data[pos], data[pos + 1]]);
        pos += 2;
        if ch != 0 {
            utf16.push(ch);
        }
    }
    let name = String::from_utf16_lossy(&utf16);
    Ok(ObjectInfo {
        storage_id,
        format,
        size,
        parent,
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mtp_bulk_endpoints_from_descriptors() {
        let desc = [
            9, 4, 1, 0, 2, 0x06, 0x01, 0x01, 0, // Interface 1: PTP/MTP
            7, 5, 0x81, 2, 0x00, 0x02, 0,       // Bulk IN 0x81
            7, 5, 0x02, 2, 0x00, 0x02, 0,       // Bulk OUT 0x02
        ];
        assert_eq!(find_mtp_endpoints(&desc), Some((1, 0x81, 0x02)));
    }

    #[test]
    fn encodes_container_and_parses_object_info() {
        let pkt = encode_container(PTP_KIND_CMD, PTP_OP_OPEN_SESSION, 7, &[1], &[]);
        let (kind, code, tx, body) = decode_container_header(&pkt).unwrap();
        assert_eq!((kind, code, tx, body.len()), (PTP_KIND_CMD, PTP_OP_OPEN_SESSION, 7, 4));

        let mut raw = vec![0u8; 53];
        raw[0..4].copy_from_slice(&0x0001_0001u32.to_le_bytes());
        raw[4..6].copy_from_slice(&0x3001u16.to_le_bytes());
        raw[8..12].copy_from_slice(&1234u32.to_le_bytes());
        raw[52] = 5;
        for c in "DCIM\0".encode_utf16() {
            raw.extend_from_slice(&c.to_le_bytes());
        }
        let info = parse_object_info(&raw).unwrap();
        assert_eq!(info.name, "DCIM");
        assert_eq!(info.format, 0x3001);
        assert_eq!(info.size, 1234);
    }
}
