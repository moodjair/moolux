//! Pure-Rust BMP (24/32-bit uncompressed) and Netpbm (`P5`/`P6`) decoders.

use crate::{Picture, MAX_PIXELS};

pub fn decode_bmp(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.len() < 54 || !bytes.starts_with(b"BM") {
        return Err("not a BMP file".into());
    }
    let data_offset = u32::from_le_bytes(bytes[10..14].try_into().unwrap()) as usize;
    let width = i32::from_le_bytes(bytes[18..22].try_into().unwrap());
    let raw_height = i32::from_le_bytes(bytes[22..26].try_into().unwrap());
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().unwrap());
    let compression = u32::from_le_bytes(bytes[30..34].try_into().unwrap());

    if width <= 0 || raw_height == 0 || (bpp != 24 && bpp != 32) || (compression != 0 && compression != 3) {
        return Err("unsupported BMP format (need uncompressed 24/32-bit)".into());
    }
    let top_down = raw_height < 0;
    let w = width as usize;
    let h = raw_height.unsigned_abs() as usize;
    if w * h > MAX_PIXELS {
        return Err("the picture is too large".into());
    }

    let bytes_per_px = (bpp / 8) as usize;
    let row_stride = (w * bytes_per_px).div_ceil(4) * 4;
    if data_offset + row_stride * h > bytes.len() {
        return Err("truncated BMP pixel data".into());
    }

    let mut rgb = vec![0u8; w * h * 3];
    for row in 0..h {
        let src_y = if top_down { row } else { h - 1 - row };
        let src_row = &bytes[data_offset + src_y * row_stride..];
        for col in 0..w {
            let si = col * bytes_per_px;
            let di = (row * w + col) * 3;
            rgb[di] = src_row[si + 2];     // R
            rgb[di + 1] = src_row[si + 1]; // G
            rgb[di + 2] = src_row[si];     // B
        }
    }
    Ok(Picture { width: w, height: h, rgb })
}

pub fn decode_pnm(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.len() < 7 || (bytes[0] != b'P' || (bytes[1] != b'5' && bytes[1] != b'6')) {
        return Err("not a P5/P6 Netpbm file".into());
    }
    let is_rgb = bytes[1] == b'6';
    let mut pos = 2usize;
    let mut next_token = || -> Option<usize> {
        while pos < bytes.len() {
            if bytes[pos] == b'#' {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
            } else if bytes[pos].is_ascii_whitespace() {
                pos += 1;
            } else {
                break;
            }
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        std::str::from_utf8(&bytes[start..pos]).ok()?.parse().ok()
    };

    let w = next_token().ok_or("missing PNM width")?;
    let h = next_token().ok_or("missing PNM height")?;
    let maxval = next_token().ok_or("missing PNM maxval")?;
    if w == 0 || h == 0 || maxval == 0 || maxval > 255 || w * h > MAX_PIXELS {
        return Err("unsupported PNM dimensions or maxval".into());
    }
    if pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    let expected = w * h * if is_rgb { 3 } else { 1 };
    if pos + expected > bytes.len() {
        return Err("truncated PNM pixel data".into());
    }
    let payload = &bytes[pos..pos + expected];
    let rgb = if is_rgb {
        payload.to_vec()
    } else {
        payload.iter().flat_map(|&g| [g, g, g]).collect()
    };
    Ok(Picture { width: w, height: h, rgb })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_24bit_bmp_and_p6_ppm() {
        // 1x1 red 24-bit BMP
        let mut bmp = vec![0u8; 58];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&1i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[54..57].copy_from_slice(&[0, 0, 255]); // BGR -> red
        let pic = decode_bmp(&bmp).unwrap();
        assert_eq!((pic.width, pic.height, pic.rgb.as_slice()), (1, 1, &[255, 0, 0][..]));

        let ppm = b"P6\n1 1\n255\n\x01\x02\x03";
        let pic2 = decode_pnm(ppm).unwrap();
        assert_eq!((pic2.width, pic2.height, pic2.rgb.as_slice()), (1, 1, &[1, 2, 3][..]));
    }
}
