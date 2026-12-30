//! The screen, through kernel mode setting with "dumb" buffers (no GPU needed). Frames are
//! written into the buffer not being shown and flipped to at the next refresh, and only the
//! part that changed is copied. The pointer goes on the display controller's cursor plane
//! where there is one, so that moving it draws nothing.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::time::{Duration, Instant};

use drm::buffer::{self, Buffer, DrmFourcc, DrmModifier, PlanarBuffer};
use drm::control::{self, connector, crtc, dumbbuffer::DumbBuffer, dumbbuffer::DumbMapping, framebuffer, ClipRect, Device as ControlDevice, FbCmd2Flags, PageFlipFlags};
use drm::Device;

use crate::light::Warm;
use crate::ui::Rect;

pub mod overlay;
mod view;
use view::View;

/// The scales offered, in percent.
pub const SCALES: [u32; 5] = [100, 125, 150, 175, 200];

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

/// Another monitor, showing the same picture.
struct Mirror {
    connector: connector::Handle,
    crtc: crtc::Handle,
    screen: Screen,
    size: (usize, usize),
}

struct Pointer {
    buffer: DumbBuffer,
    /// The picture in the buffer and where its corner is, to set only what changes.
    image: Vec<u32>,
    at: (i32, i32),
    shown: bool,
}

/// A linear single-plane DMA-BUF imported as a DRM GEM handle for overlay scanout.
struct DmabufPlanar {
    handle: buffer::Handle,
    size: (u32, u32),
    format: DrmFourcc,
    stride: u32,
    offset: u32,
}

impl PlanarBuffer for DmabufPlanar {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> DrmFourcc {
        self.format
    }
    fn modifier(&self) -> Option<DrmModifier> {
        None
    }
    fn pitches(&self) -> [u32; 4] {
        [self.stride, 0, 0, 0]
    }
    fn handles(&self) -> [Option<buffer::Handle>; 4] {
        [Some(self.handle), None, None, None]
    }
    fn offsets(&self) -> [u32; 4] {
        [self.offset, 0, 0, 0]
    }
}

/// Maximum time to wait for a pending DRM page flip before assuming the event was lost.
const FLIP_TIMEOUT: Duration = Duration::from_millis(100);
/// Consecutive transient `EBUSY` page-flip errors tolerated before disabling page flips.
const MAX_FLIP_BUSY: u8 = 8;

#[derive(Debug, PartialEq, Eq)]
enum FlipErrorAction {
    Retry,
    Disable,
}

fn classify_flip_error(raw_errno: Option<i32>, busy_streak: &mut u8) -> FlipErrorAction {
    if raw_errno == Some(libc::EBUSY) && *busy_streak < MAX_FLIP_BUSY {
        *busy_streak += 1;
        FlipErrorAction::Retry
    } else {
        FlipErrorAction::Disable
    }
}

pub struct Output {
    card: Card,
    screens: [Screen; 2],
    front: usize,
    /// A flip was asked for and has not happened yet.
    flipping: bool,
    /// When the in-flight page flip was submitted.
    flip_since: Option<Instant>,
    /// Consecutive transient `EBUSY` responses from `page_flip`.
    flip_busy: u8,
    /// False once the driver refused a flip: the shown buffer is then written directly.
    flips: bool,
    /// Force a full-screen upload on the next present (startup, modeset, DPMS wake, mirror).
    full_next: bool,
    warm: Option<u32>,
    pointer: Option<Pointer>,
    /// False while the monitor is powered down: nothing is drawn to it.
    on: bool,
    /// The size the desktop is drawn at: the mode, turned, divided by the scale.
    pub width: i32,
    pub height: i32,
    /// The panel's mode, the scale in percent and how far the picture is turned.
    mode: (i32, i32),
    percent: u32,
    pub turn: u32,
    mirrors: Vec<Mirror>,
    crtc: crtc::Handle,
    connector: connector::Handle,
    modes: Vec<control::Mode>,
    /// Whether the display controller tints the picture through its gamma table: not known
    /// until tried; false once it refused, and the filter is applied while copying again.
    gamma_hw: Option<bool>,
    overlay: Option<overlay::OverlayInfo>,
    /// Active imported DMA-BUF framebuffer + GEM handle currently displayed on `overlay`.
    overlay_fb: Option<(framebuffer::Handle, buffer::Handle)>,
    /// The filter the gamma tables hold now.
    gamma_for: Option<Warm>,
}

