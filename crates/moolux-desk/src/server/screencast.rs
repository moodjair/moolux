//! Sharing the screen in a video call. Browsers can take the picture of a screen from an X
//! server, so there is a very small one here: it knows the few requests that takes and
//! nothing else, has no windows, and hears no keys.
//!
//! It answers only inside a browser's sandbox (`chromium.rs` mounts the socket there), and
//! never with the screen before the person at it has said yes. A browser's "what to share"
//! window looks about once a second for its previews: it gets a card that says what will
//! happen. Once it looks as often as a film needs, the desktop asks. A yes holds while the
//! browser keeps looking; a red notice says so and ends it. The login screen and the lock are
//! never shown.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::State;
use crate::canvas::{text_width, Canvas, GLYPH_H};
use crate::ui::{self, Rect};

/// Where the session's server listens, for `chromium.rs` to mount.
pub fn socket(uid: u32) -> String {
    format!("/run/desk/screen-{}", uid)
}

/// A browser that has not looked for this long has stopped sharing: the next look asks anew.
const QUIET: Duration = Duration::from_secs(8);
/// Thirty pictures a second at most.
const PACE: Duration = Duration::from_millis(33);
/// A question that has only just appeared takes no answer: the click was meant for what was
/// there before.
const SETTLE: Duration = Duration::from_millis(500);
/// This many looks within two seconds are sharing, not previews.
const BUSY: u32 = 12;
const MAX_CLIENTS: usize = 24;
const RED: u32 = 0xc62828;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
enum Answer {
    #[default]
    None,
    Allowed,
    Denied,
}

#[derive(Default)]
struct Inner {
    size: (i32, i32),
    picture: Option<Arc<Vec<u32>>>,
    /// Shown while there is no answer yet.
    card: Option<Arc<Vec<u32>>>,
    answer: Answer,
    looked: Option<Instant>,
    /// Looks since a moment ago, and that moment.
    looks: (u32, Option<Instant>),
    /// Somebody is sharing, or trying to.
    busy: bool,
    who: String,
}

#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    stop: AtomicBool,
    clients: AtomicUsize,
}

impl Shared {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A browser asks for the picture: its size, and the picture if it may have it.
    fn look(&self, who: &str) -> ((i32, i32), Option<Arc<Vec<u32>>>) {
        let mut i = self.inner();
        i.looked = Some(Instant::now());
        if i.looks.1.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            i.looks = (0, i.looked);
        }
        i.looks.0 += 1;
        i.busy |= i.looks.0 >= BUSY;
        if i.who != who {
            i.who = who.to_string();
        }
        let picture = match i.answer {
            Answer::None => i.card.clone(),
            Answer::Allowed => i.picture.clone(),
            Answer::Denied => None,
        };
        (i.size, picture)
    }
}

#[derive(Default)]
pub struct Cast {
    /// Whose session it serves.
    uid: Option<u32>,
    shared: Arc<Shared>,
    /// Since when the question is on the screen.
    asking: Option<Instant>,
    sharing: bool,
    /// The screen changed since the last picture handed over, and when that was.
    stale: bool,
    given: Option<Instant>,
}

impl Cast {
    pub fn active(&self) -> bool {
        self.sharing
    }

    fn close(&mut self) {
        if let Some(uid) = self.uid.take() {
            self.shared.stop.store(true, Ordering::SeqCst);
            // Wakes the thread that waits for the next connection.
            let _ = UnixStream::connect(socket(uid));
            let _ = std::fs::remove_file(socket(uid));
        }
        *self = Cast::default();
    }

    fn open(&mut self, uid: u32, gid: u32) -> io::Result<()> {
        let path = socket(uid);
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        std::os::unix::fs::chown(&path, Some(uid), Some(gid))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        self.shared = Arc::new(Shared::default());
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.stop.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                if shared.clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
                    shared.clients.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let who = program(&stream);
                    let _ = serve(stream, &shared, &who);
                    shared.clients.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(())
    }
}

