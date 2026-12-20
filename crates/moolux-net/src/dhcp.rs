use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use socket2::{Domain, Protocol, Socket, Type};

const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];
const DHCP_DISCOVER: u8 = 1;
const DHCP_OFFER: u8 = 2;
const DHCP_REQUEST: u8 = 3;
const DHCP_ACK: u8 = 5;
const DHCP_NAK: u8 = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct DhcpLease {
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub router: Option<Ipv4Addr>,
    pub dns_servers: Vec<Ipv4Addr>,
    pub lease_secs: Option<u32>,
    /// Who gave it: renewals go to this server first.
    pub server: Option<Ipv4Addr>,
    /// Options 58 and 59, when the server names them.
    pub t1: Option<u32>,
    pub t2: Option<u32>,
}

pub struct ParsedPacket {
    msg_type: u8,
    yiaddr: Ipv4Addr,
    server_id: Option<Ipv4Addr>,
    subnet_mask: Option<Ipv4Addr>,
    router: Option<Ipv4Addr>,
    dns_servers: Vec<Ipv4Addr>,
    lease_secs: Option<u32>,
    t1: Option<u32>,
    t2: Option<u32>,
}

fn make_xid(mac: [u8; 6]) -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0x1234_5678);
    let mac_tail = u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]);
    nanos ^ mac_tail ^ 0xA55A_3C3C
}

fn build_packet(
    xid: u32,
    mac: [u8; 6],
    msg_type: u8,
    requested_ip: Option<Ipv4Addr>,
    server_id: Option<Ipv4Addr>,
    current: Option<Ipv4Addr>,
) -> Vec<u8> {
    let mut pkt = vec![0u8; 240];
    pkt[0] = 1; // BOOTREQUEST
    pkt[1] = 1; // Ethernet (10Mb)
    pkt[2] = 6; // Hardware addr len
    pkt[3] = 0; // Hops
    pkt[4..8].copy_from_slice(&xid.to_be_bytes());
    // Broadcast flag (0x8000) so server replies to 255.255.255.255:68 before interface has IP;
    // a client that has an address (ciaddr, renewing) is answered directly.
    match current {
        Some(ip) => pkt[12..16].copy_from_slice(&ip.octets()),
        None => pkt[10..12].copy_from_slice(&0x8000u16.to_be_bytes()),
    }
    pkt[28..34].copy_from_slice(&mac);
    pkt[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);

    // Option 53: DHCP Message Type
    pkt.extend_from_slice(&[53, 1, msg_type]);

    // Option 61: Client Identifier
    pkt.extend_from_slice(&[61, 7, 1]);
    pkt.extend_from_slice(&mac);

    if let Some(ip) = requested_ip {
        pkt.extend_from_slice(&[50, 4]);
        pkt.extend_from_slice(&ip.octets());
    }
    if let Some(sid) = server_id {
        pkt.extend_from_slice(&[54, 4]);
        pkt.extend_from_slice(&sid.octets());
    }

    // Option 12: Hostname ("moolux")
    let host = b"moolux";
    pkt.push(12);
    pkt.push(host.len() as u8);
    pkt.extend_from_slice(host);

    // Option 55: Parameter Request List (Subnet Mask, Router, DNS, Domain, Lease Time)
    pkt.extend_from_slice(&[55, 5, 1, 3, 6, 15, 51]);

    // Option 255: End
    pkt.push(255);
    if pkt.len() < 300 {
        pkt.resize(300, 0);
    }
    pkt
}

