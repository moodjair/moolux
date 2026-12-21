//! Pure-Rust PCM mixer daemon (`soundd`).
//!
//! Multiple clients stream interleaved 16-bit LE stereo PCM at 48 kHz over a Unix socket.
//! Each stream carries an application name and an independent volume/mute setting.
//! Streams are mixed with saturating arithmetic so overlapping loud sounds do not wrap
//! or crackle, then written to [`crate::Output`] (which follows speakers/HDMI/Bluetooth).

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::alsa::STEPS;
use crate::bluetooth;
use crate::output::Output;
use crate::RATE;

/// Default control & stream socket for `soundd`.
pub const SOCKET: &str = "/run/soundd.sock";

/// Samples per 10 ms stereo mix frame (480 frames * 2 channels).
pub const FRAME_SAMPLES: usize = (RATE as usize / 100) * 2;

/// A stream that has this much waiting is not read from until it has less: a program that
/// writes a whole file at once is heard to the end, and pause and stop are not far behind
/// what is heard. Samples, for each of [`STEPS`]: 50 ms while the card's buffer is short
/// (a call), up to a fifth of a second once the machine has shown it needs more.
const HIGH_WATER: [usize; STEPS.len()] = [RATE as usize / 20 * 2, RATE as usize / 10 * 2, RATE as usize / 5 * 2];
/// The card running empty this often within [`TROUBLE_WITHIN`] while sound flows moves on
/// to the next, larger step of [`STEPS`] (and stays there until the daemon starts again).
const TROUBLE: usize = 3;
const TROUBLE_WITHIN: Duration = Duration::from_secs(10);
/// A card that runs empty after this long without samples was not starved: the sound had
/// stopped (a pause, the end of a sound).
const PAUSE: Duration = Duration::from_millis(200);

/// Decides when the card's buffer is too short for this machine.
#[derive(Default)]
pub struct Watch {
    step: usize,
    /// The card's count of underruns when we last looked.
    seen: u32,
    /// When the recent ones happened.
    recent: VecDeque<Instant>,
}

impl Watch {
    /// The step of [`STEPS`] to play with.
    pub fn step(&self) -> usize {
        self.step
    }

    /// After a write: `count` is the card's count of underruns now (it starts again at 0
    /// with each card opened), `gap` how long before that write the card was last given
    /// samples. True when the next, larger step is due: the card should be opened again.
    pub fn after_write(&mut self, count: u32, gap: Duration, now: Instant) -> bool {
        let new = count.saturating_sub(self.seen);
        self.seen = count;
        if new == 0 || gap >= PAUSE {
            return false;
        }
        self.recent.push_back(now);
        while self.recent.front().is_some_and(|&t| now.duration_since(t) > TROUBLE_WITHIN) {
            self.recent.pop_front();
        }
        if self.recent.len() < TROUBLE || self.step + 1 >= STEPS.len() {
            return false;
        }
        self.step += 1;
        self.recent.clear();
        true
    }

    /// A card was (re)opened: its count starts again at 0.
    pub fn opened(&mut self) {
        self.seen = 0;
    }
}
/// With nothing to play for this long, the card is let go, so that a browser or another
/// program can have it.
const IDLE_RELEASE: Duration = Duration::from_millis(1500);
/// The longest wait for a stream's last samples to be played after its program has gone.
const FINISH_WITHIN: Duration = Duration::from_secs(15);

/// One line in the kernel's log (`dmesg`), where there is nobody to read the daemon's own output.
fn kernel_log(text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        let _ = f.write_all(format!("<6>{}\n", text).as_bytes());
    }
}

/// Whole stereo frames out of what has arrived so far: the bytes that do not make one are
/// kept for the next call, so that a read that ends in the middle of a sample does not
/// swap the channels from there on.
pub fn frames(pending: &mut Vec<u8>, arrived: &[u8]) -> Vec<i16> {
    pending.extend_from_slice(arrived);
    let whole = pending.len() / 4 * 4;
    let samples = pending[..whole].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
    pending.drain(..whole);
    samples
}

/// Metadata for an active playback stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamInfo {
    pub id: u64,
    pub name: String,
    pub volume: i64,
    pub muted: bool,
}

