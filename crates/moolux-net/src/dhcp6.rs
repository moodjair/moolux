//! DHCPv6 client (RFC 8415): an address (Solicit, Advertise, Request, Reply) or, with
//! `-S`, only the settings (Information-request, "stateless"): name servers and search
//! domains. SLAAC (the kernel) still gives addresses on its own; this is for networks that
//! hand out addresses by DHCPv6, or announce their resolvers only that way.

use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use socket2::{Domain, Protocol, Socket, Type};

const SOLICIT: u8 = 1;
const ADVERTISE: u8 = 2;
const REQUEST: u8 = 3;
const REPLY: u8 = 7;
const INFORMATION_REQUEST: u8 = 11;

const OPT_CLIENT_ID: u16 = 1;
const OPT_SERVER_ID: u16 = 2;
const OPT_IA_NA: u16 = 3;
const OPT_IA_ADDR: u16 = 5;
const OPT_ORO: u16 = 6;
const OPT_ELAPSED: u16 = 8;
const OPT_STATUS: u16 = 13;
const OPT_DNS: u16 = 23;
const OPT_DOMAINS: u16 = 24;

/// All DHCP servers and relay agents on the link.
const SERVERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 1, 0, 2);

#[derive(Debug, Default, PartialEq)]
pub struct Lease6 {
    pub address: Option<Ipv6Addr>,
    pub valid_secs: u32,
    pub dns: Vec<Ipv6Addr>,
    pub domains: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    kind: u8,
    xid: [u8; 3],
    server_id: Vec<u8>,
    client_id: Vec<u8>,
    status: u16,
    address: Option<(Ipv6Addr, u32, u32)>,
    dns: Vec<Ipv6Addr>,
    domains: Vec<String>,
}

fn option(code: u16, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + data.len());
    v.extend(code.to_be_bytes());
    v.extend((data.len() as u16).to_be_bytes());
    v.extend(data);
    v
}

/// DUID-LL: the hardware address, so that the same machine is the same client.
fn duid(mac: [u8; 6]) -> Vec<u8> {
    [&[0, 3, 0, 1][..], &mac].concat()
}

/// The IAID is made from the interface's MAC too (the last four bytes).
fn iaid(mac: [u8; 6]) -> [u8; 4] {
    [mac[2], mac[3], mac[4], mac[5]]
}

fn message(kind: u8, xid: [u8; 3], options: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![kind, xid[0], xid[1], xid[2]];
    for o in options {
        v.extend(o);
    }
    v
}

fn common(mac: [u8; 6]) -> Vec<Vec<u8>> {
    vec![
        option(OPT_CLIENT_ID, &duid(mac)),
        option(OPT_ELAPSED, &[0, 0]),
        option(OPT_ORO, &[0, 23, 0, 24]),
    ]
}

fn ia_na(mac: [u8; 6], wanted: Option<Ipv6Addr>) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(iaid(mac));
    data.extend([0; 8]); // T1, T2: the server chooses
    if let Some(a) = wanted {
        let mut addr = a.octets().to_vec();
        addr.extend([0; 8]);
        data.extend(option(OPT_IA_ADDR, &addr));
    }
    option(OPT_IA_NA, &data)
}

fn solicit(mac: [u8; 6], xid: [u8; 3]) -> Vec<u8> {
    let mut o = common(mac);
    o.push(ia_na(mac, None));
    message(SOLICIT, xid, &o)
}

fn request(mac: [u8; 6], xid: [u8; 3], server: &[u8], offered: Ipv6Addr) -> Vec<u8> {
    let mut o = common(mac);
    o.push(option(OPT_SERVER_ID, server));
    o.push(ia_na(mac, Some(offered)));
    message(REQUEST, xid, &o)
}

fn information_request(mac: [u8; 6], xid: [u8; 3]) -> Vec<u8> {
    message(INFORMATION_REQUEST, xid, &common(mac))
}

