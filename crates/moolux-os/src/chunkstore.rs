//! Incremental backups in a store of encrypted chunks (`moolux backup --store`).
//!
//! The kept files are made into one tar stream, which is cut into chunks wherever the content
//! says so (a rolling hash, so that a change in the middle moves no cut but its own). Each
//! chunk is compressed and sealed under a name that is a keyed hash of its content: what is
//! already in the store is not sent again, so a second backup of mostly the same files costs
//! little time and space, on a disk, a USB stick or a WebDAV server. A snapshot is the sealed
//! list of the chunks of one backup. Nobody without the passphrase can read a chunk, a
//! snapshot, or tell whether two chunks hold the same thing as another store's.
//!
//! Layout: `salt` (the Argon2 salt, made once), `index` (snapshot names, one a line),
//! `snapshots/NAME`, `chunks/HEX`.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{backup, crypt};

const MIN: usize = 16 << 10;
const MAX: usize = 256 << 10;
/// A cut where the low 16 bits of the rolling hash are zero: about 64 KiB after the minimum.
const MASK: u64 = (1 << 16) - 1;
/// Something no chunk can be as big as: a damaged store must not make us allocate it.
const SEALED_MAX: usize = MAX + MAX / 8 + 1024;

/// Where a store lives.
pub trait Backend {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>>;
    fn put(&self, name: &str, data: &[u8]) -> io::Result<()>;
    fn has(&self, name: &str) -> io::Result<bool>;
    /// The names (below `dir/`, without it) that are in a folder of the store.
    fn list(&self, dir: &str) -> io::Result<Vec<String>>;
    fn delete(&self, name: &str) -> io::Result<()>;
}

/// A folder: on a disk, a USB stick or a mounted share.
pub struct Folder(pub PathBuf);

