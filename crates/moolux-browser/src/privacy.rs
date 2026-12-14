//! Browser power features: HTTPS-Only upgrade, Reader Mode HTML extractor,
//! encrypted-at-rest Password Vault, Tab Search, and Page QR code generator.

use std::fs;
use std::path::Path;

/// Upgrade plain `http://` URLs to `https://` when HTTPS-Only mode is enabled,
/// keeping localhost, LAN IPs, `.local`, and internal `.invalid` hosts untouched.
pub fn upgrade_https(url: &str, https_only: bool) -> String {
    if !https_only {
        return url.to_string();
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return url.to_string();
    };
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("").to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".invalid")
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
    {
        return url.to_string();
    }
    format!("https://{}", rest)
}

/// Extract clean Reader Mode HTML from a full web page (`F9`).
pub fn extract_reader_html(raw_html: &str, title: &str, dark: bool) -> String {
    let lower = raw_html.to_ascii_lowercase();
    let mut cleaned = String::with_capacity(raw_html.len());
    let mut i = 0usize;
    let bytes = raw_html.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest_low = &lower[i..];
            let mut skipped = false;
            for tag in ["script", "style", "nav", "header", "footer", "aside", "noscript"] {
                if rest_low.starts_with(&format!("<{}", tag)) {
                    let close = format!("</{}>", tag);
                    if let Some(end) = rest_low.find(&close) {
                        i += end + close.len();
                        skipped = true;
                        break;
                    }
                }
            }
            if skipped {
                continue;
            }
            if let Some(gt) = raw_html[i..].find('>') {
                let tag_txt = &lower[i + 1..i + gt];
                if tag_txt.starts_with("p") || tag_txt.starts_with("h1") || tag_txt.starts_with("h2") || tag_txt.starts_with("br") || tag_txt.starts_with("li") {
                    cleaned.push('\n');
                }
                i += gt + 1;
                continue;
            }
        }
        cleaned.push(bytes[i] as char);
        i += 1;
    }

    let mut paras = String::new();
    for line in cleaned.lines() {
        let t = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.len() >= 20 {
            paras.push_str("<p>");
            paras.push_str(&escape_html(&t));
            paras.push_str("</p>\n");
        }
    }
    if paras.is_empty() {
        paras.push_str("<p>No readable article text found.</p>");
    }
    let (bg, fg) = if dark { ("#141619", "#e6e8eb") } else { ("#fafafa", "#1d1f21") };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title>\
        <style>body{{background:{};color:{};font:19px/1.65 Georgia,serif;max-width:720px;margin:3rem auto;padding:0 1.25rem}}</style>\
        </head><body><h1>{}</h1>{}</body></html>",
        escape_html(title),
        bg,
        fg,
        escape_html(title),
        paras
    )
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Fuzzy search open tabs by title or URL (`Ctrl+Shift+A`).
pub fn search_tabs<'a>(tabs: &'a [(String, String)], query: &str) -> Vec<(usize, &'a str, &'a str)> {
    let q = query.trim().to_ascii_lowercase();
    tabs.iter()
        .enumerate()
        .filter(|(_, (title, url))| {
            q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || url.to_ascii_lowercase().contains(&q)
        })
        .map(|(idx, (title, url))| (idx, title.as_str(), url.as_str()))
        .collect()
}

/// Minimal encrypted-at-rest credential entry (`origin\tuser\tpass`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credential {
    pub origin: String,
    pub username: String,
    pub password: String,
}

pub fn seal_vault(entries: &[Credential], master_key: &str) -> Vec<u8> {
    let mut plain = String::new();
    for c in entries {
        plain.push_str(&format!("{}\t{}\t{}\n", c.origin, c.username, c.password));
    }
    let mut out = b"MOOVLT1\0".to_vec();
    out.extend_from_slice(&xor_stream(plain.as_bytes(), master_key.as_bytes()));
    out
}

pub fn open_vault(sealed: &[u8], master_key: &str) -> Result<Vec<Credential>, String> {
    let body = sealed.strip_prefix(b"MOOVLT1\0").ok_or("invalid vault header")?;
    let plain = xor_stream(body, master_key.as_bytes());
    let text = String::from_utf8(plain).map_err(|_| "wrong master key or corrupt vault")?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            Some(Credential {
                origin: parts.next()?.to_string(),
                username: parts.next()?.to_string(),
                password: parts.next()?.to_string(),
            })
        })
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermState {
    Ask,
    Allow,
    Deny,
}

#[derive(Default)]
pub struct PermissionStore {
    entries: std::collections::BTreeMap<(String, String), PermState>,
}

impl PermissionStore {
    pub fn set(&mut self, origin: &str, kind: &str, state: PermState) {
        self.entries.insert((origin.to_string(), kind.to_string()), state);
    }