/// The name of the program at the other end, as the kernel has it.
fn program(stream: &UnixStream) -> String {
    // SAFETY: getsockopt fills a ucred of the length given.
    let pid = unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len);
        cred.pid
    };
    let name = std::fs::read_to_string(format!("/proc/{}/comm", pid)).unwrap_or_default();
    match name.trim() {
        "chromium" => "Chromium".into(),
        "chrome" => "Chrome".into(),
        _ => "A program".into(),
    }
}

// --- the X protocol ------------------------------------------------------------------------

const ROOT: u32 = 0x100;
const VISUAL: u32 = 0x21;
const COLORMAP: u32 = 0x20;

/// Little-endian fields, one after the other.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn b(mut self, v: &[u8]) -> Out {
        self.0.extend_from_slice(v);
        self
    }
    fn w(self, v: u16) -> Out {
        self.b(&v.to_le_bytes())
    }
    fn d(self, v: u32) -> Out {
        self.b(&v.to_le_bytes())
    }
    fn zeros(mut self, n: usize) -> Out {
        self.0.resize(self.0.len() + n, 0);
        self
    }
}

/// What the server says about itself: one screen, 24 bits deep.
fn hello(client: u32, (w, h): (i32, i32)) -> Vec<u8> {
    let (w, h) = (w.clamp(1, 32767) as u16, h.clamp(1, 32767) as u16);
    // 96 dots an inch, in millimetres.
    let mm = |px: u16| (px as u32 * 254 / 960) as u16;
    let body = Out::default()
        .d(1).d(0x200000 * (client % 255 + 1)).d(0x1fffff).d(0)
        .w(6).w(u16::MAX).b(&[1, 2, 0, 0, 32, 32, 8, 255]).zeros(4)
        .b(b"MooLux\0\0")
        .b(&[1, 1, 32, 0, 0, 0, 0, 0]).b(&[24, 32, 32, 0, 0, 0, 0, 0])
        .d(ROOT).d(COLORMAP).d(0xffffff).d(0).d(0)
        .w(w).w(h).w(mm(w)).w(mm(h)).w(1).w(1).d(VISUAL).b(&[0, 0, 24, 1])
        .b(&[24, 0]).w(1).zeros(4)
        .d(VISUAL).b(&[4, 8]).w(256).d(0xff0000).d(0xff00).d(0xff).zeros(4)
        .0;
    Out::default().b(&[1, 0]).w(11).w(0).w((body.len() / 4) as u16).b(&body).0
}

/// A reply: 32 bytes, and what does not fit in them.
fn reply(data: u8, seq: u16, fixed: &[u8], extra: &[u8]) -> Vec<u8> {
    let padded = extra.len().div_ceil(4) * 4;
    let mut out = Out::default().b(&[1, data]).w(seq).d((padded / 4) as u32).b(&fixed[..fixed.len().min(24)]).0;
    out.resize(32, 0);
    out.extend_from_slice(extra);
    out.resize(32 + padded, 0);
    out
}

fn error(code: u8, seq: u16, opcode: u8) -> Vec<u8> {
    Out::default().b(&[0, code]).w(seq).d(0).w(0).b(&[opcode]).zeros(21).0
}

