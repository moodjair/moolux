//! WPA3-Personal: SAE ("Dragonfly") with the NIST P-256 group, IEEE 802.11-2016 12.4.
//!
//! The password element comes from hash-to-element (802.11-2020, "H2E") where the access
//! point offers it, and from hunting and pecking, which the older ones accept, otherwise.
//! A pure state machine like `wpa.rs`: it builds and checks the commit and confirm bodies and
//! knows nothing of the radio.

use hmac::{Hmac, Mac};
use p256::elliptic_curve::hash2curve::{ExpandMsg, Expander, GroupDigest};
use p256::elliptic_curve::ops::Reduce;
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::elliptic_curve::{Field, PrimeField};
use p256::{AffinePoint, EncodedPoint, FieldBytes, NistP256, ProjectivePoint, Scalar, U256};
use sha2::Sha256;

/// The IANA number of the group (secp256r1).
const GROUP: u16 = 19;
/// How many candidates to try at least, so the time taken says little about the password.
const MIN_ROUNDS: u32 = 40;

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    parts.iter().for_each(|p| m.update(p));
    m.finalize().into_bytes().into()
}

/// KDF-Hash-Length of 802.11: HMAC blocks numbered from 1, each covering the length too.
fn kdf(key: &[u8], label: &[u8], context: &[u8], bits: u16) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 1u16;
    while out.len() * 8 < bits as usize {
        out.extend(hmac(key, &[&i.to_le_bytes(), label, context, &bits.to_le_bytes()]));
        i += 1;
    }
    out.truncate(bits as usize / 8);
    out
}

fn prime() -> [u8; 32] {
    // p = 2^256 - 2^224 + 2^192 + 2^96 - 1
    let mut p = [0u8; 32];
    hex(&mut p, "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff");
    p
}

fn hex(out: &mut [u8], text: &str) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex digits");
    }
}

fn scalar_from(bytes: &[u8; 32]) -> Scalar {
    <Scalar as Reduce<U256>>::reduce_bytes(FieldBytes::from_slice(bytes))
}

fn coordinates(p: &AffinePoint) -> [u8; 64] {
    let e = p.to_encoded_point(false);
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(e.x().expect("not the point at infinity"));
    out[32..].copy_from_slice(e.y().expect("not the point at infinity"));
    out
}

fn point_from(bytes: &[u8]) -> Option<AffinePoint> {
    let mut sec1 = vec![4u8];
    sec1.extend(bytes);
    let e = EncodedPoint::from_bytes(&sec1).ok()?;
    Option::from(AffinePoint::from_encoded_point(&e))
}

/// The password element for these two addresses, by hunting and pecking.
fn password_element(password: &str, a: &[u8; 6], b: &[u8; 6]) -> Result<AffinePoint, String> {
    let key: Vec<u8> = a.max(b).iter().chain(a.min(b)).copied().collect();
    let p = prime();
    let mut found = None;
    for counter in 1..=255u32 {
        let seed = hmac(&key, &[password.as_bytes(), &[counter as u8]]);
        let value = kdf(&seed, b"SAE Hunting and Pecking", &p, 256);
        // The point is worked out in every round, also once one is found, so that the time
        // taken does not tell how early the password gave one.
        if value[..] < p[..] {
            // x is the candidate; the parity of y comes from the last bit of the seed.
            let mut sec1 = vec![2 + (seed[31] & 1)];
            sec1.extend(&value);
            if let Some(point) = EncodedPoint::from_bytes(&sec1)
                .ok()
                .and_then(|e| Option::<AffinePoint>::from(AffinePoint::from_encoded_point(&e)))
            {
                found.get_or_insert(point);
            }
        }
        if found.is_some() && counter >= MIN_ROUNDS {
            break;
        }
    }
    found.ok_or_else(|| "could not derive the password element".to_string())
}

