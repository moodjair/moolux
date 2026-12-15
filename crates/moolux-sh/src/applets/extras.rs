//! Standard POSIX/Linux CLI applets (`nproc`, `lscpu`, `groups`, `getent`, `base64`,
//! `md5sum`, `sha1sum`, `sha512sum`, `hexdump`, `xxd`, `od`, `strings`, `tree`,
//! `tac`, `rev`, `nl`, `fold`, `paste`, `join`, `split`, `dig`).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::UdpSocket;
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha512};

use super::{each_input, lines, open_input, path, read_all};

type Res = Result<i32, String>;

pub fn run(name: &str, args: &[String]) -> Option<Res> {
    Some(match name {
        "nproc" => nproc(args),
        "lscpu" => lscpu(args),
        "groups" => groups(args),
        "getent" => getent(args),
        "base64" => cmd_base64(args),
        "md5sum" => checksum_cmd("md5sum", args, md5_hex),
        "sha1sum" => checksum_cmd("sha1sum", args, sha1_hex),
        "sha512sum" => checksum_cmd("sha512sum", args, sha512_hex),
        "hexdump" => hexdump(args),
        "xxd" => xxd(args),
        "od" => od(args),
        "strings" => strings_cmd(args),
        "tree" => tree(args),
        "tac" => tac(args),
        "rev" => rev(args),
        "nl" => nl(args),
        "fold" => fold(args),
        "paste" => paste(args),
        "join" => join(args),
        "split" => split(args),
        "dig" => dig(args),
        "xdg-open" => xdg_open(args),
        _ => return None,
    })
}

// --- nproc & lscpu -----------------------------------------------------------------------

fn count_cpus() -> usize {
    if let Ok(s) = fs::read_to_string("/proc/cpuinfo") {
        let n = s.lines().filter(|l| l.starts_with("processor")).count();
        if n > 0 {
            return n;
        }
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

fn nproc(args: &[String]) -> Res {
    let mut ignore = 0usize;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--all" {
            // already reports online/configured CPUs
        } else if let Some(v) = a.strip_prefix("--ignore=") {
            ignore = v.parse().map_err(|_| format!("invalid number: '{}'", v))?;
        } else if a == "--ignore" {
            i += 1;
            let v = args.get(i).ok_or("--ignore requires an argument")?;
            ignore = v.parse().map_err(|_| format!("invalid number: '{}'", v))?;
        } else if a.starts_with('-') {
            return Err(format!("unrecognized option '{}'", a));
        }
        i += 1;
    }
    let cpus = count_cpus().saturating_sub(ignore).max(1);
    println!("{}", cpus);
    Ok(0)
}

fn lscpu(_args: &[String]) -> Res {
    let info = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut cpus = 0usize;
    let mut vendor = String::new();
    let mut model = String::new();
    let mut mhz = String::new();
    let mut flags = String::new();
    for line in info.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "processor" => cpus += 1,
                "vendor_id" if vendor.is_empty() => vendor = v.to_string(),
                "model name" if model.is_empty() => model = v.to_string(),
                "cpu MHz" if mhz.is_empty() => mhz = v.to_string(),
                "flags" if flags.is_empty() => flags = v.to_string(),
                _ => {}
            }
        }
    }
    if cpus == 0 {
        cpus = count_cpus();
    }
    let arch = rustix::system::uname();
    println!("Architecture:        {}", arch.machine().to_string_lossy());
    println!("CPU op-mode(s):      32-bit, 64-bit");
    println!("CPU(s):              {}", cpus);
    if !vendor.is_empty() {
        println!("Vendor ID:           {}", vendor);
    }
    if !model.is_empty() {
        println!("Model name:          {}", model);
    }
    if !mhz.is_empty() {
        println!("CPU MHz:             {}", mhz);
    }
    if !flags.is_empty() {
        println!("Flags:               {}", flags);
    }
    Ok(0)
}

// --- groups & getent ---------------------------------------------------------------------

fn groups(args: &[String]) -> Res {
    let target_users: Vec<String> = if args.is_empty() {
        vec![super::user_name(rustix::process::getuid().as_raw())]
    } else {
        args.to_vec()
    };
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let group_file = fs::read_to_string("/etc/group").unwrap_or_default();

    let mut gid_to_name: HashMap<u32, String> = HashMap::new();
    let mut group_members: Vec<(String, Vec<String>)> = Vec::new();
    for line in group_file.lines() {
        let cols: Vec<&str> = line.split(':').collect();
        if cols.len() >= 4 {
            if let Ok(gid) = cols[2].parse::<u32>() {
                gid_to_name.insert(gid, cols[0].to_string());
            }
            let members: Vec<String> = cols[3]
                .split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            group_members.push((cols[0].to_string(), members));
        }
    }

    let mut rc = 0;
    for user in &target_users {
        let primary_gid = passwd.lines().find_map(|l| {
            let cols: Vec<&str> = l.split(':').collect();
            (cols.len() >= 4 && cols[0] == user)
                .then(|| cols[3].parse::<u32>().ok())
                .flatten()
        });
        let Some(pgid) = primary_gid else {
            eprintln!("groups: '{}': no such user", user);
            rc = 1;
            continue;
        };
        let mut names = Vec::new();
        if let Some(pg) = gid_to_name.get(&pgid) {
            names.push(pg.clone());
        } else {
            names.push(pgid.to_string());
        }
        for (gname, members) in &group_members {
            if members.iter().any(|m| m == user) && !names.contains(gname) {
                names.push(gname.clone());
            }
        }
        if args.is_empty() {
            println!("{}", names.join(" "));
        } else {
            println!("{} : {}", user, names.join(" "));
        }
    }
    Ok(rc)
}