/// Walk the options of `data`; a cut-short option ends the walk (nothing is read past the end).
fn options(data: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 4 <= data.len() {
        let code = u16::from_be_bytes([data[at], data[at + 1]]);
        let len = u16::from_be_bytes([data[at + 2], data[at + 3]]) as usize;
        let Some(body) = data.get(at + 4..at + 4 + len) else { break };
        out.push((code, body));
        at += 4 + len;
    }
    out
}

fn addresses(body: &[u8]) -> Vec<Ipv6Addr> {
    body.chunks_exact(16).map(|c| Ipv6Addr::from(<[u8; 16]>::try_from(c).unwrap_or([0; 16]))).collect()
}

/// Domain names in the wire form of RFC 1035 (no compression in this option).
fn domains(body: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut name = String::new();
    while at < body.len() {
        let n = body[at] as usize;
        at += 1;
        if n == 0 {
            if !name.is_empty() {
                out.push(std::mem::take(&mut name));
            }
            continue;
        }
        let Some(label) = body.get(at..at + n) else { break };
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(label));
        at += n;
    }
    out
}

pub fn parse(buf: &[u8]) -> Option<Reply> {
    if buf.len() < 4 {
        return None;
    }
    let mut r = Reply { kind: buf[0], xid: [buf[1], buf[2], buf[3]], ..Reply::default() };
    for (code, body) in options(&buf[4..]) {
        match code {
            OPT_SERVER_ID => r.server_id = body.to_vec(),
            OPT_CLIENT_ID => r.client_id = body.to_vec(),
            OPT_STATUS if body.len() >= 2 => r.status = u16::from_be_bytes([body[0], body[1]]),
            OPT_DNS => r.dns = addresses(body),
            OPT_DOMAINS => r.domains = domains(body),
            OPT_IA_NA if body.len() >= 12 => {
                for (c, b) in options(&body[12..]) {
                    if c == OPT_IA_ADDR && b.len() >= 24 && r.address.is_none() {
                        let a = Ipv6Addr::from(<[u8; 16]>::try_from(&b[..16]).ok()?);
                        let pref = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
                        let valid = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
                        r.address = Some((a, pref, valid));
                    } else if c == OPT_STATUS && b.len() >= 2 && u16::from_be_bytes([b[0], b[1]]) != 0 {
                        // A refusal inside the association (no addresses available).
                        r.status = u16::from_be_bytes([b[0], b[1]]);
                    }
                }
            }
            _ => {}
        }
    }
    Some(r)
}

fn transaction_id(mac: [u8; 6]) -> [u8; 3] {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let n = t ^ u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]) ^ std::process::id();
    [(n >> 16) as u8, (n >> 8) as u8, n as u8]
}

/// Send `message` until a reply of kind `want` for `xid` and this client arrives.
fn ask(sock: &UdpSocket, to: SocketAddr, message: &[u8], xid: [u8; 3], mac: [u8; 6], want: u8, tries: u32) -> Result<Reply, String> {
    let mut buf = [0u8; 1500];
    for _ in 0..tries {
        sock.send_to(message, to).map_err(|e| format!("send: {}", e))?;
        // A reply that is not for us is skipped without sending again.
        while let Ok((n, _)) = sock.recv_from(&mut buf) {
            if let Some(r) = parse(&buf[..n]) {
                if r.kind == want && r.xid == xid && (r.client_id.is_empty() || r.client_id == duid(mac)) {
                    return Ok(r);
                }
            }
        }
    }
    Err("no answer".into())
}

