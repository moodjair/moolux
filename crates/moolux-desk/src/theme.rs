//! The look of the desktop: dark, light or high contrast, with a choice of accent colour.
//!
//! Windows and panels are drawn in the dark palette; the drawing calls of the interface
//! put their colours through [`map`], which gives the chosen theme's colour for each of the
//! palette's. Pictures, icons' own colours and the terminal are left as they are.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub const THEMES: [(&str, &str); 4] = [("dark", "Dark"), ("light", "Light"), ("auto", "Auto"), ("contrast", "Contrast")];
pub const ACCENTS: [(&str, u32, u32); 5] = [("mint", 0x6f8f57, 0x5f7550), ("blue", 0x4f86c6, 0x3d678f), ("purple", 0x8a68b8, 0x6a5090), ("teal", 0x3f9c96, 0x2f7570), ("amber", 0xc08a30, 0x8f6726)];
/// The hours that count as day, for "auto" and the evening night light.
pub const DAYS: [(&str, u32, u32); 3] = [("06:00-18:00", 6, 18), ("07:00-19:00", 7, 19), ("08:00-20:00", 8, 20)];

const DARK: u8 = 0;
const LIGHT: u8 = 1;
const CONTRAST: u8 = 2;

static THEME: AtomicU8 = AtomicU8::new(DARK);
static ACCENT: AtomicU8 = AtomicU8::new(0);
static AS_IS: AtomicBool = AtomicBool::new(false);

/// The start and end of the day, in minutes, of the `daylight=` setting.
pub fn day(value: &str) -> (u32, u32) {
    let (_, from, to) = DAYS.into_iter().find(|d| d.0 == value).unwrap_or(DAYS[1]);
    (from * 60, to * 60)
}

/// Take the settings `theme=`, `accent=` and `daylight=` at `minute` of the day. True when
/// the look changed.
pub fn apply(theme: &str, accent: &str, daylight: &str, minute: Option<u32>) -> bool {
    let (from, to) = day(daylight);
    let theme = match theme {
        "light" => LIGHT,
        "contrast" => CONTRAST,
        "auto" if minute.is_some_and(|m| m >= from && m < to) => LIGHT,
        _ => DARK,
    };
    let accent = ACCENTS.iter().position(|a| a.0 == accent).unwrap_or(0) as u8;
    let before = (THEME.swap(theme, Ordering::Relaxed), ACCENT.swap(accent, Ordering::Relaxed));
    before != (theme, accent)
}

/// The settings of the person this program runs as, taken again. True when the look
/// changed: the window is to be drawn anew.
pub fn follow_settings() -> bool {
    let path = format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default());
    let text = std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() < 4096).and_then(|_| std::fs::read_to_string(&path).ok()).unwrap_or_default();
    let value = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|p| p.0 == key).map(|p| p.1)).unwrap_or_default();
    apply(value("theme"), value("accent"), value("daylight"), local_minute())
}

/// The minute of the day, local time.
fn local_minute() -> Option<u32> {
    // SAFETY: time() takes no pointer here; localtime_r writes only into `tm`.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&now, &mut tm).is_null()).then_some(tm)?
    };
    Some((tm.tm_hour * 60 + tm.tm_min) as u32)
}

/// Draw with the colours as given (the terminal chooses its own).
pub fn as_is<T>(draw: impl FnOnce() -> T) -> T {
    let before = AS_IS.swap(true, Ordering::Relaxed);
    let out = draw();
    AS_IS.store(before, Ordering::Relaxed);
    out
}

/// The chosen theme's colour for one of the palette's.
pub fn map(colour: u32) -> u32 {
    if AS_IS.load(Ordering::Relaxed) {
        return colour;
    }
    themed(colour, THEME.load(Ordering::Relaxed), ACCENT.load(Ordering::Relaxed))
}

/// `colour` with `percent` of the way to white.
fn toward_white(colour: u32, percent: u32) -> u32 {
    let part = |shift: u32| {
        let v = colour >> shift & 255;
        v + (255 - v) * percent / 100
    };
    part(16) << 16 | part(8) << 8 | part(0)
}

/// Red, green and blue alike (within a few steps): a neutral colour.
fn is_grey(c: u32) -> bool {
    let (r, g, b) = (c >> 16 & 255, c >> 8 & 255, c & 255);
    r.abs_diff(g) < 6 && g.abs_diff(b) < 6
}

