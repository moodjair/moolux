//! DNS over HTTPS: `netctl doh on|off|status`. A resolver on 127.0.0.53 takes the system's
//! ordinary DNS queries and asks a DoH server (RFC 8484) for them, so that the network in
//! between does not see the names. It runs as a service of `svcd` (`netctl doh serve`).
//!
//! Switching on first asks the server for a name; if that fails nothing is changed, so DNS is
//! never left pointing at a resolver that cannot answer.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::dnsfwd::{limited, DnsCache};

pub const CONF: &str = "/etc/doh.conf";
const SERVICE: &str = "/etc/services/doh.conf";
const BACKUP: &str = "/etc/resolv.conf.pre-doh";
const RESOLV: &str = "/etc/resolv.conf";
pub const STUB: &str = "127.0.0.53";
pub const DEFAULT_SERVER: &str = "https://1.1.1.1/dns-query";
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub struct Config {
    pub server: String,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let mut server = DEFAULT_SERVER.to_string();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match line.split_once(char::is_whitespace) {
                Some(("server", v)) => server = v.trim().to_string(),
                _ => return Err(format!("unknown line '{}'", line)),
            }
        }
        check_server(&server)?;
        Ok(Config { server })
    }
}

/// Only https, and nothing that could carry other things in the address.
fn check_server(server: &str) -> Result<(), String> {
    if !server.starts_with("https://") || server.contains(char::is_whitespace) || server.contains('\0') {
        return Err("the DoH server must be an https:// address".into());
    }
    Ok(())
}

/// Whether the system's DNS is meant to go through the resolver here.
pub fn active() -> bool {
    fs::metadata(CONF).is_ok()
}

fn config() -> Result<Config, String> {
    Config::parse(&fs::read_to_string(CONF).map_err(|e| format!("{}: {}", CONF, e))?)
}

/// One query, asked of the server; the answer is checked to belong to it.
pub fn query(server: &str, packet: &[u8]) -> Result<Vec<u8>, String> {
    let mut o = moolux_fetch::Options::new();
    o.method = "POST".into();
    o.headers = vec![("Content-Type".into(), "application/dns-message".into()), ("Accept".into(), "application/dns-message".into())];
    o.body = packet.to_vec();
    o.max_redirects = 0;
    o.timeout = Some(TIMEOUT);
    o.deadline = Some(TIMEOUT * 2);
    let mut r = moolux_fetch::request(server, &o)?;
    if r.status != 200 {
        return Err(format!("the server answered {}", r.status));
    }
    let mut body = Vec::new();
    (&mut r).take(64 * 1024).read_to_end(&mut body).map_err(|e| e.to_string())?;
    if body.len() < 12 || body[..2] != packet[..2] {
        return Err("not an answer to the question".into());
    }
    Ok(body)
}

