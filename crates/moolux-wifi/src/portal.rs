//! Lightweight HTTP connectivity probe to detect public Wi-Fi captive portals.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const PORTAL_FILE: &str = "/run/wifi.portal";
pub const DEFAULT_PROBE: &str = "http://nmcheck.gnome.org/check_network_status.txt";

#[derive(Debug, Clone, PartialEq)]
pub enum PortalState {
    Online,
    Captive(String),
    Unknown,
}

pub fn parse_http_probe(raw: &str, probe_url: &str) -> PortalState {
    let Some((head, body)) = raw.split_once("\r\n\r\n").or_else(|| raw.split_once("\n\n")) else {
        return PortalState::Unknown;
    };
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    if (300..400).contains(&status) {
        let loc = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case("location").then(|| v.trim().to_string())
            })
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .unwrap_or_else(|| probe_url.to_string());
        return PortalState::Captive(loc);
    }
    if status == 200 {
        if body.trim() == "NetworkManager is online" {
            return PortalState::Online;
        }
        if body.to_ascii_lowercase().contains("<html") {
            return PortalState::Captive(probe_url.to_string());
        }
        return PortalState::Online;
    }
    PortalState::Unknown
}

pub fn check(probe_url: &str) -> PortalState {
    let rest = probe_url.strip_prefix("http://").unwrap_or(probe_url);
    let (host_port, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().unwrap_or(80)),
        None => (host_port, 80),
    };
    let Ok(mut addrs) = (host, port).to_socket_addrs() else {
        return PortalState::Unknown;
    };
    let Some(addr) = addrs.next() else {
        return PortalState::Unknown;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(3)) else {
        return PortalState::Unknown;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: MooLux-CaptiveCheck/1.0\r\nConnection: close\r\n\r\n",
        path, host
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return PortalState::Unknown;
    }
    let mut buf = vec![0u8; 4096];
    let mut total = 0;
    while total < buf.len() {
        match stream.read(&mut buf[total..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n,
        }
    }
    parse_http_probe(&String::from_utf8_lossy(&buf[..total]), probe_url)
}

pub fn update_portal_state() {
    match check(DEFAULT_PROBE) {
        PortalState::Captive(url) => {
            let tmp = format!("{}.new", PORTAL_FILE);
            if fs::write(&tmp, format!("{}\n", url)).is_ok() {
                let _ = fs::rename(&tmp, PORTAL_FILE);
            }
        }
        PortalState::Online => clear(),
        PortalState::Unknown => {}
    }
}

pub fn clear() {
    let _ = fs::remove_file(PORTAL_FILE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_online_and_captive_redirect() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nNetworkManager is online\n";
        assert_eq!(parse_http_probe(ok, DEFAULT_PROBE), PortalState::Online);

        let redir = "HTTP/1.1 302 Found\r\nLocation: https://wifi.hotel.local/login\r\n\r\n";
        assert_eq!(
            parse_http_probe(redir, DEFAULT_PROBE),
            PortalState::Captive("https://wifi.hotel.local/login".into())
        );

        let hijacked = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html><body>Sign in</body></html>";
        assert_eq!(parse_http_probe(hijacked, DEFAULT_PROBE), PortalState::Captive(DEFAULT_PROBE.into()));
    }
}
