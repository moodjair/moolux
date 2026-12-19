//! Names, sorting, saved views and operations on files.

use super::*;

pub(super) fn sort_name(s: Sort) -> &'static str {
    match s {
        Sort::Name => "Name",
        Sort::Size => "Size",
        Sort::Type => "Type",
        Sort::Modified => "Date Modified",
    }
}

/// Text being typed somewhere in the window.
pub(super) enum Typing {
    None,
    Rename(usize, String),
    /// A pattern for the names of everything chosen.
    Batch(String),
    Location(String),
    Search,
}

/// One tab: a folder and the way there.
#[derive(Clone)]
pub(super) struct Tab {
    pub(super) dir: PathBuf,
    pub(super) past: Vec<PathBuf>,
    pub(super) future: Vec<PathBuf>,
    pub(super) cursor: usize,
    pub(super) top: usize,
    pub(super) search: String,
}

impl Tab {
    pub(super) fn at(dir: PathBuf) -> Tab {
        Tab { dir, past: Vec::new(), future: Vec::new(), cursor: 0, top: 0, search: String::new() }
    }
}

/// A line of the side panel.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Side {
    Heading(&'static str),
    Place(String, PathBuf, Kind),
    Bookmark(PathBuf),
    Stick(String),
}

pub(super) struct Popup {
    pub(super) x: i32,
    pub(super) y: i32,
    /// `None` is a separator.
    pub(super) items: Vec<Option<Do>>,
}

pub struct Files {
    pub(super) home: PathBuf,
    /// The scrollbar as last drawn, and where its thumb is held.
    pub(super) bar: ui::Scrollbar,
    pub(super) grab: Option<i32>,
    /// Copying, moving or packing going on behind the window.
    pub(super) job: Option<job::Job>,
    pub(super) close_warned: bool,
    pub(super) tabs: Vec<Tab>,
    pub(super) active: usize,
    /// Everything in the folder, and what is shown of it (hidden files and the search
    /// left out, sorted).
    pub(super) all: Vec<Entry>,
    pub(super) entries: Vec<Entry>,
    pub(super) chosen: BTreeSet<usize>,
    pub(super) view: View,
    /// 1 to 4.
    pub(super) zoom: i32,
    pub(super) sort: Sort,
    pub(super) reverse: bool,
    pub(super) hidden: bool,
    pub(super) size: (i32, i32),
    pub(super) mods: u32,
    pub(super) typing: Typing,
    /// Names done, to take back with Ctrl+Z.
    pub(super) history: undo::History,
    /// A paste that waits for what to do with the names already taken: what, where, cut, and the names.
    pub(super) conflict: Option<(Vec<PathBuf>, PathBuf, bool, Vec<String>)>,
    pub(super) message: String,
    pub(super) popup: Option<Popup>,
    pub(super) properties: Option<Vec<String>>,
    /// The Quick Look over the window, while it is shown.
    pub(super) preview: Option<preview::Preview>,
    pub(super) archive: Option<archive::Browser>,
    /// Paths waiting for a second press before they are destroyed.
    pub(super) deleting: Vec<PathBuf>,
    pub(super) shown_sticks: Vec<String>,
    pub(super) bookmarks: Vec<PathBuf>,
    /// The search below the folder while something is typed in the search box; its hits
    /// are the entries then, named by their path from the folder.
    pub(super) finder: Option<find::Search>,
    /// The search was still looking when last drawn: once it ends, the status says so.
    pub(super) looking: bool,
    /// The view before a search showed its hits as a list, to go back to after it.
    pub(super) view_before: Option<View>,
    /// Drag and drop of files, in and out of the window.
    pub(super) drag: drag::DragState,
    /// Small pictures of the pictures in the icon view.
    pub(super) thumbs: crate::thumbs::Thumbs,
    pub(super) glide: ui::Glide,
}

