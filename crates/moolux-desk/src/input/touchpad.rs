//! A laptop's touchpad: where the fingers are becomes pointer movement, scrolling and
//! clicks, as from a mouse.

use super::{Event, EV_ABS, EV_KEY, EV_SYN};

const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const BTN_LEFT: u16 = 0x110;
const BTN_TOOL_FINGER: u16 = 0x145;
const BTN_TOOL_QUINTTAP: u16 = 0x148;
const BTN_TOUCH: u16 = 0x14a;
const BTN_TOOL_DOUBLETAP: u16 = 0x14d;
const BTN_TOOL_TRIPLETAP: u16 = 0x14e;
const BTN_TOOL_QUADTAP: u16 = 0x14f;

/// Pointer pixels for a millimetre of slow movement.
const PIXELS: f64 = 8.0;
/// Wheel 120ths for a millimetre of two-finger movement: a notch for 5 mm.
const SCROLL: f64 = 24.0;
/// A tap is shorter than this and stays within this many millimetres.
const TAP_US: u64 = 200_000;
const TAP_MM: f64 = 3.0;
/// Three fingers that travel this far sideways are a swipe between workspaces.
const SWIPE_MM: f64 = 25.0;
/// How long after a key the pad is deaf.
const TYPING_US: u64 = 500_000;

/// What the user chose, and when a key was last typed.
#[derive(Debug, Clone, Copy)]
pub struct Pads {
    pub tap: bool,
    pub natural: bool,
    /// Pointer speed in percent.
    pub speed: i32,
    /// Ignore the pad while typing.
    pub typing: bool,
    pub typed_us: u64,
    /// A stylus is over the screen: fingers there are likely the hand holding it.
    pub pen: bool,
}

impl Default for Pads {
    fn default() -> Pads {
        Pads { tap: true, natural: false, speed: 100, typing: true, typed_us: 0, pen: false }
    }
}

impl Pads {
    fn typing_at(&self, time: u64) -> bool {
        self.typing && self.typed_us != 0 && time.saturating_sub(self.typed_us) < TYPING_US
    }
}

#[derive(Default, Clone, Copy)]
struct Finger {
    down: bool,
    x: i32,
    y: i32,
    /// Where it was at the last report.
    last: Option<(i32, i32)>,
}

struct Touch {
    since: u64,
    travel: f64,
    fingers: usize,
    /// It cannot be a tap: a button was pressed, or a key.
    no_tap: bool,
    /// Sideways travel while three fingers were on the pad, and whether it was said.
    swipe: f64,
    swiped: bool,
}

pub struct Touchpad {
    /// Units in a millimetre, across and down.
    res: (f64, f64),
    fingers: [Finger; 10],
    slot: usize,
    /// The pad tells each finger apart; else there is one place for all of them.
    slots: bool,
    single: Finger,
    /// Fingers on the pad, by the tool buttons.
    count: usize,
    touching: bool,
    touch: Option<Touch>,
    /// Physical buttons of this report, and what the pad's one button was taken for.
    buttons: Vec<(u16, bool)>,
    held: Option<u16>,
    move_rest: (f64, f64),
    scroll_rest: (f64, f64),
}

impl Touchpad {
    /// `x` and `y`: minimum, maximum and resolution of the pad's two directions.
    pub fn new(x: (i32, i32, i32), y: (i32, i32, i32)) -> Touchpad {
        // Without a stated resolution, a pad is taken to be 100 by 60 mm.
        let res = |(min, max, res): (i32, i32, i32), mm: f64| if res > 0 { res as f64 } else { ((max - min) as f64 / mm).max(1.0) };
        Touchpad { res: (res(x, 100.0), res(y, 60.0)), fingers: [Finger::default(); 10], slot: 0, slots: false, single: Finger::default(), count: 0, touching: false, touch: None, buttons: Vec::new(), held: None, move_rest: (0.0, 0.0), scroll_rest: (0.0, 0.0) }
    }