/// The answer to every request but the one for the picture; none for those that have none.
fn answer(opcode: u8, seq: u16, body: &[u8], size: (i32, i32), atoms: &mut Vec<Vec<u8>>) -> Option<Vec<u8>> {
    const BAD_REQUEST: u8 = 1;
    Some(match opcode {
        // GetWindowAttributes: a window that is there and shown.
        3 => Out::default().b(&[1, 0]).w(seq).d(3).d(VISUAL).w(1).b(&[0, 1]).d(0).d(0).b(&[0, 1, 2, 0]).d(COLORMAP).d(0).d(0).w(0).zeros(2).0,
        // GetGeometry
        14 => reply(24, seq, &Out::default().d(ROOT).w(0).w(0).w(size.0 as u16).w(size.1 as u16).w(0).0, &[]),
        // QueryTree: no windows.
        15 => reply(0, seq, &Out::default().d(ROOT).0, &[]),
        // InternAtom
        16 => {
            let len = u16::from_le_bytes([*body.first()?, *body.get(1)?]) as usize;
            let name = body.get(4..4 + len).unwrap_or_default().to_vec();
            let at = atoms.iter().position(|a| *a == name).unwrap_or_else(|| {
                // A program uses a few dozen.
                if atoms.len() < 4096 {
                    atoms.push(name);
                }
                atoms.len() - 1
            });
            reply(0, seq, &(100 + at as u32).to_le_bytes(), &[])
        }
        // GetProperty and ListProperties: none is set. GetSelectionOwner: nobody.
        20 | 21 | 23 => reply(0, seq, &[], &[]),
        // QueryPointer: on the screen, at its corner (the pointer is in the picture).
        38 => reply(1, seq, &ROOT.to_le_bytes(), &[]),
        // TranslateCoordinates, GetInputFocus
        40 => reply(1, seq, &[], &[]),
        43 => reply(1, seq, &ROOT.to_le_bytes(), &[]),
        // QueryExtension and ListExtensions: none.
        98 | 99 => reply(0, seq, &[], &[]),
        // GetKeyboardMapping: a symbol per key, all empty. GetModifierMapping.
        101 => reply(1, seq, &[], &vec![0; 4 * *body.get(1)? as usize]),
        119 => reply(1, seq, &[], &[0; 8]),
        // Requests that are answered only when something is wrong: making windows, graphics
        // contexts and the like changes nothing here.
        1 | 2 | 4..=13 | 18 | 19 | 22 | 24..=30 | 32..=37 | 41 | 42 | 45 | 46 | 51..=72 | 74..=82 | 88..=90 | 93..=96 | 100 | 102 | 104 | 105 | 107 | 109 | 111..=115 | 127 => return None,
        _ => error(BAD_REQUEST, seq, opcode),
    })
}

/// The part of the picture asked for, black where there is none.
fn pixels(picture: Option<&[u32]>, (w, h): (i32, i32), (x, y, rw, rh): (i32, i32, i32, i32)) -> Vec<u8> {
    let mut out = vec![0u8; (rw * rh) as usize * 4];
    let Some(px) = picture.filter(|p| p.len() == (w * h) as usize) else { return out };
    let (x0, x1) = (x.clamp(0, w), (x + rw).clamp(0, w));
    for row in y.max(0)..(y + rh).min(h) {
        let from = &px[(row * w + x0) as usize..(row * w + x1.max(x0)) as usize];
        let at = (((row - y) * rw + x0 - x) * 4) as usize;
        for (bytes, p) in out[at..].chunks_exact_mut(4).zip(from) {
            bytes.copy_from_slice(&p.to_le_bytes());
        }
    }
    out
}

fn serve(mut s: UnixStream, shared: &Shared, who: &str) -> io::Result<()> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    s.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut head = [0u8; 12];
    s.read_exact(&mut head)?;
    // Only little-endian clients, as every one on this machine is.
    if head[0] != b'l' {
        return Err(bad());
    }
    let long = |at: usize| (u16::from_le_bytes([head[at], head[at + 1]]) as usize).div_ceil(4) * 4;
    s.read_exact(&mut vec![0; long(6) + long(8)])?;
    let size = shared.inner().size;
    s.write_all(&hello(COUNT.fetch_add(1, Ordering::Relaxed) as u32, size))?;
    let mut atoms = Vec::new();
    let mut seq = 0u16;
    let mut body = Vec::new();
    loop {
        let mut head = [0u8; 4];
        s.read_exact(&mut head)?;
        if shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        // In units of four bytes, this head included: never zero without an extension.
        let words = u16::from_le_bytes([head[2], head[3]]) as usize;
        body.resize(words.checked_sub(1).ok_or_else(bad)? * 4, 0);
        s.read_exact(&mut body)?;
        seq = seq.wrapping_add(1);
        if head[0] == 73 {
            let word = |at: usize| body.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(bad);
            let rect = (word(4)? as i16 as i32, word(6)? as i16 as i32, word(8)? as i32, word(10)? as i32);
            // 2: whole pixels. More than any screen is a mistake, or worse.
            let area = rect.2 as i64 * rect.3 as i64;
            if head[1] != 2 || area == 0 || area > 1 << 25 {
                s.write_all(&error(2, seq, head[0]))?;
                continue;
            }
            let (size, picture) = shared.look(who);
            let data = pixels(picture.as_ref().map(|p| p.as_slice()), size, rect);
            s.write_all(&reply(24, seq, &VISUAL.to_le_bytes(), &data))?;
        } else if let Some(out) = answer(head[0], seq, &body, shared.inner().size, &mut atoms) {
            s.write_all(&out)?;
        }
    }
}