pub fn parse_reply(buf: &[u8], expected_xid: u32, mac: [u8; 6]) -> Option<ParsedPacket> {
    if buf.len() < 240 || buf[0] != 2 {
        return None;
    }
    let xid = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if xid != expected_xid || buf[28..34] != mac {
        return None;
    }
    if buf[236..240] != DHCP_MAGIC_COOKIE {
        return None;
    }

    let yiaddr = Ipv4Addr::new(buf[16], buf[17], buf[18], buf[19]);
    let mut msg_type = 0u8;
    let mut server_id = None;
    let mut subnet_mask = None;
    let mut router = None;
    let mut dns_servers = Vec::new();
    let mut lease_secs = None;
    let (mut t1, mut t2) = (None, None);

    let mut i = 240;
    while i < buf.len() {
        let code = buf[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        if i + 1 >= buf.len() {
            break;
        }
        let len = buf[i + 1] as usize;
        if i + 2 + len > buf.len() {
            break;
        }
        let val = &buf[i + 2..i + 2 + len];
        match code {
            53 if len == 1 => msg_type = val[0],
            54 if len == 4 => server_id = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3])),
            1 if len == 4 => subnet_mask = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3])),
            3 if len >= 4 => router = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3])),
            6 if len >= 4 => {
                for chunk in val.chunks_exact(4) {
                    dns_servers.push(Ipv4Addr::new(chunk[0], chunk[1], chunk[2], chunk[3]));
                }
            }
            51 if len == 4 => {
                lease_secs = Some(u32::from_be_bytes([val[0], val[1], val[2], val[3]]));
            }
            58 if len == 4 => t1 = Some(u32::from_be_bytes([val[0], val[1], val[2], val[3]])),
            59 if len == 4 => t2 = Some(u32::from_be_bytes([val[0], val[1], val[2], val[3]])),
            _ => {}
        }
        i += 2 + len;
    }

    if msg_type == 0 {
        return None;
    }

    Some(ParsedPacket {
        msg_type,
        yiaddr,
        server_id,
        subnet_mask,
        router,
        dns_servers,
        lease_secs,
        t1,
        t2,
    })
}

fn mask_to_prefix(mask: Ipv4Addr) -> u8 {
    u32::from(mask).leading_ones() as u8
}

pub fn discover_and_request(iface: &str, mac: [u8; 6]) -> Result<DhcpLease, String> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| format!("dhcp socket: {}", e))?;
    sock.set_reuse_address(true)
        .map_err(|e| format!("SO_REUSEADDR: {}", e))?;
    sock.set_broadcast(true)
        .map_err(|e| format!("SO_BROADCAST: {}", e))?;
    sock.bind_device(Some(iface.as_bytes()))
        .map_err(|e| format!("SO_BINDTODEVICE({}): {}", iface, e))?;
    sock.set_read_timeout(Some(Duration::from_millis(1500)))
        .map_err(|e| format!("set_read_timeout: {}", e))?;
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 68).into())
        .map_err(|e| format!("bind 0.0.0.0:68: {}", e))?;

    let udp: UdpSocket = sock.into();
    let bcast = SocketAddrV4::new(Ipv4Addr::BROADCAST, 67);
    let xid = make_xid(mac);

    let discover = build_packet(xid, mac, DHCP_DISCOVER, None, None, None);
    let mut offer = None;
    let mut buf = [0u8; 1500];

    for _attempt in 0..3 {
        udp.send_to(&discover, bcast)
            .map_err(|e| format!("send DHCPDISCOVER: {}", e))?;
        while let Ok((n, _)) = udp.recv_from(&mut buf) {
            if let Some(pkt) = parse_reply(&buf[..n], xid, mac) {
                if pkt.msg_type == DHCP_OFFER {
                    offer = Some(pkt);
                    break;
                }
            }
        }
        if offer.is_some() {
            break;
        }
    }

    let offer = offer.ok_or_else(|| format!("no DHCPOFFER received on {}", iface))?;

    let request = build_packet(
        xid,
        mac,
        DHCP_REQUEST,
        Some(offer.yiaddr),
        offer.server_id,
        None,
    );
    let mut ack = None;
    for _attempt in 0..3 {
        udp.send_to(&request, bcast)
            .map_err(|e| format!("send DHCPREQUEST: {}", e))?;
        while let Ok((n, _)) = udp.recv_from(&mut buf) {
            if let Some(pkt) = parse_reply(&buf[..n], xid, mac) {
                if pkt.msg_type == DHCP_ACK {
                    ack = Some(pkt);
                    break;
                }
            }
        }
        if ack.is_some() {
            break;
        }
    }

    let ack = ack.ok_or_else(|| format!("no DHCPACK received on {}", iface))?;
    let prefix_len = ack
        .subnet_mask
        .or(offer.subnet_mask)
        .map(mask_to_prefix)
        .unwrap_or(24);

    Ok(DhcpLease {
        ip: ack.yiaddr,
        prefix_len,
        router: ack.router.or(offer.router),
        dns_servers: if !ack.dns_servers.is_empty() {
            ack.dns_servers
        } else {
            offer.dns_servers
        },
        lease_secs: ack.lease_secs.or(offer.lease_secs),
        server: ack.server_id.or(offer.server_id),
        t1: ack.t1.or(offer.t1),
        t2: ack.t2.or(offer.t2),
    })
}