/// Shared state for registered streams and their queued PCM samples.
#[derive(Default)]
pub struct MixerState {
    next_id: u64,
    streams: BTreeMap<u64, StreamEntry>,
}

struct StreamEntry {
    name: String,
    volume: i64,
    muted: bool,
    queue: VecDeque<i16>,
}

impl MixerState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a new stream at 100% volume and return its id.
    pub fn register(&mut self, name: &str) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let clean = name.trim();
        let label = if clean.is_empty() { "app" } else { clean };
        self.streams.insert(
            id,
            StreamEntry {
                name: label.to_string(),
                volume: 100,
                muted: false,
                queue: VecDeque::new(),
            },
        );
        id
    }

    /// Remove a stream when its client disconnects.
    pub fn unregister(&mut self, id: u64) {
        self.streams.remove(&id);
    }

    /// Set volume (0..=100) and/or mute state for a stream.
    pub fn set_volume(&mut self, id: u64, level: Option<i64>, muted: Option<bool>) -> Result<(), String> {
        let entry = self.streams.get_mut(&id).ok_or_else(|| format!("no stream with id {}", id))?;
        if let Some(l) = level {
            entry.volume = l.clamp(0, 100);
        }
        if let Some(m) = muted {
            entry.muted = m;
        }
        Ok(())
    }

    /// List active streams ordered by id.
    pub fn list(&self) -> Vec<StreamInfo> {
        self.streams
            .iter()
            .map(|(&id, s)| StreamInfo {
                id,
                name: s.name.clone(),
                volume: s.volume,
                muted: s.muted,
            })
            .collect()
    }

    /// Push interleaved stereo PCM samples for a stream (capped to ~1 s to bound RAM).
    pub fn push_samples(&mut self, id: u64, samples: &[i16]) {
        const MAX_QUEUE: usize = (RATE as usize) * 2;
        if let Some(entry) = self.streams.get_mut(&id) {
            let overflow = (entry.queue.len() + samples.len()).saturating_sub(MAX_QUEUE);
            if overflow > 0 {
                let drop = overflow.min(entry.queue.len());
                entry.queue.drain(..drop);
            }
            entry.queue.extend(samples.iter().copied());
        }
    }

    /// Whether any stream has samples waiting.
    pub fn waiting(&self) -> bool {
        self.streams.values().any(|s| !s.queue.is_empty())
    }

    /// How many samples a stream has waiting.
    pub fn queued(&self, id: u64) -> usize {
        self.streams.get(&id).map_or(0, |s| s.queue.len())
    }

    /// Pop up to `out.len()` mixed samples using per-stream quadratic volume scaling and
    /// saturating addition. Returns `true` if any stream contributed samples.
    pub fn pop_mixed(&mut self, out: &mut [i16]) -> bool {
        let mut acc = vec![0i32; out.len()];
        let mut active = false;

        for entry in self.streams.values_mut() {
            if entry.queue.is_empty() {
                continue;
            }
            active = true;
            let factor = if entry.muted { 0 } else { entry.volume * entry.volume };
            let n = entry.queue.len().min(out.len());
            for (dst, sample) in acc.iter_mut().zip(entry.queue.drain(..n)) {
                if factor != 0 {
                    *dst = dst.saturating_add((sample as i64 * factor / 10_000) as i32);
                }
            }
        }

        if active {
            for (dst, sum) in out.iter_mut().zip(acc) {
                *dst = sum.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            }
        }
        active
    }
}

/// Mix raw slice chunks directly with per-stream `(volume, muted)` parameters.
pub fn mix_chunks(out: &mut [i16], chunks: &[(&[i16], i64, bool)]) {
    let mut acc = vec![0i32; out.len()];
    for &(samples, level, muted) in chunks {
        let factor = if muted { 0 } else { level.clamp(0, 100) * level.clamp(0, 100) };
        if factor == 0 {
            continue;
        }
        for (dst, &s) in acc.iter_mut().zip(samples.iter()) {
            *dst = dst.saturating_add((s as i64 * factor / 10_000) as i32);
        }
    }
    for (dst, sum) in out.iter_mut().zip(acc) {
        *dst = sum.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    }
}

