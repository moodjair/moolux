//! Windows move when they open, close, are put away, brought back or maximized, and
//! workspaces slide. Only the picture moves: focus, clicks and sizes are those of the end
//! from the first moment, and whatever comes next cuts the movement short.
//!
//! Nothing here runs between movements: the changes are found by comparing the windows with
//! those of the last turn of the main loop.

use std::time::{Duration, Instant};

use wayland_server::backend::ObjectId;
use wayland_server::Resource;

use super::menu::ease_out;
use super::{State, PANEL_H, TITLE_H};
use crate::canvas::{mix, Canvas};
use crate::ui::Rect;

/// A frame that takes longer than this is late; after `LATE` of them in a row the rest of
/// the movement is left out, as stuttering looks worse than no movement.
const SLOW: Duration = Duration::from_millis(33);
const LATE: u8 = 3;
/// How much smaller a window is when it begins to open, in thousandths.
const SMALLER: i32 = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Open,
    Close,
    /// Into its button on the panel, and out of it.
    PutAway,
    BringBack,
    /// From one place and size to another.
    Move,
}

impl Kind {
    fn lasts(self) -> Duration {
        Duration::from_millis(match self {
            Kind::Open => 140,
            Kind::Close => 110,
            Kind::PutAway | Kind::BringBack => 180,
            Kind::Move => 160,
        })
    }
}

/// What a window looked like on the last turn.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    id: ObjectId,
    /// Title bar included.
    frame: Rect,
    minimized: bool,
    big: bool,
    full: bool,
}

struct Running {
    id: ObjectId,
    kind: Kind,
    since: Instant,
    /// The other end of the movement: the panel button, or the place before.
    other: Rect,
    /// A closed window has no picture of its own any more: the last one shown, and the part
    /// of the screen it was taken from.
    last: Option<(Vec<u32>, Rect)>,
}

struct Slide {
    before: Vec<u32>,
    /// 1: the new workspace comes in from the right, -1 from the left.
    way: i32,
    since: Instant,
}

const SLIDE: Duration = Duration::from_millis(200);

#[derive(Default)]
pub struct Motions {
    seen: Vec<Seen>,
    desk: usize,
    running: Vec<Running>,
    slide: Option<Slide>,
    late: u8,
    /// Frames of the movement under way: how many, all their time, the longest.
    frames: (u32, Duration, Duration),
}

/// While this file exists, what each movement took is added to the one after it.
const TRACE: &str = "/run/desk-trace-motion";
const TRACED: &str = "/run/desk-motion.log";

fn done(since: Instant, lasts: Duration) -> f32 {
    since.elapsed().as_secs_f32() / lasts.as_secs_f32()
}

fn between(a: Rect, b: Rect, t: f32) -> Rect {
    let go = |a: i32, b: i32| a + ((b - a) as f32 * t).round() as i32;
    Rect { x: go(a.x, b.x), y: go(a.y, b.y), w: go(a.w, b.w).max(1), h: go(a.h, b.h).max(1) }
}

/// `r` made smaller around its middle.
fn smaller(r: Rect) -> Rect {
    let (dx, dy) = (r.w * SMALLER / 2000, r.h * SMALLER / 2000);
    Rect { x: r.x + dx, y: r.y + dy, w: r.w - 2 * dx, h: r.h - 2 * dy }
}

