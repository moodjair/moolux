//! `desk record WIDTH HEIGHT`: the frames the desktop hands over, written as a Motion JPEG
//! AVI in the user's Videos folder. Each frame comes after the number of tenths of a
//! second it stands for.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::process::Command;

use crate::ipc;

pub const FPS: u32 = 10;
/// 48 kHz, 16 bit, two channels.
/// Marks an index entry as sound.
const SOUND: u32 = 1 << 31;
const AUDIO_BYTES_PER_SECOND: u32 = 192_000;
/// An AVI's sizes are 32 bits, and old players stop sooner.
const MOST: u64 = 1_900_000_000;

/// Where the parts written only at the end are.
struct Avi<W: Write + Seek> {
    out: W,
    /// Size and place of each frame, from the start of the `movi` list.
    index: Vec<(u32, u32)>,
    movi: u64,
    largest: u32,
    /// The sound is kept: bytes of it so far, or none when the recording has no sound.
    audio: Option<u32>,
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Everything before the first frame. `frames` and `largest` are 0 until known.
fn header(width: u32, height: u32, frames: u32, largest: u32, movi_bytes: u32, index_bytes: u32, audio: Option<u32>) -> Vec<u8> {
    let mut avih = Vec::new();
    // Microseconds per frame, ..., flags: has an index.
    chunk(&mut avih, b"avih", &words(&[1_000_000 / FPS, 0, 0, 0x10, frames, 0, 1 + audio.is_some() as u32, largest, width, height, 0, 0, 0, 0]));
    let mut strh = b"vidsMJPG".to_vec();
    strh.extend(words(&[0, 0, 0, 1, FPS, 0, frames, largest, u32::MAX, 0]));
    strh.extend([0, 0, 0, 0]);
    strh.extend((width as u16).to_le_bytes());
    strh.extend((height as u16).to_le_bytes());
    let mut strf = words(&[40, width, height]);
    strf.extend([1, 0, 24, 0]);
    strf.extend_from_slice(b"MJPG");
    strf.extend(words(&[width * height * 3, 0, 0, 0, 0]));
    let mut strl = b"strl".to_vec();
    chunk(&mut strl, b"strh", &strh);
    chunk(&mut strl, b"strf", &strf);
    let mut hdrl = b"hdrl".to_vec();
    hdrl.extend(avih);
    chunk(&mut hdrl, b"LIST", &strl);
    // The sound, when there is some: 48 kHz, 16 bit, stereo, as it is.
    if let Some(bytes) = audio {
        let mut strh = b"auds".to_vec();
        strh.extend([0; 4]);
        // Flags, priority and language, initial frames; one unit is a 4 byte sample frame.
        strh.extend(words(&[0, 0, 0, 4, AUDIO_BYTES_PER_SECOND, 0, bytes / 4, 0, u32::MAX, 4]));
        strh.extend([0; 8]);
        let mut strf = Vec::new();
        // PCM, 2 channels, 48000 Hz, bytes a second, block of 4, 16 bits.
        strf.extend(1u16.to_le_bytes());
        strf.extend(2u16.to_le_bytes());
        strf.extend(48_000u32.to_le_bytes());
        strf.extend(AUDIO_BYTES_PER_SECOND.to_le_bytes());
        strf.extend(4u16.to_le_bytes());
        strf.extend(16u16.to_le_bytes());
        let mut strl = b"strl".to_vec();
        chunk(&mut strl, b"strh", &strh);
        chunk(&mut strl, b"strf", &strf);
        chunk(&mut hdrl, b"LIST", &strl);
    }
    let mut all = b"RIFF".to_vec();
    let size = 4 + (hdrl.len() as u32 + 8) + (movi_bytes + 12) + index_bytes;
    all.extend(size.to_le_bytes());
    all.extend_from_slice(b"AVI ");
    chunk(&mut all, b"LIST", &hdrl);
    all.extend_from_slice(b"LIST");
    all.extend((movi_bytes + 4).to_le_bytes());
    all.extend_from_slice(b"movi");
    all
}

impl<W: Write + Seek> Avi<W> {
    fn new(mut out: W, width: u32, height: u32, audio: bool) -> io::Result<Avi<W>> {
        let audio = audio.then_some(0);
        let head = header(width, height, 0, 0, 0, 0, audio);
        out.write_all(&head)?;
        Ok(Avi { out, index: Vec::new(), movi: head.len() as u64, largest: 0, audio })
    }

