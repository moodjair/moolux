use std::sync::atomic::{AtomicBool, Ordering};
use std::fs;
use std::io::{Read, Write};
use std::mem::MaybeUninit;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use socket2::{Domain, Protocol, Socket, Type};

/// The name servers of `/etc/resolv.conf`, IPv4 and IPv6, in order. A link-local server
/// written with a zone (`fe80::1%eth0`) is skipped: it cannot be reached without the zone.
pub fn read_nameservers() -> Vec<IpAddr> {
    let text = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let mut found: Vec<IpAddr> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|rest| rest.trim().parse::<IpAddr>().ok())
        .collect();
    if found.is_empty() {
        found.push(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)));
    }
    found
}

fn encode_dns_name(domain: &str, out: &mut Vec<u8>) -> Result<(), String> {
    let trimmed = domain.trim_end_matches('.');
    if trimmed.is_empty() {
        return Err("empty domain name".to_string());
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("invalid DNS label '{}'", label));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(())
}

fn skip_dns_name(buf: &[u8], mut pos: usize) -> Option<usize> {
    let mut steps = 0;
    while pos < buf.len() && steps < 128 {
        let len = buf[pos];
        if len == 0 {
            return Some(pos + 1);
        }
        if (len & 0xC0) == 0xC0 {
            if pos + 1 >= buf.len() {
                return None;
            }
            return Some(pos + 2);
        }
        pos += 1 + (len as usize);
        steps += 1;
    }
    None
}

pub const TYPE_A: u16 = 1;
pub const TYPE_AAAA: u16 = 28;

/// A standard recursive query for `domain` of record type `qtype`.
fn dns_query(txid: u16, domain: &str, qtype: u16) -> Result<Vec<u8>, String> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&txid.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // Standard query, RD=1
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    encode_dns_name(domain, &mut pkt)?;
    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS = IN (1)
    Ok(pkt)
}

/// The A and AAAA records in a reply to the query with `txid`.
fn dns_answers(msg: &[u8], txid: u16) -> Result<Vec<(IpAddr, u32)>, String> {
    if msg.len() < 12 {
        return Err("truncated DNS header".to_string());
    }
    if u16::from_be_bytes([msg[0], msg[1]]) != txid {
        return Err("DNS transaction ID mismatch".to_string());
    }
    let rcode = u16::from_be_bytes([msg[2], msg[3]]) & 0x000F;
    if rcode != 0 {
        return Err(format!("DNS server returned RCODE={}", rcode));
    }
    let qdcount = u16::from_be_bytes([msg[4], msg[5]]) as usize;
    let ancount = u16::from_be_bytes([msg[6], msg[7]]) as usize;

    let mut pos = 12;
    for _ in 0..qdcount {
        pos = skip_dns_name(msg, pos).ok_or_else(|| "malformed DNS question".to_string())?;
        if pos + 4 > msg.len() {
            return Err("truncated DNS question".to_string());
        }
        pos += 4;
    }

    let mut records = Vec::new();
    for _ in 0..ancount {
        pos = skip_dns_name(msg, pos).ok_or_else(|| "malformed DNS answer name".to_string())?;
        if pos + 10 > msg.len() {
            return Err("truncated DNS resource record".to_string());
        }
        let rtype = u16::from_be_bytes([msg[pos], msg[pos + 1]]);
        let rclass = u16::from_be_bytes([msg[pos + 2], msg[pos + 3]]);
        let ttl = u32::from_be_bytes([msg[pos + 4], msg[pos + 5], msg[pos + 6], msg[pos + 7]]);
        let rdlen = u16::from_be_bytes([msg[pos + 8], msg[pos + 9]]) as usize;
        pos += 10;
        if pos + rdlen > msg.len() {
            return Err("truncated DNS rdata".to_string());
        }
        if rclass == 1 {
            if rtype == TYPE_A && rdlen == 4 {
                records.push((IpAddr::V4(Ipv4Addr::new(msg[pos], msg[pos + 1], msg[pos + 2], msg[pos + 3])), ttl));
            } else if rtype == TYPE_AAAA && rdlen == 16 {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&msg[pos..pos + 16]);
                records.push((IpAddr::V6(Ipv6Addr::from(octets)), ttl));
            }
        }
        pos += rdlen;
    }
    Ok(records)
}

