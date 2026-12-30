//! `/etc/network.conf`: boot-time and persistent-style network configuration.
//!
//! ```text
//! hostname moolux
//! dns 1.1.1.1
//! iface eth0 dhcp
//! iface eth1 static 192.168.1.1/24 gw 192.168.1.254 mtu 1500
//! iface eth2 down
//! forward on
//! ```

use std::fs;
use std::path::Path;
use std::net::{IpAddr, Ipv4Addr};

use rtnetlink::Handle;

use crate::{dhcp, dhcp6};
use crate::nl::*;

pub const CONF_PATH: &str = "/etc/network.conf";
const RUN_DIR: &str = "/run/netctl";

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    Dhcp,
    Static {
        addr: Ipv4Addr,
        prefix: u8,
        gw: Option<Ipv4Addr>,
        mtu: Option<u32>,
    },
    Down,
}

#[derive(Default, Debug, PartialEq)]
pub struct Config {
    pub hostname: Option<String>,
    pub dns: Vec<Ipv4Addr>,
    pub ifaces: Vec<(String, Mode)>,
    pub forward: Option<bool>,
}

impl Config {
    pub fn iface(&self, name: &str) -> Option<&Mode> {
        self.ifaces.iter().find(|(n, _)| n == name).map(|(_, m)| m)
    }

