//! Small secrets sealed with a passphrase [REC-13]: the key comes from Argon2id, the data
//! is encrypted and authenticated with ChaCha20-Poly1305.
//!
//! Layout: magic, format byte, 16 bytes salt, 12 bytes nonce, ciphertext and tag. Magic,
//! format, salt and nonce are authenticated too.

pub mod keyring;

use std::fs::File;
use std::io::Read;

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

const MAGIC: &[u8; 8] = b"MOOVAULT";
const FORMAT: u8 = 1;
const SALT: usize = 16;
const NONCE: usize = 12;
const HEAD: usize = 8 + 1 + SALT + NONCE;
/// 19 MiB, two passes, one lane: what format 1 means, whatever the library's defaults become.
const MEMORY_KIB: u32 = 19 * 1024;
const PASSES: u32 = 2;

fn cipher(passphrase: &str, salt: &[u8]) -> Result<ChaCha20Poly1305, String> {
    let params = Params::new(MEMORY_KIB, PASSES, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| e.to_string())?;
    Ok(ChaCha20Poly1305::new(Key::from_slice(&key)))
}

/// `purpose` names what is sealed; data sealed for one purpose does not open as another.
pub fn seal(purpose: &str, passphrase: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
    if passphrase.is_empty() {
        return Err("a passphrase is needed".into());
    }
    let mut out = MAGIC.to_vec();
    out.push(FORMAT);
    out.resize(HEAD, 0);
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut out[9..])).map_err(|e| format!("/dev/urandom: {}", e))?;
    let sealed = cipher(passphrase, &out[9..9 + SALT])?
        .encrypt(Nonce::from_slice(&out[9 + SALT..]), Payload { msg: plain, aad: &[&out[..], purpose.as_bytes()].concat() })
        .map_err(|_| "cannot encrypt".to_string())?;
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub fn open(purpose: &str, passphrase: &str, sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() < HEAD || &sealed[..8] != MAGIC || sealed[8] != FORMAT {
        return Err("not a vault this system can read".into());
    }
    cipher(passphrase, &sealed[9..9 + SALT])?
        .decrypt(Nonce::from_slice(&sealed[9 + SALT..HEAD]), Payload { msg: &sealed[HEAD..], aad: &[&sealed[..HEAD], purpose.as_bytes()].concat() })
        .map_err(|_| "wrong passphrase, or the data was changed".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_passphrase_and_untouched_bytes_open() {
        let sealed = seal("vault", "benar sekali", b"rahasia-besar").unwrap();
        assert_eq!(open("vault", "benar sekali", &sealed).unwrap(), b"rahasia-besar");
        assert!(!sealed.windows(7).any(|w| w == b"rahasia"));
        assert!(open("vault", "benar sekalj", &sealed).is_err());
        assert!(open("sync", "benar sekali", &sealed).is_err());
        for at in [0, 8, 9, 9 + SALT, HEAD, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(open("vault", "benar sekali", &changed).is_err(), "byte {}", at);
        }
        for cut in [0, 8, HEAD - 1, sealed.len() - 1] {
            assert!(open("vault", "benar sekali", &sealed[..cut]).is_err(), "{} bytes", cut);
        }
        // Each sealing has its own salt and nonce.
        assert_ne!(seal("vault", "benar sekali", b"rahasia-besar").unwrap(), sealed);
        assert!(seal("vault", "", b"x").is_err());
    }
}