/// Ask `nameserver` (IPv4 or IPv6, port 53) for the records of type `qtype` of `domain`.
pub fn query_dns(domain: &str, qtype: u16, nameserver: IpAddr) -> Result<(Vec<(IpAddr, u32)>, Duration), String> {
    let txid: u16 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.subsec_nanos() & 0xFFFF) as u16)
        .unwrap_or(0x4242)
        ^ 0x5A5A;
    let pkt = dns_query(txid, domain, qtype)?;

    let bind = if nameserver.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
    let sock = UdpSocket::bind(bind).map_err(|e| format!("udp bind: {}", e))?;
    sock.set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| format!("timeout: {}", e))?;

    let start = Instant::now();
    sock.send_to(&pkt, SocketAddr::new(nameserver, 53))
        .map_err(|e| format!("send to {}:53: {}", nameserver, e))?;

    let mut buf = [0u8; 1232];
    let (n, _) = sock
        .recv_from(&mut buf)
        .map_err(|e| format!("no DNS reply from {}:53: {}", nameserver, e))?;
    let elapsed = start.elapsed();
    Ok((dns_answers(&buf[..n], txid)?, elapsed))
}

/// Which kind of address a command wants (`-4`, `-6`, or whichever the name has).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Family {
    #[default]
    Any,
    V4,
    V6,
}

/// An address written out, with or without the brackets of `[::1]`.
pub fn parse_literal(host: &str) -> Option<IpAddr> {
    let inner = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    inner.parse().ok()
}

/// The address of `host`: a literal, or the first A record (IPv4 is preferred) or else the
/// first AAAA record, asking the servers of `/etc/resolv.conf` in turn.
pub fn resolve_host(host: &str, family: Family) -> Result<IpAddr, String> {
    if let Some(ip) = parse_literal(host) {
        return match (family, ip) {
            (Family::V4, IpAddr::V6(_)) => Err(format!("'{}' is an IPv6 address", host)),
            (Family::V6, IpAddr::V4(_)) => Err(format!("'{}' is an IPv4 address", host)),
            _ => Ok(ip),
        };
    }
    let mut last = String::from("no name server");
    for ns in read_nameservers() {
        for (wanted, qtype) in [(Family::V4, TYPE_A), (Family::V6, TYPE_AAAA)] {
            if family != Family::Any && family != wanted {
                continue;
            }
            match query_dns(host, qtype, ns) {
                Ok((records, _)) => {
                    if let Some((ip, _)) = records.first() {
                        return Ok(*ip);
                    }
                }
                Err(e) => last = e,
            }
        }
    }
    Err(match family {
        Family::V4 => format!("no IPv4 (A) record found for '{}' ({})", host, last),
        Family::V6 => format!("no IPv6 (AAAA) record found for '{}' ({})", host, last),
        Family::Any => format!("cannot resolve '{}' ({})", host, last),
    })
}

pub fn resolve_host_v4(host: &str) -> Result<Ipv4Addr, String> {
    match resolve_host(host, Family::V4)? {
        IpAddr::V4(ip) => Ok(ip),
        IpAddr::V6(_) => Err(format!("no IPv4 (A) record found for '{}'", host)),
    }
}

/// `nslookup HOST [SERVER]`, with `qtype` A, AAAA or (None) both.
pub fn cmd_dns(host: &str, qtype: Option<u16>, server: Option<IpAddr>) -> Result<(), String> {
    if host.trim_end_matches('.').to_ascii_lowercase().ends_with(".local") {
        println!("Server:   224.0.0.251:5353 (mDNS)");
        let (records, elapsed) = crate::mdns::resolve_local(host)?;
        for (ip, ttl) in records {
            println!("Address:  {}  (TTL {}s)", ip, ttl);
        }
        println!("Latency:  {:.2} ms", elapsed.as_secs_f64() * 1000.0);
        return Ok(());
    }
    let ns = server.unwrap_or_else(|| read_nameservers()[0]);
    println!("Server:   {}:53", ns);
    let types: Vec<u16> = qtype.map_or(vec![TYPE_A, TYPE_AAAA], |t| vec![t]);
    let mut total = Duration::ZERO;
    let mut printed = 0;
    let mut failure = None;
    for t in types.iter().copied() {
        match query_dns(host, t, ns) {
            Ok((records, elapsed)) => {
                total += elapsed;
                for (ip, ttl) in records {
                    println!("Address:  {}  (TTL {}s)", ip, ttl);
                    printed += 1;
                }
            }
            // A name with only one kind of record is not a failure while the other kind answers.
            Err(e) => failure = Some(e),
        }
    }
    if printed == 0 {
        return Err(failure.unwrap_or_else(|| format!("no records for {}", host)));
    }
    println!("Latency:  {:.2} ms", total.as_secs_f64() * 1000.0);
    Ok(())
}

