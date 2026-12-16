//! Checksum tools (md5sum, sha*sum with -c) and base64/base32.

use std::fs;
use std::io::{self, Read, Write};

use sha2::Digest;

use super::{path, Opts};

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "md5sum" | "sha1sum" | "sha224sum" | "sha256sum" | "sha384sum" | "sha512sum" => sums(name, args),
        "base64" => base_n(name, args, true),
        "base32" => base_n(name, args, false),
        _ => return None,
    })
}

fn feed<D: Digest>(r: &mut dyn Read) -> io::Result<String> {
    let mut h = D::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{:02x}", b)).collect())
}

fn digest_of(algo: &str, r: &mut dyn Read) -> io::Result<String> {
    match algo {
        "md5sum" => {
            let mut c = md5::Context::new();
            let mut buf = [0u8; 65536];
            loop {
                let n = r.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                c.consume(&buf[..n]);
            }
            Ok(format!("{:x}", c.finalize()))
        }
        "sha1sum" => feed::<sha1::Sha1>(r),
        "sha224sum" => feed::<sha2::Sha224>(r),
        "sha384sum" => feed::<sha2::Sha384>(r),
        "sha512sum" => feed::<sha2::Sha512>(r),
        _ => feed::<sha2::Sha256>(r),
    }
}

fn open(name: &str) -> io::Result<Box<dyn Read>> {
    if name == "-" {
        Ok(Box::new(io::stdin()))
    } else {
        Ok(Box::new(fs::File::open(path(name))?))
    }
}

/// File names with a backslash or newline are escaped in the output, as GNU does.
fn escape(name: &str) -> (String, bool) {
    if name.contains('\\') || name.contains('\n') {
        (name.replace('\\', "\\\\").replace('\n', "\\n"), true)
    } else {
        (name.to_string(), false)
    }
}

fn unescape(name: &str) -> String {
    let mut out = String::new();
    let mut it = name.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(o) => {
                    out.push('\\');
                    out.push(o)
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c)
        }
    }
    out
}

