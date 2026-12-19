//! A rectangle of XRGB pixels and the little drawing the desktop needs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use noto_sans_mono_bitmap::{get_raster, get_raster_width, FontWeight, RasterHeight};

use crate::unicode::char_width;

pub const GLYPH_H: i32 = 16;

pub fn glyph_w() -> i32 {
    get_raster_width(FontWeight::Regular, RasterHeight::Size16) as i32
}

fn raster_height(zoom: i32) -> Option<RasterHeight> {
    match zoom {
        100 => Some(RasterHeight::Size16),
        125 => Some(RasterHeight::Size20),
        150 => Some(RasterHeight::Size24),
        200 => Some(RasterHeight::Size32),
        _ => None,
    }
}

/// Exact character cell size for a terminal zoom percentage (matching native bitmap sizes).
pub fn cell_size(zoom: i32) -> (i32, i32) {
    match raster_height(zoom) {
        Some(h) => (get_raster_width(FontWeight::Regular, h) as i32, h.val() as i32),
        None => ((glyph_w() * zoom + 50) / 100, (GLYPH_H * zoom + 50) / 100),
    }
}

pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
}

impl Canvas<'_> {
    /// What is in a rectangle (cut to the canvas), row after row.
    pub fn copy_rect(&self, x: i32, y: i32, w: i32, h: i32) -> Vec<u32> {
        let (x0, x1, y0, y1) = (x.max(0), (x + w).min(self.w), y.max(0), (y + h).min(self.h));
        let mut out = Vec::with_capacity(((x1 - x0).max(0) * (y1 - y0).max(0)) as usize);
        for row in y0..y1 {
            out.extend_from_slice(&self.px[(row * self.w + x0) as usize..(row * self.w + x1.max(x0)) as usize]);
        }
        out
    }

    /// What `copy_rect` took, shown through what has been drawn since: `alpha` (0 to 255) of
    /// the new picture over the old, for fading something in.
    pub fn fade_rect(&mut self, x: i32, y: i32, w: i32, h: i32, before: &[u32], alpha: u32) {
        let (x0, x1, y0, y1) = (x.max(0), (x + w).min(self.w), y.max(0), (y + h).min(self.h));
        let width = (x1 - x0).max(0) as usize;
        for (n, row) in (y0..y1).enumerate() {
            let at = (row * self.w + x0) as usize;
            for (px, old) in self.px[at..at + width].iter_mut().zip(&before[n * width..(n + 1) * width]) {
                *px = mix(*old, *px, alpha.min(255));
            }
        }
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, colour: u32) {
        let colour = crate::theme::map(colour);
        let (x0, x1) = (x.clamp(0, self.w), (x + w).clamp(0, self.w));
        for row in y.clamp(0, self.h)..(y + h).clamp(0, self.h) {
            self.px[(row * self.w + x0) as usize..(row * self.w + x1) as usize].fill(colour);
        }
    }

    /// Copy a picture (`sw` pixels wide) with its top left corner at (x, y).
    pub fn blit(&mut self, x: i32, y: i32, src: &[u32], sw: i32, sh: i32) {
        let (x0, x1) = (x.max(0), (x + sw).min(self.w));
        if x1 <= x0 {
            return;
        }
        for row in y.max(0)..(y + sh).min(self.h) {
            let from = ((row - y) * sw + (x0 - x)) as usize;
            let to = (row * self.w + x0) as usize;
            let n = (x1 - x0) as usize;
            self.px[to..to + n].copy_from_slice(&src[from..from + n]);
        }
    }

    /// Draw one character with its top left corner at (x, y). Wide characters (CJK,
    /// emoji) take two cells.
    pub fn glyph(&mut self, x: i32, y: i32, c: char, fg: u32, bold: bool) {
        self.glyph_cells(x, y, c, fg, bold, char_width(c).max(1) as i32);
    }

    /// Draw a native-resolution bitmap glyph at `zoom`% (100/125/150/200) without blurry upscaling.
    /// Returns `true` if a native glyph was drawn, `false` if the caller should fall back to scaling.
    pub fn glyph_zoom(&mut self, x: i32, y: i32, c: char, fg: u32, bold: bool, zoom: i32) -> bool {
        let Some(h) = raster_height(zoom) else { return false };
        let weight = if bold { FontWeight::Bold } else { FontWeight::Regular };
        let Some(r) = get_raster(c, weight, h) else { return false };
        for (dy, line) in r.raster().iter().enumerate() {
            self.blend_row_stripes(x, y + dy as i32, fg, line);
        }
        true
    }

    /// One row of a bitmap glyph with the edges made finer than the pixels (see `row_stripes`).
    fn blend_row_stripes(&mut self, x: i32, y: i32, fg: u32, line: &[u8]) {
        for (k, a) in row_stripes(line).into_iter().enumerate() {
            self.blend_stripes(x - 1 + k as i32, y, fg, a);
        }
    }

    /// As `glyph`, in `cells` cells: a terminal gives a wide character one cell
    /// when its right half has been written over.
    pub fn glyph_cells(&mut self, x: i32, y: i32, c: char, fg: u32, bold: bool, cells: i32) {
        if self.line_art(x, y, c, fg) {
            return;
        }
        let weight = if bold { FontWeight::Bold } else { FontWeight::Regular };
        if let Some(r) = get_raster(c, weight, RasterHeight::Size16) {
            for (dy, line) in r.raster().iter().enumerate() {
                self.blend_row_stripes(x, y + dy as i32, fg, line);
            }
            return;
        }
        if let Some(i) = extra_glyph(c) {
            // These have no bold drawing; a second copy one pixel over stands in.
            for shift in 0..=bold as i32 {
                for p in 0..GLYPH_H * 7 {
                    let byte = EXTRA[extra_offset(i) + p as usize / 2];
                    let a = if p % 2 == 0 { byte >> 4 } else { byte & 15 } as u32 * 17;
                    self.blend(x + shift + p % 7, y + p / 7, fg, a);
                }
            }
            return;
        }
        // Marks that command line programs use, not in any font here: the nearest plain character.
        let near = match c {
            '❯' | '›' | '▶' | '►' | '▸' | '➜' | '→' => '>',
            '❮' | '‹' | '◀' | '◂' | '←' => '<',
            '•' | '●' | '◉' | '⏺' | '∙' => '*',
            '✓' | '✔' | '↓' => 'v',
            '↑' => '^',
            '✗' | '✘' | '✕' => 'x',
            '…' => '~',
            _ => return self.missing(x, y, fg, cells),
        };
        self.glyph_cells(x, y, near, fg, bold, 1);
    }

    /// A character no font here has (CJK, emoji, rare scripts): a hollow box as wide
    /// as the character, so the text around it keeps its place.
    fn missing(&mut self, x: i32, y: i32, fg: u32, cells: i32) {
        let colour = mix(fg, 0, 96);
        let (w, top, bottom) = (cells * glyph_w() - 2, y + 3, y + GLYPH_H - 3);
        self.fill(x + 1, top, w, 1, colour);
        self.fill(x + 1, bottom - 1, w, 1, colour);
        self.fill(x + 1, top, 1, bottom - top, colour);
        self.fill(x + w, top, 1, bottom - top, colour);
    }

    /// The font has no box drawing, block or braille characters, which mc, top and
    /// graphs use; draw them so that they join up from cell to cell.
    fn line_art(&mut self, x: i32, y: i32, c: char, fg: u32) -> bool {
        let (w, h) = (glyph_w(), GLYPH_H);
        let u = c as u32;
        match c {
            '░' | '▒' | '▓' => {
                // A dot pattern, denser for each step.
                let keep = match c {
                    '░' => 1,
                    '▒' => 2,
                    _ => 3,
                };
                for dy in 0..h {
                    for dx in 0..w {
                        if (dx + dy * 3) % 4 < keep {
                            self.blend(x + dx, y + dy, fg, 255);
                        }
                    }
                }
            }
            // Lower eighths, then left eighths.
            '\u{2581}'..='\u{2588}' => {
                let n = (u - 0x2580) as i32;
                self.fill(x, y + h - h * n / 8, w, h * n / 8, fg);
            }
            '\u{2589}'..='\u{258f}' => {
                let n = (0x2590 - u) as i32;
                self.fill(x, y, (w * n + 4) / 8, h, fg);
            }
            '▀' => self.fill(x, y, w, h / 2, fg),
            '▐' => self.fill(x + w / 2, y, w - w / 2, h, fg),
            '▔' => self.fill(x, y, w, h / 8, fg),
            '▕' => self.fill(x + w - w / 8 - 1, y, w / 8 + 1, h, fg),
            // Quadrants: which of upper left, upper right, lower left, lower right are lit.
            '\u{2596}'..='\u{259f}' => {
                let bits = [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111][(u - 0x2596) as usize];
                let (hw, hh) = (w / 2, h / 2);
                for (i, (qx, qy, qw, qh)) in [(0, 0, hw, hh), (hw, 0, w - hw, hh), (0, hh, hw, h - hh), (hw, hh, w - hw, h - hh)].into_iter().enumerate() {
                    if bits & (8 >> i) != 0 {
                        self.fill(x + qx, y + qy, qw, qh, fg);
                    }
                }
            }
            // Braille: eight dots, two columns of four; bit n is dot n+1.
            '\u{2800}'..='\u{28ff}' => {
                let bits = u - 0x2800;
                const DOTS: [(i32, i32); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
                for (i, (col, row)) in DOTS.iter().enumerate() {
                    if bits & (1 << i) != 0 {
                        self.fill(x + 1 + col * 3, y + 2 + row * 4, 2, 2, fg);
                    }
                }
            }
            _ => {
                let Some(sides) = box_sides(c) else { return false };
                let (mx, my) = (x + w / 2, y + h / 2);
                if sides & 1 != 0 {
                    self.fill(mx, y, 1, h / 2 + 1, fg);
                }
                if sides & 2 != 0 {
                    self.fill(mx, my, 1, h - h / 2, fg);
                }
                if sides & 4 != 0 {
                    self.fill(x, my, w / 2 + 1, 1, fg);
                }
                if sides & 8 != 0 {
                    self.fill(mx, my, w - w / 2, 1, fg);
                }
            }
        }
        true
    }

    /// Draw a line of interface text in the proportional font. A combining accent is
    /// joined to the letter before it where Unicode has the pair as one character
    /// (decomposed "café" from a Mac), and left out where it has not. Characters the font
    /// has not (CJK, box drawing) are drawn as `mono` draws them.
    pub fn text(&mut self, mut x: i32, y: i32, text: &str, colour: u32) {
        let fg = crate::theme::map(colour);
        for c in composed(text) {
            match ui_glyph(c) {
                Some(g) => {
                    let (left, top) = (x + g.left, y + BASELINE - g.bottom - g.h);
                    // Three coverage values per pixel: red, green and blue stripes of the screen.
                    for (i, rgb) in g.cover.chunks_exact(3).enumerate() {
                        self.blend_stripes(left + i as i32 % g.w, top + i as i32 / g.w, fg, [rgb[0] as u32, rgb[1] as u32, rgb[2] as u32]);
                    }
                    x += g.advance;
                }
                None => {
                    self.glyph(x, y, c, fg, false);
                    x += char_width(c) as i32 * glyph_w();
                }
            }
        }
    }

    /// As `text`, every character in a cell of the same width: for columns lined up with
    /// spaces, logs and files being edited.
    pub fn mono(&mut self, mut x: i32, y: i32, text: &str, colour: u32) {
        let fg = crate::theme::map(colour);
        for c in composed(text) {
            self.glyph(x, y, c, fg, false);
            x += char_width(c) as i32 * glyph_w();
        }
    }
}

