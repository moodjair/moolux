//! First boot without a screen [REC-10a]: `moolux-init.conf` on a FAT partition (the boot
//! stick, the ESP) or a CD gives a machine its name, SSH keys, network and firewall. It is
//! only read by a system that has no password and no SSH key yet, so a stick plugged into a
//! configured machine changes nothing.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::disk;

const NAME: &str = "moolux-init.conf";
const MOUNT: &str = "/run/moolux/seed";
/// Written once a file has been applied; kept with /etc.
const DONE: &str = "/etc/moolux/seeded";
const MAX: u64 = 64 << 10;

#[derive(Debug, Default, PartialEq)]
pub struct Seed {
    hostname: Option<String>,
    keys: Vec<String>,
    /// (interface, address/prefix, gateway); no address means DHCP.
    interfaces: Vec<(String, Option<String>, Option<String>)>,
    dns: Vec<String>,
    wifi_ssid: Option<String>,
    wifi_password: Option<String>,
    firewall: bool,
    allow: Vec<String>,
    timezone: Option<String>,
}

fn word(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && !value.starts_with('-') && value.chars().all(|c| c.is_ascii_alphanumeric() || "._:/+,<>-".contains(c))
}

/// `key=value` lines; `#` starts a comment line. What is not understood is reported and
/// skipped, the rest is used.
pub fn parse(text: &str) -> (Seed, Vec<String>) {
    let mut seed = Seed::default();
    let mut problems = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else {
            problems.push(format!("line {}: not key=value", number + 1));
            continue;
        };
        let good = match key {
            "hostname" => {
                let ok = word(value) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
                if ok {
                    seed.hostname = Some(value.into());
                }
                ok
            }
            "ssh_key" => {
                let ok = (value.starts_with("ssh-ed25519 ") || value.starts_with("ssh-rsa ") || value.starts_with("ecdsa-")) && !value.contains(char::is_control);
                if ok {
                    seed.keys.push(value.into());
                }
                ok
            }
            // ip=eth0 dhcp | ip=eth0 10.0.0.5/24 10.0.0.1
            "ip" => {
                let parts: Vec<&str> = value.split_whitespace().collect();
                let ok = (2..=3).contains(&parts.len()) && parts.iter().all(|p| word(p)) && (parts[1] == "dhcp" || parts[1].contains('/'));
                if ok {
                    let address = (parts[1] != "dhcp").then(|| parts[1].to_string());
                    seed.interfaces.push((parts[0].into(), address, parts.get(2).map(|g| g.to_string())));
                }
                ok
            }
            "dns" => {
                let ok = !value.is_empty() && value.split_whitespace().all(word);
                if ok {
                    seed.dns.extend(value.split_whitespace().map(String::from));
                }
                ok
            }
            "wifi_ssid" => {
                let ok = !value.is_empty() && value.len() <= 32 && !value.starts_with('-');
                if ok {
                    seed.wifi_ssid = Some(value.into());
                }
                ok
            }
            "wifi_password" => {
                let ok = (8..=63).contains(&value.len());
                if ok {
                    seed.wifi_password = Some(value.into());
                }
                ok
            }
            "firewall" => {
                seed.firewall = value == "on";
                value == "on" || value == "off"
            }
            "allow" => {
                let ok = word(value);
                if ok {
                    seed.allow.push(value.into());
                }
                ok
            }
            "timezone" => {
                let ok = word(value);
                if ok {
                    seed.timezone = Some(value.into());
                }
                ok
            }
            _ => false,
        };
        if !good {
            problems.push(format!("line {}: {} is not understood", number + 1, key));
        }
    }
    (seed, problems)
}

impl Seed {
    /// The commands that apply what has one, each with its standard input.
    fn commands(&self) -> Vec<(Vec<String>, String)> {
        let of = |words: &[&str]| (words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), String::new());
        let mut out = Vec::new();
        for (interface, address, gateway) in &self.interfaces {
            match address {
                None => out.push(of(&["netctl", "set-dhcp", interface])),
                Some(a) => {
                    let mut c = of(&["netctl", "set-ip", interface, a]);
                    c.0.extend(gateway.clone());
                    out.push(c);
                }
            }
        }
        if !self.dns.is_empty() {
            let mut c = of(&["netctl", "set-dns"]);
            c.0.extend(self.dns.clone());
            out.push(c);
        }
        if let Some(ssid) = &self.wifi_ssid {
            let mut c = of(&["wifi", "connect", ssid, "--password-stdin"]);
            c.1 = self.wifi_password.clone().map_or(String::new(), |p| p + "\n");
            out.push(c);
        }
        if self.firewall {
            out.push(of(&["firewall", "on"]));
        }
        for port in &self.allow {
            out.push(of(&["firewall", "allow", port]));
        }
        if let Some(zone) = &self.timezone {
            out.push(of(&["timezone", zone]));
        }
        out
    }
}

/// No password, no SSH key and no file applied before.
fn unconfigured(etc: &Path) -> bool {
    let has_password = fs::read_dir(etc.join("ssh")).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("password"));
    let has_key = fs::metadata(etc.join("ssh/authorized_keys")).is_ok_and(|m| m.len() > 0);
    !has_password && !has_key && !etc.join("moolux/seeded").exists()
}