/// The answer to a renewal or rebind.
#[derive(Debug, PartialEq)]
pub enum Renewal {
    Ack(DhcpLease),
    /// The server no longer allows the address: start again from the beginning.
    Nak,
    NoAnswer,
}

/// When a lease is renewed (T1), rebound (T2) and over, counted from its start.
#[derive(Debug, PartialEq)]
pub struct Timers {
    pub t1: Duration,
    pub t2: Duration,
    pub expire: Duration,
}

/// `None` for a lease that never ends (0xffffffff) or that has no length.
pub fn timers(lease: &DhcpLease) -> Option<Timers> {
    let total = lease.lease_secs.filter(|&s| s != u32::MAX && s > 0)?;
    let t1 = lease.t1.filter(|&t| t > 0 && t < total).unwrap_or(total / 2);
    let t2 = lease.t2.filter(|&t| t > t1 && t < total).unwrap_or(((u64::from(total) * 7) / 8) as u32);
    // A value of the server's that does not fit (T1 not under the end, T2 not after T1) is
    // replaced by the usual one; if that leaves T1 after T2, both are.
    let (t1, t2) = if t2 > t1 { (t1, t2) } else { (total / 2, ((u64::from(total) * 7) / 8) as u32) };
    Some(Timers { t1: Duration::from_secs(t1.into()), t2: Duration::from_secs(t2.into()), expire: Duration::from_secs(total.into()) })
}

/// How long to wait after an unanswered try: half of what is left until `until`, but not
/// under ten seconds, and never past `until` itself (RFC 2131 4.4.5).
pub fn retry_wait(elapsed: Duration, until: Duration) -> Duration {
    let left = until.saturating_sub(elapsed);
    (left / 2).max(Duration::from_secs(10)).min(left)
}

/// The new lease from an ACK; what the answer leaves out stays as it was.
fn renewed(ack: &ParsedPacket, was: &DhcpLease) -> DhcpLease {
    DhcpLease {
        ip: ack.yiaddr,
        prefix_len: ack.subnet_mask.map_or(was.prefix_len, mask_to_prefix),
        router: ack.router.or(was.router),
        dns_servers: if ack.dns_servers.is_empty() { was.dns_servers.clone() } else { ack.dns_servers.clone() },
        lease_secs: ack.lease_secs.or(was.lease_secs),
        server: ack.server_id.or(was.server),
        t1: ack.t1,
        t2: ack.t2,
    }
}

