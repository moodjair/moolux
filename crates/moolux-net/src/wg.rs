//! Pure-Rust WireGuard Netlink manager (`netctl wg up|down|status`) reading `/etc/wireguard/*.conf`.

use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use rtnetlink::{Handle, LinkWireguard};

use crate::nl;

const WG_DIR: &str = "/etc/wireguard";
const GENL_ID_CTRL: u16 = 0x10;
const CTRL_CMD_GETFAMILY: u8 = 3;
const CTRL_ATTR_FAMILY_ID: u16 = 1;
const CTRL_ATTR_FAMILY_NAME: u16 = 2;

const WG_CMD_GET_DEVICE: u8 = 0;
const WG_CMD_SET_DEVICE: u8 = 1;
const WGDEVICE_A_IFNAME: u16 = 2;
const WGDEVICE_A_PRIVATE_KEY: u16 = 3;
const WGDEVICE_A_FLAGS: u16 = 5;
const WGDEVICE_A_LISTEN_PORT: u16 = 6;
const WGDEVICE_A_PEERS: u16 = 8;
const WGDEVICE_F_REPLACE_PEERS: u32 = 1;

const WGPEER_A_PUBLIC_KEY: u16 = 1;
const WGPEER_A_PRESHARED_KEY: u16 = 2;
const WGPEER_A_FLAGS: u16 = 3;
const WGPEER_A_ENDPOINT: u16 = 4;
const WGPEER_A_PERSISTENT_KEEPALIVE_INTERVAL: u16 = 5;
const WGPEER_A_RX_BYTES: u16 = 7;
const WGPEER_A_TX_BYTES: u16 = 8;
const WGPEER_A_ALLOWEDIPS: u16 = 9;
const WGPEER_F_REPLACE_ALLOWEDIPS: u32 = 2;

const WGALLOWEDIP_A_FAMILY: u16 = 1;
const WGALLOWEDIP_A_IPADDR: u16 = 2;
const WGALLOWEDIP_A_CIDR_MASK: u16 = 3;
const NLA_F_NESTED: u16 = 1 << 15;

#[derive(Debug, Clone, PartialEq)]
pub struct PeerConfig {
    pub public_key: [u8; 32],
    pub preshared_key: Option<[u8; 32]>,
    pub endpoint: Option<String>,
    pub allowed_ips: Vec<(IpAddr, u8)>,
    pub persistent_keepalive: Option<u16>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WgConfig {
    pub private_key: [u8; 32],
    pub addresses: Vec<(IpAddr, u8)>,
    pub listen_port: Option<u16>,
    pub dns: Vec<Ipv4Addr>,
    pub peers: Vec<PeerConfig>,
}

pub fn decode_key(b64: &str) -> Result<[u8; 32], String> {
    let mut vals = Vec::with_capacity(33);
    let mut acc = 0u32;
    let mut bits = 0u8;
    for b in b64.trim().bytes() {
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("invalid base64 WireGuard key".into()),
        };
        acc = (acc << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            vals.push(((acc >> bits) & 0xff) as u8);
        }
    }
    vals.try_into().map_err(|_| "WireGuard key must decode to 32 bytes".to_string())
}

pub fn encode_key(key: &[u8; 32]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(44);
    for chunk in key.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 3) << 4) | (b1 >> 4)] as char);
        out.push(if chunk.len() > 1 { TABLE[((b1 & 0xf) << 2) | (b2 >> 6)] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[b2 & 0x3f] as char } else { '=' });
    }
    out
}