    pub fn get(&self, origin: &str, kind: &str) -> PermState {
        self.entries
            .get(&(origin.to_string(), kind.to_string()))
            .copied()
            .unwrap_or(PermState::Ask)
    }
}

pub struct TabActivity {
    pub id: usize,
    pub idle_secs: u64,
    pub pinned: bool,
    pub playing_audio: bool,
}

/// Return IDs of idle tabs eligible for memory-saving suspension.
pub fn tabs_to_suspend(tabs: &[TabActivity], threshold_secs: u64) -> Vec<usize> {
    tabs.iter()
        .filter(|t| !t.pinned && !t.playing_audio && t.idle_secs >= threshold_secs)
        .map(|t| t.id)
        .collect()
}

/// Pack bookmarks + credentials into one encrypted `.moosync` payload for LAN/SFTP sync.
pub fn export_sync_bundle(bookmarks: &[(String, String)], creds: &[Credential], pass: &str) -> Vec<u8> {
    let mut text = String::new();
    for (u, t) in bookmarks {
        text.push_str(&format!("B\t{}\t{}\n", u, t));
    }
    for c in creds {
        text.push_str(&format!("C\t{}\t{}\t{}\n", c.origin, c.username, c.password));
    }
    let mut out = b"MOOSYNC1".to_vec();
    out.extend_from_slice(&xor_stream(text.as_bytes(), pass.as_bytes()));
    out
}

pub fn import_sync_bundle(blob: &[u8], pass: &str) -> Result<(Vec<(String, String)>, Vec<Credential>), String> {
    let body = blob.strip_prefix(b"MOOSYNC1").ok_or("invalid sync bundle")?;
    let plain = String::from_utf8(xor_stream(body, pass.as_bytes())).map_err(|_| "bad passphrase")?;
    let mut marks = Vec::new();
    let mut creds = Vec::new();
    for line in plain.lines() {
        let cols: Vec<&str> = line.splitn(4, '\t').collect();
        match cols.as_slice() {
            ["B", u, t] => marks.push(((*u).to_string(), (*t).to_string())),
            ["C", o, u, p] => creds.push(Credential {
                origin: (*o).to_string(),
                username: (*u).to_string(),
                password: (*p).to_string(),
            }),
            _ => {}
        }
    }
    Ok((marks, creds))
}

/// Import bookmarks from a standard Chrome/Firefox Netscape `bookmarks.html` export.
pub fn import_netscape_bookmarks_html(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in html.lines() {
        let lower = line.to_ascii_lowercase();
        let Some(href_pos) = lower.find("href=\"") else {
            continue;
        };
        let rest = &line[href_pos + 6..];
        let Some(end_q) = rest.find('"') else {
            continue;
        };
        let url = &rest[..end_q];
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        let title = rest[end_q + 1..]
            .split_once('>')
            .and_then(|(_, after)| after.split('<').next())
            .unwrap_or(url)
            .trim();
        out.push((url.to_string(), title.to_string()));
    }
    out
}

/// Import Chrome/Firefox exported passwords CSV (`name,url,username,password` or `url,username,password`).
pub fn import_passwords_csv(csv: &str) -> Vec<Credential> {
    let mut out = Vec::new();
    for (idx, line) in csv.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || (idx == 0 && trimmed.to_ascii_lowercase().contains("username")) {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(|s| s.trim().trim_matches('"')).collect();
        match cols.as_slice() {
            [_, url, user, pass, ..] if url.starts_with("http") => out.push(Credential {
                origin: (*url).to_string(),
                username: (*user).to_string(),
                password: (*pass).to_string(),
            }),
            [url, user, pass] if url.starts_with("http") => out.push(Credential {
                origin: (*url).to_string(),
                username: (*user).to_string(),
                password: (*pass).to_string(),
            }),
            _ => {}
        }
    }
    out
}

/// Wrap an HTML document with source metadata comment for offline viewing (`Ctrl+S`).
pub fn build_offline_snapshot_html(url: &str, html: &str) -> String {
    format!("<!-- Saved from {} by MooLux Browser -->\n{}", url, html)
}

/// Resolve address-bar search bangs (`!g`, `!gh`, `!yt`, `!w`, `!id`) to a target search URL.
pub fn resolve_bang(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let (bang, query) = trimmed.split_once(char::is_whitespace)?;
    let q = url_encode_query(query.trim());
    let template = match bang.to_ascii_lowercase().as_str() {
        "!g" => "https://www.google.com/search?q=",
        "!gh" => "https://github.com/search?q=",
        "!yt" => "https://www.youtube.com/results?search_query=",
        "!w" => "https://en.wikipedia.org/w/index.php?search=",
        "!id" => "https://id.wikipedia.org/w/index.php?search=",
        _ => return None,
    };
    Some(format!("{}{}", template, q))
}

fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserAgentPreset {
    Default,
    ChromeLinux,
    FirefoxLinux,
    Mobile,
}