fn getent(args: &[String]) -> Res {
    if args.is_empty() {
        return Err("usage: getent database [key ...]".into());
    }
    let db = args[0].as_str();
    let file_path = match db {
        "passwd" => "/etc/passwd",
        "group" => "/etc/group",
        "hosts" => "/etc/hosts",
        "services" => "/etc/services",
        "protocols" => "/etc/protocols",
        _ => return Err(format!("Unknown database: {}", db)),
    };
    let content = fs::read_to_string(file_path).map_err(|e| format!("{}: {}", file_path, e))?;
    let keys = &args[1..];
    if keys.is_empty() {
        for line in content.lines() {
            if !line.trim().is_empty() && !line.starts_with('#') {
                println!("{}", line);
            }
        }
        return Ok(0);
    }
    let mut found_all = true;
    for key in keys {
        let mut matched = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let hit = match db {
                "passwd" | "group" => {
                    let cols: Vec<&str> = trimmed.split(':').collect();
                    cols.first() == Some(&key.as_str()) || cols.get(2) == Some(&key.as_str())
                }
                _ => trimmed.split_whitespace().any(|w| w == key),
            };
            if hit {
                println!("{}", line);
                matched = true;
            }
        }
        if !matched {
            found_all = false;
        }
    }
    Ok(if found_all { 0 } else { 2 })
}

// --- base64 ------------------------------------------------------------------------------

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut vals = [0u8; 4];
    let mut pad = 0usize;
    let mut count = 0usize;
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    for &b in input {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            vals[count] = 0;
            pad += 1;
            count += 1;
        } else {
            if pad > 0 {
                return Err("invalid base64 padding".into());
            }
            let v = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(format!("invalid base64 byte: 0x{:02x}", b)),
            };
            vals[count] = v;
            count += 1;
        }
        if count == 4 {
            let n = ((vals[0] as u32) << 18)
                | ((vals[1] as u32) << 12)
                | ((vals[2] as u32) << 6)
                | (vals[3] as u32);
            out.push((n >> 16) as u8);
            if pad < 2 {
                out.push((n >> 8) as u8);
            }
            if pad < 1 {
                out.push(n as u8);
            }
            count = 0;
            pad = 0;
        }
    }
    if count != 0 {
        return Err("truncated base64 input".into());
    }
    Ok(out)
}

fn cmd_base64(args: &[String]) -> Res {
    let mut decode = false;
    let mut wrap = 76usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-d" || a == "--decode" {
            decode = true;
        } else if a == "-w" || a == "--wrap" {
            i += 1;
            let v = args.get(i).ok_or("-w requires an argument")?;
            wrap = v.parse().map_err(|_| format!("invalid wrap size: '{}'", v))?;
        } else if let Some(v) = a.strip_prefix("--wrap=") {
            wrap = v.parse().map_err(|_| format!("invalid wrap size: '{}'", v))?;
        } else if let Some(v) = a.strip_prefix("-w") {
            wrap = v.parse().map_err(|_| format!("invalid wrap size: '{}'", v))?;
        } else if a == "-i" || a == "--ignore-garbage" {
            // accepted for compatibility
        } else if a == "-" || !a.starts_with('-') {
            files.push(args[i].clone());
        } else {
            return Err(format!("invalid option '{}'", a));
        }
        i += 1;
    }

    let mut data = Vec::new();
    if files.is_empty() {
        let mut r = open_input("-").map_err(|e| e.to_string())?;
        data = read_all(&mut *r).map_err(|e| e.to_string())?;
    } else {
        for f in &files {
            let mut r = open_input(f).map_err(|e| format!("{}: {}", f, e))?;
            data.extend(read_all(&mut *r).map_err(|e| format!("{}: {}", f, e))?);
        }
    }

    let mut stdout = io::stdout().lock();
    if decode {
        let decoded = base64_decode(&data)?;
        stdout.write_all(&decoded).map_err(|e| e.to_string())?;
    } else {
        let encoded = base64_encode(&data);
        if wrap == 0 {
            stdout.write_all(encoded.as_bytes()).map_err(|e| e.to_string())?;
            if !encoded.is_empty() {
                stdout.write_all(b"\n").map_err(|e| e.to_string())?;
            }
        } else {
            for chunk in encoded.as_bytes().chunks(wrap) {
                stdout.write_all(chunk).map_err(|e| e.to_string())?;
                stdout.write_all(b"\n").map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(0)
}

// --- md5sum, sha1sum, sha512sum ----------------------------------------------------------

fn checksum_cmd(prog: &str, args: &[String], hasher: fn(&[u8]) -> String) -> Res {
    let mut check = false;
    let mut files = Vec::new();
    for a in args {
        if a == "-c" || a == "--check" {
            check = true;
        } else if a == "-b" || a == "--binary" || a == "-t" || a == "--text" {
            // standard mode
        } else {
            files.push(a.clone());
        }
    }
    if check {
        let inputs = if files.is_empty() {
            vec!["-".to_string()]
        } else {
            files
        };
        let mut rc = 0;
        for f in &inputs {
            let mut r = open_input(f).map_err(|e| format!("{}: {}", f, e))?;
            for line in lines(&mut *r) {
                let line = line.map_err(|e| e.to_string())?;
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let Some((expected, target)) = trimmed.split_once(char::is_whitespace) else {
                    continue;
                };
                let target = target.trim_start_matches([' ', '*']);
                match fs::read(path(target)) {
                    Ok(bytes) => {
                        let actual = hasher(&bytes);
                        if actual.eq_ignore_ascii_case(expected) {
                            println!("{}: OK", target);
                        } else {
                            println!("{}: FAILED", target);
                            rc = 1;
                        }
                    }
                    Err(e) => {
                        eprintln!("{}: {}: {}", prog, target, e);
                        rc = 1;
                    }
                }
            }
        }
        return Ok(rc);
    }

    Ok(each_input(prog, &files, |p, r| {
        let data = read_all(r)?;
        println!("{}  {}", hasher(&data), p);
        Ok(())
    }))
}

fn sha512_hex(data: &[u8]) -> String {
    let mut h = Sha512::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{:02x}", b)).collect()
}

/// Pure-Rust RFC 1321 MD5.
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]).rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Pure-Rust FIPS 180-4 SHA-1.
pub fn sha1_hex(data: &[u8]) -> String {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let (mut h0, mut h1, mut h2, mut h3, mut h4) = (
        0x67452301u32,
        0xefcdab89u32,
        0x98badcfeu32,
        0x10325476u32,
        0xc3d2e1f0u32,
    );
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32),
                _ => (b ^ c ^ d, 0xca62c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = String::with_capacity(40);
    for h in [h0, h1, h2, h3, h4] {
        out.push_str(&format!("{:08x}", h));
    }
    out
}

