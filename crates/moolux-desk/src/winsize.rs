//! Windows open the size they had when they were closed: each program that can change
//! its size keeps it in `.desk.conf` as `size-NAME=WxH` (NAME is the program, such as
//! `files`; the terminal has its own `term_size`).

use std::fs;

const LEAST: i32 = 240;
const MOST: i32 = 4096;

/// "900x560" as a size, if it is a usable one.
pub fn parse(text: &str) -> Option<(i32, i32)> {
    let (w, h) = text.trim().split_once('x')?;
    let (w, h) = (w.parse::<i32>().ok()?, h.parse::<i32>().ok()?);
    ((LEAST..=MOST).contains(&w) && (LEAST..=MOST).contains(&h)).then_some((w, h))
}

/// A program name that is fit to be part of a key.
fn key(name: &str) -> Option<String> {
    (!name.is_empty() && name != "term" && name.len() < 32 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| format!("size-{}", name))
}

fn path() -> String {
    format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())
}

/// The size `name` had last time.
pub fn load(name: &str) -> Option<(i32, i32)> {
    let key = key(name)?;
    let text = fs::read_to_string(path()).ok()?;
    text.lines().find_map(|l| l.strip_prefix(key.as_str())?.strip_prefix('=')).and_then(parse)
}

/// The settings text with the size of `name` set.
pub fn with_size(text: &str, name: &str, (w, h): (i32, i32)) -> Option<String> {
    let key = key(name)?;
    let mut out: String = text.lines().filter(|l| l.split_once('=').is_none_or(|p| p.0 != key)).map(|l| format!("{}\n", l)).collect();
    out += &format!("{}={}x{}\n", key, w, h);
    Some(out)
}

/// Keep the size, unless it is what it already is.
pub fn store(name: &str, size: (i32, i32)) {
    if load(name) == Some(size) || parse(&format!("{}x{}", size.0, size.1)).is_none() {
        return;
    }
    let old = fs::read_to_string(path()).unwrap_or_default();
    if let Some(text) = with_size(&old, name, size) {
        let _ = fs::write(path(), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_with_sense() {
        assert_eq!(parse("900x560"), Some((900, 560)));
        assert_eq!(parse(" 640x320\n"), Some((640, 320)));
        assert_eq!(parse("10x10"), None);
        assert_eq!(parse("99999x500"), None);
        assert_eq!(parse("wide"), None);
    }

    #[test]
    fn a_size_replaces_the_old_one_and_leaves_the_rest() {
        let text = "lang=id\nsize-files=800x500\nsize-edit=700x400\n";
        assert_eq!(with_size(text, "files", (1000, 600)).unwrap(), "lang=id\nsize-edit=700x400\nsize-files=1000x600\n");
        assert_eq!(with_size("", "edit", (700, 400)).unwrap(), "size-edit=700x400\n");
        // The terminal keeps its own, and odd names are not keys.
        assert_eq!(with_size(text, "term", (1, 1)), None);
        assert_eq!(with_size(text, "a=b", (500, 500)), None);
    }
}
