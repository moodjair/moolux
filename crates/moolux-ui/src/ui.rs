//! Buttons and the colours the applications share.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Mutex;

use crate::canvas::{glyph_w, mix, text_width, Canvas, GLYPH_H};

/// How long the caret stays lit, and dark.
pub const BLINK: std::time::Duration = std::time::Duration::from_millis(500);

static LIT: AtomicBool = AtomicBool::new(true);
static FOCUSED: AtomicBool = AtomicBool::new(true);
static DRAWN: AtomicBool = AtomicBool::new(false);

/// Whether this window has the keyboard (its caret blinks; a terminal's is hollow if not).
pub fn focused() -> bool {
    FOCUSED.load(Ordering::Relaxed)
}

pub fn set_focused(on: bool) {
    FOCUSED.store(on, Ordering::Relaxed);
}

/// Whether a caret is to be painted now. Asking says that there is one on screen, so
/// that the window is drawn again when it has to change.
pub fn caret_lit() -> bool {
    DRAWN.store(true, Ordering::Relaxed);
    LIT.load(Ordering::Relaxed)
}

/// Lit again, as after a key press.
pub fn caret_show() {
    LIT.store(true, Ordering::Relaxed);
}

pub fn caret_toggle() {
    LIT.fetch_xor(true, Ordering::Relaxed);
}

/// Before drawing: forget the caret; after it, `caret_drawn` tells whether there is one.
pub fn caret_forget() {
    DRAWN.store(false, Ordering::Relaxed);
}

pub fn caret_drawn() -> bool {
    DRAWN.load(Ordering::Relaxed)
}

/// The caret of a one line text field, whose text is kept by its owner. A new one, or one
/// whose text was replaced by a shorter one, is at the end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextInput {
    /// The character the caret is before; `None` is the end.
    at: Option<usize>,
    /// Other end of the selection (when `Some(a)` and `a != pos`).
    anchor: Option<usize>,
    /// Last click time, x-offset, and streak (1 = single, 2 = double, 3 = triple).
    last_click: Option<(std::time::Instant, i32, u8)>,
}

impl TextInput {
    fn pos(&self, text: &str) -> usize {
        let len = text.chars().count();
        self.at.map_or(len, |a| a.min(len))
    }

    fn put(&mut self, text: &str, at: usize) {
        self.at = (at < text.chars().count()).then_some(at);
    }

    /// Selected character range `(from, to)` with `from < to`, if any.
    pub fn selection(&self, len: usize) -> Option<(usize, usize)> {
        let a = self.anchor?.min(len);
        let b = self.pos_of(len);
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    /// A key, as the bytes it sends (see `keys::bytes_for`) and whether Ctrl was down.
    /// `max` bytes of text are taken at most. True when the key was for the field.
    pub fn key(&mut self, text: &mut String, bytes: &[u8], ctrl: bool, max: usize) -> bool {
        let mut chars: Vec<char> = text.chars().collect();
        let mut at = self.pos(text);
        let sel = self.selection(chars.len());
        let prev_anchor = self.anchor.take();
        let word = |chars: &[char], at: usize, back: bool| word_step(chars, at, back);
        match bytes {
            [1] => {
                (self.anchor, self.at) = (Some(0), None);
                return true;
            }
            b"\x1b[D" => at = if let Some((s, _)) = sel { s } else if ctrl { word(&chars, at, true) } else { at.saturating_sub(1) },
            b"\x1b[C" => at = if let Some((_, e)) = sel { e } else if ctrl { word(&chars, at, false) } else { (at + 1).min(chars.len()) },
            b"\x1b[H" => at = 0,
            b"\x1b[F" => at = chars.len(),
            [0x7f] | b"\x1b[3~" if sel.is_some() => {
                let (s, e) = sel.unwrap();
                chars.drain(s..e);
                at = s;
            }
            [0x7f] => {
                let from = if ctrl { word(&chars, at, true) } else { at.saturating_sub(1) };
                chars.drain(from..at);
                at = from;
            }
            b"\x1b[3~" => {
                let to = if ctrl { word(&chars, at, false) } else { (at + 1).min(chars.len()) };
                chars.drain(at..to);
            }
            [b] if (32..127).contains(b) => {
                if let Some((s, e)) = sel {
                    chars.drain(s..e);
                    at = s;
                }
                if chars.iter().map(|c| c.len_utf8()).sum::<usize>() < max {
                    chars.insert(at, *b as char);
                    at += 1;
                }
            }
            _ => {
                self.anchor = prev_anchor;
                return false;
            }
        }
        *text = chars.into_iter().collect();
        self.put(text, at);
        true
    }

    /// The first character shown when `room` cells are free, so that the caret is seen.
    fn from(&self, chars: &[char], room: usize) -> usize {
        let at = self.pos_of(chars.len());
        let mut from = at;
        // The caret takes a little room of its own.
        let mut taken = 2;
        while from > 0 {
            taken += width_of(chars[from - 1]);
            if taken > room as i32 * glyph_w() {
                break;
            }
            from -= 1;
        }
        from
    }

    fn pos_of(&self, len: usize) -> usize {
        self.at.map_or(len, |a| a.min(len))
    }

    /// Paint the text from (x, y) in at most `room` cells, with the caret if the field has
    /// the keyboard. A secret is shown as stars.
    pub fn draw(&self, c: &mut Canvas, (x, y): (i32, i32), room: usize, text: &str, secret: bool, typing: bool) {
        spot(Rect { x: x - 6, y: y - 4, w: room as i32 * glyph_w() + 12, h: GLYPH_H + 8 }, Cursor::Text);
        let chars: Vec<char> = text.chars().map(|ch| if secret { '*' } else { ch }).collect();
        let from = self.from(&chars, room.max(1));
        let mut shown = String::new();
        let mut taken = 0;
        for &ch in &chars[from..] {
            taken += width_of(ch);
            if taken > room as i32 * glyph_w() {
                break;
            }
            shown.push(ch);
        }
        if typing && !shown.is_empty() {
            if let Some((s, e)) = self.selection(chars.len()) {
                let vis_end = from + shown.chars().count();
                let (vs, ve) = (s.max(from), e.min(vis_end));
                if vs < ve {
                    let lead: String = chars[from..vs].iter().collect();
                    let mid: String = chars[vs..ve].iter().collect();
                    c.fill(x + text_width(&lead), y, text_width(&mid), GLYPH_H, SELECT);
                }
            }
        }
        c.text(x, y, &shown, TEXT);
        if typing && focused() && caret_lit() {
            let before: String = chars[from..self.pos_of(chars.len())].iter().collect();
            c.fill(x + text_width(&before), y, 2, GLYPH_H, TEXT);
        }
    }

    /// Put the caret where the field was clicked, `dx` pixels from the start of its text.
    /// A double click selects the word under the pointer; a triple click selects all.
    pub fn click(&mut self, dx: i32, room: usize, text: &str, secret: bool) {
        let chars: Vec<char> = text.chars().map(|ch| if secret { '*' } else { ch }).collect();
        let mut at = self.from(&chars, room.max(1));
        let mut x = 0;
        while at < chars.len() {
            let w = width_of(chars[at]);
            if x + w / 2 > dx {
                break;
            }
            x += w;
            at += 1;
        }
        let streak = match self.last_click {
            Some((t, prev_dx, n)) if t.elapsed().as_millis() < 500 && (prev_dx - dx).abs() <= 8 => (n % 3) + 1,
            _ => 1,
        };
        self.last_click = Some((std::time::Instant::now(), dx, streak));
        if streak == 3 || (streak == 2 && secret) {
            self.anchor = (!chars.is_empty()).then_some(0);
            self.at = None;
        } else if streak == 2 && !chars.is_empty() {
            let raw: Vec<char> = text.chars().collect();
            let (from, to) = word_bounds(&raw, at);
            self.anchor = Some(from);
            self.put(text, to);
        } else {
            self.anchor = None;
            self.put(text, at);
        }
    }
}

/// Start and end (exclusive) of the word or run around `at`.
pub fn word_bounds(chars: &[char], at: usize) -> (usize, usize) {
    if chars.is_empty() {
        return (0, 0);
    }
    let idx = at.min(chars.len() - 1);
    let class = |c: char| -> u8 {
        if c.is_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            3
        }
    };
    let k = class(chars[idx]);
    let mut from = idx;
    while from > 0 && class(chars[from - 1]) == k {
        from -= 1;
    }
    let mut to = idx + 1;
    while to < chars.len() && class(chars[to]) == k {
        to += 1;
    }
    (from, to)
}