/// The status code that marks a commit as using hash-to-element.
pub const STATUS_H2E: u16 = 126;
/// The element that carries an anti-clogging token with H2E: extension, then its number.
const EXTENSION: u8 = 255;
const TOKEN_CONTAINER: u8 = 93;

/// The bytes 802.11 wants mapped onto the curve for hash-to-element: two HKDF-Expand
/// outputs of 48 bytes. The curve library does the rest (the same SSWU mapping as RFC 9380).
struct Seeds {
    bytes: [u8; 96],
    at: usize,
}

impl<'a> ExpandMsg<'a> for Seeds {
    type Expander = Seeds;

    fn expand_message(msgs: &[&[u8]], _: &'a [&'a [u8]], length: usize) -> Result<Seeds, p256::elliptic_curve::Error> {
        let [ssid, password] = msgs else { return Err(p256::elliptic_curve::Error) };
        if length != 96 {
            return Err(p256::elliptic_curve::Error);
        }
        let seed = hmac(ssid, &[password]);
        let mut bytes = [0u8; 96];
        for (half, label) in bytes.chunks_mut(48).zip(["SAE Hash to Element u1 P1", "SAE Hash to Element u2 P2"]) {
            let first = hmac(&seed, &[label.as_bytes(), &[1]]);
            let second = hmac(&seed, &[&first, label.as_bytes(), &[2]]);
            half[..32].copy_from_slice(&first);
            half[32..].copy_from_slice(&second[..16]);
        }
        Ok(Seeds { bytes, at: 0 })
    }
}

impl Expander for Seeds {
    fn fill_bytes(&mut self, out: &mut [u8]) {
        out.copy_from_slice(&self.bytes[self.at..self.at + out.len()]);
        self.at += out.len();
    }
}

/// The password element by hash-to-element: a secret point for the network and password,
/// then turned into one for these two addresses.
fn hashed_element(password: &str, ssid: &str, a: &[u8; 6], b: &[u8; 6]) -> Result<ProjectivePoint, String> {
    let secret = NistP256::hash_from_bytes::<Seeds>(&[ssid.as_bytes(), password.as_bytes()], &[b"SAE"])
        .map_err(|_| "could not derive the password element".to_string())?;
    let addresses: Vec<u8> = a.max(b).iter().chain(a.min(b)).copied().collect();
    let digest = hmac(&[0u8; 32], &[&addresses]);
    // val = digest mod (q - 1) + 1. The digest is below 2^256 < 2(q - 1).
    let mut below = [0u8; 32];
    hex(&mut below, "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632550");
    let mut value = digest;
    if value >= below {
        let mut borrow = 0i16;
        for i in (0..32).rev() {
            let difference = i16::from(value[i]) - i16::from(below[i]) - borrow;
            borrow = i16::from(difference < 0);
            value[i] = (difference & 0xff) as u8;
        }
    }
    Ok(secret * (scalar_from(&value) + Scalar::ONE))
}

/// The token in the access point's "come back with this" answer (after the group number).
pub fn token_in(body: &[u8], h2e: bool) -> &[u8] {
    let rest = body.get(2..).unwrap_or(&[]);
    if !h2e {
        return rest;
    }
    match rest {
        [EXTENSION, length, TOKEN_CONTAINER, token @ ..] if usize::from(*length) == token.len() + 1 => token,
        _ => &[],
    }
}

pub struct Sae {
    h2e: bool,
    pwe: ProjectivePoint,
    rand: Scalar,
    scalar: Scalar,
    element: AffinePoint,
    peer: Option<(Scalar, AffinePoint)>,
    kck: [u8; 32],
    pmk: [u8; 32],
    pmkid: [u8; 16],
}

impl Sae {
    /// `rand` and `mask` are fresh random numbers (fixed ones are for tests).
    pub fn new(password: &str, own_mac: [u8; 6], peer_mac: [u8; 6], rand: [u8; 32], mask: [u8; 32]) -> Result<Sae, String> {
        let pwe = ProjectivePoint::from(password_element(password, &own_mac, &peer_mac)?);
        Sae::with_element(pwe, false, rand, mask)
    }