/// Width in pixels of a line drawn by `Canvas::text`.
pub fn text_width(text: &str) -> i32 {
    composed(text).map(|c| ui_glyph(c).map_or_else(|| char_width(c) as i32 * glyph_w(), |g| g.advance)).sum()
}

/// Width in pixels of a line drawn by `Canvas::mono`.
pub fn mono_width(text: &str) -> i32 {
    composed(text).map(|c| char_width(c) as i32).sum::<i32>() * glyph_w()
}

/// The interface font: DejaVu Sans (assets/ui-font.LICENSE).
static UI_FONT: &[u8] = include_bytes!("../assets/ui-font.ttf");
const UI_SIZE: f32 = 13.0;
/// How far below the top of a line of text the letters stand.
const BASELINE: i32 = 12;

/// One character of the interface font, drawn once and kept.
struct Glyph {
    advance: i32,
    left: i32,
    bottom: i32,
    w: i32,
    h: i32,
    /// Coverage of each pixel's red, green and blue stripe, three bytes a pixel.
    cover: Vec<u8>,
}

fn ui_glyph(c: char) -> Option<Rc<Glyph>> {
    thread_local! {
        static DRAWN: RefCell<HashMap<char, Option<Rc<Glyph>>>> = RefCell::new(HashMap::new());
    }
    static FONT: OnceLock<Option<fontdue::Font>> = OnceLock::new();
    // Box drawing, blocks and braille must join from cell to cell.
    if matches!(c, '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}') {
        return None;
    }
    DRAWN.with(|drawn| {
        drawn
            .borrow_mut()
            .entry(c)
            .or_insert_with(|| {
                let font = FONT.get_or_init(|| fontdue::Font::from_bytes(UI_FONT, fontdue::FontSettings::default()).ok()).as_ref()?;
                // Control characters are drawn as one blank.
                let c = if c.is_control() { ' ' } else { c };
                if font.lookup_glyph_index(c) == 0 {
                    return None;
                }
                let (m, cover) = font.rasterize_subpixel(c, UI_SIZE);
                Some(Rc::new(Glyph { advance: m.advance_width.round() as i32, left: m.xmin, bottom: m.ymin, w: m.width as i32, h: m.height as i32, cover }))
            })
            .clone()
    })
}