fn width_of(ch: char) -> i32 {
    text_width(ch.encode_utf8(&mut [0; 4]))
}

/// Where a word starts before `at` (`back`), or ends after it.
pub fn word_step(chars: &[char], at: usize, back: bool) -> usize {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut at = at.min(chars.len());
    if back {
        while at > 0 && !part(chars[at - 1]) {
            at -= 1;
        }
        while at > 0 && part(chars[at - 1]) {
            at -= 1;
        }
    } else {
        while at < chars.len() && !part(chars[at]) {
            at += 1;
        }
        while at < chars.len() && part(chars[at]) {
            at += 1;
        }
    }
    at
}

// Mint-Y-Darker.
pub const BACK: u32 = 0x383838;
pub const FIELD: u32 = 0x2a2a2a;
pub const BAR: u32 = 0x2f2f2f;
pub const BUTTON: u32 = 0x474747;
pub const ACCENT: u32 = 0x6f8f57;
pub const TEXT: u32 = 0xdadada;
pub const DIM: u32 = 0x9d9d9d;
pub const WARN: u32 = 0xd25454;
/// Selected text and rows.
pub const SELECT: u32 = 0x5f7550;
/// Messages to the user, below a form.
pub const NOTE: u32 = 0xd8c27e;
pub const BORDER: u32 = 0x1e1e1e;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn has(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// What the pointer looks like over something.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Cursor {
    #[default]
    Arrow,
    /// Over text that can be typed into or selected.
    Text,
    /// Over what a click acts on.
    Hand,
}

static POINTER: (AtomicI32, AtomicI32) = (AtomicI32::new(-1), AtomicI32::new(-1));
static PRESSED: AtomicBool = AtomicBool::new(false);
/// The places drawn since `forget_spots` where the pointer changes, the topmost last.
static SPOTS: Mutex<Vec<(Rect, Cursor)>> = Mutex::new(Vec::new());

fn spots() -> std::sync::MutexGuard<'static, Vec<(Rect, Cursor)>> {
    SPOTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Where the pointer is and whether its button is down, for the hover and pressed looks.
/// (-1, -1) when it is elsewhere.
pub fn set_pointer((x, y): (i32, i32), pressed: bool) {
    POINTER.0.store(x, Ordering::Relaxed);
    POINTER.1.store(y, Ordering::Relaxed);
    PRESSED.store(pressed, Ordering::Relaxed);
}

/// Note a place where the pointer changes; to be called while drawing.
pub fn spot(r: Rect, cursor: Cursor) {
    spots().push((r, cursor));
}

pub fn forget_spots() {
    spots().clear();
}

/// The topmost place noted at a point, by its number and cursor.
pub fn spot_at(x: i32, y: i32) -> Option<(usize, Cursor)> {
    spots().iter().enumerate().rev().find(|(_, (r, _))| r.has(x, y)).map(|(i, &(_, c))| (i, c))
}

