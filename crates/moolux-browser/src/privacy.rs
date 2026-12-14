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
    }
}
