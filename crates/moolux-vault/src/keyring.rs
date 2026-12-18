//! A session keyring [Q-78]: small secrets of a user (Wi-Fi, SFTP and SMB passwords, tokens)
//! that programs may read while that user is logged in, and nobody can read otherwise.
//!
//! Two files in the user's home keep it:
//! * `key`: a random 256-bit keyring key, sealed with the login password;
//! * `store`: the secrets, sealed with that key.
//!
//! Logging in with the password opens `key` and puts the keyring key, for as long as the
//! session lasts, in a file on the memory-backed `/run` that only the user can read (this is
//! "unlocked"). Programs of the session read and write `store` with it, without the password;
//! logging out (or locking) removes the file. Changing the password seals the same keyring key
//! with the new one, so the secrets are not sealed again.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const WRAP: &str = "keyring-key";
const STORE: &str = "keyring";

/// Where one user's keyring lives.
#[derive(Clone, Debug)]
pub struct Paths {
    /// The keyring key, sealed with the login password.
    pub key: PathBuf,
    /// The secrets, sealed with the keyring key.
    pub store: PathBuf,
    /// The unlocked key, while the session lasts.
    pub runtime: PathBuf,
}

impl Paths {
    /// The usual places: `HOME/.keyring/{key,store}` and `/run/moolux/keyring/UID`.
    pub fn of(home: &str, uid: u32) -> Paths {
        let dir = Path::new(home).join(".keyring");
        Paths { key: dir.join("key"), store: dir.join("store"), runtime: PathBuf::from(format!("/run/moolux/keyring/{}", uid)) }
    }
}

fn random_key() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).map_err(|e| format!("/dev/urandom: {}", e))?;
    Ok(bytes.iter().map(|b| format!("{:02x}", b)).collect())
}

/// Write a file that only its owner may read, beside the old one and renamed over it.
fn write_private(path: &Path, data: &[u8], owner: Option<u32>) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {}", path.display(), e);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(fail)?;
        if let Some(uid) = owner {
            // The user's own folders; /run/moolux/keyring itself stays the system's.
            if !dir.starts_with("/run") {
                let _ = std::os::unix::fs::chown(dir, Some(uid), Some(uid));
                let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
            }
        }
    }
    let new = path.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new).map_err(fail)?;
    file.write_all(data).and_then(|()| file.sync_all()).map_err(fail)?;
    if let Some(uid) = owner {
        std::os::unix::fs::chown(&new, Some(uid), Some(uid)).map_err(fail)?;
    }
    fs::rename(&new, path).map_err(fail)
}

pub fn exists(paths: &Paths) -> bool {
    paths.key.is_file() && paths.store.is_file()
}

pub fn is_unlocked(paths: &Paths) -> bool {
    fs::read_to_string(&paths.runtime).is_ok_and(|k| k.trim().len() == 64)
}

/// Make an empty keyring that `password` opens, and unlock it.
pub fn create(paths: &Paths, password: &str, owner: Option<u32>) -> Result<(), String> {
    if exists(paths) {
        return Err("there is a keyring already".into());
    }
    let key = random_key()?;
    write_private(&paths.key, &crate::seal(WRAP, password, key.as_bytes())?, owner)?;
    write_private(&paths.store, &crate::seal(STORE, &key, b"")?, owner)?;
    write_private(&paths.runtime, key.as_bytes(), owner)
}

/// Open the keyring with the login password: afterwards the session can use it.
pub fn unlock(paths: &Paths, password: &str, owner: Option<u32>) -> Result<(), String> {
    let sealed = fs::read(&paths.key).map_err(|e| format!("{}: {}", paths.key.display(), e))?;
    let key = crate::open(WRAP, password, &sealed)?;
    write_private(&paths.runtime, &key, owner)
}

/// Close it again (logging out, or the screen locking).
pub fn lock(paths: &Paths) {
    let _ = fs::remove_file(&paths.runtime);
}

/// The password changed: seal the keyring key with the new one (the keyring must be unlocked).
pub fn rewrap(paths: &Paths, new_password: &str, owner: Option<u32>) -> Result<(), String> {
    let key = session_key(paths)?;
    write_private(&paths.key, &crate::seal(WRAP, new_password, key.as_bytes())?, owner)
}

fn session_key(paths: &Paths) -> Result<String, String> {
    let key = fs::read_to_string(&paths.runtime).map(|k| k.trim().to_string()).unwrap_or_default();
    if key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(key)
    } else {
        Err("the keyring is locked: log in with your password".into())
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn read_all(paths: &Paths) -> Result<(String, BTreeMap<String, String>), String> {
    let key = session_key(paths)?;
    let sealed = fs::read(&paths.store).map_err(|e| format!("{}: {}", paths.store.display(), e))?;
    let plain = String::from_utf8(crate::open(STORE, &key, &sealed)?).map_err(|_| "the keyring is damaged".to_string())?;
    let map = plain
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(name, value)| (unescape(name), unescape(value)))
        .collect();
    Ok((key, map))
}