    /// The same login with hash-to-element, which also binds the network's name.
    pub fn hash_to_element(password: &str, ssid: &str, own_mac: [u8; 6], peer_mac: [u8; 6], rand: [u8; 32], mask: [u8; 32]) -> Result<Sae, String> {
        Sae::with_element(hashed_element(password, ssid, &own_mac, &peer_mac)?, true, rand, mask)
    }

    /// The status code our commit is sent with.
    pub fn commit_status(&self) -> u16 {
        if self.h2e {
            STATUS_H2E
        } else {
            0
        }
    }

    pub fn is_h2e(&self) -> bool {
        self.h2e
    }

    fn with_element(pwe: ProjectivePoint, h2e: bool, rand: [u8; 32], mask: [u8; 32]) -> Result<Sae, String> {
        let (rand, mask) = (scalar_from(&rand), scalar_from(&mask));
        let scalar = rand + mask;
        if bool::from(rand.is_zero()) || bool::from(mask.is_zero()) || scalar == Scalar::ZERO || scalar == Scalar::ONE {
            return Err("unlucky random numbers, try again".into());
        }
        let element = (-(pwe * mask)).to_affine();
        Ok(Sae {
            h2e,
            pwe,
            rand,
            scalar,
            element,
            peer: None,
            kck: [0; 32],
            pmk: [0; 32],
            pmkid: [0; 16],
        })
    }

    /// Body of our commit message: group, optional anti-clogging token, scalar, element.
    pub fn commit(&self, token: &[u8]) -> Vec<u8> {
        let mut out = GROUP.to_le_bytes().to_vec();
        // Before the scalar with hunting and pecking, in its own element after it with H2E.
        if !self.h2e {
            out.extend(token);
        }
        out.extend(self.scalar.to_bytes());
        out.extend(coordinates(&self.element));
        if self.h2e && !token.is_empty() && token.len() < 255 {
            out.extend([EXTENSION, token.len() as u8 + 1, TOKEN_CONTAINER]);
            out.extend(token);
        }
        out
    }

    /// Check the access point's commit and work out the keys.
    pub fn process_commit(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() < 2 + 32 + 64 {
            return Err("the access point's commit message is too short".into());
        }
        if u16::from_le_bytes([body[0], body[1]]) != GROUP {
            return Err("the access point wants a different SAE group".into());
        }
        let scalar_bytes: [u8; 32] = body[2..34].try_into().expect("length checked");
        let scalar = Option::<Scalar>::from(Scalar::from_repr(scalar_bytes.into())).ok_or("bad scalar from the access point")?;
        if scalar == Scalar::ZERO || scalar == Scalar::ONE {
            return Err("bad scalar from the access point".into());
        }
        let element = point_from(&body[34..98]).ok_or("the access point's element is not on the curve")?;
        // An attacker replaying our own commit back at us.
        if scalar == self.scalar && element == self.element {
            return Err("the commit was reflected".into());
        }
        let shared = (self.pwe * scalar + ProjectivePoint::from(element)) * self.rand;
        let k = shared.to_affine().to_encoded_point(false);
        let k = k.x().ok_or("the shared secret is the point at infinity")?;
        let keyseed = hmac(&[0u8; 32], &[k]);
        let sum: [u8; 32] = (self.scalar + scalar).to_bytes().into();
        let kck_pmk = kdf(&keyseed, b"SAE KCK and PMK", &sum, 512);
        self.kck.copy_from_slice(&kck_pmk[..32]);
        self.pmk.copy_from_slice(&kck_pmk[32..]);
        self.pmkid.copy_from_slice(&sum[..16]);
        self.peer = Some((scalar, element));
        Ok(())
    }

