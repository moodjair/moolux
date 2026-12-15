//! A small baseline JPEG encoder, for the frames of a screen recording: the usual tables
//! of the standard's annex K, colour kept at half the size both ways.

/// Zig-zag order: where each coefficient of a block goes.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
#[rustfmt::skip]
const LUMA_Q: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
#[rustfmt::skip]
const CHROMA_Q: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
/// How many codes of each length, and the symbols in their order.
const DC_LUMA: ([u8; 16], &[u8]) = ([0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
const DC_CHROMA: ([u8; 16], &[u8]) = ([0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
#[rustfmt::skip]
const AC_LUMA: ([u8; 16], &[u8]) = ([0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d], &[
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
]);
#[rustfmt::skip]
const AC_CHROMA: ([u8; 16], &[u8]) = ([0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77], &[
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
]);

/// The code and its length for each symbol.
type Codes = [(u16, u8); 256];

fn codes((counts, symbols): ([u8; 16], &[u8])) -> Codes {
    let mut out = [(0, 0); 256];
    let (mut code, mut next) = (0u16, symbols.iter());
    for (length, &n) in (1u8..).zip(counts.iter()) {
        for _ in 0..n {
            if let Some(&symbol) = next.next() {
                out[symbol as usize] = (code, length);
                code += 1;
            }
        }
        code <<= 1;
    }
    out
}

/// The entropy coded part: bits, with a zero after every byte of ones.
struct Bits {
    out: Vec<u8>,
    held: u32,
    n: u8,
}

impl Bits {
    fn put(&mut self, code: u16, length: u8) {
        self.held = self.held << length | (code as u32 & ((1 << length) - 1));
        self.n += length;
        while self.n >= 8 {
            let byte = (self.held >> (self.n - 8)) as u8;
            self.out.push(byte);
            if byte == 0xff {
                self.out.push(0);
            }
            self.n -= 8;
        }
    }

    /// A coefficient: its size in bits with what came before it, then the bits themselves.
    fn value(&mut self, table: &Codes, run: u8, v: i32) {
        let size = 32 - v.unsigned_abs().leading_zeros() as u8;
        let (code, length) = table[(run << 4 | size) as usize];
        self.put(code, length);
        if size > 0 {
            self.put(if v < 0 { (v - 1) as u16 } else { v as u16 }, size);
        }
    }
}

struct Plane {
    q: [u16; 64],
    dc: Codes,
    ac: Codes,
    last: i32,
}

impl Plane {
    fn block(&mut self, bits: &mut Bits, cos: &[[f32; 8]; 8], samples: &[f32; 64]) {
        // Across, then down.
        let mut rows = [0f32; 64];
        for y in 0..8 {
            for u in 0..8 {
                rows[y * 8 + u] = (0..8).map(|x| samples[y * 8 + x] * cos[u][x]).sum();
            }
        }
        let mut quantized = [0i32; 64];
        for v in 0..8 {
            for u in 0..8 {
                let f: f32 = (0..8).map(|y| rows[y * 8 + u] * cos[v][y]).sum();
                quantized[v * 8 + u] = (f / self.q[v * 8 + u] as f32).round() as i32;
            }
        }
        bits.value(&self.dc, 0, quantized[0] - self.last);
        self.last = quantized[0];
        let mut run = 0;
        for &at in &ZIGZAG[1..] {
            let v = quantized[at];
            if v == 0 {
                run += 1;
                continue;
            }
            while run > 15 {
                let (code, length) = self.ac[0xf0];
                bits.put(code, length);
                run -= 16;
            }
            bits.value(&self.ac, run, v);
            run = 0;
        }
        if run > 0 {
            let (code, length) = self.ac[0];
            bits.put(code, length);
        }
    }
}

/// An RGB picture as a JPEG file, `quality` from 1 to 100.
pub fn encode_jpeg(width: usize, height: usize, rgb: &[u8], quality: u32) -> Vec<u8> {
    assert!(width > 0 && height > 0 && width <= 0xffff && height <= 0xffff && rgb.len() >= width * height * 3);
    let scale = if quality < 50 { 5000 / quality.clamp(1, 100) } else { 200 - 2 * quality.min(100) };
    let table = |base: &[u16; 64]| base.map(|v| ((v as u32 * scale + 50) / 100).clamp(1, 255) as u16);
    let (luma_q, chroma_q) = (table(&LUMA_Q), table(&CHROMA_Q));
    let mut out = vec![0xff, 0xd8];
    let segment = |out: &mut Vec<u8>, marker: u8, body: &[u8]| {
        out.extend([0xff, marker]);
        out.extend(((body.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(body);
    };
    segment(&mut out, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    for (id, q) in [(0u8, &luma_q), (1, &chroma_q)] {
        let mut body = vec![id];
        body.extend(ZIGZAG.iter().map(|&at| q[at] as u8));
        segment(&mut out, 0xdb, &body);
    }
    let [hh, hl] = (height as u16).to_be_bytes();
    let [wh, wl] = (width as u16).to_be_bytes();
    segment(&mut out, 0xc0, &[8, hh, hl, wh, wl, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    for (class, (counts, symbols)) in [(0x00u8, DC_LUMA), (0x10, AC_LUMA), (0x01, DC_CHROMA), (0x11, AC_CHROMA)] {
        let mut body = vec![class];
        body.extend(counts);
        body.extend_from_slice(symbols);
        segment(&mut out, 0xc4, &body);
    }
    segment(&mut out, 0xda, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let mut cos = [[0f32; 8]; 8];
    for (u, row) in cos.iter_mut().enumerate() {
        let c = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
        for (x, v) in row.iter_mut().enumerate() {
            *v = 0.5 * c * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    let plane = |q, dc, ac| Plane { q, dc: codes(dc), ac: codes(ac), last: 0 };
    let mut y_plane = plane(luma_q, DC_LUMA, AC_LUMA);
    let mut cb_plane = plane(chroma_q, DC_CHROMA, AC_CHROMA);
    let mut cr_plane = plane(chroma_q, DC_CHROMA, AC_CHROMA);
    let mut bits = Bits { out, held: 0, n: 0 };
    let pixel = |x: usize, y: usize| {
        let at = (y.min(height - 1) * width + x.min(width - 1)) * 3;
        (rgb[at] as f32, rgb[at + 1] as f32, rgb[at + 2] as f32)
    };
    for my in (0..height).step_by(16) {
        for mx in (0..width).step_by(16) {
            let (mut cb, mut cr) = ([0f32; 64], [0f32; 64]);
            for part in 0..4 {
                let mut luma = [0f32; 64];
                for i in 0..64 {
                    let (x, y) = (mx + (part % 2) * 8 + i % 8, my + (part / 2) * 8 + i / 8);
                    let (r, g, b) = pixel(x, y);
                    luma[i] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    // Each colour sample is the average of four pixels.
                    let c = ((y - my) / 2) * 8 + (x - mx) / 2;
                    cb[c] += (-0.168736 * r - 0.331264 * g + 0.5 * b) / 4.0;
                    cr[c] += (0.5 * r - 0.418688 * g - 0.081312 * b) / 4.0;
                }
                y_plane.block(&mut bits, &cos, &luma);
            }
            cb_plane.block(&mut bits, &cos, &cb);
            cr_plane.block(&mut bits, &cos, &cr);
        }
    }
    // Fill the last byte with ones.
    if bits.n > 0 {
        let pad = 8 - bits.n;
        bits.put((1 << pad) - 1, pad);
    }
    bits.out.extend([0xff, 0xd9]);
    bits.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_encoded_decodes_to_nearly_the_same_picture() {
        // Blocks of colour and a gradient, at a size that is no whole number of blocks.
        let (w, h) = (45, 37);
        let rgb: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                if x < 16 { [220, 30, 40] } else if y < 16 { [20, 200, 60] } else { [(x * 5) as u8, (y * 6) as u8, 128] }
            })
            .collect();
        let jpeg = encode_jpeg(w, h, &rgb, 90);
        let back = crate::decode_bytes(&jpeg).expect("a picture");
        assert_eq!((back.width, back.height), (w, h));
        let off: u64 = back.rgb.iter().zip(&rgb).map(|(a, b)| a.abs_diff(*b) as u64).sum();
        assert!(off / (rgb.len() as u64) < 5, "mean error {}", off / rgb.len() as u64);
        assert!(jpeg.len() < rgb.len() / 2);
    }
}