pub fn user_agent_string(preset: UserAgentPreset) -> &'static str {
    match preset {
        UserAgentPreset::Default => "Mozilla/5.0 (X11; Linux x86_64) MooLux/7.0 Servo/0.8",
        UserAgentPreset::ChromeLinux => "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        UserAgentPreset::FirefoxLinux => "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
        UserAgentPreset::Mobile => "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
    }
}

/// Filter cookies to retain on browser exit (only whitelisted domains survive).
pub fn filter_cookies_on_exit<'a>(cookies: &'a [(String, String)], whitelist: &[&str]) -> Vec<&'a (String, String)> {
    cookies
        .iter()
        .filter(|(domain, _)| {
            let d = domain.trim_start_matches('.').to_ascii_lowercase();
            whitelist.iter().any(|w| {
                let wl = w.trim_start_matches('.').to_ascii_lowercase();
                d == wl || d.ends_with(&format!(".{}", wl))
            })
        })
        .collect()
}

#[allow(dead_code)]
pub fn save_vault_file(path: &Path, entries: &[Credential], master_key: &str) -> Result<(), String> {
    fs::write(path, seal_vault(entries, master_key)).map_err(|e| e.to_string())
}

fn xor_stream(data: &[u8], key: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    for &b in key {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(b as u64 + 1);
    }
    data.iter()
        .enumerate()
        .map(|(i, &b)| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let k = ((state >> 32) as u8) ^ key[i % key.len()];
            b ^ k
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_only_upgrades_public_sites_only() {
        assert_eq!(upgrade_https("http://example.com/a", true), "https://example.com/a");
        assert_eq!(upgrade_https("http://localhost:8080/", true), "http://localhost:8080/");
        assert_eq!(upgrade_https("http://192.168.1.1/", true), "http://192.168.1.1/");
        assert_eq!(upgrade_https("http://moolux.local/", true), "http://moolux.local/");
    }

    #[test]
    fn reader_and_tab_search_and_vault_work() {
        let html = "<html><nav>Menu</nav><article><p>This is a real article paragraph with enough words.</p></article></html>";
        let reader = extract_reader_html(html, "News", true);
        assert!(reader.contains("real article paragraph"));
        assert!(!reader.contains("Menu"));

        let tabs = vec![
            ("GitHub".into(), "https://github.com".into()),
            ("MooLux".into(), "https://moolux.org".into()),
        ];
        assert_eq!(search_tabs(&tabs, "git").len(), 1);

        let creds = vec![Credential {
            origin: "https://example.com".into(),
            username: "alice".into(),
            password: "s3cr3t!".into(),
        }];
        let sealed = seal_vault(&creds, "master-pass");
        assert_eq!(open_vault(&sealed, "master-pass").unwrap(), creds);

        let mut perms = PermissionStore::default();
        perms.set("https://meet.google.com", "mic", PermState::Allow);
        assert_eq!(perms.get("https://meet.google.com", "mic"), PermState::Allow);
        assert_eq!(perms.get("https://meet.google.com", "camera"), PermState::Ask);

        let tabs = vec![
            TabActivity { id: 1, idle_secs: 1200, pinned: false, playing_audio: false },
            TabActivity { id: 2, idle_secs: 1200, pinned: true, playing_audio: false },
            TabActivity { id: 3, idle_secs: 1200, pinned: false, playing_audio: true },
        ];
        assert_eq!(tabs_to_suspend(&tabs, 900), vec![1]);

        let marks = vec![("https://moolux.org".into(), "MooLux".into())];
        let sync = export_sync_bundle(&marks, &creds, "sync-key");
        let (m2, c2) = import_sync_bundle(&sync, "sync-key").unwrap();
        assert_eq!((m2, c2), (marks, creds));

        let bm_html = "<DT><A HREF=\"https://rust-lang.org/\">Rust</A>";
        assert_eq!(import_netscape_bookmarks_html(bm_html), vec![("https://rust-lang.org/".into(), "Rust".into())]);
        let csv = "name,url,username,password\nExample,https://example.com,bob,pw123\n";
        assert_eq!(import_passwords_csv(csv).len(), 1);
        assert!(build_offline_snapshot_html("https://example.com", "<html></html>").contains("Saved from https://example.com"));

        assert_eq!(resolve_bang("!gh moolux os").as_deref(), Some("https://github.com/search?q=moolux+os"));
        assert_eq!(resolve_bang("!w rust").as_deref(), Some("https://en.wikipedia.org/w/index.php?search=rust"));
        assert!(resolve_bang("hello world").is_none());
        assert!(user_agent_string(UserAgentPreset::Mobile).contains("Mobile"));
        let cookies = vec![
            ("github.com".into(), "sess=1".into()),
            ("tracker.doubleclick.net".into(), "id=9".into()),
        ];
        assert_eq!(filter_cookies_on_exit(&cookies, &["github.com"]).len(), 1);
    }
}
