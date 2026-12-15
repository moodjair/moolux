//! The user's own keyboard shortcuts (Settings → Shortcuts). They are kept in the
//! `shortcuts=` line of `.desk.conf` as `Keys=action` entries joined by `;`, such as
//! `Super+E=files;Ctrl+Alt+K=htop`. An action is the name of a program of the desktop
//! (`files`, `browser`, ...) or else a command, which runs in a terminal window.

/// Shift, Control, Alt and Super, as the modifier bits of the keymap.
const SHIFT: u32 = 1;
const CTRL: u32 = 4;
const ALT: u32 = 8;
const SUPER: u32 = 64;
/// The modifiers a shortcut looks at; Caps Lock and Num Lock never matter.
pub const MASK: u32 = SHIFT | CTRL | ALT | SUPER;

#[derive(Clone, Debug, PartialEq)]
pub struct Shortcut {
    pub mods: u32,
    /// The key, as the kernel numbers it.
    pub code: u32,
    pub action: String,
}

/// The kernel's number for a key name: a letter, a digit, F1 to F12, or a few others.
pub fn key_code(name: &str) -> Option<u32> {
    let name = name.to_ascii_lowercase();
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return match n {
            1..=10 => Some(58 + n),
            11 | 12 => Some(76 + n),
            _ => None,
        };
    }
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return match name.as_str() {
            "space" => Some(57),
            "enter" | "return" => Some(28),
            "tab" => Some(15),
            "print" => Some(99),
            _ => None,
        };
    };
    for (row, first) in [("qwertyuiop", 16), ("asdfghjkl", 30), ("zxcvbnm", 44)] {
        if let Some(i) = row.find(c) {
            return Some(first + i as u32);
        }
    }
    match c {
        '1'..='9' => Some(2 + c as u32 - '1' as u32),
        '0' => Some(11),
        _ => None,
    }
}

/// `Super+Shift+E` as modifier bits and a key.
pub fn parse_keys(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut parts = text.split('+').map(str::trim).peekable();
    let mut key = None;
    while let Some(p) = parts.next() {
        if parts.peek().is_some() {
            mods |= match p.to_ascii_lowercase().as_str() {
                "shift" => SHIFT,
                "ctrl" | "control" => CTRL,
                "alt" => ALT,
                "super" | "win" | "meta" => SUPER,
                _ => return None,
            };
        } else {
            key = key_code(p);
        }
    }
    // A key alone would take it away from typing.
    (mods != 0).then_some(())?;
    Some((mods, key?))
}

pub fn parse(text: &str) -> Vec<Shortcut> {
    text.split(';')
        .filter_map(|entry| {
            let (keys, action) = entry.split_once('=')?;
            let (mods, code) = parse_keys(keys)?;
            let action = action.trim();
            (!action.is_empty()).then(|| Shortcut { mods, code, action: action.to_string() })
        })
        .collect()
}

/// A shortcut's keys as they are written.
pub fn name(s: &Shortcut) -> String {
    let mut parts: Vec<String> = [(SUPER, "Super"), (CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift")].into_iter().filter(|(b, _)| s.mods & b != 0).map(|(_, n)| n.to_string()).collect();
    let key = (b'a'..=b'z').map(|b| b as char).chain('0'..='9').map(|c| c.to_ascii_uppercase().to_string()).chain((1..=12).map(|n| format!("F{}", n))).chain(["Space", "Enter", "Tab", "Print"].map(String::from)).find(|k| key_code(k) == Some(s.code));
    parts.push(key.unwrap_or_else(|| format!("#{}", s.code)));
    parts.join("+")
}

/// The line to keep: every shortcut as `Keys=action`.
pub fn render(list: &[Shortcut]) -> String {
    list.iter().map(|s| format!("{}={}", name(s), s.action)).collect::<Vec<_>>().join(";")
}

/// What a key press runs, if a shortcut is bound to it.
pub fn find<'a>(list: &'a [Shortcut], mods: u32, code: u32) -> Option<&'a Shortcut> {
    list.iter().find(|s| s.code == code && s.mods == mods & MASK)
}

/// Add one: refused when the keys or the action do not make sense, or are taken.
pub fn add(list: &mut Vec<Shortcut>, keys: &str, action: &str) -> Result<(), String> {
    let (mods, code) = parse_keys(keys).ok_or("write the keys like Super+B or Ctrl+Alt+K (a modifier and a key)")?;
    let action = action.trim();
    if action.is_empty() || action.contains(';') || action.chars().any(char::is_control) {
        return Err("write a program (files, browser...) or a command, without ;".into());
    }
    if list.iter().any(|s| s.mods == mods && s.code == code) {
        return Err("those keys already start something: remove that first".into());
    }
    list.push(Shortcut { mods, code, action: action.to_string() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_and_written() {
        assert_eq!(parse_keys("Super+E"), Some((SUPER, 18)));
        assert_eq!(parse_keys("ctrl+alt+k"), Some((CTRL | ALT, 37)));
        assert_eq!(parse_keys("Super+F11"), Some((SUPER, 87)));
        assert_eq!(parse_keys("Super+0"), Some((SUPER, 11)));
        // A bare key, an unknown modifier or key.
        assert_eq!(parse_keys("E"), None);
        assert_eq!(parse_keys("Hyper+E"), None);
        assert_eq!(parse_keys("Super+Ä"), None);
        let s = Shortcut { mods: SUPER | SHIFT, code: 48, action: "x".into() };
        assert_eq!(name(&s), "Super+Shift+B");
    }

    #[test]
    fn the_line_round_trips_and_ignores_what_is_wrong() {
        let list = parse("Super+E=files;oops;Ctrl+Alt+K=htop -d 5;Super+Q=;Win+B=browser");
        assert_eq!(list.len(), 3);
        assert_eq!(render(&list), "Super+E=files;Ctrl+Alt+K=htop -d 5;Super+B=browser");
        assert_eq!(parse(&render(&list)), list);
    }

    #[test]
    fn a_press_finds_its_shortcut_whatever_the_locks_are() {
        let list = parse("Super+E=files");
        // Caps Lock (2) and Num Lock (16) are not modifiers for this.
        assert_eq!(find(&list, SUPER | 2 | 16, 18).map(|s| s.action.as_str()), Some("files"));
        assert!(find(&list, SUPER | SHIFT, 18).is_none());
        assert!(find(&list, 0, 18).is_none());
    }

    #[test]
    fn adding_refuses_bad_and_taken_keys() {
        let mut list = Vec::new();
        add(&mut list, "Super+B", "browser").unwrap();
        assert!(add(&mut list, "Super+B", "files").is_err());
        assert!(add(&mut list, "B", "files").is_err());
        assert!(add(&mut list, "Super+C", "a;b").is_err());
        assert!(add(&mut list, "Super+C", "  ").is_err());
        assert_eq!(list.len(), 1);
    }
}
