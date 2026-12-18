//! What is behind the windows: the built-in MooLux wallpaper, a plain colour, or a picture
//! of the user's. `background=` in `desk.conf` names it.
//!
//! The desktop runs as root, so it does not open the user's picture itself: `desk wallpaper`,
//! started as the user, decodes and scales it and writes the pixels back.

use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use moolux_picture::Picture;

use crate::canvas::{mix, Canvas};
use crate::session::Session;
use crate::settings::BACKGROUNDS;

/// The name of the built-in wallpaper, and what is shown when nothing else is chosen.
pub const BUILT_IN: &str = "MooLux";
/// The largest picture file taken.
const MAX_FILE: u64 = 32 << 20;

#[derive(Clone, PartialEq, Debug)]
pub enum Choice {
    BuiltIn,
    Colour(u32),
    File(String),
}

impl Choice {
    pub fn parse(value: &str) -> Choice {
        match value {
            v if v.starts_with('/') => Choice::File(v.into()),
            v => BACKGROUNDS.iter().find(|b| b.0 == v).map_or(Choice::BuiltIn, |b| Choice::Colour(b.1)),
        }
    }
}

/// The wallpaper as last made, so that it is made once and then only copied.
#[derive(Default)]
pub struct Backdrop {
    key: Option<(Choice, i32, i32)>,
    px: Vec<u32>,
    /// The same, blurred: what is seen through a panel.
    frost: Vec<u32>,
    /// The accent that goes with the picture, and whether it is news.
    tint: Option<u32>,
    fresh: bool,
    /// The helper at work on a picture; the built-in one is shown meanwhile.
    loading: Option<Receiver<Option<Vec<u32>>>>,
}

impl Backdrop {
    /// Whether a picture asked for has arrived (the screen is to be drawn again).
    pub fn poll(&mut self) -> bool {
        let Some(from) = &self.loading else { return false };
        match from.try_recv() {
            Err(TryRecvError::Empty) => false,
            result => {
                self.loading = None;
                match result.ok().flatten() {
                    Some(px) => {
                        self.px = px;
                        self.frost = frosted(&self.px, self.key.as_ref().map_or(0, |k| k.1));
                        self.look_at();
                        true
                    }
                    None => false,
                }
            }
        }
    }

    /// Fill the whole of `c` with the wallpaper chosen. Without somebody logged in there is
    /// nobody to open a picture file as, and the built-in one is shown.
    pub fn draw(&mut self, c: &mut Canvas, choice: Choice, session: Option<&Session>) {
        let choice = match (choice, session) {
            (Choice::File(_), None) => Choice::BuiltIn,
            (choice, _) => choice,
        };
        let key = (choice, c.w, c.h);
        if self.key.as_ref() != Some(&key) {
            self.loading = None;
            self.px = match &key.0 {
                Choice::Colour(base) => gradient(*base, c.w, c.h),
                Choice::BuiltIn => built_in(c.w, c.h),
                Choice::File(path) => {
                    self.loading = session.map(|s| load(s, path, c.w, c.h));
                    built_in(c.w, c.h)
                }
            };
            self.frost = frosted(&self.px, key.1);
            self.key = Some(key);
            // While a picture is on its way the accent of the last one stays.
            if self.loading.is_none() {
                self.look_at();
            }
        }
        if self.px.len() == c.px.len() {
            c.px.copy_from_slice(&self.px);
        }
    }

    fn look_at(&mut self) {
        self.tint = crate::theme::from_picture(&self.px);
        self.fresh = true;
    }

    /// The setting `accent=` that goes with the wallpaper shown.
    pub fn accent(&self) -> String {
        self.tint.map_or_else(|| "auto".into(), |c| format!("auto:{c:06x}"))
    }

    /// True once after another wallpaper has been looked at.
    pub fn take_fresh(&mut self) -> bool {
        std::mem::take(&mut self.fresh)
    }