// --- hexdump, xxd, od, strings -----------------------------------------------------------

fn read_inputs(files: &[String]) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    if files.is_empty() {
        let mut r = open_input("-").map_err(|e| e.to_string())?;
        data = read_all(&mut *r).map_err(|e| e.to_string())?;
    } else {
        for f in files {
            let mut r = open_input(f).map_err(|e| format!("{}: {}", f, e))?;
            data.extend(read_all(&mut *r).map_err(|e| format!("{}: {}", f, e))?);
        }
    }
    Ok(data)
}

fn parse_len(s: &str) -> Result<usize, String> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).map_err(|_| format!("invalid hex number: '{}'", s))
    } else {
        s.parse::<usize>().map_err(|_| format!("invalid number: '{}'", s))
    }
}

fn hexdump(args: &[String]) -> Res {
    let mut canonical = false;
    let mut limit: Option<usize> = None;
    let mut skip = 0usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-C" => canonical = true,
            "-n" => {
                i += 1;
                limit = Some(parse_len(args.get(i).ok_or("-n requires an argument")?)?);
            }
            "-s" => {
                i += 1;
                skip = parse_len(args.get(i).ok_or("-s requires an argument")?)?;
            }
            "-x" | "-b" | "-c" | "-o" | "-d" => {}
            s if s.starts_with('-') && s != "-" => return Err(format!("invalid option '{}'", s)),
            _ => files.push(args[i].clone()),
        }
        i += 1;
    }

    let data = read_inputs(&files)?;
    let start = skip.min(data.len());
    let end = limit
        .map(|n| start.saturating_add(n).min(data.len()))
        .unwrap_or(data.len());
    let slice = &data[start..end];

    for (idx, chunk) in slice.chunks(16).enumerate() {
        let off = start + idx * 16;
        if canonical {
            print!("{:08x}  ", off);
            for j in 0..16 {
                if j == 8 {
                    print!(" ");
                }
                if j < chunk.len() {
                    print!("{:02x} ", chunk[j]);
                } else {
                    print!("   ");
                }
            }
            print!(" |");
            for &b in chunk {
                print!("{}", if (0x20..0x7f).contains(&b) { b as char } else { '.' });
            }
            println!("|");
        } else {
            print!("{:07x}", off);
            for pair in chunk.chunks(2) {
                let v = if pair.len() == 2 {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    pair[0] as u16
                };
                print!(" {:04x}", v);
            }
            println!();
        }
    }
    if !slice.is_empty() {
        println!("{:08x}", end);
    }
    Ok(0)
}