/// Ask to keep the address: to the server that gave it (renewing, `unicast`) or to anyone
/// (rebinding). One try; the caller decides when to try again.
pub fn renew(iface: &str, mac: [u8; 6], lease: &DhcpLease, unicast: bool) -> Renewal {
    let Ok(sock) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else { return Renewal::NoAnswer };
    let ready = sock.set_reuse_address(true).is_ok()
        && sock.set_broadcast(true).is_ok()
        && sock.bind_device(Some(iface.as_bytes())).is_ok()
        && sock.set_read_timeout(Some(Duration::from_millis(2000))).is_ok()
        && sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 68).into()).is_ok();
    if !ready {
        return Renewal::NoAnswer;
    }
    let udp: UdpSocket = sock.into();
    let xid = make_xid(mac);
    let to = match (unicast, lease.server) {
        (true, Some(server)) => SocketAddrV4::new(server, 67),
        _ => SocketAddrV4::new(Ipv4Addr::BROADCAST, 67),
    };
    let request = build_packet(xid, mac, DHCP_REQUEST, None, None, Some(lease.ip));
    if udp.send_to(&request, to).is_err() {
        return Renewal::NoAnswer;
    }
    let mut buf = [0u8; 1500];
    while let Ok((n, _)) = udp.recv_from(&mut buf) {
        if let Some(r) = parse_reply(&buf[..n], xid, mac) {
            match r.msg_type {
                DHCP_ACK if r.yiaddr == lease.ip => return Renewal::Ack(renewed(&r, lease)),
                DHCP_ACK => return Renewal::Nak,
                DHCP_NAK => return Renewal::Nak,
                _ => {}
            }
        }
    }
    Renewal::NoAnswer
}

impl DhcpLease {
    /// What the keeper process is given (and the reverse): one `key value` per line.
    pub fn to_text(&self) -> String {
        let opt = |k: &str, v: Option<String>| v.map(|v| format!("{} {}\n", k, v)).unwrap_or_default();
        format!("ip {}\nprefix {}\n", self.ip, self.prefix_len)
            + &opt("router", self.router.map(|a| a.to_string()))
            + &opt("dns", (!self.dns_servers.is_empty()).then(|| self.dns_servers.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(",")))
            + &opt("secs", self.lease_secs.map(|v| v.to_string()))
            + &opt("server", self.server.map(|a| a.to_string()))
            + &opt("t1", self.t1.map(|v| v.to_string()))
            + &opt("t2", self.t2.map(|v| v.to_string()))
    }