// --- the question and the notice -----------------------------------------------------------

impl State {
    pub(super) fn cast_tick(&mut self) {
        let who = self.session.as_ref().map(|s| (s.user.uid, s.user.gid));
        let cast = &mut self.ext.cast;
        if cast.uid != who.map(|w| w.0) {
            cast.close();
            if let Some((uid, gid)) = who {
                // Also when it fails: once is enough to say so.
                cast.uid = Some(uid);
                if let Err(e) = cast.open(uid, gid) {
                    eprintln!("desk: no screen sharing: {}", e);
                }
            }
        }
        let (asking, sharing) = {
            let mut i = cast.shared.inner();
            if i.size != self.screen || i.card.is_none() {
                (i.size, i.card) = (self.screen, Some(Arc::new(card(self.screen))));
            }
            let looking = i.looked.is_some_and(|t| t.elapsed() < QUIET);
            if !looking {
                (i.answer, i.picture, i.busy) = (Answer::None, None, false);
            }
            (looking && i.busy && i.answer == Answer::None, looking && i.answer == Answer::Allowed)
        };
        if asking != cast.asking.is_some() || sharing != cast.sharing {
            cast.asking = if asking { cast.asking.or(Some(Instant::now())) } else { None };
            cast.sharing = sharing;
            self.dirty = true;
        }
    }

    /// Hand over the picture just drawn (or the last one, when `drew` is false but a change
    /// was held back for the pace).
    pub(super) fn cast_frame(&mut self, back: &[u32], drew: bool) {
        let hidden = self.greeting();
        let cast = &mut self.ext.cast;
        if !cast.sharing {
            (cast.stale, cast.given) = (true, None);
            return;
        }
        cast.stale |= drew;
        if !cast.stale || cast.given.is_some_and(|t| t.elapsed() < PACE) {
            return;
        }
        (cast.stale, cast.given) = (false, Some(Instant::now()));
        let mut i = cast.shared.inner();
        i.picture = (!hidden).then(|| Arc::new(back.to_vec()));
    }

    /// The main loop wakes for a picture held back.
    pub(super) fn cast_wait(&self) -> Option<i32> {
        let cast = &self.ext.cast;
        (cast.sharing && cast.stale).then(|| cast.given.map_or(1, |t| PACE.saturating_sub(t.elapsed()).as_millis() as i32 + 1))
    }

    /// The question's card, and its buttons: no, yes.
    fn cast_card(&self) -> Option<(Rect, [Rect; 2])> {
        self.ext.cast.asking.filter(|_| !self.greeting())?;
        let (w, h) = (440, 132);
        let r = Rect { x: (self.screen.0 - w) / 2, y: self.top_inset() + 40, w, h };
        let button = |k: i32| Rect { x: r.x + w - 16 - (2 - k) * 130 + 8, y: r.y + h - 46, w: 122, h: 30 };
        Some((r, [button(0), button(1)]))
    }