fn xxd(args: &[String]) -> Res {
    let mut reverse = false;
    let mut plain = false;
    let mut cols = 16usize;
    let mut limit: Option<usize> = None;
    let mut skip = 0usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-r" => reverse = true,
            "-p" => plain = true,
            "-c" => {
                i += 1;
                cols = parse_len(args.get(i).ok_or("-c requires an argument")?)?.max(1);
            }
            "-l" => {
                i += 1;
                limit = Some(parse_len(args.get(i).ok_or("-l requires an argument")?)?);
            }
            "-s" => {
                i += 1;
                skip = parse_len(args.get(i).ok_or("-s requires an argument")?)?;
            }
            s if s.starts_with('-') && s != "-" => return Err(format!("invalid option '{}'", s)),
            _ => files.push(args[i].clone()),
        }
        i += 1;
    }

    let data = read_inputs(&files)?;
    if reverse {
        let text = String::from_utf8_lossy(&data);
        let mut hex = String::new();
        if plain {
            for c in text.chars() {
                if c.is_ascii_hexdigit() {
                    hex.push(c);
                }
            }
        } else {
            for line in text.lines() {
                let body = line.split_once(':').map(|(_, r)| r).unwrap_or(line);
                let hex_part = body.split("  ").next().unwrap_or(body);
                for c in hex_part.chars() {
                    if c.is_ascii_hexdigit() {
                        hex.push(c);
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(hex.len() / 2);
        let bytes = hex.as_bytes();
        for pair in bytes.chunks_exact(2) {
            let s = std::str::from_utf8(pair).unwrap();
            let b = u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex '{}'", s))?;
            out.push(b);
        }
        io::stdout().write_all(&out).map_err(|e| e.to_string())?;
        return Ok(0);
    }

    let start = skip.min(data.len());
    let end = limit
        .map(|n| start.saturating_add(n).min(data.len()))
        .unwrap_or(data.len());
    let slice = &data[start..end];
    if plain {
        for chunk in slice.chunks(30) {
            for &b in chunk {
                print!("{:02x}", b);
            }
            println!();
        }
        return Ok(0);
    }
    for (idx, chunk) in slice.chunks(cols).enumerate() {
        print!("{:08x}: ", start + idx * cols);
        for j in 0..cols {
            if j < chunk.len() {
                print!("{:02x}", chunk[j]);
            } else {
                print!("  ");
            }
            if j % 2 == 1 {
                print!(" ");
            }
        }
        print!(" ");
        for &b in chunk {
            print!("{}", if (0x20..0x7f).contains(&b) { b as char } else { '.' });
        }
        println!();
    }
    Ok(0)
}

fn od(args: &[String]) -> Res {
    let mut addr_radix = 'o';
    let mut fmt = "o2".to_string();
    let mut limit: Option<usize> = None;
    let mut skip = 0usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-A" {
            i += 1;
            addr_radix = args
                .get(i)
                .and_then(|s| s.chars().next())
                .ok_or("-A requires an argument")?;
        } else if let Some(r) = a.strip_prefix("-A") {
            addr_radix = r.chars().next().ok_or("-A requires an argument")?;
        } else if a == "-t" {
            i += 1;
            fmt = args.get(i).ok_or("-t requires an argument")?.clone();
        } else if let Some(t) = a.strip_prefix("-t") {
            fmt = t.to_string();
        } else if a == "-N" {
            i += 1;
            limit = Some(parse_len(args.get(i).ok_or("-N requires an argument")?)?);
        } else if a == "-j" {
            i += 1;
            skip = parse_len(args.get(i).ok_or("-j requires an argument")?)?;
        } else if a == "-x" {
            fmt = "x2".to_string();
        } else if a == "-c" {
            fmt = "c".to_string();
        } else if a == "-b" {
            fmt = "o1".to_string();
        } else if a.starts_with('-') && a != "-" {
            return Err(format!("invalid option '{}'", a));
        } else {
            files.push(args[i].clone());
        }
        i += 1;
    }

    let data = read_inputs(&files)?;
    let start = skip.min(data.len());
    let end = limit
        .map(|n| start.saturating_add(n).min(data.len()))
        .unwrap_or(data.len());
    let slice = &data[start..end];
    let print_addr = |off: usize| match addr_radix {
        'x' => print!("{:07x}", off),
        'd' => print!("{:07}", off),
        'n' => {}
        _ => print!("{:07o}", off),
    };

    for (idx, chunk) in slice.chunks(16).enumerate() {
        print_addr(start + idx * 16);
        match fmt.as_str() {
            "x1" => {
                for &b in chunk {
                    print!(" {:02x}", b);
                }
            }
            "o1" => {
                for &b in chunk {
                    print!(" {:03o}", b);
                }
            }
            "d1" => {
                for &b in chunk {
                    print!(" {:3}", b);
                }
            }
            "c" => {
                for &b in chunk {
                    let s = match b {
                        b'\0' => "\\0".to_string(),
                        b'\n' => "\\n".to_string(),
                        b'\r' => "\\r".to_string(),
                        b'\t' => "\\t".to_string(),
                        0x20..=0x7e => (b as char).to_string(),
                        _ => format!("{:03o}", b),
                    };
                    print!(" {:>3}", s);
                }
            }
            "x4" => {
                for w in chunk.chunks(4) {
                    let mut b = [0u8; 4];
                    b[..w.len()].copy_from_slice(w);
                    print!(" {:08x}", u32::from_le_bytes(b));
                }
            }
            "x2" => {
                for w in chunk.chunks(2) {
                    let mut b = [0u8; 2];
                    b[..w.len()].copy_from_slice(w);
                    print!(" {:04x}", u16::from_le_bytes(b));
                }
            }
            _ => {
                for w in chunk.chunks(2) {
                    let mut b = [0u8; 2];
                    b[..w.len()].copy_from_slice(w);
                    print!(" {:06o}", u16::from_le_bytes(b));
                }
            }
        }
        println!();
    }
    if addr_radix != 'n' {
        print_addr(end);
        println!();
    }
    Ok(0)
}

fn strings_cmd(args: &[String]) -> Res {
    let mut min_len = 4usize;
    let mut offset_fmt: Option<char> = None;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-n" {
            i += 1;
            min_len = args
                .get(i)
                .ok_or("-n requires an argument")?
                .parse()
                .map_err(|_| "invalid length")?;
        } else if let Some(n) = a.strip_prefix("-n") {
            min_len = n.parse().map_err(|_| "invalid length")?;
        } else if a == "-t" {
            i += 1;
            offset_fmt = args.get(i).and_then(|s| s.chars().next());
        } else if a == "-a" {
            // default scans all
        } else if a.starts_with('-') && a != "-" {
            return Err(format!("invalid option '{}'", a));
        } else {
            files.push(args[i].clone());
        }
        i += 1;
    }

    Ok(each_input("strings", &files, |_, r| {
        let data = read_all(r)?;
        let mut cur = Vec::new();
        let mut start = 0usize;
        for (idx, &b) in data.iter().enumerate() {
            if (0x20..0x7f).contains(&b) || b == b'\t' {
                if cur.is_empty() {
                    start = idx;
                }
                cur.push(b);
            } else {
                if cur.len() >= min_len {
                    print_string_match(offset_fmt, start, &cur);
                }
                cur.clear();
            }
        }
        if cur.len() >= min_len {
            print_string_match(offset_fmt, start, &cur);
        }
        Ok(())
    }))
}

fn print_string_match(fmt: Option<char>, off: usize, bytes: &[u8]) {
    let s = String::from_utf8_lossy(bytes);
    match fmt {
        Some('x') => println!("{:7x} {}", off, s),
        Some('d') => println!("{:7} {}", off, s),
        Some('o') => println!("{:7o} {}", off, s),
        _ => println!("{}", s),
    }
}

// --- tree --------------------------------------------------------------------------------

struct TreeOpts {
    max_depth: Option<usize>,
    show_all: bool,
    dirs_only: bool,
    full_path: bool,
    classify: bool,
    noreport: bool,
}