/// `text` with letter + accent pairs composed and other zero-width characters dropped.
fn composed(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || loop {
        let mut c = chars.next()?;
        if char_width(c) == 0 && !c.is_control() {
            continue;
        }
        while let Some(&m) = chars.peek().filter(|&&m| char_width(m) == 0 && !m.is_control()) {
            chars.next();
            c = compose(c, m).unwrap_or(c);
        }
        return Some(c);
    })
}

mod table {
    include!("compose_table.rs");
}

/// The single character for `base` followed by the combining mark `mark`, if any.
pub fn compose(base: char, mark: char) -> Option<char> {
    let key = (u16::try_from(base as u32).ok()?, u16::try_from(mark as u32).ok()?);
    let i = table::COMPOSE.binary_search_by(|e| (e.0, e.1).cmp(&key)).ok()?;
    char::from_u32(table::COMPOSE[i].2 as u32)
}

/// Glyphs the font crate lacks (Greek, Cyrillic, symbols...), made by
/// scripts/gen-glyphs.py: a count, the code points, then 7x16 pixels at 4 bits each.
static EXTRA: &[u8] = include_bytes!("../assets/glyphs.bin");

fn extra_count() -> usize {
    u16::from_le_bytes([EXTRA[0], EXTRA[1]]) as usize
}