    fn cast_notice(&self) -> Option<Rect> {
        if !self.ext.cast.sharing || self.greeting() {
            return None;
        }
        let w = text_width(NOTICE) + 44;
        // Below the remote screen's own, should both be on.
        let y = self.top_inset() + if self.remote_on { 30 } else { 0 };
        Some(Rect { x: (self.screen.0 - w) / 2, y, w, h: 26 })
    }

    pub(super) fn cast_click(&mut self, x: i32, y: i32) -> bool {
        if let Some((card, [no, yes])) = self.cast_card() {
            if card.has(x, y) {
                let answer = if yes.has(x, y) { Answer::Allowed } else if no.has(x, y) { Answer::Denied } else { Answer::None };
                if self.ext.cast.asking.is_some_and(|t| t.elapsed() >= SETTLE) {
                    self.ext.cast.shared.inner().answer = answer;
                    self.cast_tick();
                }
                return true;
            }
        }
        if self.cast_notice().is_some_and(|r| r.has(x, y)) {
            {
                let mut i = self.ext.cast.shared.inner();
                (i.answer, i.picture) = (Answer::Denied, None);
            }
            self.cast_tick();
            self.notify("Your screen is no longer shared".into());
            return true;
        }
        false
    }

    pub(super) fn draw_cast(&self, c: &mut Canvas) {
        if let Some(r) = self.cast_notice() {
            c.round(r.x, r.y - 6, r.w, r.h + 6, 6, RED);
            c.circle(r.x + 16, r.y + 12, 4, 0xffffff);
            crate::theme::as_is(|| c.text(r.x + 28, r.y + 5, NOTICE, 0xffffff));
            ui::spot(r, ui::Cursor::Hand);
        }
        if let Some((r, [no, yes])) = self.cast_card() {
            let who = self.ext.cast.shared.inner().who.clone();
            c.shadow(r.x, r.y, r.w, r.h, 16);
            c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 9, ui::BORDER);
            c.round(r.x, r.y, r.w, r.h, 8, ui::BAR);
            c.text(r.x + 18, r.y + 16, &format!("{} wants to see your screen", who), ui::TEXT);
            c.text(r.x + 18, r.y + 22 + GLYPH_H, "Whoever you share it with sees everything on it.", ui::DIM);
            ui::button(c, no, "Don't allow", ui::BUTTON);
            ui::button(c, yes, "Allow", ui::ACCENT);
        }
    }
}

/// What a browser shows as the preview of the screen: a few words in large letters, as it is
/// seen at a fifth of its size.
fn card((w, h): (i32, i32)) -> Vec<u32> {
    const TIMES: i32 = 4;
    let (sw, sh) = (w.max(0) / TIMES + 1, h.max(0) / TIMES + 1);
    let mut small = vec![0x1f2b24; (sw * sh) as usize];
    let mut c = Canvas { px: &mut small, w: sw, h: sh };
    crate::theme::as_is(|| {
        for (k, line) in ["Your screen.", "MooLux asks you first."].into_iter().enumerate() {
            c.text((sw - text_width(line)) / 2, sh / 2 - GLYPH_H + k as i32 * (GLYPH_H + 4), line, 0xdadada);
        }
    });
    (0..h.max(0)).flat_map(|y| (0..w.max(0)).map(move |x| (x, y))).map(|(x, y)| small[(y / TIMES * sw + x / TIMES) as usize]).collect()
}

