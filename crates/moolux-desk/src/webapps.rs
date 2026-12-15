//! Web apps: a web site that opens in a window of its own, without the browser's tabs and
//! address bar (`chromium --app=URL`), and is listed in the Start Menu like any program.
//! They are kept in `~/.config/desk-webapps`, one `Name<TAB>URL` a line.
//!
//!     desk webapp list
//!     desk webapp add NAME URL
//!     desk webapp remove NAME

use std::fs;
use std::path::PathBuf;

/// Ready to add with one click in Settings.
pub const PRESETS: [(&str, &str); 6] = [
    ("WhatsApp", "https://web.whatsapp.com"),
    ("Gmail", "https://mail.google.com"),
    ("Google Meet", "https://meet.google.com"),
    ("Microsoft Teams", "https://teams.microsoft.com"),
    ("Notion", "https://www.notion.so"),
    ("YouTube", "https://www.youtube.com"),
];

const MOST: usize = 32;

fn file(home: &str) -> PathBuf {
    PathBuf::from(home).join(".config/desk-webapps")
}

/// `Name<TAB>URL` lines as (name, address), the usable ones only.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|l| l.split_once('\t')).filter(|(n, u)| valid_name(n) && valid_url(u)).map(|(n, u)| (n.to_string(), u.to_string())).take(MOST).collect()
}

fn render(list: &[(String, String)]) -> String {
    list.iter().map(|(n, u)| format!("{}\t{}\n", n, u)).collect()
}

pub fn load(home: &str) -> Vec<(String, String)> {
    parse(&fs::read_to_string(file(home)).unwrap_or_default())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 30 && !name.chars().any(|c| c.is_control())
}

/// An http or https address with a host, and nothing that could be read as an option or
/// that a command line would split.
pub fn valid_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:@".contains(c)) && !url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\'')
}

/// The arguments that start a web app, as the Start Menu runs them.
pub fn command(url: &str) -> Vec<String> {
    vec!["chromium".into(), format!("app:{}", url)]
}

/// `app:ADDRESS` as the address, when it is one fit to open.
pub fn app_address(arg: &str) -> Option<&str> {
    arg.strip_prefix("app:").filter(|u| valid_url(u))
}

pub fn add(home: &str, name: &str, url: &str) -> Result<(), String> {
    let name = name.trim();
    if !valid_name(name) {
        return Err("write a name of up to 30 letters".into());
    }
    if !valid_url(url.trim()) {
        return Err("write the address like https://example.com".into());
    }
    let mut list = load(home);
    if list.len() >= MOST {
        return Err(format!("at most {} web apps", MOST));
    }
    list.retain(|(n, _)| n != name);
    list.push((name.to_string(), url.trim().to_string()));
    save(home, &list)
}

pub fn remove(home: &str, name: &str) -> Result<(), String> {
    let mut list = load(home);
    let before = list.len();
    list.retain(|(n, _)| n != name);
    if list.len() == before {
        return Err(format!("no web app called {}", name));
    }
    save(home, &list)
}

fn save(home: &str, list: &[(String, String)]) -> Result<(), String> {
    let path = file(home);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(&path, render(list)).map_err(|e| format!("{}: {}", path.display(), e))
}

/// `desk webapp ...`
pub fn run(args: &[String]) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "no HOME")?;
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["list"] | [] => {
            for (n, u) in load(&home) {
                println!("{}\t{}", n, u);
            }
            Ok(())
        }
        ["add", name, url] => add(&home, name, url),
        ["remove", name] => remove(&home, name),
        _ => Err("usage: desk webapp list | add NAME URL | remove NAME".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_web_addresses_are_accepted() {
        for good in ["https://web.whatsapp.com", "http://localhost:8080/app?x=1", "https://a.b/c#d"] {
            assert!(valid_url(good), "{}", good);
        }
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "https://", "https://exa mple.com", "https://x.com/\"q", "--app=https://x.com", "ftp://x.com", "https://x.com/a b"] {
            assert!(!valid_url(bad), "{}", bad);
        }
        assert_eq!(app_address("app:https://x.com"), Some("https://x.com"));
        assert_eq!(app_address("app:file:///x"), None);
        assert_eq!(app_address("https://x.com"), None);
        assert!(PRESETS.iter().all(|(n, u)| valid_name(n) && valid_url(u)));
    }

    #[test]
    fn the_list_is_kept_added_to_replaced_and_trimmed() {
        let home = std::env::temp_dir().join(format!("desk-webapps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let h = home.to_str().unwrap();
        add(h, "Mail", "https://mail.example.com").unwrap();
        add(h, "Notes", "https://notes.example.com").unwrap();
        add(h, "Mail", "https://mail2.example.com").unwrap();
        assert_eq!(load(h), [("Notes".to_string(), "https://notes.example.com".to_string()), ("Mail".to_string(), "https://mail2.example.com".to_string())]);
        assert!(add(h, "", "https://x.com").is_err() && add(h, "X", "javascript:1").is_err());
        remove(h, "Notes").unwrap();
        assert!(remove(h, "Notes").is_err());
        assert_eq!(load(h).len(), 1);
        // Lines that are not usable are ignored.
        assert_eq!(parse("Bad\tjavascript:1\nno tab here\nOk\thttps://ok.com\n").len(), 1);
        assert_eq!(command("https://x.com"), ["chromium", "app:https://x.com"]);
        let _ = fs::remove_dir_all(&home);
    }
}
