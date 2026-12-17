//! Pure-Rust multicast DNS (`224.0.0.251:5353`) responder and `.local` resolver.

use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

pub const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;

fn encode_name(name: &str, out: &mut Vec<u8>) -> Result<(), String> {
    let trimmed = name.trim_end_matches('.');
    if trimmed.is_empty() {
        return Err("empty mDNS name".into());
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("invalid mDNS label '{}'", label));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(())
}

fn decode_name(buf: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut end_pos = None;
    let mut steps = 0;
    while pos < buf.len() && steps < 128 {
        let len = buf[pos];
        if len == 0 {
            let next = end_pos.unwrap_or(pos + 1);
            return Some((labels.join("."), next));
        }
        if (len & 0xC0) == 0xC0 {
            if pos + 1 >= buf.len() {
                return None;
            }
            if end_pos.is_none() {
                end_pos = Some(pos + 2);
            }
            pos = (((len & 0x3F) as usize) << 8) | (buf[pos + 1] as usize);
            steps += 1;
            continue;
        }
        let n = len as usize;
        pos += 1;
        if pos + n > buf.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&buf[pos..pos + n]).to_string());
        pos += n;
        steps += 1;
    }
    None
}

pub fn build_query(name: &str) -> Result<Vec<u8>, String> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // mDNS queries use txid 0
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    encode_name(name, &mut pkt)?;
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QTYPE = A
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS = IN
    Ok(pkt)
}

pub fn parse_a_answers(pkt: &[u8], wanted: &str) -> Vec<(Ipv4Addr, u32)> {
    if pkt.len() < 12 {
        return Vec::new();
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) == 0 {
        return Vec::new();
    }
    let qd = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let an = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let mut pos = 12;
    for _ in 0..qd {
        let Some((_, next)) = decode_name(pkt, pos) else { return Vec::new() };
        pos = next + 4;
        if pos > pkt.len() {
            return Vec::new();
        }
    }
    let wanted = wanted.trim_end_matches('.').to_ascii_lowercase();
    let mut out = Vec::new();
    for _ in 0..an {
        let Some((name, next)) = decode_name(pkt, pos) else { break };
        pos = next;
        if pos + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[pos], pkt[pos + 1]]);
        let rclass = u16::from_be_bytes([pkt[pos + 2], pkt[pos + 3]]) & 0x7FFF;
        let ttl = u32::from_be_bytes([pkt[pos + 4], pkt[pos + 5], pkt[pos + 6], pkt[pos + 7]]);
        let rdlen = u16::from_be_bytes([pkt[pos + 8], pkt[pos + 9]]) as usize;
        pos += 10;
        if pos + rdlen > pkt.len() {
            break;
        }
        if rtype == 1 && rclass == 1 && rdlen == 4 && name.trim_end_matches('.').eq_ignore_ascii_case(&wanted) {
            out.push((Ipv4Addr::new(pkt[pos], pkt[pos + 1], pkt[pos + 2], pkt[pos + 3]), ttl));
        }
        pos += rdlen;
    }
    out
}

pub fn build_response(query: &[u8], hostname: &str, ip: Ipv4Addr) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([query[2], query[3]]);
    if (flags & 0x8000) != 0 {
        return None;
    }
    let qd = u16::from_be_bytes([query[4], query[5]]) as usize;
    let mut pos = 12;
    let target = format!("{}.local", hostname.trim_end_matches('.').trim_end_matches(".local"));
    let mut matched = false;
    for _ in 0..qd {
        let (name, next) = decode_name(query, pos)?;
        if next + 4 > query.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([query[next], query[next + 1]]);
        let qclass = u16::from_be_bytes([query[next + 2], query[next + 3]]) & 0x7FFF;
        pos = next + 4;
        if qclass == 1 && (qtype == 1 || qtype == 255) && name.trim_end_matches('.').eq_ignore_ascii_case(&target) {
            matched = true;
            break;
        }
    }
    if !matched {
        return None;
    }
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&query[0..2]);
    out.extend_from_slice(&0x8400u16.to_be_bytes()); // Response + Authoritative
    out.extend_from_slice(&0u16.to_be_bytes()); // QDCOUNT = 0
    out.extend_from_slice(&1u16.to_be_bytes()); // ANCOUNT = 1
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    encode_name(&target, &mut out).ok()?;
    out.extend_from_slice(&1u16.to_be_bytes()); // A
    out.extend_from_slice(&0x8001u16.to_be_bytes()); // Cache-flush + IN
    out.extend_from_slice(&120u32.to_be_bytes()); // TTL 120s
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&ip.octets());
    Some(out)
}