/// A button's colour: lighter under the pointer, darker while pressed.
fn shaded(r: Rect, colour: u32) -> u32 {
    if !r.has(POINTER.0.load(Ordering::Relaxed), POINTER.1.load(Ordering::Relaxed)) {
        colour
    } else if PRESSED.load(Ordering::Relaxed) {
        mix(colour, 0x000000, 60)
    } else {
        mix(colour, 0xffffff, 28)
    }
}

/// How long what was scrolled takes to glide into place.
const GLIDE: std::time::Duration = std::time::Duration::from_millis(130);
/// Never further than this behind, in pixels, however fast the wheel turns.
const BEHIND: i32 = 130;

/// Eases a scrolled list into place: the list has already moved, and is drawn this much
/// short of where it will come to rest.
#[derive(Default)]
pub struct Glide {
    from: i32,
    since: Option<std::time::Instant>,
}

impl Glide {
    /// The contents moved up by `px` (down, when negative).
    pub fn moved(&mut self, px: i32) {
        if px != 0 {
            self.from = (self.offset() + px).clamp(-BEHIND, BEHIND);
            self.since = Some(std::time::Instant::now());
        }
    }

    /// How far below its place to draw the contents now.
    pub fn offset(&self) -> i32 {
        let Some(since) = self.since else { return 0 };
        let left = 1.0 - (since.elapsed().as_secs_f32() / GLIDE.as_secs_f32()).min(1.0);
        (self.from as f32 * left * left).round() as i32
    }

    pub fn active(&self) -> bool {
        self.since.is_some()
    }

    /// True while a frame is wanted, including the one that ends the movement.
    pub fn step(&mut self) -> bool {
        let moving = self.since.is_some();
        if self.since.is_some_and(|s| s.elapsed() >= GLIDE) {
            self.since = None;
        }
        moving
    }
}

/// How wide a scrollbar is.
pub const SCROLL_W: i32 = 10;

/// A vertical scrollbar: `shown` of `total` lines, from line `top`.
#[derive(Clone, Copy, Default, Debug)]
pub struct Scrollbar {
    pub track: Rect,
    pub total: usize,
    pub shown: usize,
    pub top: usize,
}

impl Scrollbar {
    /// The last line that can be the first one shown.
    fn most(&self) -> usize {
        self.total.saturating_sub(self.shown)
    }

    /// The part to take hold of; none when everything is shown.
    pub fn thumb(&self) -> Option<Rect> {
        let (most, t) = (self.most(), self.track);
        if most == 0 || t.h <= 0 {
            return None;
        }
        let h = ((t.h as usize * self.shown / self.total) as i32).max(24).min(t.h);
        let y = t.y + ((t.h - h) as usize * self.top.min(most) / most) as i32;
        Some(Rect { x: t.x, y, w: t.w, h })
    }

    /// A press on the bar: where on the thumb it was taken (the middle of it for a press
    /// elsewhere on the track, which jumps there). None when the press is not for the bar.
    pub fn press(&self, x: i32, y: i32) -> Option<i32> {
        let thumb = self.thumb().filter(|_| self.track.has(x, y))?;
        Some(if thumb.has(x, y) { y - thumb.y } else { thumb.h / 2 })
    }

    /// The first line shown when the thumb, held `grab` below its top, is at `y`.
    pub fn top_at(&self, y: i32, grab: i32) -> usize {
        let Some(thumb) = self.thumb() else { return 0 };
        let span = (self.track.h - thumb.h).max(1);
        ((y - grab - self.track.y).clamp(0, span) as usize * self.most() + span as usize / 2) / span as usize
    }

    pub fn draw(&self, c: &mut Canvas) {
        let Some(thumb) = self.thumb() else { return };
        let t = self.track;
        c.fill(t.x, t.y, t.w, t.h, 0x262626);
        c.round(thumb.x + 2, thumb.y + 1, thumb.w - 4, thumb.h - 2, 3, shaded(thumb, 0x6a6a6a));
        spot(t, Cursor::Arrow);
    }
}

pub fn button(c: &mut Canvas, r: Rect, label: &str, colour: u32) {
    // By the colour at rest: a label does not change as the pointer passes over it.
    let text = crate::theme::label_on(colour);
    spot(r, Cursor::Hand);
    c.round(r.x, r.y, r.w, r.h, 4, BORDER);
    // The theme's colour is what gets lighter under the pointer, not the palette's: that one
    // would no longer be known as the accent.
    let colour = shaded(r, crate::theme::map(colour));
    crate::theme::as_is(|| c.round(r.x + 1, r.y + 1, r.w - 2, r.h - 2, 3, colour));
    let width = crate::canvas::text_width(label);
    crate::theme::as_is(|| c.text(r.x + (r.w - width) / 2, r.y + (r.h - GLYPH_H) / 2, label, text));
}

/// Text on a patch of `back`, one of the palette's colours, readable whatever the accent.
pub fn text_on(c: &mut Canvas, x: i32, y: i32, text: &str, back: u32) {
    let colour = crate::theme::label_on(back);
    crate::theme::as_is(|| c.text(x, y, text, colour));
}

/// Buttons side by side from (x, y), each as wide as its label needs.
pub fn row(x: i32, y: i32, labels: &[&str]) -> Vec<Rect> {
    let mut at = x;
    labels
        .iter()
        .map(|l| {
            let r = Rect { x: at, y, w: crate::canvas::text_width(l) + 18, h: 24 };
            at += r.w + 6;
            r
        })
        .collect()
}

/// At most `room` cells of text (CJK characters take two), saying so when some
/// are left out.
pub fn clip(text: &str, room: usize) -> String {
    shorten(text, room as i32 * glyph_w(), crate::canvas::text_width)
}

