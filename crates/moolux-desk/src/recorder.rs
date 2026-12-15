//! `desk record WIDTH HEIGHT`: the frames the desktop hands over, written as a Motion JPEG
//! AVI in the user's Videos folder. Each frame comes after the number of tenths of a
//! second it stands for.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::process::Command;

use crate::ipc;

pub const FPS: u32 = 10;
/// An AVI's sizes are 32 bits, and old players stop sooner.
const MOST: u64 = 1_900_000_000;

/// Where the parts written only at the end are.
struct Avi<W: Write + Seek> {
    out: W,
    /// Size and place of each frame, from the start of the `movi` list.
    index: Vec<(u32, u32)>,
    movi: u64,
    largest: u32,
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
fn header(width: u32, height: u32, frames: u32, largest: u32, movi_bytes: u32, index_bytes: u32) -> Vec<u8> {
    let mut avih = Vec::new();
    // Microseconds per frame, ..., flags: has an index.
    chunk(&mut avih, b"avih", &words(&[1_000_000 / FPS, 0, 0, 0x10, frames, 0, 1, largest, width, height, 0, 0, 0, 0]));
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
    fn new(mut out: W, width: u32, height: u32) -> io::Result<Avi<W>> {
        let head = header(width, height, 0, 0, 0, 0);
        out.write_all(&head)?;
        Ok(Avi { out, index: Vec::new(), movi: head.len() as u64, largest: 0 })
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
            index.extend_from_slice(b"00dc");
            index.extend(words(&[0x10, at, size]));
        }
        let mut idx1 = Vec::new();
        chunk(&mut idx1, b"idx1", &index);
        self.out.write_all(&idx1)?;
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&header(width, height, self.index.len() as u32, self.largest, movi_bytes, idx1.len() as u32))?;
        self.out.flush()?;
        Ok(self.out)
    }

    fn full(&mut self) -> bool {
        self.out.stream_position().is_ok_and(|at| at > MOST)
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let number = |i: usize| args.get(i).and_then(|a| a.parse::<u32>().ok()).filter(|n| (1..=8192).contains(n)).ok_or("usage: record WIDTH HEIGHT");
    let (w, h) = (number(0)?, number(1)?);
    let folder = format!("{}/Videos", std::env::var("HOME").unwrap_or_else(|_| "/root".into()));
    let _ = fs::create_dir_all(&folder);
    let stamp = Command::new("/bin/date").arg("+%Y%m%d-%H%M%S").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let name = format!("recording-{}.avi", stamp);
    let fail = |e: io::Error| {
        ipc::notify(&format!("recording: {}", e));
        e.to_string()
    };
    let file = fs::OpenOptions::new().write(true).create_new(true).open(format!("{}/{}", folder, name)).map_err(fail)?;
    let mut avi = Avi::new(io::BufWriter::new(file), w, h).map_err(fail)?;
    let mut input = io::stdin().lock();
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    let mut count = [0u8; 4];
    let mut rgb = Vec::new();
    // The end of the input is the end of the recording.
    while !avi.full() && input.read_exact(&mut count).is_ok() && input.read_exact(&mut pixels).is_ok() {
        rgb.clear();
        // Stored as blue, green, red, unused.
        rgb.extend(pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
        let jpeg = moolux_picture::encode_jpeg(w as usize, h as usize, &rgb, 80);
        // A still screen repeats its picture.
        for _ in 0..u32::from_le_bytes(count).min(FPS * 600) {
            avi.frame(&jpeg).map_err(fail)?;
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
        let mut avi = Avi::new(io::Cursor::new(Vec::new()), 16, 8).unwrap();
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
}