fn tree(args: &[String]) -> Res {
    let mut opts = TreeOpts {
        max_depth: None,
        show_all: false,
        dirs_only: false,
        full_path: false,
        classify: false,
        noreport: false,
    };
    let mut roots = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-L" {
            i += 1;
            let d = args.get(i).ok_or("-L requires a level")?;
            opts.max_depth = Some(d.parse().map_err(|_| "invalid level")?);
        } else if a == "--noreport" {
            opts.noreport = true;
        } else if a.starts_with('-') && a.len() > 1 {
            for c in a[1..].chars() {
                match c {
                    'a' => opts.show_all = true,
                    'd' => opts.dirs_only = true,
                    'f' => opts.full_path = true,
                    'F' => opts.classify = true,
                    _ => return Err(format!("invalid option -- '{}'", c)),
                }
            }
        } else {
            roots.push(args[i].clone());
        }
        i += 1;
    }
    if roots.is_empty() {
        roots.push(".".to_string());
    }

    let mut dirs_count = 0usize;
    let mut files_count = 0usize;
    for r in &roots {
        println!("{}", r);
        walk_tree(&path(r), "", 1, &opts, &mut dirs_count, &mut files_count);
    }
    if !opts.noreport {
        println!();
        if opts.dirs_only {
            println!("{} directories", dirs_count);
        } else {
            println!("{} directories, {} files", dirs_count, files_count);
        }
    }
    Ok(0)
}

fn walk_tree(
    dir: &Path,
    prefix: &str,
    depth: usize,
    opts: &TreeOpts,
    dirs_count: &mut usize,
    files_count: &mut usize,
) {
    if opts.max_depth.is_some_and(|m| depth > m) {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            (opts.show_all || !s.starts_with('.'))
                && (!opts.dirs_only || e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        })
        .collect();
    entries.sort_by_key(|e| e.file_name());

    let len = entries.len();
    for (idx, entry) in entries.into_iter().enumerate() {
        let last = idx + 1 == len;
        let branch = if last { "└── " } else { "├── " };
        let child_prefix = if last { "    " } else { "│   " };
        let p = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let label = if opts.full_path {
            p.display().to_string()
        } else {
            entry.file_name().to_string_lossy().into_owned()
        };
        let suffix = if opts.classify && is_dir { "/" } else { "" };
        println!("{}{}{}{}", prefix, branch, label, suffix);
        if is_dir {
            *dirs_count += 1;
            walk_tree(
                &p,
                &format!("{}{}", prefix, child_prefix),
                depth + 1,
                opts,
                dirs_count,
                files_count,
            );
        } else {
            *files_count += 1;
        }
    }
}

// --- tac, rev, nl, fold, paste, join, split ----------------------------------------------

fn tac(args: &[String]) -> Res {
    Ok(each_input("tac", args, |_, r| {
        let mut all: Vec<String> = lines(r).collect::<Result<_, _>>()?;
        all.reverse();
        for l in all {
            println!("{}", l);
        }
        Ok(())
    }))
}

fn rev(args: &[String]) -> Res {
    Ok(each_input("rev", args, |_, r| {
        for l in lines(r) {
            let l = l?;
            let reversed: String = l.chars().rev().collect();
            println!("{}", reversed);
        }
        Ok(())
    }))
}

fn nl(args: &[String]) -> Res {
    let mut body_style = "t".to_string();
    let mut num_fmt = "rn".to_string();
    let mut width = 6usize;
    let mut sep = "\t".to_string();
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-b" => {
                i += 1;
                body_style = args.get(i).ok_or("-b requires an argument")?.clone();
            }
            "-n" => {
                i += 1;
                num_fmt = args.get(i).ok_or("-n requires an argument")?.clone();
            }
            "-w" => {
                i += 1;
                width = args
                    .get(i)
                    .ok_or("-w requires an argument")?
                    .parse()
                    .map_err(|_| "invalid width")?;
            }
            "-s" => {
                i += 1;
                sep = args.get(i).ok_or("-s requires an argument")?.clone();
            }
            s if s.starts_with('-') && s != "-" => return Err(format!("invalid option '{}'", s)),
            _ => files.push(args[i].clone()),
        }
        i += 1;
    }

    let mut line_no = 1usize;
    Ok(each_input("nl", &files, |_, r| {
        for l in lines(r) {
            let l = l?;
            let number_it = match body_style.as_str() {
                "a" => true,
                "n" => false,
                _ => !l.trim().is_empty(),
            };
            if number_it {
                let num_str = match num_fmt.as_str() {
                    "ln" => format!("{:<width$}", line_no, width = width),
                    "rz" => format!("{:0width$}", line_no, width = width),
                    _ => format!("{:>width$}", line_no, width = width),
                };
                println!("{}{}{}", num_str, sep, l);
                line_no += 1;
            } else {
                println!("{}{}", " ".repeat(width + sep.len()), l);
            }
        }
        Ok(())
    }))
}

fn fold(args: &[String]) -> Res {
    let mut width = 80usize;
    let mut spaces = false;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-w" {
            i += 1;
            width = args
                .get(i)
                .ok_or("-w requires an argument")?
                .parse()
                .map_err(|_| "invalid width")?;
        } else if let Some(w) = a.strip_prefix("-w") {
            width = w.parse().map_err(|_| "invalid width")?;
        } else if a == "-s" {
            spaces = true;
        } else if a == "-b" {
            // byte mode tolerated
        } else if a.starts_with('-') && a != "-" {
            return Err(format!("invalid option '{}'", a));
        } else {
            files.push(args[i].clone());
        }
        i += 1;
    }
    let width = width.max(1);
    Ok(each_input("fold", &files, |_, r| {
        for l in lines(r) {
            let l = l?;
            for part in fold_line(&l, width, spaces) {
                println!("{}", part);
            }
        }
        Ok(())
    }))
}