fn icmp_checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        sum += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    if let Some(&rem) = chunks.remainder().first() {
        sum += ((rem as u16) << 8) as u32;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

pub struct PingOpts {
    pub family: Family,
    /// `None` keeps going until Ctrl+C.
    pub count: Option<u64>,
    pub interval: Duration,
    pub timeout: Duration,
    pub size: usize,
    pub ttl: Option<u32>,
    pub quiet: bool,
    pub deadline: Option<Duration>,
}

impl Default for PingOpts {
    fn default() -> Self {
        PingOpts {
            family: Family::Any,
            count: None,
            interval: Duration::from_secs(1),
            timeout: Duration::from_secs(2),
            size: 56,
            ttl: None,
            quiet: false,
            deadline: None,
        }
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

pub fn cmd_ping(host: &str, o: &PingOpts) -> Result<(), String> {
    let target_ip = resolve_host(host, o.family)?;
    let v6 = target_ip.is_ipv6();
    let sock = if v6 {
        Socket::new(Domain::IPV6, Type::RAW, Some(Protocol::ICMPV6))
    } else {
        Socket::new(Domain::IPV4, Type::RAW, Some(Protocol::ICMPV4))
    }
    .map_err(|e| format!("icmp raw socket: {}", e))?;
    if let Some(ttl) = o.ttl {
        if v6 { sock.set_unicast_hops_v6(ttl) } else { sock.set_ttl_v4(ttl) }
            .map_err(|e| format!("set ttl {}: {}", ttl, e))?;
    }

    let ident = (std::process::id() & 0xFFFF) as u16;
    let dst: socket2::SockAddr = SocketAddr::new(target_ip, 0).into();
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGINT, stop as extern "C" fn(libc::c_int) as libc::sighandler_t) };

    println!(
        "PING {} ({}) {}({}) bytes of data.",
        host,
        target_ip,
        o.size,
        o.size + if v6 { 48 } else { 28 }
    );

    let begin = Instant::now();
    let expired = || o.deadline.is_some_and(|d| begin.elapsed() >= d);
    let mut transmitted = 0u64;
    let mut rtts: Vec<f64> = Vec::new();
    let mut rx_buf = vec![MaybeUninit::<u8>::uninit(); 65535];
    let mut pkt = vec![0u8; 8 + o.size];
    for (i, b) in pkt[8..].iter_mut().enumerate() {
        *b = (0x20 + (i % 64)) as u8;
    }

    while !STOP.load(Ordering::SeqCst) && !expired() && o.count != Some(transmitted) {
        let seq = (transmitted + 1) as u16;
        pkt[0] = if v6 { 128 } else { 8 }; // Echo Request
        pkt[2..4].fill(0);
        pkt[4..6].copy_from_slice(&ident.to_be_bytes());
        pkt[6..8].copy_from_slice(&seq.to_be_bytes());
        // The kernel fills in the checksum of an ICMPv6 message itself.
        if !v6 {
            let csum = icmp_checksum(&pkt);
            pkt[2..4].copy_from_slice(&csum.to_be_bytes());
        }

        let start = Instant::now();
        sock.send_to(&pkt, &dst)
            .map_err(|e| format!("send_to {}: {}", target_ip, e))?;
        transmitted += 1;

        let mut got_reply = false;
        while !STOP.load(Ordering::SeqCst) {
            let left = o.timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            sock.set_read_timeout(Some(left))
                .map_err(|e| format!("set_read_timeout: {}", e))?;
            let Ok((n, addr)) = sock.recv_from(&mut rx_buf) else {
                break;
            };
            let rtt = start.elapsed().as_secs_f64() * 1000.0;
            // SAFETY: recv_from initialised the first `n` bytes.
            let raw = unsafe { std::slice::from_raw_parts(rx_buf.as_ptr() as *const u8, n) };
            // IPv4 raw sockets hand over the IP header too; IPv6 ones do not.
            let (icmp, hops): (&[u8], Option<u8>) = if v6 {
                if raw.len() < 8 {
                    continue;
                }
                (raw, None)
            } else {
                if raw.len() < 28 {
                    continue;
                }
                let ihl = ((raw[0] & 0x0F) as usize) * 4;
                if raw.len() < ihl + 8 {
                    continue;
                }
                (&raw[ihl..], Some(raw[8]))
            };
            let rx_id = u16::from_be_bytes([icmp[4], icmp[5]]);
            let rx_seq = u16::from_be_bytes([icmp[6], icmp[7]]);
            let from = addr.as_socket().map(|s| s.ip()).unwrap_or(target_ip);
            let (reply, exceeded) = if v6 { (129, 3) } else { (0, 11) };
            // A router reporting that the TTL ran out on the way.
            if icmp[0] == exceeded {
                if !o.quiet {
                    println!("From {} icmp_seq={} Time to live exceeded", from, seq);
                }
                got_reply = true;
                break;
            }
            if icmp[0] == reply && rx_id == ident && rx_seq == seq {
                if !o.quiet {
                    let ttl = hops.map(|t| format!(" ttl={}", t)).unwrap_or_default();
                    println!("{} bytes from {}: icmp_seq={}{} time={:.2} ms", icmp.len(), from, seq, ttl, rtt);
                }
                rtts.push(rtt);
                got_reply = true;
                break;
            }
        }
        if !got_reply && !o.quiet && !STOP.load(Ordering::SeqCst) {
            println!("Request timeout for icmp_seq {}", seq);
        }

        // Sleep in slices so that Ctrl+C is noticed at once.
        while o.count != Some(transmitted)
            && start.elapsed() < o.interval
            && !STOP.load(Ordering::SeqCst)
            && !expired()
        {
            let left = o.interval.saturating_sub(start.elapsed());
            thread::sleep(left.min(Duration::from_millis(50)));
        }
    }

    let received = rtts.len() as u64;
    let loss = ((transmitted - received) * 100)
        .checked_div(transmitted)
        .unwrap_or(0);
    println!(
        "\n--- {} ping statistics ---\n{} packets transmitted, {} received, {}% packet loss, time {}ms",
        host,
        transmitted,
        received,
        loss,
        begin.elapsed().as_millis()
    );
    if !rtts.is_empty() {
        let min = rtts.iter().copied().fold(f64::INFINITY, f64::min);
        let max = rtts.iter().copied().fold(0.0, f64::max);
        let avg = rtts.iter().sum::<f64>() / (rtts.len() as f64);
        println!("rtt min/avg/max = {:.2}/{:.2}/{:.2} ms", min, avg, max);
    }
    if received == 0 {
        return Err(format!("no reply from {}", target_ip));
    }
    Ok(())
}

/// `host`, `host:port`, `[v6]` or `[v6]:port`, with `default` when no port is given.
pub fn split_host_port(text: &str, default: u16) -> Result<(&str, u16), String> {
    let port = |p: &str| p.parse::<u16>().map_err(|_| format!("invalid port '{}'", p));
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or_else(|| format!("missing ] in '{}'", text))?;
        return match after.strip_prefix(':') {
            Some(p) => Ok((host, port(p)?)),
            None if after.is_empty() => Ok((host, default)),
            None => Err(format!("invalid address '{}'", text)),
        };
    }
    // More than one colon and no brackets is a bare IPv6 address.
    if text.matches(':').count() > 1 {
        return Ok((text, default));
    }
    match text.split_once(':') {
        Some((h, p)) => Ok((h, port(p)?)),
        None => Ok((text, default)),
    }
}