impl Backend for Folder {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.0.join(name)) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn put(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let to = self.0.join(name);
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        // Written aside and renamed: a chunk is there whole or not at all.
        let temp = to.with_extension(format!("part{}", std::process::id()));
        let mut f = fs::File::create(&temp)?;
        f.write_all(data).and_then(|()| f.sync_all()).inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })?;
        fs::rename(&temp, &to)
    }

    fn has(&self, name: &str) -> io::Result<bool> {
        Ok(self.0.join(name).is_file())
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        match fs::read_dir(self.0.join(dir)) {
            Ok(d) => Ok(d.filter_map(|e| e.ok()).filter(|e| e.path().is_file()).filter_map(|e| e.file_name().into_string().ok()).collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.0.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// A WebDAV collection (`https://host/path/`), with the Authorization header the caller gives.
pub struct WebDav {
    pub base: String,
    pub auth: Option<String>,
}

impl WebDav {
    fn url(&self, name: &str) -> String {
        format!("{}/{}", self.base.trim_end_matches('/'), name)
    }

    fn call(&self, method: &str, url: &str, body: Vec<u8>) -> io::Result<moolux_fetch::Response> {
        let mut o = moolux_fetch::Options::default();
        o.method = method.into();
        o.body = body;
        if let Some(a) = &self.auth {
            o.headers.push(("Authorization".into(), a.clone()));
        }
        moolux_fetch::request(url, &o).map_err(io::Error::other)
    }
}

impl Backend for WebDav {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let mut r = self.call("GET", &self.url(name), Vec::new())?;
        match r.status {
            404 => Ok(None),
            200..=299 => {
                let mut body = Vec::new();
                r.read_to_end(&mut body)?;
                Ok(Some(body))
            }
            s => Err(io::Error::other(format!("{}: HTTP {}", name, s))),
        }
    }

    fn put(&self, name: &str, data: &[u8]) -> io::Result<()> {
        // The folders first (the server says 405 when they are there already).
        if let Some((dir, _)) = name.split_once('/') {
            let _ = self.call("MKCOL", &self.url(dir), Vec::new());
        }
        let r = self.call("PUT", &self.url(name), data.to_vec())?;
        if (200..300).contains(&r.status) { Ok(()) } else { Err(io::Error::other(format!("{}: HTTP {}", name, r.status))) }
    }

    fn has(&self, name: &str) -> io::Result<bool> {
        Ok((200..300).contains(&self.call("HEAD", &self.url(name), Vec::new())?.status))
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let mut o = moolux_fetch::Options::default();
        o.method = "PROPFIND".into();
        o.headers.push(("Depth".into(), "1".into()));
        o.headers.push(("Content-Type".into(), "application/xml".into()));
        o.body = b"<?xml version=\"1.0\"?><propfind xmlns=\"DAV:\"><prop/></propfind>".to_vec();
        if let Some(a) = &self.auth {
            o.headers.push(("Authorization".into(), a.clone()));
        }
        let r = moolux_fetch::request(&self.url(dir), &o).map_err(io::Error::other)?;
        match r.status {
            404 => return Ok(Vec::new()),
            200..=299 => {}
            s => return Err(io::Error::other(format!("{}: HTTP {}", dir, s))),
        }
        let mut body = String::new();
        r.take(16 << 20).read_to_string(&mut body)?;
        Ok(hrefs(&body))
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let r = self.call("DELETE", &self.url(name), Vec::new())?;
        if (200..300).contains(&r.status) || r.status == 404 { Ok(()) } else { Err(io::Error::other(format!("{}: HTTP {}", name, r.status))) }
    }
}

/// The last part of each `<href>` of a PROPFIND answer that is not a folder (its name ends in /).
fn hrefs(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("href>") {
        let after = &rest[i + 5..];
        let Some(j) = after.find("</") else { break };
        let value = after[..j].trim();
        if !value.ends_with('/') && !value.is_empty() {
            let name = value.rsplit('/').next().unwrap_or("");
            // Only the plain names a store makes (hex, letters, - _ .).
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
                out.push(name.to_string());
            }
        }
        rest = &after[j..];
    }
    out
}

/// The store at `place`: `s3://BUCKET/FOLDER` is an S3-compatible bucket (see `s3.rs` for the
/// settings), an `http(s)://` address is WebDAV (`MOOLUX_BACKUP_AUTH` is its Authorization
/// header), anything else a folder.
pub fn open(place: &str) -> Box<dyn Backend> {
    if place.starts_with("s3://") {
        Box::new(crate::s3::S3::open(place))
    } else if place.starts_with("http://") || place.starts_with("https://") {
        Box::new(WebDav { base: place.into(), auth: std::env::var("MOOLUX_BACKUP_AUTH").ok() })
    } else {
        Box::new(Folder(place.into()))
    }
}

/// The two keys of a store: one seals, one names chunks.
struct Keys {
    seal: ChaCha20Poly1305,
    name: Zeroizing<[u8; 32]>,
}

impl Keys {
    fn of(store: &dyn Backend, passphrase: &str, make: bool) -> io::Result<Keys> {
        let salt = match store.get("salt")? {
            Some(s) if s.len() == 16 => s,
            Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "this is not a MooLux backup store")),
            None if make => {
                let mut s = [0u8; 16];
                crypt::random(&mut s)?;
                store.put("salt", &s)?;
                s.to_vec()
            }
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "there is no backup store here")),
        };
        let material = crypt::derive::<64>(passphrase, &salt)?;
        let mut name = Zeroizing::new([0u8; 32]);
        name.copy_from_slice(&material[32..]);
        Ok(Keys { seal: ChaCha20Poly1305::new(Key::from_slice(&material[..32])), name })
    }

    /// A chunk's name: the hash of its content under the naming key.
    fn id(&self, plain: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(*self.name);
        h.update(plain);
        h.finalize().into()
    }

    /// Compressed and sealed. The nonce comes from the name, which depends on the content
    /// and on the key: the same chunk is sealed the same way, a different one never alike.
    fn seal_chunk(&self, id: &[u8; 32], plain: &[u8]) -> io::Result<Vec<u8>> {
        let mut z = DeflateEncoder::new(Vec::new(), Compression::fast());
        z.write_all(plain)?;
        let packed = z.finish()?;
        self.seal.encrypt(Nonce::from_slice(&id[..12]), Payload { msg: &packed, aad: id }).map_err(|_| io::Error::other("encryption failed"))
    }

    fn open_chunk(&self, id: &[u8; 32], sealed: &[u8]) -> io::Result<Vec<u8>> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, format!("chunk {} is damaged, or the passphrase is wrong", hex(id)));
        if sealed.len() > SEALED_MAX {
            return Err(bad());
        }
        let packed = self.seal.decrypt(Nonce::from_slice(&id[..12]), Payload { msg: sealed, aad: id }).map_err(|_| bad())?;
        let mut plain = Vec::new();
        DeflateDecoder::new(&packed[..]).take(MAX as u64 + 1).read_to_end(&mut plain).map_err(|_| bad())?;
        // What was sealed under this name must hash to it.
        if plain.len() > MAX || self.id(&plain) != *id {
            return Err(bad());
        }
        Ok(plain)
    }
}