/// The text of the file on `device`, if it is a FAT or CD file system that has one.
fn read_from(device: &str) -> Option<String> {
    let fat = disk::read_at(device, 510, 2).is_some_and(|b| b == [0x55, 0xaa]);
    let cd = disk::read_at(device, 32769, 5).is_some_and(|b| b == b"CD001");
    let kinds: &[&str] = match (cd, fat) {
        (true, _) => &["iso9660"],
        (false, true) => &["vfat"],
        _ => return None,
    };
    fs::create_dir_all(MOUNT).ok()?;
    let flags = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    let _mounted = kinds.iter().find_map(|k| disk::Mounted::new(device, MOUNT, k, flags).ok())?;
    let path = Path::new(MOUNT).join(NAME);
    let meta = fs::symlink_metadata(&path).ok()?;
    (meta.is_file() && meta.len() <= MAX).then(|| fs::read_to_string(&path).ok())?
}

fn apply(seed: &Seed) -> Result<(), String> {
    let fail = |path: &str, e: std::io::Error| format!("{}: {}", path, e);
    if let Some(name) = &seed.hostname {
        fs::write("/etc/hostname", format!("{}\n", name)).map_err(|e| fail("/etc/hostname", e))?;
        // SAFETY: a pointer and the length of the bytes it points to.
        unsafe { libc::sethostname(name.as_ptr().cast(), name.len()) };
    }
    if !seed.keys.is_empty() {
        fs::create_dir_all("/etc/ssh").map_err(|e| fail("/etc/ssh", e))?;
        moolux_users::write_private("/etc/ssh/authorized_keys", (seed.keys.join("\n") + "\n").as_bytes()).map_err(|e| fail("authorized_keys", e))?;
    }
    for (command, input) in seed.commands() {
        let shown = command.join(" ");
        let child = Command::new(format!("/bin/{}", command[0])).args(&command[1..]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
        let status = child.and_then(|mut c| {
            if let Some(mut pipe) = c.stdin.take() {
                let _ = std::io::Write::write_all(&mut pipe, input.as_bytes());
            }
            c.wait()
        });
        if !status.is_ok_and(|s| s.success()) {
            println!("{}: {} failed", NAME, shown);
        }
    }
    Ok(())
}

/// `moolux seed [FILE]`: apply FILE, or the first `moolux-init.conf` found when the system
/// is not configured yet.
pub fn run(args: &[String]) -> Result<(), String> {
    let found = match args.first() {
        Some(file) => Some((file.clone(), fs::read_to_string(file).map_err(|e| format!("{}: {}", file, e))?)),
        None => {
            if !unconfigured(Path::new("/etc")) {
                return Ok(());
            }
            disk::block_devices().into_iter().find_map(|d| read_from(&d).map(|text| (d, text)))
        }
    };
    let Some((source, text)) = found else { return Ok(()) };
    let (seed, problems) = parse(&text);
    println!("Setting up from {} on {}", NAME, source);
    for p in &problems {
        println!("{}: {}", NAME, p);
    }
    apply(&seed)?;
    fs::create_dir_all("/etc/moolux").map_err(|e| format!("/etc/moolux: {}", e))?;
    fs::write(DONE, format!("{}\n", source)).map_err(|e| format!("{}: {}", DONE, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_and_bad_lines_are_reported() {
        let (seed, problems) = parse(
            "# server\nhostname=gudang\nssh_key=ssh-ed25519 AAAAC3 me@pc\nip=eth0 10.0.0.5/24 10.0.0.1\nip = eth1 dhcp\ndns=1.1.1.1 9.9.9.9\n\
             wifi_ssid=Kantor Lantai 2\nwifi_password=rahasia 123\nfirewall=on\nallow=80\ntimezone=Asia/Jakarta\n\
             hostname=-rf\nssh_key=bukan kunci\nip=eth0 nonsense\nallow=--force\nwarna=biru\nbaris\n",
        );
        assert_eq!(problems.len(), 6, "{:?}", problems);
        let run: Vec<String> = seed.commands().iter().map(|c| c.0.join(" ")).collect();
        assert_eq!(
            run,
            [
                "netctl set-ip eth0 10.0.0.5/24 10.0.0.1",
                "netctl set-dhcp eth1",
                "netctl set-dns 1.1.1.1 9.9.9.9",
                "wifi connect Kantor Lantai 2 --password-stdin",
                "firewall on",
                "firewall allow 80",
                "timezone Asia/Jakarta",
            ]
        );
        assert_eq!(seed.commands()[3].1, "rahasia 123\n");
        assert_eq!((seed.hostname.as_deref(), seed.keys.len()), (Some("gudang"), 1));
    }

    #[test]
    fn only_a_system_without_password_or_key_is_set_up() {
        let etc = std::env::temp_dir().join(format!("seed-{}", std::process::id()));
        fs::create_dir_all(etc.join("ssh")).unwrap();
        assert!(unconfigured(&etc));
        for file in ["ssh/password", "ssh/password.budi", "ssh/authorized_keys", "moolux/seeded"] {
            let path = etc.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "x").unwrap();
            assert!(!unconfigured(&etc), "{}", file);
            fs::remove_file(&path).unwrap();
        }
        let _ = fs::remove_dir_all(&etc);
    }
}