    pub fn from_text(text: &str) -> Option<DhcpLease> {
        let mut l = DhcpLease { ip: Ipv4Addr::UNSPECIFIED, prefix_len: 0, router: None, dns_servers: Vec::new(), lease_secs: None, server: None, t1: None, t2: None };
        for line in text.lines() {
            let (k, v) = line.split_once(' ')?;
            match k {
                "ip" => l.ip = v.parse().ok()?,
                "prefix" => l.prefix_len = v.parse().ok()?,
                "router" => l.router = v.parse().ok(),
                "dns" => l.dns_servers = v.split(',').filter_map(|d| d.parse().ok()).collect(),
                "secs" => l.lease_secs = v.parse().ok(),
                "server" => l.server = v.parse().ok(),
                "t1" => l.t1 = v.parse().ok(),
                "t2" => l.t2 = v.parse().ok(),
                _ => {}
            }
        }
        (!l.ip.is_unspecified() && (1..=32).contains(&l.prefix_len)).then_some(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(secs: Option<u32>, t1: Option<u32>, t2: Option<u32>) -> DhcpLease {
        DhcpLease { ip: Ipv4Addr::new(192, 168, 1, 50), prefix_len: 24, router: Some(Ipv4Addr::new(192, 168, 1, 1)), dns_servers: vec![Ipv4Addr::new(192, 168, 1, 1)], lease_secs: secs, server: Some(Ipv4Addr::new(192, 168, 1, 1)), t1, t2 }
    }

    #[test]
    fn timers_default_to_half_and_seven_eighths() {
        let t = timers(&lease(Some(800), None, None)).unwrap();
        assert_eq!((t.t1.as_secs(), t.t2.as_secs(), t.expire.as_secs()), (400, 700, 800));
    }

    #[test]
    fn the_servers_timers_are_used_when_they_make_sense() {
        let t = timers(&lease(Some(1000), Some(100), Some(900))).unwrap();
        assert_eq!((t.t1.as_secs(), t.t2.as_secs()), (100, 900));
        // T2 before T1, or past the end: T2 is replaced.
        let t = timers(&lease(Some(1000), Some(600), Some(300))).unwrap();
        assert_eq!((t.t1.as_secs(), t.t2.as_secs()), (600, 875));
        let t = timers(&lease(Some(1000), Some(900), None)).unwrap();
        assert_eq!((t.t1.as_secs(), t.t2.as_secs()), (500, 875), "T1 after the usual T2: both are replaced");
        let t = timers(&lease(Some(1000), None, Some(2000))).unwrap();
        assert_eq!((t.t1.as_secs(), t.t2.as_secs()), (500, 875));
    }

    #[test]
    fn a_lease_without_end_is_not_renewed() {
        assert!(timers(&lease(Some(u32::MAX), None, None)).is_none());
        assert!(timers(&lease(None, None, None)).is_none());
        assert!(timers(&lease(Some(0), None, None)).is_none());
    }

    #[test]
    fn retries_halve_the_time_left_but_not_past_the_deadline() {
        let s = Duration::from_secs;
        assert_eq!(retry_wait(s(100), s(500)), s(200));
        assert_eq!(retry_wait(s(490), s(500)), s(10));
        assert_eq!(retry_wait(s(497), s(500)), s(3), "never past the deadline");
        assert_eq!(retry_wait(s(600), s(500)), s(0));
    }

    #[test]
    fn a_lease_survives_its_text_form() {
        let l = lease(Some(600), Some(300), None);
        assert_eq!(DhcpLease::from_text(&l.to_text()), Some(l));
        assert_eq!(DhcpLease::from_text("garbage"), None);
        assert_eq!(DhcpLease::from_text("ip 0.0.0.0\nprefix 24\n"), None);
    }

    #[test]
    fn a_renewal_request_carries_the_address_and_asks_for_no_other() {
        let mac = [2, 0, 0, 0, 0, 7];
        let p = build_packet(1, mac, DHCP_REQUEST, None, None, Some(Ipv4Addr::new(192, 168, 1, 50)));
        assert_eq!(&p[12..16], [192, 168, 1, 50]);
        assert_eq!(&p[10..12], [0, 0], "no broadcast flag: the server answers the address");
        assert!(!p[240..].windows(2).any(|w| w == [50, 4]), "no requested-address option when renewing");
        let q = build_packet(1, mac, DHCP_DISCOVER, None, None, None);
        assert_eq!(&q[10..12], [0x80, 0]);
    }

    fn reply(kind: u8, yiaddr: [u8; 4], mac: [u8; 6], xid: u32, extra: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; 240];
        p[0] = 2;
        p[4..8].copy_from_slice(&xid.to_be_bytes());
        p[16..20].copy_from_slice(&yiaddr);
        p[28..34].copy_from_slice(&mac);
        p[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);
        p.extend([53, 1, kind]);
        p.extend(extra);
        p.push(255);
        p
    }

    #[test]
    fn an_ack_updates_the_lease_and_leaves_out_nothing_that_was_there() {
        let mac = [2, 0, 0, 0, 0, 7];
        let ack = parse_reply(&reply(DHCP_ACK, [192, 168, 1, 50], mac, 9, &[51, 4, 0, 0, 3, 0x84, 58, 4, 0, 0, 1, 0x2c]), 9, mac).unwrap();
        let now = renewed(&ack, &lease(Some(100), None, None));
        assert_eq!((now.lease_secs, now.t1, now.prefix_len, now.router), (Some(900), Some(300), 24, Some(Ipv4Addr::new(192, 168, 1, 1))));
        assert_eq!(now.dns_servers, [Ipv4Addr::new(192, 168, 1, 1)]);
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
        let mut seed = vec![0u8; 240];
        seed[0] = 2;
        seed[4..8].copy_from_slice(&7u32.to_be_bytes());
        seed[236..240].copy_from_slice(&[99, 130, 83, 99]);
        seed.extend([53, 1, 2, 54, 4, 10, 0, 0, 1, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 0, 1, 6, 4, 1, 1, 1, 1, 51, 4, 0, 0, 14, 16, 255]);
        for b in super::mangle::inputs(&[&seed]) {
            let _ = parse_reply(&b, 7, [0; 6]);
        }
    }
}