/// Clamp `r` to `[0, w) x [0, h)`, returning `None` if the intersection is empty.
pub fn clamp_rect(r: Rect, w: i32, h: i32) -> Option<Rect> {
    let x0 = r.x.clamp(0, w);
    let y0 = r.y.clamp(0, h);
    let x1 = r.x.saturating_add(r.w).clamp(0, w);
    let y1 = r.y.saturating_add(r.h).clamp(0, h);
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

pub fn joined(a: Option<Rect>, b: Rect) -> Rect {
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
        let overlay = overlay::find_overlay_plane(&card, crtc);
        Ok(Output { card, screens, front: 0, flipping: false, flip_since: None, flip_busy: 0, flips: true, full_next: true, warm: None, pointer, on: true, width: w as i32, height: h as i32, mode: (w as i32, h as i32), percent: 100, turn: 0, mirrors: Vec::new(), crtc, connector: con.handle(), modes: con.modes().to_vec(), gamma_hw: None, gamma_for: None, overlay, overlay_fb: None })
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

    /// Switch to the mode of that size (else the preferred one), draw `percent` as large
    /// and turned by `turn` degrees. True if anything changed.
    pub fn configure(&mut self, size: &str, percent: u32, turn: u32) -> bool {
        let mode = self.modes.iter().find(|m| format!("{}x{}", m.size().0, m.size().1) == size).or(self.modes.first()).copied();
        let Some(mode) = mode else { return false };
        let (w, h) = mode.size();
        let turn = if matches!(turn, 90 | 180 | 270) { turn } else { 0 };
        let (percent, logical) = desktop_size((w as i32, h as i32), percent, turn);
        if (self.width, self.height, self.percent, self.turn, self.mode) == (logical.0, logical.1, percent, turn, (w as i32, h as i32)) {
            return false;
        }
        self.clear_overlay();
        self.wait_flip();
        let size = (w as u32, h as u32);
        let (Ok(a), Ok(b)) = (Self::screen(&self.card, size), Self::screen(&self.card, size)) else { return false };
        if self.card.set_crtc(self.crtc, Some(a.fb), (0, 0), &[self.connector], Some(mode)).is_err() {
            for s in [a, b] {
                self.destroy(s);
            }
            return false;
        }
        for old in std::mem::replace(&mut self.screens, [a, b]) {
            self.destroy(old);
        }
        // The other monitors are set up anew, so that nothing of the old shape stays.
        for m in std::mem::take(&mut self.mirrors) {
            self.drop_mirror(m);
        }
        (self.front, self.full_next, self.on) = (0, true, true);
        // The cursor is set again for the new mode.
        if let Some(p) = &mut self.pointer {
            (p.image, p.at, p.shown) = (Vec::new(), (i32::MIN, 0), false);
        }
        (self.width, self.height, self.mode, self.percent, self.turn) = (logical.0, logical.1, (w as i32, h as i32), percent, turn);
        true
    }

    fn destroy(&self, s: Screen) {
        drop(s.map);
        let _ = self.card.destroy_framebuffer(s.fb);
        let _ = self.card.destroy_dumb_buffer(s.buffer);
    }

    fn drop_mirror(&self, m: Mirror) {
        let _ = self.card.set_crtc(m.crtc, None, (0, 0), &[], None);
        self.destroy(m.screen);
    }

    /// Show the picture on monitors plugged in, and forget those pulled out. True if
    /// anything changed.
    pub fn watch_mirrors(&mut self) -> bool {
        let Ok(res) = self.card.resource_handles() else { return false };
        let connected: Vec<connector::Info> = res
            .connectors()
            .iter()
            .filter(|&&c| c != self.connector)
            .filter_map(|&c| self.card.get_connector(c, false).ok())
            .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
            .collect();
        let mut changed = false;
        while let Some(i) = self.mirrors.iter().position(|m| !connected.iter().any(|c| c.handle() == m.connector)) {
            let gone = self.mirrors.remove(i);
            self.drop_mirror(gone);
            changed = true;
        }
        for con in connected {
            if self.mirrors.iter().any(|m| m.connector == con.handle()) {
                continue;
            }
            let taken: Vec<crtc::Handle> = self.mirrors.iter().map(|m| m.crtc).chain([self.crtc]).collect();
            let free = con
                .encoders()
                .iter()
                .filter_map(|&e| self.card.get_encoder(e).ok())
                .flat_map(|e| res.filter_crtcs(e.possible_crtcs()))
                .find(|c| !taken.contains(c));
            let Some(crtc) = free else { continue };
            let mode = con.modes()[0];
            let size = (mode.size().0 as u32, mode.size().1 as u32);
            let Ok(screen) = Self::screen(&self.card, size) else { continue };
            if self.card.set_crtc(crtc, self.on.then_some(screen.fb), (0, 0), &[con.handle()], Some(mode)).is_err() {
                self.destroy(screen);
                continue;
            }
            eprintln!("desk: showing the picture on a second monitor, {}x{}", size.0, size.1);
            self.mirrors.push(Mirror { connector: con.handle(), crtc, screen, size: (size.0 as usize, size.1 as usize) });
            // Draw everything again, for the new one too, and give it the tint.
            self.full_next = true;
            self.gamma_for = None;
            changed = true;
        }
        changed
    }

    /// Put the night light into the gamma tables of the display controllers, when they have
    /// one, and say which filter is left for the copy: none when the hardware does it.
    fn tint(&mut self, warm: Option<Warm>) -> Option<Warm> {
        if self.gamma_hw == Some(false) {
            return warm;
        }
        if self.gamma_hw.is_some() && warm == self.gamma_for {
            return None;
        }
        // The tables are left alone until the night light is wanted for the first time.
        if self.gamma_hw.is_none() && warm.is_none() {
            return None;
        }
        let crtcs: Vec<crtc::Handle> = [self.crtc].into_iter().chain(self.mirrors.iter().map(|m| m.crtc)).collect();
        let ok = crtcs.iter().all(|&c| {
            let len = self.card.get_crtc(c).map_or(0, |i| i.gamma_length() as usize);
            // A table of fewer than two entries is a controller without one.
            len >= 2 && {
                let [r, g, b] = warm.unwrap_or_else(|| Warm::new(0)).ramp(len);
                self.card.set_gamma(c, &r, &g, &b).is_ok()
            }
        });
        if ok {
            if self.gamma_hw.is_none() {
                eprintln!("desk: the night light goes through the display controller's gamma table");
            }
            (self.gamma_hw, self.gamma_for) = (Some(true), warm);
            return None;
        }
        // Do not leave half a tint behind: back to straight tables, and filter while copying.
        for &c in &crtcs {
            if let Some(len) = self.card.get_crtc(c).ok().map(|i| i.gamma_length() as usize).filter(|&l| l >= 2) {
                let [r, g, b] = Warm::new(0).ramp(len);
                let _ = self.card.set_gamma(c, &r, &g, &b);
            }
        }
        eprintln!("desk: no gamma table to tint the picture with: the night light is applied while drawing");
        (self.gamma_hw, self.gamma_for) = (Some(false), None);
        warm
    }

    /// Power the monitor down, or up again. The desktop keeps running either way; after
    /// waking, the next frame is written whole.
    pub fn set_power(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.clear_overlay();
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
            let size = self.mode;
            let mode = self.modes.iter().find(|m| (m.size().0 as i32, m.size().1 as i32) == size).copied();
            done |= self.card.set_crtc(self.crtc, Some(self.screens[self.front].fb), (0, 0), &[self.connector], mode).is_ok();
        }
        if !done {
            eprintln!("desk: the screen cannot be powered {}", if on { "up" } else { "down" });
            return;
        }
        self.on = on;
        // The other monitors go dark with it, and are set up again after.
        for m in std::mem::take(&mut self.mirrors) {
            self.drop_mirror(m);
        }
        if on {
            self.watch_mirrors();
        }
        self.full_next = true;
        self.gamma_for = None;
        if let Some(p) = &mut self.pointer {
            (p.image, p.at, p.shown) = (Vec::new(), (i32::MIN, 0), false);
        }
        eprintln!("desk: screen {}", if on { "on" } else { "off" });
    }

    /// Whether another monitor shows the picture.
    pub fn has_mirrors(&self) -> bool {
        !self.mirrors.is_empty()
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// DRM fd to watch in the main `poll()` loop while a page flip is in flight (Q-119).
    pub fn flip_fd(&self) -> Option<RawFd> {
        (self.flips && self.flipping).then(|| self.card.0.as_raw_fd())
    }

    /// True while a non-blocking page flip is still pending completion.
    pub fn is_flipping(&mut self) -> bool {
        if self.flipping && self.flip_since.is_some_and(|t| t.elapsed() >= FLIP_TIMEOUT) {
            // Drain any already-queued flip event before assuming the flip timed out.
            let mut fd = libc::pollfd { fd: self.card.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd with non-blocking timeout 0.
            if unsafe { libc::poll(&mut fd, 1, 0) } > 0 && (fd.revents & libc::POLLIN) != 0 {
                self.finish_flip();
            } else {
                self.flipping = false;
                self.flip_since = None;
            }
        }
        self.flipping
    }

    /// Maximum poll timeout while a flip is in flight so a lost event cannot stall forever.
    pub fn flip_wait_ms(&self) -> Option<i32> {
        if !self.flipping {
            return None;
        }
        let left = self.flip_since.map_or(0, |t| FLIP_TIMEOUT.saturating_sub(t.elapsed()).as_millis() as i32);
        Some(left.clamp(1, 100))
    }

    /// Drain DRM flip completion events when the main `poll()` loop reports `POLLIN` (Q-119).
    pub fn finish_flip(&mut self) {
        if let Ok(events) = self.card.receive_events() {
            for ev in events {
                if matches!(ev, control::Event::PageFlip(_)) {
                    self.flipping = false;
                    self.flip_since = None;
                    self.flip_busy = 0;
                }
            }
        } else {
            self.flipping = false;
            self.flip_since = None;
        }
    }

    /// Synchronous wait used only on modeset / DPMS power transitions.
    fn wait_flip(&mut self) {
        if std::mem::take(&mut self.flipping) {
            self.flip_since = None;
            let mut fd = libc::pollfd { fd: self.card.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut fd, 1, 100) } > 0 {
                let _ = self.card.receive_events().map(|events| events.count());
            }
        }
    }

    /// Tear down any active hardware overlay plane framebuffer (Q-114).
    pub fn clear_overlay(&mut self) {
        let Some((fb, bo)) = self.overlay_fb.take() else { return };
        if let Some(info) = &self.overlay {
            let _ = self.card.set_plane(info.plane, self.crtc, None, 0, (0, 0, 0, 0), (0, 0, 0, 0));
        }
        let _ = self.card.destroy_framebuffer(fb);
        let _ = self.card.close_buffer(bo);
    }

    /// Present a fullscreen linear DMA-BUF directly on the hardware overlay plane (Q-114).
    /// Returns `true` on success; on any failure cleans up and lets the caller fall back to
    /// software compositing.
    pub fn present_overlay(&mut self, fd: BorrowedFd<'_>, req: &overlay::ScanoutRequest) -> bool {
        if !self.on || self.turn != 0 || self.percent != 100 || !self.mirrors.is_empty() || self.gamma_hw == Some(false) {
            self.clear_overlay();
            return false;
        }
        let Some(info) = self.overlay.clone() else { return false };
        if overlay::can_scanout_fullscreen(req, &info).is_err() {
            self.clear_overlay();
            return false;
        }
        let fourcc = match req.fourcc {
            0x3432_5258 => DrmFourcc::Xrgb8888,
            0x3432_5241 => DrmFourcc::Argb8888,
            _ => return false,
        };
        let Ok(bo) = self.card.prime_fd_to_buffer(fd) else {
            self.clear_overlay();
            return false;
        };
        let planar = DmabufPlanar {
            handle: bo,
            size: (req.width, req.height),
            format: fourcc,
            stride: req.stride,
            offset: req.offset,
        };
        let Ok(fb) = self.card.add_planar_framebuffer(&planar, FbCmd2Flags::empty()) else {
            let _ = self.card.close_buffer(bo);
            self.clear_overlay();
            return false;
        };
        let dst = (0, 0, req.crtc_width, req.crtc_height);
        let src = (0, 0, req.width << 16, req.height << 16);
        if self.card.set_plane(info.plane, self.crtc, Some(fb), 0, dst, src).is_err() {
            let _ = self.card.destroy_framebuffer(fb);
            let _ = self.card.close_buffer(bo);
            self.clear_overlay();
            return false;
        }
        if let Some((old_fb, old_bo)) = self.overlay_fb.replace((fb, bo)) {
            let _ = self.card.destroy_framebuffer(old_fb);
            let _ = self.card.close_buffer(old_bo);
        }
        true
    }

    /// Put a finished frame (width x height pixels) on the screen.
    /// `damage` is an explicit dirty region in desktop coordinates (`None` = whole screen, Q-120).
    pub fn present(&mut self, frame: &[u32], damage: Option<Rect>, warm: Option<Warm>) {
        if !self.on {
            return;
        }
        self.clear_overlay();
        let warm = self.tint(warm);
        let (w, h) = (self.width as usize, self.height as usize);
        let tint = warm.map(|warm| warm.apply(0x00ff_ffff));
        let whole = Rect { x: 0, y: 0, w: self.width, h: self.height };
        let damage = if std::mem::take(&mut self.full_next) || tint != self.warm {
            whole
        } else {
            match damage {
                Some(r) => match clamp_rect(r, self.width, self.height) {
                    Some(c) => c,
                    None => return,
                },
                None => whole,
            }
        };
        self.warm = tint;
        for s in &mut self.screens {
            s.stale = Some(joined(s.stale, damage));
        }
        for m in &mut self.mirrors {
            let Some(map) = &mut m.screen.map else { continue };
            let view = View::fitted((w, h), self.turn, m.size);
            let pitch = m.screen.buffer.pitch() as usize;
            view.draw(map.as_mut(), pitch, frame, damage, warm);
            let a = view.cover(damage);
            let _ = self.card.dirty_framebuffer(m.screen.fb, &[ClipRect::new(a.x as u16, a.y as u16, (a.x + a.w) as u16, (a.y + a.h) as u16)]);
        }
        if self.flips {
            // Normally the main loop waits asynchronously via `flip_fd()`; fallback if called directly.
            if self.is_flipping() {
                self.wait_flip();
            }
            let back = 1 - self.front;
            self.write(back, frame, warm);
            match self.card.page_flip(self.crtc, self.screens[back].fb, PageFlipFlags::EVENT, None) {
                Ok(()) => {
                    self.front = back;
                    self.flipping = true;
                    self.flip_since = Some(Instant::now());
                    self.flip_busy = 0;
                    return;
                }
                Err(e) => {
                    let disable_err = match classify_flip_error(e.raw_os_error(), &mut self.flip_busy) {
                        FlipErrorAction::Retry => {
                            // A previous flip is still in flight in the kernel; drain it and retry once.
                            self.flipping = true;
                            self.wait_flip();
                            match self.card.page_flip(self.crtc, self.screens[back].fb, PageFlipFlags::EVENT, None) {
                                Ok(()) => {
                                    self.front = back;
                                    self.flipping = true;
                                    self.flip_since = Some(Instant::now());
                                    self.flip_busy = 0;
                                    return;
                                }
                                Err(e2) if e2.raw_os_error() == Some(libc::EBUSY) && self.flip_busy < MAX_FLIP_BUSY => {
                                    self.flipping = true;
                                    self.flip_since = Some(Instant::now());
                                    self.full_next = true;
                                    return;
                                }
                                Err(e2) => e2,
                            }
                        }
                        FlipErrorAction::Disable => e,
                    };
                    eprintln!("desk: no page flips on this screen ({}): drawing on the shown buffer", disable_err);
                    self.flips = false;
                    self.screens[self.front].stale = Some(whole);
                }
            }
        }
        let area = self.write(self.front, frame, warm);
        // Virtual screens only repaint what they are told has changed.
        if let Some(a) = area {
            let a = self.view().cover(a);
            let _ = self.card.dirty_framebuffer(self.screens[self.front].fb, &[ClipRect::new(a.x as u16, a.y as u16, (a.x + a.w) as u16, (a.y + a.h) as u16)]);
        }
    }

    /// Bring a buffer up to `frame` for its stale area; returns what was written.
    fn write(&mut self, which: usize, frame: &[u32], warm: Option<Warm>) -> Option<Rect> {
        let view = self.view();
        let screen = &mut self.screens[which];
        let area = screen.stale.take()?;
        let pitch = screen.buffer.pitch() as usize;
        if let Some(map) = &mut screen.map {
            // Unturned at a whole size, rows are copied as they are.
            match view.plain() {
                Some(k) => copy(map.as_mut(), pitch, frame, view.frame.0, k, area, warm),
                None => view.draw(map.as_mut(), pitch, frame, area, warm),
            }
        }
        Some(area)
    }

    /// The side of the pointer's picture in desktop pixels, when the screen has a cursor
    /// plane that has not failed.
    pub fn pointer_side(&self) -> Option<i32> {
        // The plane shows the picture as it is: not when turned or at a scale between.
        let plain = self.turn == 0 && self.percent % 100 == 0;
        self.pointer.as_ref().filter(|_| plain).map(|_| CURSOR as i32 * 100 / self.percent as i32)
    }


    /// Return the probed hardware overlay plane metadata for this CRTC, if available.
    pub fn overlay(&self) -> Option<&overlay::OverlayInfo> {
        self.overlay.as_ref()
    }

    /// Check whether a fullscreen linear DMA-BUF satisfies this CRTC's overlay plane requirements.
    pub fn can_overlay_scanout(&self, req: &overlay::ScanoutRequest) -> bool {
        self.overlay
            .as_ref()
            .is_some_and(|info| overlay::can_scanout_fullscreen(req, info).is_ok())
    }

    /// How the desktop's frame lies on the panel.
    fn view(&self) -> View {
        let frame = (self.width as usize, self.height as usize);
        View { frame, dst: Rect { x: 0, y: 0, w: self.mode.0, h: self.mode.1 }, turn: self.turn }
    }

    /// Show the pointer's picture (ARGB, `pointer_side` square) with its corner at a point of
    /// the desktop. False when the driver will not have it: it is then not asked again.
    // The cursor ioctls the crate calls old are the simple ones; drivers that only do atomic
    // still answer them.
    #[allow(deprecated)]
    pub fn pointer(&mut self, image: Vec<u32>, hot: (i32, i32), at: (i32, i32), warm: Option<Warm>) -> bool {
        // The gamma table tints the pointer plane too.
        let warm = if self.gamma_hw == Some(true) { None } else { warm };
        let scale = (self.percent / 100).max(1) as i32;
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

/// The desktop's size on a panel of `mode`: turned, then divided by the scale, which is
/// given up where too little room would be left for the windows and the panel.
fn desktop_size(mode: (i32, i32), percent: u32, turn: u32) -> (u32, (i32, i32)) {
    let turned = if turn % 180 == 90 { (mode.1, mode.0) } else { mode };
    let at = |p: u32| (turned.0 * 100 / p as i32, turned.1 * 100 / p as i32);
    let size = at(percent.max(1));
    if SCALES.contains(&percent) && size.0.max(size.1) >= 800 && size.0.min(size.1) >= 450 {
        (percent, size)
    } else {
        (100, turned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_is_given_up_where_there_is_too_little_room() {
        assert_eq!(desktop_size((1920, 1200), 150, 0), (150, (1280, 800)));
        assert_eq!(desktop_size((1920, 1200), 200, 90), (200, (600, 960)));
        assert_eq!(desktop_size((1280, 800), 200, 0), (100, (1280, 800)));
        assert_eq!(desktop_size((1920, 1080), 130, 270), (100, (1080, 1920)));
    }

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
    fn explicit_damage_rect_is_clamped_joined_and_copied() {
        let mut new = vec![0u32; 8 * 6];
        (new[8 + 5], new[3 * 8 + 2]) = (1, 2);
        // Clamp out-of-bounds damage to the screen rectangle.
        let area = clamp_rect(Rect { x: 2, y: 1, w: 4, h: 3 }, 8, 6).unwrap();
        assert_eq!((area.x, area.y, area.w, area.h), (2, 1, 4, 3));
        assert!(clamp_rect(Rect { x: 10, y: 0, w: 2, h: 2 }, 8, 6).is_none());
        let clipped = clamp_rect(Rect { x: -2, y: -1, w: 4, h: 3 }, 8, 6).unwrap();
        assert_eq!((clipped.x, clipped.y, clipped.w, clipped.h), (0, 0, 2, 2));
        // Doubled, into a buffer with room to spare on each line.
        let mut out = vec![0xAAu8; 80 * 12];
        copy(&mut out, 80, &new, 8, 2, area, None);
        let at = |x: usize, y: usize| u32::from_le_bytes(out[y * 80 + x * 4..y * 80 + x * 4 + 4].try_into().unwrap());
        assert_eq!((at(10, 2), at(11, 3), at(4, 6)), (1, 1, 2));
        assert_eq!((at(3, 2), at(10, 1), at(12, 2)), (0xAAAAAAAA, 0xAAAAAAAA, 0xAAAAAAAA));
        let both = joined(Some(area), Rect { x: 0, y: 5, w: 1, h: 1 });
        assert_eq!((both.x, both.y, both.w, both.h), (0, 1, 6, 5));
    }

    #[test]
    fn transient_ebusy_retries_before_disabling_page_flips() {
        let mut streak = 0;
        for i in 1..=MAX_FLIP_BUSY {
            assert_eq!(classify_flip_error(Some(libc::EBUSY), &mut streak), FlipErrorAction::Retry);
            assert_eq!(streak, i);
        }
        assert_eq!(classify_flip_error(Some(libc::EBUSY), &mut streak), FlipErrorAction::Disable);
        let mut other = 0;
        assert_eq!(classify_flip_error(Some(libc::ENOTSUP), &mut other), FlipErrorAction::Disable);
        assert_eq!(classify_flip_error(None, &mut other), FlipErrorAction::Disable);
    }
}
