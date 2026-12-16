//! The short introduction shown by login shells.

use std::ffi::CStr;
use std::fs;
use std::net::Ipv4Addr;

/// "eth0 192.168.1.5" for every configured interface except loopback.
fn addresses() -> Vec<String> {
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list that is walked once and then freed.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while let Some(i) = at.as_ref() {
            at = i.ifa_next;
            let Some(address) = i.ifa_addr.as_ref() else {
                continue;
            };
            if i32::from(address.sa_family) != libc::AF_INET {
                continue;
            }
            let name = CStr::from_ptr(i.ifa_name).to_string_lossy();
            if name == "lo" {
                continue;
            }
            let v4 = &*i.ifa_addr.cast::<libc::sockaddr_in>();
            let ip = Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr));
            out.push(format!("{} {}", name, ip));
        }
        libc::freeifaddrs(list);
    }
    out
}

/// Indonesian when asked for: `LANG=id...`, or the desktop's choice (`lang=id` in ~/.desk.conf).
fn indonesian(lang: Option<&str>, desktop: &str) -> bool {
    match lang.filter(|l| !l.is_empty() && !l.starts_with('C') && *l != "POSIX") {
        Some(l) => l.starts_with("id"),
        None => desktop.lines().any(|l| l.trim() == "lang=id"),
    }
}

pub fn show() {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    let desktop = fs::read_to_string(format!("{}/.desk.conf", home)).unwrap_or_default();
    let id = indonesian(std::env::var("LANG").ok().as_deref(), &desktop);
    let file = if id { "/etc/motd.id" } else { "/etc/motd" };
    let Ok(text) = fs::read_to_string(file) else {
        return;
    };
    let release = rustix::system::uname().release().to_string_lossy().into_owned();
    println!("\n\x1b[1;32m{} MooLux OS\x1b[0m (Linux {})\n", if id { "Selamat datang di" } else { "Welcome to" }, release);
    let network = addresses();
    println!(
        "  IP       : {}",
        if network.is_empty() { if id { "belum ada".into() } else { "none yet".into() } } else { network.join(", ") }
    );
    let persistent = fs::read_to_string("/proc/mounts")
        .is_ok_and(|m| m.lines().any(|l| l.split(' ').nth(1) == Some("/data")));
    let storage = match (persistent, id) {
        (true, true) => "permanen (/data, /etc, /root)",
        (true, false) => "persistent (/data, /etc, /root)",
        (false, true) => "\x1b[33mhanya RAM, hilang saat reboot\x1b[0m",
        (false, false) => "\x1b[33mRAM only, lost at reboot\x1b[0m",
    };
    println!("  {} : {}\n", if id { "Simpanan" } else { "Storage " }, storage);
    println!("{}", text);
}

#[cfg(test)]
mod tests {
    use super::indonesian;

    #[test]
    fn english_unless_indonesian_is_asked_for() {
        assert!(!indonesian(None, ""));
        assert!(!indonesian(Some("C.UTF-8"), ""));
        assert!(!indonesian(Some("en_US.UTF-8"), "lang=id"));
        assert!(indonesian(Some("id_ID.UTF-8"), ""));
        assert!(indonesian(None, "theme=dark\nlang=id\n"));
    }
}
