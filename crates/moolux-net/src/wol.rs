//! Pure-Rust Wake-on-LAN magic packet sender (`netctl wol <MAC> [BROADCAST_IP]`).

use std::net::UdpSocket;

pub fn parse_mac(s: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = s.split([':', '-']).collect();
    if parts.len() != 6 {
        return Err(format!("invalid MAC '{}' (expected aa:bb:cc:dd:ee:ff)", s));
    }
    let mut mac = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return Err(format!("invalid MAC '{}'", s));
        }
        mac[i] = u8::from_str_radix(p, 16).map_err(|_| format!("invalid MAC '{}'", s))?;
    }
    Ok(mac)
}

pub fn build_magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut pkt = [0xffu8; 102];
    for i in 0..16 {
        let off = 6 + i * 6;
        pkt[off..off + 6].copy_from_slice(&mac);
    }
    pkt
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mac_str = args.first().ok_or("usage: netctl wol <MAC> [BROADCAST_IP]")?;
    let mac = parse_mac(mac_str)?;
    let bcast = args.get(1).map(String::as_str).unwrap_or("255.255.255.255");
    let pkt = build_magic_packet(mac);
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;
    let dest = format!("{}:9", bcast);
    sock.send_to(&pkt, &dest).map_err(|e| format!("{}: {}", dest, e))?;
    println!("sent Wake-on-LAN magic packet to {} via {}", mac_str, dest);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_102_byte_magic_packet() {
        let mac = parse_mac("aa:bb:cc:dd:ee:ff").unwrap();
        let pkt = build_magic_packet(mac);
        assert_eq!(&pkt[0..6], &[0xff; 6]);
        assert_eq!(&pkt[6..12], &mac);
        assert_eq!(&pkt[96..102], &mac);
    }
}
