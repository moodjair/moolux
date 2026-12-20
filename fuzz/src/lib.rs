//! The parsers under test, taken from the crates that own them with `#[path]` (the crates are
//! programs, not libraries), and one function per target that feeds them arbitrary bytes.
//! None of these may panic: a release build aborts on a panic, so one bad packet would end the
//! daemon. `crates/mangle.rs` does the same with fixed inputs inside each crate's own tests; the
//! fuzzer finds the inputs nobody thought of.
#![allow(dead_code, unused_imports)]

#[path = "../../crates/moolux-sshd/src/sftp_proto.rs"]
pub mod sftp_proto;
#[path = "../../crates/moolux-desk/src/print/ipp.rs"]
pub mod ipp;
#[path = "../../crates/moolux-bt/src/sbc.rs"]
pub mod sbc;
#[path = "../../crates/moolux-bt/src/avdtp.rs"]
pub mod avdtp;
#[path = "../../crates/moolux-wifi/src/sae.rs"]
pub mod sae;
// ATT and SDP reach the kernel's Bluetooth sockets through these.
#[path = "../../crates/moolux-bt/src/mgmt.rs"]
pub mod mgmt;
#[path = "../../crates/moolux-bt/src/store.rs"]
pub mod store;
#[path = "../../crates/moolux-bt/src/l2cap.rs"]
pub mod l2cap;
#[path = "../../crates/moolux-bt/src/att.rs"]
pub mod att;
#[path = "../../crates/moolux-bt/src/sdp.rs"]
pub mod sdp;
#[path = "../../crates/moolux-bt/src/eir.rs"]
pub mod eir;
#[path = "../../crates/moolux-net/src/dhcp.rs"]
pub mod dhcp;
#[path = "../../crates/moolux-net/src/dhcp6.rs"]
pub mod dhcp6;
// rfb.rs reads the keyboard layouts from `crate::keys`, eap.rs asks `crate::random` for numbers.
#[path = "../../crates/moolux-ui/src/keys.rs"]
pub mod keys;
#[path = "../../crates/moolux-desk/src/rfb.rs"]
pub mod rfb;
#[path = "../../crates/moolux-wifi/src/eap.rs"]
pub mod eap;

pub fn random(buf: &mut [u8]) -> Result<(), String> {
    // Not random: a fuzz run must be the same every time.
    buf.iter_mut().enumerate().for_each(|(i, b)| *b = i as u8);
    Ok(())
}

/// SFTP packets from a client.
pub fn sftp(data: &[u8]) {
    // The way the server reads a request: type, id, then the fields of that request.
    let mut reader = sftp_proto::Reader::new(data);
    let _ = (reader.u8(), reader.u32());
    let _ = reader.string();
    let _ = reader.attrs();
    let _ = (reader.u64(), reader.bytes());
    let mut again = sftp_proto::Reader::new(data);
    let _ = again.attrs();
}

/// IPP responses from a printer.
pub fn ipp(data: &[u8]) {
    if let Ok(message) = ipp::Message::decode(data) {
        let _ = message.encode();
    }
}

/// AVDTP signalling from a Bluetooth audio device, and the SBC capabilities inside it.
pub fn avdtp(data: &[u8]) {
    let _ = avdtp::parse(data);
    let _ = avdtp::endpoints(data);
    if let Some(caps) = avdtp::sbc_capability(data) {
        let _ = avdtp::choose(caps);
        let _ = avdtp::capability_list(caps);
    }
}

/// WPA3 SAE frames from an access point (commit and confirm), for both the hunting-and-pecking
/// and the hash-to-element password element.
pub fn sae(data: &[u8]) {
    let (own, peer) = ([2, 0, 0, 0, 0, 1], [2, 0, 0, 0, 0, 2]);
    if let Ok(mut s) = sae::Sae::new("fuzz password", own, peer, [7; 32], [9; 32]) {
        let _ = s.process_commit(data);
        let _ = s.check_confirm(data);
        let _ = sae::token_in(data, false);
        let _ = sae::token_in(data, true);
    }
    if let Ok(mut s) = sae::Sae::hash_to_element("fuzz password", "fuzz-net", own, peer, [7; 32], [9; 32]) {
        let _ = s.process_commit(data);
        let _ = s.check_confirm(data);
    }
}

/// What a Bluetooth LE device sends over ATT: answers to our requests, and requests of its own.
pub fn att(data: &[u8]) {
    let _ = att::entries(data);
    let _ = att::services(data);
    let _ = att::characteristics(data);
    let _ = att::descriptors(data);
    let _ = att::uuid16(data);
    let _ = att::answer_request(data);
}

/// SDP data elements and answers from a Bluetooth device, and requests it makes of us.
pub fn sdp(data: &[u8]) {
    if let Some((element, rest)) = sdp::element(data) {
        let _ = sdp::attribute(&element, 4);
        let _ = element.uint();
        let _ = element.seq();
        let _ = rest.len();
    }
    let _ = sdp::response(data);
    let _ = sdp::answer(data, 3, 672);
}

/// Advertising data (extended inquiry response) of any device in range.
pub fn eir(data: &[u8]) {
    let _ = eir::parse(data);
}

/// A DHCP offer or ack from whoever answers on the network, for the transaction we started.
pub fn dhcp(data: &[u8]) {
    let _ = dhcp::parse_reply(data, 7, [2, 0, 0, 0, 0, 1]);
}

/// A DHCPv6 reply.
pub fn dhcp6(data: &[u8]) {
    let _ = dhcp6::parse(data);
}

/// What a VNC viewer sends us: its version, its pixel format, then messages, cut at any place.
pub fn rfb(data: &[u8]) {
    let _ = rfb::parse_version(data);
    let _ = rfb::PixelFormat::parse(data);
    let _ = rfb::check_response("fuzz", &[7; 16], data);
    if let Some(sym) = data.get(..4) {
        let sym = u32::from_be_bytes([sym[0], sym[1], sym[2], sym[3]]);
        for layout in 0..keys::LAYOUTS.len() {
            let _ = rfb::key_for(sym, layout);
        }
    }
    // The whole stream at once, and then a byte at a time (a message that arrives in pieces).
    for step in [data.len().max(1), 1] {
        let (mut parser, mut buf) = (rfb::Parser::default(), Vec::new());
        'chunks: for chunk in data.chunks(step) {
            buf.extend_from_slice(chunk);
            loop {
                match parser.next(&mut buf) {
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => break 'chunks,
                }
            }
        }
    }
}

/// EAP packets from the authentication server (identity, TTLS start, TLS records, success).
pub fn eap(data: &[u8]) {
    let credentials = eap::Credentials { identity: "a@b".into(), anonymous: "b".into(), nt_hash: eap::nt_hash("x"), trust: eap::Trust::Pinned([0; 32]) };
    let Ok(mut session) = eap::Session::new(credentials) else { return };
    // A real exchange first, so that the packet under test arrives in the middle of one.
    let _ = session.handle(&[1, 1, 0, 5, 1]);
    let _ = session.handle(&[1, 2, 0, 6, 21, 0x20]);
    let _ = session.handle(data);
}