/// The whole exchange against `server` (the multicast group on a real link; a test uses
/// its own address). `timeout` is how long each try waits.
pub fn exchange(sock: &UdpSocket, server: SocketAddr, mac: [u8; 6], stateless: bool, timeout: Duration) -> Result<Lease6, String> {
    sock.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let xid = transaction_id(mac);
    if stateless {
        let r = ask(sock, server, &information_request(mac, xid), xid, mac, REPLY, 3).map_err(|e| format!("DHCPv6 information request: {}", e))?;
        return Ok(Lease6 { address: None, valid_secs: 0, dns: r.dns, domains: r.domains });
    }
    let adv = ask(sock, server, &solicit(mac, xid), xid, mac, ADVERTISE, 3).map_err(|e| format!("DHCPv6 solicit: {}", e))?;
    let Some((offered, _, _)) = adv.address else {
        return Err(format!("the server offers no address (status {})", adv.status));
    };
    let xid = transaction_id([mac[5], mac[4], mac[3], mac[2], mac[1], mac[0]]);
    let r = ask(sock, server, &request(mac, xid, &adv.server_id, offered), xid, mac, REPLY, 3).map_err(|e| format!("DHCPv6 request: {}", e))?;
    let Some((address, _, valid)) = r.address.filter(|_| r.status == 0) else {
        return Err(format!("the server refused the address (status {})", r.status));
    };
    Ok(Lease6 { address: Some(address), valid_secs: valid, dns: if r.dns.is_empty() { adv.dns } else { r.dns }, domains: r.domains })
}

/// A client socket on `iface` (index `scope`), port 546.
pub fn client_socket(iface: &str) -> Result<UdpSocket, String> {
    let sock = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).map_err(|e| format!("dhcpv6 socket: {}", e))?;
    sock.set_reuse_address(true).map_err(|e| e.to_string())?;
    sock.bind_device(Some(iface.as_bytes())).map_err(|e| format!("SO_BINDTODEVICE({}): {}", iface, e))?;
    sock.set_multicast_hops_v6(1).map_err(|e| e.to_string())?;
    sock.bind(&SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 546, 0, 0)).into()).map_err(|e| format!("bind [::]:546: {}", e))?;
    Ok(sock.into())
}

