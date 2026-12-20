//! The way to the mixer daemon (`sound daemon`): while it runs, programs that play hand it
//! their samples instead of taking the sound card for themselves, so that several can be
//! heard at once, each with a volume of its own (`sound streams`, `sound app-volume`).
//! The daemon itself plays on the card or the earbuds (see `output`).

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// What waits between a program and the daemon: small, so that pause and stop are heard
/// soon (about a tenth of a second).
const BUFFERED: libc::c_int = 8192;

/// The name the daemon lists the stream under: the program's own.
fn app_name() -> String {
    if let Some(name) = std::env::var_os("MOOLUX_SOUND_NAME").map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.trim().is_empty()) {
        return name.chars().filter(|c| !c.is_control()).take(40).collect();
    }
    let arg0 = std::env::args_os().next().unwrap_or_default();
    let name = std::path::Path::new(&arg0).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    if name.trim().is_empty() {
        "app".into()
    } else {
        name
    }
}

/// A connection that takes samples; None when the daemon is not there or has nowhere to play.
pub(crate) fn open(socket: &str) -> Option<UnixStream> {
    let mut s = UnixStream::connect(socket).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    // Held up while the card is busy elsewhere; after this long the caller tries another way.
    s.set_write_timeout(Some(Duration::from_secs(10))).ok()?;
    s.write_all(format!("play {}\n", app_name()).as_bytes()).ok()?;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < 64 {
        s.read_exact(&mut byte).ok()?;
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
    }
    if !line.starts_with(b"ok") {
        return None;
    }
    s.set_read_timeout(None).ok()?;
    // SAFETY: SO_SNDBUF takes an int.
    unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF, (&BUFFERED as *const libc::c_int).cast(), 4) };
    Some(s)
}

pub(crate) fn write(s: &mut UnixStream, samples: &[i16]) -> io::Result<()> {
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    s.write_all(&bytes)
}

/// Wait until everything written has been played: the daemon closes when its queue is empty.
pub(crate) fn drain(mut s: UnixStream) {
    let _ = s.shutdown(Shutdown::Write);
    let _ = s.set_read_timeout(Some(Duration::from_secs(15)));
    let mut sink = [0u8; 16];
    while matches!(s.read(&mut sink), Ok(n) if n > 0) {}
}