fn extra_offset(i: usize) -> usize {
    2 + 4 * extra_count() + i * GLYPH_H as usize * 7 / 2
}

fn extra_glyph(c: char) -> Option<usize> {
    let at = |i: usize| u32::from_le_bytes(EXTRA[2 + 4 * i..6 + 4 * i].try_into().unwrap_or_default());
    let (mut lo, mut hi) = (0, extra_count());
    while lo < hi {
        let mid = (lo + hi) / 2;
        match at(mid).cmp(&(c as u32)) {
            std::cmp::Ordering::Equal => return Some(mid),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

impl Canvas<'_> {
    /// A rectangle with rounded corners of radius `r`, edges smoothed.
    pub fn round(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, colour: u32) {
        let r = r.min(w / 2).min(h / 2).max(0);
        if r == 0 {
            return self.fill(x, y, w, h, colour);
        }
        // `fill` maps its colour itself; the corners are blended here.
        let corner = crate::theme::map(colour);
        self.fill(x, y + r, w, h - 2 * r, colour);
        self.fill(x + r, y, w - 2 * r, r, colour);
        self.fill(x + r, y + h - r, w - 2 * r, r, colour);
        for dy in 0..r {
            for dx in 0..r {
                // Coverage of this corner pixel, from its distance to the corner's centre.
                let (fx, fy) = (r as f32 - dx as f32 - 0.5, r as f32 - dy as f32 - 0.5);
                let a = ((r as f32 + 0.5 - (fx * fx + fy * fy).sqrt()).clamp(0.0, 1.0) * 255.0) as u32;
                for (px, py) in [(x + dx, y + dy), (x + w - 1 - dx, y + dy), (x + dx, y + h - 1 - dy), (x + w - 1 - dx, y + h - 1 - dy)] {
                    self.blend(px, py, corner, a);
                }
            }
        }
    }

    /// A smooth filled circle.
    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, colour: u32) {
        self.round(cx - r, cy - r, 2 * r, 2 * r, r, colour);
    }

    fn blend(&mut self, x: i32, y: i32, colour: u32, a: u32) {
        if a > 0 && x >= 0 && y >= 0 && x < self.w && y < self.h {
            let at = (y * self.w + x) as usize;
            self.px[at] = mix(self.px[at], colour, a);
        }
    }

    /// As `blend`, with its own coverage for each colour stripe of the pixel (subpixel
    /// antialiasing: the letters' edges are three times finer than the pixels). With the
    /// same coverage in all three this is `blend`.
    fn blend_stripes(&mut self, x: i32, y: i32, colour: u32, a: [u32; 3]) {
        if a == [0; 3] || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let at = (y * self.w + x) as usize;
        self.px[at] = mix_stripes(self.px[at], colour, a);
    }

    /// Darken a rectangle by `a` out of 255: shadows and see-through panels.
    pub fn shade(&mut self, x: i32, y: i32, w: i32, h: i32, a: u32) {
        let (x0, x1) = (x.clamp(0, self.w), (x + w).clamp(0, self.w));
        for row in y.clamp(0, self.h)..(y + h).clamp(0, self.h) {
            for p in &mut self.px[(row * self.w + x0) as usize..(row * self.w + x1) as usize] {
                *p = mix(*p, 0, a);
            }
        }
    }

    /// A soft shadow around a box, fading out over `size` pixels.
    pub fn shadow(&mut self, x: i32, y: i32, w: i32, h: i32, size: i32) {
        for k in 1..=size {
            let a = (70 * (size - k + 1) / size / size).max(1) as u32;
            let (x, y, w, h) = (x - k, y - k + 2, w + 2 * k, h + 2 * k);
            self.shade(x, y, w, 1, a);
            self.shade(x, y + h - 1, w, 1, a);
            self.shade(x, y + 1, 1, h - 2, a);
            self.shade(x + w - 1, y + 1, 1, h - 2, a);
        }
    }
}

/// Soften a picture `w` pixels wide: a box of `r` pixels each way, run across then down,
/// with a running sum, so the cost does not grow with `r`.
pub fn blur(px: &mut [u32], w: usize, r: usize) {
    if w == 0 || px.len() < w || r == 0 {
        return;
    }
    let h = px.len() / w;
    let mut line = Vec::new();
    let mut pass = |px: &mut [u32], start: usize, step: usize, n: usize| {
        line.clear();
        line.extend((0..n).map(|i| px[start + i * step]));
        let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
        let parts = |p: u32| [p >> 16 & 255, p >> 8 & 255, p & 255];
        let mut sum = [0u32; 3];
        for i in -(r as isize)..=r as isize {
            sum.iter_mut().zip(parts(at(i))).for_each(|(s, p)| *s += p);
        }
        let span = 2 * r as u32 + 1;
        for i in 0..n {
            px[start + i * step] = sum[0] / span << 16 | sum[1] / span << 8 | sum[2] / span;
            let (gone, come) = (parts(at(i as isize - r as isize)), parts(at(i as isize + r as isize + 1)));
            for c in 0..3 {
                sum[c] = sum[c] + come[c] - gone[c];
            }
        }
    };
    for y in 0..h {
        pass(px, y * w, 1, w);
    }
    for x in 0..w {
        pass(px, x, w, h);
    }
}

pub fn mix(back: u32, front: u32, a: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, s| {
        let (b, f) = ((back >> s) & 255, (front >> s) & 255);
        out | (((b * (255 - a) + f * a) / 255) << s)
    })
}