pub fn parse_config(text: &str) -> Result<WgConfig, String> {
    enum Section { None, Interface, Peer(PeerConfig) }
    let mut sec = Section::None;
    let mut priv_key = None;
    let mut addresses = Vec::new();
    let mut listen_port = None;
    let mut dns = Vec::new();
    let mut peers = Vec::new();

    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("[Interface]") {
            if let Section::Peer(p) = std::mem::replace(&mut sec, Section::Interface) {
                peers.push(p);
            }
            continue;
        }
        if line.eq_ignore_ascii_case("[Peer]") {
            if let Section::Peer(p) = std::mem::replace(&mut sec, Section::Peer(PeerConfig {
                public_key: [0; 32],
                preshared_key: None,
                endpoint: None,
                allowed_ips: Vec::new(),
                persistent_keepalive: None,
            })) {
                peers.push(p);
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match &mut sec {
            Section::Interface => match k.as_str() {
                "privatekey" => priv_key = Some(decode_key(v)?),
                "address" => {
                    for part in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        addresses.push(nl::parse_cidr(part)?);
                    }
                }
                "listenport" => listen_port = Some(v.parse().map_err(|_| format!("invalid ListenPort '{}'", v))?),
                "dns" => {
                    for part in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if let Ok(ip) = part.parse::<Ipv4Addr>() {
                            dns.push(ip);
                        }
                    }
                }
                _ => {}
            },
            Section::Peer(peer) => match k.as_str() {
                "publickey" => peer.public_key = decode_key(v)?,
                "presharedkey" => peer.preshared_key = Some(decode_key(v)?),
                "endpoint" => peer.endpoint = Some(v.to_string()),
                "allowedips" => {
                    for part in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        peer.allowed_ips.push(nl::parse_cidr(part)?);
                    }
                }
                "persistentkeepalive" => {
                    peer.persistent_keepalive = Some(v.parse().map_err(|_| format!("invalid PersistentKeepalive '{}'", v))?);
                }
                _ => {}
            },
            Section::None => {}
        }
    }
    if let Section::Peer(p) = sec {
        peers.push(p);
    }
    Ok(WgConfig {
        private_key: priv_key.ok_or("missing PrivateKey in [Interface]")?,
        addresses,
        listen_port,
        dns,
        peers,
    })
}

fn resolve_profile(spec: &str) -> Result<(String, PathBuf), String> {
    let p = Path::new(spec);
    if p.exists() {
        let iface = p.file_stem().and_then(|s| s.to_str()).unwrap_or("wg0").to_string();
        return Ok((iface, p.to_path_buf()));
    }
    let name = spec.strip_suffix(".conf").unwrap_or(spec);
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(format!("invalid WireGuard profile name '{}'", spec));
    }
    let path = Path::new(WG_DIR).join(format!("{}.conf", name));
    if !path.is_file() {
        return Err(format!("{} not found", path.display()));
    }
    Ok((name.to_string(), path))
}

fn push_nla(buf: &mut Vec<u8>, kind: u16, payload: &[u8]) {
    let len = (4 + payload.len()) as u16;
    buf.extend_from_slice(&len.to_ne_bytes());
    buf.extend_from_slice(&kind.to_ne_bytes());
    buf.extend_from_slice(payload);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn nest<F: FnOnce(&mut Vec<u8>)>(buf: &mut Vec<u8>, kind: u16, build: F) {
    let start = buf.len();
    buf.extend_from_slice(&[0u8; 4]);
    build(buf);
    let len = (buf.len() - start) as u16;
    buf[start..start + 2].copy_from_slice(&len.to_ne_bytes());
    buf[start + 2..start + 4].copy_from_slice(&(kind | NLA_F_NESTED).to_ne_bytes());
}

fn genl_socket() -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::FromRawFd;
    // SAFETY: creates a NETLINK_GENERIC datagram socket.
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_GENERIC) };
    if fd < 0 {
        return Err(format!("genl socket: {}", io::Error::last_os_error()));
    }
    // SAFETY: valid owned fd just returned by socket().
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

