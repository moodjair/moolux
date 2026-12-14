//! Minimalist pure-Rust `/dev/fb0` boot splash for desktop boots.

use std::fs::{self, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;

const FBIOGET_VSCREENINFO: libc::c_int = 0x4600;
const FBIOGET_FSCREENINFO: libc::c_int = 0x4602;

#[repr(C)]
#[derive(Default)]
struct FbBitfield {
    offset: u32,
    length: u32,
    msb_right: u32,
}

#[repr(C)]
#[derive(Default)]
struct FbVarScreenInfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: FbBitfield,
    green: FbBitfield,
    blue: FbBitfield,
    transp: FbBitfield,
    nonstd: u32,
    activate: u32,
    height: u32,
    width: u32,
    accel_flags: u32,
    pixclock: u32,
    left_margin: u32,
    right_margin: u32,
    upper_margin: u32,
    lower_margin: u32,
    hsync_len: u32,
    vsync_len: u32,
    sync: u32,
    vmode: u32,
    rotate: u32,
    colorspace: u32,
    reserved: [u32; 4],
}

#[repr(C)]
struct FbFixScreenInfo {
    id: [u8; 16],
    smem_start: libc::c_ulong,
    smem_len: u32,
    kind: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: libc::c_ulong,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

impl Default for FbFixScreenInfo {
    fn default() -> Self {
        // SAFETY: zeroed C struct of plain integer/byte fields.
        unsafe { std::mem::zeroed() }
    }
}

pub fn splash_wanted(cmdline: &str, has_desk: bool) -> bool {
    if !has_desk {
        return false;
    }
    let mut last_console = None;
    for w in cmdline.split_whitespace() {
        if matches!(w, "moolux.text" | "moolux.rescue" | "nomodeset") {
            return false;
        }
        if let Some(c) = w.strip_prefix("console=") {
            last_console = Some(c);
        }
    }
    !last_console.is_some_and(|c| c.starts_with("ttyS"))
}

fn encode_rgb565(rgb: u32) -> u16 {
    let r = ((rgb >> 16) & 0xff) as u16;
    let g = ((rgb >> 8) & 0xff) as u16;
    let b = (rgb & 0xff) as u16;
    ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
}

fn fill_rect(
    buf: &mut [u8],
    stride: usize,
    w: usize,
    h: usize,
    bpp: u32,
    x: i32,
    y: i32,
    rw: i32,
    rh: i32,
    rgb: u32,
) {
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x + rw).min(w as i32).max(0) as usize;
    let y1 = (y + rh).min(h as i32).max(0) as usize;
    if bpp == 32 {
        let px = (rgb | 0xff00_0000).to_le_bytes();
        for py in y0..y1 {
            let row = py * stride;
            for px_i in x0..x1 {
                let off = row + px_i * 4;
                if off + 4 <= buf.len() {
                    buf[off..off + 4].copy_from_slice(&px);
                }
            }
        }
    } else if bpp == 16 {
        let px = encode_rgb565(rgb).to_le_bytes();
        for py in y0..y1 {
            let row = py * stride;
            for px_i in x0..x1 {
                let off = row + px_i * 2;
                if off + 2 <= buf.len() {
                    buf[off..off + 2].copy_from_slice(&px);
                }
            }
        }
    }
}

/// Draw a minimalist centered MooLux splash onto `/dev/fb0` when running GUI boot.
pub fn draw() {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    if !splash_wanted(&cmdline, Path::new("/bin/desk").exists()) {
        return;
    }
    let Ok(fb) = OpenOptions::new().read(true).write(true).open("/dev/fb0") else {
        return;
    };
    let mut var = FbVarScreenInfo::default();
    let mut fix = FbFixScreenInfo::default();
    // SAFETY: valid fbdev file descriptor and matching kernel ioctl structs.
    let ok = unsafe {
        libc::ioctl(fb.as_raw_fd(), FBIOGET_VSCREENINFO, &mut var) == 0
            && libc::ioctl(fb.as_raw_fd(), FBIOGET_FSCREENINFO, &mut fix) == 0
    };
    if !ok || fix.smem_len == 0 || !matches!(var.bits_per_pixel, 16 | 32) {
        return;
    }
    let len = fix.smem_len as usize;
    // SAFETY: mmap maps `len` bytes of the active framebuffer; munmap releases it below.
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fb.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return;
    }
    // SAFETY: `ptr` is valid for `len` bytes until `munmap`.
    let buf = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), len) };
    let (w, h, stride, bpp) = (var.xres as usize, var.yres as usize, fix.line_length as usize, var.bits_per_pixel);
    fill_rect(buf, stride, w, h, bpp, 0, 0, w as i32, h as i32, 0x18221c);

    // Centered MooLux emblem + subtle progress bar.
    let (cx, cy) = (w as i32 / 2, h as i32 / 2 - 20);
    fill_rect(buf, stride, w, h, bpp, cx - 32, cy - 32, 64, 64, 0x2a3b31);
    fill_rect(buf, stride, w, h, bpp, cx - 28, cy - 28, 56, 56, 0x6f8a5a);
    // Stylized geometric "M" inside the tile.
    fill_rect(buf, stride, w, h, bpp, cx - 18, cy - 16, 7, 32, 0xf2f7f3);
    fill_rect(buf, stride, w, h, bpp, cx + 11, cy - 16, 7, 32, 0xf2f7f3);
    fill_rect(buf, stride, w, h, bpp, cx - 11, cy - 12, 7, 10, 0xf2f7f3);
    fill_rect(buf, stride, w, h, bpp, cx + 4, cy - 12, 7, 10, 0xf2f7f3);
    fill_rect(buf, stride, w, h, bpp, cx - 4, cy - 4, 8, 12, 0xf2f7f3);
    // Subtle progress bar below emblem.
    fill_rect(buf, stride, w, h, bpp, cx - 64, cy + 52, 128, 4, 0x2a3b31);
    fill_rect(buf, stride, w, h, bpp, cx - 64, cy + 52, 48, 4, 0x8fa876);

    // SAFETY: matches the `mmap` above.
    unsafe { libc::munmap(ptr, len) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splash_gate_respects_mode_and_console() {
        assert!(splash_wanted("quiet loglevel=3 console=ttyS0,115200 console=tty0", true));
        assert!(!splash_wanted("console=tty0", false));
        assert!(!splash_wanted("console=tty0 moolux.text", true));
        assert!(!splash_wanted("console=tty0 moolux.rescue", true));
        assert!(!splash_wanted("console=tty0 nomodeset", true));
        assert!(!splash_wanted("console=tty0 console=ttyS0,115200", true));
    }

    #[test]
    fn rgb565_encodes_primary_colors() {
        assert_eq!(encode_rgb565(0xff0000), 0xf800);
        assert_eq!(encode_rgb565(0x00ff00), 0x07e0);
        assert_eq!(encode_rgb565(0x0000ff), 0x001f);
    }
}
