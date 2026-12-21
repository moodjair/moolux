//! Where a program's samples go: the sound card, or the Bluetooth earbuds while they are
//! connected. A playing program moves over when they come, and back when they go.

use std::io;
use std::os::unix::net::UnixStream;

use crate::alsa::{Pcm, Size, SAFE};
use crate::bluetooth;
use crate::mixer;

/// Frames written to the card between two looks for earbuds (half a second).
const LOOK_EVERY: usize = 24000;

enum Way {
    /// Stopped.
    None,
    Card(Pcm),
    Bluetooth(UnixStream),
    /// The mixer daemon, which plays it with what others play.
    Mixer(UnixStream),
}

pub struct Output {
    way: Way,
    since_look: usize,
    /// The card has no volume control: the samples are scaled here.
    soft: bool,
    /// Not by way of the mixer daemon: it is the daemon's own output, or the daemon failed us.
    direct: bool,
    /// How much the card holds when we play on it.
    size: Size,
}

/// The mixer daemon if it runs, else the earbuds if they are there, else the card, ready
/// to take samples.
fn open_way(direct: bool, size: Size) -> Result<Way, String> {
    if !direct {
        if let Some(s) = mixer::open(crate::daemon::SOCKET) {
            return Ok(Way::Mixer(s));
        }
    }
    if bluetooth::routed() {
        if let Some(s) = bluetooth::open(bluetooth::SOCKET) {
            return Ok(Way::Bluetooth(s));
        }
    }
    crate::card(size).map(Way::Card)
}

impl Output {
    /// 48 kHz, 16 bit, stereo.
    pub fn open() -> Result<Output, String> {
        Ok(Output { way: open_way(false, SAFE)?, since_look: 0, soft: crate::soft_volume(), direct: false, size: SAFE })
    }

    /// The same, but on the card or the earbuds themselves (what the mixer daemon uses),
    /// the card holding `size` (or the next larger size it takes).
    pub fn open_direct(size: Size) -> Result<Output, String> {
        Ok(Output { way: open_way(true, size)?, since_look: 0, soft: crate::soft_volume(), direct: true, size })
    }

    /// How often the card has run empty while we wrote to it (on the card only).
    pub fn underruns(&self) -> u32 {
        match &self.way {
            Way::Card(p) => p.underruns(),
            _ => 0,
        }
    }

    /// What the card took: `None` when we do not play on it or it kept its own sizes.
    pub fn size(&self) -> Option<Size> {
        match &self.way {
            Way::Card(p) => p.size(),
            _ => None,
        }
    }

    fn begin(&mut self) -> io::Result<()> {
        if let Way::None = self.way {
            self.way = open_way(self.direct, self.size).map_err(io::Error::other)?;
        }
        match &self.way {
            Way::Card(p) => p.start(),
            _ => Ok(()),
        }
    }

    /// Get ready to take samples (again, after `stop`).
    pub fn start(&mut self) -> io::Result<()> {
        // Stopped while the card was open, the earbuds may have come since.
        if matches!(self.way, Way::Card(_)) && bluetooth::routed() {
            self.way = Way::None;
        }
        self.begin()
    }

    /// Write interleaved stereo samples, waiting while there is no room.
    pub fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        if let Way::Card(_) = self.way {
            self.since_look += samples.len() / 2;
            if self.since_look >= LOOK_EVERY {
                self.since_look = 0;
                if let Some(s) = bluetooth::routed().then(|| bluetooth::open(bluetooth::SOCKET)).flatten() {
                    self.way = Way::Bluetooth(s);
                }
            }
        }
        match &mut self.way {
            Way::Card(p) => p.write(&crate::loudness(samples, self.soft)),
            Way::Mixer(s) => {
                if mixer::write(s, samples).is_ok() {
                    return Ok(());
                }
                // The daemon is gone or stuck: play by ourselves from here on.
                (self.way, self.direct) = (Way::None, true);
                self.begin()?;
                self.write(samples)
            }
            Way::Bluetooth(s) => {
                if bluetooth::write(s, samples).is_ok() {
                    return Ok(());
                }
                // The earbuds are gone: on with the speakers.
                self.way = Way::None;
                self.begin()?;
                self.write(samples)
            }
            Way::None => {
                self.begin()?;
                self.write(samples)
            }
        }
    }

    /// Stop at once, dropping what has not been heard (pause, seek, next file).
    pub fn stop(&mut self) {
        match &self.way {
            Way::Card(p) => {
                let _ = p.stop();
            }
            // Closing drops what the daemon has not sent yet.
            _ => self.way = Way::None,
        }
    }

    /// Wait until everything has been heard.
    pub fn drain(self) {
        match self.way {
            Way::Card(p) => {
                let _ = p.drain();
            }
            Way::Bluetooth(s) => bluetooth::drain(s),
            Way::Mixer(s) => mixer::drain(s),
            Way::None => {}
        }
    }
}