pub fn cmd_http(target: &str) -> Result<(), String> {
    if target.starts_with("https://") {
        return Err("plain HTTP only (use http://<host>[:port][/path])".to_string());
    }
    let rest = target.strip_prefix("http://").unwrap_or(target);
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = split_host_port(host_port, 80)?;

    let ip = resolve_host(host, Family::Any)?;
    let addr = SocketAddr::new(ip, port);
    let start = Instant::now();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("connect {}: {}", addr, e))?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: MooLux/0.3\r\nConnection: close\r\n\r\n",
        path, host
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("write: {}", e))?;

    let mut resp = Vec::new();
    let mut buf = [0u8; 2048];
    while resp.len() < 4096 {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => resp.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    let elapsed = start.elapsed();

    let text = String::from_utf8_lossy(&resp);
    println!("[http] connected to {} ({:.1} ms)", addr, elapsed.as_secs_f64() * 1000.0);
    for line in text.lines().take(20) {
        println!("{}", line);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reply to `query` with the given answers: (type, rdata).
    fn reply(query: &[u8], answers: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut r = query.to_vec();
        r[2] = 0x81;
        r[3] = 0x80;
        r[6..8].copy_from_slice(&(answers.len() as u16).to_be_bytes());
        for (t, data) in answers {
            r.extend([0xc0, 0x0c]); // the name, pointing at the question
            r.extend(t.to_be_bytes());
            r.extend(1u16.to_be_bytes());
            r.extend(300u32.to_be_bytes());
            r.extend((data.len() as u16).to_be_bytes());
            r.extend(data);
        }
        r
    }

    #[test]
    fn a_query_names_its_type() {
        let q = dns_query(7, "example.com", TYPE_AAAA).unwrap();
        assert_eq!(&q[..2], &[0, 7]);
        // ... 3 "com" 0, then QTYPE and QCLASS.
        assert_eq!(&q[q.len() - 4..], &[0, 28, 0, 1]);
        assert_eq!(&dns_query(7, "example.com", TYPE_A).unwrap()[q.len() - 4..], &[0, 1, 0, 1]);
    }

    #[test]
    fn aaaa_and_a_records_are_both_read() {
        let q = dns_query(9, "example.com", TYPE_AAAA).unwrap();
        let v6 = Ipv6Addr::new(0x2606, 0x4700, 0, 0, 0, 0, 0x6810, 0x84e5);
        let r = reply(&q, &[(TYPE_AAAA, v6.octets().to_vec()), (TYPE_A, vec![1, 2, 3, 4]), (5, vec![0])]);
        let got = dns_answers(&r, 9).unwrap();
        assert_eq!(got, vec![(IpAddr::V6(v6), 300), (IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)), 300)]);
        // A reply for another query, a refusal and a cut-off one.
        assert!(dns_answers(&r, 10).is_err());
        let mut refused = r.clone();
        refused[3] = 0x85;
        assert!(dns_answers(&refused, 9).unwrap_err().contains("RCODE=5"));
        assert!(dns_answers(&r[..r.len() - 3], 9).is_err());
        // An AAAA record of the wrong length is ignored, not read past.
        let short = reply(&q, &[(TYPE_AAAA, vec![1; 15])]);
        assert!(dns_answers(&short, 9).unwrap().is_empty());
    }

    #[test]
    fn garbage_never_panics_in_dns() {
        let q = dns_query(1, "a.b", TYPE_A).unwrap();
        let mut x = 0x2545f4914f6cdd1du64;
        for len in 0..200usize {
            let mut b: Vec<u8> = (0..len).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 24) as u8 }).collect();
            if len > 12 {
                b[..2].copy_from_slice(&q[..2]);
                b[2] = 0x81;
                b[3] = 0x80;
            }
            let _ = dns_answers(&b, 1);
        }
    }

    #[test]
    fn addresses_are_read_with_and_without_brackets() {
        assert_eq!(parse_literal("::1"), Some(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert_eq!(parse_literal("[fec0::2]"), Some("fec0::2".parse().unwrap()));
        assert_eq!(parse_literal("10.0.2.2"), Some("10.0.2.2".parse().unwrap()));
        assert_eq!(parse_literal("example.com"), None);
        assert_eq!(resolve_host("::1", Family::Any).unwrap(), IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert!(resolve_host("::1", Family::V4).is_err());
        assert!(resolve_host("127.0.0.1", Family::V6).is_err());
    }

    #[test]
    fn hosts_and_ports_are_split() {
        assert_eq!(split_host_port("example.com", 80), Ok(("example.com", 80)));
        assert_eq!(split_host_port("example.com:8080", 80), Ok(("example.com", 8080)));
        assert_eq!(split_host_port("[::1]", 80), Ok(("::1", 80)));
        assert_eq!(split_host_port("[::1]:8080", 80), Ok(("::1", 8080)));
        assert_eq!(split_host_port("fe80::1", 80), Ok(("fe80::1", 80)));
        assert!(split_host_port("[::1", 80).is_err());
        assert!(split_host_port("[::1]x", 80).is_err());
        assert!(split_host_port("host:notaport", 80).is_err());
    }
}
