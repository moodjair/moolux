//! Keyboards, mice and tablets, read straight from /dev/input/event*.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

mod touchpad;
pub use touchpad::Pads;
use touchpad::Touchpad;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const EV_SW: u16 = 5;
const EV_LED: u16 = 0x11;
const EVIOCGRAB: u64 = 0x4004_4590;
/// EVIOCGABS(axis): struct input_absinfo, six ints.
const EVIOCGABS: u64 = 0x8018_4540;
/// EVIOCGBIT(0) and EVIOCGBIT(EV_KEY): which kinds of events, and which keys, a device has.
const EVIOCGBIT_EV: u64 = 0x8004_4520;
const EVIOCGBIT_KEY: u64 = 0x8060_4521;
/// EVIOCGPROP: bit 1 (INPUT_PROP_DIRECT) is a screen that is touched where it shows.
const EVIOCGPROP: u64 = 0x8004_4509;
const BTN_LEFT: u16 = 0x110;
const BTN_TOUCH: u16 = 0x14a;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const BTN_TOOL_PEN: u16 = 0x140;
const BTN_TOOL_FINGER: u16 = 0x145;
/// The stylus's side button.
const BTN_STYLUS: u16 = 0x14b;
/// Keys held together with others, not typing: Ctrl, Shift, Alt and Super.
const MODIFIERS: [u16; 8] = [29, 42, 54, 56, 97, 100, 125, 126];