/// Where a window whose place is `frame` is drawn `t` (0 to 1) of the way, and how solid.
fn place(kind: Kind, frame: Rect, other: Rect, t: f32) -> (Rect, u32) {
    let e = ease_out(t);
    let solid = |part: f32| (part.clamp(0.0, 1.0) * 255.0) as u32;
    match kind {
        Kind::Open => (between(smaller(frame), frame, e), solid(e)),
        Kind::Close => (between(frame, smaller(frame), e), solid(1.0 - e)),
        // Solid most of the way, so that one sees where it goes.
        Kind::PutAway => (between(frame, other, e), solid(1.5 * (1.0 - e))),
        Kind::BringBack => (between(other, frame, e), solid(1.5 * e)),
        Kind::Move => (between(other, frame, e), 255),
    }
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// The part of `r` on a screen of `w` x `h`.
fn on_screen(r: Rect, w: i32, h: i32) -> Rect {
    let (x, y) = (r.x.max(0), r.y.max(0));
    Rect { x, y, w: ((r.x + r.w).min(w) - x).max(0), h: ((r.y + r.h).min(h) - y).max(0) }
}

/// Draw `picture`, taken from `from` (a part of `frame`), where that part falls once `frame`
/// is stretched to `to`.
fn stretched(c: &mut Canvas, picture: &[u32], from: Rect, frame: Rect, to: Rect, alpha: u32) {
    if from.w <= 0 || from.h <= 0 || frame.w <= 0 || frame.h <= 0 || picture.len() < (from.w * from.h) as usize {
        return;
    }
    let across = |v: i32| to.x + ((v - frame.x) as i64 * to.w as i64 / frame.w as i64) as i32;
    let down = |v: i32| to.y + ((v - frame.y) as i64 * to.h as i64 / frame.h as i64) as i32;
    let (x0, x1, y0, y1) = (across(from.x), across(from.x + from.w), down(from.y), down(from.y + from.h));
    let (w, h) = ((x1 - x0).max(1), (y1 - y0).max(1));
    let (left, right) = (x0.max(0), x1.min(c.w));
    if left >= right {
        return;
    }
    let columns: Vec<usize> = (left..right).map(|x| ((x - x0) as i64 * from.w as i64 / w as i64) as usize).collect();
    for y in y0.max(0)..y1.min(c.h) {
        let row = ((y - y0) as i64 * from.h as i64 / h as i64) as usize * from.w as usize;
        let at = (y * c.w + left) as usize;
        let out = &mut c.px[at..at + columns.len()];
        if alpha >= 255 {
            for (px, &k) in out.iter_mut().zip(&columns) {
                *px = picture[row + k];
            }
        } else {
            for (px, &k) in out.iter_mut().zip(&columns) {
                *px = mix(*px, picture[row + k], alpha);
            }
        }
    }
}

/// Rows `top..bottom` of `px`, pushed aside by those of `before`.
fn slid(px: &mut [u32], before: &[u32], w: usize, (top, bottom): (usize, usize), way: i32, t: f32) {
    let gone = ((w as f32 * ease_out(t)) as usize).min(w);
    for y in top..bottom {
        let (row, old) = (&mut px[y * w..(y + 1) * w], &before[y * w..(y + 1) * w]);
        if way > 0 {
            row.copy_within(..gone, w - gone);
            row[..w - gone].copy_from_slice(&old[gone..]);
        } else {
            row.copy_within(w - gone.., 0);
            row[gone..].copy_from_slice(&old[..w - gone]);
        }
    }
}

impl Motions {
    pub fn active(&self) -> bool {
        self.slide.is_some() || !self.running.is_empty()
    }

    fn finish(&mut self) {
        (self.slide, self.late) = (None, 0);
        self.running.clear();
    }

    /// Ends what has arrived; true if something did, as the last frame is still to be drawn.
    pub fn tick(&mut self) -> bool {
        let before = self.running.len() + self.slide.is_some() as usize;
        self.running.retain(|r| done(r.since, r.kind.lasts()) < 1.0);
        self.slide = self.slide.take().filter(|s| done(s.since, SLIDE) < 1.0);
        let ended = before != self.running.len() + self.slide.is_some() as usize;
        if ended && !self.active() {
            self.report("done");
        }
        ended
    }

    fn report(&mut self, how: &str) {
        let (n, all, longest) = std::mem::take(&mut self.frames);
        if n > 0 && std::fs::metadata(TRACE).is_ok() {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(TRACED) {
                use std::io::Write;
                let ms = |d: Duration| d.as_secs_f32() * 1000.0;
                let _ = writeln!(f, "{}: {} frames, {:.1} ms on average, {:.1} ms at most", how, n, ms(all / n), ms(longest));
            }
        }
    }

    /// How long the last frame of a movement took to draw and show.
    pub fn took(&mut self, time: Duration) -> bool {
        self.frames = (self.frames.0 + 1, self.frames.1 + time, self.frames.2.max(time));
        self.late = if time > SLOW { self.late + 1 } else { 0 };
        let stop = self.late >= LATE;
        if stop {
            self.report("cut short");
            self.finish();
        }
        stop
    }

    fn start(&mut self, id: ObjectId, kind: Kind, other: Rect, last: Option<(Vec<u32>, Rect)>) {
        self.running.retain(|r| r.id != id);
        self.running.push(Running { id, kind, since: Instant::now(), other, last });
    }

    /// Whether a minimized window is still on its way to the panel.
    pub fn leaving(&self, id: &ObjectId) -> bool {
        self.running.iter().any(|r| r.kind == Kind::PutAway && r.id == *id)
    }

    /// Where the window that stands at `frame` is to be drawn now, and how solid; none when
    /// it is not moving.
    pub fn of(&self, id: &ObjectId, frame: Rect) -> Option<(Rect, u32)> {
        let r = self.running.iter().find(|r| r.id == *id && r.last.is_none())?;
        Some(place(r.kind, frame, r.other, done(r.since, r.kind.lasts())))
    }

    /// The windows that are gone, on their way out.
    pub fn draw_gone(&self, c: &mut Canvas) {
        for r in &self.running {
            if let Some((picture, from)) = &r.last {
                let (to, alpha) = place(r.kind, r.other, r.other, done(r.since, r.kind.lasts()));
                stretched(c, picture, *from, r.other, to, alpha);
            }
        }
    }

    /// The workspaces passing by; `rows`: the part of the screen that moves.
    pub fn draw_slide(&self, c: &mut Canvas, rows: (i32, i32)) {
        if let Some(s) = self.slide.as_ref().filter(|s| s.before.len() == c.px.len()) {
            let rows = (rows.0.clamp(0, c.h) as usize, rows.1.clamp(rows.0.max(0), c.h) as usize);
            slid(c.px, &s.before, c.w as usize, rows, s.way, done(s.since, SLIDE));
        }
    }
}

/// Draw a window that is moving: `paint` draws it at its real place, from where its picture
/// is taken and put where the movement has it.
pub fn moving(c: &mut Canvas, frame: Rect, (to, alpha): (Rect, u32), shadow: i32, paint: impl FnOnce(&mut Canvas)) {
    // What `paint` may touch: the frame with its border.
    let area = Rect { x: frame.x - 2, y: frame.y - 2, w: frame.w + 4, h: frame.h + 4 };
    let under = c.copy_rect(area.x, area.y, area.w, area.h);
    paint(c);
    let from = on_screen(frame, c.w, c.h);
    let picture = c.copy_rect(from.x, from.y, from.w, from.h);
    c.fade_rect(area.x, area.y, area.w, area.h, &under, 0);
    c.shadow(to.x, to.y, to.w, to.h, (shadow * alpha as i32 / 255).max(1));
    stretched(c, &picture, from, frame, to, alpha);
}

impl State {
    /// The place on the panel a window goes to when it is put away.
    fn button_of(&self, i: usize) -> Rect {
        if !self.is_modern() {
            if let Some(k) = self.tasks().iter().position(|&t| t == i) {
                let w = self.task_width();
                return Rect { x: self.tasks_left() + k as i32 * w, y: self.bar_top() + 4, w: w - 6, h: PANEL_H - 8 };
            }
        }
        Rect { x: self.screen.0 / 2 - 24, y: self.screen.1 - 40, w: 48, h: 36 }
    }

    /// Compare the windows with the last turn and set moving what changed. `back` still
    /// holds the picture shown last; `on`: somebody can see the screen.
    pub(super) fn watch_motion(&mut self, back: &[u32], on: bool) {
        let desk = self.ext.desks.current;
        let now: Vec<Seen> = self
            .windows
            .iter()
            .filter(|w| w.desk == desk)
            .filter_map(|w| {
                let (ww, wh) = Self::size_of(&w.surface);
                let frame = Rect { x: w.x, y: w.y - TITLE_H, w: ww, h: wh + TITLE_H };
                (ww > 0).then(|| Seen { id: w.surface.id(), frame, minimized: w.minimized, big: w.restore.is_some(), full: w.full.is_some() })
            })
            .collect();
        let was = self.motion.desk;
        if desk == was && now == self.motion.seen {
            return;
        }
        let before = std::mem::replace(&mut self.motion.seen, now);
        self.motion.desk = desk;
        let full = before.iter().chain(&self.motion.seen).any(|s| s.full && !s.minimized);
        let still = !on || full || self.greeting() || self.screen_locked || self.ext.quick.overview;
        if still || !self.animations_on() {
            self.motion.finish();
            return;
        }
        if desk != was {
            self.motion.finish();
            self.motion.slide = Some(Slide { before: back.to_vec(), way: if desk > was { 1 } else { -1 }, since: Instant::now() });
            return;
        }
        let held = self.drag.is_some() || self.resize.is_some() || self.settle.is_some();
        let (w, h) = self.screen;
        for s in self.motion.seen.clone() {
            let old = before.iter().find(|o| o.id == s.id);
            let (kind, other) = match old {
                None if !s.minimized => (Kind::Open, s.frame),
                Some(o) if o.minimized != s.minimized => {
                    let Some(i) = self.windows.iter().position(|w| w.surface.id() == s.id) else { continue };
                    (if s.minimized { Kind::PutAway } else { Kind::BringBack }, self.button_of(i))
                }
                // Maximized, given back, or from one half of the screen to the other.
                Some(o) if !held && !s.minimized && (o.big != s.big || s.big && o.frame.x != s.frame.x) => (Kind::Move, o.frame),
                _ => continue,
            };
            self.motion.start(s.id, kind, other, None);
        }
        for (n, o) in before.iter().enumerate() {
            if o.minimized || self.motion.seen.iter().any(|s| s.id == o.id) {
                continue;
            }
            // Another window over it would be in the picture too.
            if before[n + 1..].iter().any(|above| !above.minimized && overlap(&above.frame, &o.frame)) {
                continue;
            }
            let from = on_screen(o.frame, w, h);
            if back.len() == (w * h) as usize && from.w > 0 && from.h > 0 {
                let picture = (from.y..from.y + from.h).flat_map(|y| &back[(y * w + from.x) as usize..(y * w + from.x + from.w) as usize]).copied().collect();
                self.motion.start(o.id.clone(), Kind::Close, o.frame, Some((picture, from)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Rect = Rect { x: 100, y: 50, w: 400, h: 300 };
    const BUTTON: Rect = Rect { x: 250, y: 760, w: 160, h: 32 };

    #[test]
    fn every_movement_ends_where_the_window_is() {
        for kind in [Kind::Open, Kind::BringBack, Kind::Move] {
            assert_eq!(place(kind, FRAME, BUTTON, 1.0), (FRAME, 255), "{:?}", kind);
        }
        assert_eq!(place(Kind::Move, FRAME, BUTTON, 0.0), (BUTTON, 255));
        assert_eq!(place(Kind::PutAway, FRAME, BUTTON, 1.0), (BUTTON, 0));
        assert_eq!(place(Kind::Open, FRAME, FRAME, 0.0), (Rect { x: 108, y: 56, w: 384, h: 288 }, 0));
        assert_eq!(place(Kind::Close, FRAME, FRAME, 0.0), (FRAME, 255));
        assert_eq!(place(Kind::Close, FRAME, FRAME, 1.0).1, 0);
    }

    #[test]
    fn a_picture_at_its_own_size_is_unchanged_and_never_leaves_the_screen() {
        let mut px = vec![0u32; 20 * 10];
        let mut c = Canvas { px: &mut px, w: 20, h: 10 };
        let picture: Vec<u32> = (1..=12).collect();
        let r = Rect { x: 3, y: 2, w: 4, h: 3 };
        stretched(&mut c, &picture, r, r, r, 255);
        assert_eq!(c.copy_rect(3, 2, 4, 3), picture);
        // Half of the window is off the screen, and it is being stretched over all of it.
        let frame = Rect { x: -4, y: 2, w: 8, h: 3 };
        for to in [Rect { x: -50, y: -50, w: 200, h: 200 }, Rect { x: 19, y: 9, w: 1, h: 1 }, Rect { x: 500, y: 500, w: 9, h: 9 }] {
            stretched(&mut c, &picture, on_screen(frame, 20, 10), frame, to, 128);
        }
    }

    #[test]
    fn moving_leaves_what_is_around_it() {
        let mut px = vec![7u32; 60 * 60];
        let mut c = Canvas { px: &mut px, w: 60, h: 60 };
        let frame = Rect { x: 20, y: 20, w: 20, h: 20 };
        // Not yet visible: nothing but the faintest shadow may be left behind.
        moving(&mut c, frame, (frame, 0), 14, |c| c.fill(20, 20, 20, 20, 0xffffff));
        assert!(c.px.iter().all(|&p| p <= 7));
        moving(&mut c, frame, (frame, 255), 14, |c| c.fill(20, 20, 20, 20, 0xffffff));
        assert!(c.copy_rect(20, 20, 20, 20).iter().all(|&p| p == 0xffffff));
    }

    #[test]
    fn workspaces_slide_within_their_rows() {
        let (w, old) = (10usize, vec![1u32; 30]);
        for way in [1, -1] {
            let mut px = vec![2u32; 30];
            slid(&mut px, &old, w, (1, 2), way, 0.0);
            assert_eq!((px[0], px[10], px[19], px[20]), (2, 1, 1, 2), "at first the old one, other rows untouched");
            let mut px = vec![2u32; 30];
            slid(&mut px, &old, w, (0, 3), way, 1.0);
            assert!(px.iter().all(|&p| p == 2));
        }
        let mut px = vec![2u32; 10];
        slid(&mut px, &old[..10], w, (0, 1), 1, 0.2063);
        assert_eq!((px[0], px[9]), (1, 2), "coming in from the right");
    }

    #[test]
    fn a_screen_that_cannot_keep_up_skips_the_rest() {
        let mut m = Motions { slide: Some(Slide { before: vec![], way: 1, since: Instant::now() }), ..Motions::default() };
        let slow = Duration::from_millis(50);
        assert!(!m.took(slow) && !m.took(slow) && !m.took(Duration::from_millis(5)), "one good frame starts the count again");
        assert!(!m.took(slow) && !m.took(slow) && m.took(slow));
        assert!(!m.active());
    }
}