fn write_all(paths: &Paths, key: &str, map: &BTreeMap<String, String>, owner: Option<u32>) -> Result<(), String> {
    let text: String = map.iter().map(|(n, v)| format!("{}\t{}\n", escape(n), escape(v))).collect();
    write_private(&paths.store, &crate::seal(STORE, key, text.as_bytes())?, owner)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && !name.chars().any(|c| c.is_control())
}

pub fn names(paths: &Paths) -> Result<Vec<String>, String> {
    Ok(read_all(paths)?.1.into_keys().collect())
}

pub fn get(paths: &Paths, name: &str) -> Result<Option<String>, String> {
    Ok(read_all(paths)?.1.remove(name))
}

pub fn set(paths: &Paths, name: &str, value: &str, owner: Option<u32>) -> Result<(), String> {
    if !valid_name(name) {
        return Err("a name is 1 to 128 characters, no control characters".into());
    }
    let (key, mut map) = read_all(paths)?;
    map.insert(name.to_string(), value.to_string());
    write_all(paths, &key, &map, owner)
}

pub fn remove(paths: &Paths, name: &str, owner: Option<u32>) -> Result<bool, String> {
    let (key, mut map) = read_all(paths)?;
    let had = map.remove(name).is_some();
    if had {
        write_all(paths, &key, &map, owner)?;
    }
    Ok(had)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(name: &str) -> Paths {
        let dir = std::env::temp_dir().join(format!("keyring-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Paths { key: dir.join("home/.keyring/key"), store: dir.join("home/.keyring/store"), runtime: dir.join("run/1000") }
    }

    #[test]
    fn secrets_are_kept_while_unlocked_and_unreadable_otherwise() {
        let p = paths("basic");
        create(&p, "kata sandi 1", None).unwrap();
        assert!(exists(&p) && is_unlocked(&p));
        set(&p, "wifi:rumah", "pass\twith\ttabs\nand a line", None).unwrap();
        set(&p, "sftp:kantor", "rahasia", None).unwrap();
        assert_eq!(get(&p, "wifi:rumah").unwrap().as_deref(), Some("pass\twith\ttabs\nand a line"));
        assert_eq!(names(&p).unwrap(), ["sftp:kantor", "wifi:rumah"]);
        // Nothing in the files is readable.
        for f in [&p.key, &p.store] {
            let bytes = fs::read(f).unwrap();
            assert!(!bytes.windows(7).any(|w| w == b"rahasia") && !bytes.windows(4).any(|w| w == b"wifi"));
        }
        // Locked: nothing can be read or written.
        lock(&p);
        assert!(!is_unlocked(&p));
        assert!(get(&p, "sftp:kantor").unwrap_err().contains("locked"));
        assert!(set(&p, "x", "y", None).is_err());
        // The wrong password does not open it; the right one does.
        assert!(unlock(&p, "salah salah", None).is_err() && !is_unlocked(&p));
        unlock(&p, "kata sandi 1", None).unwrap();
        assert_eq!(get(&p, "sftp:kantor").unwrap().as_deref(), Some("rahasia"));
        assert!(remove(&p, "sftp:kantor", None).unwrap());
        assert!(!remove(&p, "sftp:kantor", None).unwrap());
        assert_eq!(get(&p, "sftp:kantor").unwrap(), None);
        // The runtime file is private.
        assert_eq!(fs::metadata(&p.runtime).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = fs::remove_dir_all(p.key.parent().unwrap().parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_new_password_keeps_the_secrets() {
        let p = paths("rewrap");
        create(&p, "lama lama lama", None).unwrap();
        set(&p, "smb:nas", "kunci", None).unwrap();
        rewrap(&p, "baru baru baru", None).unwrap();
        lock(&p);
        assert!(unlock(&p, "lama lama lama", None).is_err(), "the old password no longer opens it");
        unlock(&p, "baru baru baru", None).unwrap();
        assert_eq!(get(&p, "smb:nas").unwrap().as_deref(), Some("kunci"));
        // Locked, it cannot be re-sealed: the password is not known.
        lock(&p);
        assert!(rewrap(&p, "lain lain lain", None).is_err());
        assert!(create(&p, "x y z", None).is_err(), "never replaces a keyring");
        let _ = fs::remove_dir_all(p.key.parent().unwrap().parent().unwrap().parent().unwrap());
    }

    #[test]
    fn names_with_control_characters_are_refused() {
        let p = paths("names");
        create(&p, "sandi sandi", None).unwrap();
        assert!(set(&p, "", "v", None).is_err());
        assert!(set(&p, "a\nb", "v", None).is_err());
        assert!(set(&p, &"x".repeat(129), "v", None).is_err());
        let _ = fs::remove_dir_all(p.key.parent().unwrap().parent().unwrap().parent().unwrap());
    }
}