    /// A pane of frosted glass over the wallpaper: the blurred picture under `colour` at
    /// `alpha`. Without a wallpaper of this size the colour is laid on alone.
    /// `round` leaves that much of each corner as it was.
    pub fn glass(&self, c: &mut Canvas, r: crate::ui::Rect, round: i32, colour: u32, alpha: u32) {
        let colour = crate::theme::map(colour);
        let seen = self.frost.len() == c.px.len();
        for y in r.y.max(0)..(r.y + r.h).min(c.h) {
            for x in r.x.max(0)..(r.x + r.w).min(c.w) {
                let (dx, dy) = ((round - (x - r.x).min(r.x + r.w - 1 - x)).max(0), (round - (y - r.y).min(r.y + r.h - 1 - y)).max(0));
                if dx * dx + dy * dy > round * round {
                    continue;
                }
                let at = (y * c.w + x) as usize;
                c.px[at] = if seen { mix(self.frost[at], colour, alpha) } else { colour };
            }
        }
    }
}

fn frosted(px: &[u32], w: i32) -> Vec<u32> {
    let mut out = px.to_vec();
    crate::canvas::blur(&mut out, w.max(0) as usize, 14);
    out
}

/// Ask a helper of the user's for the picture's pixels.
fn load(session: &Session, path: &str, w: i32, h: i32) -> Receiver<Option<Vec<u32>>> {
    let (to, from) = mpsc::channel();
    let child = session.command(&["wallpaper", path, &w.to_string(), &h.to_string()]).stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
    if let Ok(mut child) = child {
        let size = w as usize * h as usize * 4;
        std::thread::spawn(move || {
            let mut data = Vec::new();
            // Never more than one screen of pixels, whatever the helper sends.
            let read = child.stdout.take().is_some_and(|out| out.take(size as u64 + 1).read_to_end(&mut data).is_ok());
            let _ = child.kill();
            let _ = child.wait();
            let px = (read && data.len() == size).then(|| data.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect());
            let _ = to.send(px);
        });
    }
    from
}

/// `desk wallpaper PATH WIDTH HEIGHT`: the picture, filling that size, as pixels on stdout.
pub fn helper(args: &[String]) -> Result<(), String> {
    let usage = || "usage: desk wallpaper PATH WIDTH HEIGHT".to_string();
    let [path, w, h] = args else { return Err(usage()) };
    let size = |v: &String| v.parse::<usize>().ok().filter(|n| (1..=8192).contains(n)).ok_or_else(usage);
    let (w, h) = (size(w)?, size(h)?);
    let file = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !file.is_file() || file.len() > MAX_FILE {
        return Err("not a picture file of a usable size".into());
    }
    let px = cover(&moolux_picture::decode(path)?, w, h);
    let data: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    std::io::stdout().write_all(&data).map_err(|e| e.to_string())
}

/// The picture scaled to fill `w` x `h`, the middle of it kept when the shapes differ.
pub fn cover(p: &Picture, w: usize, h: usize) -> Vec<u32> {
    let scale = (w as f64 / p.width as f64).max(h as f64 / p.height as f64);
    let box_of = |side: usize| (side as f64 * scale).ceil() as usize + 1;
    let (bw, bh) = (box_of(p.width), box_of(p.height));
    let mut f = moolux_picture::fit(p, bw, bh);
    // `fit` enlarges at most four times at once: a small picture takes several goes.
    for _ in 0..8 {
        if f.width >= w && f.height >= h {
            break;
        }
        f = moolux_picture::fit(&f, bw, bh);
    }
    let mut out = vec![0u32; w * h];
    let (left, top) = ((f.width as isize - w as isize) / 2, (f.height as isize - h as isize) / 2);
    for y in 0..h {
        let fy = y as isize + top;
        if fy < 0 || fy >= f.height as isize {
            continue;
        }
        for x in 0..w {
            let fx = x as isize + left;
            if fx >= 0 && fx < f.width as isize {
                let at = (fy as usize * f.width + fx as usize) * 3;
                out[y * w + x] = (f.rgb[at] as u32) << 16 | (f.rgb[at + 1] as u32) << 8 | f.rgb[at + 2] as u32;
            }
        }
    }
    out
}

/// A plain colour as a quiet vertical gradient, darker at the top.
fn gradient(base: u32, w: i32, h: i32) -> Vec<u32> {
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let t = 70 + (y * 70 / h.max(1)) as u32;
        let lift = |shift: u32| ((((base >> shift) & 255) * t / 100).min(255)) << shift;
        px.resize(px.len() + w as usize, lift(16) | lift(8) | lift(0));
    }
    px
}

