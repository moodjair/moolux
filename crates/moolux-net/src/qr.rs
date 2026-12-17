//! A small QR code encoder (versions 1 to 10, level L), shared with the browser.

/// Pure-Rust QR encoder (Versions 1..10 ECC L) for WireGuard mobile export.
pub fn encode(text: &str) -> Option<Vec<Vec<bool>>> {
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

    // The last blocks are one byte longer when the data does not divide evenly (version 10).
    let short = total_data / blocks;
    let first_long = blocks - total_data % blocks;
    let mut dblocks = Vec::new();
    let mut eblocks = Vec::new();
    let mut at = 0;
    for b in 0..blocks {
        let slice = &data_cw[at..at + short + usize::from(b >= first_long)];
        at += slice.len();
        eblocks.push(wg_rs_encode(slice, ec_per_blk));
        dblocks.push(slice.to_vec());
    }
    let mut stream = Vec::with_capacity(total_data + blocks * ec_per_blk);
    for col in 0..=short {
        for db in &dblocks {
            stream.extend(db.get(col));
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

    // Version 7 and up states its version twice, in 18 bits with a BCH check.
    if ver >= 7 {
        let mut check = ver as u32;
        for _ in 0..12 {
            check = (check << 1) ^ ((check >> 11) * 0x1F25);
        }
        let info = (ver as u32) << 12 | check;
        for i in 0..18 {
            let (a, b) = (size - 11 + i % 3, i / 3);
            let dark = (info >> i) & 1 == 1;
            for (r, c) in [(a, b), (b, a)] {
                grid[r][c] = dark;
                fixed[r][c] = true;
            }
        }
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

pub fn render_qr(grid: &[Vec<bool>]) -> String {
    let n = grid.len();
    let pad = 4;
    let total = n + pad * 2;
    let get = |r: usize, c: usize| -> bool {
        r >= pad && c >= pad && r < pad + n && c < pad + n && grid[r - pad][c - pad]
    };
    let mut out = String::new();
    let mut r = 0;
    while r < total {
        // Black on white whatever the terminal's colours: an inverted code often fails to scan.
        out.push_str("\x1b[30;47m");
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
        out.push_str("\x1b[0m\n");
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