fn hex(id: &[u8]) -> String {
    id.iter().map(|b| format!("{:02x}", b)).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    (s.len() == 64).then_some(())?;
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// The random numbers of the rolling hash: the same in every version, or cuts would move.
fn gear() -> &'static [u64; 256] {
    static TABLE: std::sync::OnceLock<[u64; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u64; 256];
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for v in t.iter_mut() {
            // splitmix64
            x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            *v = z ^ (z >> 31);
        }
        t
    })
}

/// Where the chunk that starts `buf` ends, if that is known already: at the first place after
/// the minimum where the hash says so, or at the maximum. It looks at the chunk only, never at
/// what came before it, and so gives the same answer however the data arrives.
fn cut(buf: &[u8]) -> Option<usize> {
    let table = gear();
    let mut h = 0u64;
    for (i, &b) in buf.iter().enumerate().take(MAX) {
        h = (h << 1).wrapping_add(table[b as usize]);
        if i + 1 >= MIN && h & MASK == 0 {
            return Some(i + 1);
        }
    }
    (buf.len() >= MAX).then_some(MAX)
}

/// What a backup did.
#[derive(Debug, Default, PartialEq)]
pub struct Made {
    pub name: String,
    pub bytes: u64,
    pub chunks: usize,
    /// Chunks that were not in the store yet, and what they took there.
    pub sent: usize,
    pub sent_bytes: u64,
}

/// Takes the tar stream and puts its chunks into the store.
struct Chunker<'a> {
    store: &'a dyn Backend,
    keys: &'a Keys,
    buf: Vec<u8>,
    ids: Vec<[u8; 32]>,
    made: Made,
}

impl Chunker<'_> {
    fn ship(&mut self, n: usize) -> io::Result<()> {
        let id = self.keys.id(&self.buf[..n]);
        let name = format!("chunks/{}", hex(&id));
        if !self.store.has(&name)? {
            let sealed = self.keys.seal_chunk(&id, &self.buf[..n])?;
            self.store.put(&name, &sealed)?;
            (self.made.sent, self.made.sent_bytes) = (self.made.sent + 1, self.made.sent_bytes + sealed.len() as u64);
        }
        self.ids.push(id);
        self.made.bytes += n as u64;
        self.buf.drain(..n);
        Ok(())
    }

    fn drain(&mut self, end: bool) -> io::Result<()> {
        while let Some(n) = cut(&self.buf) {
            self.ship(n)?;
        }
        if end && !self.buf.is_empty() {
            self.ship(self.buf.len())?;
        }
        Ok(())
    }
}

impl Write for Chunker<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        self.drain(false)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Back up what is kept below `root` into `store`, as the snapshot `name`.
pub fn backup_to(root: &Path, store: &dyn Backend, passphrase: &str, name: &str) -> io::Result<Made> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') || name.starts_with('.') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a snapshot's name is letters, digits, - _ and ."));
    }
    let keys = Keys::of(store, passphrase, true)?;
    let chunker = Chunker { store, keys: &keys, buf: Vec::new(), ids: Vec::new(), made: Made { name: name.into(), ..Default::default() } };
    let (mut chunker, _files) = backup::tar_kept(root, chunker, &[])?;
    chunker.drain(true)?;
    let Chunker { ids, mut made, .. } = chunker;
    made.chunks = ids.len();
    // The snapshot: its size, then its chunks in order, sealed as a whole.
    let mut list = format!("{}\n", made.bytes);
    for id in &ids {
        list.push_str(&hex(id));
        list.push('\n');
    }
    let mut nonce = [0u8; 12];
    crypt::random(&mut nonce)?;
    let mut sealed = nonce.to_vec();
    sealed.extend(keys.seal.encrypt(Nonce::from_slice(&nonce), Payload { msg: list.as_bytes(), aad: name.as_bytes() }).map_err(|_| io::Error::other("encryption failed"))?);
    store.put(&format!("snapshots/{}", name), &sealed)?;
    // Last of all: a snapshot is in the index only when everything of it is in the store.
    let mut index = names(store)?;
    if !index.iter().any(|n| n == name) {
        index.push(name.into());
    }
    store.put("index", index.join("\n").as_bytes())?;
    Ok(made)
}