    /// Returns whether the event was the pad's.
    pub fn take(&mut self, (kind, code, value): (u16, u16, i32), time: u64, pads: &Pads, out: &mut Vec<Event>) -> bool {
        match (kind, code) {
            (EV_ABS, ABS_X) => self.single.x = value,
            (EV_ABS, ABS_Y) => self.single.y = value,
            (EV_ABS, ABS_MT_SLOT) => self.slot = value.clamp(0, 9) as usize,
            (EV_ABS, ABS_MT_TRACKING_ID) => {
                self.slots = true;
                self.fingers[self.slot] = Finger { down: value >= 0, last: None, ..self.fingers[self.slot] };
            }
            (EV_ABS, ABS_MT_POSITION_X) => (self.slots, self.fingers[self.slot].x) = (true, value),
            (EV_ABS, ABS_MT_POSITION_Y) => (self.slots, self.fingers[self.slot].y) = (true, value),
            (EV_ABS, _) => {}
            (EV_KEY, BTN_TOUCH) => self.touching = value != 0,
            (EV_KEY, BTN_TOOL_FINGER | BTN_TOOL_DOUBLETAP | BTN_TOOL_TRIPLETAP | BTN_TOOL_QUADTAP | BTN_TOOL_QUINTTAP) => {
                let n = match code {
                    BTN_TOOL_FINGER => 1,
                    BTN_TOOL_DOUBLETAP => 2,
                    BTN_TOOL_TRIPLETAP => 3,
                    BTN_TOOL_QUADTAP => 4,
                    _ => 5,
                };
                if value != 0 {
                    self.count = n;
                } else if self.count == n {
                    self.count = 0;
                }
            }
            (EV_KEY, 0x110..=0x117) => self.buttons.push((code, value != 0)),
            (EV_SYN, 0) => self.report(time, pads, out),
            _ => return false,
        }
        true
    }

    /// The finger that moved most since the last report, in millimetres.
    fn movement(&mut self) -> (f64, f64) {
        if !self.slots {
            // One place for all fingers: it jumps when their number changes.
            let changed = self.touch.as_ref().is_some_and(|t| t.fingers != self.count.max(1));
            self.single.down = self.touching;
            if changed {
                self.single.last = None;
            }
        }
        let res = self.res;
        let fingers: &mut [Finger] = if self.slots { &mut self.fingers } else { std::slice::from_mut(&mut self.single) };
        let mut best = (0.0f64, 0.0f64);
        for f in fingers {
            if let (true, Some((x, y))) = (f.down, f.last) {
                let d = ((f.x - x) as f64 / res.0, (f.y - y) as f64 / res.1);
                if d.0.hypot(d.1) > best.0.hypot(best.1) {
                    best = d;
                }
            }
            f.last = f.down.then_some((f.x, f.y));
        }
        best
    }