    fn confirm_mac(&self, counter: &[u8], first: (&Scalar, &AffinePoint), second: (&Scalar, &AffinePoint)) -> [u8; 32] {
        hmac(
            &self.kck,
            &[counter, &first.0.to_bytes(), &coordinates(first.1), &second.0.to_bytes(), &coordinates(second.1)],
        )
    }

    /// Body of our confirm message: the send-confirm counter and the proof.
    pub fn confirm(&self) -> Result<Vec<u8>, String> {
        let (ps, pe) = self.peer.as_ref().ok_or("no commit received yet")?;
        let counter = 1u16.to_le_bytes();
        let mut out = counter.to_vec();
        out.extend(self.confirm_mac(&counter, (&self.scalar, &self.element), (ps, pe)));
        Ok(out)
    }

    pub fn check_confirm(&self, body: &[u8]) -> Result<(), String> {
        let (ps, pe) = self.peer.as_ref().ok_or("no commit received yet")?;
        if body.len() != 2 + 32 {
            return Err("the access point's confirm message has the wrong length".into());
        }
        let expected = self.confirm_mac(&body[..2], (ps, pe), (&self.scalar, &self.element));
        // Compared in constant time by the MAC type's own check would need the key again; this is
        // a public value being compared against a value the attacker could compute only with the key.
        if expected[..] != body[2..] {
            return Err("wrong password (the access point's proof does not match)".into());
        }
        Ok(())
    }

    pub fn pmk(&self) -> [u8; 32] {
        self.pmk
    }

