//! `moolux diag`: one text file for a bug report, with what a developer needs to know about
//! the machine and nothing that identifies the owner: no passwords, no Wi-Fi names, no
//! complete MAC or public IP addresses. It is still to be read before it is shared.

use std::fs;
use std::process::Command;

const USAGE: &str = "usage: moolux diag [--stdout] [FILE]
  Collects the version, hardware, kernel messages, network, disks and service logs into
  FILE (default /tmp/moolux-diag-TIME.txt), with MAC addresses, public IP addresses, the
  computer's name, user names and anything that looks like a password or key removed.
  Read it, then attach it to the bug report.";

/// Words that make a whole line suspect.
const SECRETS: [&str; 9] = ["password", "passwd", "passphrase", "secret", "psk", "token", "private", "ssid", "authorized_keys"];

pub fn run(args: &[String]) -> Result<(), String> {
    let mut to_stdout = false;
    let mut file = None;
    for a in args {
        match a.as_str() {
            "-h" | "--help" | "help" => {
                println!("{}", USAGE);
                return Ok(());
            }
            "--stdout" => to_stdout = true,
            a if a.starts_with('-') => return Err(format!("unknown option {}\n{}", a, USAGE)),
            a => file = Some(a.to_string()),
        }
    }
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    let users = user_names();
    let mut report = String::new();
    for (title, text) in sections() {
        report.push_str(&format!("\n===== {} =====\n{}\n", title, sanitize(&text, &hostname, &users)));
    }
    if to_stdout {
        print!("{}", report);
        return Ok(());
    }
    let path = file.unwrap_or_else(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        format!("/tmp/moolux-diag-{}.txt", now)
    });
    fs::write(&path, report).map_err(|e| format!("{}: {}", path, e))?;
    println!("Written to {}. Read it before sharing: it should hold nothing private, but you decide.", path);
    Ok(())
}

/// The accounts on the machine, from /etc/passwd.
fn user_names() -> Vec<String> {
    fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split(':').next())
        .filter(|n| n.len() > 2 && !matches!(*n, "root" | "daemon" | "nobody" | "sys" | "bin"))
        .map(String::from)
        .collect()
}

/// (title, text) of every part of the report; a part that cannot be had says so.
fn sections() -> Vec<(String, String)> {
    let mut out = vec![
        ("release".to_string(), file("/etc/os-release")),
        ("kernel command line".to_string(), file("/proc/cmdline")),
        ("cpu".to_string(), cpu()),
        ("memory".to_string(), file("/proc/meminfo").lines().take(6).collect::<Vec<_>>().join("\n")),
    ];
    let me = std::env::current_exe().ok().and_then(|p| p.to_str().map(String::from)).unwrap_or_else(|| "/bin/moolux".into());
    for (title, program, args) in [
        ("moolux doctor", me.as_str(), vec!["doctor"]),
        ("moolux sensors", me.as_str(), vec!["sensors"]),
        ("pci devices", "lspci", vec![]),
        ("usb devices", "lsusb", vec![]),
        ("modules", "lsmod", vec![]),
        ("block devices", "lsblk", vec![]),
        ("mounts", "mount", vec![]),
        ("disk space", "df", vec!["-h"]),
        ("addresses", "ip", vec!["addr"]),
        ("routes", "ip", vec!["route"]),
        ("ipv6 routes", "ip", vec!["-6", "route"]),
        ("kernel messages", "dmesg", vec![]),
    ] {
        out.push((title.to_string(), command(program, &args)));
    }
    for log in ["/var/log/boot.log", "/var/log/messages", "/var/log/svcd.log"] {
        out.push((format!("{} (last lines)", log), tail(&file(log), 80)));
    }
    let crashes = std::path::Path::new(moolux_health::crash::DIR);
    for name in moolux_health::crash::records(crashes).into_iter().rev().take(5) {
        out.push((format!("crash {}", name), file(&format!("{}/{}", moolux_health::crash::DIR, name))));
    }
    out
}

fn file(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| format!("({}: {})", path, e))
}

fn command(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            if program == "dmesg" { tail(&text, 300) } else { text }
        }
        Err(e) => format!("({}: {})", program, e),
    }
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// The CPU models and the number of cores, not the long flag lists.
fn cpu() -> String {
    let text = file("/proc/cpuinfo");
    let models: Vec<&str> = text.lines().filter(|l| l.starts_with("model name")).collect();
    format!("{} logical cpus\n{}", models.len(), models.first().copied().unwrap_or(""))
}

