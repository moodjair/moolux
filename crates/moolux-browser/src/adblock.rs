//! Pure-Rust ad & tracker domain blocker and external browser handoff (`moolux-browser`).

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

static BLOCKED_COUNT: AtomicU64 = AtomicU64::new(0);

const BUILTIN_BLOCKED: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "adservice.google.com",
    "google-analytics.com",
    "googletagmanager.com",
    "googletagservices.com",
    "pagead2.googlesyndication.com",
    "ads.yahoo.com",
    "amazon-adsystem.com",
    "taboola.com",
    "outbrain.com",
    "criteo.com",
    "criteo.net",
    "scorecardresearch.com",
    "quantserve.com",
    "hotjar.com",
    "mixpanel.com",
    "segment.io",
    "segment.com",
    "amplitude.com",
    "adnxs.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "casalemedia.com",
    "moatads.com",
    "demdex.net",
    "omtrdc.net",
    "clarity.ms",
    "bat.bing.com",
    "connect.facebook.net",
    "pixel.facebook.com",
    "ads-twitter.com",
    "analytics.tiktok.com",
];

fn blocklist() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let mut set: HashSet<String> = BUILTIN_BLOCKED.iter().map(|s| (*s).to_string()).collect();
        if let Ok(extra) = fs::read_to_string("/profile/adblock.txt") {
            for line in extra.lines() {
                let d = line.split('#').next().unwrap_or("").trim().to_ascii_lowercase();
                if !d.is_empty() {
                    set.insert(d);
                }
            }
        }
        set
    })
}

/// True when `host` (or any parent domain suffix) is an ad/tracker domain.
pub fn is_blocked_host(host: Option<&str>) -> bool {
    let Some(host) = host else { return false };
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h == "localhost" || h == "moolux.invalid" {
        return false;
    }
    let list = blocklist();
    let mut cur = h.as_str();
    loop {
        if list.contains(cur) {
            BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
            note_blocked(&h);
            return true;
        }
        let Some((_, rest)) = cur.split_once('.') else {
            return false;
        };
        cur = rest;
    }
}

/// The hosts stopped lately, with how many requests each: kept in memory only (never written),
/// newest first, for the list on the settings page.
static RECENT: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());

fn note_blocked(host: &str) {
    if let Ok(mut list) = RECENT.lock() {
        match list.iter().position(|(h, _)| h == host) {
            Some(i) => {
                let mut entry = list.remove(i);
                entry.1 += 1;
                list.insert(0, entry);
            }
            None => list.insert(0, (host.to_string(), 1)),
        }
        list.truncate(40);
    }
}

pub fn recent_blocked() -> Vec<(String, u32)> {
    RECENT.lock().map(|l| l.clone()).unwrap_or_default()
}

pub fn blocked_total() -> u64 {
    BLOCKED_COUNT.load(Ordering::Relaxed)
}

/// Hand off the current URL to an installed full-featured browser (`chrome` or `chromium`).
#[allow(dead_code)]
pub fn open_in_external_browser(url: &str) -> Result<&'static str, String> {
    let kind = if Path::new("/data/google-chrome").exists() || Path::new("/usr/bin/google-chrome").exists() {
        "chrome"
    } else {
        "chromium"
    };
    Command::new("/bin/desk")
        .args([kind, url])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot launch {}: {}", kind, e))?;
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_subdomains_and_allows_normal_sites() {
        assert!(is_blocked_host(Some("pagead2.googlesyndication.com")));
        assert!(is_blocked_host(Some("stats.g.doubleclick.net")));
        assert!(is_blocked_host(Some("www.google-analytics.com")));
        assert!(!is_blocked_host(Some("rust-lang.org")));
        assert!(!is_blocked_host(Some("localhost")));
        assert!(!is_blocked_host(Some("moolux.invalid")));
        assert!(blocked_total() >= 3);
        assert!(recent_blocked().iter().any(|(h, n)| h == "stats.g.doubleclick.net" && *n >= 1));
    }
}