/// The snapshots in a store, oldest first.
pub fn names(store: &dyn Backend) -> io::Result<Vec<String>> {
    let text = store.get("index")?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&text).lines().filter(|l| !l.is_empty()).map(String::from).collect())
}

/// The chunks of a snapshot, read in order as one stream.
struct Stream<'a> {
    store: &'a dyn Backend,
    keys: &'a Keys,
    ids: Vec<[u8; 32]>,
    next: usize,
    plain: Vec<u8>,
    at: usize,
}

impl Read for Stream<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at == self.plain.len() {
            let Some(id) = self.ids.get(self.next) else { return Ok(0) };
            let sealed = self.store.get(&format!("chunks/{}", hex(id)))?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("chunk {} is missing from the store", hex(id))))?;
            self.plain = self.keys.open_chunk(id, &sealed)?;
            (self.at, self.next) = (0, self.next + 1);
        }
        let n = out.len().min(self.plain.len() - self.at);
        out[..n].copy_from_slice(&self.plain[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The chunk names of a snapshot and the size it should add up to.
fn snapshot(store: &dyn Backend, keys: &Keys, name: &str) -> io::Result<(Vec<[u8; 32]>, u64)> {
    let sealed = store.get(&format!("snapshots/{}", name))?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no snapshot called {}", name)))?;
    let wrong = || io::Error::new(io::ErrorKind::InvalidData, "the snapshot is damaged, or the passphrase is wrong");
    if sealed.len() < 12 + 16 {
        return Err(wrong());
    }
    let text = keys.seal.decrypt(Nonce::from_slice(&sealed[..12]), Payload { msg: &sealed[12..], aad: name.as_bytes() }).map_err(|_| wrong())?;
    let text = String::from_utf8(text).map_err(|_| wrong())?;
    let mut lines = text.lines();
    let size = lines.next().and_then(|l| l.parse().ok()).ok_or_else(wrong)?;
    let ids: Option<Vec<[u8; 32]>> = lines.map(unhex).collect();
    Ok((ids.ok_or_else(wrong)?, size))
}

/// Put a snapshot (the newest if `name` is none) back below `root`; nothing is written
/// before every chunk of it has been read and checked.
pub fn restore_from(root: &Path, store: &dyn Backend, passphrase: &str, name: Option<&str>) -> io::Result<u64> {
    let keys = Keys::of(store, passphrase, false)?;
    let name = newest_or(store, name)?;
    let (ids, size) = checked(store, &keys, &name)?;
    let open = || -> io::Result<Box<dyn Read + '_>> { Ok(Box::new(Stream { store, keys: &keys, ids: ids.clone(), next: 0, plain: Vec::new(), at: 0 })) };
    let _ = size;
    backup::read_with(root, &open, false)
}

fn newest_or(store: &dyn Backend, name: Option<&str>) -> io::Result<String> {
    match name {
        Some(n) => Ok(n.to_string()),
        None => names(store)?.pop().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the store has no snapshots")),
    }
}

/// Read every chunk of a snapshot and check the total against what the snapshot says.
fn checked(store: &dyn Backend, keys: &Keys, name: &str) -> io::Result<(Vec<[u8; 32]>, u64)> {
    let (ids, size) = snapshot(store, keys, name)?;
    // The stream must be as long as the snapshot says: nothing cut off its end.
    let mut total = 0u64;
    let mut probe = Stream { store, keys, ids: ids.clone(), next: 0, plain: Vec::new(), at: 0 };
    let mut block = vec![0u8; 1 << 16];
    loop {
        match probe.read(&mut block)? {
            0 => break,
            n => total += n as u64,
        }
    }
    if total != size {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the snapshot's chunks do not add up to its size"));
    }
    Ok((ids, size))
}

/// Read a snapshot completely (every chunk opened and the size checked) without restoring it.
pub fn verify_snapshot(store: &dyn Backend, passphrase: &str, name: Option<&str>) -> io::Result<(String, u64)> {
    let keys = Keys::of(store, passphrase, false)?;
    let name = newest_or(store, name)?;
    let (_, size) = checked(store, &keys, &name)?;
    Ok((name, size))
}

/// What `prune` did.
#[derive(Debug, Default, PartialEq)]
pub struct Pruned {
    pub snapshots: usize,
    pub chunks: usize,
}

/// Keep the newest `keep` snapshots and delete the others, then every chunk that none of the
/// kept ones uses. Needs the passphrase (the snapshot lists are sealed). Order: the index
/// first (a dropped snapshot is gone for readers), then the snapshots, then the chunks; a
/// run that stops half way leaves only unused chunks behind, which the next run removes.
/// Do not run it while a backup into the same store is running.
pub fn prune(store: &dyn Backend, passphrase: &str, keep: usize) -> io::Result<Pruned> {
    if keep == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "keep at least one snapshot"));
    }
    let keys = Keys::of(store, passphrase, false)?;
    let all = names(store)?;
    let cut = all.len().saturating_sub(keep);
    let (dropped, kept) = all.split_at(cut);
    // Every kept snapshot must open before anything is deleted (a wrong passphrase stops here).
    let mut used = std::collections::HashSet::new();
    for n in kept {
        used.extend(snapshot(store, &keys, n)?.0.into_iter().map(|id| hex(&id)));
    }
    store.put("index", kept.join("\n").as_bytes())?;
    for n in dropped {
        store.delete(&format!("snapshots/{}", n))?;
    }
    let mut chunks = 0;
    for c in store.list("chunks")? {
        if !used.contains(&c) {
            store.delete(&format!("chunks/{}", c))?;
            chunks += 1;
        }
    }
    Ok(Pruned { snapshots: dropped.len(), chunks })
}