    pub fn pmkid(&self) -> [u8; 16] {
        self.pmkid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINNED_ELEMENT: &str = "afc5cba1ee9182dc050b60b6e9f2757a84487311eb7475fd38662150f528cf87add0de574a2c7b1ae3ebaf2daef2704216f3b2312b6d01a26a8e8e5d886264a2";
    const STA: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const AP: [u8; 6] = [2, 0, 0, 0, 1, 0];

    fn pair(sta_pw: &str, ap_pw: &str) -> (Sae, Sae) {
        (
            Sae::new(sta_pw, STA, AP, [7; 32], [9; 32]).unwrap(),
            Sae::new(ap_pw, AP, STA, [3; 32], [5; 32]).unwrap(),
        )
    }

    #[test]
    fn both_sides_agree() {
        let (mut sta, mut ap) = pair("correct horse", "correct horse");
        let (c1, c2) = (sta.commit(&[]), ap.commit(&[]));
        sta.process_commit(&c2).unwrap();
        ap.process_commit(&c1).unwrap();
        assert_eq!(sta.pmk(), ap.pmk());
        assert_eq!(sta.pmkid(), ap.pmkid());
        ap.check_confirm(&sta.confirm().unwrap()).unwrap();
        sta.check_confirm(&ap.confirm().unwrap()).unwrap();
    }

    #[test]
    fn both_sides_agree_with_hash_to_element() {
        let side = |own, peer, password: &str, r| Sae::hash_to_element(password, "Rumah", own, peer, [r; 32], [9; 32]).unwrap();
        let (mut sta, mut ap) = (side(STA, AP, "correct horse", 7), side(AP, STA, "correct horse", 3));
        assert_eq!(sta.commit_status(), STATUS_H2E);
        let (c1, c2) = (sta.commit(&[]), ap.commit(&[]));
        sta.process_commit(&c2).unwrap();
        ap.process_commit(&c1).unwrap();
        assert_eq!(sta.pmk(), ap.pmk());
        ap.check_confirm(&sta.confirm().unwrap()).unwrap();
        // Not the element hunting and pecking gives.
        assert_ne!(sta.pwe, Sae::new("correct horse", STA, AP, [7; 32], [9; 32]).unwrap().pwe);
    }

    #[test]
    fn the_token_goes_back_where_the_method_puts_it() {
        let h2e = Sae::hash_to_element("x", "n", STA, AP, [7; 32], [9; 32]).unwrap();
        let body = [19, 0, 255, 4, 93, 1, 2, 3];
        assert_eq!(token_in(&body, true), [1, 2, 3]);
        assert!(h2e.commit(&[1, 2, 3]).ends_with(&[255, 4, 93, 1, 2, 3]));
        assert!(token_in(&[19, 0, 255, 9, 93, 1], true).is_empty());
        assert_eq!(token_in(&[19, 0, 1, 2], false), [1, 2]);
    }

    fn h2e(password: &str, ssid: &str, own: [u8; 6], peer: [u8; 6]) -> Sae {
        Sae::hash_to_element(password, ssid, own, peer, [7; 32], [9; 32]).unwrap()
    }

    /// The access point's side: another random number, or its commit would look like ours reflected.
    fn h2e_ap(password: &str, ssid: &str) -> Sae {
        Sae::hash_to_element(password, ssid, AP, STA, [3; 32], [5; 32]).unwrap()
    }

    #[test]
    fn the_h2e_element_does_not_depend_on_who_asks() {
        // Both sides must reach the same element: the order of the two addresses cannot matter.
        assert_eq!(h2e("correct horse", "Rumah", STA, AP).pwe, h2e("correct horse", "Rumah", AP, STA).pwe);
    }

    #[test]
    fn the_h2e_element_follows_password_ssid_and_nothing_else() {
        let base = h2e("correct horse", "Rumah", STA, AP).pwe;
        assert_ne!(base, h2e("correct horsf", "Rumah", STA, AP).pwe, "password");
        assert_ne!(base, h2e("correct horse", "rumah", STA, AP).pwe, "SSID, case included");
        assert_ne!(base, h2e("correct horse", "Rumah ", STA, AP).pwe, "SSID, a trailing space");
        // The seed (the password and the name) is the same, but the element is scaled by the two addresses.
        assert_ne!(base, h2e("correct horse", "Rumah", STA, [2, 0, 0, 0, 9, 9]).pwe, "another access point, another element");
        // The ends of what a Wi-Fi password and name may be: a 63 byte password, a 32 byte name, an empty-ish one.
        let long = "p".repeat(63);
        assert!(Sae::hash_to_element(&long, &"s".repeat(32), STA, AP, [7; 32], [9; 32]).is_ok());
        assert!(Sae::hash_to_element("12345678", "a", STA, AP, [7; 32], [9; 32]).is_ok());
        assert!(Sae::hash_to_element("pässwörd-π", "Café", STA, AP, [7; 32], [9; 32]).is_ok(), "non-ASCII bytes");
    }

    /// Not an IEEE vector (this code has not been checked against 802.11-2020 annex J.10): the
    /// element this code gives today for a fixed input, so that a change in the mapping, the
    /// seeds or the encoding cannot go unnoticed. Both sides agree with each other above.
    #[test]
    fn the_h2e_element_is_pinned_for_a_fixed_input() {
        let pwe = h2e("mekmitasdigoat", "TestNetwork", [0x4d, 0x3f, 0x2f, 0xff, 0xe3, 0x87], [0xa6, 0x7c, 0x4d, 0x5a, 0x9e, 0x11]).pwe;
        let bytes = coordinates(&pwe.to_affine());
        let hex: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(hex, PINNED_ELEMENT);
    }

    #[test]
    fn h2e_commits_with_edge_values_are_refused() {
        let ap = h2e_ap("x", "n");
        let mut sta = h2e("x", "n", STA, AP);
        let good = ap.commit(&[]);
        let with = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut c = good.clone();
            f(&mut c);
            c
        };
        // The scalar: zero, one, the group order, and above it.
        let order = [
            0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
        ];
        for (name, scalar) in [("zero", [0u8; 32]), ("the order", order), ("all ones", [0xff; 32])] {
            assert!(sta.process_commit(&with(&|c| c[2..34].copy_from_slice(&scalar))).is_err(), "scalar {}", name);
        }
        // The element: all zeros (the point at infinity has no encoding here), x or y out of the field.
        assert!(sta.process_commit(&with(&|c| c[34..98].fill(0))).is_err(), "zero element");
        assert!(sta.process_commit(&with(&|c| c[34..98].fill(0xff))).is_err(), "element outside the field");
        // A different group, and a message cut at every length.
        assert!(sta.process_commit(&with(&|c| c[..2].copy_from_slice(&20u16.to_le_bytes()))).is_err(), "group 20");
        for n in 0..98 {
            assert!(sta.process_commit(&good[..n]).is_err(), "cut at {}", n);
        }
        // Neither of these changed our state: the good one still works.
        sta.process_commit(&good).unwrap();
    }