/// The name alone of an entry, which during a search is a path from the folder.
pub(super) fn base_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub fn human(n: u64) -> String {
    match n {
        1 => "1 byte".into(),
        0..=1023 => format!("{} bytes", n),
        1024..=1_048_575 => format!("{:.1} kB", n as f64 / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", n as f64 / 1_073_741_824.0),
    }
}

pub(super) fn extension(name: &str) -> Option<String> {
    name.rsplit_once('.').filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty() && ext.len() <= 6).map(|(_, e)| e.to_ascii_lowercase())
}

pub(super) fn kind_of(name: &str, dir: bool) -> Kind {
    let lower = name.to_ascii_lowercase();
    let ends = |e: &[&str]| e.iter().any(|x| lower.ends_with(x));
    if dir {
        Kind::Folder
    } else if moolux_picture::is_image(&lower) {
        Kind::Picture
    } else if ARCHIVES.iter().any(|x| lower.ends_with(x)) {
        Kind::Archive
    } else if lower.ends_with(".pdf") {
        Kind::Pdf
    } else if ends(&[".mp4", ".mkv", ".webm", ".avi", ".mov"]) {
        Kind::Video
    } else if ends(&[".mp3", ".flac", ".ogg", ".wav", ".m4a", ".opus"]) {
        Kind::Audio
    } else if ends(&[".rs", ".py", ".sh", ".js", ".ts", ".c", ".h", ".cpp", ".go", ".java", ".json", ".toml", ".yml", ".yaml", ".html", ".htm", ".xml", ".css"]) {
        Kind::Code
    } else if ends(&[".doc", ".docx", ".odt", ".xls", ".xlsx", ".ods", ".ppt", ".pptx", ".odp", ".csv"]) {
        Kind::Document
    } else if lower.ends_with(".appimage") || lower.ends_with(".elf") {
        Kind::Executable
    } else if ends(&[".txt", ".md", ".conf", ".log", ".ini"]) || !lower.contains('.') {
        Kind::Text
    } else {
        Kind::Other
    }
}

/// What the Type column says.
pub(super) fn type_label(name: &str, kind: Kind) -> String {
    let ext = extension(name);
    match (kind, ext.as_deref()) {
        (Kind::Folder, _) => "Folder".into(),
        (Kind::Picture, Some(e)) => format!("{} image", e.to_ascii_uppercase()),
        (Kind::Archive, _) => "Archive".into(),
        (Kind::Pdf, _) => "PDF document".into(),
        (Kind::Video, Some(e)) => format!("{} video", e.to_ascii_uppercase()),
        (Kind::Audio, Some(e)) => format!("{} audio", e.to_ascii_uppercase()),
        (Kind::Code, Some(e)) => match e {
            "sh" => "Shell script".into(),
            "rs" => "Rust source".into(),
            "py" => "Python script".into(),
            "html" | "htm" => "Web page".into(),
            "json" => "JSON".into(),
            "toml" | "yml" | "yaml" => "Configuration".into(),
            e => format!("{} source", e.to_ascii_uppercase()),
        },
        (Kind::Document, Some(e)) => format!("{} document", e.to_ascii_uppercase()),
        (Kind::Executable, _) => "Application".into(),
        (Kind::Text, None) => "Plain text".into(),
        (Kind::Text, Some(e)) => match e {
            "txt" => "Plain text".into(),
            "md" => "Markdown".into(),
            "sh" => "Shell script".into(),
            "rs" => "Rust source".into(),
            "py" => "Python script".into(),
            "html" | "htm" => "Web page".into(),
            "json" => "JSON".into(),
            "log" => "Log".into(),
            "conf" | "ini" | "toml" | "yml" | "yaml" => "Configuration".into(),
            e => format!("{} text", e.to_ascii_uppercase()),
        },
        (_, Some(e)) => format!("{} file", e.to_ascii_uppercase()),
        _ => "File".into(),
    }
}