const NOTICE: &str = "Your screen is being shared - click here to stop";

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (UnixStream, Arc<Shared>) {
        let (a, b) = UnixStream::pair().unwrap();
        let shared = Arc::new(Shared::default());
        shared.inner().size = (4, 2);
        let s = shared.clone();
        std::thread::spawn(move || serve(b, &s, "Chromium"));
        a.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        (a, shared)
    }

    fn connect(a: &mut UnixStream) -> Vec<u8> {
        a.write_all(&[b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        let mut head = [0u8; 8];
        a.read_exact(&mut head).unwrap();
        assert_eq!(head[0], 1);
        let mut body = vec![0; u16::from_le_bytes([head[6], head[7]]) as usize * 4];
        a.read_exact(&mut body).unwrap();
        body
    }

    fn get_image(a: &mut UnixStream, (x, y, w, h): (i16, i16, u16, u16)) -> Vec<u32> {
        let mut r = vec![73, 2, 5, 0];
        r.extend(ROOT.to_le_bytes());
        r.extend([x as u16, y as u16, w, h].iter().flat_map(|v| v.to_le_bytes()));
        r.extend(u32::MAX.to_le_bytes());
        a.write_all(&r).unwrap();
        let mut head = [0u8; 32];
        a.read_exact(&mut head).unwrap();
        assert_eq!((head[0], head[1]), (1, 24));
        let mut data = vec![0; u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize * 4];
        a.read_exact(&mut data).unwrap();
        data.chunks(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
    }

    #[test]
    fn the_screen_is_described_as_the_protocol_has_it() {
        let (mut a, _) = pair();
        let body = connect(&mut a);
        // Vendor and two formats come before the screen, whose size is at 20 in it.
        let screen = &body[32 + 8 + 16..];
        assert_eq!(u32::from_le_bytes(screen[..4].try_into().unwrap()), ROOT);
        assert_eq!(&screen[20..24], [4, 0, 2, 0]);
        assert_eq!(screen.len(), 40 + 8 + 24, "one depth with one visual");
    }

    #[test]
    fn black_until_allowed_and_again_after() {
        let (mut a, shared) = pair();
        connect(&mut a);
        shared.inner().picture = Some(Arc::new((1..=8).collect()));
        assert_eq!(get_image(&mut a, (0, 0, 4, 2)), [0; 8]);
        assert!(shared.inner().looked.is_some() && shared.inner().who == "Chromium");
        shared.inner().answer = Answer::Allowed;
        assert_eq!(get_image(&mut a, (0, 0, 4, 2)), (1..=8).collect::<Vec<u32>>());
        // A part that reaches past the edges.
        assert_eq!(get_image(&mut a, (3, -1, 2, 2)), [0, 0, 4, 0]);
        shared.inner().answer = Answer::Denied;
        assert_eq!(get_image(&mut a, (0, 0, 1, 1)), [0]);
    }

    #[test]
    fn previews_are_not_sharing() {
        let (mut a, shared) = pair();
        connect(&mut a);
        shared.inner().card = Some(Arc::new(vec![9; 8]));
        for _ in 0..BUSY - 1 {
            assert_eq!(get_image(&mut a, (0, 0, 1, 1)), [9]);
        }
        assert!(!shared.inner().busy);
        get_image(&mut a, (0, 0, 1, 1));
        assert!(shared.inner().busy);
        assert_eq!(card((40, 30)).len(), 1200);
        assert!(card((0, 0)).is_empty());
    }

    #[test]
    fn nonsense_gets_an_error_and_no_crash() {
        let (mut a, _) = pair();
        connect(&mut a);
        // GetAtomName is not known; then a picture far too large.
        a.write_all(&[17, 0, 2, 0, 1, 0, 0, 0]).unwrap();
        let mut r = [0u8; 32];
        a.read_exact(&mut r).unwrap();
        assert_eq!((r[0], r[1], r[2]), (0, 1, 1));
        a.write_all(&[73, 2, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).unwrap();
        a.read_exact(&mut r).unwrap();
        assert_eq!((r[0], r[2]), (0, 2));
        // Random requests: each is answered, refused or ends the connection.
        let mut seed = 1u32;
        for _ in 0..200 {
            let (mut a, _) = pair();
            connect(&mut a);
            a.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
            for _ in 0..5 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let words = (seed >> 24) as u8 % 8;
                let mut q = vec![(seed >> 8) as u8 % 128, (seed >> 16) as u8, words, 0];
                q.extend((1..words).flat_map(|k| (seed.rotate_left(k as u32 * 5) & 0x00ff00ff).to_le_bytes()));
                if a.write_all(&q).is_err() {
                    break;
                }
            }
            let _ = a.read(&mut [0; 4096]);
        }
    }
}