/// `clip` for text drawn with `Canvas::mono`.
pub fn clip_mono(text: &str, room: usize) -> String {
    shorten(text, room as i32 * glyph_w(), crate::canvas::mono_width)
}

fn shorten(text: &str, room: i32, width: fn(&str) -> i32) -> String {
    if width(text) <= room {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        if width(&out) + width("…") > room {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

/// A filled circle whose colour depends on where in it a pixel is.
fn disc(c: &mut Canvas, cx: i32, cy: i32, r: i32, colour: impl Fn(i32, i32) -> u32) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                c.fill(cx + dx, cy + dy, 1, 1, colour(dx, dy));
            }
        }
    }
}

/// The part of a ring that `keep` says, around (cx, cy).
fn ring(c: &mut Canvas, cx: i32, cy: i32, outer: i32, inner: i32, colour: u32, keep: impl Fn(i32, i32) -> bool) {
    for dy in -outer..=outer {
        for dx in -outer..=outer {
            let d = dx * dx + dy * dy;
            if d <= outer * outer && d >= inner * inner && keep(dx, dy) {
                c.fill(cx + dx, cy + dy, 1, 1, colour);
            }
        }
    }
}

/// The MooLux mark (branding/moolux-mark.svg, 326 units wide): a dark tile with a green
/// rim, an M of one stroke and two dots. Its colours are the same in every theme.
fn mark(c: &mut Canvas, x: i32, y: i32, s: i32) {
    let p = |v: i32| (v * s + 163) / 326;
    crate::theme::as_is(|| {
        c.round(x, y, s, s, p(66), 0x45bd66);
        let rim = p(14).max(1);
        c.round(x + rim, y + rim, s - 2 * rim, s - 2 * rim, p(58), 0x12201a);
        // The curves of the stroke: start, two controls, end.
        const M: [[(i32, i32); 4]; 6] = [
            [(73, 215), (73, 172), (73, 150), (73, 129)],
            [(73, 129), (73, 97), (91, 83), (113, 83)],
            [(113, 83), (143, 83), (157, 112), (164, 161)],
            [(164, 161), (171, 112), (185, 83), (215, 83)],
            [(215, 83), (237, 83), (252, 97), (252, 129)],
            [(252, 129), (252, 150), (252, 172), (252, 215)],
        ];
        const STEPS: i32 = 24;
        for curve in M {
            for k in 0..=STEPS {
                let (t, u) = (k as i64, (STEPS - k) as i64);
                let weights = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
                let at = |axis: fn((i32, i32)) -> i32| (curve.iter().zip(weights).map(|(&q, w)| axis(q) as i64 * w).sum::<i64>() / (STEPS as i64).pow(3)) as i32;
                let (px, py) = (at(|q| q.0), at(|q| q.1));
                let shade = crate::canvas::mix(0x5fd67f, 0x268a44, ((px + py - 180).clamp(0, 300) * 255 / 300) as u32);
                c.circle(x + p(px), y + p(py), p(14).max(1), shade);
            }
        }
        for dot in [127, 199] {
            c.circle(x + p(dot), y + p(240), p(13).max(1), 0x5fd67f);
        }
    });
}

/// A small picture for an application or place, `s` pixels square, by name:
/// folder, home, computer, browser, term, trash, settings, edit, view, calc, store,
/// tasks, network, logs, lock, logout, monitor, mc.
pub fn icon(c: &mut Canvas, kind: &str, x: i32, y: i32, s: i32) {
    if s <= 0 || s > 128 {
        return;
    }
    let picture = smooth_icon(kind, s);
    for (i, &(colour, a)) in picture.iter().enumerate() {
        let (px, py) = (x + i as i32 % s, y + i as i32 / s);
        if a > 0 && px >= 0 && py >= 0 && px < c.w && py < c.h {
            let at = (py * c.w + px) as usize;
            // The colours are already weighted by their coverage.
            let under = crate::canvas::mix(c.px[at], 0, a as u32);
            c.px[at] = [16, 8, 0].into_iter().fold(0, |out, sh| out | ((under >> sh & 255) + (colour >> sh & 255)).min(255) << sh);
        }
    }
}

/// Pixels of an icon: the colour weighted by how much of the pixel is covered, and that.
type Picture = std::rc::Rc<Vec<(u32, u8)>>;

/// Mint-Y style: icons stand cleanly at full size without a dark grey tile box around them.
fn on_a_tile(_kind: &str) -> bool {
    false
}

fn smooth_icon(kind: &str, s: i32) -> Picture {
    const N: i32 = 4;
    thread_local! {
        static MADE: std::cell::RefCell<std::collections::HashMap<(String, i32, u32), Picture>> = Default::default();
    }
    // The theme changes some of an icon's greys.
    let look = crate::theme::map(0x5a5a5a) ^ crate::theme::map(0x6f8f57).rotate_left(8);
    MADE.with(|made| {
        made.borrow_mut()
            .entry((kind.to_string(), s, look))
            .or_insert_with(|| {
                let big = s * N;
                // Drawn on black and on white: what differs is what shows through.
                let drawn = |back: u32| {
                    let mut px = vec![back; (big * big) as usize];
                    let mut c = Canvas { px: &mut px, w: big, h: big };
                    if on_a_tile(kind) {
                        crate::theme::as_is(|| {
                            let r = big / 5;
                            c.round(0, 0, big, big, r, 0x6b7280);
                            c.round(0, N, big, big - N, r, 0x2e333b);
                            c.round(N, N * 2, big - 2 * N, big / 2, r, 0x3a404a);
                        });
                        // A program's picture keeps its own colours in every theme.
                        let inner = big * 3 / 4;
                        crate::theme::as_is(|| draw_icon(&mut c, kind, (big - inner) / 2, (big - inner) / 2, inner));
                    } else {
                        draw_icon(&mut c, kind, 0, 0, big);
                    }
                    px
                };
                let (dark, light) = (drawn(0), drawn(0xffffff));
                let mut out = Vec::with_capacity((s * s) as usize);
                for y in 0..s {
                    for x in 0..s {
                        let (mut sum, mut through) = ([0u32; 3], 0u32);
                        for k in 0..N * N {
                            let at = ((y * N + k / N) * big + x * N + k % N) as usize;
                            for (c, sh) in [16, 8, 0].into_iter().enumerate() {
                                sum[c] += dark[at] >> sh & 255;
                            }
                            through += (light[at] >> 8 & 255).saturating_sub(dark[at] >> 8 & 255);
                        }
                        let n = (N * N) as u32;
                        out.push((sum[0] / n << 16 | sum[1] / n << 8 | sum[2] / n, 255 - (through / n).min(255) as u8));
                    }
                }
                std::rc::Rc::new(out)
            })
            .clone()
    })
}