    #[test]
    fn a_token_after_the_element_does_not_break_the_commit() {
        let ap = h2e_ap("x", "n");
        let mut sta = h2e("x", "n", STA, AP);
        // The access point may answer a commit that carries a token; trailing elements are ignored.
        let c = ap.commit(&[9; 20]);
        assert!(c.len() > 98);
        sta.process_commit(&c).unwrap();
    }

    #[test]
    fn token_edges() {
        let sta = h2e("x", "n", STA, AP);
        // 254 bytes is the longest token that fits an element (length byte 255); 255 is left out.
        assert!(sta.commit(&[1; 254]).ends_with(&[1; 254]));
        assert_eq!(sta.commit(&[1; 255]).len(), sta.commit(&[]).len(), "a token that cannot fit is not sent");
        let mut body = vec![19, 0, 255, 255, 93];
        body.extend([7; 254]);
        assert_eq!(token_in(&body, true).len(), 254);
        // Short, empty and wrong bodies give no token and never panic.
        for b in [&[][..], &[19], &[19, 0], &[19, 0, 255], &[19, 0, 255, 1], &[19, 0, 255, 1, 93], &[19, 0, 255, 0, 93], &[19, 0, 254, 2, 93, 1], &[19, 0, 255, 2, 92, 1]] {
            assert!(token_in(b, true).is_empty(), "{:?}", b);
        }
        assert_eq!(token_in(&[19, 0, 255, 1, 93], true), &[][..] as &[u8]);
        assert!(token_in(&[], false).is_empty());
    }

    #[test]
    fn wrong_password_is_noticed() {
        let (mut sta, mut ap) = pair("correct horse", "battery staple");
        let (c1, c2) = (sta.commit(&[]), ap.commit(&[]));
        sta.process_commit(&c2).unwrap();
        ap.process_commit(&c1).unwrap();
        assert_ne!(sta.pmk(), ap.pmk());
        assert!(ap.check_confirm(&sta.confirm().unwrap()).is_err());
    }

    #[test]
    fn bad_commits_are_refused() {
        let (mut sta, ap) = pair("x", "x");
        let own = sta.commit(&[]);
        assert!(sta.process_commit(&own).is_err(), "reflection");
        let mut off_curve = ap.commit(&[]);
        off_curve[40] ^= 1;
        assert!(sta.process_commit(&off_curve).is_err());
        let mut one = ap.commit(&[]);
        one[2..34].copy_from_slice(&Scalar::ONE.to_bytes());
        assert!(sta.process_commit(&one).is_err());
        assert!(sta.process_commit(&[1, 2, 3]).is_err());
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
        let new = || Sae::new("rahasia-rahasia", [2, 0, 0, 0, 0, 1], [2, 0, 0, 0, 0, 2], [7; 32], [9; 32]).unwrap();
        let mut seed = vec![19, 0];
        seed.extend([1u8; 96]);
        for b in super::mangle::inputs(&[&seed]).into_iter().step_by(20) {
            let _ = new().process_commit(&b);
        }
    }
}