/// `moolux backup --prune PLACE --keep N`
pub fn command_prune(place: &str, keep: usize) -> Result<(), String> {
    let pass = std::fs::read_to_string("/etc/backup.key").ok().map(|t| t.trim().to_string()).filter(|t| t.chars().count() >= 8).ok_or("there is no backup key yet: moolux autobackup key generate")?;
    let p = prune(&*open(place), &pass, keep).map_err(|e| format!("{}: {}", place, e))?;
    println!("moolux: {} old snapshot(s) and {} unused chunk(s) removed from {}", p.snapshots, p.chunks, place);
    Ok(())
}

/// `moolux backup --store PLACE [--name NAME]`
pub fn command_backup(place: &str, name: Option<&str>) -> Result<(), String> {
    let pass = std::fs::read_to_string("/etc/backup.key").ok().map(|t| t.trim().to_string()).filter(|t| t.chars().count() >= 8).ok_or("there is no backup key yet: moolux autobackup key generate")?;
    let default = format!("moolux-{}", now());
    let made = backup_to(Path::new("/"), &*open(place), &pass, name.unwrap_or(&default)).map_err(|e| format!("{}: {}", place, e))?;
    println!("moolux: snapshot {}: {} bytes in {} chunks, {} of them new ({} bytes sent)", made.name, made.bytes, made.chunks, made.sent, made.sent_bytes);
    Ok(())
}

/// `moolux restore --store PLACE [--name NAME] [--passphrase-stdin]`
pub fn command_restore(place: &str, name: Option<&str>, stdin: bool) -> Result<(), String> {
    let pass = if stdin {
        let mut line = String::new();
        io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
        line.trim_end_matches(['\r', '\n']).to_string()
    } else {
        std::fs::read_to_string("/etc/backup.key").map(|t| t.trim().to_string()).map_err(|_| "give the passphrase on standard input with --passphrase-stdin".to_string())?
    };
    let n = restore_from(Path::new("/"), &*open(place), &pass, name).map_err(|e| format!("{}: {}", place, e))?;
    println!("moolux: {} files restored; restart to apply the settings", n);
    Ok(())
}