pub fn resolve_local(domain: &str) -> Result<(Vec<(Ipv4Addr, u32)>, Duration), String> {
    let pkt = build_query(domain)?;
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(|e| e.to_string())?;
    sock.set_reuse_address(true).map_err(|e| e.to_string())?;
    let _ = sock.set_multicast_loop_v4(true);
    let _ = sock.set_multicast_ttl_v4(255);
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into()).map_err(|e| e.to_string())?;
    let udp: UdpSocket = sock.into();
    udp.set_read_timeout(Some(Duration::from_millis(1200))).map_err(|e| e.to_string())?;

    let start = Instant::now();
    udp.send_to(&pkt, SocketAddrV4::new(MDNS_ADDR, MDNS_PORT))
        .map_err(|e| format!("mDNS send: {}", e))?;

    let mut buf = [0u8; 1500];
    let deadline = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < deadline {
        match udp.recv_from(&mut buf) {
            Ok((n, _)) => {
                let answers = parse_a_answers(&buf[..n], domain);
                if !answers.is_empty() {
                    return Ok((answers, start.elapsed()));
                }
            }
            Err(_) => break,
        }
    }
    Err(format!("no mDNS answer for {}", domain))
}

fn active_ipv4_from_route() -> Option<Ipv4Addr> {
    let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let _ = host;
    for entry in fs::read_dir("/sys/class/net").into_iter().flatten().flatten() {
        let iface = entry.file_name().to_string_lossy().into_owned();
        if iface == "lo" {
            continue;
        }
        if let Some(ip) = iface_ipv4(&iface) {
            return Some(ip);
        }
    }
    None
}

fn iface_ipv4(iface: &str) -> Option<Ipv4Addr> {
    use std::os::fd::AsRawFd;
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
    let bytes = iface.as_bytes();
    if bytes.len() >= libc::IFNAMSIZ {
        return None;
    }
    for (i, &b) in bytes.iter().enumerate() {
        req.ifr_name[i] = b as libc::c_char;
    }
    // SIOCGIFADDR = 0x8915
    if unsafe { libc::ioctl(sock.as_raw_fd(), 0x8915, &mut req) } != 0 {
        return None;
    }
    let sin: libc::sockaddr_in = unsafe { std::ptr::read_unaligned(&req.ifr_ifru as *const _ as *const libc::sockaddr_in) };
    Some(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)))
}

/// Listen on `224.0.0.251:5353` and answer A queries for `<hostname>.local`.
pub fn run_responder() -> Result<(), String> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(|e| e.to_string())?;
    sock.set_reuse_address(true).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    {
        let _ = sock.set_reuse_port(true);
    }
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into()).map_err(|e| format!("mDNS bind: {}", e))?;
    // Wait quietly for a non-loopback IPv4 interface before joining multicast (avoids ENODEV spam at boot).
    loop {
        match sock.join_multicast_v4(&MDNS_ADDR, &Ipv4Addr::UNSPECIFIED) {
            Ok(()) => break,
            Err(e) if e.raw_os_error() == Some(libc::ENODEV) => {
                std::thread::sleep(Duration::from_secs(3));
            }
            Err(e) => return Err(format!("mDNS join: {}", e)),
        }
    }
    let udp: UdpSocket = sock.into();
    let mut buf = [0u8; 1500];
    loop {
        let Ok((n, _)) = udp.recv_from(&mut buf) else { continue };
        let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_else(|_| "moolux".into());
        let hostname = hostname.trim();
        let Some(ip) = active_ipv4_from_route() else { continue };
        if let Some(resp) = build_response(&buf[..n], hostname, ip) {
            let _ = udp.send_to(&resp, SocketAddrV4::new(MDNS_ADDR, MDNS_PORT));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responds_to_matching_local_query_and_parses_answer() {
        let q = build_query("moolux.local").unwrap();
        assert!(build_response(&q, "other", Ipv4Addr::new(192, 168, 1, 10)).is_none());
        let resp = build_response(&q, "moolux", Ipv4Addr::new(192, 168, 1, 42)).unwrap();
        let answers = parse_a_answers(&resp, "moolux.local");
        assert_eq!(answers, vec![(Ipv4Addr::new(192, 168, 1, 42), 120)]);
    }
}

#[cfg(test)]
#[path = "../../mangle.rs"]
mod mangle;

#[cfg(test)]
mod broken {
    use super::*;

    #[test]
    fn broken_input_does_not_panic() {
        for b in super::mangle::inputs(&[&[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 3, b'n', b'u', b'c', 5, b'l', b'o', b'c', b'a', b'l', 0, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 0, 0, 2]]) {
            let _ = parse_a_answers(&b, "nuc.local");
        }
    }
}
