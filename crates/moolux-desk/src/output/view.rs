//! How a frame is put onto a screen that is turned, or larger or smaller than the frame:
//! for scales like 150% and for a second monitor of another size.

use crate::light::Warm;
use crate::ui::Rect;

/// The frame, the buffer's rectangle it is shown in, and how far the picture is turned
/// clockwise on the panel: 0, 90, 180 or 270.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub frame: (usize, usize),
    pub dst: Rect,
    pub turn: u32,
}

/// The two pixels of the frame a buffer's column or row falls between, and how far into
/// the second (of 256).
#[derive(Clone, Copy)]
struct Tap {
    a: usize,
    b: usize,
    w: u32,
}

/// `n` places of a buffer over `of` pixels of a frame, the other way round if `back`.
fn taps(from: usize, to: usize, n: usize, of: usize, back: bool) -> Vec<Tap> {
    (from..to)
        .map(|i| {
            // Where the middle of the place falls, in 256ths.
            let at = (((2 * i + 1) * of * 128) / n).saturating_sub(128).min((of - 1) * 256);
            let at = if back { (of - 1) * 256 - at } else { at };
            Tap { a: at >> 8, b: ((at >> 8) + 1).min(of - 1), w: (at & 255) as u32 }
        })
        .collect()
}

/// Between two pixels, `w` of 256 towards the second.
fn blend(a: u32, b: u32, w: u32) -> u32 {
    let half = |shift: u32| ((((a >> shift) & 0x00ff_00ff) * (256 - w) + ((b >> shift) & 0x00ff_00ff) * w) >> 8) & 0x00ff_00ff;
    half(0) | half(8) << 8
}

impl View {
    /// The frame's size as it lies on the panel.
    fn turned(&self) -> (usize, usize) {
        if self.turn % 180 == 90 {
            (self.frame.1, self.frame.0)
        } else {
            self.frame
        }
    }

    /// Shown whole and unturned, a whole number of times as large: that number.
    pub fn plain(&self) -> Option<usize> {
        let (w, h) = (self.frame.0 as i32, self.frame.1 as i32);
        let k = self.dst.w / w.max(1);
        (self.turn == 0 && self.dst.x == 0 && self.dst.y == 0 && k >= 1 && self.dst.w == w * k && self.dst.h == h * k).then_some(k as usize)
    }

    /// The largest rectangle of the frame's shape in the middle of a buffer.
    pub fn fitted(frame: (usize, usize), turn: u32, buffer: (usize, usize)) -> View {
        let mut view = View { frame, dst: Rect { x: 0, y: 0, w: 0, h: 0 }, turn };
        let (tw, th) = view.turned();
        let (bw, bh) = buffer;
        let (w, h) = if bw * th <= bh * tw { (bw, (bw * th / tw).max(1)) } else { ((bh * tw / th).max(1), bh) };
        view.dst = Rect { x: ((bw - w) / 2) as i32, y: ((bh - h) / 2) as i32, w: w as i32, h: h as i32 };
        view
    }

    /// The part of the buffer that shows `area` of the frame.
    pub fn cover(&self, area: Rect) -> Rect {
        let (fw, fh) = (self.frame.0 as i32, self.frame.1 as i32);
        let r = match self.turn {
            90 => Rect { x: fh - area.y - area.h, y: area.x, w: area.h, h: area.w },
            180 => Rect { x: fw - area.x - area.w, y: fh - area.y - area.h, w: area.w, h: area.h },
            270 => Rect { x: area.y, y: fw - area.x - area.w, w: area.h, h: area.w },
            _ => area,
        };
        let (tw, th) = self.turned();
        // A pixel's colour reaches the places next to it, so one more each way.
        let edge = if self.plain().is_some() { 0 } else { 1 };
        let span = |from: i32, len: i32, of: i32, to: i32| {
            let a = (((from - edge) as i64 * to as i64).div_euclid(of as i64) as i32).clamp(0, to);
            let b = ((((from + len + edge) as i64 * to as i64 + of as i64 - 1).div_euclid(of as i64)) as i32).clamp(0, to);
            (a, b - a)
        };
        let (x, w) = span(r.x, r.w, tw as i32, self.dst.w);
        let (y, h) = span(r.y, r.h, th as i32, self.dst.h);
        Rect { x: self.dst.x + x, y: self.dst.y + y, w, h }
    }