    pub fn set_iface(&mut self, name: &str, mode: Mode) {
        match self.ifaces.iter_mut().find(|(n, _)| n == name) {
            Some(e) => e.1 = mode,
            None => self.ifaces.push((name.to_string(), mode)),
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let mut c = Config::default();
        for (no, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("");
            let w: Vec<&str> = line.split_whitespace().collect();
            let bad = || format!("{}:{}: invalid line '{}'", CONF_PATH, no + 1, raw.trim());
            match w.as_slice() {
                [] => {}
                ["hostname", n] => c.hostname = Some(n.to_string()),
                ["dns", ip] => c.dns.push(ip.parse().map_err(|_| bad())?),
                ["forward", "on"] => c.forward = Some(true),
                ["forward", "off"] => c.forward = Some(false),
                ["iface", n, "dhcp"] => c.set_iface(n, Mode::Dhcp),
                ["iface", n, "down"] => c.set_iface(n, Mode::Down),
                ["iface", n, "static", cidr, rest @ ..] => {
                    let (addr, prefix) = v4_cidr(cidr).map_err(|_| bad())?;
                    let (mut gw, mut mtu) = (None, None);
                    for pair in rest.chunks(2) {
                        match pair {
                            ["gw", v] => gw = Some(v.parse().map_err(|_| bad())?),
                            ["mtu", v] => mtu = Some(v.parse().map_err(|_| bad())?),
                            _ => return Err(bad()),
                        }
                    }
                    c.set_iface(
                        n,
                        Mode::Static {
                            addr,
                            prefix,
                            gw,
                            mtu,
                        },
                    );
                }
                _ => return Err(bad()),
            }
        }
        Ok(c)
    }

    pub fn render(&self) -> String {
        let mut s = String::from("# MooLux network configuration (see: netctl help)\n");
        if let Some(h) = &self.hostname {
            s.push_str(&format!("hostname {}\n", h));
        }
        for d in &self.dns {
            s.push_str(&format!("dns {}\n", d));
        }
        for (name, mode) in &self.ifaces {
            match mode {
                Mode::Dhcp => s.push_str(&format!("iface {} dhcp\n", name)),
                Mode::Down => s.push_str(&format!("iface {} down\n", name)),
                Mode::Static {
                    addr,
                    prefix,
                    gw,
                    mtu,
                } => {
                    s.push_str(&format!("iface {} static {}/{}", name, addr, prefix));
                    if let Some(g) = gw {
                        s.push_str(&format!(" gw {}", g));
                    }
                    if let Some(m) = mtu {
                        s.push_str(&format!(" mtu {}", m));
                    }
                    s.push('\n');
                }
            }
        }
        if let Some(f) = self.forward {
            s.push_str(&format!("forward {}\n", if f { "on" } else { "off" }));
        }
        s
    }

    /// A missing file is an empty configuration.
    pub fn load() -> Result<Config, String> {
        match fs::read_to_string(CONF_PATH) {
            Ok(t) => Config::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {}", CONF_PATH, e)),
        }
    }

    pub fn store(&self) -> Result<(), String> {
        fs::write(CONF_PATH, self.render()).map_err(|e| format!("{}: {}", CONF_PATH, e))
    }
}

pub fn v4_cidr(s: &str) -> Result<(Ipv4Addr, u8), String> {
    match parse_cidr(s)? {
        (IpAddr::V4(a), p) if s.contains('/') => Ok((a, p)),
        _ => Err(format!("expected IPv4 <address/prefix>, got '{}'", s)),
    }
}

fn marker(iface: &str) -> String {
    format!("{}/{}.dhcp", RUN_DIR, iface)
}

/// Ask for a lease on `iface` (no change is made to the system yet).
async fn acquire(h: &Handle, iface: &str) -> Result<(u32, [u8; 6], dhcp::DhcpLease), String> {
    let link = find_link(h, iface).await?;
    let mac: [u8; 6] = link
        .mac
        .as_deref()
        .and_then(|m| m.try_into().ok())
        .ok_or_else(|| format!("interface '{}' has no 6-byte MAC address", iface))?;
    link_up(h, link.index).await?;
    let name = iface.to_string();
    let lease = tokio::task::spawn_blocking(move || dhcp::discover_and_request(&name, mac))
        .await
        .map_err(|e| format!("dhcp task error: {}", e))??;
    Ok((link.index, mac, lease))
}

/// Put a lease into effect: address, default route, name servers, and the marker.
async fn apply_lease(h: &Handle, index: u32, iface: &str, lease: &dhcp::DhcpLease) -> Result<(), String> {
    flush_addrs(h, index, true, false).await?;
    add_addr(h, index, IpAddr::V4(lease.ip), lease.prefix_len).await?;
    if let Some(gw) = lease.router {
        flush_default_routes(h, Some(index)).await;
        add_default_route(h, gw).await?;
    }
    write_resolv_conf(&lease.dns_servers);
    let _ = fs::create_dir_all(RUN_DIR);
    let _ = fs::write(marker(iface), format!("{}/{}\n", lease.ip, lease.prefix_len));
    Ok(())
}

pub async fn dhcp_up(h: &Handle, iface: &str) -> Result<(), String> {
    stop_keeper(iface);
    let (index, _mac, lease) = acquire(h, iface).await?;
    apply_lease(h, index, iface, &lease).await?;

    let list: Vec<String> = lease.dns_servers.iter().map(|d| d.to_string()).collect();
    println!(
        "[dhcp] {}: {}/{}{} gw={} dns={}",
        iface,
        lease.ip,
        lease.prefix_len,
        lease
            .lease_secs
            .map(|s| format!(" ({}s)", s))
            .unwrap_or_default(),
        lease
            .router
            .map(|g| g.to_string())
            .unwrap_or_else(|| "none".into()),
        if list.is_empty() {
            "none".into()
        } else {
            list.join(",")
        }
    );
    start_keeper(iface, &lease);
    Ok(())
}

// --- keeping the lease -----------------------------------------------------------------

fn keeper_pid_file(iface: &str) -> String {
    format!("{}/{}.keeper", RUN_DIR, iface)
}

fn lease_file(iface: &str) -> String {
    format!("{}/{}.lease", RUN_DIR, iface)
}

/// Stop the process that renews the lease of `iface`, if one runs (a process that is not
/// ours any more under that number is left alone).
fn stop_keeper(iface: &str) {
    let Some(pid) = fs::read_to_string(keeper_pid_file(iface)).ok().and_then(|t| t.trim().parse::<i32>().ok()) else { return };
    let ours = fs::read(format!("/proc/{}/cmdline", pid)).is_ok_and(|c| c.split(|&b| b == 0).any(|a| a == b"dhcp-keep"));
    if ours {
        // SAFETY: a plain signal to a process that was just checked to be our keeper.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    let _ = fs::remove_file(keeper_pid_file(iface));
}

/// A lease that ends needs a process that renews it: `netctl dhcp-keep IFACE`, on its own.
fn start_keeper(iface: &str, lease: &dhcp::DhcpLease) {
    if dhcp::timers(lease).is_none() {
        return;
    }
    let _ = fs::create_dir_all(RUN_DIR);
    if fs::write(lease_file(iface), lease.to_text()).is_err() {
        return;
    }
    let Ok(me) = std::env::current_exe() else { return };
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(me);
    command
        .args(["dhcp-keep", iface])
        .env("PATH", "/bin")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0);
    match command.spawn() {
        // Written here as well as by the keeper itself: a renew right after this one has
        // to find it, also before it got as far as writing the file.
        Ok(child) => {
            let _ = fs::write(keeper_pid_file(iface), child.id().to_string());
        }
        Err(e) => eprintln!("[dhcp] {}: the lease will not be renewed: {}", iface, e),
    }
}

fn log_keeper(iface: &str, text: &str) {
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open("/var/log/dhcp.log") {
        let _ = writeln!(f, "{} {}", iface, text);
    }
}

/// `netctl dhcp-keep IFACE`: renew the lease at T1, rebind at T2, and when it ends (or the
/// server says no) give up the address and ask again until somebody answers.
pub async fn dhcp_keep(h: &Handle, iface: &str) -> Result<(), String> {
    let _ = fs::write(keeper_pid_file(iface), std::process::id().to_string());
    let mut lease = fs::read_to_string(lease_file(iface)).ok().and_then(|t| dhcp::DhcpLease::from_text(&t)).ok_or("no lease to keep")?;
    let link = find_link(h, iface).await?;
    let mac: [u8; 6] = link.mac.as_deref().and_then(|m| m.try_into().ok()).ok_or("no MAC address")?;
    loop {
        let Some(timers) = dhcp::timers(&lease) else { return Ok(()) };
        let start = std::time::Instant::now();
        tokio::time::sleep(timers.t1).await;
        let mut kept = None;
        loop {
            let elapsed = start.elapsed();
            if elapsed >= timers.expire {
                break;
            }
            let renewing = elapsed < timers.t2;
            let (name, current) = (iface.to_string(), lease.clone());
            let answer = tokio::task::spawn_blocking(move || dhcp::renew(&name, mac, &current, renewing)).await.unwrap_or(dhcp::Renewal::NoAnswer);
            match answer {
                dhcp::Renewal::Ack(new) => {
                    kept = Some(new);
                    break;
                }
                dhcp::Renewal::Nak => {
                    log_keeper(iface, "the server refused the address");
                    break;
                }
                dhcp::Renewal::NoAnswer => {
                    let until = if renewing { timers.t2 } else { timers.expire };
                    let wait = dhcp::retry_wait(start.elapsed(), until);
                    // At T2 the way of asking changes, so do not sleep through it.
                    tokio::time::sleep(if wait.is_zero() { std::time::Duration::from_millis(500) } else { wait }).await;
                }
            }
        }
        match kept {
            Some(new) => {
                if new.ip != lease.ip || new.prefix_len != lease.prefix_len || new.router != lease.router || new.dns_servers != lease.dns_servers {
                    apply_lease(h, link.index, iface, &new).await?;
                }
                log_keeper(iface, &format!("renewed {} for {}s", new.ip, new.lease_secs.unwrap_or(0)));
                let _ = fs::write(lease_file(iface), new.to_text());
                lease = new;
            }
            None => {
                // Over (or refused): the address is no longer ours to use.
                log_keeper(iface, &format!("lost {}; asking again", lease.ip));
                let _ = release(h, iface).await;
                let mut pause = 5;
                lease = loop {
                    match acquire(h, iface).await {
                        Ok((index, _, new)) => {
                            if let Err(e) = apply_lease(h, index, iface, &new).await {
                                log_keeper(iface, &format!("cannot use {}: {}", new.ip, e));
                            } else {
                                log_keeper(iface, &format!("got {} for {}s", new.ip, new.lease_secs.unwrap_or(0)));
                                break new;
                            }
                        }
                        Err(e) => log_keeper(iface, &format!("no lease yet: {}", e)),
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(pause)).await;
                    pause = (pause * 2).min(60);
                };
                let _ = fs::write(lease_file(iface), lease.to_text());
            }
        }
    }
}

/// `netctl dhcp6 [-S] [IF]`: ask a DHCPv6 server for an address (and name servers), or with
/// `-S` for the settings only. Addresses by router advertisement need no help from here.
pub async fn dhcp6_up(h: &Handle, args: &[String]) -> Result<(), String> {
    let stateless = args.iter().any(|a| a == "-S");
    let iface = args.iter().find(|a| !a.starts_with('-')).map_or("eth0", String::as_str).to_string();
    let link = find_link(h, &iface).await?;
    let mac: [u8; 6] = link.mac.as_deref().and_then(|m| m.try_into().ok()).ok_or_else(|| format!("interface '{}' has no 6-byte MAC address", iface))?;
    link_up(h, link.index).await?;
    let (name, scope) = (iface.clone(), link.index);
    let lease = tokio::task::spawn_blocking(move || {
        let sock = dhcp6::client_socket(&name)?;
        dhcp6::exchange(&sock, dhcp6::servers_on(scope), mac, stateless, std::time::Duration::from_millis(1500))
    })
    .await
    .map_err(|e| format!("dhcp6 task error: {}", e))??;
    if let Some(a) = lease.address {
        // A /128: the prefix and the way out come from router advertisements.
        add_addr(h, link.index, IpAddr::V6(a), 128).await?;
    }
    add_nameservers(&lease.dns.iter().map(|d| IpAddr::V6(*d)).collect::<Vec<_>>());
    println!(
        "[dhcp6] {}: {} dns={}{}",
        iface,
        lease.address.map_or("no address (stateless)".to_string(), |a| format!("{}/128 ({}s)", a, lease.valid_secs)),
        if lease.dns.is_empty() { "none".to_string() } else { lease.dns.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(",") },
        if lease.domains.is_empty() { String::new() } else { format!(" search={}", lease.domains.join(" ")) }
    );
    Ok(())
}

/// `dhcp release`: stop renewing, then drop the address.
pub async fn dhcp_release(h: &Handle, iface: &str) -> Result<(), String> {
    stop_keeper(iface);
    release(h, iface).await
}

/// Drop the address and routes of an interface, leaving the link state alone.
pub async fn release(h: &Handle, iface: &str) -> Result<(), String> {
    let link = find_link(h, iface).await?;
    flush_default_routes(h, Some(link.index)).await;
    flush_addrs(h, link.index, true, false).await?;
    let _ = fs::remove_file(marker(iface));
    Ok(())
}

pub async fn apply_iface(h: &Handle, name: &str, mode: &Mode) -> Result<(), String> {
    match mode {
        Mode::Dhcp => dhcp_up(h, name).await,
        Mode::Down => {
            dhcp_release(h, name).await?;
            let link = find_link(h, name).await?;
            link_set(h, link.index, Some(false), None, None).await
        }
        Mode::Static {
            addr,
            prefix,
            gw,
            mtu,
        } => {
            let link = find_link(h, name).await?;
            stop_keeper(name);
            link_set(h, link.index, Some(true), *mtu, None).await?;
            flush_addrs(h, link.index, true, false).await?;
            let _ = fs::remove_file(marker(name));
            add_addr(h, link.index, IpAddr::V4(*addr), *prefix).await?;
            if let Some(g) = gw {
                flush_default_routes(h, None).await;
                add_default_route(h, *g).await?;
            }
            Ok(())
        }
    }
}

fn set_hostname(name: &str) -> Result<(), String> {
    fs::write("/proc/sys/kernel/hostname", name).map_err(|e| format!("hostname: {}", e))
}

/// Boot-time setup (also `netctl apply`). A failing interface does not stop the rest.
fn unjoined_wifi(sys: &Path, name: &str) -> bool {
    let dir = sys.join(name);
    // An interface that is down refuses to say whether it has a carrier: not joined.
    dir.join("wireless").exists() && fs::read_to_string(dir.join("carrier")).map_or(true, |c| c.trim() != "1")
}

fn is_qemu() -> bool {
    fs::read_to_string("/sys/class/dmi/id/sys_vendor").is_ok_and(|v| v.starts_with("QEMU"))
}

pub async fn apply_all(h: &Handle) -> Result<(), String> {
    let lo = find_link(h, "lo").await?;
    link_up(h, lo.index).await?;
    add_addr(h, lo.index, IpAddr::V4(Ipv4Addr::LOCALHOST), 8).await?;

    let cfg = Config::load().unwrap_or_else(|e| {
        eprintln!("[net] {} (ignoring config file)", e);
        Config::default()
    });
    if let Some(n) = &cfg.hostname {
        if let Err(e) = set_hostname(n) {
            eprintln!("[net] {}", e);
        }
    }

    // Unconfigured eth0 keeps the out-of-the-box behaviour: DHCP, then the QEMU SLIRP defaults.
    if cfg.iface("eth0").is_none() {
        if let Ok(eth0) = find_link(h, "eth0").await {
            if let Err(err) = dhcp_up(h, "eth0").await {
                link_up(h, eth0.index).await?;
                // The fixed SLIRP addresses only make sense inside QEMU.
                if is_qemu() {
                    eprintln!("[net] DHCP on eth0 failed ({}), using static fallback", err);
                    add_addr(h, eth0.index, IpAddr::V4(Ipv4Addr::new(10, 0, 2, 15)), 24).await?;
                    add_default_route(h, Ipv4Addr::new(10, 0, 2, 2)).await?;
                    write_resolv_conf(&[Ipv4Addr::new(10, 0, 2, 3), Ipv4Addr::new(1, 1, 1, 1)]);
                } else {
                    eprintln!("[net] DHCP on eth0 failed ({}); set an address with netctl", err);
                }
            }
        } else {
            println!("[net] lo=127.0.0.1/8 (eth0 not present)");
        }
    }
    for (name, mode) in &cfg.ifaces {
        // Wi-Fi that is not joined to a network has nobody to answer: the Wi-Fi daemon
        // asks for an address once it is. Waiting here would only hold up the start.
        if matches!(mode, Mode::Dhcp) && unjoined_wifi(Path::new("/sys/class/net"), name) {
            println!("[net] {}: not joined to a network yet", name);
            continue;
        }
        if let Err(e) = apply_iface(h, name, mode).await {
            eprintln!("[net] {}: {}", name, e);
        }
    }

    // Explicit DNS wins over whatever DHCP handed out.
    write_resolv_conf(&cfg.dns);
    write_ip_forward(cfg.forward.unwrap_or(false));
    Ok(())
}

/// Write the live network state to the config file.
pub async fn save(h: &Handle) -> Result<(), String> {
    let mut cfg = Config {
        hostname: fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|s| s.trim().to_string()),
        forward: Some(read_ip_forward()),
        ..Config::default()
    };
    let addrs = get_addrs(h).await?;
    let routes = get_routes(h, false).await?;
    let mut any_dhcp = false;
    for l in get_links(h).await? {
        if l.is_loopback() {
            continue;
        }
        let v4 = addrs
            .iter()
            .find(|a| a.index == l.index && a.ip.is_ipv4());
        let mode = match v4 {
            _ if !l.is_up() => Mode::Down,
            Some(a) => {
                let IpAddr::V4(addr) = a.ip else { continue };
                let leased = fs::read_to_string(marker(&l.name)).unwrap_or_default();
                if leased.trim() == format!("{}/{}", addr, a.prefix) {
                    any_dhcp = true;
                    Mode::Dhcp
                } else {
                    let gw = routes
                        .iter()
                        .filter(|r| r.dst.is_none() && r.oif == Some(l.index))
                        .find_map(|r| match r.gw {
                            Some(IpAddr::V4(g)) => Some(g),
                            _ => None,
                        });
                    Mode::Static {
                        addr,
                        prefix: a.prefix,
                        gw,
                        mtu: (l.mtu != 1500).then_some(l.mtu),
                    }
                }
            }
            None => continue,
        };
        cfg.set_iface(&l.name, mode);
    }
    // With DHCP the lease supplies DNS; pinning it would override future leases.
    if !any_dhcp {
        cfg.dns = read_resolv_conf();
    }
    cfg.store()?;
    println!("Saved to {}", CONF_PATH);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wifi_that_is_not_joined_is_left_to_the_daemon() {
        let dir = std::env::temp_dir().join(format!("moolux-unjoined-{}", std::process::id()));
        for (name, wireless, carrier) in [("eth0", false, "0"), ("wlan0", true, "0"), ("wlan1", true, "1")] {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("carrier"), format!("{carrier}\n")).unwrap();
            if wireless {
                fs::create_dir_all(dir.join(name).join("wireless")).unwrap();
            }
        }
        let asked: Vec<bool> = ["eth0", "wlan0", "wlan1", "gone"].iter().map(|n| unjoined_wifi(&dir, n)).collect();
        assert_eq!(asked, [false, true, false, false]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn roundtrip() {
        let text = "# c\nhostname r1\ndns 1.1.1.1\niface eth0 dhcp\n\
                    iface eth1 static 192.168.1.1/24 gw 192.168.1.254 mtu 1400 # lan\n\
                    iface eth2 down\nforward off\n";
        let c = Config::parse(text).unwrap();
        assert_eq!(c.ifaces.len(), 3);
        assert_eq!(Config::parse(&c.render()).unwrap(), c);
    }

    #[test]
    fn rejects_garbage() {
        assert!(Config::parse("iface eth0 static 10.0.0.1").is_err());
        assert!(Config::parse("iface eth0 static 10.0.0.1/24 gw").is_err());
        assert!(Config::parse("dns nope").is_err());
    }
}