    /// A piece of sound, between the pictures it was heard with.
    fn sound(&mut self, pcm: &[u8]) -> io::Result<()> {
        let Some(total) = self.audio.as_mut() else { return Ok(()) };
        *total += pcm.len() as u32;
        let at = self.out.stream_position()?;
        self.index.push(((at - self.movi + 4) as u32, pcm.len() as u32 | SOUND));
        self.out.write_all(b"01wb")?;
        self.out.write_all(&(pcm.len() as u32).to_le_bytes())?;
        self.out.write_all(pcm)?;
        if pcm.len() % 2 == 1 {
            self.out.write_all(&[0])?;
        }
        Ok(())
    }

    fn frame(&mut self, jpeg: &[u8]) -> io::Result<()> {
        let at = self.out.stream_position()?;
        let size = jpeg.len() as u32;
        // Offsets in the index count from the word "movi".
        self.index.push(((at - self.movi + 4) as u32, size));
        self.largest = self.largest.max(size);
        self.out.write_all(b"00dc")?;
        self.out.write_all(&size.to_le_bytes())?;
        self.out.write_all(jpeg)?;
        if size % 2 == 1 {
            self.out.write_all(&[0])?;
        }
        Ok(())
    }

    fn finish(mut self, width: u32, height: u32) -> io::Result<W> {
        let movi_bytes = (self.out.stream_position()? - self.movi) as u32;
        let mut index = Vec::new();
        for &(at, size) in &self.index {
            // The top bit of the size marks a piece of sound, as it is kept in memory.
            index.extend_from_slice(if size & SOUND != 0 { b"01wb" } else { b"00dc" });
            index.extend(words(&[0x10, at, size & !SOUND]));
        }
        let mut idx1 = Vec::new();
        chunk(&mut idx1, b"idx1", &index);
        self.out.write_all(&idx1)?;
        self.out.seek(SeekFrom::Start(0))?;
        let pictures = self.index.iter().filter(|e| e.1 & SOUND == 0).count() as u32;
        self.out.write_all(&header(width, height, pictures, self.largest, movi_bytes, idx1.len() as u32, self.audio))?;
        self.out.flush()?;
        Ok(self.out)
    }

