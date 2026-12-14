//! Which device sound goes to and comes from, when the user chose one; and a volume done
//! here, for an output without a control of its own (a monitor's HDMI).

use std::fs;

use crate::{all_cards, loopback};

const OUTPUT: &str = "/etc/sound-output";
const INPUT: &str = "/etc/sound-input";
const SOFT: &str = "/etc/sound-volume";

/// A device that plays or records: `pcmC{card}D{device}`, and what it calls itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub card: u32,
    pub device: u32,
    pub name: String,
}

/// The card and device in a name such as `pcmC1D3p`.
pub(crate) fn numbers(file: &str) -> Option<(u32, u32)> {
    let (card, device) = file.strip_prefix("pcmC")?.strip_suffix(['p', 'c'])?.split_once('D')?;
    Some((card.parse().ok()?, device.parse().ok()?))
}

fn ports(end: char) -> Vec<Port> {
    let skip = loopback();
    let mut found: Vec<Port> = fs::read_dir("/dev/snd")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(end).then(|| numbers(&name)).flatten()
        })
        .filter(|&(card, _)| Some(card) != skip && all_cards().contains(&card))
        .map(|(card, device)| {
            let info = fs::read_to_string(format!("/proc/asound/card{}/pcm{}{}/info", card, device, end)).unwrap_or_default();
            let of = |key: &str| info.lines().find_map(|l| l.strip_prefix(key)).map(str::trim);
            let id = fs::read_to_string(format!("/proc/asound/card{}/id", card)).unwrap_or_default();
            let name = format!("{}: {}", id.trim(), of("name:").unwrap_or("sound device"));
            Port { card, device, name }
        })
        .collect();
    found.sort_by_key(|p| (p.card, p.device));
    found
}

/// Where sound can go.
pub fn outputs() -> Vec<Port> {
    ports('p')
}

/// Where it can come from.
pub fn inputs() -> Vec<Port> {
    ports('c')
}

fn read(path: &str) -> Option<(u32, u32)> {
    let text = fs::read_to_string(path).ok()?;
    let (card, device) = text.trim().split_once(',')?;
    Some((card.parse().ok()?, device.parse().ok()?))
}

/// The output the user chose, as long as it is there.
pub fn output() -> Option<(u32, u32)> {
    read(OUTPUT).filter(|&(c, d)| outputs().iter().any(|p| (p.card, p.device) == (c, d)))
}

pub fn input() -> Option<(u32, u32)> {
    read(INPUT).filter(|&(c, d)| inputs().iter().any(|p| (p.card, p.device) == (c, d)))
}

fn choose(path: &str, list: &[Port], which: Option<usize>) -> Result<(), String> {
    let done = match which {
        None => match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        Some(n) => {
            let port = list.get(n.wrapping_sub(1)).ok_or("there is no device with that number")?;
            fs::write(path, format!("{},{}\n", port.card, port.device))
        }
    };
    done.map_err(|e| format!("{}: {} (choosing needs an administrator)", path, e))
}

/// Choose by the number in the list (from 1), or none: the machine picks.
pub fn set_output(which: Option<usize>) -> Result<(), String> {
    choose(OUTPUT, &outputs(), which)
}

pub fn set_input(which: Option<usize>) -> Result<(), String> {
    choose(INPUT, &inputs(), which)
}

/// The volume done in software, in percent, and whether it is muted.
pub(crate) fn soft() -> (i64, bool) {
    let text = fs::read_to_string(SOFT).unwrap_or_default();
    let mut words = text.split_whitespace();
    let level = words.next().and_then(|w| w.parse().ok()).unwrap_or(100);
    (i64::clamp(level, 0, 100), words.next() == Some("muted"))
}

pub(crate) fn set_soft(level: Option<i64>, on: Option<bool>) -> Result<(), String> {
    let (old, muted) = soft();
    let text = format!("{}{}\n", level.unwrap_or(old).clamp(0, 100), if on.map_or(muted, |on| !on) { " muted" } else { "" });
    fs::write(SOFT, text).map_err(|e| format!("{}: {}", SOFT, e))
}

/// Make samples quieter; the ear hears loudness roughly as the square.
pub(crate) fn scale(samples: &[i16], level: i64, muted: bool) -> Vec<i16> {
    let factor = if muted { 0 } else { level * level };
    samples.iter().map(|&s| (s as i64 * factor / 10_000) as i16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_and_software_volume() {
        assert_eq!(numbers("pcmC1D3p"), Some((1, 3)));
        assert_eq!((numbers("controlC0"), numbers("pcmC0D0x")), (None, None));
        assert_eq!(scale(&[1000, -1000], 100, false), [1000, -1000]);
        assert_eq!(scale(&[1000, -1000], 50, false), [250, -250]);
        assert_eq!(scale(&[1000], 80, true), [0]);
    }
}