fn genl_exchange(fd: &std::os::fd::OwnedFd, nl_type: u16, flags: u16, cmd: u8, attrs: &[u8]) -> Result<Vec<u8>, String> {
    let mut msg = vec![0u8; 20]; // nlmsghdr (16) + genlmsghdr (4)
    msg.extend_from_slice(attrs);
    let len = msg.len() as u32;
    msg[0..4].copy_from_slice(&len.to_ne_bytes());
    msg[4..6].copy_from_slice(&nl_type.to_ne_bytes());
    msg[6..8].copy_from_slice(&flags.to_ne_bytes());
    msg[8..12].copy_from_slice(&1u32.to_ne_bytes()); // seq
    msg[16] = cmd;
    msg[17] = 1; // version

    // SAFETY: valid fd and contiguous message buffer.
    let sent = unsafe { libc::send(fd.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) };
    if sent < 0 {
        return Err(format!("genl send: {}", io::Error::last_os_error()));
    }
    let mut out = Vec::new();
    let mut buf = vec![0u8; 16384];
    loop {
        // SAFETY: valid fd and buffer.
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n <= 0 {
            return Err(format!("genl recv: {}", io::Error::last_os_error()));
        }
        let mut off = 0usize;
        let n = n as usize;
        let mut done = false;
        while off + 16 <= n {
            let mlen = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
            let mtype = u16::from_ne_bytes(buf[off + 4..off + 6].try_into().unwrap());
            let mflags = u16::from_ne_bytes(buf[off + 6..off + 8].try_into().unwrap());
            if mlen < 16 || off + mlen > n {
                break;
            }
            if mtype == libc::NLMSG_ERROR as u16 && off + 20 <= n {
                let err = i32::from_ne_bytes(buf[off + 16..off + 20].try_into().unwrap());
                if err != 0 {
                    return Err(format!("netlink error: {}", io::Error::from_raw_os_error(-err)));
                }
                return Ok(out);
            }
            if mtype == libc::NLMSG_DONE as u16 {
                done = true;
                break;
            }
            out.extend_from_slice(&buf[off..off + mlen]);
            if (mflags & libc::NLM_F_MULTI as u16) == 0 {
                done = true;
            }
            off += (mlen + 3) & !3;
        }
        if done {
            break;
        }
    }
    Ok(out)
}

fn parse_nlas(mut data: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 4 {
        let len = u16::from_ne_bytes([data[0], data[1]]) as usize;
        let kind = u16::from_ne_bytes([data[2], data[3]]) & 0x7FFF;
        if len < 4 || len > data.len() {
            break;
        }
        out.push((kind, &data[4..len]));
        let step = (len + 3) & !3;
        if step >= data.len() {
            break;
        }
        data = &data[step..];
    }
    out
}

fn wg_family_id(fd: &std::os::fd::OwnedFd) -> Result<u16, String> {
    let mut attrs = Vec::new();
    push_nla(&mut attrs, CTRL_ATTR_FAMILY_NAME, b"wireguard\0");
    let resp = genl_exchange(fd, GENL_ID_CTRL, libc::NLM_F_REQUEST as u16, CTRL_CMD_GETFAMILY, &attrs)?;
    if resp.len() < 20 {
        return Err("wireguard kernel module is not loaded".into());
    }
    for (k, v) in parse_nlas(&resp[20..]) {
        if k == CTRL_ATTR_FAMILY_ID && v.len() >= 2 {
            return Ok(u16::from_ne_bytes([v[0], v[1]]));
        }
    }
    Err("wireguard family id missing (is wireguard module loaded?)".into())
}