/// `mix` with a coverage for each of red, green and blue.
/// The coverage of the red, green and blue stripes of each pixel of a row of a bitmap glyph,
/// from its whole-pixel coverage: the pixel is taken as three equal parts and the usual
/// five-tap LCD filter (1 2 3 2 1) is run over the parts, so a vertical edge gets a colour
/// fringe that the eye reads as a sharper edge (the same trick as the outline fonts'). One
/// pixel more on each side than the row: the filter reaches over the edges. For an RGB panel.
pub fn row_stripes(line: &[u8]) -> Vec<[u32; 3]> {
    let at = |i: i32| if i >= 0 && (i as usize) < line.len() { line[i as usize] as u32 } else { 0 };
    (-1..=line.len() as i32)
        .map(|x| {
            let (l, c, r) = (at(x - 1), at(x), at(x + 1));
            // Red leans on the pixel to the left, blue on the one to the right.
            [(l + 2 * c) / 3, (l + 7 * c + r) / 9, (2 * c + r) / 3]
        })
        .collect()
}

pub fn mix_stripes(back: u32, front: u32, a: [u32; 3]) -> u32 {
    [(16, a[0]), (8, a[1]), (0, a[2])].iter().fold(0, |out, &(s, a)| {
        let (b, f) = ((back >> s) & 255, (front >> s) & 255);
        out | (((b * (255 - a) + f * a) / 255) << s)
    })
}

