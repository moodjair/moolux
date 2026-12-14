//! Hardware watchdog keepalive and ACPI `KEY_POWER` button monitor for PID 1.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const EV_KEY: u16 = 1;
const EV_SW: u16 = 5;
const KEY_POWER: u16 = 116;
const SW_LID: u16 = 0;

/// Hardware watchdog handle (`/dev/watchdog` or `/dev/watchdog0`).
pub struct Watchdog {
    file: Option<File>,
    last_ping: Instant,
}

impl Watchdog {
    pub fn open() -> Self {
        let file = ["/dev/watchdog", "/dev/watchdog0"]
            .into_iter()
            .find_map(|p| OpenOptions::new().write(true).open(p).ok());
        if file.is_some() {
            eprintln!("[init] hardware watchdog armed");
        }
        Self {
            file,
            last_ping: Instant::now(),
        }
    }

    pub fn tick(&mut self) {
        let Some(f) = self.file.as_mut() else {
            return;
        };
        if self.last_ping.elapsed() >= Duration::from_secs(15) {
            let _ = f.write_all(b"1");
            self.last_ping = Instant::now();
        }
    }

    /// Disarm using the Linux magic-close `'V'` character before reboot/poweroff.
    pub fn disarm(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.write_all(b"V");
            let _ = f.flush();
        }
    }
}

/// Inspect a raw 24-byte `struct input_event` on 64-bit Linux for `KEY_POWER` press.
pub fn is_power_key_press(ev: &[u8]) -> bool {
    if ev.len() < 24 {
        return false;
    }
    let kind = u16::from_ne_bytes([ev[16], ev[17]]);
    let code = u16::from_ne_bytes([ev[18], ev[19]]);
    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
    kind == EV_KEY && code == KEY_POWER && value == 1
}

/// Inspect a raw 24-byte `struct input_event` on 64-bit Linux for laptop `SW_LID` close.
pub fn is_lid_close_event(ev: &[u8]) -> bool {
    if ev.len() < 24 {
        return false;
    }
    let kind = u16::from_ne_bytes([ev[16], ev[17]]);
    let code = u16::from_ne_bytes([ev[18], ev[19]]);
    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
    kind == EV_SW && code == SW_LID && value == 1
}

/// Spawn a lightweight background thread watching `/dev/input/event*` for `KEY_POWER`.
pub fn spawn_power_button_listener(shutdown_flag: &'static AtomicI32) {
    let _ = thread::Builder::new()
        .name("power-btn".into())
        .spawn(move || loop {
            let mut devs = open_event_devices();
            if devs.is_empty() {
                thread::sleep(Duration::from_secs(5));
                continue;
            }
            let mut buf = [0u8; 24];
            let mut ticks = 0u32;
            loop {
                for f in &mut devs {
                    while let Ok(n) = f.read(&mut buf) {
                        if n < 24 {
                            break;
                        }
                        if is_power_key_press(&buf) {
                            eprintln!("[init] KEY_POWER pressed, shutting down...");
                            shutdown_flag.store(libc::SIGUSR2, Ordering::SeqCst);
                            return;
                        }
                        if is_lid_close_event(&buf) && fs::metadata("/run/moolux.nosuspend").is_err() {
                            eprintln!("[init] lid closed, suspending...");
                            let _ = std::process::Command::new("/bin/moolux")
                                .arg("suspend")
                                .env("PATH", "/bin")
                                .status();
                        }
                    }
                }
                thread::sleep(Duration::from_millis(250));
                ticks += 1;
                if ticks >= 40 {
                    // Periodically re-scan in case hot-plugged input devices appear.
                    break;
                }
            }
        });
}

fn open_event_devices() -> Vec<File> {
    let Ok(rd) = fs::read_dir("/dev/input") else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("event") {
            continue;
        }
        if let Ok(f) = File::open(entry.path()) {
            // Set O_NONBLOCK so reads never stall the loop.
            unsafe {
                let flags = libc::fcntl(f.as_raw_fd(), libc::F_GETFL);
                if flags >= 0 {
                    libc::fcntl(f.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
            }
            files.push(f);
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_power_key_press_event() {
        let mut ev = [0u8; 24];
        ev[16..18].copy_from_slice(&EV_KEY.to_ne_bytes());
        ev[18..20].copy_from_slice(&KEY_POWER.to_ne_bytes());
        ev[20..24].copy_from_slice(&1i32.to_ne_bytes());
        assert!(is_power_key_press(&ev));

        // Key release (value = 0) should not trigger shutdown.
        ev[20..24].copy_from_slice(&0i32.to_ne_bytes());
        assert!(!is_power_key_press(&ev));

        let mut lid = [0u8; 24];
        lid[16..18].copy_from_slice(&EV_SW.to_ne_bytes());
        lid[18..20].copy_from_slice(&SW_LID.to_ne_bytes());
        lid[20..24].copy_from_slice(&1i32.to_ne_bytes());
        assert!(is_lid_close_event(&lid));
    }
}
