//! `xdg-open` for the desktop: what a file or an address is opened with. The user's own
//! choices in `~/.config/mimeapps.list` come first (a default for `.pdf`, for
//! `x-scheme-handler/antigravity`, ...); without one, the built-in viewers and the browser.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The MIME type a mimeapps.list entry is keyed by: `x-scheme-handler/NAME` for an address
/// with a scheme, the type of the file otherwise.
pub fn target_mime(target: &str) -> Option<String> {
    if let Some(scheme) = scheme_of(target) {
        return Some(format!("x-scheme-handler/{}", scheme));
    }
    let ext = Path::new(target).extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "doc" => "application/msword",
        "ppt" => "application/vnd.ms-powerpoint",
        "xls" => "application/vnd.ms-excel",
        "odt" => "application/vnd.oasis.opendocument.text",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "csv" => "text/csv",
        "md" | "markdown" => "text/markdown",
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/x-wav",
        "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        _ => return None,
    };
    Some(mime.to_string())
}

/// `https` of `https://x`, `mailto` of `mailto:a@b`; nothing for a path.
fn scheme_of(target: &str) -> Option<String> {
    let (scheme, rest) = target.split_once(':')?;
    let ok = scheme.len() > 1 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    (ok && (rest.starts_with("//") || scheme.eq_ignore_ascii_case("mailto"))).then(|| scheme.to_ascii_lowercase())
}

/// The first desktop file `mime` is given to in a mimeapps.list: its own default, then what
/// was added for it.
pub fn default_id(list: &str, mime: &str) -> Option<String> {
    for wanted in ["Default Applications", "Added Associations"] {
        let mut inside = false;
        for line in list.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                inside = name == wanted;
            } else if inside {
                if let Some(v) = line.strip_prefix(mime).and_then(|r| r.trim_start().strip_prefix('=')) {
                    if let Some(id) = v.split(';').map(str::trim).find(|i| i.ends_with(".desktop") && !i.contains('/')) {
                        return Some(id.to_string());
                    }
                }
            }
        }
    }
    None
}

/// The program of the catalog (Software) a desktop file name stands for.
fn catalog_id(desktop: &str) -> Option<&'static str> {
    let stem = desktop.trim_end_matches(".desktop").to_ascii_lowercase();
    Some(match stem.as_str() {
        "code" | "vscode" | "visual-studio-code" | "code-url-handler" => "vscode",
        "antigravity" | "antigravity-url-handler" => "antigravity",
        "obsidian" => "obsidian",
        "rusty-teams" | "rustyteams" | "rusty_teams" => "rustyteams",
        "zed" | "dev.zed.zed" | "dev.zed.zed-preview" => "zed",
        "onlyoffice-desktopeditors" | "onlyoffice" => "onlyoffice",
        "firefox" | "firefox-esr" | "org.mozilla.firefox" => "firefox",
        "vlc" | "org.videolan.vlc" => "vlc",
        "remmina" | "org.remmina.remmina" => "remmina",
        "tn5250j" => "tn5250j",
        _ => return None,
    })
}

/// The arguments for `desk open` that start the program of a desktop file: a program of the
/// catalog that is installed, or an entry the ArtCraft Launcher put in the user's menu.
pub fn app_args(home: &str, desktop: &str) -> Option<Vec<String>> {
    if let Some(id) = catalog_id(desktop) {
        return crate::apps::version(id).is_some().then(|| vec!["app".into(), id.into()]);
    }
    if desktop.contains('/') || desktop.starts_with('.') || crate::apps::version("artcraft").is_none() {
        return None;
    }
    let entry = crate::apps::entry_dirs(home).into_iter().map(|d| Path::new(&d).join(desktop)).find(|p| p.is_file())?;
    Some(vec!["app".into(), "artcraft".into(), "--entry".into(), entry.to_string_lossy().into_owned()])
}

/// What to open `target` with by the user's list: `desk open` arguments, the target last.
pub fn by_list(home: &str, list: &str, target: &str) -> Option<Vec<String>> {
    let mime = target_mime(target)?;
    let mut args = app_args(home, &default_id(list, &mime)?)?;
    args.push(target.to_string());
    Some(args)
}

pub fn config_path(home: &str) -> PathBuf {
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(d) if d.starts_with('/') => Path::new(&d).join("mimeapps.list"),
        _ => Path::new(home).join(".config/mimeapps.list"),
    }
}

/// The `desk open` arguments for a file by the user's own list, if it names a program that is
/// there: used when a file is opened in the file manager.
pub fn chosen(home: &str, file: &Path) -> Option<Vec<String>> {
    let list = read_list(home);
    if list.is_empty() {
        return None;
    }
    by_list(home, &list, &file.to_string_lossy())
}

/// Read with a limit: the list is the user's, and the reader may be root.
fn read_list(home: &str) -> String {
    use std::io::Read;
    let mut text = String::new();
    if let Ok(f) = fs::File::open(config_path(home)) {
        let _ = f.take(256 * 1024).read_to_string(&mut text);
    }
    text
}

/// The built-in program for a target, by its name.
pub fn classify(target: &str) -> &'static str {
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".svg") {
        return "browser";
    }
    if Path::new(target).is_dir() {
        return "files";
    }
    let ends = |all: &[&str]| all.iter().any(|ext| lower.ends_with(ext));
    if ends(&[".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ppm", ".pgm"]) {
        return "view";
    }
    if ends(&[".pdf"]) {
        return "pdf";
    }
    if ends(&[".mp3", ".wav", ".ogg", ".flac", ".sbc", ".mp4", ".mkv", ".webm", ".avi", ".mov"]) {
        return "play";
    }
    "edit"
}

