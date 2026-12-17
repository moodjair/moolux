//! Broken input for parsers of what arrives from the air or the network. Release builds
//! abort on a panic, so one bad packet would end the daemon: every parser is fed these in
//! its tests. The same inputs every run (no randomness), so that a failure can be repeated.
//! Included with `#[path]`, so that no crate depends on another for it.

/// A xorshift generator.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Noise, runs of zeros and ones, and damaged copies of `seeds` (inputs the parser takes).
pub fn inputs(seeds: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut r = Random(0x9e37_79b9_7f4a_7c15);
    let mut out = Vec::new();
    for len in 0..80 {
        out.push(vec![0; len]);
        out.push(vec![0xff; len]);
    }
    for _ in 0..4000 {
        let len = if r.below(8) == 0 { r.below(2048) } else { r.below(96) };
        out.push((0..len).map(|_| r.next() as u8).collect());
    }
    for seed in seeds {
        // Cut short at every place, then every byte replaced by the values lengths go wrong with.
        for end in 0..=seed.len() {
            out.push(seed[..end].to_vec());
        }
        for at in 0..seed.len() {
            for value in [0, 1, 0x7f, 0x80, 0xfe, 0xff] {
                let mut bad = seed.to_vec();
                bad[at] = value;
                out.push(bad);
            }
        }
        for _ in 0..4000 {
            let mut bad = seed.to_vec();
            for _ in 0..=r.below(6) {
                if bad.is_empty() {
                    break;
                }
                let at = r.below(bad.len());
                match r.below(5) {
                    0 => bad[at] = r.next() as u8,
                    1 => bad.truncate(at),
                    2 => bad.extend_from_within(at..),
                    3 => bad.insert(at, r.next() as u8),
                    _ => bad[at] ^= 1 << r.below(8),
                }
            }
            bad.truncate(4096);
            out.push(bad);
        }
    }
    out
}
