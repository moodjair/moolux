//! The look of the desktop: dark, light or high contrast, with a choice of accent colour.
//!
//! Windows and panels are drawn in the dark palette; the drawing calls of the interface
//! put their colours through [`map`], which gives the chosen theme's colour for each of the
//! palette's. Pictures, icons' own colours and the terminal are left as they are.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

pub const THEMES: [(&str, &str); 7] = [
    ("dark", "Dark"), ("light", "Light"), ("auto", "Auto"), ("contrast", "Contrast"), ("nord", "Nord"), ("slate", "Slate"), ("kopi", "Kopi"),
];
pub const ACCENTS: [(&str, u32, u32); 5] = [("mint", 0x35a854, 0x41584d), ("blue", 0x4f86c6, 0x3d678f), ("purple", 0x8a68b8, 0x6a5090), ("teal", 0x3f9c96, 0x2f7570), ("amber", 0xc08a30, 0x8f6726)];
/// The hours that count as day, for "auto" and the evening night light.
pub const DAYS: [(&str, u32, u32); 3] = [("06:00-18:00", 6, 18), ("07:00-19:00", 7, 19), ("08:00-20:00", 8, 20)];

const DARK: u8 = 0;
const LIGHT: u8 = 1;
const CONTRAST: u8 = 2;
const NORD: u8 = 3;
const SLATE: u8 = 4;
const KOPI: u8 = 5;

/// The greys of the dark palette, darkest first, and what a tinted theme has in their place;
/// greys in between get a colour in between, so that none is left out.
type Ladder = [(u32, u32); 8];
const NORD_GREYS: Ladder = [
    (0x00, 0x14171d), (0x1e, 0x1f242d), (0x2a, 0x272c36), (0x38, 0x343b49), (0x47, 0x434c5e), (0x6a, 0x5f6b82), (0x9d, 0xb0b9ca), (0xff, 0xf4f6fa),
];
const SLATE_GREYS: Ladder = [
    (0x00, 0x05080f), (0x1e, 0x0f172a), (0x2a, 0x162033), (0x38, 0x1e293b), (0x47, 0x334155), (0x6a, 0x566479), (0x9d, 0xa3b1c4), (0xff, 0xf8fafc),
];
const KOPI_GREYS: Ladder = [
    (0x00, 0x0e0a07), (0x1e, 0x1a130e), (0x2a, 0x241b14), (0x38, 0x32271e), (0x47, 0x47382c), (0x6a, 0x6f5b49), (0x9d, 0xbba893), (0xff, 0xfff7ea),
];

static THEME: AtomicU8 = AtomicU8::new(DARK);
static ACCENT: AtomicU8 = AtomicU8::new(0);
static AS_IS: AtomicBool = AtomicBool::new(false);
/// The accent taken from the wallpaper, for `accent=auto:RRGGBB`.
static CUSTOM: AtomicU32 = AtomicU32::new(0);
/// The value of ACCENT that means [`CUSTOM`].
const FROM_WALLPAPER: u8 = ACCENTS.len() as u8;
/// How light the accent and the chosen row made from a wallpaper are (relative luminance):
/// light and dark text both stay readable on them.
const MAIN_LIGHT: f64 = 0.19;
const SELECT_LIGHT: f64 = 0.12;

/// The start and end of the day, in minutes, of the `daylight=` setting.
pub fn day(value: &str) -> (u32, u32) {
    let (_, from, to) = DAYS.into_iter().find(|d| d.0 == value).unwrap_or(DAYS[1]);
    (from * 60, to * 60)
}

fn number(theme: &str) -> u8 {
    match theme {
        "light" => LIGHT,
        "contrast" => CONTRAST,
        "nord" => NORD,
        "slate" => SLATE,
        "kopi" => KOPI,
        _ => DARK,
    }
}

/// The accent a theme comes with, for whoever has not chosen one.
pub fn own_accent(theme: &str) -> &'static str {
    match theme {
        "nord" => "blue",
        "slate" => "teal",
        "kopi" => "amber",
        _ => "mint",
    }
}

/// `colour` as `theme` shows it with the accent in use, whatever theme is on: for the small
/// pictures to choose from. `accent`: the setting, empty for the theme's own.
pub fn preview(theme: &str, accent: &str, colour: u32) -> u32 {
    let accent = if accent.is_empty() { own_accent(theme) } else { accent };
    let known = ACCENTS.iter().position(|a| a.0 == accent).map(|i| i as u8);
    themed(colour, number(theme), known.unwrap_or(ACCENT.load(Ordering::Relaxed)))
}

/// Take the settings `theme=`, `accent=` and `daylight=` at `minute` of the day. True when
/// the look changed.
pub fn apply(theme: &str, accent: &str, daylight: &str, minute: Option<u32>) -> bool {
    let (from, to) = day(daylight);
    let accent = if accent.is_empty() { own_accent(theme) } else { accent };
    let theme = match theme {
        "auto" if minute.is_some_and(|m| m >= from && m < to) => LIGHT,
        _ => number(theme),
    };
    let custom = accent.strip_prefix("auto:").filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok());
    let accent = match custom {
        Some(_) => FROM_WALLPAPER,
        None => ACCENTS.iter().position(|a| a.0 == accent).unwrap_or(0) as u8,
    };
    let custom = custom.unwrap_or(0);
    let before = (THEME.swap(theme, Ordering::Relaxed), ACCENT.swap(accent, Ordering::Relaxed), CUSTOM.swap(custom, Ordering::Relaxed));
    before != (theme, accent, custom)
}

