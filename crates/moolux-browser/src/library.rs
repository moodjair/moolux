//! Bookmarks and history (kept in the profile), and handing downloads to the desktop.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use url::Url;

const HISTORY: usize = 500;
const MAX_SESSION: usize = 20;
const FILES: [&str; 22] = ["zip", "gz", "tgz", "xz", "bz2", "zst", "7z", "rar", "tar", "iso", "img", "bin", "exe", "msi", "deb", "rpm", "apk", "pdf", "doc", "docx", "xlsx", "mp4"];

/// Private window: no history, no list of open tabs, no cookies kept (`moo-browser --private`).
static PRIVATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_private(on: bool) {
    PRIVATE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_private() -> bool {
    PRIVATE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The open tabs as the lines of the session file: web addresses only, at most `MAX_SESSION`.
pub fn session_text(urls: &[String]) -> String {
    urls.iter().filter(|u| web(u)).take(MAX_SESSION).map(|u| format!("{}\n", clean(u))).collect()
}

/// The addresses of a session file, for the tabs to open again.
pub fn session_urls(text: &str) -> Vec<String> {
    text.lines().filter(|l| web(l)).take(MAX_SESSION).map(str::to_string).collect()
}

/// Remember which tabs are open; only written when the list changed, never in a private window.
pub fn save_session(urls: &[String]) {
    if is_private() {
        return;
    }
    let text = session_text(urls);
    let changed = LAST_SESSION.with(|l| l.replace(text.clone()) != text);
    if changed && !text.is_empty() {
        if let Some(p) = path("session") {
            let _ = fs::write(p, text);
        }
    }
}

/// The tabs that were open when the browser was last closed.
pub fn last_session() -> Vec<String> {
    path("session").and_then(|p| fs::read_to_string(p).ok()).map(|t| session_urls(&t)).unwrap_or_default()
}

thread_local! {
    static LAST_SESSION: RefCell<String> = const { RefCell::new(String::new()) };
    static MARKS: RefCell<Option<Vec<(String, String)>>> = const { RefCell::new(None) };
}

fn path(name: &str) -> Option<PathBuf> {
    PathBuf::from("/profile").is_dir().then(|| PathBuf::from("/profile").join(name))
}

/// One `address<TAB>title` per line.
fn read(name: &str) -> Vec<(String, String)> {
    let text = path(name).and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn write(name: &str, list: &[(String, String)]) {
    if let Some(p) = path(name) {
        let _ = fs::write(p, list.iter().map(|(a, b)| format!("{}\t{}\n", a, b)).collect::<String>());
    }
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

fn web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

pub fn visited(url: &str, title: &str) {
    if !web(url) || is_private() {
        return;
    }
    let mut list = read("history");
    list.retain(|e| e.0 != url);
    list.push((clean(url), clean(title)));
    let drop = list.len().saturating_sub(HISTORY);
    write("history", &list[drop..]);
    // How often each site was opened, for the new tab page.
    let mut visits = read("visits");
    let count = visits.iter().position(|e| e.0 == url).map_or(0, |i| visits.remove(i).1.split('\t').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0));
    visits.push((clean(url), format!("{}\t{}", count + 1, clean(title))));
    let drop = visits.len().saturating_sub(HISTORY);
    write("visits", &visits[drop..]);
}

/// The most visited addresses with their titles, most first.
pub fn top_sites(most: usize) -> Vec<(String, String)> {
    let mut list: Vec<(u32, String, String)> = read("visits")
        .into_iter()
        .map(|(url, rest)| {
            let (n, title) = rest.split_once('\t').unwrap_or((&rest, ""));
            (n.parse().unwrap_or(0), url, title.to_string())
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().take(most).map(|(_, u, t)| (u, t)).collect()
}

pub fn history() -> Vec<(String, String)> {
    read("history")
}

pub fn bookmarks() -> Vec<(String, String)> {
    with_marks(|m| m.clone())
}

pub fn remove_bookmark(url: &str) {
    with_marks(|m| {
        m.retain(|e| e.0 != url);
        write("bookmarks", m);
    });
}

pub fn clear_history() {
    write("history", &[]);
    write("visits", &[]);
}

/// A setting kept in the profile, or `default`.
pub fn setting(key: &str, default: &str) -> String {
    read("settings").into_iter().find(|e| e.0 == key).map_or(default.to_string(), |e| e.1)
}

pub fn set_setting(key: &str, value: &str) {
    let mut list = read("settings");
    list.retain(|e| e.0 != key);
    list.push((key.to_string(), clean(value)));
    write("settings", &list);
}

/// A file name for a saved page: the title (or the host) with only plain characters.
pub fn snapshot_name(title: &str, url: &str) -> String {
    let base = if title.trim().is_empty() { Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| "page".into()) } else { title.trim().to_string() };
    let clean: String = base.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).take(60).collect();
    let clean = clean.trim_matches(|c| c == '.' || c == '_').to_string();
    format!("{}.html", if clean.is_empty() { "page".into() } else { clean })
}

/// Write the page as it is now (after its scripts) into Downloads, under a name that is free.
pub fn save_snapshot(title: &str, url: &str, html: &str) -> Result<String, String> {
    let name = snapshot_name(title, url);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, "html"));
    let text = crate::privacy::build_offline_snapshot_html(url, html);
    for n in 0..100 {
        let candidate = if n == 0 { name.clone() } else { format!("{} ({}).{}", stem, n + 1, ext) };
        let path = std::path::Path::new("/downloads").join(&candidate);
        // create_new: never over an existing file.
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string())?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many saved pages with this name".into())
}

/// The files in the downloads folder, newest first: name and size.
pub fn downloaded() -> Vec<(String, u64)> {
    let mut list: Vec<(std::time::SystemTime, String, u64)> = fs::read_dir("/downloads")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(std::time::UNIX_EPOCH), e.file_name().to_string_lossy().into_owned(), m.len()))
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().map(|(_, n, s)| (n, s)).collect()
}