/// `file:///a/b%20c` as a path; other addresses as they are.
fn plain(target: &str) -> String {
    match target.strip_prefix("file://") {
        Some(path) if path.starts_with('/') => moolux_desk::uri::decode(target).into_iter().next().map_or_else(|| path.to_string(), |p| p.to_string_lossy().into_owned()),
        _ => target.to_string(),
    }
}

/// `desk xdg-open FILE|URL`.
pub fn run(args: &[String]) -> Result<(), String> {
    let target = args.first().ok_or("usage: xdg-open URL_OR_FILE")?;
    if target.starts_with('-') {
        return Err(format!("xdg-open: {}: not a file or address (use ./{} for a file)", target, target));
    }
    let mut target = plain(target);
    if scheme_of(&target).is_none() {
        if let Ok(whole) = std::env::current_dir().map(|d| d.join(&target)) {
            if whole.exists() {
                target = whole.to_string_lossy().into_owned();
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    if let Some(open) = by_list(&home, &read_list(&home), &target) {
        return crate::ipc::open_remote(&open);
    }
    // An address of a scheme nothing handles is not text to edit.
    if let Some(scheme) = scheme_of(&target).filter(|s| !matches!(s.as_str(), "http" | "https")) {
        return Err(format!("xdg-open: no program is set for {}: addresses (see ~/.config/mimeapps.list)", scheme));
    }
    let built_in = classify(&target);
    Command::new("/bin/desk").arg(built_in).arg(&target).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ()).map_err(|e| format!("cannot launch desk {}: {}", built_in, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "[Added Associations]\nx-scheme-handler/zed=zed.desktop;\n\n[Default Applications]\n# comment\napplication/pdf=PdfCraft.desktop;org.gnome.Evince.desktop;\nx-scheme-handler/antigravity = antigravity-url-handler.desktop\ntext/markdown=obsidian.desktop;\n";

    #[test]
    fn addresses_and_files_get_their_mime_type() {
        assert_eq!(target_mime("antigravity://auth?code=1").as_deref(), Some("x-scheme-handler/antigravity"));
        assert_eq!(target_mime("claude-cli://x").as_deref(), Some("x-scheme-handler/claude-cli"));
        assert_eq!(target_mime("mailto:a@b.c").as_deref(), Some("x-scheme-handler/mailto"));
        assert_eq!(target_mime("vscode://file/a").as_deref(), Some("x-scheme-handler/vscode"));
        assert_eq!(target_mime("/home/u/Notes.MD").as_deref(), Some("text/markdown"));
        assert_eq!(target_mime("/a/b.xlsx").as_deref(), Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"));
        // A path with a colon is a path.
        assert_eq!(target_mime("/a/b:c/d.pdf").as_deref(), Some("application/pdf"));
        assert_eq!(target_mime("/a/noext"), None);
    }

    #[test]
    fn the_users_default_comes_first_then_added_associations() {
        assert_eq!(default_id(LIST, "application/pdf").as_deref(), Some("PdfCraft.desktop"));
        assert_eq!(default_id(LIST, "x-scheme-handler/antigravity").as_deref(), Some("antigravity-url-handler.desktop"));
        assert_eq!(default_id(LIST, "x-scheme-handler/zed").as_deref(), Some("zed.desktop"));
        assert_eq!(default_id(LIST, "image/png"), None);
        // Only the exact type, and only a desktop file name (never a path).
        assert_eq!(default_id("[Default Applications]\ntext/plain=../../x.desktop;\n", "text/plain"), None);
        assert_eq!(default_id("[Default Applications]\ntext/plain-x=a.desktop\n", "text/plain"), None);
    }

    #[test]
    fn desktop_files_name_the_catalog_programs() {
        assert_eq!(catalog_id("code.desktop"), Some("vscode"));
        assert_eq!(catalog_id("antigravity-url-handler.desktop"), Some("antigravity"));
        assert_eq!(catalog_id("Obsidian.desktop"), Some("obsidian"));
        assert_eq!(catalog_id("dev.zed.Zed.desktop"), Some("zed"));
        assert_eq!(catalog_id("PdfCraft.desktop"), None);
        for id in ["vscode", "antigravity", "obsidian", "zed", "rustyteams", "onlyoffice", "firefox", "vlc", "remmina", "tn5250j"] {
            assert!(crate::apps::find(id).is_some(), "{}", id);
        }
    }

    #[test]
    fn nothing_is_opened_with_a_program_that_is_not_installed() {
        // The test machine has no programs of the catalog.
        assert_eq!(by_list("/nonexistent", LIST, "text/x.md"), None);
        assert_eq!(by_list("/nonexistent", LIST, "/a/b.md"), None);
        assert_eq!(by_list("/nonexistent", LIST, "antigravity://x"), None);
    }

    #[test]
    fn built_in_programs_by_name() {
        assert_eq!(classify("https://example.com"), "browser");
        assert_eq!(classify("/tmp/photo.gif"), "view");
        assert_eq!(classify("/tmp/photo.webp"), "view");
        assert_eq!(classify("/tmp/paper.PDF"), "pdf");
        assert_eq!(classify("/tmp/song.mp3"), "play");
        assert_eq!(classify("/etc/hosts"), "edit");
    }

    #[test]
    fn file_addresses_become_paths() {
        assert_eq!(plain("file:///home/u/a%20b.pdf"), "/home/u/a b.pdf");
        assert_eq!(plain("/x/y"), "/x/y");
        assert_eq!(plain("https://x"), "https://x");
    }
}