/// Folders first, then by the chosen key; reversing keeps the folders first.
pub(super) fn sort_entries(list: &mut [Entry], sort: Sort, reverse: bool) {
    list.sort_by(|a, b| {
        let folders = (a.kind != Kind::Folder).cmp(&(b.kind != Kind::Folder));
        let by_name = a.name.to_lowercase().cmp(&b.name.to_lowercase());
        let key = match sort {
            Sort::Name => by_name,
            Sort::Size => a.size.cmp(&b.size).then(by_name),
            Sort::Type => type_label(&a.name, a.kind).cmp(&type_label(&b.name, b.kind)).then(by_name),
            Sort::Modified => a.modified.cmp(&b.modified).then(by_name),
        };
        folders.then(if reverse { key.reverse() } else { key })
    });
}

/// The path as buttons: from Home when inside it, else from the top of the file system.
pub(super) fn crumbs(dir: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    let (mut at, rest, first) = match dir.strip_prefix(home) {
        Ok(rest) if home != Path::new("/") => (home.to_path_buf(), rest, "Home".to_string()),
        _ => (PathBuf::from("/"), dir.strip_prefix("/").unwrap_or(dir), "File System".to_string()),
    };
    let mut out = vec![(first, at.clone())];
    for part in rest.components() {
        at.push(part);
        out.push((part.as_os_str().to_string_lossy().into_owned(), at.clone()));
    }
    out
}

pub(super) fn bookmarks_file(home: &Path) -> PathBuf {
    home.join(".config/desk-bookmarks")
}

pub(super) fn load_bookmarks(home: &Path) -> Vec<PathBuf> {
    fs::read_to_string(bookmarks_file(home)).unwrap_or_default().lines().map(str::trim).filter(|l| l.starts_with('/')).map(PathBuf::from).collect()
}

pub(super) fn save_bookmarks(home: &Path, list: &[PathBuf]) -> io::Result<()> {
    let file = bookmarks_file(home);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(file, list.iter().map(|p| format!("{}\n", p.display())).collect::<String>())
}

pub(super) fn view_file(home: &Path) -> PathBuf {
    home.join(".config/desk-files-view")
}

pub(super) fn load_view(home: &Path) -> View {
    match fs::read_to_string(view_file(home)).unwrap_or_default().trim() {
        "list" => View::List,
        "compact" => View::Compact,
        _ => View::Icons,
    }
}

pub(super) fn save_view(home: &Path, view: View) {
    let file = view_file(home);
    if let Some(parent) = file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let name = match view {
        View::Icons => "icons",
        View::List => "list",
        View::Compact => "compact",
    };
    let _ = fs::write(file, format!("{}\n", name));
}

/// For a shell command line.
pub(super) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The terminal stays when sharing ends, so that a failure can be read.
pub(super) fn share_command(path: &Path) -> String {
    format!("echo 'Anyone on this network can fetch it until you close this window.'; moolux share {}; echo; echo Press Enter to close; read x", quote(&path.to_string_lossy()))
}

/// The command for `sftp://[user@]host[:port][/folder]`. Nothing in it can be taken for
/// an option or reach the shell unquoted.
/// A terminal that waits for files from the network, which land in `dir`.
pub(super) fn receive_command(dir: &Path) -> String {
    format!("echo 'Anyone on this network can send files here until you close this window.'; moolux share --receive {}; echo; echo Press Enter to close; read x", quote(&dir.to_string_lossy()))
}

pub(super) fn sftp_command(url: &str) -> Option<String> {
    let rest = url.strip_prefix("sftp://")?;
    let (place, folder) = rest.split_once('/').map_or((rest, ""), |(a, b)| (a, b));
    let (user, host) = place.rsplit_once('@').map_or((None, place), |(u, h)| (Some(u), h));
    let (host, port) = match host.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().ok().filter(|p| *p > 0)?),
        None => (host, 22),
    };
    let plain = |s: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if !plain(host) || user.is_some_and(|u| !plain(u)) {
        return None;
    }
    let mut target = user.map_or(String::new(), |u| format!("{}@", u));
    target.push_str(host);
    if !folder.is_empty() {
        target.push_str(&format!(":/{}", folder));
    }
    Some(format!("sftp -P {} {}; echo; echo Press Enter to close; read x", port, quote(&target)))
}