/// What the download helper reported since the last look: (finished, file name) for each.
pub fn download_news() -> Vec<(bool, String)> {
    let Some(fd) = std::env::var("DESK_DOWNLOAD_FD").ok().and_then(|v| v.parse::<i32>().ok()) else { return Vec::new() };
    let mut out = Vec::new();
    let mut buffer = [0u8; 600];
    loop {
        // SAFETY: receiving into the buffer, without waiting.
        let n = unsafe { libc::recv(fd, buffer.as_mut_ptr().cast(), buffer.len(), libc::MSG_DONTWAIT) };
        if n <= 0 {
            return out;
        }
        let text = String::from_utf8_lossy(&buffer[..n as usize]).into_owned();
        match text.split_once('\t') {
            Some(("done", name)) => out.push((true, name.to_string())),
            Some(("failed", name)) => out.push((false, name.to_string())),
            _ => {}
        }
    }
}

fn with_marks<T>(f: impl FnOnce(&mut Vec<(String, String)>) -> T) -> T {
    MARKS.with(|m| f(m.borrow_mut().get_or_insert_with(|| read("bookmarks"))))
}

pub fn is_bookmarked(url: &str) -> bool {
    with_marks(|m| m.iter().any(|e| e.0 == url))
}

pub fn toggle_bookmark(url: &str, title: &str) {
    if !web(url) {
        return;
    }
    with_marks(|m| {
        match m.iter().position(|e| e.0 == url) {
            Some(i) => drop(m.remove(i)),
            None => m.push((clean(url), clean(title))),
        }
        write("bookmarks", m);
    });
}

/// Add bookmarks that came from elsewhere (a sync bundle); how many were new.
pub fn merge_bookmarks(found: Vec<(String, String)>) -> usize {
    with_marks(|m| {
        let added = merge(m, found);
        write("bookmarks", m);
        added
    })
}