fn fold_line(line: &str, width: usize, spaces: bool) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < chars.len() {
        let mut end = (pos + width).min(chars.len());
        if spaces && end < chars.len() {
            if let Some(sp) = (pos..end).rev().find(|&k| chars[k].is_whitespace()) {
                end = sp + 1;
            }
        }
        out.push(chars[pos..end].iter().collect());
        pos = end;
    }
    out
}

fn paste(args: &[String]) -> Res {
    let mut delims = vec!['\t'];
    let mut serial = false;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-d" {
            i += 1;
            let d = args.get(i).ok_or("-d requires an argument")?;
            delims = parse_delims(d);
        } else if let Some(d) = a.strip_prefix("-d") {
            delims = parse_delims(d);
        } else if a == "-s" {
            serial = true;
        } else if a.starts_with('-') && a != "-" {
            return Err(format!("invalid option '{}'", a));
        } else {
            files.push(args[i].clone());
        }
        i += 1;
    }
    if files.is_empty() {
        files.push("-".to_string());
    }
    if delims.is_empty() {
        delims.push('\t');
    }

    let mut per_file: Vec<Vec<String>> = Vec::with_capacity(files.len());
    for f in &files {
        let mut r = open_input(f).map_err(|e| format!("{}: {}", f, e))?;
        let ls: Vec<String> = lines(&mut *r).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        per_file.push(ls);
    }

    if serial {
        for ls in &per_file {
            let mut out = String::new();
            for (idx, l) in ls.iter().enumerate() {
                if idx > 0 {
                    out.push(delims[(idx - 1) % delims.len()]);
                }
                out.push_str(l);
            }
            println!("{}", out);
        }
        return Ok(0);
    }

    let max_lines = per_file.iter().map(|v| v.len()).max().unwrap_or(0);
    for row in 0..max_lines {
        let mut out = String::new();
        for (col, ls) in per_file.iter().enumerate() {
            if col > 0 {
                out.push(delims[(col - 1) % delims.len()]);
            }
            if let Some(val) = ls.get(row) {
                out.push_str(val);
            }
        }
        println!("{}", out);
    }
    Ok(0)
}

fn parse_delims(s: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('0') => {}
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn join(args: &[String]) -> Res {
    let mut sep: Option<char> = None;
    let mut f1 = 1usize;
    let mut f2 = 1usize;
    let mut unpair_1 = false;
    let mut unpair_2 = false;
    let mut only_unpair = false;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-t" => {
                i += 1;
                sep = args.get(i).and_then(|s| s.chars().next());
            }
            "-1" => {
                i += 1;
                f1 = args.get(i).ok_or("-1 requires a field")?.parse().map_err(|_| "invalid field")?;
            }
            "-2" => {
                i += 1;
                f2 = args.get(i).ok_or("-2 requires a field")?.parse().map_err(|_| "invalid field")?;
            }
            "-a" => {
                i += 1;
                match args.get(i).map(String::as_str) {
                    Some("1") => unpair_1 = true,
                    Some("2") => unpair_2 = true,
                    _ => return Err("invalid file number for -a".into()),
                }
            }
            "-v" => {
                i += 1;
                only_unpair = true;
                match args.get(i).map(String::as_str) {
                    Some("1") => unpair_1 = true,
                    Some("2") => unpair_2 = true,
                    _ => return Err("invalid file number for -v".into()),
                }
            }
            s if s.starts_with('-') && s != "-" => return Err(format!("invalid option '{}'", s)),
            _ => files.push(args[i].clone()),
        }
        i += 1;
    }
    if files.len() != 2 {
        return Err("usage: join [OPTIONS] FILE1 FILE2".into());
    }
    let split_fields = |line: &str| -> Vec<String> {
        if let Some(c) = sep {
            line.split(c).map(String::from).collect()
        } else {
            line.split_whitespace().map(String::from).collect()
        }
    };
    let join_sep = sep.unwrap_or(' ');

    let mut r1 = open_input(&files[0]).map_err(|e| format!("{}: {}", files[0], e))?;
    let mut r2 = open_input(&files[1]).map_err(|e| format!("{}: {}", files[1], e))?;
    let l1: Vec<Vec<String>> = lines(&mut *r1)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| split_fields(&l))
        .collect();
    let l2: Vec<Vec<String>> = lines(&mut *r2)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| split_fields(&l))
        .collect();

    let mut map2: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for row in &l2 {
        let key = row.get(f2.saturating_sub(1)).cloned().unwrap_or_default();
        map2.entry(key).or_default().push(row.clone());
    }
    let mut matched2 = std::collections::HashSet::new();
    for row1 in &l1 {
        let key = row1.get(f1.saturating_sub(1)).cloned().unwrap_or_default();
        if let Some(rows2) = map2.get(&key) {
            matched2.insert(key.clone());
            if !only_unpair {
                for row2 in rows2 {
                    let mut out = vec![key.clone()];
                    for (idx, v) in row1.iter().enumerate() {
                        if idx + 1 != f1 {
                            out.push(v.clone());
                        }
                    }
                    for (idx, v) in row2.iter().enumerate() {
                        if idx + 1 != f2 {
                            out.push(v.clone());
                        }
                    }
                    println!("{}", out.join(&join_sep.to_string()));
                }
            }
        } else if unpair_1 {
            println!("{}", row1.join(&join_sep.to_string()));
        }
    }
    if unpair_2 {
        for row2 in &l2 {
            let key = row2.get(f2.saturating_sub(1)).cloned().unwrap_or_default();
            if !matched2.contains(&key) {
                println!("{}", row2.join(&join_sep.to_string()));
            }
        }
    }
    Ok(0)
}

