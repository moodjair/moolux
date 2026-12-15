//! WireGuard for the Network page: the profiles in /etc/wireguard and whether each is up.

use std::fs;
use std::path::Path;

pub const DIR: &str = "/etc/wireguard";

/// A network interface's name from a configuration file's: what Linux takes, and
/// nothing that reads as an option.
pub fn name_of(path: &str) -> Option<String> {
    let name = Path::new(path).file_name()?.to_str()?.strip_suffix(".conf")?;
    let plain = !name.is_empty() && name.len() <= 15 && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    plain.then(|| name.to_string())
}

/// The profiles there are, and for each whether its interface exists.
pub fn profiles() -> Vec<(String, bool)> {
    let mut all: Vec<(String, bool)> = fs::read_dir(DIR)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| name_of(&e.file_name().to_string_lossy()))
        .map(|name| {
            let up = Path::new("/sys/class/net").join(&name).exists();
            (name, up)
        })
        .collect();
    all.sort();
    all
}

#[cfg(test)]
mod tests {
    use super::name_of;

    #[test]
    fn profile_names() {
        assert_eq!(name_of("/home/a/kantor.conf"), Some("kantor".into()));
        assert_eq!(name_of("wg-0_b.conf"), Some("wg-0_b".into()));
        for bad in ["a.txt", ".conf", "-x.conf", "a b.conf", "a;b.conf", "abcdefghijklmnop.conf"] {
            assert_eq!(name_of(bad), None, "{}", bad);
        }
    }
}