fn draw_icon(c: &mut Canvas, kind: &str, x: i32, y: i32, s: i32) {
    let p = |v: i32| v * s / 40;
    let folder = |c: &mut Canvas| {
        c.round(x + p(2), y + p(5), p(16), p(9), p(2), 0x1f953f);
        c.round(x + p(5), y + p(9), p(30), p(5), p(1), 0xe4e4e4);
        c.round(x + p(2), y + p(11), p(36), p(25), p(3), 0x50c16f);
        c.fill(x + p(2), y + p(33), p(36), p(2), 0x1f953f);
    };
    match kind {
        "moolux" => mark(c, x, y, s),
        "logout" => {
            // A door standing open, and an arrow going out of it.
            c.fill(x + p(4), y + p(4), p(5), p(32), 0x35c2b0);
            c.fill(x + p(4), y + p(4), p(17), p(5), 0x35c2b0);
            c.fill(x + p(4), y + p(31), p(17), p(5), 0x35c2b0);
            c.fill(x + p(13), y + p(17), p(15), p(7), 0x35c2b0);
            for k in 0..p(12) {
                c.fill(x + p(26) + k, y + p(9) + k, 1, p(23) - 2 * k, 0x35c2b0);
            }
        }
        // The four ways out differ in shape and in colour, also at 20 pixels.
        "poweroff" => {
            ring(c, x + p(20), y + p(22), p(15), p(9), 0xe05252, |dx, dy| !(dy < 0 && dx.abs() < p(7)));
            c.round(x + p(17), y + p(2), p(7), p(21), p(3), 0xe05252);
        }
        "restart" => {
            // Three quarters of a ring, with a large head where it ends.
            ring(c, x + p(20), y + p(21), p(15), p(9), 0xe5a93b, |dx, dy| !(dx > 0 && dy < 0));
            for k in 0..p(16) {
                c.fill(x + p(19) + k, y + p(1) + k / 2, 1, p(16) - k, 0xe5a93b);
            }
        }
        "folder" | "files" | "mc" => folder(c),
        "home" => {
            folder(c);
            // Mint-Y dark house emblem.
            c.fill(x + p(15), y + p(22), p(10), p(9), 0x2f3e1f);
            for k in 0..p(7) {
                c.fill(x + p(20) - k, y + p(16) + k, 2 * k + 1, 1, 0x2f3e1f);
            }
            c.fill(x + p(19), y + p(26), p(3), p(5), 0x50c16f);
        }
        "computer" | "monitor" | "tasks" => {
            c.round(x + p(3), y + p(5), p(34), p(23), p(3), 0x5a5a5a);
            c.fill(x + p(5), y + p(7), p(30), p(19), if kind == "computer" { 0x3a6ea5 } else { 0x1f1f1f });
            if kind != "computer" {
                // A small graph.
                for (i, h) in [6, 11, 8, 14, 10].iter().enumerate() {
                    c.fill(x + p(8 + i as i32 * 5), y + p(24) - p(*h), p(3), p(*h), 0x8fa876);
                }
            }
            c.fill(x + p(17), y + p(28), p(6), p(4), 0x5a5a5a);
            c.round(x + p(11), y + p(32), p(18), p(3), p(1), 0x6a6a6a);
        }
        "browser" | "network" => {
            c.circle(x + p(20), y + p(20), p(16), 0x3b78c4);
            c.circle(x + p(20), y + p(20), p(13), 0x5294de);
            c.fill(x + p(5), y + p(19), p(30), p(2).max(1), 0xd8e8f8);
            c.fill(x + p(19), y + p(5), p(2).max(1), p(30), 0xd8e8f8);
            c.round(x + p(13), y + p(6), p(14), p(28), p(7), 0x3b78c4);
            c.round(x + p(15), y + p(8), p(10), p(24), p(5), 0x5294de);
        }
        "term" => {
            c.round(x + p(3), y + p(6), p(34), p(28), p(4), 0x6a6a6a);
            c.round(x + p(4), y + p(7), p(32), p(26), p(3), 0x262626);
            if s >= 30 {
                c.text(x + p(8), y + p(12), ">_", 0x8fa876);
            } else {
                c.fill(x + p(9), y + p(14), p(6), p(3).max(1), 0x8fa876);
                c.fill(x + p(18), y + p(24), p(10), p(3).max(1), 0x8fa876);
            }
        }
        "trash" => {
            c.round(x + p(9), y + p(8), p(22), p(4), p(1), 0x9a9a9a);
            c.fill(x + p(16), y + p(5), p(8), p(3), 0x9a9a9a);
            c.round(x + p(11), y + p(13), p(18), p(23), p(2), 0xb5b5b5);
            for k in [15, 19, 23] {
                c.fill(x + p(k), y + p(16), p(2).max(1), p(17), 0x8a8a8a);
            }
        }
        "settings" => {
            c.circle(x + p(20), y + p(20), p(15), 0x7d7d7d);
            for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                c.round(x + p(17) + dx * p(14), y + p(17) + dy * p(14), p(6), p(6), p(1), 0x7d7d7d);
            }
            c.circle(x + p(20), y + p(20), p(6), 0x383838);
        }
        "play" => {
            c.round(x + p(4), y + p(4), p(32), p(32), p(6), 0xd25454);
            c.circle(x + p(16), y + p(28), p(5), 0xffffff);
            c.fill(x + p(19), y + p(10), p(3).max(1), p(18), 0xffffff);
            c.fill(x + p(19), y + p(10), p(10), p(3).max(1), 0xffffff);
            c.fill(x + p(27), y + p(10), p(3).max(1), p(14), 0xffffff);
            c.circle(x + p(25), y + p(24), p(4), 0xffffff);
        }
        "pdf" => {
            c.round(x + p(7), y + p(3), p(26), p(34), p(3), 0xf0f0f0);
            c.round(x + p(4), y + p(20), p(24), p(11), p(2), 0xd25454);
            if s >= 30 {
                c.text(x + p(5), y + p(18), "PDF", 0xffffff);
            }
            for k in [8, 13] {
                c.fill(x + p(11), y + p(k), p(18), p(2).max(1), 0x9a9a9a);
            }
        }
        "edit" | "view" | "store" | "calc" => {
            let (back, mark) = match kind {
                "edit" => (0xf0f0f0, 0x8a8a8a),
                "view" => (0x5294de, 0xf4d35e),
                "store" => (0xd27b3e, 0xffffff),
                _ => (0x5a5a5a, 0xdadada),
            };
            c.round(x + p(6), y + p(4), p(28), p(32), p(3), back);
            match kind {
                "edit" => {
                    for k in [10, 15, 20, 25] {
                        c.fill(x + p(10), y + p(k), p(20), p(2).max(1), mark);
                    }
                    // A pencil across the page.
                    for k in 0..p(18) {
                        c.fill(x + p(16) + k, y + p(32) - k, p(4).max(2), p(4).max(2), 0xd8a03a);
                    }
                    c.fill(x + p(15), y + p(33), p(3).max(1), p(3).max(1), 0x3a3a3a);
                }
                "view" => {
                    c.circle(x + p(25), y + p(12), p(4), mark);
                    for k in 0..p(10) {
                        c.fill(x + p(18) - k, y + p(22) + k, 2 * k + 1, 1, 0x4e8a3e);
                    }
                }
                "store" => {
                    c.fill(x + p(12), y + p(14), p(16), p(14), mark);
                    c.fill(x + p(15), y + p(10), p(10), p(4), mark);
                }
                _ => {
                    for r in 0..3 {
                        for k in 0..3 {
                            c.fill(x + p(10 + k * 7), y + p(14 + r * 7), p(5), p(5), mark);
                        }
                    }
                    c.fill(x + p(10), y + p(7), p(20), p(5), 0x8fa876);
                }
            }
        }
        "disks" => {
            c.round(x + p(4), y + p(10), p(32), p(22), p(4), 0x6a6a6a);
            c.round(x + p(6), y + p(12), p(28), p(18), p(3), 0x8a8a8a);
            c.circle(x + p(28), y + p(25), p(2).max(1), 0x8fd16f);
            c.fill(x + p(9), y + p(16), p(14), p(2).max(1), 0x5a5a5a);
        }
        "install" => {
            // A disk with an arrow into it.
            c.round(x + p(5), y + p(22), p(30), p(14), p(3), 0x6a6a6a);
            c.fill(x + p(9), y + p(30), p(8), p(2).max(1), 0x8fd16f);
            c.fill(x + p(18), y + p(5), p(4), p(12), 0x6f8f57);
            for k in 0..p(8) {
                c.fill(x + p(20) - k, y + p(17) + k, 2 * k + 1, 1, 0x6f8f57);
            }
        }
        "logs" => {
            // A page of lines, one of them red: something to read through.
            c.round(x + p(7), y + p(3), p(26), p(34), p(3), 0xf0f0f0);
            for (k, colour) in [(9, 0x8a8a8a), (14, 0x8a8a8a), (19, 0xd25454), (24, 0x8a8a8a), (29, 0x6f8f57)] {
                c.fill(x + p(11), y + p(k), p(18), p(2).max(1), colour);
            }
        }
        "keyboard" => {
            // A keyboard seen from above: three rows of keys and a space bar.
            c.round(x + p(2), y + p(9), p(36), p(23), p(3), 0xb5b5b5);
            c.round(x + p(3), y + p(10), p(34), p(21), p(2), 0x3a3a3a);
            for r in 0..3 {
                for k in 0..7 {
                    c.fill(x + p(6 + k * 4), y + p(13 + r * 4), p(3).max(1), p(3).max(1), 0xdadada);
                }
            }
            c.fill(x + p(11), y + p(26), p(18), p(3).max(1), 0xdadada);
        }
        "lock" => {
            ring(c, x + p(20), y + p(15), p(11), p(6), 0xf2c94c, |_, dy| dy <= 0);
            c.fill(x + p(9), y + p(15), p(5), p(5), 0xf2c94c);
            c.fill(x + p(27), y + p(15), p(5), p(5), 0xf2c94c);
            c.round(x + p(6), y + p(19), p(29), p(19), p(4), 0xf2c94c);
            c.round(x + p(18), y + p(24), p(5), p(9), p(2), 0x3a2f10);
        }
        "chrome" | "chromium" => {
            // A wheel of three sectors round a lens; Chromium's is all blue.
            let sectors = if kind == "chrome" { [0xd9534a, 0xe8c247, 0x4f9e58] } else { [0x2f5f9e, 0x8fb8e8, 0x4f86c6] };
            disc(c, x + p(20), y + p(20), p(17), |dx, dy| {
                if dy < 0 && -dy * 2 > dx.abs() {
                    sectors[0]
                } else if dx > 0 {
                    sectors[1]
                } else {
                    sectors[2]
                }
            });
            c.circle(x + p(20), y + p(20), p(8), 0xf2f2f2);
            c.circle(x + p(20), y + p(20), p(6), 0x4a80d0);
        }
        "firefox" => {
            // A flame curled round a globe.
            c.circle(x + p(20), y + p(21), p(17), 0xe8702a);
            c.circle(x + p(24), y + p(14), p(10), 0xf2b134);
            c.circle(x + p(19), y + p(22), p(9), 0x5b3f8f);
            for k in 0..p(10) {
                c.fill(x + p(8) + k / 2, y + p(3) + k, p(2).max(1) + k / 2, 1, 0xe8702a);
            }
        }
        "vlc" => {
            // A traffic cone.
            for k in 0..p(26) {
                let half = p(2) + k * p(11) / p(26).max(1);
                let stripe = (p(8)..p(12)).contains(&k) || (p(17)..p(21)).contains(&k);
                c.fill(x + p(20) - half, y + p(5) + k, 2 * half, 1, if stripe { 0xf2f2f2 } else { 0xf08a24 });
            }
            c.round(x + p(4), y + p(31), p(32), p(6), p(2), 0xd9761a);
        }
        "vscode" => {
            // Angle brackets on blue.
            c.round(x + p(4), y + p(4), p(32), p(32), p(6), 0x2b7cc9);
            for k in 0..p(8) {
                for (bx, by) in [(p(17) - k, p(12) + k), (p(10) + k, p(20) + k), (p(22) + k, p(12) + k), (p(29) - k, p(20) + k)] {
                    c.fill(x + bx, y + by, p(3).max(2), p(2).max(1), 0xffffff);
                }
            }
        }
        "onlyoffice" => {
            // Three sheets, seen at an angle, on top of each other.
            for (top, colour) in [(19, 0x4f86c6), (12, 0x7fb356), (5, 0xe8763a)] {
                let h = p(8);
                for k in -h..=h {
                    let half = (h - k.abs()) * 2;
                    c.fill(x + p(20) - half, y + p(top) + h + k, 2 * half + 1, 1, colour);
                }
            }
        }
        "antigravity" => {
            // An arch lifting off.
            c.round(x + p(4), y + p(4), p(32), p(32), p(8), 0x1d2233);
            for k in 0..p(22) {
                let spread = k * p(10) / p(22).max(1);
                let colour = if k < p(8) { 0xf2b134 } else if k < p(15) { 0xd25484 } else { 0x5294de };
                c.fill(x + p(20) - spread - p(3), y + p(9) + k, p(5).max(2), 1, colour);
                c.fill(x + p(20) + spread - p(1), y + p(9) + k, p(5).max(2), 1, colour);
            }
        }
        "artcraft" => {
            // A painter's palette.
            c.circle(x + p(20), y + p(20), p(17), 0xd8b47a);
            c.circle(x + p(27), y + p(27), p(5), 0x2f2f2f);
            for (dx, dy, colour) in [(12, 13, 0xd25454), (23, 9, 0xf4d35e), (10, 24, 0x5294de), (19, 30, 0x6f8f57)] {
                c.circle(x + p(dx), y + p(dy), p(4).max(1), colour);
            }
        }
        "remmina" => {
            // One screen reaching into another.
            c.round(x + p(3), y + p(5), p(24), p(19), p(3), 0x4a9d8f);
            c.fill(x + p(6), y + p(8), p(18), p(13), 0xd8f0ec);
            c.round(x + p(14), y + p(17), p(23), p(19), p(3), 0x2f6f66);
            c.fill(x + p(17), y + p(20), p(17), p(13), 0x9fd6cc);
            for k in 0..p(8) {
                c.fill(x + p(20) + k, y + p(22) + k, p(3).max(1), p(3).max(1), 0x1d3f3a);
            }
        }
        "obsidian" => {
            // A purple gem, seen from the side.
            let (cx, top) = (x + p(20), y + p(4));
            for k in 0..p(32) {
                let half = if k < p(10) { k * 2 + p(6) } else { (p(32) - k) * p(18) / p(22).max(1) };
                let half = half.min(p(15));
                let shade = if k < p(10) { 0xa88bef } else { 0x7c5cd6 };
                c.fill(cx - half, top + k, 2 * half + 1, 1, shade);
            }
            c.fill(cx - p(1), top + p(10), p(2).max(1), p(20), 0x4c3592);
        }
        "rustyteams" => {
            // A violet tile with a white T, for the chat client.
            c.round(x + p(4), y + p(4), p(32), p(32), p(7), 0x5b5fc7);
            c.fill(x + p(11), y + p(11), p(18), p(5), 0xffffff);
            c.fill(x + p(17), y + p(11), p(6), p(19), 0xffffff);
        }
        "zed" => {
            // A bold Z in a dark tile.
            c.round(x + p(4), y + p(4), p(32), p(32), p(6), 0x1f2937);
            c.fill(x + p(11), y + p(11), p(18), p(4), 0x3b9cf2);
            c.fill(x + p(11), y + p(25), p(18), p(4), 0x3b9cf2);
            for k in 0..p(14) {
                c.fill(x + p(26) - k * p(14) / p(14).max(1), y + p(13) + k, p(4).max(2), 1, 0x3b9cf2);
            }
        }
        "tn5250j" => {
            // A beige green-screen terminal.
            c.round(x + p(3), y + p(4), p(34), p(27), p(4), 0xd8d0b0);
            c.fill(x + p(7), y + p(8), p(26), p(19), 0x0f2a14);
            for (k, w) in [(11, 14), (16, 20), (21, 9)] {
                c.fill(x + p(10), y + p(k), p(w), p(2).max(1), 0x5fe070);
            }
            c.fill(x + p(15), y + p(31), p(10), p(3), 0xb8b090);
            c.round(x + p(9), y + p(34), p(22), p(3), p(1), 0xd8d0b0);
        }
        _ => {
            // Log out: a power sign.
            c.circle(x + p(20), y + p(21), p(14), 0xd25454);
            c.circle(x + p(20), y + p(21), p(10), 0x2f2f2f);
            c.fill(x + p(18), y + p(4), p(4), p(16), 0x2f2f2f);
            c.fill(x + p(19), y + p(6), p(2).max(1), p(14), 0xd25454);
        }
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn a_scrollbar_thumb_follows_the_lines() {
        let mut bar = Scrollbar { track: Rect { x: 90, y: 10, w: SCROLL_W, h: 200 }, total: 100, shown: 25, top: 0 };
        assert_eq!(bar.thumb().map(|t| (t.y, t.h)), Some((10, 50)));
        // Held where it was taken, and dragged to the end and past it.
        let grab = bar.press(95, 20).unwrap();
        assert_eq!((grab, bar.top_at(20, grab)), (10, 0));
        assert_eq!(bar.top_at(170, grab), 75);
        assert_eq!(bar.top_at(900, grab), 75);
        bar.top = 75;
        assert_eq!(bar.thumb().map(|t| t.y), Some(160));
        // A press on the track jumps there; everything shown leaves nothing to take.
        assert_eq!((bar.press(95, 30), bar.press(50, 30)), (Some(25), None));
        bar.total = 20;
        assert!(bar.thumb().is_none() && bar.press(95, 30).is_none());
    }

    #[test]
    fn buttons_shade_and_change_the_pointer() {
        let mut px = vec![0u32; 100 * 40];
        let mut c = Canvas { px: &mut px, w: 100, h: 40 };
        let r = Rect { x: 10, y: 5, w: 60, h: 24 };
        set_pointer((-1, -1), false);
        assert_eq!(shaded(r, BUTTON), BUTTON);
        set_pointer((20, 10), false);
        assert!(shaded(r, BUTTON) > BUTTON);
        set_pointer((20, 10), true);
        assert!(shaded(r, BUTTON) < BUTTON);
        button(&mut c, r, "", BUTTON);
        assert_eq!(spot_at(20, 10).map(|s| s.1), Some(Cursor::Hand));
        assert_eq!(spot_at(0, 0), None);
        set_pointer((-1, -1), false);
    }

    #[test]
    fn the_caret_moves_and_edits_in_the_middle() {
        let (mut t, mut f) = (String::from("satu dua"), TextInput::default());
        let press = |f: &mut TextInput, t: &mut String, b: &[u8], ctrl| assert!(f.key(t, b, ctrl, 64));
        press(&mut f, &mut t, b"\x1b[D", true);
        press(&mut f, &mut t, b"x", false);
        assert_eq!(t, "satu xdua");
        press(&mut f, &mut t, b"\x1b[H", false);
        press(&mut f, &mut t, b"\x1b[3~", false);
        assert_eq!(t, "atu xdua");
        press(&mut f, &mut t, b"\x1b[F", false);
        press(&mut f, &mut t, &[0x7f], true);
        assert_eq!(t, "atu ");
        press(&mut f, &mut t, &[1], true);
        press(&mut f, &mut t, b"z", false);
        assert_eq!(t, "z");
        assert!(!f.key(&mut t, b"\r", false, 64));
    }

    #[test]
    fn a_click_puts_the_caret_and_long_text_is_followed() {
        let mut f = TextInput::default();
        let mut t = String::from("abcdefgh");
        f.click(glyph_w() * 2, 40, &t, false);
        assert!(f.key(&mut t, b"-", false, 64));
        assert_eq!(t, "ab-cdefgh");
        // At the end of a text longer than the field, the last part shows.
        let chars: Vec<char> = t.chars().collect();
        let from = TextInput::default().from(&chars, 4);
        let shown: i32 = chars[from..].iter().map(|&c| width_of(c)).sum();
        assert!(from > 0 && shown <= 4 * glyph_w() && shown + width_of(chars[from - 1]) + 2 > 4 * glyph_w(), "{from}");
        // A shorter text put in its place keeps the caret inside it.
        t = "a".into();
        assert_eq!(f.pos(&t), 1);
    }

    #[test]
    fn double_and_triple_click_select_word_and_all() {
        let mut f = TextInput::default();
        let mut t = String::from("hello world test");
        // Click twice inside "world".
        let dx = text_width("hello wo");
        f.click(dx, 40, &t, false);
        assert_eq!(f.selection(t.chars().count()), None);
        f.click(dx, 40, &t, false);
        assert_eq!(f.selection(t.chars().count()), Some((6, 11)));
        // Third click selects all.
        f.click(dx, 40, &t, false);
        assert_eq!(f.selection(t.chars().count()), Some((0, 16)));
        // Typing replaces the selection.
        assert!(f.key(&mut t, b"X", false, 64));
        assert_eq!(t, "X");
    }

    #[test]
    fn a_scrolled_list_glides_and_comes_to_rest() {
        let mut g = Glide::default();
        assert_eq!((g.offset(), g.step()), (0, false));
        g.moved(1000);
        assert!(g.offset() > 0 && g.offset() <= BEHIND);
        std::thread::sleep(GLIDE);
        assert_eq!(g.offset(), 0);
        assert!(g.step() && !g.step() && !g.active());
    }
}