/// Query the running daemon with a single command line.
pub fn ask(socket: &str, cmd: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| format!("{}: {}", socket, e))?;
    writeln!(stream, "{}", cmd).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| e.to_string())?;
    Ok(reply)
}

/// Parse the output of `soundd`'s `list` command.
pub fn parse_list(text: &str) -> Vec<StreamInfo> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let id = parts.next()?.parse().ok()?;
            let vol = parts.next()?.strip_suffix('%')?.parse().ok()?;
            let next = parts.next()?;
            let (muted, name) = if next == "muted" {
                (true, parts.collect::<Vec<_>>().join(" "))
            } else {
                let mut rest = vec![next];
                rest.extend(parts);
                (false, rest.join(" "))
            };
            Some(StreamInfo { id, name, volume: vol, muted })
        })
        .collect()
}

fn handle_client(stream: UnixStream, state: Arc<Mutex<MixerState>>, step: Arc<AtomicUsize>) {
    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };
    let mut writer = stream;

    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let cmd = line.trim();

    if cmd == "list" {
        let items = state.lock().unwrap().list();
        for item in items {
            let m = if item.muted { " muted" } else { "" };
            let _ = writeln!(writer, "{} {}%{} {}", item.id, item.volume, m, item.name);
        }
        return;
    }

    if cmd == "sink" {
        let sink = if bluetooth::routed() { "bluetooth" } else { "card" };
        let _ = writeln!(writer, "{}", sink);
        return;
    }

    if let Some(rest) = cmd.strip_prefix("set ") {
        let mut parts = rest.split_whitespace();
        let id = match parts.next().and_then(|s| s.parse::<u64>().ok()) {
            Some(v) => v,
            None => {
                let _ = writeln!(writer, "err invalid stream id");
                return;
            }
        };
        let level = match parts.next().and_then(|s| s.parse::<i64>().ok()) {
            Some(v) => Some(v),
            None => {
                let _ = writeln!(writer, "err invalid volume");
                return;
            }
        };
        let muted = match parts.next() {
            Some("mute") => Some(true),
            Some("unmute") => Some(false),
            Some(_) => {
                let _ = writeln!(writer, "err expected mute or unmute");
                return;
            }
            None => None,
        };
        match state.lock().unwrap().set_volume(id, level, muted) {
            Ok(()) => {
                let _ = writeln!(writer, "ok");
            }
            Err(e) => {
                let _ = writeln!(writer, "err {}", e);
            }
        }
        return;
    }

    if let Some(name) = cmd.strip_prefix("play ") {
        if crate::devices().is_empty() && !bluetooth::routed() {
            let _ = writeln!(writer, "err no sound device");
            return;
        }
        let id = state.lock().unwrap().register(name);
        let _ = writeln!(writer, "ok {}", id);
        let mut raw = [0u8; FRAME_SAMPLES * 2];
        let mut pending = Vec::new();
        while let Ok(n) = reader.read(&mut raw) {
            if n == 0 {
                break;
            }
            let samples = frames(&mut pending, &raw[..n]);
            if !samples.is_empty() {
                state.lock().unwrap().push_samples(id, &samples);
            }
            // Not reading on while enough is waiting makes the program wait too.
            while state.lock().unwrap().queued(id) > HIGH_WATER[step.load(Ordering::Relaxed)] {
                thread::sleep(Duration::from_millis(5));
            }
        }
        // The program has closed. If it only shut its writing end (it is waiting to hear the
        // end), what is queued is played out; if it is gone (stop, seek, killed), a byte
        // sent to it fails and what is queued is dropped.
        // SAFETY: a one byte send on a valid descriptor, without a signal for a closed peer.
        let alive = unsafe { libc::send(writer.as_raw_fd(), b"p".as_ptr().cast(), 1, libc::MSG_NOSIGNAL) } == 1;
        if alive {
            let until = Instant::now() + FINISH_WITHIN;
            while state.lock().unwrap().queued(id) > 0 && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
        }
        state.lock().unwrap().unregister(id);
        return;
    }

    let _ = writeln!(writer, "err unknown command");
}