/// `moolux backup --list PLACE`
pub fn command_list(place: &str) -> Result<(), String> {
    for n in names(&*open(place)).map_err(|e| e.to_string())? {
        println!("{}", n);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("chunkstore-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    /// Bytes that look like nothing in particular and do not repeat.
    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    fn cuts(data: &[u8]) -> Vec<usize> {
        let (mut at, mut out) = (0, Vec::new());
        while let Some(n) = cut(&data[at..]) {
            at += n;
            out.push(at);
        }
        out
    }

    #[test]
    fn cuts_stay_where_the_content_puts_them() {
        let data = noise(3 << 20, 7);
        let all = cuts(&data);
        assert!(all.len() > 8, "about 64 KiB apart: {}", all.len());
        let sizes: Vec<usize> = all.iter().scan(0, |p, &c| Some(std::mem::replace(p, c)).map(|q| c - q)).collect();
        assert!(sizes.iter().all(|&s| (MIN..=MAX).contains(&s)));
        // Changing a byte early moves no cut after the chunk it is in.
        let mut changed = data.clone();
        changed[100] ^= 0xff;
        let after = cuts(&changed);
        assert_eq!(all[1..], after[1..]);
        // Short data has no cut yet (more may come).
        assert_eq!(cut(&data[..MIN - 1]), None);
    }

    fn tree(base: &Path, extra: &str) -> PathBuf {
        let root = base.join("root");
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::create_dir_all(root.join("data/home/budi")).unwrap();
        fs::write(root.join("etc/passwd"), "budi:x:1000").unwrap();
        fs::write(root.join("data/home/budi/big"), noise(2 << 20, 3)).unwrap();
        fs::write(root.join("data/home/budi/note"), extra).unwrap();
        root
    }

    #[test]
    fn a_second_backup_sends_little_and_both_come_back() {
        let base = scratch("again");
        let root = tree(&base, "first");
        let store = Folder(base.join("store"));
        let one = backup_to(&root, &store, "a long passphrase", "one").unwrap();
        assert!(one.chunks >= 8 && one.sent == one.chunks);
        fs::write(root.join("data/home/budi/note"), "second, a little longer").unwrap();
        let two = backup_to(&root, &store, "a long passphrase", "two").unwrap();
        // The 2 MiB file is in the store already; only chunks around the note are new.
        assert!(two.sent < 3 && two.sent_bytes < one.sent_bytes / 4, "{:?} {:?}", one, two);
        assert_eq!(names(&store).unwrap(), ["one", "two"]);
        // The oldest comes back as it was, the newest (the default) as it is.
        let (old, new) = (base.join("old"), base.join("new"));
        restore_from(&old, &store, "a long passphrase", Some("one")).unwrap();
        restore_from(&new, &store, "a long passphrase", None).unwrap();
        assert_eq!(fs::read_to_string(old.join("data/home/budi/note")).unwrap(), "first");
        assert_eq!(fs::read_to_string(new.join("data/home/budi/note")).unwrap(), "second, a little longer");
        assert_eq!(fs::read(new.join("data/home/budi/big")).unwrap(), noise(2 << 20, 3));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn pruning_keeps_the_newest_and_frees_what_only_the_old_ones_used() {
        let base = scratch("prune");
        let root = tree(&base, "first");
        let store = Folder(base.join("store"));
        backup_to(&root, &store, "a long passphrase", "one").unwrap();
        // A different big file: the chunks of the first are used by "one" alone.
        fs::write(root.join("data/home/budi/big"), noise(2 << 20, 99)).unwrap();
        backup_to(&root, &store, "a long passphrase", "two").unwrap();
        fs::write(root.join("data/home/budi/note"), "third").unwrap();
        backup_to(&root, &store, "a long passphrase", "three").unwrap();
        let before = store.list("chunks").unwrap().len();
        assert!(prune(&store, "wrong passphrase", 1).is_err());
        assert_eq!(names(&store).unwrap().len(), 3, "a wrong passphrase deletes nothing");
        assert!(prune(&store, "a long passphrase", 0).is_err());
        let done = prune(&store, "a long passphrase", 2).unwrap();
        assert_eq!(done.snapshots, 1);
        assert!(done.chunks >= 8 && store.list("chunks").unwrap().len() == before - done.chunks);
        assert_eq!(names(&store).unwrap(), ["two", "three"]);
        assert_eq!(store.list("snapshots").unwrap().len(), 2);
        // What is kept still comes back whole; a second prune has nothing to do.
        let out = base.join("out");
        restore_from(&out, &store, "a long passphrase", Some("two")).unwrap();
        assert_eq!(fs::read(out.join("data/home/budi/big")).unwrap(), noise(2 << 20, 99));
        assert_eq!(prune(&store, "a long passphrase", 2).unwrap(), Pruned::default());
        let _ = fs::remove_dir_all(&base);
    }

    /// A WebDAV server of a folder, on a thread: PUT, GET, HEAD, MKCOL, DELETE and PROPFIND.
    fn serve_dav(root: PathBuf) -> String {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let root = root.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut out = stream;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut parts = line.split_whitespace();
                        let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("/").trim_start_matches('/').to_string());
                        let mut len = 0usize;
                        loop {
                            let mut h = String::new();
                            reader.read_line(&mut h).unwrap();
                            if h.trim().is_empty() {
                                break;
                            }
                            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                                len = v.trim().parse().unwrap();
                            }
                        }
                        let mut body = vec![0u8; len];
                        reader.read_exact(&mut body).unwrap();
                        let file = root.join(&path);
                        let (status, answer): (u16, Vec<u8>) = match method.as_str() {
                            "PUT" => {
                                fs::create_dir_all(file.parent().unwrap()).unwrap();
                                fs::write(&file, &body).unwrap();
                                (201, Vec::new())
                            }
                            "MKCOL" => if file.exists() { (405, Vec::new()) } else { fs::create_dir_all(&file).unwrap(); (201, Vec::new()) },
                            "GET" | "HEAD" => match fs::read(&file) {
                                Ok(d) => (200, if method == "GET" { d } else { Vec::new() }),
                                Err(_) => (404, Vec::new()),
                            },
                            "DELETE" => if fs::remove_file(&file).is_ok() { (204, Vec::new()) } else { (404, Vec::new()) },
                            "PROPFIND" => match fs::read_dir(&file) {
                                Ok(d) => {
                                    let mut xml = format!("<d:multistatus><d:response><d:href>/{}/</d:href></d:response>", path.trim_end_matches('/'));
                                    for e in d.flatten() {
                                        xml += &format!("<d:response><d:href>/{}/{}</d:href></d:response>", path.trim_end_matches('/'), e.file_name().to_string_lossy());
                                    }
                                    (207, (xml + "</d:multistatus>").into_bytes())
                                }
                                Err(_) => (404, Vec::new()),
                            },
                            _ => (501, Vec::new()),
                        };
                        let head = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n", status, if method == "HEAD" { 0 } else { answer.len() });
                        if out.write_all(head.as_bytes()).and_then(|()| out.write_all(&answer)).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://127.0.0.1:{}/store/", port)
    }

    #[test]
    fn a_webdav_server_is_a_store_too() {
        let base = scratch("dav");
        let root = tree(&base, "first");
        let place = serve_dav(base.join("served"));
        let store = open(&place);
        backup_to(&root, &*store, "a long passphrase", "one").unwrap();
        fs::write(root.join("data/home/budi/big"), noise(2 << 20, 5)).unwrap();
        backup_to(&root, &*store, "a long passphrase", "two").unwrap();
        assert_eq!(names(&*store).unwrap(), ["one", "two"]);
        let out = base.join("out");
        restore_from(&out, &*store, "a long passphrase", Some("two")).unwrap();
        assert_eq!(fs::read(out.join("data/home/budi/big")).unwrap(), noise(2 << 20, 5));
        let done = prune(&*store, "a long passphrase", 1).unwrap();
        assert_eq!(done.snapshots, 1);
        assert!(done.chunks > 0);
        assert_eq!(names(&*store).unwrap(), ["two"]);
        assert_eq!(fs::read_dir(base.join("served/store/chunks")).unwrap().count(), store.list("chunks").unwrap().len());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_propfind_answer_gives_the_names_and_skips_folders() {
        let xml = "<d:multistatus><d:response><d:href>/s/chunks/</d:href></d:response><d:response><d:href>/s/chunks/ab12</d:href></d:response><D:response><D:href>/s/chunks/cd%20</D:href></D:response><d:response><d:href> /s/chunks/ef-9.x </d:href></d:response></d:multistatus>";
        assert_eq!(hrefs(xml), ["ab12", "ef-9.x"]);
    }

    #[test]
    fn nothing_in_the_store_is_readable_without_the_passphrase() {
        let base = scratch("secret");
        let root = tree(&base, "TOPSECRET-NOTE");
        let store = Folder(base.join("store"));
        backup_to(&root, &store, "a long passphrase", "s").unwrap();
        // No file of the store holds the text, and the wrong passphrase opens nothing.
        for entry in walk(&base.join("store")) {
            let bytes = fs::read(&entry).unwrap();
            assert!(!bytes.windows(14).any(|w| w == b"TOPSECRET-NOTE") && !bytes.windows(11).any(|w| w == b"budi:x:1000"));
        }
        let to = base.join("to");
        assert!(restore_from(&to, &store, "another passphrase", None).is_err());
        assert!(!to.exists(), "a wrong passphrase writes nothing");
        // A second store with the same files and passphrase names its chunks differently.
        let other = Folder(base.join("other"));
        backup_to(&root, &other, "a long passphrase", "s").unwrap();
        let ls = |p: &Path| -> Vec<String> { let mut v: Vec<String> = fs::read_dir(p.join("chunks")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect(); v.sort(); v };
        assert_ne!(ls(&base.join("store")), ls(&base.join("other")));
        let _ = fs::remove_dir_all(&base);
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
        }
        out
    }

    #[test]
    fn a_damaged_or_missing_chunk_changes_nothing() {
        let base = scratch("damage");
        let root = tree(&base, "note");
        let store = Folder(base.join("store"));
        backup_to(&root, &store, "a long passphrase", "s").unwrap();
        let to = base.join("to");
        fs::create_dir_all(to.join("etc")).unwrap();
        fs::write(to.join("etc/passwd"), "old").unwrap();
        let mut chunks: Vec<PathBuf> = fs::read_dir(base.join("store/chunks")).unwrap().map(|e| e.unwrap().path()).collect();
        chunks.sort();
        // A flipped bit in the middle of the stream.
        let victim = &chunks[chunks.len() / 2];
        let good = fs::read(victim).unwrap();
        let mut bad = good.clone();
        bad[good.len() / 2] ^= 1;
        fs::write(victim, &bad).unwrap();
        assert!(restore_from(&to, &store, "a long passphrase", None).is_err());
        // A chunk taken away.
        fs::remove_file(victim).unwrap();
        assert!(restore_from(&to, &store, "a long passphrase", None).is_err());
        assert_eq!(fs::read_to_string(to.join("etc/passwd")).unwrap(), "old");
        // And with it back, it works.
        fs::write(victim, &good).unwrap();
        restore_from(&to, &store, "a long passphrase", None).unwrap();
        assert_eq!(fs::read_to_string(to.join("etc/passwd")).unwrap(), "budi:x:1000");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn names_of_snapshots_are_plain() {
        let base = scratch("names");
        let root = tree(&base, "x");
        let store = Folder(base.join("store"));
        for bad in ["", "../x", "a/b", ".hidden", "a b"] {
            assert!(backup_to(&root, &store, "a long passphrase", bad).is_err(), "{:?}", bad);
        }
        assert!(unhex(&"ab".repeat(32)).is_some() && unhex("zz").is_none() && unhex(&"AB".repeat(33)).is_none());
        let _ = fs::remove_dir_all(&base);
    }
}