    fn full(&mut self) -> bool {
        self.out.stream_position().is_ok_and(|at| at > MOST)
    }
}

/// Listen to the microphone: pieces of a tenth of a second as bytes, and the flag that ends it.
fn listen() -> (std::sync::mpsc::Receiver<Vec<u8>>, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let (send, pieces) = std::sync::mpsc::channel();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        // A card without a microphone leaves the recording without sound; the pictures matter more.
        let Ok(mut input) = moolux_sound::Input::open() else { return };
        let mut samples = vec![0i16; 4800 * 2];
        while !flag.load(Relaxed) {
            match input.read(&mut samples) {
                Ok(0) => continue,
                Ok(n) => {
                    let bytes: Vec<u8> = samples[..n * 2].iter().flat_map(|s| s.to_le_bytes()).collect();
                    if send.send(bytes).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    (pieces, stop)
}

pub fn run(args: &[String]) -> Result<(), String> {
    let number = |i: usize| args.get(i).and_then(|a| a.parse::<u32>().ok()).filter(|n| (1..=8192).contains(n)).ok_or("usage: record WIDTH HEIGHT");
    let (w, h) = (number(0)?, number(1)?);
    let with_sound = args.get(2).is_some_and(|a| a == "audio");
    let folder = format!("{}/Videos", std::env::var("HOME").unwrap_or_else(|_| "/root".into()));
    let _ = fs::create_dir_all(&folder);
    let stamp = Command::new("/bin/date").arg("+%Y%m%d-%H%M%S").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let name = format!("recording-{}.avi", stamp);
    let fail = |e: io::Error| {
        ipc::notify(&format!("recording: {}", e));
        e.to_string()
    };
    let file = fs::OpenOptions::new().write(true).create_new(true).open(format!("{}/{}", folder, name)).map_err(fail)?;
    let mut avi = Avi::new(io::BufWriter::new(file), w, h, with_sound).map_err(fail)?;
    // The microphone is listened to on a thread of its own, and written between the pictures.
    let sound = with_sound.then(listen);
    let mut input = io::stdin().lock();
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    let mut count = [0u8; 4];
    let mut rgb = Vec::new();
    // The end of the input is the end of the recording.
    while !avi.full() && input.read_exact(&mut count).is_ok() && input.read_exact(&mut pixels).is_ok() {
        rgb.clear();
        // Stored as blue, green, red, unused.
        rgb.extend(pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
        if let Some((pieces, _)) = &sound {
            while let Ok(piece) = pieces.try_recv() {
                avi.sound(&piece).map_err(fail)?;
            }
        }
        let jpeg = moolux_picture::encode_jpeg(w as usize, h as usize, &rgb, 80);
        // A still screen repeats its picture.
        for _ in 0..u32::from_le_bytes(count).min(FPS * 600) {
            avi.frame(&jpeg).map_err(fail)?;
        }
    }
    if let Some((pieces, stop)) = sound {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        while let Ok(piece) = pieces.try_recv() {
            avi.sound(&piece).map_err(fail)?;
        }
    }
    avi.finish(w, h).map_err(fail)?;
    ipc::notify(&format!("Saved Videos/{}", name));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_holds_together() {
        let mut avi = Avi::new(io::Cursor::new(Vec::new()), 16, 8, false).unwrap();
        avi.frame(&[1, 2, 3]).unwrap();
        avi.frame(&[4, 5]).unwrap();
        let file = avi.finish(16, 8).unwrap().into_inner();
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&file[..4], &file[8..12]), (&b"RIFF"[..], &b"AVI "[..]));
        assert_eq!(word(4), file.len() - 8);
        let movi = file.windows(4).position(|w| w == b"movi").unwrap();
        // The list's size reaches the index, and the index finds both frames.
        let idx1 = movi + word(movi - 4);
        assert_eq!(&file[idx1..idx1 + 4], b"idx1");
        for (k, frame) in [&[1u8, 2, 3][..], &[4, 5]].into_iter().enumerate() {
            let entry = idx1 + 8 + 16 * k;
            let at = movi + word(entry + 8);
            assert_eq!((&file[at..at + 4], word(at + 4), word(entry + 12)), (&b"00dc"[..], frame.len(), frame.len()));
            assert_eq!(&file[at + 8..at + 8 + frame.len()], frame);
        }
    }

    #[test]
    fn a_recording_with_sound_has_a_second_stream_and_its_chunks() {
        let mut avi = Avi::new(io::Cursor::new(Vec::new()), 16, 8, true).unwrap();
        avi.frame(&[1, 2, 3]).unwrap();
        avi.sound(&[9; 8]).unwrap();
        let file = avi.finish(16, 8).unwrap().into_inner();
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let find = |what: &[u8]| file.windows(4).position(|w| w == what);
        assert!(find(b"auds").is_some() && find(b"01wb").is_some());
        // Two streams in the main header; one picture; the sound's 8 bytes are 2 sample frames.
        let avih = find(b"avih").unwrap() + 8;
        assert_eq!((word(avih + 16), word(avih + 24)), (1, 2));
        let auds = find(b"auds").unwrap();
        assert_eq!(word(auds + 32), 2);
        // The index names the sound with its own size.
        let idx1 = find(b"idx1").unwrap();
        assert_eq!(&file[idx1 + 8 + 16..idx1 + 12 + 16], b"01wb");
        assert_eq!(word(idx1 + 8 + 16 + 12), 8);
    }
}