/// A terminal command for `smb://[user[:password]@]host/share`: the share is mounted under
/// `/media` with an administrator's right (the terminal asks), and opened in Files.
pub(super) fn smb_command(url: &str) -> Option<String> {
    let rest = url.strip_prefix("smb://")?;
    let (place, share) = rest.split_once('/')?;
    let share = share.trim_end_matches('/');
    let (login, host) = place.rsplit_once('@').map_or((None, place), |(l, h)| (Some(l), h));
    let plain = |s: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if !plain(host) || !plain(share) {
        return None;
    }
    let options = match login {
        None => "guest".to_string(),
        Some(l) => {
            let (user, pass) = l.split_once(':').map_or((l, None), |(u, p)| (u, Some(p)));
            // The options are one comma separated text: nothing in them may break it.
            let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-!#%+".contains(c));
            if !word(user) || pass.is_some_and(|p| !word(p)) {
                return None;
            }
            match pass {
                Some(p) => format!("user={},pass={}", user, p),
                None => format!("user={}", user),
            }
        }
    };
    let target = format!("/media/smb-{}-{}", host, share);
    Some(format!(
        "sudo mkdir -p {t} && sudo moolux mount-smb {s} {t} {o} && desk files {t}; echo; echo Press Enter to close; read x",
        t = quote(&target),
        s = quote(&format!("//{}/{}", host, share)),
        o = quote(&options)
    ))
}

pub(super) fn date(secs: i64) -> String {
    // SAFETY: localtime_r fills the structure it is given.
    unsafe {
        let t = secs as _;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
    }
}

/// Where links to the files opened last are kept; the "Recent" place shows this folder.
pub(super) fn recent_dir(home: &Path) -> PathBuf {
    home.join(".local/share/recent")
}

/// How many files "Recent" remembers.
pub(super) const RECENT: usize = 50;

/// Remember a file that was opened: a link to it, the oldest forgotten.
pub(super) fn note_recent(home: &Path, file: &Path) {
    let dir = recent_dir(home);
    if file.starts_with(&dir) || fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut links: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    // The same file is there once.
    for (_, l) in links.iter().filter(|(_, l)| fs::read_link(l).is_ok_and(|t| t == file)) {
        let _ = fs::remove_file(l);
    }
    links.retain(|(_, l)| l.exists() || fs::symlink_metadata(l).is_ok());
    links.sort();
    while links.len() >= RECENT {
        let _ = fs::remove_file(links.remove(0).1);
    }
    let name = file.file_name().map_or("file".into(), |n| n.to_string_lossy().into_owned());
    let _ = std::os::unix::fs::symlink(file, free_name(&dir, &name));
}

/// The names of `items` that are already in `into`, not counting a copy beside itself.
pub(super) fn taken_names(items: &[PathBuf], into: &Path) -> Vec<String> {
    items.iter().filter(|i| i.parent() != Some(into)).filter_map(|i| i.file_name()).map(|n| n.to_string_lossy().into_owned()).filter(|n| fs::symlink_metadata(into.join(n)).is_ok()).collect()
}

/// New names from a pattern: each `#` (a run of them is the width, filled with zeros) is the
/// number of the file, from 1; without one, " (n)" follows. The ending of each name stays.
pub(super) fn batch_names(pattern: &str, names: &[String]) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(i, old)| {
            let ext = match old.rfind('.') {
                Some(d) if d > 0 => &old[d..],
                _ => "",
            };
            let n = i + 1;
            let mut out = String::new();
            let mut chars = pattern.chars().peekable();
            let mut numbered = false;
            while let Some(c) = chars.next() {
                if c != '#' {
                    out.push(c);
                    continue;
                }
                let mut width = 1;
                while chars.next_if_eq(&'#').is_some() {
                    width += 1;
                }
                out += &format!("{:0w$}", n, w = width);
                numbered = true;
            }
            if !numbered {
                out += &format!(" ({})", n);
            }
            out + ext
        })
        .collect()
}