/// What the user decided for a site and a feature (`camera`, `location`, ...): `Some(true)`
/// allowed, `Some(false)` blocked, `None` not decided (which is blocked too).
pub fn permission(origin: &str, feature: &str) -> Option<bool> {
    let key = format!("{} {}", origin, feature);
    read("permissions").into_iter().find(|e| e.0 == key).map(|e| e.1 == "allow")
}

pub fn set_permission(origin: &str, feature: &str, state: Option<bool>) {
    let key = format!("{} {}", origin, feature);
    let mut list = read("permissions");
    list.retain(|e| e.0 != key);
    if let Some(allow) = state {
        list.push((key, if allow { "allow" } else { "block" }.to_string()));
    }
    write("permissions", &list);
}

/// How the site is told the browser is called (`default`, `chrome`, `firefox`, `mobile`).
pub fn site_agent(origin: &str) -> String {
    read("agents").into_iter().find(|e| e.0 == origin).map(|e| e.1).unwrap_or_else(|| "default".into())
}

pub fn set_site_agent(origin: &str, name: &str) {
    let mut list = read("agents");
    list.retain(|e| e.0 != origin);
    if name != "default" {
        list.push((origin.to_string(), name.to_string()));
    }
    write("agents", &list);
}

/// Sites whose cookies and storage are kept when the browser closes (if `cookies=session`).
pub fn kept_sites() -> Vec<String> {
    read("keepsites").into_iter().map(|e| e.0).collect()
}

pub fn keep_site(site: &str, keep: bool) {
    let site = site.trim().trim_start_matches('.').to_ascii_lowercase();
    if site.is_empty() || !site.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return;
    }
    let mut list = read("keepsites");
    list.retain(|e| e.0 != site);
    if keep {
        list.push((site, String::new()));
    }
    write("keepsites", &list);
}

/// Whether a site named by the engine (`example.com`) is on the keep list (or under one).
pub fn is_kept(site: &str, kept: &[String]) -> bool {
    let site = site.trim_start_matches('.').to_ascii_lowercase();
    kept.iter().any(|k| site == *k || site.ends_with(&format!(".{}", k)))
}

/// The features that have a decision for the site.
pub fn decided(origin: &str) -> Vec<String> {
    let prefix = format!("{} ", origin);
    read("permissions").into_iter().filter_map(|e| e.0.strip_prefix(&prefix).map(String::from)).collect()
}