/// How light a colour looks, 0 to 1.
fn luminance(c: u32) -> f64 {
    let f = |v: u32| {
        let v = (v & 255) as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c >> 16) + 0.7152 * f(c >> 8) + 0.0722 * f(c)
}

/// How well one colour reads on another: 1 (not at all) to 21; 4.5 is good for text.
fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The colour for a label on `back` (one of the palette's), ready to be drawn [`as_is`]: the
/// theme's own text colour where that reads well, else black or white, whichever is better.
pub fn label_on(back: u32) -> u32 {
    label_for(map(back), map(crate::ui::TEXT))
}

fn label_for(back: u32, text: u32) -> u32 {
    if contrast(text, back) >= 4.5 {
        return text;
    }
    let (black, white) = (0x000000, 0xffffff);
    if contrast(black, back) > contrast(white, back) { black } else { white }
}

/// The same hue, made as light as `target` (towards black or towards white).
fn as_light_as(colour: u32, target: f64) -> u32 {
    let mix = |to: u32, t: u32| {
        let part = |shift: u32| {
            let (a, b) = (colour >> shift & 255, to >> shift & 255);
            (a * (256 - t) + b * t) / 256
        };
        part(16) << 16 | part(8) << 8 | part(0)
    };
    let to = if luminance(colour) > target { 0 } else { 0xffffff };
    // The first step that reaches the target: at most 256 of them.
    (0..=256).map(|t| mix(to, t)).find(|&c| (luminance(c) > target) != (to == 0)).unwrap_or(to)
}

/// The accent that goes with a picture: the hue most of its coloured pixels have. None for
/// a picture without colour (the first accent serves).
pub fn from_picture(px: &[u32]) -> Option<u32> {
    // Twelve slices of the colour circle: how much colour, and the sum of the colours.
    let mut hues = [(0u64, [0u64; 3]); 12];
    let mut seen = 0u64;
    for &p in px.iter().step_by((px.len() / 20_000).max(1)) {
        seen += 1;
        let (r, g, b) = ((p >> 16 & 255) as i32, (p >> 8 & 255) as i32, (p & 255) as i32);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let chroma = max - min;
        if chroma < 12 || chroma * 5 < max {
            continue;
        }
        let sixths = match max {
            m if m == r => (g - b) as f32 / chroma as f32,
            m if m == g => (b - r) as f32 / chroma as f32 + 2.0,
            _ => (r - g) as f32 / chroma as f32 + 4.0,
        };
        let slot = &mut hues[(sixths.rem_euclid(6.0) * 2.0) as usize % 12];
        let weight = chroma as u64;
        slot.0 += weight;
        for (sum, v) in slot.1.iter_mut().zip([r, g, b]) {
            *sum += v as u64 * weight;
        }
    }
    let (weight, sum) = *hues.iter().max_by_key(|h| h.0)?;
    // A few coloured specks in a grey picture do not count.
    if weight == 0 || weight < seen {
        return None;
    }
    let [r, g, b] = sum.map(|v| (v / weight) as u32);
    // Stronger than the average of the picture, which is often muted: spread from its grey.
    let grey = (r + g + b) / 3;
    let most = r.max(g).max(b) - r.min(g).min(b);
    let strength = if most < 90 { 90 * 100 / most.max(1) } else { 100 };
    let spread = |v: u32| (grey as i32 + (v as i32 - grey as i32) * strength.min(300) as i32 / 100).clamp(0, 255) as u32;
    Some(as_light_as(spread(r) << 16 | spread(g) << 8 | spread(b), MAIN_LIGHT))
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

/// The accent and the colour of the chosen row.
fn accent_colours(accent: u8) -> (u32, u32) {
    if accent == FROM_WALLPAPER {
        let main = CUSTOM.load(Ordering::Relaxed);
        return (main, as_light_as(main, SELECT_LIGHT));
    }
    let (_, main, select) = ACCENTS[usize::from(accent).min(ACCENTS.len() - 1)];
    (main, select)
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

/// The colour a ladder has for the grey `v`.
fn on_ladder(ladder: &Ladder, v: u32) -> u32 {
    let k = ladder.iter().position(|s| s.0 >= v).unwrap_or(ladder.len() - 1).max(1);
    let ((v0, a), (v1, b)) = (ladder[k - 1], ladder[k]);
    let part = |shift: u32| {
        let (a, b) = ((a >> shift & 255) as i32, (b >> shift & 255) as i32);
        (a + (b - a) * (v.clamp(v0, v1) - v0) as i32 / (v1 - v0) as i32) as u32
    };
    part(16) << 16 | part(8) << 8 | part(0)
}

fn themed(colour: u32, theme: u8, accent: u8) -> u32 {
    match colour {
        0x6f8f57 => return accent_colours(accent).0,
        // The chosen row, the button of the window in use, and what lies under a choice. The
        // dark text of the light theme needs them lighter than the dark ones do.
        0x5f7550 | 0x41584d | 0x4a5a40 | 0x3d4a35 if theme == LIGHT => return toward_white(accent_colours(accent).1, 55),
        0x5f7550 | 0x41584d => return accent_colours(accent).1,
        0x4a5a40 | 0x3d4a35 if accent != 0 => return as_light_as(accent_colours(accent).1, SELECT_LIGHT * 0.6),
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
        NORD if is_grey(colour) => on_ladder(&NORD_GREYS, colour & 0xff),
        SLATE if is_grey(colour) => on_ladder(&SLATE_GREYS, colour & 0xff),
        KOPI if is_grey(colour) => on_ladder(&KOPI_GREYS, colour & 0xff),
        _ => colour,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_on_buttons_read_well_everywhere() {
        for theme in [DARK, LIGHT, CONTRAST, NORD, SLATE, KOPI] {
            for accent in 0..ACCENTS.len() as u8 {
                for back in [0x6f8f57, 0xd25454, 0x474747] {
                    let (back, text) = (themed(back, theme, accent), themed(0xdadada, theme, accent));
                    let c = contrast(label_for(back, text), back);
                    assert!(c >= 4.5, "theme {theme} accent {accent}: {c:.2} on {back:06x}");
                }
            }
        }
        // Where the theme's own colour is good it stays.
        assert_eq!(label_for(0x474747, 0xdadada), 0xdadada);
    }

    #[test]
    fn an_accent_from_a_picture_keeps_text_readable() {
        // Mostly blue with a little red: blue; and no colour at all: none.
        let mut px = vec![0x20406cu32; 900];
        px.extend([0x802020; 100]);
        let main = from_picture(&px).unwrap();
        assert!(main & 255 > main >> 16 & 255, "{main:06x}");
        assert_eq!(from_picture(&[0x303030; 500]), None);
        assert_eq!(from_picture(&[]), None);
        for hue in [0x20406c, 0xffff00, 0x001000 * 8, 0x600000, 0xf0c0f0] {
            let main = from_picture(&[hue; 100]).unwrap();
            let select = as_light_as(main, SELECT_LIGHT);
            for back in [main, select] {
                assert!(contrast(0xdadada, back) >= 3.0, "{hue:06x}: {back:06x} {}", contrast(0xdadada, back));
            }
            assert!(contrast(0x222222, main) >= 3.0 && contrast(0x222222, toward_white(select, 55)) >= 4.5, "{hue:06x}");
        }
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
    fn the_tinted_themes_read_well_with_every_accent() {
        for theme in [NORD, SLATE, KOPI] {
            for accent in 0..ACCENTS.len() as u8 {
                let m = |c| themed(c, theme, accent);
                for back in [0x383838, 0x2a2a2a, 0x2f2f2f, 0x474747] {
                    assert!(contrast(m(0xdadada), m(back)) >= 4.5, "{theme}: text on {back:06x}: {}", contrast(m(0xdadada), m(back)));
                    assert!(contrast(m(0x9d9d9d), m(back)) >= 3.0, "{theme}: dim on {back:06x}: {}", contrast(m(0x9d9d9d), m(back)));
                }
                for back in [0x5f7550, 0x41584d, 0x4a5a40, 0x3d4a35] {
                    assert!(contrast(m(0xdadada), m(back)) >= 3.0, "{theme}: on {back:06x} with {accent}: {}", contrast(m(0xdadada), m(back)));
                }
                for back in [0x6f8f57, 0xd25454] {
                    // The accents are the same in every theme: no worse on them than in Dark.
                    let (here, dark) = (contrast(m(0xdadada), m(back)), contrast(0xdadada, themed(back, DARK, accent)));
                    assert!(here >= dark, "{theme}: on {back:06x} with {accent}: {here} {dark}");
                }
                assert!(contrast(m(0x383838), m(0x1e1e1e)) >= 1.15 && contrast(m(0x383838), m(0x474747)) >= 1.15);
            }
            // Darker stays darker all the way, and no grey is left as it was.
            for v in 0..255u32 {
                let (a, b) = (themed(v * 0x010101, theme, 0), themed((v + 1) * 0x010101, theme, 0));
                assert!(luminance(a) <= luminance(b), "{theme}: {v:02x}");
            }
        }
        assert_eq!(themed(0x383838, NORD, 0), 0x343b49);
        assert_eq!(themed(0x123456, NORD, 0), 0x123456, "only greys change");
    }

    #[test]
    fn themes_by_name() {
        for (name, _) in THEMES {
            assert!(ACCENTS.iter().any(|a| a.0 == own_accent(name)), "{name}");
        }
        assert_eq!((number("nord"), number("no such theme"), number("")), (NORD, DARK, DARK));
        assert_eq!(preview("light", "blue", 0x6f8f57), 0x4f86c6);
        assert_eq!(preview("kopi", "", 0x6f8f57), 0xc08a30, "its own accent when none was chosen");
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