#[derive(Debug)]
pub enum Event {
    Key { code: u32, down: bool, repeat: bool },
    Button { code: u32, down: bool, touch: bool },
    Move { dx: i32, dy: i32 },
    /// Absolute position, as fractions of the screen. `touch`: from a touch screen.
    Place { x: Option<f64>, y: Option<f64>, touch: bool },
    /// A finger beside the first one on a touch screen, as fractions of the screen. The
    /// first goes the way of `Place` and `Button`; these are for programs that want touches.
    Finger { slot: u32, phase: Phase, x: f64, y: f64 },
    /// Whole notches of a wheel, down positive (the remote screen, a finger's swipe).
    Wheel(i32),
    /// A mouse's wheel or a touchpad, in 120ths of a notch: down and right positive.
    Scroll { down: i32, right: i32 },
    /// A laptop's lid was closed or opened.
    Lid { closed: bool },
    /// Three fingers swiped across a touchpad: -1 to the left, 1 to the right.
    Swipe(i32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// How many fingers are followed at once.
const FINGERS: usize = 10;

/// One finger of a screen that reports several (multi-touch protocol B).
#[derive(Clone, Copy, Default)]
struct Slot {
    active: bool,
    started: bool,
    ended: bool,
    changed: bool,
    /// Its "down" was passed on.
    told: bool,
    x: Option<f64>,
    y: Option<f64>,
}

/// The fingers of a multi-touch screen: which slot the next report is about, which finger
/// came first (it is the pointer), and the ranges of the axes.
#[derive(Default)]
pub struct Fingers {
    slot: usize,
    slots: [Slot; FINGERS],
    first: Option<usize>,
    abs: [(i32, i32); 2],
}

impl Fingers {
    fn take(&mut self, code: u16, value: i32) {
        let at = |v: i32, (min, max): (i32, i32)| (max > min).then(|| (v - min) as f64 / (max - min) as f64);
        match code {
            ABS_MT_SLOT => self.slot = (value.max(0) as usize).min(FINGERS - 1),
            ABS_MT_TRACKING_ID => {
                let s = &mut self.slots[self.slot];
                if value >= 0 {
                    *s = Slot { active: true, started: true, ..Slot::default() };
                    self.first.get_or_insert(self.slot);
                } else if s.active {
                    s.ended = true;
                }
            }
            ABS_MT_POSITION_X => {
                self.slots[self.slot].x = at(value, self.abs[0]);
                self.slots[self.slot].changed = true;
            }
            ABS_MT_POSITION_Y => {
                self.slots[self.slot].y = at(value, self.abs[1]);
                self.slots[self.slot].changed = true;
            }
            _ => {}
        }
    }

    /// At the end of a report: what the fingers other than the first did.
    fn report(&mut self, out: &mut Vec<Event>) {
        for (n, s) in self.slots.iter_mut().enumerate() {
            let is_first = self.first == Some(n);
            if s.ended {
                if s.told {
                    out.push(Event::Finger { slot: n as u32, phase: Phase::Up, x: s.x.unwrap_or(0.0), y: s.y.unwrap_or(0.0) });
                }
                if is_first {
                    self.first = None;
                }
                *s = Slot::default();
                continue;
            }
            if !s.active || is_first {
                s.changed = false;
                continue;
            }
            if let (Some(x), Some(y)) = (s.x, s.y) {
                if !s.told && s.started {
                    s.told = true;
                    out.push(Event::Finger { slot: n as u32, phase: Phase::Down, x, y });
                } else if s.told && s.changed {
                    out.push(Event::Finger { slot: n as u32, phase: Phase::Move, x, y });
                }
            }
            s.changed = false;
        }
    }
}

pub struct Device {
    number: u32,
    pub file: File,
    abs: [(i32, i32); 2],
    /// What arrived since the last report end (EV_SYN): a touch screen sends "touched"
    /// before the place, so buttons wait for the place of the same report.
    place: (Option<f64>, Option<f64>),
    buttons: Vec<Event>,
    /// The report's wheel movement: vertical and horizontal, in notches and in the finer
    /// 120ths, which a device that has them sends beside the notches.
    notches: [i32; 2],
    fine: [i32; 2],
    /// A touch screen: its presses become taps, swipes and long presses.
    touch: bool,
    pad: Option<Touchpad>,
    /// It has a stylus.
    pen: bool,
    /// A touch that began while a stylus was near, ignored until it ends.
    palm: bool,
    /// Pending relative mouse delta in the current EV_SYN report.
    rel: (i32, i32),
    /// Adaptive pointer acceleration state (libinput-style) for relative mice.
    accel: MouseAccel,
    /// The fingers, when a touch screen reports more than one.
    fingers: Fingers,
}

/// Pointer acceleration off (`pointer_accel=off` in Settings > Touchpad): one count is one
/// pixel (times the speed), which tests and people with a steady hand like.
static FLAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_flat(on: bool) {
    FLAT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Libinput-inspired adaptive pointer acceleration for relative mice:
/// slow motion is damped slightly for pixel precision; fast sweeps accelerate smoothly.
#[derive(Default)]
struct MouseAccel {
    last_us: u64,
    rem_x: f64,
    rem_y: f64,
}

impl MouseAccel {
    /// Gain curve matching libinput's default adaptive profile (accel_speed = 0.0).
    /// `v` is raw counts per millisecond.
    fn factor(v: f64) -> f64 {
        if v <= 0.0 {
            1.0
        } else if v < 0.15 {
            // Precision zone: gentle damping for fine targeting.
            0.55 + (v / 0.15) * 0.30
        } else if v < 0.75 {
            // Normal cruise zone: smooth ramp through 1.0x.
            0.85 + ((v - 0.15) / 0.60) * 0.35
        } else {
            // Fast sweep zone: smooth acceleration capped at 2.3x.
            (1.20 + ((v - 0.75) / 2.25) * 1.10).min(2.30)
        }
    }

    fn apply(&mut self, dx: i32, dy: i32, time_us: u64, speed_pct: i32) -> (i32, i32) {
        let dt_us = if self.last_us == 0 || time_us <= self.last_us {
            8_000
        } else {
            let diff = time_us - self.last_us;
            if diff > 200_000 {
                // Idle pause: reset sub-pixel remainder and assume nominal 125 Hz interval.
                self.rem_x = 0.0;
                self.rem_y = 0.0;
                8_000
            } else {
                diff.clamp(2_000, 80_000)
            }
        };
        self.last_us = time_us;
        let dt_ms = dt_us as f64 / 1_000.0;
        let v = ((dx as f64).hypot(dy as f64)) / dt_ms;
        let curve = if FLAT.load(std::sync::atomic::Ordering::Relaxed) { 1.0 } else { Self::factor(v) };
        let gain = curve * (speed_pct.clamp(20, 400) as f64 / 100.0);
        let fx = dx as f64 * gain + self.rem_x;
        let fy = dy as f64 * gain + self.rem_y;
        let ox = fx.trunc() as i32;
        let oy = fy.trunc() as i32;
        self.rem_x = fx - ox as f64;
        self.rem_y = fy - oy as f64;
        (ox, oy)
    }
}

/// Join runs of pointer movements that came in together: the applications are told once
/// where it went, not every step of a fast mouse.
pub fn coalesce(events: &mut Vec<Event>) {
    let mut kept: Vec<Event> = Vec::with_capacity(events.len());
    for e in events.drain(..) {
        match (kept.last_mut(), e) {
            (Some(Event::Move { dx, dy }), Event::Move { dx: more_x, dy: more_y }) => (*dx, *dy) = (dx.saturating_add(more_x), dy.saturating_add(more_y)),
            (_, e) => kept.push(e),
        }
    }
    *events = kept;
}

/// On a turned screen, a touch or a tablet tells places of the panel, not of the picture:
/// turn them back. `at` keeps the panel's place, as only what changed is told.
pub fn turn(events: &mut [Event], turn: u32, at: &mut (f64, f64)) {
    for e in events {
        if let Event::Finger { x, y, .. } = e {
            let (px, py) = (*x, *y);
            (*x, *y) = match turn {
                90 => (py, 1.0 - px),
                180 => (1.0 - px, 1.0 - py),
                270 => (1.0 - py, px),
                _ => (px, py),
            };
            continue;
        }
        if let Event::Place { x, y, .. } = e {
            at.0 = x.unwrap_or(at.0);
            at.1 = y.unwrap_or(at.1);
            let (px, py) = *at;
            let turned = match turn {
                90 => (py, 1.0 - px),
                180 => (1.0 - px, 1.0 - py),
                270 => (1.0 - py, px),
                _ => continue,
            };
            (*x, *y) = (Some(turned.0), Some(turned.1));
        }
    }
}

/// Add the devices that are not open yet: drivers can take a while, and things get plugged in.
pub fn scan(found: &mut Vec<Device>) {
    for n in 0..32 {
        if found.iter().any(|d| d.number == n) {
            continue;
        }
        // Writable too, for the keyboard lights; read-only if that is refused.
        let path = format!("/dev/input/event{}", n);
        let open = |write: bool| OpenOptions::new().read(true).write(write).custom_flags(libc::O_NONBLOCK).open(&path);
        let Ok(file) = open(true).or_else(|_| open(false)) else {
            continue;
        };
        let mut abs = [(0, 0); 2];
        let mut res = [0; 2];
        for (axis, range) in abs.iter_mut().enumerate() {
            let mut info = [0i32; 6];
            // SAFETY: the kernel writes six ints.
            if unsafe { libc::ioctl(file.as_raw_fd(), (EVIOCGABS + axis as u64) as _, info.as_mut_ptr()) } == 0 {
                *range = (info[1], info[2]);
                res[axis] = info[5];
            }
        }
        let mut mt_abs = [(0, 0); 2];
        for (axis, range) in mt_abs.iter_mut().enumerate() {
            let mut info = [0i32; 6];
            // SAFETY: as above.
            if unsafe { libc::ioctl(file.as_raw_fd(), (EVIOCGABS + ABS_MT_POSITION_X as u64 + axis as u64) as _, info.as_mut_ptr()) } == 0 {
                *range = (info[1], info[2]);
            }
        }
        let (kind, pen) = kind_of(&file);
        let touch = kind == Kind::Screen;
        let pad = (kind == Kind::Pad).then(|| Touchpad::new((abs[0].0, abs[0].1, res[0]), (abs[1].0, abs[1].1, res[1])));
        // Keep the text console from receiving what is typed on the desktop.
        // SAFETY: a plain integer argument.
        unsafe { libc::ioctl(file.as_raw_fd(), EVIOCGRAB as _, 1) };
        found.push(Device { number: n, file, abs, place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch, pad, pen, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers { abs: mt_abs, ..Fingers::default() } });
    }
}

#[derive(Debug, PartialEq)]
enum Kind {
    /// A screen that is touched where it shows.
    Screen,
    /// A touchpad.
    Pad,
    /// Keyboards, mice and the like.
    Other,
}

/// What a device is, and whether it has a stylus.
fn kind_of(file: &File) -> (Kind, bool) {
    let fd = file.as_raw_fd();
    let (mut kinds, mut keys, mut props) = ([0u8; 4], [0u8; 96], [0u8; 4]);
    // SAFETY: each buffer is as long as the size given in the request.
    unsafe {
        libc::ioctl(fd, EVIOCGBIT_EV as _, kinds.as_mut_ptr());
        libc::ioctl(fd, EVIOCGBIT_KEY as _, keys.as_mut_ptr());
        libc::ioctl(fd, EVIOCGPROP as _, props.as_mut_ptr());
    }
    let pen = keys[BTN_TOOL_PEN as usize / 8] & (1 << (BTN_TOOL_PEN % 8)) != 0;
    (classify(&kinds, &keys, &props), pen)
}

/// Told apart by INPUT_PROP_DIRECT (bit 1) and INPUT_PROP_POINTER (bit 0); else, absolute
/// without relative motion, or with a "touched" key, is a finger, not a mouse. An absolute
/// device with a mouse button and no "touched" key is the mouse of a virtual machine.
fn classify(kinds: &[u8], keys: &[u8], props: &[u8]) -> Kind {
    let has = |bits: &[u8], n: u16| bits[n as usize / 8] & (1 << (n % 8)) != 0;
    let absolute = has(kinds, EV_ABS);
    if has(props, 1) {
        Kind::Screen
    } else if absolute && !has(keys, BTN_TOOL_PEN) && (has(keys, BTN_TOOL_FINGER) || (has(props, 0) && has(keys, BTN_TOUCH))) {
        Kind::Pad
    } else if has(keys, BTN_TOUCH) || (absolute && !has(kinds, EV_REL) && !has(keys, BTN_LEFT)) {
        Kind::Screen
    } else {
        Kind::Other
    }
}

impl Device {
    pub fn read(&mut self, pads: &mut Pads, out: &mut Vec<Event>) {
        const SIZE: usize = std::mem::size_of::<libc::input_event>();
        let mut buf = [0u8; SIZE * 32];
        while let Ok(n) = self.file.read(&mut buf) {
            if n < SIZE {
                break;
            }
            for raw in buf[..n].as_chunks::<SIZE>().0 {
                // SAFETY: the kernel returns whole input_event records.
                let e: libc::input_event = unsafe { std::ptr::read_unaligned(raw.as_ptr().cast()) };
                let time = e.time.tv_sec as u64 * 1_000_000 + e.time.tv_usec as u64;
                if e.type_ == EV_KEY && e.code < 0x100 && e.value != 0 && !MODIFIERS.contains(&e.code) {
                    pads.typed_us = time;
                }
                if self.palm(e.type_, e.code, e.value, pads) {
                    continue;
                }
                // What is not the touchpad's goes the common way.
                if !self.pad.as_mut().is_some_and(|pad| pad.take((e.type_, e.code, e.value), time, pads, out)) {
                    self.translate(e.type_, e.code, e.value, time, pads.speed, out);
                }
            }
        }
    }

    /// Note a stylus coming near, and whether this event is of a hand resting on the
    /// screen beside it.
    fn palm(&mut self, kind: u16, code: u16, value: i32, pads: &mut Pads) -> bool {
        if kind == EV_KEY && code == BTN_TOOL_PEN {
            pads.pen = value != 0;
        }
        if self.pen || !self.touch {
            return false;
        }
        if kind == EV_KEY && code == BTN_TOUCH {
            if value != 0 {
                self.palm = pads.pen;
            } else if std::mem::take(&mut self.palm) {
                // Its release goes too, and whatever place came with it.
                self.place = (None, None);
                return true;
            }
        }
        if self.palm {
            self.place = (None, None);
        }
        self.palm
    }

    fn translate(&mut self, kind: u16, code: u16, value: i32, time: u64, speed: i32, out: &mut Vec<Event>) {
        match kind {
            // 0x110.. are mouse buttons, 0x14a is a touch.
            EV_KEY if (0x110..0x120).contains(&code) => self.buttons.push(Event::Button { code: code as u32, down: value != 0, touch: self.touch }),
            // A stylus draws, as a mouse does: its strokes are never swipes.
            EV_KEY if code == BTN_TOUCH => {
                self.touch = !self.pen;
                self.buttons.push(Event::Button { code: 0x110, down: value != 0, touch: self.touch });
            }
            EV_KEY if code == BTN_STYLUS => self.buttons.push(Event::Button { code: 0x111, down: value != 0, touch: false }),
            EV_KEY if code < 0x100 => out.push(Event::Key { code: code as u32, down: value != 0, repeat: value == 2 }),
            // Switch 0 is the lid.
            EV_SW if code == 0 => out.push(Event::Lid { closed: value != 0 }),
            EV_REL if code == 0 => self.rel.0 = self.rel.0.saturating_add(value),
            EV_REL if code == 1 => self.rel.1 = self.rel.1.saturating_add(value),
            EV_REL if code == 8 => self.notches[0] -= value,
            EV_REL if code == 6 => self.notches[1] += value,
            EV_REL if code == 11 => self.fine[0] -= value,
            EV_REL if code == 12 => self.fine[1] += value,
            EV_ABS if code < 2 => {
                let (min, max) = self.abs[code as usize];
                if max > min {
                    let f = Some((value - min) as f64 / (max - min) as f64);
                    if code == 0 {
                        self.place.0 = f;
                    } else {
                        self.place.1 = f;
                    }
                }
            }
            EV_ABS if (ABS_MT_SLOT..=ABS_MT_TRACKING_ID).contains(&code) => self.fingers.take(code, value),
            // The report is complete: first where, then what was pressed there.
            EV_SYN if code == 0 => {
                if self.rel != (0, 0) {
                    let (rx, ry) = std::mem::take(&mut self.rel);
                    let (dx, dy) = self.accel.apply(rx, ry, time, speed);
                    if (dx, dy) != (0, 0) {
                        out.push(Event::Move { dx, dy });
                    }
                }
                if self.place != (None, None) {
                    let (x, y) = std::mem::take(&mut self.place);
                    out.push(Event::Place { x, y, touch: self.touch });
                }
                out.append(&mut self.buttons);
                if self.touch && !self.pen {
                    self.fingers.report(out);
                }
                let (notches, fine) = (std::mem::take(&mut self.notches), std::mem::take(&mut self.fine));
                let of = |k: usize| if fine[k] != 0 { fine[k] } else { notches[k] * 120 };
                if (of(0), of(1)) != (0, 0) {
                    out.push(Event::Scroll { down: of(0), right: of(1) });
                }
            }
            _ => {}
        }
    }

    /// Num Lock (bit 16 of the modifier state) and Caps Lock (bit 2) on the keyboard's lights.
    pub fn show_locks(&mut self, locked: u32) {
        let mut bytes = Vec::new();
        for (led, on) in [(0u16, locked & 16 != 0), (1, locked & 2 != 0)] {
            let e = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_: EV_LED, code: led, value: on as i32 };
            // SAFETY: input_event is plain data.
            bytes.extend_from_slice(unsafe { std::slice::from_raw_parts((&e as *const libc::input_event).cast::<u8>(), std::mem::size_of::<libc::input_event>()) });
        }
        let syn = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_: EV_SYN, code: 0, value: 0 };
        // SAFETY: as above.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts((&syn as *const libc::input_event).cast::<u8>(), std::mem::size_of::<libc::input_event>()) });
        let _ = self.file.write_all(&bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchscreens_and_touchpads_are_told_apart() {
        let bits = |set: &[u16]| {
            let mut b = vec![0u8; 96];
            set.iter().for_each(|&n| b[n as usize / 8] |= 1 << (n % 8));
            b
        };
        let kind = |kinds: &[u16], keys: &[u16], props: &[u16]| classify(&bits(kinds), &bits(keys), &bits(props));
        // A laptop's I2C precision pad, an older pad without the property, a touch screen,
        // QEMU's tablet, a plain mouse and a drawing tablet.
        assert_eq!(kind(&[EV_KEY, EV_ABS], &[0x110, BTN_TOUCH, BTN_TOOL_FINGER], &[0, 2]), Kind::Pad);
        assert_eq!(kind(&[EV_KEY, EV_ABS], &[BTN_TOUCH, BTN_TOOL_FINGER], &[]), Kind::Pad);
        assert_eq!(kind(&[EV_KEY, EV_ABS], &[BTN_TOUCH, BTN_TOOL_FINGER], &[1]), Kind::Screen);
        assert_eq!(kind(&[EV_KEY, EV_REL, EV_ABS], &[0x110], &[]), Kind::Other);
        // VMware's and QEMU's absolute mice.
        assert_eq!(kind(&[EV_KEY, EV_ABS], &[0x110], &[]), Kind::Other);
        assert_eq!(kind(&[EV_KEY, EV_REL], &[0x110], &[0]), Kind::Other);
        assert_eq!(kind(&[EV_KEY, EV_ABS], &[BTN_TOUCH, BTN_TOOL_PEN], &[0]), Kind::Screen);
    }

    #[test]
    fn places_are_turned_with_the_screen() {
        for (by, want) in [(0, (0.9, 0.2)), (90, (0.2, 0.1)), (180, (0.1, 0.8)), (270, (0.8, 0.9))] {
            let mut at = (0.0, 0.2);
            // Only the new x is told: the y from before still counts.
            let mut events = [Event::Place { x: Some(0.9), y: None, touch: true }];
            turn(&mut events, by, &mut at);
            let Event::Place { x, y, .. } = events[0] else { unreachable!() };
            let (x, y) = (x.unwrap(), if by == 0 { at.1 } else { y.unwrap() });
            assert!((x - want.0).abs() < 1e-9 && (y - want.1).abs() < 1e-9, "{}: {} {}", by, x, y);
        }
    }

    #[test]
    fn a_hand_resting_beside_the_stylus_is_ignored() {
        let file = File::open("/dev/null").unwrap();
        let mut screen = Device { number: 0, file, abs: [(0, 1000); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: true, pad: None, pen: false, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers::default() };
        let mut pads = Pads { pen: true, ..Pads::default() };
        assert!(screen.palm(EV_KEY, BTN_TOUCH, 1, &mut pads));
        assert!(screen.palm(EV_ABS, 0, 500, &mut pads));
        // The pen leaves, but the hand that landed beside it stays ignored until lifted.
        pads.pen = false;
        assert!(screen.palm(EV_SYN, 0, 0, &mut pads));
        assert!(screen.palm(EV_KEY, BTN_TOUCH, 0, &mut pads));
        assert!(!screen.palm(EV_KEY, BTN_TOUCH, 1, &mut pads));
    }

    #[test]
    fn mouse_acceleration_damps_slow_moves_and_boosts_fast_sweeps() {
        let mut accel = MouseAccel::default();
        // Slow 1-count steps every 16 ms (~0.06 counts/ms): damped for precision, remainder carries.
        let mut slow_total = 0;
        for step in 1..=10 {
            slow_total += accel.apply(1, 0, step * 16_000, 100).0;
        }
        assert!(slow_total >= 5 && slow_total < 10, "slow_total={}", slow_total);
        // Fast 20-count sweep in 8 ms (2.5 counts/ms): boosted well above 1:1.
        let (fast_dx, _) = accel.apply(20, 0, 10 * 16_000 + 8_000, 100);
        assert!(fast_dx > 30, "fast_dx={}", fast_dx);
        // Pointer speed setting scales output.
        let mut half = MouseAccel::default();
        let (half_dx, _) = half.apply(20, 0, 8_000, 50);
        assert!(half_dx < fast_dx, "half_dx={} fast_dx={}", half_dx, fast_dx);
    }

    #[test]
    fn the_lid_is_told() {
        let file = File::open("/dev/null").unwrap();
        let mut d = Device { number: 0, file, abs: [(0, 0); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: false, pad: None, pen: false, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers::default() };
        let mut out = Vec::new();
        d.translate(EV_SW, 0, 1, 0, 100, &mut out);
        d.translate(EV_SW, 1, 1, 0, 100, &mut out);
        assert!(matches!(out[..], [Event::Lid { closed: true }]), "{:?}", out);
    }

    #[test]
    fn a_touch_lands_where_it_is_reported() {
        let file = File::open("/dev/null").unwrap();
        let mut d = Device { number: 0, file, abs: [(0, 1000); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: false, pad: None, pen: false, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers::default() };
        let mut out = Vec::new();
        // A touch screen: "touched" first, then the place, then the end of the report.
        for (kind, code, value) in [(EV_KEY, 0x14a, 1), (EV_ABS, 0, 900), (EV_ABS, 1, 500), (EV_SYN, 0, 0)] {
            d.translate(kind, code, value, 0, 100, &mut out);
        }
        assert_eq!(out.len(), 2, "{:?}", out);
        assert!(matches!(out[0], Event::Place { x: Some(x), y: Some(y), touch: true } if x == 0.9 && y == 0.5), "{:?}", out);
        assert!(matches!(out[1], Event::Button { code: 0x110, down: true, touch: true }), "{:?}", out);
    }

    #[test]
    fn movements_join_but_not_across_a_click() {
        let step = |dx| Event::Move { dx, dy: 1 };
        let mut events = vec![step(1), step(2), Event::Button { code: 0x110, down: true, touch: false }, step(3), step(4)];
        coalesce(&mut events);
        assert!(matches!(events[..], [Event::Move { dx: 3, dy: 2 }, Event::Button { .. }, Event::Move { dx: 7, dy: 2 }]), "{:?}", events);
    }

    #[test]
    fn a_second_finger_is_told_apart_from_the_first() {
        let file = File::open("/dev/null").unwrap();
        let mut d = Device { number: 0, file, abs: [(0, 1000); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: true, pad: None, pen: false, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers { abs: [(0, 1000); 2], ..Fingers::default() } };
        let mut out = Vec::new();
        let send = |d: &mut Device, out: &mut Vec<Event>, list: &[(u16, u16, i32)]| {
            for &(kind, code, value) in list {
                d.translate(kind, code, value, 0, 100, out);
            }
        };
        // The first finger down: it is the pointer, nothing more is told.
        send(&mut d, &mut out, &[(EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_TRACKING_ID, 7), (EV_ABS, ABS_MT_POSITION_X, 100), (EV_ABS, ABS_MT_POSITION_Y, 200), (EV_SYN, 0, 0)]);
        assert!(!out.iter().any(|e| matches!(e, Event::Finger { .. })), "{:?}", out);
        // The second one goes down, moves, and lifts.
        send(&mut d, &mut out, &[(EV_ABS, ABS_MT_SLOT, 1), (EV_ABS, ABS_MT_TRACKING_ID, 8), (EV_ABS, ABS_MT_POSITION_X, 500), (EV_ABS, ABS_MT_POSITION_Y, 600), (EV_SYN, 0, 0)]);
        send(&mut d, &mut out, &[(EV_ABS, ABS_MT_POSITION_X, 550), (EV_SYN, 0, 0)]);
        send(&mut d, &mut out, &[(EV_ABS, ABS_MT_TRACKING_ID, -1), (EV_SYN, 0, 0)]);
        let fingers: Vec<_> = out.iter().filter_map(|e| if let Event::Finger { slot, phase, x, y } = e { Some((*slot, *phase, *x, *y)) } else { None }).collect();
        assert_eq!(fingers, vec![(1, Phase::Down, 0.5, 0.6), (1, Phase::Move, 0.55, 0.6), (1, Phase::Up, 0.55, 0.6)]);
        // The first lifting ends it too, silently (it is the pointer's button).
        send(&mut d, &mut out, &[(EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_TRACKING_ID, -1), (EV_SYN, 0, 0)]);
        assert_eq!(d.fingers.first, None);
    }

    #[test]
    fn a_stylus_is_not_a_finger() {
        let file = std::fs::File::open("/dev/null").unwrap();
        let mut d = Device { number: 0, file, abs: [(0, 1000); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: false, pad: None, pen: true, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers::default() };
        let mut out = Vec::new();
        for (kind, code, value) in [(EV_KEY, BTN_TOUCH, 1), (EV_ABS, 1, 500), (EV_SYN, 0, 0)] {
            d.translate(kind, code, value, 0, 100, &mut out);
        }
        assert!(matches!(out[0], Event::Place { touch: false, .. }), "{:?}", out);
        assert!(matches!(out[1], Event::Button { code: 0x110, down: true, touch: false }), "{:?}", out);
    }

    #[test]
    fn a_mouse_button_is_not_a_touch() {
        let file = File::open("/dev/null").unwrap();
        let mut d = Device { number: 0, file, abs: [(0, 1000); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: false, pad: None, pen: false, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers::default() };
        let mut out = Vec::new();
        for (kind, code, value) in [(EV_KEY, 0x110, 1), (EV_ABS, 0, 100), (EV_SYN, 0, 0)] {
            d.translate(kind, code, value, 0, 100, &mut out);
        }
        assert!(matches!(out[0], Event::Place { touch: false, .. }), "{:?}", out);
        assert!(matches!(out[1], Event::Button { code: 0x110, down: true, touch: false }), "{:?}", out);
    }

    #[test]
    fn a_wheel_is_counted_once_in_its_finest_measure() {
        let file = File::open("/dev/null").unwrap();
        let mut d = Device { number: 0, file, abs: [(0, 1000); 2], place: (None, None), buttons: Vec::new(), notches: [0; 2], fine: [0; 2], touch: false, pad: None, pen: false, palm: false, rel: (0, 0), accel: MouseAccel::default(), fingers: Fingers::default() };
        let mut out = Vec::new();
        // A plain wheel down a notch and right a notch; then a fine one, a fifth of a notch
        // up, and a whole one reported both ways.
        for (kind, code, value) in [(EV_REL, 8, -1), (EV_REL, 6, 1), (EV_SYN, 0, 0), (EV_REL, 11, 24), (EV_SYN, 0, 0), (EV_REL, 8, -1), (EV_REL, 11, -120), (EV_SYN, 0, 0)] {
            d.translate(kind, code, value, 0, 100, &mut out);
        }
        assert!(matches!(out[..], [Event::Scroll { down: 120, right: 120 }, Event::Scroll { down: -24, right: 0 }, Event::Scroll { down: 120, right: 0 }]), "{:?}", out);
    }
}