    fn report(&mut self, time: u64, pads: &Pads, out: &mut Vec<Event>) {
        let down = self.fingers.iter().filter(|f| f.down).count();
        let count = self.count.max(down).max(self.touching as usize);
        let (dx, dy) = self.movement();
        if count > 0 {
            let typing = pads.typing_at(time);
            let t = self.touch.get_or_insert(Touch { since: time, travel: 0.0, fingers: count, no_tap: typing, swipe: 0.0, swiped: false });
            t.fingers = t.fingers.max(count);
            t.travel += dx.hypot(dy);
            t.no_tap |= typing;
            // Three fingers moving sideways: a swipe, said once for each touch.
            if count == 3 && !typing {
                t.swipe += dx;
                if !t.swiped && t.swipe.abs() >= SWIPE_MM {
                    t.swiped = true;
                    out.push(Event::Swipe(if t.swipe < 0.0 { -1 } else { 1 }));
                }
            }
        }
        // A press of the pad's own button: with two fingers the right one, three the middle.
        for (code, pressed) in std::mem::take(&mut self.buttons) {
            let code = match (code, pressed) {
                (BTN_LEFT, true) => {
                    let as_code = BTN_LEFT + if count >= 3 { 2 } else { (count == 2) as u16 };
                    self.held = Some(as_code);
                    as_code
                }
                (BTN_LEFT, false) => self.held.take().unwrap_or(BTN_LEFT),
                _ => code,
            };
            if let Some(t) = &mut self.touch {
                t.no_tap = true;
            }
            out.push(Event::Button { code: code as u32, down: pressed, touch: false });
        }
        if (dx, dy) != (0.0, 0.0) && !pads.typing_at(time) && count != 3 {
            // With the button held a second finger drags; else two fingers scroll.
            if count >= 2 && self.held.is_none() {
                let way = if pads.natural { -SCROLL } else { SCROLL };
                let (down, right) = (whole(&mut self.scroll_rest.0, dy * way), whole(&mut self.scroll_rest.1, dx * way));
                if (down, right) != (0, 0) {
                    out.push(Event::Scroll { down, right });
                }
            } else {
                // Quick strokes go further.
                let fast = 1.0 + ((dx.hypot(dy) - 0.6) * 0.8).clamp(0.0, 2.0);
                let by = PIXELS * fast * pads.speed as f64 / 100.0;
                let (x, y) = (whole(&mut self.move_rest.0, dx * by), whole(&mut self.move_rest.1, dy * by));
                if (x, y) != (0, 0) {
                    out.push(Event::Move { dx: x, dy: y });
                }
            }
        }
        if count == 0 {
            if let Some(t) = self.touch.take() {
                if pads.tap && !t.no_tap && t.travel < TAP_MM && time.saturating_sub(t.since) < TAP_US {
                    let code = 0x110 + (t.fingers.clamp(1, 3) - 1) as u32;
                    out.extend([true, false].map(|down| Event::Button { code, down, touch: false }));
                }
            }
        }
    }
}

