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
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::bluetooth;
use crate::output::Output;
use crate::RATE;

/// Default control & stream socket for `soundd`.
pub const SOCKET: &str = "/run/soundd.sock";

/// Samples per 10 ms stereo mix frame (480 frames * 2 channels).
pub const FRAME_SAMPLES: usize = (RATE as usize / 100) * 2;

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

fn handle_client(stream: UnixStream, state: Arc<Mutex<MixerState>>) {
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
        let id = state.lock().unwrap().register(name);
        let _ = writeln!(writer, "ok {}", id);
        let mut raw = [0u8; FRAME_SAMPLES * 2];
        let mut samples = Vec::with_capacity(FRAME_SAMPLES);
        while let Ok(n) = reader.read(&mut raw) {
            if n == 0 {
                break;
            }
            let aligned = n - (n % 2);
            if aligned == 0 {
                continue;
            }
            samples.clear();
            for chunk in raw[..aligned].chunks_exact(2) {
                samples.push(i16::from_le_bytes([chunk[0], chunk[1]]));
            }
            state.lock().unwrap().push_samples(id, &samples);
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
    let state = Arc::new(Mutex::new(MixerState::new()));

    let mix_state = Arc::clone(&state);
    thread::spawn(move || {
        let mut out: Option<Output> = None;
        let mut buf = vec![0i16; FRAME_SAMPLES];
        loop {
            let active = mix_state.lock().unwrap().pop_mixed(&mut buf);
            if active {
                if out.is_none() {
                    out = Output::open().ok();
                }
                if let Some(device) = out.as_mut() {
                    if device.write(&buf).is_err() {
                        out = None;
                    }
                }
                buf.fill(0);
            } else {
                thread::sleep(Duration::from_millis(10));
            }
        }
    });

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let s = Arc::clone(&state);
                thread::spawn(move || handle_client(stream, s));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