/// Run the mixer daemon on `socket` (defaults to [`SOCKET`]).
pub fn run(socket: &str) -> Result<(), String> {
    let path = Path::new(socket);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("{}: {}", socket, e))?;
    // The ones who may use the sound card may play here too (the group `audio`, 29).
    if let Ok(c) = std::ffi::CString::new(socket) {
        // SAFETY: chown and chmod on a path we have just made.
        unsafe {
            libc::chown(c.as_ptr(), 0, 29);
            libc::chmod(c.as_ptr(), 0o660);
        }
    }
    let state = Arc::new(Mutex::new(MixerState::new()));
    // Which of `STEPS` the card plays with; the clients' threads follow it too.
    let step = Arc::new(AtomicUsize::new(0));

    let mix_state = Arc::clone(&state);
    let mix_step = Arc::clone(&step);
    thread::spawn(move || {
        let mut out: Option<Output> = None;
        let mut watch = Watch::default();
        // When the card was last given samples.
        let mut fed: Option<Instant> = None;
        let mut buf = vec![0i16; FRAME_SAMPLES];
        let mut quiet_since = Instant::now();
        let mut complained = String::new();
        loop {
            if mix_state.lock().unwrap().waiting() {
                quiet_since = Instant::now();
                if out.is_none() {
                    // The card has to be started before it takes samples.
                    match Output::open_direct(STEPS[watch.step()]).and_then(|mut o| o.start().map(|()| o).map_err(|e| e.to_string())) {
                        Ok(o) => {
                            watch.opened();
                            fed = None;
                            out = Some(o);
                        }
                        Err(e) => {
                            // Nowhere to play: what is queued stays (the programs wait, and
                            // go their own way after a while), and the reason is said once.
                            if complained != e {
                                complained = e.clone();
                                kernel_log(&format!("soundd: cannot play: {}", e));
                            }
                            thread::sleep(Duration::from_millis(250));
                            continue;
                        }
                    }
                }
                if mix_state.lock().unwrap().pop_mixed(&mut buf) {
                    if let Some(device) = out.as_mut() {
                        let gap = fed.map_or(Duration::MAX, |t| t.elapsed());
                        match device.write(&buf) {
                            Ok(()) => {
                                fed = Some(Instant::now());
                                if watch.after_write(device.underruns(), gap, Instant::now()) {
                                    // Crackling: open the card again with a larger buffer.
                                    let size = STEPS[watch.step()];
                                    mix_step.store(watch.step(), Ordering::Relaxed);
                                    kernel_log(&format!("soundd: the card ran empty {} times, buffer now {} ms", TROUBLE, size.millis()));
                                    out = None;
                                }
                            }
                            Err(e) => {
                                if complained != e.to_string() {
                                    complained = e.to_string();
                                    kernel_log(&format!("soundd: write failed: {}", e));
                                }
                                out = None;
                                thread::sleep(Duration::from_millis(100));
                            }
                        }
                    }
                    buf.fill(0);
                }
            } else {
                if out.is_some() && quiet_since.elapsed() >= IDLE_RELEASE {
                    // Heard to the end, then let go.
                    if let Some(device) = out.take() {
                        device.drain();
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    });

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let (s, step) = (Arc::clone(&state), Arc::clone(&step));
                thread::spawn(move || handle_client(stream, s, step));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_buffer_grows_only_when_the_card_runs_empty_while_sound_flows() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let flowing = Duration::from_millis(10);
        let mut w = Watch::default();
        assert_eq!(w.step(), 0);
        // Runs empty after pauses (the end of one sound, the start of the next): not trouble.
        for n in 1..=10 {
            assert!(!w.after_write(n, Duration::from_secs(1), at(n as u64 * 100)));
        }
        assert_eq!(w.step(), 0);
        // Twice while flowing, then once more after the ten seconds have passed: still fine.
        assert!(!w.after_write(11, flowing, at(1_000)));
        assert!(!w.after_write(12, flowing, at(2_000)));
        assert!(!w.after_write(13, flowing, at(13_000)));
        // No new underrun is no trouble, however short the gap.
        assert!(!w.after_write(13, flowing, at(13_010)));
        assert!(!w.after_write(14, flowing, at(14_000)));
        assert!(w.after_write(15, flowing, at(15_000)));
        assert_eq!(w.step(), 1);
        // A new card counts from 0 again.
        w.opened();
        assert!(!w.after_write(1, flowing, at(16_000)));
        assert!(!w.after_write(2, flowing, at(16_100)));
        assert!(w.after_write(3, flowing, at(16_200)));
        assert_eq!(w.step(), 2);
        // The largest step is the last.
        w.opened();
        for n in 1..=10 {
            assert!(!w.after_write(n, flowing, at(17_000 + n as u64)));
        }
        assert_eq!(w.step(), STEPS.len() - 1);
        assert_eq!(HIGH_WATER.map(|h| h * 1000 / 2 / RATE as usize), [50, 100, 200]);
    }

    #[test]
    fn a_read_that_ends_inside_a_frame_keeps_the_channels_apart() {
        let mut pending = Vec::new();
        // Left 1, right 2, then left 3 cut in the middle of its two bytes.
        let first = frames(&mut pending, &[1, 0, 2, 0, 3]);
        assert_eq!(first, vec![1, 2]);
        assert_eq!(pending, vec![3]);
        let second = frames(&mut pending, &[0, 4, 0]);
        assert_eq!(second, vec![3, 4]);
        assert!(pending.is_empty());
        // Less than a frame: nothing yet.
        assert!(frames(&mut pending, &[9, 0]).is_empty());
    }

    #[test]
    fn a_stream_tells_how_much_waits() {
        let mut mixer = MixerState::new();
        let id = mixer.register("player");
        assert_eq!(mixer.queued(id), 0);
        mixer.push_samples(id, &[1; 100]);
        assert_eq!(mixer.queued(id), 100);
        let mut out = vec![0i16; 60];
        assert!(mixer.pop_mixed(&mut out));
        assert_eq!(mixer.queued(id), 40);
        assert_eq!(mixer.queued(id + 9), 0);
    }

    #[test]
    fn two_streams_are_heard_together_each_at_its_own_volume() {
        let mut mixer = MixerState::new();
        let (a, b) = (mixer.register("a"), mixer.register("b"));
        mixer.push_samples(a, &[1000; 4]);
        mixer.push_samples(b, &[2000; 4]);
        mixer.set_volume(b, Some(50), None).unwrap();
        let mut out = vec![0i16; 4];
        assert!(mixer.pop_mixed(&mut out));
        // a at full, b at half volume squared (a quarter): 1000 + 500.
        assert_eq!(out, vec![1500; 4]);
    }

    use super::*;

    #[test]
    fn mixer_registers_scales_and_saturates() {
        let mut mixer = MixerState::new();
        let a = mixer.register("browser");
        let b = mixer.register("music");

        assert_eq!(mixer.list().len(), 2);
        mixer.set_volume(a, Some(50), Some(false)).unwrap();
        mixer.set_volume(b, Some(100), Some(false)).unwrap();

        mixer.push_samples(a, &[20_000, -20_000]);
        mixer.push_samples(b, &[30_000, -30_000]);

        let mut out = [0i16; 2];
        assert!(mixer.pop_mixed(&mut out));
        // a: 20000 * 0.25 = 5000; b: 30000 * 1.0 = 30000 -> clamped to i16::MAX / i16::MIN
        assert_eq!(out, [i16::MAX, i16::MIN]);
    }

    #[test]
    fn muted_stream_contributes_silence() {
        let mut out = [0i16; 2];
        mix_chunks(&mut out, &[(&[1000, -1000], 100, true), (&[2000, -2000], 50, false)]);
        assert_eq!(out, [500, -500]);
    }

    #[test]
    fn parse_list_handles_muted_and_names_with_spaces() {
        let text = "1 80% Firefox Audio\n2 40% muted Media Player\n";
        let parsed = parse_list(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], StreamInfo { id: 1, volume: 80, muted: false, name: "Firefox Audio".into() });
        assert_eq!(parsed[1], StreamInfo { id: 2, volume: 40, muted: true, name: "Media Player".into() });
    }
}