fn probe(server: &str) -> Result<(), String> {
    let mut q = vec![0x4d, 0x4c, 0x01, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
    for label in ["example", "com"] {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    let a = query(server, &q)?;
    // The answer's rcode must be NOERROR with at least one answer.
    if a[3] & 0x0f != 0 || (a[6] == 0 && a[7] == 0) {
        return Err("the server gave no address for example.com".into());
    }
    Ok(())
}

fn serve_udp(socket: UdpSocket, server: String) {
    let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let cache = Arc::new(Mutex::new(DnsCache::default()));
    let mut buf = [0u8; 4096];
    loop {
        let Ok((n, client)) = socket.recv_from(&mut buf) else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if n < 12 {
            continue;
        }
        let packet = buf[..n].to_vec();
        if let Ok(mut c) = cache.lock() {
            if let Some(hit) = c.lookup(&packet, Instant::now()) {
                let _ = socket.send_to(&hit, client);
                continue;
            }
        }
        let Ok(reply_on) = socket.try_clone() else { continue };
        let (cache, server) = (cache.clone(), server.clone());
        limited(&pending, move || {
            if let Ok(answer) = query(&server, &packet) {
                if let Ok(mut c) = cache.lock() {
                    c.insert(&packet, &answer, Instant::now());
                }
                let _ = reply_on.send_to(&answer, client);
            }
        });
    }
}

fn serve_tcp_one(mut client: TcpStream, server: &str) -> io::Result<()> {
    client.set_read_timeout(Some(TIMEOUT))?;
    client.set_write_timeout(Some(TIMEOUT))?;
    let mut len = [0u8; 2];
    client.read_exact(&mut len)?;
    let n = u16::from_be_bytes(len) as usize;
    if n < 12 {
        return Ok(());
    }
    let mut packet = vec![0u8; n];
    client.read_exact(&mut packet)?;
    if let Ok(answer) = query(server, &packet) {
        client.write_all(&(answer.len() as u16).to_be_bytes())?;
        client.write_all(&answer)?;
    }
    Ok(())
}

/// Run in the foreground (as a service).
fn serve() -> Result<(), String> {
    let cfg = config()?;
    let at: SocketAddr = format!("{}:53", STUB).parse().map_err(|_| "bad address")?;
    let datagrams = UdpSocket::bind(at).map_err(|e| format!("{}: {}", at, e))?;
    let listener = TcpListener::bind(at).map_err(|e| format!("{}: {}", at, e))?;
    let server = cfg.server.clone();
    thread::spawn(move || serve_udp(datagrams, server));
    let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for client in listener.incoming().flatten() {
        let server = cfg.server.clone();
        limited(&pending, move || {
            let _ = serve_tcp_one(client, &server);
        });
    }
    Ok(())
}

fn on(args: &[String]) -> Result<(), String> {
    let mut server = DEFAULT_SERVER.to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--server" => server = it.next().ok_or("--server needs an address")?.clone(),
            other => return Err(format!("unexpected '{}'", other)),
        }
    }
    check_server(&server)?;
    println!("asking {} for example.com ...", server);
    probe(&server).map_err(|e| format!("{}: {} (nothing was changed)", server, e))?;
    fs::write(CONF, format!("# DNS over HTTPS: netctl doh on|off\nserver {}\n", server)).map_err(|e| format!("{}: {}", CONF, e))?;
    if !std::path::Path::new(BACKUP).exists() {
        let _ = fs::copy(RESOLV, BACKUP);
    }
    fs::create_dir_all("/etc/services").map_err(|e| e.to_string())?;
    fs::write(SERVICE, "command /bin/netctl doh serve\nrestart always\n").map_err(|e| format!("{}: {}", SERVICE, e))?;
    // The resolver must be listening before the system is pointed at it.
    let end = Instant::now() + Duration::from_secs(10);
    let probe_stub = || {
        UdpSocket::bind("127.0.0.1:0").ok().and_then(|s| {
            s.set_read_timeout(Some(Duration::from_millis(800))).ok()?;
            s.send_to(&[0x4d, 0x4c, 0x01, 0, 0, 1, 0, 0, 0, 0, 0, 0, 7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1], format!("{}:53", STUB)).ok()?;
            let mut b = [0u8; 512];
            s.recv(&mut b).ok().filter(|n| *n >= 12)
        })
    };
    while Instant::now() < end && probe_stub().is_none() {
        thread::sleep(Duration::from_millis(300));
    }
    if probe_stub().is_none() {
        let _ = fs::remove_file(SERVICE);
        let _ = fs::remove_file(CONF);
        return Err("the resolver did not start (is svcd running?); nothing was changed".into());
    }
    fs::write(RESOLV, format!("# Generated by MooLux netctl doh (netctl doh off to undo)\nnameserver {}\n", STUB)).map_err(|e| e.to_string())?;
    println!("DNS over HTTPS is on: names go through {} (resolver on {}).", server, STUB);
    Ok(())
}

fn off() -> Result<(), String> {
    let _ = fs::remove_file(CONF);
    let _ = fs::remove_file(SERVICE);
    match fs::read_to_string(BACKUP) {
        Ok(old) if !old.contains(STUB) => {
            fs::write(RESOLV, old).map_err(|e| e.to_string())?;
            let _ = fs::remove_file(BACKUP);
        }
        _ => println!("the old name servers are not known: renew the lease (netctl dhcp renew) to get them again"),
    }
    println!("DNS over HTTPS is off.");
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("on") => on(&args[1..]),
        Some("off") => off(),
        Some("serve") => serve(),
        Some("status") | None => {
            match config() {
                Ok(c) if active() => println!("on: {} (resolver on {})", c.server, STUB),
                _ => println!("off"),
            }
            Ok(())
        }
        _ => Err("usage: netctl doh on [--server https://HOST/dns-query] | off | status".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the Internet: `cargo test -p moolux-net doh -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_server_answers() {
        probe(DEFAULT_SERVER).unwrap();
    }

    #[test]
    fn the_server_is_https_and_the_default_is_cloudflare() {
        assert_eq!(Config::parse("").unwrap().server, DEFAULT_SERVER);
        assert_eq!(Config::parse("# c\nserver https://dns.example/dns-query\n").unwrap().server, "https://dns.example/dns-query");
        assert!(Config::parse("server http://dns.example/q").is_err());
        assert!(Config::parse("server https://a b").is_err());
        assert!(Config::parse("fallback plain").is_err());
    }
}
