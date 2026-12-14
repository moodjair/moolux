//! Pure-Rust GIF87a/GIF89a first-frame decoder (LZW + color table + interlace).

use crate::{Picture, MAX_PIXELS};

pub fn decode_gif(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.len() < 13 || (!bytes.starts_with(b"GIF87a") && !bytes.starts_with(b"GIF89a")) {
        return Err("not a GIF file".into());
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
    let height = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    if width == 0 || height == 0 || width * height > MAX_PIXELS {
        return Err("invalid GIF dimensions".into());
    }
    let packed = bytes[10];
    let gct_flag = (packed & 0x80) != 0;
    let gct_size = 1usize << ((packed & 0x07) + 1);
    let mut pos = 13usize;

    let mut gct = Vec::new();
    if gct_flag {
        let end = pos + gct_size * 3;
        if end > bytes.len() {
            return Err("truncated GIF global color table".into());
        }
        gct.extend_from_slice(&bytes[pos..end]);
        pos = end;
    }

    let mut transparent: Option<u8> = None;
    while pos < bytes.len() {
        let sep = bytes[pos];
        pos += 1;
        match sep {
            0x3b => break, // Trailer
            0x21 => {
                // Extension block
                if pos >= bytes.len() {
                    break;
                }
                let label = bytes[pos];
                pos += 1;
                if label == 0xf9 && pos + 5 <= bytes.len() && bytes[pos] == 4 {
                    let gce_packed = bytes[pos + 1];
                    if (gce_packed & 0x01) != 0 {
                        transparent = Some(bytes[pos + 4]);
                    }
                }
                pos = skip_subblocks(bytes, pos)?;
            }
            0x2c => {
                // Image Descriptor
                if pos + 9 > bytes.len() {
                    return Err("truncated GIF image descriptor".into());
                }
                let left = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                let top = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
                let iw = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]) as usize;
                let ih = u16::from_le_bytes([bytes[pos + 6], bytes[pos + 7]]) as usize;
                let ipacked = bytes[pos + 8];
                pos += 9;

                let lct_flag = (ipacked & 0x80) != 0;
                let interlaced = (ipacked & 0x40) != 0;
                let lct_size = 1usize << ((ipacked & 0x07) + 1);
                let palette: &[u8] = if lct_flag {
                    let end = pos + lct_size * 3;
                    if end > bytes.len() {
                        return Err("truncated GIF local color table".into());
                    }
                    let slice = &bytes[pos..end];
                    pos = end;
                    slice
                } else {
                    &gct
                };

                if pos >= bytes.len() {
                    return Err("missing GIF LZW min code size".into());
                }
                let min_code_size = bytes[pos] as usize;
                pos += 1;
                let (lzw_data, _) = read_subblocks(bytes, pos)?;
                let indices = lzw_decode(&lzw_data, min_code_size, iw * ih)?;

                let mut rgb = vec![0u8; width * height * 3];
                for row_idx in 0..ih {
                    let dst_y = top + if interlaced {
                        interlace_row(row_idx, ih)
                    } else {
                        row_idx
                    };
                    if dst_y >= height {
                        continue;
                    }
                    for col_idx in 0..iw {
                        let dst_x = left + col_idx;
                        if dst_x >= width {
                            continue;
                        }
                        let idx = indices[row_idx * iw + col_idx];
                        if transparent == Some(idx) {
                            continue;
                        }
                        let pi = (idx as usize) * 3;
                        if pi + 2 < palette.len() {
                            let di = (dst_y * width + dst_x) * 3;
                            rgb[di] = palette[pi];
                            rgb[di + 1] = palette[pi + 1];
                            rgb[di + 2] = palette[pi + 2];
                        }
                    }
                }
                return Ok(Picture { width, height, rgb });
            }
            _ => return Err(format!("unexpected GIF block 0x{:02x}", sep)),
        }
    }
    Err("no image frame found in GIF".into())
}

fn interlace_row(row: usize, height: usize) -> usize {
    let mut r = row;
    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
        if start >= height {
            continue;
        }
        let count = (height - 1 - start) / step + 1;
        if r < count {
            return start + r * step;
        }
        r -= count;
    }
    row
}