/// Take out what identifies the owner or may be a secret.
pub fn sanitize(text: &str, hostname: &str, users: &[String]) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if SECRETS.iter().any(|w| lower.contains(w)) {
            out.push("[line removed: it may hold a secret or a network name]".to_string());
            continue;
        }
        let mut line = mask_addresses(line);
        // The default names say nothing about the owner, and "moolux" is also in the release.
        if hostname.len() > 2 && !matches!(hostname, "moolux" | "localhost") {
            line = line.replace(hostname, "HOSTNAME");
        }
        for u in users {
            line = line.replace(&format!("/home/{}", u), "/home/USER");
        }
        out.push(line);
    }
    out.join("\n")
}

/// MAC addresses keep the maker part, public IPv4 and global IPv6 addresses their first
/// half; private, loopback and link-local ones stay, as they say how the network is built.
fn mask_addresses(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        // A run of address characters.
        if chars[i].is_ascii_hexdigit() || chars[i] == ':' || chars[i] == '.' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_hexdigit() || chars[i] == ':' || chars[i] == '.') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            out.push_str(&mask_word(&word));
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn mask_word(word: &str) -> String {
    let parts: Vec<&str> = word.split(':').collect();
    // aa:bb:cc:dd:ee:ff
    if parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit())) {
        return format!("{}:{}:{}:xx:xx:xx", parts[0], parts[1], parts[2]);
    }
    if let Ok(v4) = word.parse::<std::net::Ipv4Addr>() {
        let o = v4.octets();
        return if v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || o[0] >= 224 {
            word.to_string()
        } else {
            format!("{}.{}.x.x", o[0], o[1])
        };
    }
    if let Ok(v6) = word.parse::<std::net::Ipv6Addr>() {
        let s = v6.segments();
        // 2000::/3 is global; fe80::/10, fc00::/7 (and fec0::/10) and ::1 stay, but not the
        // last 64 bits of an address made from a MAC address (…:xxff:fexx:xxxx), which spell it.
        if s[0] & 0xe000 == 0x2000 {
            return format!("{:x}:{:x}:x:x:x:x:x:x", s[0], s[1]);
        }
        if s[5] & 0xff == 0xff && s[6] >> 8 == 0xfe {
            return format!("{:x}:{:x}:{:x}:{:x}:x:x:x:x", s[0], s[1], s[2], s[3]);
        }
        return word.to_string();
    }
    word.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(text: &str) -> String {
        sanitize(text, "moolux-gpu", &["alice".to_string()])
    }

    #[test]
    fn mac_addresses_keep_only_the_maker() {
        assert_eq!(clean("link/ether 52:54:00:12:34:56 brd ff:ff:ff:ff:ff:ff"), "link/ether 52:54:00:xx:xx:xx brd ff:ff:ff:xx:xx:xx");
    }

    #[test]
    fn public_addresses_are_cut_and_private_ones_stay() {
        assert_eq!(clean("inet 10.0.2.15/24 gw 192.168.1.1 lo 127.0.0.1 ll 169.254.3.4"), "inet 10.0.2.15/24 gw 192.168.1.1 lo 127.0.0.1 ll 169.254.3.4");
        assert_eq!(clean("from 203.0.113.77 port 22"), "from 203.0.x.x port 22");
        assert_eq!(clean("inet6 2606:4700:10::6814:179a/64"), "inet6 2606:4700:x:x:x:x:x:x/64");
        assert_eq!(clean("inet6 fe80::5054:ff:fe12:3456/64 fec0::2 ::1"), "inet6 fe80:0:0:0:x:x:x:x/64 fec0::2 ::1");
        assert_eq!(clean("inet6 fe80::dead:beef/64"), "inet6 fe80::dead:beef/64");
    }

    #[test]
    fn versions_and_numbers_are_left_alone() {
        let text = "Linux version 7.3.9-0-lts (build) 12.34.56 1:23:45 deadbeef";
        assert_eq!(clean(text), text);
    }

    #[test]
    fn secrets_and_names_go() {
        assert_eq!(clean("wpa psk=abcdef"), "[line removed: it may hold a secret or a network name]");
        assert_eq!(clean("SSID: Home Wifi"), "[line removed: it may hold a secret or a network name]");
        assert_eq!(clean("host moolux-gpu opened /home/alice/doc"), "host HOSTNAME opened /home/USER/doc");
        // The default name is kept, and with it the release.
        assert_eq!(sanitize("ID=moolux", "moolux", &[]), "ID=moolux");
    }

    #[test]
    fn garbage_never_panics() {
        let alphabet: Vec<char> = "0123456789abcdef:.: /é[]%".chars().collect();
        let mut x = 0x9e3779b97f4a7c15u64;
        for len in 0..300 {
            let s: String = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    alphabet[(x >> 20) as usize % alphabet.len()]
                })
                .collect();
            let _ = clean(&s);
        }
    }
}