fn split(args: &[String]) -> Res {
    let mut max_lines: Option<usize> = None;
    let mut max_bytes: Option<usize> = None;
    let mut numeric = false;
    let mut suffix_len = 2usize;
    let mut pos = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-l" {
            i += 1;
            max_lines = Some(parse_len(args.get(i).ok_or("-l requires a count")?)?);
        } else if a == "-b" {
            i += 1;
            max_bytes = Some(parse_len(args.get(i).ok_or("-b requires a count")?)?);
        } else if a == "-a" {
            i += 1;
            suffix_len = parse_len(args.get(i).ok_or("-a requires a length")?)?.max(1);
        } else if a == "-d" {
            numeric = true;
        } else if a.starts_with('-') && a != "-" {
            return Err(format!("invalid option '{}'", a));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }
    if max_lines.is_none() && max_bytes.is_none() {
        max_lines = Some(1000);
    }
    let input = pos.first().map(String::as_str).unwrap_or("-");
    let prefix = pos.get(1).map(String::as_str).unwrap_or("x");

    let mut r = open_input(input).map_err(|e| format!("{}: {}", input, e))?;
    let mut idx = 0usize;
    let make_name = |idx: usize| -> String {
        if numeric {
            format!("{}{:0width$}", prefix, idx, width = suffix_len)
        } else {
            let mut n = idx;
            let mut chars = vec!['a'; suffix_len];
            for pos in (0..suffix_len).rev() {
                chars[pos] = (b'a' + (n % 26) as u8) as char;
                n /= 26;
            }
            format!("{}{}", prefix, chars.into_iter().collect::<String>())
        }
    };

    if let Some(chunk_bytes) = max_bytes {
        let data = read_all(&mut *r).map_err(|e| e.to_string())?;
        for chunk in data.chunks(chunk_bytes.max(1)) {
            let name = make_name(idx);
            fs::write(path(&name), chunk).map_err(|e| format!("{}: {}", name, e))?;
            idx += 1;
        }
    } else if let Some(chunk_lines) = max_lines {
        let chunk_lines = chunk_lines.max(1);
        let mut buf = String::new();
        let mut count = 0usize;
        let mut out_file: Option<fs::File> = None;
        let mut br = BufReader::new(r);
        loop {
            buf.clear();
            let n = br.read_line(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if out_file.is_none() || count >= chunk_lines {
                let name = make_name(idx);
                out_file = Some(fs::File::create(path(&name)).map_err(|e| format!("{}: {}", name, e))?);
                idx += 1;
                count = 0;
            }
            if let Some(f) = out_file.as_mut() {
                f.write_all(buf.as_bytes()).map_err(|e| e.to_string())?;
            }
            count += 1;
        }
    }
    Ok(0)
}

// --- dig (pure-Rust UDP DNS query) -------------------------------------------------------

fn dig(args: &[String]) -> Res {
    let mut server: Option<String> = None;
    let mut short = false;
    let mut qname: Option<String> = None;
    let mut qtype: u16 = 1; // A

    for a in args {
        if let Some(s) = a.strip_prefix('@') {
            server = Some(s.to_string());
        } else if a == "+short" {
            short = true;
        } else if a.starts_with('+') {
            // tolerate other +options
        } else if qname.is_none() {
            qname = Some(a.clone());
        } else {
            qtype = match a.to_ascii_uppercase().as_str() {
                "A" => 1,
                "NS" => 2,
                "CNAME" => 5,
                "PTR" => 12,
                "MX" => 15,
                "TXT" => 16,
                "AAAA" => 28,
                _ => return Err(format!("unsupported record type '{}'", a)),
            };
        }
    }
    let qname = qname.ok_or("usage: dig [@server] [+short] name [type]")?;
    let server_ip = server.unwrap_or_else(default_nameserver);
    let addr = if server_ip.contains(':') {
        server_ip.clone()
    } else {
        format!("{}:53", server_ip)
    };

    let pkt = build_dns_query(&qname, qtype);
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    sock.send_to(&pkt, &addr).map_err(|e| format!("{}: {}", addr, e))?;
    let mut resp = [0u8; 4096];
    let (n, _) = sock.recv_from(&mut resp).map_err(|e| e.to_string())?;
    let answers = parse_dns_answers(&resp[..n])?;
    if !short {
        println!(";; SERVER: {}#53", server_ip);
        println!(";; ANSWER SECTION:");
    }
    for (name, rtype, ttl, val) in answers {
        if short {
            println!("{}", val);
        } else {
            println!("{}\t{}\tIN\t{}\t{}", name, ttl, rtype, val);
        }
    }
    Ok(0)
}

fn default_nameserver() -> String {
    if let Ok(s) = fs::read_to_string("/etc/resolv.conf") {
        for line in s.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("nameserver") {
                if let Some(ip) = rest.split_whitespace().next() {
                    return ip.to_string();
                }
            }
        }
    }
    "1.1.1.1".to_string()
}

fn build_dns_query(name: &str, qtype: u16) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&[0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    for label in name.trim_end_matches('.').split('.') {
        let bytes = label.as_bytes();
        pkt.push(bytes.len().min(63) as u8);
        pkt.extend_from_slice(&bytes[..bytes.len().min(63)]);
    }
    pkt.push(0);
    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
    pkt
}

