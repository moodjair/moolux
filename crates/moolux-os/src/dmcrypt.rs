//! Pure-Rust `dm-crypt` (`MOOCRYPT1`) header + `/dev/mapper/control` AES-XTS setup for
//! encrypted `MOOPERSIST` laptop partitions.
//!
//! Layout (4096-byte header at sector 0, payload starts at sector 8):
//!   [0..9]    magic "MOOCRYPT1"
//!   [9..25]   16-byte Argon2id salt
//!   [25..37]  12-byte ChaCha20-Poly1305 nonce
//!   [37..117] 64-byte AES-XTS-512 master key + 16-byte Poly1305 tag (AAD = header[..37])

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::thread;
use std::time::Duration;

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use zeroize::Zeroizing;

use crate::crypt;
use crate::disk;

pub const MAGIC: &[u8; 9] = b"MOOCRYPT1";
pub const HEADER_BYTES: u64 = 4096;
pub const PAYLOAD_SECTORS_OFFSET: u64 = HEADER_BYTES / 512;
const MAPPER_NAME: &str = "moopersist";

const DM_DEV_CREATE: libc::c_ulong = 0xC138_FD03;
const DM_DEV_REMOVE: libc::c_ulong = 0xC138_FD04;
const DM_DEV_SUSPEND: libc::c_ulong = 0xC138_FD06;
const DM_TABLE_LOAD: libc::c_ulong = 0xC138_FD09;
const DM_HDR_SIZE: usize = 312;

fn wrap_cipher(passphrase: &str, salt: &[u8]) -> Result<ChaCha20Poly1305, String> {
    let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut *key)
        .map_err(|e| e.to_string())?;
    Ok(ChaCha20Poly1305::new(Key::from_slice(&*key)))
}

pub fn seal_header(passphrase: &str, master: &[u8; 64]) -> Result<[u8; HEADER_BYTES as usize], String> {
    let mut hdr = [0u8; HEADER_BYTES as usize];
    hdr[..9].copy_from_slice(MAGIC);
    crypt::random(&mut hdr[9..37]).map_err(|e| e.to_string())?;
    let c = wrap_cipher(passphrase, &hdr[9..25])?;
    let aad = hdr[..37].to_vec();
    let sealed = c
        .encrypt(Nonce::from_slice(&hdr[25..37]), Payload { msg: master, aad: &aad })
        .map_err(|_| "failed to encrypt master key".to_string())?;
    hdr[37..37 + sealed.len()].copy_from_slice(&sealed);
    Ok(hdr)
}

pub fn open_header(hdr: &[u8], passphrase: &str) -> Result<Zeroizing<[u8; 64]>, String> {
    if hdr.len() < 117 || &hdr[..9] != MAGIC {
        return Err("not an encrypted MooLux data partition".into());
    }
    let c = wrap_cipher(passphrase, &hdr[9..25])?;
    let aad = hdr[..37].to_vec();
    let plain = Zeroizing::new(
        c.decrypt(Nonce::from_slice(&hdr[25..37]), Payload { msg: &hdr[37..117], aad: &aad })
            .map_err(|_| "wrong passphrase".to_string())?,
    );
    let arr: [u8; 64] = plain.as_slice().try_into().map_err(|_| "invalid master key length".to_string())?;
    Ok(Zeroizing::new(arr))
}

pub fn format(partition: &str, passphrase: &str) -> Result<(), String> {
    let mut master = Zeroizing::new([0u8; 64]);
    crypt::random(&mut *master).map_err(|e| e.to_string())?;
    let hdr = seal_header(passphrase, &master)?;
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(partition)
        .map_err(|e| format!("{}: {}", partition, e))?;
    f.seek(SeekFrom::Start(0)).and_then(|_| f.write_all(&hdr)).and_then(|()| f.sync_all()).map_err(|e| e.to_string())
}

fn dm_hdr(name: &str, data_size: usize, target_count: u32) -> Vec<u8> {
    let mut b = vec![0u8; data_size.max(DM_HDR_SIZE)];
    b[0..4].copy_from_slice(&4u32.to_ne_bytes()); // DM_VERSION_MAJOR
    let total = b.len() as u32;
    b[12..16].copy_from_slice(&total.to_ne_bytes());
    b[16..20].copy_from_slice(&(DM_HDR_SIZE as u32).to_ne_bytes());
    b[20..24].copy_from_slice(&target_count.to_ne_bytes());
    let nbytes = name.as_bytes();
    let copy_len = nbytes.len().min(127);
    b[48..48 + copy_len].copy_from_slice(&nbytes[..copy_len]);
    b
}