fn configure_device(iface: &str, cfg: &WgConfig) -> Result<(), String> {
    let fd = genl_socket()?;
    let fam = wg_family_id(&fd)?;
    let mut attrs = Vec::new();
    let mut name_c = iface.as_bytes().to_vec();
    name_c.push(0);
    push_nla(&mut attrs, WGDEVICE_A_IFNAME, &name_c);
    push_nla(&mut attrs, WGDEVICE_A_PRIVATE_KEY, &cfg.private_key);
    push_nla(&mut attrs, WGDEVICE_A_FLAGS, &WGDEVICE_F_REPLACE_PEERS.to_ne_bytes());
    if let Some(port) = cfg.listen_port {
        push_nla(&mut attrs, WGDEVICE_A_LISTEN_PORT, &port.to_ne_bytes());
    }
    if !cfg.peers.is_empty() {
        nest(&mut attrs, WGDEVICE_A_PEERS, |peers_buf| {
            for (idx, peer) in cfg.peers.iter().enumerate() {
                nest(peers_buf, idx as u16, |pbuf| {
                    push_nla(pbuf, WGPEER_A_PUBLIC_KEY, &peer.public_key);
                    push_nla(pbuf, WGPEER_A_FLAGS, &WGPEER_F_REPLACE_ALLOWEDIPS.to_ne_bytes());
                    if let Some(psk) = &peer.preshared_key {
                        push_nla(pbuf, WGPEER_A_PRESHARED_KEY, psk);
                    }
                    if let Some(ka) = peer.persistent_keepalive {
                        push_nla(pbuf, WGPEER_A_PERSISTENT_KEEPALIVE_INTERVAL, &ka.to_ne_bytes());
                    }
                    if let Some(ep) = &peer.endpoint {
                        if let Ok(mut addrs) = ep.to_socket_addrs() {
                            if let Some(SocketAddr::V4(v4)) = addrs.next() {
                                let sin = libc::sockaddr_in {
                                    sin_family: libc::AF_INET as u16,
                                    sin_port: v4.port().to_be(),
                                    sin_addr: libc::in_addr { s_addr: u32::from_ne_bytes(v4.ip().octets()) },
                                    sin_zero: [0; 8],
                                };
                                // SAFETY: plain POD struct bytes.
                                let raw = unsafe { std::slice::from_raw_parts((&sin as *const libc::sockaddr_in).cast::<u8>(), size_of::<libc::sockaddr_in>()) };
                                push_nla(pbuf, WGPEER_A_ENDPOINT, raw);
                            }
                        }
                    }
                    if !peer.allowed_ips.is_empty() {
                        nest(pbuf, WGPEER_A_ALLOWEDIPS, |aips| {
                            for (j, (ip, mask)) in peer.allowed_ips.iter().enumerate() {
                                nest(aips, j as u16, |abuf| match ip {
                                    IpAddr::V4(v4) => {
                                        push_nla(abuf, WGALLOWEDIP_A_FAMILY, &(libc::AF_INET as u16).to_ne_bytes());
                                        push_nla(abuf, WGALLOWEDIP_A_IPADDR, &v4.octets());
                                        push_nla(abuf, WGALLOWEDIP_A_CIDR_MASK, &[*mask]);
                                    }
                                    IpAddr::V6(v6) => {
                                        push_nla(abuf, WGALLOWEDIP_A_FAMILY, &(libc::AF_INET6 as u16).to_ne_bytes());
                                        push_nla(abuf, WGALLOWEDIP_A_IPADDR, &v6.octets());
                                        push_nla(abuf, WGALLOWEDIP_A_CIDR_MASK, &[*mask]);
                                    }
                                });
                            }
                        });
                    }
                });
            }
        });
    }
    let flags = (libc::NLM_F_REQUEST | libc::NLM_F_ACK) as u16;
    genl_exchange(&fd, fam, flags, WG_CMD_SET_DEVICE, &attrs)?;
    Ok(())
}