/// The entities a bookmarks export writes in addresses and titles.
fn unentity(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// Add what is new from `found` to `marks`, and say how many that was.
fn merge(marks: &mut Vec<(String, String)>, found: Vec<(String, String)>) -> usize {
    let before = marks.len();
    let mut have: std::collections::HashSet<String> = marks.iter().map(|m| m.0.clone()).collect();
    for (url, title) in found {
        let url = clean(&unentity(&url));
        if web(&url) && marks.len() < 2000 && have.insert(url.clone()) {
            marks.push((url, clean(&unentity(&title))));
        }
    }
    marks.len() - before
}

/// Take in the bookmarks files (`bookmarks*.html`, as Chrome and Firefox export them)
/// lying in Downloads; the answer is for the bookmarks page.
pub fn import_bookmarks() -> String {
    let (mut files, mut added, mut unreadable) = (0, 0, 0);
    for (name, size) in downloaded() {
        let lower = name.to_ascii_lowercase();
        if !(lower.contains("bookmark") && (lower.ends_with(".html") || lower.ends_with(".htm"))) || size > 8 << 20 {
            continue;
        }
        match fs::read_to_string(format!("/downloads/{}", name)) {
            Ok(html) => {
                files += 1;
                added += with_marks(|m| {
                    let added = merge(m, crate::privacy::import_netscape_bookmarks_html(&html));
                    write("bookmarks", m);
                    added
                });
            }
            Err(_) => unreadable += 1,
        }
    }
    match (files, unreadable) {
        (0, 0) => "No bookmarks*.html file in Downloads. Export one from the other browser and put it there.".into(),
        (0, _) => "The bookmarks file in Downloads cannot be read: allow others to read it (chmod 644).".into(),
        _ => format!("{} new bookmarks added.", added),
    }
}

pub fn is_download(url: &Url) -> bool {
    let name = url.path().rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    web(url.as_str()) && name.rsplit_once('.').is_some_and(|(_, e)| FILES.contains(&e))
}

/// Send the address to the helper the desktop started for us.
pub fn download(url: &str) -> bool {
    let Some(fd) = std::env::var("DESK_DOWNLOAD_FD").ok().and_then(|v| v.parse::<i32>().ok()) else { return false };
    // SAFETY: sending bytes on the inherited socket.
    web(url) && url.len() < 4096 && unsafe { libc::send(fd, url.as_ptr().cast(), url.len(), libc::MSG_NOSIGNAL) } == url.len() as isize
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn session_keeps_web_addresses_only_and_caps_them() {
        let urls: Vec<String> = ["https://a.example/", "about:newtab", "file:///etc/passwd", "http://b.example/x"].iter().map(|s| s.to_string()).collect();
        assert_eq!(session_text(&urls), "https://a.example/\nhttp://b.example/x\n");
        let many: Vec<String> = (0..40).map(|i| format!("https://s{}.example/", i)).collect();
        assert_eq!(session_urls(&session_text(&many)).len(), MAX_SESSION);
    }

    #[test]
    fn session_round_trips_and_ignores_junk() {
        assert_eq!(session_urls("https://a/\n\njavascript:alert(1)\nhttp://b/\n"), vec!["https://a/".to_string(), "http://b/".to_string()]);
        assert!(session_urls("").is_empty());
    }

    #[test]
    fn imported_bookmarks_are_unescaped_and_not_doubled() {
        let mut marks = vec![("https://a.example/".to_string(), "A".to_string())];
        let found = vec![
            ("https://a.example/".into(), "again".into()),
            ("https://b.example/?x=1&amp;y=2".into(), "B &amp; co".into()),
            ("https://b.example/?x=1&amp;y=2".into(), "twice".into()),
            ("javascript:alert(1)".into(), "no".into()),
        ];
        assert_eq!(merge(&mut marks, found), 1);
        assert_eq!(marks[1], ("https://b.example/?x=1&y=2".to_string(), "B & co".to_string()));
    }

    #[test]
    fn saved_pages_get_plain_names() {
        assert_eq!(snapshot_name("Rust: a language / 2024", "https://x.org/"), "Rust__a_language___2024.html");
        assert_eq!(snapshot_name("  ", "https://example.com/a"), "example.com.html");
        assert_eq!(snapshot_name("../../etc", "https://x"), "etc.html");
        assert_eq!(snapshot_name("", "data:,"), "page.html");
    }

    #[test]
    fn private_window_writes_nothing() {
        set_private(true);
        assert!(is_private());
        save_session(&["https://a.example/".to_string()]);
        visited("https://a.example/", "A");
        set_private(false);
        assert!(!is_private());
    }
}

/// Ask the desktop, through the one door the launcher gave this browser (`desk`'s bridge), to
/// show a web page in another browser. Only http(s) pages; the desktop decides the rest.
pub fn open_elsewhere(browser: &str, url: &str) -> Result<(), String> {
    use std::io::{Read, Write};
    let sock = std::env::var("MOOLUX_OPEN_SOCKET").map_err(|_| "this browser was not started by the desktop".to_string())?;
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("only web pages can be opened in another browser".into());
    }
    let mut stream = std::os::unix::net::UnixStream::connect(&sock).map_err(|e| format!("the desktop does not answer: {}", e))?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).map_err(|e| e.to_string())?;
    stream.write_all(format!("browser {} {}\n", browser, url).as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" => Ok(()),
        other => Err(other.trim_start_matches("error: ").to_string()),
    }
}