pub(super) fn free_space(path: &Path) -> Option<u64> {
    space(path).map(|s| s.0)
}

/// Free and total bytes of the file system a path is on.
pub(super) fn space(path: &Path) -> Option<(u64, u64)> {
    let path = std::ffi::CString::new(path.to_str()?).ok()?;
    // SAFETY: statvfs fills the structure for a valid path.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut s) == 0).then(|| (s.f_bavail as u64 * s.f_frsize as u64, s.f_blocks as u64 * s.f_frsize as u64))
    }
}

/// How many of `width` pixels of a drive's bar are used.
pub(super) fn used_width(free: u64, total: u64, width: i32) -> i32 {
    if total == 0 {
        return 0;
    }
    ((total.saturating_sub(free) as f64 / total as f64) * width as f64).round() as i32
}

/// The permissions with the execute bits turned off when any is on; else on wherever the
/// file can be read.
pub(super) fn toggled_exec(mode: u32) -> u32 {
    if mode & 0o111 != 0 {
        mode & !0o111
    } else {
        mode | ((mode & 0o444) >> 2)
    }
}

/// How many things a tree holds, stopping early like `tree_size`.
pub(super) fn tree_count(path: &Path, left: &mut u32) -> u64 {
    let mut n = 0;
    for e in fs::read_dir(path).into_iter().flatten().flatten() {
        if *left == 0 {
            break;
        }
        *left -= 1;
        n += 1;
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            n += tree_count(&e.path(), left);
        }
    }
    n
}


/// Copy a file, link or directory tree. Nothing that exists is replaced.
pub(super) fn copy(from: &Path, to: &Path) -> io::Result<()> {
    job::copy(from, to, &Default::default())
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Move, also from one file system to another.
pub(super) fn move_to(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::other("a file of that name is already there"));
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy(from, to)?;
    remove(from)
}

/// A name in `folder` that is free: "name", "name (2)", ...
/// `desk new-folder`: an empty folder with a free name in the home folder.
pub fn new_folder_in_home() -> Result<(), String> {
    let home = PathBuf::from(std::env::var("HOME").map_err(|_| "no home folder".to_string())?);
    let to = free_name(&home, "New Folder");
    fs::create_dir(&to).map_err(|e| format!("{}: {}", to.display(), e))
}

/// The application a file of this name is opened with: the editor when unsure.
pub fn program_for(name: &str) -> &'static str {
    match kind_of(name, false) {
        Kind::Picture => "view",
        _ if crate::play::is_audio(name) || crate::play::is_video(name) => "play",
        _ if crate::pdf::is_pdf(name) => "pdf",
        _ => "edit",
    }
}

/// The add-on a file of this name belongs to, which is used when it is installed.
pub(super) fn addon_for(name: &str) -> Option<&'static str> {
    let ext = extension(name)?.to_ascii_lowercase();
    if ["doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp"].contains(&ext.as_str()) {
        Some("onlyoffice")
    } else if crate::play::is_video(name) {
        Some("vlc")
    } else {
        None
    }
}

pub(super) fn is_addon(app: &str) -> bool {
    matches!(app, "vlc" | "onlyoffice")
}

/// What else than the editor can open a file of this name.
pub(super) fn others(name: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    if moolux_picture::is_image(name) {
        out.push("view");
    }
    if crate::play::is_audio(name) || crate::play::is_video(name) {
        out.extend(["play", "vlc"]);
    }
    if crate::pdf::is_pdf(name) {
        out.extend(["pdf", "onlyoffice"]);
    }
    if addon_for(name) == Some("onlyoffice") {
        out.push("onlyoffice");
    }
    out
}

/// Names the Files app can unpack (what is inside is then told by its first bytes).
pub(super) const ARCHIVES: &[&str] = &[".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tbz", ".tar.zst", ".tzst", ".zip"];