/// Which sides of the cell a box drawing character reaches: up 1, down 2, left 4, right 8.
fn box_sides(c: char) -> Option<u8> {
    Some(match c {
        '─' | '━' | '═' | '╌' | '╍' | '┄' | '┅' | '┈' | '┉' | '╴' | '╶' => 12,
        '│' | '┃' | '║' | '╎' | '╏' | '┆' | '┇' | '┊' | '┋' => 3,
        '┌' | '╔' | '╒' | '╓' | '╭' => 10,
        '┐' | '╗' | '╕' | '╖' | '╮' => 6,
        '└' | '╚' | '╘' | '╙' | '╰' => 9,
        '┘' | '╝' | '╛' | '╜' | '╯' => 5,
        '├' | '╠' | '╟' | '╞' => 11,
        '┤' | '╣' | '╢' | '╡' => 7,
        '┬' | '╦' | '╤' | '╥' => 14,
        '┴' | '╩' | '╧' | '╨' => 13,
        '┼' | '╬' | '╪' | '╫' => 15,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_rectangle_fades_in_over_what_was_there() {
        let mut px = vec![0x000000u32; 6 * 4];
        let mut c = Canvas { px: &mut px, w: 6, h: 4 };
        let before = c.copy_rect(1, 1, 3, 2);
        assert_eq!(before.len(), 6);
        c.fill(1, 1, 3, 2, 0xffffff);
        c.fade_rect(1, 1, 3, 2, &before, 0);
        assert_eq!(c.px[7], 0x000000);
        c.fill(1, 1, 3, 2, 0xffffff);
        c.fade_rect(1, 1, 3, 2, &before, 255);
        assert_eq!((c.px[7], c.px[0]), (0xffffff, 0));
        // Cut at the edge of the canvas: nothing outside is touched or read.
        let part = c.copy_rect(4, 3, 5, 5);
        assert_eq!(part.len(), 2);
        c.fade_rect(4, 3, 5, 5, &part, 128);
    }

    use super::*;

    #[test]
    fn interface_text_is_proportional_and_mono_is_not() {
        assert!(text_width("iiii") < text_width("MMMM"));
        assert_eq!(mono_width("iiii"), mono_width("MMMM"));
        // Digits stay in step, so that a clock does not move about.
        assert_eq!(text_width("11:11"), text_width("08:48"));
        for c in ['→', '•', '✓', '…', 'é', 'Ω', 'я'] {
            assert!(ui_glyph(c).is_some(), "{c}");
        }
        // Subpixel coverage: three values a pixel; equal ones mix as the plain `mix`.
        let g = ui_glyph('l').unwrap();
        assert_eq!(g.cover.len(), (g.w * g.h * 3) as usize);
        assert_eq!(mix_stripes(0x102030, 0xf0e0d0, [128; 3]), mix(0x102030, 0xf0e0d0, 128));
        assert_eq!(mix_stripes(0x000000, 0xffffff, [255, 0, 128]), 0xff0080);
        assert!(ui_glyph('─').is_none() && ui_glyph('漢').is_none());
        // What is drawn stays inside the width it was measured at, and inside the line.
        let w = text_width("Ågjy…") as usize;
        let mut px = vec![0u32; (w + 8) * 24];
        Canvas { px: &mut px, w: w as i32 + 8, h: 24 }.text(2, 4, "Ågjy…", 0xffffff);
        let lit: Vec<(usize, usize)> = px.iter().enumerate().filter(|(_, &p)| p != 0).map(|(i, _)| (i % (w + 8), i / (w + 8))).collect();
        assert!(!lit.is_empty() && lit.iter().all(|&(x, y)| (1..=w + 3).contains(&x) && (3..4 + GLYPH_H as usize + 1).contains(&y)), "{lit:?}");
    }

    #[test]
    fn blurring_spreads_a_dot_and_leaves_a_plain_colour() {
        let mut plain = vec![0x336699u32; 20 * 10];
        blur(&mut plain, 20, 3);
        assert!(plain.iter().all(|&p| p == 0x336699));
        let mut dot = vec![0u32; 9 * 9];
        dot[4 * 9 + 4] = 0xffffff;
        blur(&mut dot, 9, 1);
        assert!(dot[4 * 9 + 4] != 0 && dot[3 * 9 + 3] != 0 && dot[0] == 0 && dot[4 * 9 + 4] < 0xffffff);
    }
}

#[cfg(test)]
mod speed {
    use super::*;

    /// How long the costly drawing of one full-HD frame takes. Run by hand:
    /// `cargo test --release -p moolux-ui speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn drawing() {
        let (w, h) = (1920, 1080);
        let mut px: Vec<u32> = (0..w * h).map(|i| (i as u32).wrapping_mul(2_654_435_761) & 0xff_ffff).collect();
        let timed = |name: &str, f: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            for _ in 0..20 {
                f();
            }
            println!("{:>8}: {:.2} ms", name, start.elapsed().as_secs_f64() * 50.0);
        };
        timed("blur", &mut || blur(&mut px, w, 8));
        let mut c = Canvas { px: &mut px, w: w as i32, h: h as i32 };
        timed("shadow", &mut || c.shadow(100, 100, 1500, 800, 24));
        timed("round", &mut || c.round(10, 10, 1900, 1000, 24, 0x336699));
        timed("mix", &mut || c.px.iter_mut().for_each(|p| *p = mix(*p, 0x202020, 90)));
        std::hint::black_box(c.px[0]);
    }

    #[test]
    fn a_bitmap_row_gets_finer_edges_and_keeps_its_middle() {
        let s = row_stripes(&[0, 255, 255, 255, 0]);
        assert_eq!(s.len(), 7);
        // Inside a solid run the three stripes agree; at a left edge red is the last to light.
        assert_eq!(s[3], [255, 255, 255]);
        assert!(s[1][0] == 0 && s[1][1] > 0 && s[1][2] > s[1][1]);
        assert!(s[2][0] < s[2][1] && s[2][1] < s[2][2] && s[2][2] == 255);
        // Nothing in, nothing out.
        assert!(row_stripes(&[0, 0, 0]).iter().all(|p| *p == [0, 0, 0]));
    }
}