/// The servers' multicast address on the link with this index.
pub fn servers_on(scope: u32) -> SocketAddr {
    SocketAddr::V6(SocketAddrV6::new(SERVERS, 547, 0, scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];

    #[test]
    fn a_solicit_names_the_client_and_asks_for_an_address_and_dns() {
        let m = solicit(MAC, [1, 2, 3]);
        assert_eq!(&m[..4], [SOLICIT, 1, 2, 3]);
        let o = options(&m[4..]);
        let codes: Vec<u16> = o.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes, [OPT_CLIENT_ID, OPT_ELAPSED, OPT_ORO, OPT_IA_NA]);
        assert_eq!(o[0].1, [0, 3, 0, 1, 0x52, 0x54, 0, 0x12, 0x34, 0x56]);
        assert_eq!(o[2].1, [0, 23, 0, 24]);
    }

    #[test]
    fn an_information_request_has_no_address_part() {
        let m = information_request(MAC, [9, 9, 9]);
        assert_eq!(m[0], INFORMATION_REQUEST);
        assert!(options(&m[4..]).iter().all(|(c, _)| *c != OPT_IA_NA));
    }

    fn reply_with(kind: u8, xid: [u8; 3], address: Option<Ipv6Addr>, dns: &[Ipv6Addr]) -> Vec<u8> {
        let mut o = vec![option(OPT_SERVER_ID, &[0, 3, 0, 1, 1, 1, 1, 1, 1, 1]), option(OPT_CLIENT_ID, &duid(MAC))];
        if let Some(a) = address {
            let mut addr = a.octets().to_vec();
            addr.extend(3600u32.to_be_bytes());
            addr.extend(7200u32.to_be_bytes());
            let mut ia = iaid(MAC).to_vec();
            ia.extend([0; 8]);
            ia.extend(option(OPT_IA_ADDR, &addr));
            o.push(option(OPT_IA_NA, &ia));
        }
        if !dns.is_empty() {
            o.push(option(OPT_DNS, &dns.iter().flat_map(|d| d.octets()).collect::<Vec<u8>>()));
            o.push(option(OPT_DOMAINS, b"\x07example\x03net\x00"));
        }
        message(kind, xid, &o)
    }

    #[test]
    fn a_reply_gives_address_servers_and_domains() {
        let dns: Ipv6Addr = "2001:db8::53".parse().unwrap();
        let a: Ipv6Addr = "2001:db8::1234".parse().unwrap();
        let r = parse(&reply_with(REPLY, [1, 2, 3], Some(a), &[dns])).unwrap();
        assert_eq!(r.address, Some((a, 3600, 7200)));
        assert_eq!(r.dns, [dns]);
        assert_eq!(r.domains, ["example.net"]);
        assert_eq!(r.server_id.len(), 10);
    }

    #[test]
    fn a_refusal_inside_the_association_is_seen() {
        let mut ia = iaid(MAC).to_vec();
        ia.extend([0; 8]);
        ia.extend(option(OPT_STATUS, &[0, 2, b'n', b'o']));
        let m = message(ADVERTISE, [0; 3], &[option(OPT_IA_NA, &ia)]);
        let r = parse(&m).unwrap();
        assert_eq!((r.address, r.status), (None, 2));
    }

    #[test]
    fn damaged_messages_do_not_panic() {
        let good = reply_with(REPLY, [1, 2, 3], Some("2001:db8::1".parse().unwrap()), &["2001:db8::53".parse().unwrap()]);
        for cut in 0..good.len() {
            let _ = parse(&good[..cut]);
        }
        let mut seed = 0x1234_5678u32;
        for _ in 0..2000 {
            let len = (seed % 90) as usize;
            let junk: Vec<u8> = (0..len).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 }).collect();
            let _ = parse(&junk);
            let _ = domains(&junk);
        }
        assert!(parse(&[1, 2]).is_none());
    }

    /// A server on the loopback answers Solicit with Advertise and Request with Reply.
    #[test]
    fn the_exchange_runs_against_a_server() {
        let server = UdpSocket::bind("[::1]:0").unwrap();
        let at = server.local_addr().unwrap();
        server.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let a: Ipv6Addr = "2001:db8::77".parse().unwrap();
        let dns: Ipv6Addr = "2001:db8::53".parse().unwrap();
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 1500];
            let mut seen = Vec::new();
            for _ in 0..2 {
                let Ok((n, from)) = server.recv_from(&mut buf) else { break };
                let m = &buf[..n];
                seen.push(m[0]);
                let kind = if m[0] == SOLICIT { ADVERTISE } else { REPLY };
                let _ = server.send_to(&reply_with(kind, [m[1], m[2], m[3]], Some(a), &[dns]), from);
            }
            seen
        });
        let client = UdpSocket::bind("[::1]:0").unwrap();
        let lease = exchange(&client, at, MAC, false, Duration::from_secs(2)).unwrap();
        assert_eq!(lease, Lease6 { address: Some(a), valid_secs: 7200, dns: vec![dns], domains: vec!["example.net".into()] });
        assert_eq!(thread.join().unwrap(), [SOLICIT, REQUEST]);
    }

    #[test]
    fn the_stateless_exchange_wants_only_the_settings() {
        let server = UdpSocket::bind("[::1]:0").unwrap();
        let at = server.local_addr().unwrap();
        server.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let dns: Ipv6Addr = "2001:db8::53".parse().unwrap();
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 1500];
            let (n, from) = server.recv_from(&mut buf).unwrap();
            let _ = server.send_to(&reply_with(REPLY, [buf[1], buf[2], buf[3]], None, &[dns]), from);
            buf[0] == INFORMATION_REQUEST && n > 4
        });
        let client = UdpSocket::bind("[::1]:0").unwrap();
        let lease = exchange(&client, at, MAC, true, Duration::from_secs(2)).unwrap();
        assert_eq!((lease.address, lease.dns), (None, vec![dns]));
        assert!(thread.join().unwrap());
    }

    #[test]
    fn silence_ends_with_an_error() {
        let silent = UdpSocket::bind("[::1]:0").unwrap();
        let client = UdpSocket::bind("[::1]:0").unwrap();
        let e = exchange(&client, silent.local_addr().unwrap(), MAC, true, Duration::from_millis(50)).unwrap_err();
        assert!(e.contains("no answer"), "{}", e);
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
        for b in super::mangle::inputs(&[&[2, 1, 2, 3, 0, 1, 0, 2, 0, 1, 0, 3, 0, 12, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 23, 0, 0]]) {
            let _ = parse(&b);
        }
    }
}