/// The MooLux wallpaper, drawn for the screen's size: an evening sky, a crescent moon and
/// three ranges of hills.
const BUILT_IN_PNG: &[u8] = include_bytes!("../assets/moolux-wallpaper.png");

fn built_in(w: i32, h: i32) -> Vec<u32> {
    if w > 0 && h > 0 {
        if let Ok(pic) = moolux_picture::decode_bytes(BUILT_IN_PNG) {
            return cover(&pic, w as usize, h as usize);
        }
    }
    let mut px = vec![0u32; (w * h).max(0) as usize];
    let (fw, fh) = (w.max(1) as f32, h.max(1) as f32);
    for y in 0..h {
        let sky = mix(0x101a1c, 0x3a5644, (y * 255 / h.max(1)) as u32);
        px[(y * w) as usize..((y + 1) * w) as usize].fill(sky);
    }
    // The crescent: one disc with another taken out of it.
    let r = fh * 0.075;
    let (mx, my) = (fw * 0.78, fh * 0.2);
    let cover_of = |x: f32, y: f32, cx: f32, cy: f32| (r + 0.5 - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()).clamp(0.0, 1.0);
    for y in ((my - r) as i32 - 1).max(0)..((my + r) as i32 + 2).min(h) {
        for x in ((mx - r) as i32 - 1).max(0)..((mx + r) as i32 + 2).min(w) {
            let a = cover_of(x as f32, y as f32, mx, my) * (1.0 - cover_of(x as f32, y as f32, mx - r * 0.55, my - r * 0.3));
            let at = (y * w + x) as usize;
            px[at] = mix(px[at], 0xe4ecd0, (a * 255.0) as u32);
        }
    }
    // Height of each range (share of the screen), its swell, where the swell starts, colour.
    for (level, swell, start, colour) in [(0.66, 0.07, 0.6, 0x2c4536), (0.76, 0.06, 3.4, 0x223829), (0.87, 0.045, 1.9, 0x172a1e)] {
        for x in 0..w {
            let at = x as f32 / fw * std::f32::consts::TAU;
            let top = fh * (level - swell * ((at * 1.3 + start).sin() * 0.75 + (at * 3.1 + start * 2.0).sin() * 0.25));
            let first = (top as i32).clamp(0, h);
            if first < h {
                let i = (first * w + x) as usize;
                px[i] = mix(px[i], colour, ((1.0 - top.fract()) * 255.0) as u32);
            }
            for y in first + 1..h {
                px[(y * w + x) as usize] = colour;
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_names_the_wallpaper() {
        assert_eq!(Choice::parse(""), Choice::BuiltIn);
        assert_eq!(Choice::parse(BUILT_IN), Choice::BuiltIn);
        assert_eq!(Choice::parse("Blue"), Choice::Colour(0x1d2b3a));
        assert_eq!(Choice::parse("/root/a b.png"), Choice::File("/root/a b.png".into()));
        assert_eq!(Choice::parse("relative.png"), Choice::BuiltIn);
    }

    #[test]
    fn a_picture_fills_the_screen_from_its_middle() {
        // Left half red, right half blue, twice as wide as high.
        let rgb = (0..8 * 4).flat_map(|i| if i % 8 < 4 { [255, 0, 0] } else { [0, 0, 255] }).collect();
        let p = Picture { width: 8, height: 4, rgb };
        let px = cover(&p, 8, 8);
        assert_eq!(px.len(), 64);
        for row in px.chunks_exact(8) {
            assert_eq!((row[0], row[7]), (0xff0000, 0x0000ff));
        }
        // Even a tiny one is enlarged until it fills the screen.
        let px = cover(&Picture { width: 1, height: 1, rgb: vec![255; 3] }, 64, 48);
        assert!(px.iter().all(|&p| p == 0xffffff));
    }

    #[test]
    fn the_built_in_wallpaper_fits_any_screen() {
        for (w, h) in [(640, 480), (1920, 1080), (3, 2)] {
            let px = built_in(w, h);
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().all(|&p| p != 0 && p <= 0xffffff));
        }
    }
}
