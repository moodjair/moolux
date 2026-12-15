//! The keys of a laptop's keyboard that are not letters: the microphone mute key (with the
//! light in it), the keyboard backlight keys, and the pills for Num Lock.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Osd, State};

pub const MICMUTE: u32 = 248;
pub const KBD_TOGGLE: u32 = 228;
pub const KBD_DOWN: u32 = 229;
pub const KBD_UP: u32 = 230;

/// The keyboard backlight's directory under `/sys/class/leds`, if there is one.
pub fn backlight(leds: &Path) -> Option<PathBuf> {
    fs::read_dir(leds).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains("kbd_backlight")))
}

/// The level after a backlight key: down, up (one step of the card's own), or toggle (off,
/// or back to full).
pub fn step(now: u32, max: u32, code: u32) -> u32 {
    match code {
        KBD_DOWN => now.saturating_sub(1),
        KBD_UP => (now + 1).min(max),
        _ if now > 0 => 0,
        _ => max,
    }
}

/// Percent of the whole.
pub fn percent(level: u32, max: u32) -> u32 {
    (level * 100 + max / 2) / max.max(1)
}

fn number(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Does this computer have a light in its keyboard?
pub fn has_keyboard_light() -> bool {
    backlight(Path::new("/sys/class/leds")).is_some()
}

impl State {
    pub(super) fn backlight_key(&mut self, code: u32) {
        let Some(dir) = backlight(Path::new("/sys/class/leds")) else {
            return self.flash("This keyboard has no backlight".into());
        };
        let max = number(&dir.join("max_brightness")).unwrap_or(1).max(1);
        let now = number(&dir.join("brightness")).unwrap_or(0);
        let to = step(now, max, code);
        if fs::write(dir.join("brightness"), format!("{}\n", to)).is_ok() {
            self.show_osd(Osd::Keyboard(percent(to, max)));
        }
    }

    pub(super) fn mic_mute_key(&mut self) {
        let out = Command::new("/bin/sound").args(["mic", "toggle"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        let Some(muted) = out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim() == "muted") else {
            return self.flash("This sound card has no microphone switch".into());
        };
        // The light in the key, where the laptop has one.
        for led in fs::read_dir("/sys/class/leds").into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().contains("micmute")) {
            let _ = fs::write(led.path().join("brightness"), if muted { "1\n" } else { "0\n" });
        }
        self.show_osd(Osd::Mic(muted));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlight_keys_step_and_toggle() {
        assert_eq!(step(0, 3, KBD_UP), 1);
        assert_eq!(step(3, 3, KBD_UP), 3);
        assert_eq!(step(1, 3, KBD_DOWN), 0);
        assert_eq!(step(0, 3, KBD_DOWN), 0);
        assert_eq!(step(2, 3, KBD_TOGGLE), 0);
        assert_eq!(step(0, 3, KBD_TOGGLE), 3);
        assert_eq!((percent(0, 3), percent(1, 3), percent(3, 3)), (0, 33, 100));
    }

    #[test]
    fn the_backlight_is_found_by_name() {
        let d = std::env::temp_dir().join(format!("desk-leds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("input3::capslock")).unwrap();
        assert_eq!(backlight(&d), None);
        fs::create_dir_all(d.join("tpacpi::kbd_backlight")).unwrap();
        assert_eq!(backlight(&d), Some(d.join("tpacpi::kbd_backlight")));
        let _ = fs::remove_dir_all(&d);
    }
}