fn themed(colour: u32, theme: u8, accent: u8) -> u32 {
    let (_, main, select) = ACCENTS[usize::from(accent).min(ACCENTS.len() - 1)];
    match colour {
        0x6f8f57 => return main,
        // The dark text of the light theme needs a lighter chosen row than the dark one's.
        0x5f7550 if theme == LIGHT => return toward_white(select, 55),
        0x5f7550 => return select,
        _ => {}
    }
    match theme {
        LIGHT => match colour {
            0x1e1e1e => 0xb4b4b4,
            0x232323 => 0xc8c8c8,
            0x262626 => 0xd6d6d6,
            0x2a2a2a => 0xfbfbfb,
            0x2b2b2b => 0xdcdcdc,
            0x2f2f2f => 0xe6e6e6,
            0x353535 => 0xebebeb,
            0x383838 => 0xf0f0f0,
            0x3a3a3a => 0xdedede,
            0x454545 => 0xc2c2c2,
            0x474747 => 0xd6d6d6,
            0x4a4a4a => 0xcacaca,
            0x5a5a5a => 0xaeaeae,
            0x6a6a6a => 0x969696,
            0xdadada | 0xeeeeec | 0xf0f0f0 => 0x222222,
            0xc8c8c8 => 0x333333,
            0x9d9d9d | 0x9a9a9a => 0x5a5a5a,
            0x8a8a8a => 0x666666,
            0xd8c27e => 0x6e5300,
            // A red that carries dark text, and still shows on white.
            0xd25454 => 0xe06060,
            // A grey the table does not know turns about the middle: dark ones become light and
            // light ones dark, so that nothing is left over from the dark palette.
            c if is_grey(c) => {
                let v = 0xff - (c & 0xff);
                v * 0x010101
            }
            c => c,
        },
        CONTRAST => match colour {
            0x232323 | 0x262626 | 0x2a2a2a | 0x2b2b2b | 0x2f2f2f | 0x353535 | 0x383838 => 0x000000,
            0x3a3a3a | 0x474747 | 0x4a4a4a => 0x262626,
            0x1e1e1e | 0x454545 => 0xc0c0c0,
            0xdadada | 0xeeeeec | 0xf0f0f0 | 0xc8c8c8 => 0xffffff,
            0x9d9d9d | 0x9a9a9a | 0x8a8a8a => 0xe0e0e0,
            0xd8c27e => 0xffff66,
            c => c,
        },
        _ => colour,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much lighter one colour is than another, 1 to 21 (the usual measure of contrast).
    fn contrast(a: u32, b: u32) -> f64 {
        let lum = |c: u32| {
            let f = |v: u32| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c >> 16 & 255) + 0.7152 * f(c >> 8 & 255) + 0.0722 * f(c & 255)
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn the_light_theme_reads_well_with_every_accent() {
        for accent in 0..ACCENTS.len() as u8 {
            let m = |c| themed(c, LIGHT, accent);
            // Body text on the window, the fields, the bars and the buttons.
            for back in [0x383838, 0x2a2a2a, 0x2f2f2f, 0x474747] {
                assert!(contrast(m(0xdadada), m(back)) >= 4.5, "text on {back:06x}: {}", contrast(m(0xdadada), m(back)));
                assert!(contrast(m(0x9d9d9d), m(back)) >= 3.0, "dim on {back:06x}: {}", contrast(m(0x9d9d9d), m(back)));
            }
            // Text on the accent (the chosen row, the main button) and the warning.
            for (name, back) in [("accent", 0x6f8f57), ("select", 0x5f7550), ("warn", 0xd25454)] {
                assert!(contrast(m(0xdadada), m(back)) >= 3.0, "{name} with accent {accent}: {}", contrast(m(0xdadada), m(back)));
            }
            // The window and its border can be told apart.
            assert!(contrast(m(0x383838), m(0x1e1e1e)) >= 1.4);
        }
        // A grey that is nobody's colour turns over.
        assert!(themed(0x333333, LIGHT, 0) > 0xc0c0c0);
    }

    #[test]
    fn the_dark_theme_is_the_palette_and_the_others_keep_text_readable() {
        let bright = |c: u32| ((c >> 16 & 255) * 3 + (c >> 8 & 255) * 6 + (c & 255)) / 10;
        for c in [0x383838, 0xdadada, 0x123456] {
            assert_eq!(themed(c, DARK, 0), c);
        }
        for theme in [DARK, LIGHT, CONTRAST] {
            for back in [0x383838, 0x2a2a2a, 0x2f2f2f, 0x474747] {
                for text in [0xdadada, 0x9d9d9d] {
                    let d = bright(themed(back, theme, 0)).abs_diff(bright(themed(text, theme, 0)));
                    assert!(d > 80, "theme {theme}: {text:06x} on {back:06x}");
                }
            }
        }
        assert_eq!((themed(0x6f8f57, LIGHT, 1), themed(0x5f7550, DARK, 4)), (0x4f86c6, 0x8f6726));
        assert_eq!(day("08:00-20:00"), (480, 1200));
        assert_eq!(day("nonsense"), (420, 1140));
    }
}
