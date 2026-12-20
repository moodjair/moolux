//! `moolux pkg`: programs that are not part of the system image. Each one is a single static
//! binary, downloaded from the project's own release page and checked against a SHA-256
//! written down here, so a changed or tampered file is refused whatever the network does.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

include!("pkg_index.rs");

const USAGE: &str = "usage:
  moolux pkg list                    what can be installed, and what is
  moolux pkg search WORD...          programs whose name or description has every word
  moolux pkg install NAME...         download, check and install into /data/bin
  moolux pkg remove NAME...
  moolux pkg info NAME
  moolux pkg check                   fetch the newest signed list; what has a newer version
  moolux pkg update [NAME...]        check, then upgrade what is installed (also: upgrade)
Your own entries go in /etc/pkg.list, one per line:
  NAME VERSION SHA256 FILE-IN-ARCHIVE URL  description";

struct Entry {
    name: String,
    version: String,
    sha256: String,
    member: String,
    url: String,
    about: String,
}

fn parse_line(line: &str) -> Option<Entry> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut it = line.splitn(6, char::is_whitespace);
    let (name, version, sha256, member, url) = (it.next()?, it.next()?, it.next()?, it.next()?, it.next()?);
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if name.is_empty() || name.starts_with('.') || name.contains('/') {
        return None;
    }
    Some(Entry {
        name: name.into(),
        version: version.into(),
        sha256: sha256.to_ascii_lowercase(),
        member: member.into(),
        url: url.into(),
        about: it.next().unwrap_or("").trim().into(),
    })
}

/// Where `check` gets the list: `pkg.list` and `pkg.list.sig` under this address.
const SOURCE: &str = "https://github.com/moodjair/moolux/releases/download/pkg-index";

/// The entries of a downloaded list and its serial, but only if `key` signed it. The first
/// line is `moolux-pkg 1 SERIAL`; every program in it must come over HTTPS.
fn signed_list(text: &[u8], signature: &[u8], key: &[u8]) -> Result<(u64, Vec<Entry>), String> {
    if !crate::slots::signed_by(key, text, signature) {
        return Err("the program list is not signed with this system's key".into());
    }
    let text = std::str::from_utf8(text).map_err(|_| "the program list is not text")?;
    let mut lines = text.lines();
    let serial = lines.next().and_then(|l| l.strip_prefix("moolux-pkg 1 ")).and_then(|n| n.parse().ok()).ok_or("this is not a program list")?;
    Ok((serial, lines.filter_map(parse_line).filter(|e| e.url.starts_with("https://")).collect()))
}

fn key() -> Result<Vec<u8>, String> {
    crate::slots::pinned_key().ok_or_else(|| "this system was built without an update key, so no downloaded list can be trusted".into())
}

/// The list `check` saved, checked again on every read.
fn saved_list() -> Option<(u64, Vec<Entry>)> {
    let dir = root().join("pkg");
    let (text, signature) = (fs::read(dir.join(".index")).ok()?, fs::read(dir.join(".index.sig")).ok()?);
    signed_list(&text, &signature, &key().ok()?).ok()
}

fn merge(all: &mut Vec<Entry>, newer: impl IntoIterator<Item = Entry>) {
    for e in newer {
        all.retain(|x| x.name != e.name);
        all.push(e);
    }
}

