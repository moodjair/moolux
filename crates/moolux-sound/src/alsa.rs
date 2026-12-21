//! The small part of the kernel's ALSA interface that is needed, with no C library.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

const READ_WRITE: u64 = 3;

const fn ioc(direction: u64, kind: u8, number: u8, size: usize) -> u64 {
    direction << 30 | (size as u64) << 16 | (kind as u64) << 8 | number as u64
}

fn ioctl<T>(file: &File, request: u64, value: &mut T) -> io::Result<()> {
    // SAFETY: every request is built with the size of the structure that is passed.
    if unsafe { libc::ioctl(file.as_raw_fd(), request as _, value as *mut T) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Id {
    number: u32,
    interface: i32,
    device: u32,
    subdevice: u32,
    name: [u8; 44],
    index: u32,
}

#[repr(C)]
struct List {
    offset: u32,
    space: u32,
    used: u32,
    count: u32,
    ids: *mut Id,
    reserved: [u8; 50],
}

#[repr(C)]
struct Info {
    id: Id,
    kind: i32,
    access: u32,
    count: u32,
    owner: i32,
    /// For integers: lowest, highest, step.
    range: [i64; 16],
    reserved: [u8; 64],
}

#[repr(C)]
struct Value {
    id: Id,
    indirect: u32,
    values: [i64; 128],
    reserved: [u8; 128],
}

const MIXER: i32 = 2;
const BOOLEAN: i32 = 1;
const INTEGER: i32 = 2;

pub struct Control {
    id: Id,
    pub name: String,
    pub switch: bool,
    pub low: i64,
    pub high: i64,
    pub count: usize,
}

pub struct Mixer {
    file: File,
    pub controls: Vec<Control>,
}

impl Mixer {
    pub fn open(card: u32) -> io::Result<Mixer> {
        let file = OpenOptions::new().read(true).write(true).open(format!("/dev/snd/controlC{}", card))?;
        // SAFETY: all fields are plain numbers.
        let mut list: List = unsafe { std::mem::zeroed() };
        let list_request = ioc(READ_WRITE, b'U', 0x10, size_of::<List>());
        ioctl(&file, list_request, &mut list)?;
        // SAFETY: plain numbers again.
        let mut ids = vec![unsafe { std::mem::zeroed::<Id>() }; list.count.min(512) as usize];
        (list.space, list.ids) = (ids.len() as u32, ids.as_mut_ptr());
        ioctl(&file, list_request, &mut list)?;
        ids.truncate(list.used as usize);
        let mut controls = Vec::new();
        for id in ids.into_iter().filter(|i| i.interface == MIXER) {
            // SAFETY: plain numbers.
            let mut info: Info = unsafe { std::mem::zeroed() };
            info.id = id;
            if ioctl(&file, ioc(READ_WRITE, b'U', 0x11, size_of::<Info>()), &mut info).is_err() {
                continue;
            }
            if info.kind != BOOLEAN && info.kind != INTEGER {
                continue;
            }
            let name = String::from_utf8_lossy(&id.name).trim_end_matches('\0').to_string();
            let switch = info.kind == BOOLEAN;
            controls.push(Control { id, name, switch, low: info.range[0], high: info.range[1], count: (info.count as usize).min(128) });
        }
        Ok(Mixer { file, controls })
    }

    pub fn read(&self, c: &Control) -> io::Result<i64> {
        // SAFETY: plain numbers.
        let mut value: Value = unsafe { std::mem::zeroed() };
        value.id = c.id;
        ioctl(&self.file, ioc(READ_WRITE, b'U', 0x12, size_of::<Value>()), &mut value)?;
        Ok(value.values[0])
    }

    pub fn write(&self, c: &Control, to: i64) -> io::Result<()> {
        // SAFETY: plain numbers.
        let mut value: Value = unsafe { std::mem::zeroed() };
        value.id = c.id;
        value.values[..c.count].fill(to);
        ioctl(&self.file, ioc(READ_WRITE, b'U', 0x13, size_of::<Value>()), &mut value)
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    min: u32,
    max: u32,
    flags: u32,
}

#[repr(C)]
struct HwParams {
    flags: u32,
    masks: [[u32; 8]; 8],
    intervals: [Interval; 21],
    requested: u32,
    changed: u32,
    info: u32,
    msbits: u32,
    rate_num: u32,
    rate_den: u32,
    fifo: u64,
    reserved: [u8; 64],
}

#[repr(C)]
struct Transfer {
    result: i64,
    buffer: *const i16,
    frames: u64,
}

/// struct snd_pcm_sw_params.
#[repr(C)]
struct SwParams {
    tstamp_mode: i32,
    period_step: u32,
    sleep_min: u32,
    avail_min: u64,
    xfer_align: u64,
    start_threshold: u64,
    stop_threshold: u64,
    silence_threshold: u64,
    silence_size: u64,
    boundary: u64,
    proto: u32,
    tstamp_type: u32,
    reserved: [u8; 56],
}

pub const RATE: u32 = 48000;

/// How much a device holds: frames in a period, and periods in the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub period: u32,
    pub periods: u32,
}

impl Size {
    /// Frames in the whole buffer.
    pub const fn frames(self) -> u32 {
        self.period * self.periods
    }

    /// The buffer's length in milliseconds.
    pub const fn millis(self) -> u32 {
        self.frames() * 1000 / RATE
    }
}

/// From short to safe: the mixer daemon starts with the first, which a call needs, and
/// moves on when the card runs empty on a busy machine. The last, a third of a second, is
/// what everything used before.
pub const STEPS: [Size; 3] = [Size { period: 512, periods: 4 }, Size { period: 1024, periods: 4 }, Size { period: 2048, periods: 8 }];
/// What a program playing by itself gets: room for a busy machine, latency does not matter.
pub const SAFE: Size = STEPS[2];
/// The loopback card between the browser and `bt bridge`. The kernel makes both ends of a
/// cable use the same sizes, so `desk` gives the browser's end what the bridge opened.
pub const LOOPBACK: Size = Size { period: 512, periods: 4 };
/// A microphone: read in short pieces, with room for a reader that is late.
pub const RECORD: Size = Size { period: 512, periods: 16 };

/// A device set to 48 kHz, 16 bit: for playing, always stereo.
pub struct Pcm {
    file: File,
    /// What the device took; `None` when it kept its own sizes.
    size: Option<Size>,
    /// How often it ran empty while playing.
    underruns: Cell<u32>,
}

fn parameters(file: &File, channels: u32, size: Option<Size>) -> io::Result<()> {
    // SAFETY: plain numbers.
    let mut p: HwParams = unsafe { std::mem::zeroed() };
    p.masks = [[u32::MAX; 8]; 8];
    p.intervals = [Interval { min: 0, max: u32::MAX, flags: 0 }; 21];
    p.requested = u32::MAX;
    let mut mask = |which: usize, bit: u32| {
        p.masks[which] = [0; 8];
        p.masks[which][0] = 1 << bit;
    };
    mask(0, 3); // read/write, interleaved
    mask(1, 2); // signed 16 bit little endian
    // Counted from the first interval parameter: channels, rate, period size, periods.
    let mut exact = |which: usize, value: u32| p.intervals[which] = Interval { min: value, max: value, flags: 4 };
    exact(2, channels);
    exact(3, RATE);
    if let Some(size) = size {
        exact(5, size.period);
        exact(7, size.periods);
    }
    ioctl(file, ioc(READ_WRITE, b'A', 0x11, size_of::<HwParams>()), &mut p)?;
    Ok(())
}

/// The sizes to try, the one asked for first, then the larger steps; last of all the
/// device's own (`None`).
fn tries(wanted: Size) -> Vec<Option<Size>> {
    let mut all = vec![Some(wanted)];
    all.extend(STEPS.iter().filter(|s| s.frames() > wanted.frames()).map(|&s| Some(s)));
    all.push(None);
    all
}

/// Set the first size of `tries` that the device takes.
fn choose(file: &File, channels: u32, wanted: Size) -> io::Result<Option<Size>> {
    let mut last = None;
    for size in tries(wanted) {
        match parameters(file, channels, size) {
            Ok(()) => return Ok(size),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no sizes")))
}

/// Do not start playing until two periods are there (or `drain` asks for what there is):
/// started at the first write, the card runs empty before the second one comes.
fn wait_to_start(file: &File, size: Size) {
    // SAFETY: plain numbers.
    let mut s: SwParams = unsafe { std::mem::zeroed() };
    let (period, buffer) = (size.period as u64, size.frames() as u64);
    (s.period_step, s.avail_min, s.start_threshold, s.stop_threshold) = (1, period, period * 2, buffer);
    let _ = ioctl(file, ioc(READ_WRITE, b'A', 0x13, size_of::<SwParams>()), &mut s);
}

impl Pcm {
    /// A playback device with room for a busy machine ([`SAFE`]).
    pub fn open(path: &str) -> io::Result<Pcm> {
        Pcm::open_sized(path, SAFE)
    }

    /// A playback device holding `wanted`, or the next larger size it takes.
    pub fn open_sized(path: &str, wanted: Size) -> io::Result<Pcm> {
        let file = OpenOptions::new().write(true).open(path)?;
        let size = choose(&file, 2, wanted)?;
        if let Some(size) = size {
            wait_to_start(&file, size);
        }
        Ok(Pcm { file, size, underruns: Cell::new(0) })
    }

    /// A capture device with so many channels, read in short pieces ([`RECORD`]).
    pub fn capture(path: &str, channels: u32) -> io::Result<Pcm> {
        Pcm::capture_sized(path, channels, RECORD)
    }

    /// A capture device holding `wanted`, or the next larger size it takes.
    pub fn capture_sized(path: &str, channels: u32, wanted: Size) -> io::Result<Pcm> {
        // Not waiting for a device that is in use.
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        // SAFETY: fcntl on a valid descriptor; from now on reads wait for samples.
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, libc::fcntl(file.as_raw_fd(), libc::F_GETFL) & !libc::O_NONBLOCK) };
        let size = choose(&file, channels, wanted)?;
        let pcm = Pcm { file, size, underruns: Cell::new(0) };
        // Without this the first read fails ("File descriptor in bad state").
        pcm.start()?;
        Ok(pcm)
    }

    /// The sizes the device took; `None` when it kept its own.
    pub fn size(&self) -> Option<Size> {
        self.size
    }

    /// How often the device has run empty while we wrote to it.
    pub fn underruns(&self) -> u32 {
        self.underruns.get()
    }

    /// Read interleaved frames of `channels` samples, waiting for them; the number of
    /// frames. Samples that were not fetched in time are lost, not an error.
    pub fn read(&self, samples: &mut [i16], channels: usize) -> io::Result<usize> {
        let mut t = Transfer { result: 0, buffer: samples.as_mut_ptr(), frames: (samples.len() / channels) as u64 };
        match ioctl(&self.file, ioc(2, b'A', 0x51, size_of::<Transfer>()), &mut t) {
            Ok(()) => Ok(t.result.max(0) as usize),
            Err(e) if matches!(e.raw_os_error(), Some(libc::EPIPE | libc::EBADFD)) => self.start().map(|()| 0),
            Err(e) => Err(e),
        }
    }

    fn command(&self, number: u8) -> io::Result<()> {
        // SAFETY: a request without argument.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), ioc(0, b'A', number, 0) as _) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Get ready to take samples (again, after `stop`).
    pub fn start(&self) -> io::Result<()> {
        self.command(0x40)
    }

    /// Write interleaved stereo samples, waiting while the card's buffer is full.
    pub fn write(&self, samples: &[i16]) -> io::Result<()> {
        let mut done = 0;
        while done < samples.len() {
            let mut t = Transfer { result: 0, buffer: samples[done..].as_ptr(), frames: ((samples.len() - done) / 2) as u64 };
            match ioctl(&self.file, ioc(1, b'A', 0x50, size_of::<Transfer>()), &mut t) {
                Ok(()) if t.result > 0 => done += t.result as usize * 2,
                Ok(()) => return Ok(()),
                Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {
                    self.underruns.set(self.underruns.get() + 1);
                    self.command(0x40)?
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Stop at once, dropping what is still in the buffer (pause, seek, next file).
    pub fn stop(&self) -> io::Result<()> {
        self.command(0x43)
    }

    /// Wait until the buffer has played out.
    pub fn drain(&self) -> io::Result<()> {
        self.command(0x44)
    }

    /// Play interleaved stereo samples to the end.
    pub fn play(&self, samples: &[i16]) -> io::Result<()> {
        self.command(0x40)?; // prepare
        for chunk in samples.chunks(2048) {
            let mut done = 0;
            while done < chunk.len() {
                let mut t = Transfer { result: 0, buffer: chunk[done..].as_ptr(), frames: ((chunk.len() - done) / 2) as u64 };
                match ioctl(&self.file, ioc(1, b'A', 0x50, size_of::<Transfer>()), &mut t) {
                    Ok(()) if t.result > 0 => done += t.result as usize * 2,
                    Ok(()) => return Ok(()),
                    // The buffer ran empty: start again.
                    Err(e) if e.raw_os_error() == Some(libc::EPIPE) => self.command(0x40)?,
                    Err(e) => return Err(e),
                }
            }
        }
        self.command(0x44) // drain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_the_kernel_expects() {
        assert_eq!(size_of::<Id>(), 64);
        assert_eq!(size_of::<List>(), 80);
        assert_eq!(size_of::<Info>(), 272);
        assert_eq!(size_of::<Value>(), 1224);
        assert_eq!(size_of::<HwParams>(), 608);
        assert_eq!(size_of::<SwParams>(), 136);
        assert_eq!(size_of::<Transfer>(), 24);
    }

    #[test]
    fn sizes_go_from_short_to_safe() {
        assert_eq!(STEPS.map(|s| s.millis()), [42, 85, 341]);
        assert!(STEPS.windows(2).all(|w| w[0].frames() < w[1].frames()));
        // A call's sound stays well under a fifth of a second on the shortest step.
        assert!(STEPS[0].millis() + LOOPBACK.millis() < 100);
        assert_eq!(tries(STEPS[0]), vec![Some(STEPS[0]), Some(STEPS[1]), Some(STEPS[2]), None]);
        assert_eq!(tries(SAFE), vec![Some(SAFE), None]);
        assert_eq!(tries(RECORD), vec![Some(RECORD), Some(SAFE), None]);
    }
}