/// "notes.tar.gz" for one item, "Archive.tar.gz" for several (`ext` is "tar.gz" or "zip").
pub(super) fn archive_name(count: usize, first: &str, ext: &str) -> String {
    if count == 1 {
        format!("{}.{}", first.trim_end_matches('/'), ext)
    } else {
        format!("Archive.{}", ext)
    }
}

/// The folder an archive unpacks into: its name without the archive suffix.
pub(super) fn archive_stem(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    ARCHIVES.iter().filter(|x| lower.ends_with(*x) && lower.len() > x.len()).map(|x| &name[..name.len() - x.len()]).min_by_key(|s| s.len()).unwrap_or(name)
}

/// Names for `tar` and `zip`: "./" keeps one that starts with "-" from being an option.
pub(super) fn archive_operands(names: &[String]) -> Vec<String> {
    names.iter().map(|n| format!("./{}", n)).collect()
}

/// A zip archive starts with a local file header (or, when empty, the end record).
pub(super) fn is_zip(path: &Path) -> bool {
    let mut head = [0u8; 4];
    fs::File::open(path).and_then(|mut f| io::Read::read_exact(&mut f, &mut head)).is_ok() && (head == *b"PK\x03\x04" || head == *b"PK\x05\x06")
}

pub(super) fn free_name(folder: &Path, name: &str) -> PathBuf {
    let mut to = folder.join(name);
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let mut n = 2;
    while fs::symlink_metadata(&to).is_ok() {
        to = folder.join(format!("{} ({}){}", stem, n, ext));
        n += 1;
    }
    to
}

pub(super) fn paste(from: &Path, into: &Path, cut: bool) -> io::Result<()> {
    job::paste_one(from, into, cut, &Default::default())
}

/// The trash remembers where each thing came from, one `name<TAB>path` line each.
pub(super) fn trash(home: &Path, path: &Path) -> io::Result<String> {
    let bin = home.join(".Trash");
    fs::create_dir_all(&bin)?;
    if bin.starts_with(path) {
        return Err(io::Error::other("the trash cannot go into itself"));
    }
    let name = path.file_name().ok_or_else(|| io::Error::other("no name"))?.to_string_lossy().into_owned();
    let to = free_name(&bin, &name);
    move_to(path, &to)?;
    let mut origins = fs::read_to_string(bin.join(".origins")).unwrap_or_default();
    origins += &format!("{}\t{}\n", to.file_name().unwrap_or_default().to_string_lossy(), path.display());
    fs::write(bin.join(".origins"), origins)?;
    Ok(to.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

pub(super) fn restore(home: &Path, name: &str) -> io::Result<()> {
    let bin = home.join(".Trash");
    let origins = fs::read_to_string(bin.join(".origins")).unwrap_or_default();
    let from = origins.lines().rev().find_map(|l| l.split_once('\t').filter(|p| p.0 == name).map(|p| PathBuf::from(p.1)));
    let to = from.unwrap_or_else(|| home.join(name));
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    move_to(&bin.join(name), &to)?;
    let rest: String = origins.lines().filter(|l| l.split_once('\t').is_none_or(|p| p.0 != name)).map(|l| format!("{}\n", l)).collect();
    fs::write(bin.join(".origins"), rest)
}

/// Size of a tree, stopping early so that `/` does not take forever.
pub(super) fn tree_size(path: &Path, left: &mut u32) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0;
    for e in fs::read_dir(path).into_iter().flatten().flatten() {
        if *left == 0 {
            break;
        }
        *left -= 1;
        total += tree_size(&e.path(), left);
    }
    total
}

pub(super) fn files_clipboard() -> PathBuf {
    PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run".into())).join("desk-files")
}


/// Where the parts of the toolbar are.
pub(super) struct Toolbar {
    pub(super) nav: [Rect; 4],
    pub(super) path: Rect,
    pub(super) search: Option<Rect>,
    pub(super) views: [Rect; 3],
    pub(super) find: Rect,
}