fn dm_ioctl(ctl: &fs::File, req: libc::c_ulong, buf: &mut [u8]) -> Result<(), String> {
    // SAFETY: `buf` holds a valid `dm_ioctl` header sized by `data_size`.
    if unsafe { libc::ioctl(ctl.as_raw_fd(), req as _, buf.as_mut_ptr()) } != 0 {
        return Err(format!("dm-crypt ioctl: {}", io::Error::last_os_error()));
    }
    Ok(())
}

pub fn open(partition: &str, passphrase: &str) -> Result<String, String> {
    let mut f = OpenOptions::new().read(true).open(partition).map_err(|e| format!("{}: {}", partition, e))?;
    let size = disk::size_in_bytes(&f)?;
    if size <= HEADER_BYTES {
        return Err("encrypted partition is too small".into());
    }
    let mut hdr = [0u8; 128];
    f.seek(SeekFrom::Start(0)).and_then(|_| f.read_exact(&mut hdr)).map_err(|e| e.to_string())?;
    let master = open_header(&hdr, passphrase)?;

    let mut hex_key = Zeroizing::new(String::with_capacity(128));
    for b in master.iter() {
        hex_key.push_str(&format!("{:02x}", b));
    }
    let payload_sectors = (size - HEADER_BYTES) / 512;
    let params = Zeroizing::new(format!(
        "aes-xts-plain64 {} 0 {} {}\0",
        &*hex_key, partition, PAYLOAD_SECTORS_OFFSET
    ));

    let ctl = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/mapper/control")
        .map_err(|e| format!("/dev/mapper/control: {} (is dm_crypt loaded?)", e))?;

    let mut create = dm_hdr(MAPPER_NAME, DM_HDR_SIZE, 0);
    dm_ioctl(&ctl, DM_DEV_CREATE, &mut create)?;

    let spec_len = 40usize;
    let padded_params = (params.len() + 7) & !7;
    let total_len = DM_HDR_SIZE + spec_len + padded_params;
    let mut load = Zeroizing::new(dm_hdr(MAPPER_NAME, total_len, 1));
    load[DM_HDR_SIZE + 8..DM_HDR_SIZE + 16].copy_from_slice(&payload_sectors.to_ne_bytes());
    load[DM_HDR_SIZE + 24..DM_HDR_SIZE + 29].copy_from_slice(b"crypt");
    load[DM_HDR_SIZE + spec_len..DM_HDR_SIZE + spec_len + params.len()].copy_from_slice(params.as_bytes());

    if let Err(e) = dm_ioctl(&ctl, DM_TABLE_LOAD, &mut load) {
        let _ = close(MAPPER_NAME);
        return Err(e);
    }
    let mut resume = dm_hdr(MAPPER_NAME, DM_HDR_SIZE, 0);
    if let Err(e) = dm_ioctl(&ctl, DM_DEV_SUSPEND, &mut resume) {
        let _ = close(MAPPER_NAME);
        return Err(e);
    }

    let dev_num = u64::from_ne_bytes(resume[40..48].try_into().unwrap());
    let minor = (dev_num & 0xff) | ((dev_num >> 12) & 0xfff00);
    let dm_path = format!("/dev/dm-{}", minor);
    for _ in 0..30 {
        if Path::new(&dm_path).exists() {
            return Ok(dm_path);
        }
        thread::sleep(Duration::from_millis(50));
    }
    let mapper = format!("/dev/mapper/{}", MAPPER_NAME);
    if Path::new(&mapper).exists() {
        return Ok(mapper);
    }
    Ok(dm_path)
}

pub fn close(name: &str) -> Result<(), String> {
    let ctl = OpenOptions::new().read(true).write(true).open("/dev/mapper/control").map_err(|e| e.to_string())?;
    let mut rm = dm_hdr(name, DM_HDR_SIZE, 0);
    dm_ioctl(&ctl, DM_DEV_REMOVE, &mut rm)
}

pub fn open_cli(args: &[String]) -> Result<(), String> {
    let device = args.first().ok_or("usage: moolux crypt-open DEVICE")?;
    let mut line = Zeroizing::new(String::new());
    io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    let pass = Zeroizing::new(line.trim_end_matches(['\r', '\n']).to_string());
    let mapped = open(device, &pass)?;
    println!("{}", mapped);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open_header_roundtrips_and_rejects_wrong_passphrase() {
        let master = [0x5Au8; 64];
        let hdr = seal_header("secret-laptop-pass", &master).unwrap();
        assert_eq!(&hdr[..9], MAGIC);
        assert_eq!(&*open_header(&hdr, "secret-laptop-pass").unwrap(), &master);
        assert!(open_header(&hdr, "wrong").unwrap_err().contains("wrong passphrase"));
    }
}