fn show_status(iface: &str) -> Result<(), String> {
    let fd = genl_socket()?;
    let fam = wg_family_id(&fd)?;
    let mut attrs = Vec::new();
    let mut name_c = iface.as_bytes().to_vec();
    name_c.push(0);
    push_nla(&mut attrs, WGDEVICE_A_IFNAME, &name_c);
    let flags = (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16;
    let resp = genl_exchange(&fd, fam, flags, WG_CMD_GET_DEVICE, &attrs)?;
    if resp.len() < 20 {
        return Err(format!("interface '{}' has no WireGuard state", iface));
    }
    println!("interface: {}", iface);
    for (k, v) in parse_nlas(&resp[20..]) {
        if k == WGDEVICE_A_LISTEN_PORT && v.len() >= 2 {
            let port = u16::from_ne_bytes([v[0], v[1]]);
            if port > 0 {
                println!("  listening port: {}", port);
            }
        } else if k == WGDEVICE_A_PEERS {
            for (_, pbytes) in parse_nlas(v) {
                let (mut pubk, mut rx, mut tx) = (None, 0u64, 0u64);
                for (pk, pv) in parse_nlas(pbytes) {
                    match pk {
                        WGPEER_A_PUBLIC_KEY if pv.len() == 32 => pubk = Some(encode_key(pv.try_into().unwrap())),
                        WGPEER_A_RX_BYTES if pv.len() >= 8 => rx = u64::from_ne_bytes(pv[..8].try_into().unwrap()),
                        WGPEER_A_TX_BYTES if pv.len() >= 8 => tx = u64::from_ne_bytes(pv[..8].try_into().unwrap()),
                        _ => {}
                    }
                }
                if let Some(k) = pubk {
                    println!("  peer: {}  (rx: {} B, tx: {} B)", k, rx, tx);
                }
            }
        }
    }
    Ok(())
}

pub async fn run(h: &Handle, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    match sub {
        "up" => {
            let spec = args.get(1).ok_or("usage: netctl wg up <name|path.conf>")?;
            let (iface, path) = resolve_profile(spec)?;
            let text = fs::read_to_string(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
            let cfg = parse_config(&text)?;
            if nl::find_link(h, &iface).await.is_err() {
                h.link().add(LinkWireguard::new(&iface).build()).execute().await.map_err(nl::nlerr)?;
            }
            configure_device(&iface, &cfg)?;
            let link = nl::find_link(h, &iface).await?;
            for (ip, prefix) in &cfg.addresses {
                nl::add_addr(h, link.index, *ip, *prefix).await?;
            }
            nl::link_up(h, link.index).await?;
            for peer in &cfg.peers {
                for (ip, prefix) in &peer.allowed_ips {
                    if let IpAddr::V4(v4) = ip {
                        let _ = nl::route_add(h, *v4, *prefix, None, Some(link.index), None).await;
                    }
                }
            }
            if !cfg.dns.is_empty() {
                nl::write_resolv_conf(&cfg.dns);
            }
            println!("wireguard: {} is up", iface);
            Ok(())
        }
        "down" => {
            let spec = args.get(1).ok_or("usage: netctl wg down <name>")?;
            let iface = spec.strip_suffix(".conf").unwrap_or(spec);
            let link = nl::find_link(h, iface).await?;
            h.link().del(link.index).execute().await.map_err(nl::nlerr)?;
            println!("wireguard: {} is down", iface);
            Ok(())
        }
        "status" => {
            if let Some(name) = args.get(1) {
                show_status(name)
            } else {
                let links = nl::get_links(h).await?;
                let mut found = false;
                for l in links {
                    if show_status(&l.name).is_ok() {
                        found = true;
                    }
                }
                if !found {
                    println!("no active WireGuard interfaces");
                }
                Ok(())
            }
        }
        "export-qr" => {
            let spec = args.get(1).ok_or("usage: netctl wg export-qr <name|path.conf>")?;
            let (_, path) = resolve_profile(spec)?;
            let text = fs::read_to_string(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
            let _ = parse_config(&text)?;
            let qr = encode_qr_wg(&text)
                .ok_or("config is too large for terminal QR (max ~270 bytes)")?;
            println!("{}", render_qr(&qr));
            Ok(())
        }
        _ => Err("usage: netctl wg up <name|path.conf> | down <name> | status [name] | export-qr <name|path.conf>".into()),
    }
}

/// Pure-Rust QR encoder (Versions 1..10 ECC L) for WireGuard mobile export.
pub fn encode_qr_wg(text: &str) -> Option<Vec<Vec<bool>>> {
    let bytes = text.as_bytes();
    const PARAMS: &[(usize, usize, usize, &[usize])] = &[
        (1, 19, 7, &[]),
        (2, 34, 10, &[6, 18]),
        (3, 55, 15, &[6, 22]),
        (4, 80, 20, &[6, 26]),
        (5, 108, 26, &[6, 30]),
        (6, 136, 18, &[6, 34]),
        (7, 156, 20, &[6, 22, 38]),
        (8, 194, 24, &[6, 24, 42]),
        (9, 232, 30, &[6, 26, 46]),
        (10, 274, 18, &[6, 28, 50]),
    ];
    let &(ver, total_data, ec_per_blk, aligns) = PARAMS.iter().find(|&&(v, d, _, _)| {
        let len_bits = if v <= 9 { 8 } else { 16 };
        bytes.len() + 1 + len_bits / 8 <= d
    })?;
    let blocks = match ver {
        1..=5 => 1,
        6..=9 => 2,
        _ => 4,
    };
    let size = 17 + ver * 4;
    let mut bits = Vec::new();
    for i in (0..4).rev() {
        bits.push(((0b0100 >> i) & 1) == 1);
    }
    let len_bits = if ver <= 9 { 8 } else { 16 };
    for i in (0..len_bits).rev() {
        bits.push(((bytes.len() >> i) & 1) == 1);
    }
    for &b in bytes {
        for i in (0..8).rev() {
            bits.push(((b >> i) & 1) == 1);
        }
    }
    let max_bits = total_data * 8;
    for _ in 0..4.min(max_bits.saturating_sub(bits.len())) {
        bits.push(false);
    }
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut data_cw = Vec::with_capacity(total_data);
    for ch in bits.chunks(8) {
        let mut v = 0u8;
        for &b in ch {
            v = (v << 1) | (b as u8);
        }
        data_cw.push(v);
    }
    let mut tog = true;
    while data_cw.len() < total_data {
        data_cw.push(if tog { 0xEC } else { 0x11 });
        tog = !tog;
    }

    let blk_len = total_data / blocks;
    let mut dblocks = Vec::new();
    let mut eblocks = Vec::new();
    for b in 0..blocks {
        let slice = &data_cw[b * blk_len..(b + 1) * blk_len];
        eblocks.push(wg_rs_encode(slice, ec_per_blk));
        dblocks.push(slice.to_vec());
    }
    let mut stream = Vec::with_capacity(total_data + blocks * ec_per_blk);
    for col in 0..blk_len {
        for db in &dblocks {
            stream.push(db[col]);
        }
    }
    for col in 0..ec_per_blk {
        for eb in &eblocks {
            stream.push(eb[col]);
        }
    }

    let mut grid = vec![vec![false; size]; size];
    let mut fixed = vec![vec![false; size]; size];
    for (r0, c0) in [(0, 0), (size - 7, 0), (0, size - 7)] {
        for dr in -1isize..=7 {
            for dc in -1isize..=7 {
                let (r, c) = (r0 as isize + dr, c0 as isize + dc);
                if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                    continue;
                }
                let dark = (0..=6).contains(&dr)
                    && (0..=6).contains(&dc)
                    && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
                grid[r as usize][c as usize] = dark;
                fixed[r as usize][c as usize] = true;
            }
        }
    }
    for &ar in aligns {
        for &ac in aligns {
            if fixed[ar][ac] {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let dark = dr.abs() == 2 || dc.abs() == 2 || (dr == 0 && dc == 0);
                    grid[(ar as isize + dr) as usize][(ac as isize + dc) as usize] = dark;
                    fixed[(ar as isize + dr) as usize][(ac as isize + dc) as usize] = true;
                }
            }
        }
    }
    for i in 8..size - 8 {
        grid[6][i] = i % 2 == 0;
        fixed[6][i] = true;
        grid[i][6] = i % 2 == 0;
        fixed[i][6] = true;
    }
    grid[size - 8][8] = true;
    fixed[size - 8][8] = true;
    for i in 0..9 {
        if i != 6 {
            fixed[8][i] = true;
            fixed[i][8] = true;
        }
    }
    for i in (size - 8)..size {
        fixed[8][i] = true;
    }
    for i in (size - 7)..size {
        fixed[i][8] = true;
    }

    let mut bit_idx = 0usize;
    let total_bits = stream.len() * 8;
    let mut col = size as isize - 1;
    let mut up = true;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let r = if up { size - 1 - step } else { step };
            for dx in [0isize, -1] {
                let c = (col + dx) as usize;
                if !fixed[r][c] {
                    let bit = if bit_idx < total_bits {
                        (stream[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1 == 1
                    } else {
                        false
                    };
                    bit_idx += 1;
                    grid[r][c] = bit ^ ((r + c) % 2 == 0);
                }
            }
        }
        col -= 2;
        up = !up;
    }

    let fmt: u16 = 0x77C4;
    let fbits = |i: usize| ((fmt >> i) & 1) == 1;
    let coords1 = [
        (8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (8, 7), (8, 8),
        (7, 8), (5, 8), (4, 8), (3, 8), (2, 8), (1, 8), (0, 8),
    ];
    for (idx, &(r, c)) in coords1.iter().enumerate() {
        grid[r][c] = fbits(14 - idx);
    }
    for idx in 0..7 {
        grid[size - 1 - idx][8] = fbits(idx);
    }
    for idx in 0..8 {
        grid[8][size - 8 + idx] = fbits(7 + idx);
    }
    Some(grid)
}

fn render_qr(grid: &[Vec<bool>]) -> String {
    let n = grid.len();
    let pad = 2;
    let total = n + pad * 2;
    let get = |r: usize, c: usize| -> bool {
        r >= pad && c >= pad && r < pad + n && c < pad + n && grid[r - pad][c - pad]
    };
    let mut out = String::new();
    let mut r = 0;
    while r < total {
        for c in 0..total {
            let t = get(r, c);
            let b = r + 1 < total && get(r + 1, c);
            out.push(match (t, b) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push('\n');
        r += 2;
    }
    out
}

fn wg_gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            p ^= a;
        }
        let hi = a & 0x80 != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    p
}

fn wg_rs_encode(data: &[u8], ec_len: usize) -> Vec<u8> {
    let mut gen = vec![1u8];
    let mut alpha = 1u8;
    for _ in 0..ec_len {
        let mut next = vec![0u8; gen.len() + 1];
        for (i, &g) in gen.iter().enumerate() {
            next[i] ^= g;
            next[i + 1] ^= wg_gf_mul(g, alpha);
        }
        gen = next;
        alpha = wg_gf_mul(alpha, 2);
    }
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= wg_gf_mul(gen[i + 1], factor);
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_base64_roundtrip_and_config_parse() {
        let raw = [42u8; 32];
        let b64 = encode_key(&raw);
        assert_eq!(decode_key(&b64).unwrap(), raw);

        let peer_pub = encode_key(&[7u8; 32]);
        let conf = format!(
            "[Interface]\nPrivateKey = {}\nAddress = 10.66.66.2/32\nDNS = 1.1.1.1\n\n[Peer]\nPublicKey = {}\nEndpoint = 1.2.3.4:51820\nAllowedIPs = 0.0.0.0/0\nPersistentKeepalive = 25\n",
            b64, peer_pub
        );
        let parsed = parse_config(&conf).unwrap();
        assert_eq!(parsed.private_key, raw);
        assert_eq!(parsed.dns, vec![Ipv4Addr::new(1, 1, 1, 1)]);
        assert_eq!(parsed.peers.len(), 1);
        assert_eq!(parsed.peers[0].persistent_keepalive, Some(25));
        assert!(encode_qr_wg(&conf).is_some());
    }
}