fn skip_subblocks(bytes: &[u8], mut pos: usize) -> Result<usize, String> {
    while pos < bytes.len() {
        let len = bytes[pos] as usize;
        pos += 1;
        if len == 0 {
            return Ok(pos);
        }
        pos += len;
        if pos > bytes.len() {
            return Err("truncated GIF sub-block".into());
        }
    }
    Ok(pos)
}

fn read_subblocks(bytes: &[u8], mut pos: usize) -> Result<(Vec<u8>, usize), String> {
    let mut out = Vec::new();
    while pos < bytes.len() {
        let len = bytes[pos] as usize;
        pos += 1;
        if len == 0 {
            return Ok((out, pos));
        }
        if pos + len > bytes.len() {
            return Err("truncated GIF LZW sub-block".into());
        }
        out.extend_from_slice(&bytes[pos..pos + len]);
        pos += len;
    }
    Ok((out, pos))
}

fn lzw_decode(data: &[u8], min_code_size: usize, expected_pixels: usize) -> Result<Vec<u8>, String> {
    if !(2..=8).contains(&min_code_size) {
        return Err("invalid GIF LZW code size".into());
    }
    let clear_code = 1u16 << min_code_size;
    let eoi_code = clear_code + 1;

    let mut dict: Vec<Vec<u8>> = Vec::with_capacity(4096);
    let reset_dict = |d: &mut Vec<Vec<u8>>| {
        d.clear();
        for i in 0..clear_code {
            d.push(vec![i as u8]);
        }
        d.push(Vec::new()); // clear
        d.push(Vec::new()); // eoi
    };
    reset_dict(&mut dict);

    let mut code_size = min_code_size + 1;
    let mut bit_pos = 0usize;
    let next_code = |bit_pos: &mut usize, code_size: usize| -> Option<u16> {
        let total_bits = data.len() * 8;
        if *bit_pos + code_size > total_bits {
            return None;
        }
        let mut val = 0u32;
        for i in 0..code_size {
            let b = data[(*bit_pos + i) / 8];
            let bit = (b >> ((*bit_pos + i) % 8)) & 1;
            val |= (bit as u32) << i;
        }
        *bit_pos += code_size;
        Some(val as u16)
    };

    let mut out = Vec::with_capacity(expected_pixels);
    let mut prev: Option<Vec<u8>> = None;

    while let Some(code) = next_code(&mut bit_pos, code_size) {
        if code == clear_code {
            reset_dict(&mut dict);
            code_size = min_code_size + 1;
            prev = None;
            continue;
        }
        if code == eoi_code {
            break;
        }
        let entry = if (code as usize) < dict.len() {
            dict[code as usize].clone()
        } else if (code as usize) == dict.len() {
            let Some(p) = &prev else {
                return Err("corrupt GIF LZW stream".into());
            };
            let mut e = p.clone();
            e.push(p[0]);
            e
        } else {
            return Err("invalid GIF LZW code".into());
        };
        out.extend_from_slice(&entry);
        if out.len() >= expected_pixels {
            break;
        }
        if let Some(p) = &prev {
            if dict.len() < 4096 {
                let mut combined = p.clone();
                combined.push(entry[0]);
                dict.push(combined);
                if dict.len() == (1 << code_size) && code_size < 12 {
                    code_size += 1;
                }
            }
        }
        prev = Some(entry);
    }

    if out.len() < expected_pixels {
        out.resize(expected_pixels, 0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_minimal_2x2_gif() {
        // Minimal valid 2x2 GIF89a (red, green, blue, white)
        let gif: &[u8] = &[
            b'G', b'I', b'F', b'8', b'9', b'a',
            2, 0, 2, 0, 0x91, 0, 0, // 2x2, GCT=1, 4 colors
            255, 0, 0,   // 0: red
            0, 255, 0,   // 1: green
            0, 0, 255,   // 2: blue
            255, 255, 255, // 3: white
            0x2c, 0, 0, 0, 0, 2, 0, 2, 0, 0, // image 2x2
            2, // LZW min code size = 2
            3, 0x44, 0x19, 0x05, // clear(4), 0, 1, 2, 3, eoi(5) in 3-bit LSB
            0, // block terminator
            0x3b, // trailer
        ];
        let pic = decode_gif(gif).unwrap();
        assert_eq!((pic.width, pic.height), (2, 2));
        assert_eq!(pic.rgb.len(), 12);
    }
}