fn sums(name: &str, args: &[String]) -> Res {
    let args = super::longopts::expand(name, args);
    let o = Opts::parse(&args, "bctwzqSIT", "")?;
    let _ = o.has('w');
    let quiet = o.has('q');
    let status = o.has('S');
    let term = if o.has('z') { '\0' } else { '\n' };
    let mut files = o.args.clone();
    if files.is_empty() {
        files.push("-".into());
    }
    let algo = name;
    if o.has('c') {
        let mut bad_files = 0;
        let (mut failed, mut unreadable, mut improper) = (0, 0, 0);
        for f in &files {
            let mut text = String::new();
            if let Err(e) = open(f).and_then(|mut r| r.read_to_string(&mut text)) {
                eprintln!("{}: {}: {}", name, f, super::emsg(&e));
                bad_files += 1;
                continue;
            }
            let mut checked = 0;
            for line in text.lines() {
                if line.is_empty() {
                    continue;
                }
                let (line, esc) = match line.strip_prefix('\\') {
                    Some(l) => (l, true),
                    None => (line, false),
                };
                // "HASH  NAME", "HASH *NAME" or BSD "ALGO (NAME) = HASH".
                let parsed = if let Some((l, h)) = line.split_once(") = ").filter(|_| line.contains(" (")) {
                    l.split_once(" (").map(|(_, n)| (h.to_string(), n.to_string()))
                } else {
                    line.split_once(' ')
                        .filter(|(h, rest)| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()) && !rest.is_empty())
                        .map(|(h, rest)| (h.to_string(), rest[1..].to_string()))
                };
                let Some((want, file)) = parsed else {
                    improper += 1;
                    continue;
                };
                let file = if esc { unescape(&file) } else { file };
                checked += 1;
                match open(&file).and_then(|mut r| digest_of(algo, &mut r)) {
                    Ok(h) if h.eq_ignore_ascii_case(&want) => {
                        if !quiet && !status {
                            println!("{}: OK", file);
                        }
                    }
                    Ok(_) => {
                        failed += 1;
                        if !status {
                            println!("{}: FAILED", file);
                        }
                    }
                    Err(e) => {
                        if o.has('I') && e.kind() == io::ErrorKind::NotFound {
                            continue;
                        }
                        unreadable += 1;
                        if !status {
                            println!("{}: FAILED open or read", file);
                            eprintln!("{}: {}: {}", name, file, super::emsg(&e));
                        }
                    }
                }
            }
            if checked == 0 && !status {
                eprintln!("{}: {}: no properly formatted checksum lines found", name, f);
                bad_files += 1;
            }
        }
        if improper > 0 && !status {
            eprintln!("{}: WARNING: {} line{} improperly formatted", name, improper, if improper == 1 { " is" } else { "s are" });
        }
        if unreadable > 0 && !status {
            eprintln!("{}: WARNING: {} listed file{} could not be read", name, unreadable, if unreadable == 1 { "" } else { "s" });
        }
        if failed > 0 && !status {
            eprintln!("{}: WARNING: {} computed checksum{} did NOT match", name, failed, if failed == 1 { "" } else { "s" });
        }
        return Ok(if failed > 0 || unreadable > 0 || bad_files > 0 { 1 } else { 0 });
    }
    let mut rc = 0;
    let out = io::stdout();
    let mut out = out.lock();
    for f in &files {
        match open(f).and_then(|mut r| digest_of(algo, &mut r)) {
            Ok(h) => {
                let (shown, esc) = escape(f);
                let bsd = o.has('T');
                if bsd {
                    let tag = match name {
                        "md5sum" => "MD5",
                        "sha1sum" => "SHA1",
                        "sha224sum" => "SHA224",
                        "sha384sum" => "SHA384",
                        "sha512sum" => "SHA512",
                        _ => "SHA256",
                    };
                    let _ = write!(out, "{}{} ({}) = {}{}", if esc { "\\" } else { "" }, tag, shown, h, term);
                } else {
                    let _ = write!(out, "{}{}  {}{}", if esc { "\\" } else { "" }, h, shown, term);
                }
            }
            Err(e) => {
                eprintln!("{}: {}: {}", name, f, super::emsg(&e));
                rc = 1;
            }
        }
    }
    Ok(rc)
}

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn encode(data: &[u8], b64: bool) -> String {
    let alphabet = if b64 { B64 } else { B32 };
    let (bits, group) = if b64 { (6, 3) } else { (5, 5) };
    let mut out = String::new();
    for chunk in data.chunks(group) {
        let mut acc: u64 = 0;
        for i in 0..group {
            acc = acc << 8 | *chunk.get(i).unwrap_or(&0) as u64;
        }
        let total_bits = group * 8;
        let chars = total_bits.div_ceil(bits);
        let used = (chunk.len() * 8).div_ceil(bits);
        for i in 0..chars {
            if i < used {
                let shift = total_bits as i64 - (i as i64 + 1) * bits as i64;
                let v = if shift >= 0 { acc >> shift } else { acc << -shift } & ((1 << bits) - 1);
                out.push(alphabet[v as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn decode(text: &[u8], b64: bool, ignore_garbage: bool) -> Result<Vec<u8>, ()> {
    let alphabet = if b64 { B64 } else { B32 };
    let bits = if b64 { 6 } else { 5 };
    let mut out = Vec::new();
    let (mut acc, mut n) = (0u32, 0);
    let mut padding = 0;
    for &c in text {
        if c == b'\n' || c == b'\r' {
            continue;
        }
        if c == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return Err(());
        }
        match alphabet.iter().position(|&a| a == c) {
            Some(v) => {
                acc = acc << bits | v as u32;
                n += bits;
                while n >= 8 {
                    n -= 8;
                    out.push((acc >> n) as u8);
                    acc &= (1 << n) - 1;
                }
            }
            None if ignore_garbage => {}
            None => return Err(()),
        }
    }
    Ok(out)
}

fn base_n(name: &str, args: &[String], b64: bool) -> Res {
    let args = super::longopts::expand(name, args);
    let o = Opts::parse(&args, "di", "w")?;
    let wrap: usize = match o.value('w') {
        Some(w) => w.parse().map_err(|_| format!("invalid wrap size: '{}'", w))?,
        None => 76,
    };
    let file = o.args.first().map(String::as_str).unwrap_or("-");
    let mut data = Vec::new();
    open(file).and_then(|mut r| r.read_to_end(&mut data)).map_err(|e| format!("{}: {}", file, super::emsg(&e)))?;
    let mut out = io::stdout().lock();
    if o.has('d') {
        match decode(&data, b64, o.has('i')) {
            Ok(v) => {
                let _ = out.write_all(&v);
                Ok(0)
            }
            Err(()) => {
                let _ = out.flush();
                Err("invalid input".into())
            }
        }
    } else {
        let s = encode(&data, b64);
        if wrap == 0 {
            let _ = out.write_all(s.as_bytes());
        } else {
            for line in s.as_bytes().chunks(wrap) {
                let _ = out.write_all(line);
                let _ = out.write_all(b"\n");
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        assert_eq!(encode(b"hello", true), "aGVsbG8=");
        assert_eq!(encode(b"", true), "");
        assert_eq!(encode(b"ab", true), "YWI=");
        assert_eq!(decode(b"aGVsbG8=\n", true, false).unwrap(), b"hello");
        assert!(decode(b"a!b", true, false).is_err());
    }

    #[test]
    fn base32_matches_rfc() {
        assert_eq!(encode(b"foobar", false), "MZXW6YTBOI======");
        assert_eq!(encode(b"f", false), "MY======");
        assert_eq!(decode(b"MZXW6YTBOI======", false, false).unwrap(), b"foobar");
    }

    #[test]
    fn known_digests() {
        let d = |a: &str, s: &str| digest_of(a, &mut s.as_bytes()).unwrap();
        assert_eq!(d("md5sum", "abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(d("sha1sum", "abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(d("sha224sum", "abc"), "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7");
        assert!(d("sha512sum", "abc").starts_with("ddaf35a193617aba"));
        assert!(d("sha384sum", "abc").starts_with("cb00753f45a35e8b"));
        assert!(d("sha256sum", "abc").starts_with("ba7816bf8f01cfea"));
    }
}