/// The whole part of what has added up.
fn whole(rest: &mut f64, more: f64) -> i32 {
    *rest += more;
    let n = rest.trunc();
    *rest -= n;
    n as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1000;
    const SYN: (u16, u16, i32) = (EV_SYN, 0, 0);

    fn pad() -> Touchpad {
        // 100 by 60 mm, 40 units a millimetre.
        Touchpad::new((0, 4000, 40), (0, 2400, 40))
    }

    fn feed(p: &mut Touchpad, pads: &Pads, time: u64, events: &[(u16, u16, i32)]) -> Vec<Event> {
        let mut out = Vec::new();
        events.iter().for_each(|&e| {
            assert!(p.take(e, time, pads, &mut out));
        });
        out
    }

    fn finger(slot: i32, id: i32, x: i32, y: i32) -> [(u16, u16, i32); 4] {
        [(EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_TRACKING_ID, id), (EV_ABS, ABS_MT_POSITION_X, x), (EV_ABS, ABS_MT_POSITION_Y, y)]
    }

    fn key(code: u16, down: bool) -> (u16, u16, i32) {
        (EV_KEY, code, down as i32)
    }

    fn lift(slot: i32) -> [(u16, u16, i32); 2] {
        [(EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_TRACKING_ID, -1)]
    }

    #[test]
    fn three_fingers_swiping_sideways_change_the_workspace_once() {
        let (mut p, pads) = (pad(), Pads::default());
        let mut down = Vec::new();
        for (slot, x) in [(0, 1000), (1, 1200), (2, 1400)] {
            down.extend(finger(slot, slot + 1, x, 1000));
        }
        down.extend([key(BTN_TOUCH, true), key(BTN_TOOL_TRIPLETAP, true), SYN]);
        feed(&mut p, &pads, MS, &down);
        let mut said = Vec::new();
        // 1000 units are 25 mm: slide the three of them 40 mm to the left.
        for step in 1..=8 {
            let mut moves = Vec::new();
            for (slot, x) in [(0, 1000), (1, 1200), (2, 1400)] {
                moves.extend([(EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_POSITION_X, x - step * 200), (EV_ABS, ABS_MT_POSITION_Y, 1000)]);
            }
            moves.push(SYN);
            said.extend(feed(&mut p, &pads, MS * (1 + step as u64) * 50, &moves));
        }
        let swipes: Vec<&Event> = said.iter().filter(|e| matches!(e, Event::Swipe(_))).collect();
        assert!(matches!(swipes[..], [Event::Swipe(-1)]), "{:?}", said);
        // The three fingers did not scroll or move the pointer meanwhile.
        assert!(said.iter().all(|e| matches!(e, Event::Swipe(_))), "{:?}", said);
    }

    #[test]
    fn one_finger_moves_the_pointer_without_jumping_to_it() {
        let (mut p, pads) = (pad(), Pads::default());
        let first = feed(&mut p, &pads, MS, &[&finger(0, 1, 2000, 1000)[..], &[key(BTN_TOUCH, true), key(BTN_TOOL_FINGER, true), SYN]].concat());
        assert!(first.is_empty(), "{:?}", first);
        // Half a millimetre right and down: slow, 8 pixels a millimetre.
        let moved = feed(&mut p, &pads, 2 * MS, &[(EV_ABS, ABS_MT_POSITION_X, 2020), (EV_ABS, ABS_MT_POSITION_Y, 1020), SYN]);
        assert!(matches!(moved[..], [Event::Move { dx, dy }] if (3..=5).contains(&dx) && dx == dy), "{:?}", moved);
        // Far and fast goes further than in proportion.
        let fast = feed(&mut p, &pads, 3 * MS, &[(EV_ABS, ABS_MT_POSITION_X, 2420), SYN]);
        assert!(matches!(fast[..], [Event::Move { dx, dy: 0 }] if dx > 80), "{:?}", fast);
    }

    #[test]
    fn taps_click_by_the_number_of_fingers() {
        let (mut p, mut pads) = (pad(), Pads::default());
        let one = [&finger(0, 1, 2000, 1000)[..], &[key(BTN_TOUCH, true), key(BTN_TOOL_FINGER, true), SYN]].concat();
        let off = [&lift(0)[..], &[key(BTN_TOUCH, false), key(BTN_TOOL_FINGER, false), SYN]].concat();
        feed(&mut p, &pads, MS, &one);
        let click = feed(&mut p, &pads, 80 * MS, &off);
        assert!(matches!(click[..], [Event::Button { code: 0x110, down: true, .. }, Event::Button { code: 0x110, down: false, .. }]), "{:?}", click);
        let two = [&finger(0, 2, 1000, 1000)[..], &finger(1, 3, 2000, 1000), &[key(BTN_TOUCH, true), key(BTN_TOOL_DOUBLETAP, true), SYN]].concat();
        let off_two = [&lift(0)[..], &lift(1), &[key(BTN_TOUCH, false), key(BTN_TOOL_DOUBLETAP, false), SYN]].concat();
        feed(&mut p, &pads, 100 * MS, &two);
        let right = feed(&mut p, &pads, 150 * MS, &off_two);
        assert!(matches!(right[..], [Event::Button { code: 0x111, down: true, .. }, Event::Button { code: 0x111, .. }]), "{:?}", right);
        // Resting a finger is no tap, and tapping can be switched off.
        feed(&mut p, &pads, MS, &one);
        assert!(feed(&mut p, &pads, 900 * MS, &off).is_empty());
        pads.tap = false;
        feed(&mut p, &pads, 1000 * MS, &one);
        assert!(feed(&mut p, &pads, 1050 * MS, &off).is_empty());
    }

    #[test]
    fn two_fingers_scroll_either_way() {
        for (natural, down) in [(false, 120), (true, -120)] {
            let (mut p, pads) = (pad(), Pads { natural, ..Pads::default() });
            feed(&mut p, &pads, MS, &[&finger(0, 1, 1000, 1000)[..], &finger(1, 2, 2000, 1000), &[key(BTN_TOUCH, true), key(BTN_TOOL_DOUBLETAP, true), SYN]].concat());
            // Both 5 mm down.
            let out = feed(&mut p, &pads, 2 * MS, &[(EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_POSITION_Y, 1200), (EV_ABS, ABS_MT_SLOT, 1), (EV_ABS, ABS_MT_POSITION_Y, 1200), SYN]);
            assert!(matches!(out[..], [Event::Scroll { down: d, right: 0 }] if d == down), "{:?}", out);
        }
    }

    #[test]
    fn pressing_with_two_fingers_is_the_right_button_and_a_held_button_drags() {
        let (mut p, pads) = (pad(), Pads::default());
        let out = feed(&mut p, &pads, MS, &[&finger(0, 1, 1000, 1000)[..], &finger(1, 2, 2000, 1000), &[key(BTN_TOUCH, true), key(BTN_TOOL_DOUBLETAP, true), key(BTN_LEFT, true), SYN]].concat());
        assert!(matches!(out[..], [Event::Button { code: 0x111, down: true, .. }]), "{:?}", out);
        // The second finger moves while the button is held: the pointer goes with it.
        let drag = feed(&mut p, &pads, 2 * MS, &[(EV_ABS, ABS_MT_SLOT, 1), (EV_ABS, ABS_MT_POSITION_X, 2040), SYN]);
        assert!(matches!(drag[..], [Event::Move { dx, dy: 0 }] if dx > 0), "{:?}", drag);
        let up = feed(&mut p, &pads, 3 * MS, &[key(BTN_LEFT, false), SYN]);
        assert!(matches!(up[..], [Event::Button { code: 0x111, down: false, .. }]), "{:?}", up);
    }

    #[test]
    fn typing_silences_the_pad_but_not_its_button() {
        let (mut p, pads) = (pad(), Pads { typed_us: 1000 * MS, ..Pads::default() });
        let out = feed(&mut p, &pads, 1100 * MS, &[&finger(0, 1, 2000, 1000)[..], &[key(BTN_TOUCH, true), SYN]].concat());
        assert!(out.is_empty());
        assert!(feed(&mut p, &pads, 1150 * MS, &[(EV_ABS, ABS_MT_POSITION_X, 2400), SYN]).is_empty());
        // The touch that began while typing is no tap even later.
        assert!(feed(&mut p, &pads, 1180 * MS, &[(EV_ABS, ABS_MT_TRACKING_ID, -1), key(BTN_TOUCH, false), SYN]).is_empty());
        let click = feed(&mut p, &pads, 1200 * MS, &[key(BTN_LEFT, true), SYN]);
        assert!(matches!(click[..], [Event::Button { code: 0x110, down: true, .. }]), "{:?}", click);
    }

    #[test]
    fn a_pad_that_does_not_tell_fingers_apart() {
        let (mut p, pads) = (pad(), Pads::default());
        feed(&mut p, &pads, MS, &[(EV_ABS, ABS_X, 2000), (EV_ABS, ABS_Y, 1000), key(BTN_TOUCH, true), key(BTN_TOOL_FINGER, true), SYN]);
        let moved = feed(&mut p, &pads, 2 * MS, &[(EV_ABS, ABS_X, 2040), SYN]);
        assert!(matches!(moved[..], [Event::Move { dx, dy: 0 }] if dx > 0), "{:?}", moved);
        // A second finger lands and the reported place jumps: nothing moves or scrolls.
        let jump = feed(&mut p, &pads, 3 * MS, &[key(BTN_TOOL_FINGER, false), key(BTN_TOOL_DOUBLETAP, true), (EV_ABS, ABS_X, 500), SYN]);
        assert!(jump.is_empty(), "{:?}", jump);
    }
}
