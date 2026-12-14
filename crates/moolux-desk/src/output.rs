//! The screen, through kernel mode setting with "dumb" buffers (no GPU needed). Frames are
//! written into the buffer not being shown and flipped to at the next refresh, and only the
//! part that changed is copied. The pointer goes on the display controller's cursor plane
//! where there is one, so that moving it draws nothing.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};

use drm::buffer::{Buffer, DrmFourcc};
use drm::control::{self, connector, crtc, dumbbuffer::DumbBuffer, dumbbuffer::DumbMapping, framebuffer, ClipRect, Device as ControlDevice, PageFlipFlags};
use drm::Device;

use crate::light::Warm;
use crate::ui::Rect;

/// The side of the cursor plane's picture, in screen pixels: every controller takes this.
const CURSOR: usize = 64;

struct Card(File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl Device for Card {}
impl ControlDevice for Card {}

/// A buffer the screen can show.
struct Screen {
    buffer: DumbBuffer,
    /// The buffer in memory, mapped once for as long as it lives.
    map: Option<DumbMapping<'static>>,
    fb: framebuffer::Handle,
    /// What changed since this buffer was last written.
    stale: Option<Rect>,
}

struct Pointer {
    buffer: DumbBuffer,
    /// The picture in the buffer and where its corner is, to set only what changes.
    image: Vec<u32>,
    at: (i32, i32),
    shown: bool,
}

pub struct Output {
    card: Card,
    screens: [Screen; 2],
    front: usize,
    /// A flip was asked for and has not happened yet.
    flipping: bool,
    /// False once the driver refused a flip: the shown buffer is then written directly.
    flips: bool,
    /// The last frame given, and through which filter, to find what changed.
    last: Vec<u32>,
    warm: Option<u32>,
    pointer: Option<Pointer>,
    /// False while the monitor is powered down: nothing is drawn to it.
    on: bool,
    /// The size the desktop is drawn at: the mode divided by the scale.
    pub width: i32,
    pub height: i32,
    scale: i32,
    crtc: crtc::Handle,
    connector: connector::Handle,
    modes: Vec<control::Mode>,
}

/// The smallest rectangle holding every pixel that differs between two frames `w` wide.
fn changed(old: &[u32], new: &[u32], w: usize) -> Option<Rect> {
    let mut rows = old.chunks_exact(w).zip(new.chunks_exact(w)).enumerate().filter(|(_, (a, b))| a != b);
    let (first, (a, b)) = rows.next()?;
    let span = |a: &[u32], b: &[u32]| {
        let left = a.iter().zip(b).position(|(a, b)| a != b).unwrap_or(0);
        let right = a.iter().zip(b).rposition(|(a, b)| a != b).unwrap_or(0);
        (left, right)
    };
    let (mut left, mut right) = span(a, b);
    let mut bottom = first;
    for (y, (a, b)) in rows {
        let (l, r) = span(a, b);
        (left, right, bottom) = (left.min(l), right.max(r), y);
    }
    Some(Rect { x: left as i32, y: first as i32, w: (right - left + 1) as i32, h: (bottom - first + 1) as i32 })
}

fn joined(a: Option<Rect>, b: Rect) -> Rect {
    let Some(a) = a else { return b };
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
}

/// Copy `area` of a frame `w` wide into a buffer of `pitch` bytes a line, `scale` times as
/// large, through the night light's filter. The filter is applied here, in the copy every
/// changed pixel makes anyway, so it costs a multiplication per pixel.
fn copy(out: &mut [u8], pitch: usize, frame: &[u32], w: usize, scale: usize, area: Rect, warm: Option<Warm>) {
    let (x, y, aw, ah) = (area.x as usize, area.y as usize, area.w as usize, area.h as usize);
    let mut warmed: Vec<u32> = Vec::new();
    for row in y * scale..(y + ah) * scale {
        let source = &frame[row / scale * w + x..row / scale * w + x + aw];
        let from: &[u32] = match warm {
            Some(warm) => {
                // A doubled screen shows each row twice: filter it once.
                if row % scale == 0 || warmed.is_empty() {
                    warmed.clear();
                    warmed.extend(source.iter().map(|&p| warm.apply(p)));
                }
                &warmed
            }
            None => source,
        };
        let line = &mut out[row * pitch + x * scale * 4..row * pitch + (x + aw) * scale * 4];
        if scale == 1 {
            // The pixels are already the buffer's bytes (this machine is little endian):
            // one copy of the whole run.
            // SAFETY: any u32 is four valid bytes, and bytes need no alignment.
            line.copy_from_slice(unsafe { from.align_to::<u8>().1 });
            continue;
        }
        for (i, out) in line.chunks_exact_mut(4).enumerate() {
            out.copy_from_slice(&from[i / scale].to_le_bytes());
        }
    }
}

impl Output {
    pub fn open() -> Result<Output, String> {
        let mut last = "no /dev/dri/card*: no graphics driver".to_string();
        for n in 0..4 {
            let path = format!("/dev/dri/card{}", n);
            let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else { continue };
            match Self::set_up(Card(file)) {
                Ok(o) => return Ok(o),
                Err(e) => last = format!("{}: {}", path, e),
            }
        }
        Err(last)
    }

    fn set_up(card: Card) -> Result<Output, String> {
        let err = |e: std::io::Error| e.to_string();
        let res = card.resource_handles().map_err(err)?;
        let con: connector::Info = res
            .connectors()
            .iter()
            .filter_map(|&c| card.get_connector(c, true).ok())
            .find(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
            .ok_or("no connected screen")?;
        // The first mode is the one the screen prefers.
        let mode = con.modes()[0];
        let (w, h) = mode.size();
        let crtc = con
            .encoders()
            .iter()
            .filter_map(|&e| card.get_encoder(e).ok())
            .find_map(|e| e.crtc().or_else(|| res.filter_crtcs(e.possible_crtcs()).first().copied()))
            .ok_or("no display controller for the screen")?;
        let size = (w as u32, h as u32);
        let screens = [Self::screen(&card, size).map_err(err)?, Self::screen(&card, size).map_err(err)?];
        card.set_crtc(crtc, Some(screens[0].fb), (0, 0), &[con.handle()], Some(mode)).map_err(err)?;
        // Without a cursor plane the desktop draws the pointer itself.
        let pointer = card.create_dumb_buffer((CURSOR as u32, CURSOR as u32), DrmFourcc::Argb8888, 32).ok().map(|buffer| Pointer { buffer, image: Vec::new(), at: (i32::MIN, 0), shown: false });
        Ok(Output { card, screens, front: 0, flipping: false, flips: true, last: Vec::new(), warm: None, pointer, on: true, width: w as i32, height: h as i32, scale: 1, crtc, connector: con.handle(), modes: con.modes().to_vec() })
    }

    fn screen(card: &Card, size: (u32, u32)) -> std::io::Result<Screen> {
        let buffer = card.create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)?;
        let fb = card.add_framebuffer(&buffer, 24, 32)?;
        // The mapping borrows the description of the buffer for as long as it lasts: a
        // copy of it is set aside (a few bytes, once per screen mode).
        let held: &'static mut DumbBuffer = Box::leak(Box::new(buffer));
        let map = card.map_dumb_buffer(held).map_err(|e| eprintln!("desk: cannot map the screen: {}", e)).ok();
        Ok(Screen { buffer, map, fb, stale: None })
    }

    /// The sizes the screen offers, the preferred one first.
    pub fn sizes(&self) -> Vec<String> {
        let mut all: Vec<String> = self.modes.iter().map(|m| format!("{}x{}", m.size().0, m.size().1)).collect();
        let mut seen = std::collections::HashSet::new();
        all.retain(|s| seen.insert(s.clone()));
        all
    }

    /// Switch to the mode of that size (else the preferred one) and draw `scale` times as
    /// large. True if anything changed.
    pub fn configure(&mut self, size: &str, scale: i32) -> bool {
        let mode = self.modes.iter().find(|m| format!("{}x{}", m.size().0, m.size().1) == size).or(self.modes.first()).copied();
        let Some(mode) = mode else { return false };
        let (w, h) = mode.size();
        // Doubling needs room for the windows and the panel.
        let scale = if scale == 2 && w >= 1600 { 2 } else { 1 };
        let logical = (w as i32 / scale, h as i32 / scale);
        if (self.width, self.height, self.scale) == (logical.0, logical.1, scale) {
            return false;
        }
        self.wait_flip();
        let size = (w as u32, h as u32);
        let (Ok(a), Ok(b)) = (Self::screen(&self.card, size), Self::screen(&self.card, size)) else { return false };
        if self.card.set_crtc(self.crtc, Some(a.fb), (0, 0), &[self.connector], Some(mode)).is_err() {
            for s in [a, b] {
                drop(s.map);
                let _ = self.card.destroy_framebuffer(s.fb);
                let _ = self.card.destroy_dumb_buffer(s.buffer);
            }
            return false;
        }
        for old in std::mem::replace(&mut self.screens, [a, b]) {
            drop(old.map);
            let _ = self.card.destroy_framebuffer(old.fb);
            let _ = self.card.destroy_dumb_buffer(old.buffer);
        }
        (self.front, self.last, self.on) = (0, Vec::new(), true);
        // The cursor is set again for the new mode.
        if let Some(p) = &mut self.pointer {
            (p.image, p.at, p.shown) = (Vec::new(), (i32::MIN, 0), false);
        }
        (self.width, self.height, self.scale) = (logical.0, logical.1, scale);
        true
    }

    /// Power the monitor down, or up again. The desktop keeps running either way; after
    /// waking, the next frame is written whole.
    pub fn set_power(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.wait_flip();
        // The connector's DPMS values: 0 on, 3 off.
        let dpms = self.card.get_properties(self.connector).ok().and_then(|p| {
            let (ids, _) = p.as_props_and_values();
            ids.iter().copied().find(|&id| self.card.get_property(id).is_ok_and(|i| i.name().to_bytes() == b"DPMS"))
        });
        let mut done = dpms.is_some_and(|id| self.card.set_property(self.connector, id, if on { 0 } else { 3 }).is_ok());
        if !done && !on {
            // No such property: turn the display controller off instead.
            done = self.card.set_crtc(self.crtc, None, (0, 0), &[], None).is_ok();
        }
        if on {
            // Set the mode again: right for both ways of having turned it off.
            let size = (self.width * self.scale, self.height * self.scale);
            let mode = self.modes.iter().find(|m| (m.size().0 as i32, m.size().1 as i32) == size).copied();
            done |= self.card.set_crtc(self.crtc, Some(self.screens[self.front].fb), (0, 0), &[self.connector], mode).is_ok();
        }
        if !done {
            eprintln!("desk: the screen cannot be powered {}", if on { "up" } else { "down" });
            return;
        }
        self.on = on;
        self.last = Vec::new();
        if let Some(p) = &mut self.pointer {
            (p.image, p.at, p.shown) = (Vec::new(), (i32::MIN, 0), false);
        }
        eprintln!("desk: screen {}", if on { "on" } else { "off" });
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Wait for the flip asked for last, so that the buffer to write is off the screen.
    fn wait_flip(&mut self) {
        if std::mem::take(&mut self.flipping) {
            let mut fd = libc::pollfd { fd: self.card.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut fd, 1, 100) } > 0 {
                let _ = self.card.receive_events().map(|events| events.count());
            }
        }
    }

    /// Put a finished frame (width x height pixels) on the screen.
    pub fn present(&mut self, frame: &[u32], warm: Option<Warm>) {
        if !self.on {
            return;
        }
        let (w, h, scale) = (self.width as usize, self.height as usize, self.scale as usize);
        let tint = warm.map(|warm| warm.apply(0x00ff_ffff));
        let whole = Rect { x: 0, y: 0, w: self.width, h: self.height };
        let damage = if self.last.len() != frame.len() || tint != self.warm { Some(whole) } else { changed(&self.last, frame, w) };
        let Some(damage) = damage else { return };
        self.warm = tint;
        if self.last.len() == frame.len() {
            for y in damage.y as usize..(damage.y + damage.h) as usize {
                let row = y * w + damage.x as usize..y * w + (damage.x + damage.w) as usize;
                self.last[row.clone()].copy_from_slice(&frame[row]);
            }
        } else {
            self.last = frame[..w * h].to_vec();
        }
        for s in &mut self.screens {
            s.stale = Some(joined(s.stale, damage));
        }
        if self.flips {
            self.wait_flip();
            let back = 1 - self.front;
            self.write(back, warm);
            match self.card.page_flip(self.crtc, self.screens[back].fb, PageFlipFlags::EVENT, None) {
                Ok(()) => return (self.front, self.flipping) = (back, true),
                Err(e) => {
                    eprintln!("desk: no page flips on this screen ({}): drawing on the shown buffer", e);
                    self.flips = false;
                    self.screens[self.front].stale = Some(whole);
                }
            }
        }
        let area = self.write(self.front, warm);
        // Virtual screens only repaint what they are told has changed.
        if let Some(a) = area {
            let s = scale as i32;
            let _ = self.card.dirty_framebuffer(self.screens[self.front].fb, &[ClipRect::new((a.x * s) as u16, (a.y * s) as u16, ((a.x + a.w) * s) as u16, ((a.y + a.h) * s) as u16)]);
        }
    }

    /// Bring a buffer up to the last frame; what was written.
    fn write(&mut self, which: usize, warm: Option<Warm>) -> Option<Rect> {
        let (w, scale) = (self.width as usize, self.scale as usize);
        let screen = &mut self.screens[which];
        let area = screen.stale.take()?;
        let pitch = screen.buffer.pitch() as usize;
        if let Some(map) = &mut screen.map {
            copy(map.as_mut(), pitch, &self.last, w, scale, area, warm);
        }
        Some(area)
    }

    /// The side of the pointer's picture in desktop pixels, when the screen has a cursor
    /// plane that has not failed.
    pub fn pointer_side(&self) -> Option<i32> {
        self.pointer.as_ref().map(|_| CURSOR as i32 / self.scale)
    }

    /// Show the pointer's picture (ARGB, `pointer_side` square) with its corner at a point of
    /// the desktop. False when the driver will not have it: it is then not asked again.
    // The cursor ioctls the crate calls old are the simple ones; drivers that only do atomic
    // still answer them.
    #[allow(deprecated)]
    pub fn pointer(&mut self, image: Vec<u32>, hot: (i32, i32), at: (i32, i32), warm: Option<Warm>) -> bool {
        let scale = self.scale;
        let side = CURSOR / scale as usize;
        let at = (at.0 * scale, at.1 * scale);
        let on = self.on;
        let Some(p) = &mut self.pointer else { return false };
        if !on {
            // Set again when the screen wakes.
            return true;
        }
        let image: Vec<u32> = match warm {
            Some(warm) => image.into_iter().map(|px| warm.apply(px)).collect(),
            None => image,
        };
        let mut ok = true;
        if p.at != at {
            ok = self.card.move_cursor(self.crtc, at).is_ok();
            p.at = at;
        }
        if ok && (!p.shown || p.image != image) {
            let pitch = p.buffer.pitch() as usize;
            if let Ok(mut map) = self.card.map_dumb_buffer(&mut p.buffer) {
                let whole = Rect { x: 0, y: 0, w: side as i32, h: side as i32 };
                copy(map.as_mut(), pitch, &image, side, scale as usize, whole, None);
            }
            ok = self.card.set_cursor2(self.crtc, Some(&p.buffer), (hot.0 * scale, hot.1 * scale)).is_ok()
                || self.card.set_cursor(self.crtc, Some(&p.buffer)).is_ok();
            (p.image, p.shown) = (image, true);
        }
        if !ok {
            let _ = self.card.set_cursor(self.crtc, None::<&DumbBuffer>);
            self.pointer = None;
        }
        ok
    }

    /// Take the pointer off the cursor plane: the desktop draws it for now.
    // The cursor ioctls the crate calls old are the simple ones; drivers that only do atomic
    // still answer them.
    #[allow(deprecated)]
    pub fn hide_pointer(&mut self) {
        if let Some(p) = self.pointer.as_mut().filter(|_| self.on) {
            if std::mem::take(&mut p.shown) {
                let _ = self.card.set_cursor(self.crtc, None::<&DumbBuffer>);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_of_pixels_copies_as_bytes() {
        let frame: Vec<u32> = (0..12).collect();
        let mut out = vec![0xAAu8; 20 * 3];
        copy(&mut out, 20, &frame, 4, 1, Rect { x: 1, y: 1, w: 2, h: 2 }, None);
        let at = |x: usize, y: usize| u32::from_le_bytes(out[y * 20 + x * 4..y * 20 + x * 4 + 4].try_into().unwrap());
        assert_eq!((at(1, 1), at(2, 1), at(1, 2), at(2, 2)), (5, 6, 9, 10));
        assert_eq!((at(0, 1), at(3, 1), at(1, 0)), (0xAAAAAAAA, 0xAAAAAAAA, 0xAAAAAAAA));
    }

    #[test]
    fn only_what_changed_is_copied() {
        let old = vec![0u32; 8 * 6];
        let mut new = old.clone();
        assert_eq!(changed(&old, &new, 8).map(|r| (r.x, r.y, r.w, r.h)), None);
        (new[8 + 5], new[3 * 8 + 2]) = (1, 2);
        let area = changed(&old, &new, 8).unwrap();
        assert_eq!((area.x, area.y, area.w, area.h), (2, 1, 4, 3));
        // Doubled, into a buffer with room to spare on each line.
        let mut out = vec![0xAAu8; 80 * 12];
        copy(&mut out, 80, &new, 8, 2, area, None);
        let at = |x: usize, y: usize| u32::from_le_bytes(out[y * 80 + x * 4..y * 80 + x * 4 + 4].try_into().unwrap());
        assert_eq!((at(10, 2), at(11, 3), at(4, 6)), (1, 1, 2));
        assert_eq!((at(3, 2), at(10, 1), at(12, 2)), (0xAAAAAAAA, 0xAAAAAAAA, 0xAAAAAAAA));
        let both = joined(Some(area), Rect { x: 0, y: 5, w: 1, h: 1 });
        assert_eq!((both.x, both.y, both.w, both.h), (0, 1, 6, 5));
    }
}