    /// Bring the part of a buffer of `pitch` bytes a line that shows `area` up to date.
    pub fn draw(&self, out: &mut [u8], pitch: usize, frame: &[u32], area: Rect, warm: Option<Warm>) {
        let to = self.cover(area);
        let (fw, fh) = self.frame;
        let sideways = self.turn % 180 == 90;
        // Columns of the buffer run along the frame's width, or (sideways) its height.
        let (col_of, row_of) = self.turned();
        // Which of the two run backwards: a half turn both, a quarter turn one of them.
        let (col_back, row_back) = match self.turn {
            90 => (true, false),
            180 => (true, true),
            270 => (false, true),
            _ => (false, false),
        };
        let (from_x, from_y) = ((to.x - self.dst.x) as usize, (to.y - self.dst.y) as usize);
        let cols = taps(from_x, from_x + to.w as usize, self.dst.w as usize, col_of, col_back);
        let rows = taps(from_y, from_y + to.h as usize, self.dst.h as usize, row_of, row_back);
        let (col_step, row_step) = if sideways { (fw, 1) } else { (1, fw) };
        debug_assert!(frame.len() >= fw * fh);
        for (j, r) in rows.iter().enumerate() {
            let start = (to.y as usize + j) * pitch + to.x as usize * 4;
            let line = &mut out[start..start + to.w as usize * 4];
            for (c, place) in cols.iter().zip(line.chunks_exact_mut(4)) {
                let at = |col: usize, row: usize| frame[col * col_step + row * row_step];
                let mut p = if c.w == 0 && r.w == 0 {
                    at(c.a, r.a)
                } else {
                    blend(blend(at(c.a, r.a), at(c.b, r.a), c.w), blend(at(c.a, r.b), at(c.b, r.b), c.w), r.w)
                };
                if let Some(warm) = warm {
                    p = warm.apply(p);
                }
                place.copy_from_slice(&p.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3x2 frame shown in a buffer of the size given: the buffer's pixels.
    fn shown(turn: u32, buffer: (usize, usize)) -> Vec<u32> {
        let view = View { frame: (3, 2), dst: Rect { x: 0, y: 0, w: buffer.0 as i32, h: buffer.1 as i32 }, turn };
        let mut out = vec![0u8; buffer.0 * buffer.1 * 4];
        view.draw(&mut out, buffer.0 * 4, &[1, 2, 3, 4, 5, 6], Rect { x: 0, y: 0, w: 3, h: 2 }, None);
        out.chunks(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect()
    }

    #[test]
    fn a_picture_is_turned_clockwise() {
        assert_eq!(shown(0, (3, 2)), [1, 2, 3, 4, 5, 6]);
        assert_eq!(shown(90, (2, 3)), [4, 1, 5, 2, 6, 3]);
        assert_eq!(shown(180, (3, 2)), [6, 5, 4, 3, 2, 1]);
        assert_eq!(shown(270, (2, 3)), [3, 6, 2, 5, 1, 4]);
    }

    #[test]
    fn a_larger_buffer_blends_between_the_pixels() {
        let view = View { frame: (2, 1), dst: Rect { x: 0, y: 0, w: 3, h: 1 }, turn: 0 };
        let mut out = vec![0u8; 12];
        view.draw(&mut out, 12, &[0x000000, 0xff8040], Rect { x: 0, y: 0, w: 2, h: 1 }, None);
        assert_eq!(out, [0, 0, 0, 0, 0x20, 0x40, 0x7f, 0, 0x40, 0x80, 0xff, 0]);
        assert_eq!(view.plain(), None);
        assert_eq!(View { frame: (2, 1), dst: Rect { x: 0, y: 0, w: 4, h: 2 }, turn: 0 }.plain(), Some(2));
    }

    #[test]
    fn a_change_is_followed_to_its_place_on_the_panel() {
        let at = |turn| View { frame: (100, 50), dst: Rect { x: 0, y: 0, w: 200, h: 100 }, turn };
        let area = Rect { x: 10, y: 5, w: 20, h: 10 };
        assert_eq!(at(0).cover(area), Rect { x: 20, y: 10, w: 40, h: 20 });
        // Turned, neighbouring pixels are blended: one more each way.
        assert_eq!(at(180).cover(area), Rect { x: 138, y: 68, w: 44, h: 24 });
        let turned = View { frame: (100, 50), dst: Rect { x: 0, y: 0, w: 50, h: 100 }, turn: 90 };
        assert_eq!(turned.cover(area), Rect { x: 34, y: 9, w: 12, h: 22 });
    }

    #[test]
    fn a_monitor_of_another_shape_gets_black_beside_the_picture() {
        assert_eq!(View::fitted((1920, 1080), 0, (1280, 1024)).dst, Rect { x: 0, y: 152, w: 1280, h: 720 });
        assert_eq!(View::fitted((1280, 800), 90, (1920, 1080)).dst, Rect { x: 622, y: 0, w: 675, h: 1080 });
    }
}