fn read_dns_name(pkt: &[u8], mut off: usize) -> Result<(String, usize), String> {
    let mut labels = Vec::new();
    let mut jumped = false;
    let mut end_off = off;
    let mut steps = 0;
    loop {
        if off >= pkt.len() || steps > 64 {
            return Err("malformed DNS name".into());
        }
        steps += 1;
        let len = pkt[off];
        if len == 0 {
            if !jumped {
                end_off = off + 1;
            }
            break;
        }
        if (len & 0xc0) == 0xc0 {
            if off + 1 >= pkt.len() {
                return Err("truncated DNS pointer".into());
            }
            let ptr = (((len & 0x3f) as usize) << 8) | (pkt[off + 1] as usize);
            if !jumped {
                end_off = off + 2;
            }
            off = ptr;
            jumped = true;
            continue;
        }
        let l = len as usize;
        if off + 1 + l > pkt.len() {
            return Err("truncated DNS label".into());
        }
        labels.push(String::from_utf8_lossy(&pkt[off + 1..off + 1 + l]).into_owned());
        off += 1 + l;
        if !jumped {
            end_off = off;
        }
    }
    Ok((labels.join("."), end_off))
}

fn parse_dns_answers(pkt: &[u8]) -> Result<Vec<(String, &'static str, u32, String)>, String> {
    if pkt.len() < 12 {
        return Err("truncated DNS response".into());
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let mut off = 12;
    for _ in 0..qdcount {
        let (_, next) = read_dns_name(pkt, off)?;
        off = next + 4;
    }
    let mut out = Vec::new();
    for _ in 0..ancount {
        if off >= pkt.len() {
            break;
        }
        let (name, next) = read_dns_name(pkt, off)?;
        if next + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
        let ttl = u32::from_be_bytes([pkt[next + 4], pkt[next + 5], pkt[next + 6], pkt[next + 7]]);
        let rdlen = u16::from_be_bytes([pkt[next + 8], pkt[next + 9]]) as usize;
        let rdata_off = next + 10;
        if rdata_off + rdlen > pkt.len() {
            break;
        }
        let rdata = &pkt[rdata_off..rdata_off + rdlen];
        let (tname, val) = match rtype {
            1 if rdlen == 4 => ("A", format!("{}.{}.{}.{}", rdata[0], rdata[1], rdata[2], rdata[3])),
            28 if rdlen == 16 => {
                let segs: Vec<String> = rdata
                    .chunks_exact(2)
                    .map(|c| format!("{:x}", u16::from_be_bytes([c[0], c[1]])))
                    .collect();
                ("AAAA", segs.join(":"))
            }
            2 | 5 | 12 => {
                let label = match rtype {
                    2 => "NS",
                    5 => "CNAME",
                    _ => "PTR",
                };
                let (target, _) = read_dns_name(pkt, rdata_off)?;
                (label, target)
            }
            15 if rdlen >= 3 => {
                let pref = u16::from_be_bytes([rdata[0], rdata[1]]);
                let (exch, _) = read_dns_name(pkt, rdata_off + 2)?;
                ("MX", format!("{} {}", pref, exch))
            }
            16 => {
                let mut pos = 0;
                let mut parts = Vec::new();
                while pos < rdata.len() {
                    let l = rdata[pos] as usize;
                    pos += 1;
                    let end = (pos + l).min(rdata.len());
                    parts.push(String::from_utf8_lossy(&rdata[pos..end]).into_owned());
                    pos = end;
                }
                ("TXT", format!("\"{}\"", parts.join("")))
            }
            _ => ("OTHER", format!("({} bytes)", rdlen)),
        };
        out.push((name, tname, ttl, val));
        off = rdata_off + rdlen;
    }
    Ok(out)
}

fn xdg_open(args: &[String]) -> Res {
    let target = args.first().ok_or("usage: xdg-open URL_OR_FILE")?;
    let cmd = classify_xdg_target(target);
    let mut child = std::process::Command::new("/bin/desk");
    child.arg(cmd).arg(target);
    child.stdin(std::process::Stdio::null());
    child.stdout(std::process::Stdio::null());
    child.stderr(std::process::Stdio::null());
    child.spawn().map_err(|e| format!("cannot launch desk {}: {}", cmd, e))?;
    Ok(0)
}

pub fn classify_xdg_target(target: &str) -> &'static str {
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.ends_with(".html")
        || lower.ends_with(".htm")
        || lower.ends_with(".svg")
    {
        return "browser";
    }
    if Path::new(target).is_dir() {
        return "files";
    }
    let ends = |all: &[&str]| all.iter().any(|ext| lower.ends_with(ext));
    if ends(&[".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ppm", ".pgm"]) {
        return "view";
    }
    if ends(&[".pdf"]) {
        return "pdf";
    }
    if ends(&[".mp3", ".wav", ".ogg", ".flac", ".sbc", ".mp4", ".mkv", ".webm", ".avi", ".mov"]) {
        return "play";
    }
    "edit"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        let samples: &[&[u8]] = &[b"", b"f", b"fo", b"foo", b"foobar", b"\x00\xff\x7f\x80"];
        for s in samples {
            let enc = base64_encode(s);
            let dec = base64_decode(enc.as_bytes()).unwrap();
            assert_eq!(dec, *s);
        }
        assert_eq!(base64_encode(b"Many hands make light work."), "TWFueSBoYW5kcyBtYWtlIGxpZ2h0IHdvcmsu");
    }

    #[test]
    fn md5_and_sha1_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha512_hex(b"abc"),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn fold_and_dns_packet() {
        assert_eq!(fold_line("hello world", 6, true), vec!["hello ", "world"]);
        let pkt = build_dns_query("example.com", 1);
        assert_eq!(&pkt[12..25], b"\x07example\x03com\x00");
        assert_eq!(classify_xdg_target("https://example.com"), "browser");
        assert_eq!(classify_xdg_target("/tmp/photo.gif"), "view");
        assert_eq!(classify_xdg_target("/tmp/photo.webp"), "view");
        assert_eq!(classify_xdg_target("/tmp/paper.PDF"), "pdf");
        assert_eq!(classify_xdg_target("/tmp/song.mp3"), "play");
        assert_eq!(classify_xdg_target("/etc/hosts"), "edit");
    }
}