/// Fetch the signed list and keep it, unless it is older than what this system knows.
fn refresh() -> Result<(), String> {
    let key = key()?;
    let source = std::env::var("MOOLUX_PKG_SOURCE").unwrap_or_else(|_| SOURCE.into());
    let dir = root().join("pkg");
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {} (is the data disk mounted?)", dir.display(), e))?;
    let (new, new_signature) = (dir.join(".index.new"), dir.join(".index.sig.new"));
    let result = (|| {
        download(&format!("{}/pkg.list", source), &new)?;
        download(&format!("{}/pkg.list.sig", source), &new_signature)?;
        let read = |p: &PathBuf| fs::read(p).map_err(|e| format!("{}: {}", p.display(), e));
        let (serial, _) = signed_list(&read(&new)?, &read(&new_signature)?, &key)?;
        if serial < saved_list().map_or(0, |l| l.0) {
            return Err("the server has an older list than the one already here; keeping ours".into());
        }
        fs::rename(&new, dir.join(".index")).and_then(|()| fs::rename(&new_signature, dir.join(".index.sig"))).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_file(&new);
    let _ = fs::remove_file(&new_signature);
    result
}

/// Installed programs whose listed version is not the installed one.
fn behind(all: &[Entry]) -> Vec<&Entry> {
    all.iter().filter(|e| installed(&e.name).is_some_and(|v| v != e.version)).collect()
}

/// A line with this in place of a file name is the newest version of a program in the
/// desktop's Software, not something `pkg` installs itself.
const APP: &str = "@app";

/// When this image was built (`serial` in its release note, UTC YYYYMMDDHHMMSS). Only a list
/// made after that is used, so a list published earlier can never take a newer image back.
fn built() -> u64 {
    fs::read_to_string(crate::updater::RELEASE).map_or(0, |t| serial_of(&t))
}

fn serial_of(release: &str) -> u64 {
    release.lines().find_map(|l| l.strip_prefix("serial=")).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// What a newer signed list says about one of those, as `VERSION SHA256 URL`.
fn app_line(list: Option<(u64, Vec<Entry>)>, built: u64, name: &str) -> Option<String> {
    let (serial, list) = list?;
    let e = list.into_iter().find(|e| e.member == APP && e.name == name)?;
    (serial > built).then(|| format!("{} {} {}", e.version, e.sha256, e.url))
}

fn entries() -> Vec<Entry> {
    let mut all: Vec<Entry> = INDEX.lines().filter_map(parse_line).collect();
    if let Some((serial, newer)) = saved_list() {
        if serial > built() {
            merge(&mut all, newer.into_iter().filter(|e| e.member != APP));
        }
    }
    // Entries the user wrote come later and win.
    let list = std::env::var("MOOLUX_PKG_LIST").unwrap_or_else(|_| "/etc/pkg.list".into());
    if let Ok(text) = fs::read_to_string(list) {
        for e in text.lines().filter_map(parse_line) {
            all.retain(|x| x.name != e.name);
            all.push(e);
        }
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// Every word is in the name or the description.
fn matches(e: &Entry, words: &[String]) -> bool {
    let text = format!("{} {}", e.name, e.about).to_lowercase();
    words.iter().all(|w| text.contains(&w.to_lowercase()))
}

fn root() -> PathBuf {
    PathBuf::from(std::env::var("MOOLUX_PKG_DIR").unwrap_or_else(|_| "/data".into()))
}

fn installed(name: &str) -> Option<String> {
    fs::read_to_string(root().join("pkg").join(name)).ok().map(|t| t.split_whitespace().next().unwrap_or("").to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Download into `dest`, returning the SHA-256 of what arrived.
fn download(url: &str, dest: &PathBuf) -> Result<String, String> {
    let mut opts = moolux_fetch::Options::new();
    let mut response = match moolux_fetch::request(url, &opts) {
        Ok(r) => r,
        // A clock that is wrong makes every certificate look expired. The SHA-256 below still
        // decides whether the file is the right one, so carry on without the certificate check.
        Err(e) if e.contains("NotValidYet") || e.contains("Expired") || e.contains("not valid") => {
            eprintln!("pkg: the certificate was refused ({}); the clock may be wrong. Checking by SHA-256 only.", e);
            opts.verify = false;
            moolux_fetch::request(url, &opts)?
        }
        Err(e) => return Err(e),
    };
    if response.status != 200 {
        return Err(format!("the server answered {} for {}", response.status, url));
    }
    let total = response.content_length();
    let mut file = fs::File::create(dest).map_err(|e| format!("{}: {}", dest.display(), e))?;
    let (mut hash, mut done, mut buf) = (Sha256::new(), 0u64, vec![0u8; 65536]);
    let mut shown = 0u64;
    loop {
        let n = response.read(&mut buf).map_err(|e| format!("download: {}", e))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| format!("{}: {}", dest.display(), e))?;
        done += n as u64;
        if done - shown >= 1 << 20 {
            shown = done;
            match total {
                Some(t) => eprint!("\r  {} of {} MB", done >> 20, t >> 20),
                None => eprint!("\r  {} MB", done >> 20),
            }
        }
    }
    eprint!("\r                    \r");
    Ok(hex(&hash.finalize()))
}

/// Pull one file out of a .tar.gz (or take the file as it is, for a plain binary).
fn extract(archive: &PathBuf, e: &Entry, out: &PathBuf) -> Result<(), String> {
    if e.url.ends_with(".zip") {
        return extract_zip(archive, &e.member, out);
    }
    let is_archive = e.url.ends_with(".tar.gz") || e.url.ends_with(".tgz");
    if !is_archive {
        fs::copy(archive, out).map_err(|e| e.to_string())?;
        return Ok(());
    }
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(GzDecoder::new(file));
    for entry in tar.entries().map_err(|e| format!("not a readable archive: {}", e))? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        if path.file_name().is_some_and(|n| n == e.member.as_str()) {
            let mut dest = fs::File::create(out).map_err(|e| format!("{}: {}", out.display(), e))?;
            std::io::copy(&mut entry, &mut dest).map_err(|e| format!("{}: {}", out.display(), e))?;
            return Ok(());
        }
    }
    Err(format!("'{}' is not in the archive", e.member))
}

/// Pull one file out of a .zip, matched by its last path component.
fn extract_zip(archive: &PathBuf, member: &str, out: &PathBuf) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("not a readable archive: {}", e))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() || entry.name().map_or(true, |n| n.rsplit('/').next() != Some(member)) {
            continue;
        }
        let mut dest = fs::File::create(out).map_err(|e| format!("{}: {}", out.display(), e))?;
        std::io::copy(&mut entry, &mut dest).map_err(|e| format!("{}: {}", out.display(), e))?;
        return Ok(());
    }
    Err(format!("'{}' is not in the archive", member))
}

fn install_one(e: &Entry) -> Result<(), String> {
    if installed(&e.name).as_deref() == Some(e.version.as_str()) && root().join("bin").join(&e.name).exists() {
        println!("{} {} is already installed", e.name, e.version);
        return Ok(());
    }
    let (bin, state) = (root().join("bin"), root().join("pkg"));
    for d in [&bin, &state] {
        fs::create_dir_all(d).map_err(|err| format!("{}: {} (is the data disk mounted?)", d.display(), err))?;
    }
    println!("{} {}: downloading...", e.name, e.version);
    let temp = state.join(format!(".{}.download", e.name));
    let staged = bin.join(format!(".{}.new", e.name));
    let result = download(&e.url, &temp).and_then(|sum| {
        if sum != e.sha256 {
            return Err(format!(
                "the download does not match the expected SHA-256, so it was NOT installed\n  expected {}\n  got      {}",
                e.sha256, sum
            ));
        }
        extract(&temp, e, &staged)?;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        fs::rename(&staged, bin.join(&e.name)).map_err(|e| e.to_string())?;
        fs::write(state.join(&e.name), format!("{} {}\n", e.version, e.sha256)).map_err(|e| e.to_string())
    });
    let _ = fs::remove_file(&temp);
    let _ = fs::remove_file(&staged);
    result?;
    println!("{} {} installed in {}", e.name, e.version, bin.display());
    Ok(())
}

fn find<'a>(all: &'a [Entry], name: &str) -> Result<&'a Entry, String> {
    all.iter().find(|e| e.name == name).ok_or_else(|| format!("unknown program '{}' (moolux pkg list)", name))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let all = entries();
    match args.first().map(String::as_str).or(Some("list")) {
        Some(verb @ ("list" | "search")) => {
            if verb == "search" && args.len() < 2 {
                return Err(USAGE.into());
            }
            println!("{:<10} {:<9} {:<4} ABOUT", "NAME", "VERSION", "HAVE");
            for e in all.iter().filter(|e| matches(e, args.get(1..).unwrap_or_default())) {
                let have = match installed(&e.name) {
                    Some(v) if v == e.version => "yes",
                    Some(_) => "old",
                    None => "",
                };
                println!("{:<10} {:<9} {:<4} {}", e.name, e.version, have, e.about);
            }
            Ok(())
        }
        Some("install") => {
            if args.len() < 2 {
                return Err(USAGE.into());
            }
            let mut failed = Vec::new();
            for name in &args[1..] {
                if let Err(err) = find(&all, name).and_then(install_one) {
                    eprintln!("pkg: {}: {}", name, err);
                    failed.push(name.as_str());
                }
            }
            if failed.is_empty() { Ok(()) } else { Err(format!("not installed: {}", failed.join(" "))) }
        }
        // For `desk`: nothing is printed when the built-in version is the one to use.
        Some("app") => {
            if let Some(line) = app_line(saved_list(), built(), args.get(1).ok_or(USAGE)?) {
                println!("{}", line);
            }
            Ok(())
        }
        Some("check") => {
            refresh()?;
            let all = entries();
            let old = behind(&all);
            for e in &old {
                println!("update {} {}", e.name, e.version);
            }
            println!("{} update(s)", old.len());
            Ok(())
        }
        Some("update" | "upgrade") => {
            refresh()?;
            let all = entries();
            let mut failed = Vec::new();
            for e in behind(&all) {
                if args.len() > 1 && !args[1..].contains(&e.name) {
                    continue;
                }
                if let Err(err) = install_one(e) {
                    eprintln!("pkg: {}: {}", e.name, err);
                    failed.push(e.name.clone());
                }
            }
            if failed.is_empty() { Ok(()) } else { Err(format!("not updated: {}", failed.join(" "))) }
        }
        Some("remove") => {
            if args.len() < 2 {
                return Err(USAGE.into());
            }
            for name in &args[1..] {
                if installed(name).is_none() {
                    return Err(format!("'{}' is not installed", name));
                }
                let _ = fs::remove_file(root().join("bin").join(name));
                let _ = fs::remove_file(root().join("pkg").join(name));
                println!("{} removed", name);
            }
            Ok(())
        }
        Some("info") => {
            let e = find(&all, args.get(1).ok_or(USAGE)?)?;
            println!("{} {}\n  {}\n  from   {}\n  sha256 {}\n  state  {}", e.name, e.version, e.about, e.url, e.sha256,
                installed(&e.name).map_or("not installed".to_string(), |v| format!("installed ({})", v)));
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let sha = "a".repeat(64);
        let e = parse_line(&format!("rg 1.0 {} rg https://x.example/rg.tar.gz  cari teks", sha)).unwrap();
        assert_eq!((e.name.as_str(), e.member.as_str(), e.about.as_str()), ("rg", "rg", "cari teks"));
        assert!(parse_line("# comment").is_none());
        assert!(parse_line("rg 1.0 short rg https://x").is_none());
        assert!(parse_line(&format!("../x 1 {} x https://x", sha)).is_none());
        assert!(INDEX.lines().filter_map(parse_line).count() >= 8, "the built-in index must parse");
    }

    #[test]
    fn search_takes_every_word() {
        let e = parse_line(&format!("rg 1.0 {} rg https://x.example/rg.tar.gz Search text in files", "a".repeat(64))).unwrap();
        let words = |w: &str| w.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(matches(&e, &words("TEXT rg")) && matches(&e, &[]));
        assert!(!matches(&e, &words("text video")));
    }

    #[test]
    fn only_a_list_signed_with_the_key_is_read() {
        use ed25519_dalek::{Signer, SigningKey};
        let ours = SigningKey::from_bytes(&[7; 32]);
        let key = ours.verifying_key().to_bytes();
        let sha = "a".repeat(64);
        let text = format!("moolux-pkg 1 20270101000000\nrg 2.0 {sha} rg https://x.example/rg.tar.gz a\nbad 1 {sha} bad http://x.example/bad b\n");
        let signature = ours.sign(text.as_bytes()).to_bytes();
        let (serial, list) = signed_list(text.as_bytes(), &signature, &key).unwrap();
        assert_eq!((serial, list.len(), list[0].version.as_str()), (20270101000000, 1, "2.0"));
        // Changed after signing, signed by somebody else, or not a list at all.
        assert!(signed_list(text.replace("2.0", "3.0").as_bytes(), &signature, &key).is_err());
        let other = SigningKey::from_bytes(&[8; 32]).sign(text.as_bytes()).to_bytes();
        assert!(signed_list(text.as_bytes(), &other, &key).is_err());
        let plain = "rg 2.0\n";
        assert!(signed_list(plain.as_bytes(), &ours.sign(plain.as_bytes()).to_bytes(), &key).is_err());
    }

    #[test]
    fn software_versions_come_only_from_a_newer_list() {
        let line = format!("tool 2.0 {} @app https://x.example/tool.tgz a", "b".repeat(64));
        let list = |serial| Some((serial, vec![parse_line(&line).unwrap()]));
        let built = serial_of("version=7.0.0\nserial=20261213130751\n");
        assert_eq!(built, 20261213130751);
        assert_eq!(app_line(list(built + 1), built, "tool").unwrap(), format!("2.0 {} https://x.example/tool.tgz", "b".repeat(64)));
        // A list as old as the image, or older, changes nothing.
        assert!(app_line(list(built), built, "tool").is_none());
        assert!(app_line(list(built - 1), built, "tool").is_none());
        assert!(app_line(list(built + 1), built, "other").is_none());
        assert!(app_line(None, built, "tool").is_none());
    }

    #[test]
    fn built_in_index_is_pinned_and_complete() {
        let all: Vec<Entry> = INDEX.lines().filter_map(parse_line).collect();
        // Every line of the index parsed (a typo would silently drop a program).
        assert_eq!(all.len(), INDEX.lines().filter(|l| !l.trim().is_empty()).count());
        for name in ["rg", "fd", "dust", "procs", "tokei", "hyperfine", "zoxide", "just", "gping", "cloudflared", "tn5250", "fzf", "jq", "btm", "zellij", "miniserve", "gix"] {
            assert!(all.iter().any(|e| e.name == name), "{} is missing", name);
        }
        for e in &all {
            assert!(e.url.starts_with("https://"), "{}: not HTTPS", e.name);
            // Some projects release the bare program, not an archive (`extract` copies those as they are).
            let bare = ["cloudflared", "tn5250", "jq", "miniserve"];
            assert!(e.url.ends_with(".tar.gz") || e.url.ends_with(".zip") || bare.contains(&e.name.as_str()), "{}: unsupported archive", e.name);
        }
        let mut sums: Vec<&str> = all.iter().map(|e| e.sha256.as_str()).collect();
        sums.sort();
        sums.dedup();
        assert_eq!(sums.len(), all.len(), "two programs share a checksum");
    }

    #[test]
    fn zip_member_is_found_by_file_name() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("moolux-pkg-zip-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("a.zip");
        {
            let mut z = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("docs/README", opts).unwrap();
            z.write_all(b"no").unwrap();
            z.start_file("bin/tool", opts).unwrap();
            z.write_all(b"binary").unwrap();
            z.finish().unwrap();
        }
        let out = dir.join("out");
        extract_zip(&archive, "tool", &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"binary");
        assert!(extract_zip(&archive, "missing", &out).unwrap_err().contains("not in the archive"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Serve one file over HTTP on a local port, once per connection.
    fn serve(body: Vec<u8>) -> String {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{}/tool.tar.gz", port)
    }

    #[test]
    fn install_checks_the_pinned_sha256() {
        let dir = std::env::temp_dir().join(format!("moolux-pkg-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "tool-1.0/tool", &b"hello"[..]).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar.into_inner().unwrap()).unwrap();
        let archive = gz.finish().unwrap();
        let sum = hex(&Sha256::digest(&archive));
        let url = serve(archive);
        std::env::set_var("MOOLUX_PKG_DIR", &dir);
        let good = parse_line(&format!("tool 1.0 {} tool {} test", sum, url)).unwrap();
        install_one(&good).unwrap();
        let bin = dir.join("bin/tool");
        assert_eq!(fs::read(&bin).unwrap(), b"hello");
        assert_eq!(fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(installed("tool").as_deref(), Some("1.0"));
        // A different checksum refuses the same bytes and leaves nothing behind.
        fs::remove_file(&bin).unwrap();
        fs::remove_file(dir.join("pkg/tool")).unwrap();
        let bad = parse_line(&format!("tool 1.0 {} tool {} test", "0".repeat(64), url)).unwrap();
        let err = install_one(&bad).unwrap_err();
        assert!(err.contains("does not match"), "{}", err);
        assert!(!bin.exists() && installed("tool").is_none());
        std::env::remove_var("MOOLUX_PKG_DIR");
        fs::remove_dir_all(&dir).unwrap();
    }
}
