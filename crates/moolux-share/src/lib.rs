//! A small HTTP server for one job: give a file or folder to a phone on the same network,
//! or take files from it. Used by `moolux share` and by the desktop's Share window.
//!
//! The address holds 128 random bits; without them every request gets the same 404. The
//! transfer itself is plain HTTP, so somebody who can listen on the network sees it.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[path = "../../moolux-net/src/qr.rs"]
pub mod qr;

/// Connections at a time; a browser opens a handful.
const MAX_CLIENTS: usize = 16;
const MAX_HEAD: u64 = 16 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);
/// How many finished transfers are remembered.
const MAX_REMEMBERED: usize = 10_000;

#[derive(Clone, Debug)]
pub enum Mode {
    /// Offer this file or folder.
    Send(PathBuf),
    /// Put what is sent into this folder.
    Receive(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub name: String,
    pub peer: IpAddr,
    pub bytes: u64,
    /// Not known for what comes in: a form says only how long all of it is.
    pub total: Option<u64>,
    pub progress: Progress,
}

struct State {
    transfers: Vec<Transfer>,
    /// Counts the transfers forgotten from the front, so that an index stays good.
    forgotten: usize,
    clients: usize,
    last_used: Instant,
}

struct Shared {
    mode: Mode,
    token: String,
    stop: AtomicBool,
    state: Mutex<State>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn begin(self: &Arc<Shared>, name: String, peer: IpAddr, total: Option<u64>) -> Running {
        let mut s = self.state();
        s.transfers.push(Transfer { name, peer, bytes: 0, total, progress: Progress::Running });
        if s.transfers.len() > MAX_REMEMBERED {
            s.transfers.remove(0);
            s.forgotten += 1;
        }
        Running { shared: self.clone(), index: s.forgotten + s.transfers.len() - 1, done: false }
    }
}

/// One transfer under way; it has failed unless `finish` is called.
struct Running {
    shared: Arc<Shared>,
    index: usize,
    done: bool,
}

impl Running {
    fn change(&self, f: impl FnOnce(&mut Transfer)) {
        let mut s = self.shared.state();
        s.last_used = Instant::now();
        let at = self.index.checked_sub(s.forgotten);
        if let Some(t) = at.and_then(|i| s.transfers.get_mut(i)) {
            f(t);
        }
    }

    fn add(&self, n: usize) -> io::Result<()> {
        self.change(|t| t.bytes += n as u64);
        if self.shared.stopped() {
            return Err(io::Error::other("sharing was stopped"));
        }
        Ok(())
    }

    fn finish(mut self) {
        self.done = true;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let end = if self.done { Progress::Done } else { Progress::Failed };
        self.change(|t| t.progress = end);
    }
}

/// A running server; dropping it stops sharing.
pub struct Share {
    shared: Arc<Shared>,
    url: String,
    port: u16,
}

impl Share {
    /// Start serving on `port` (0: any free one). With `idle`, it stops by itself once
    /// nothing has been fetched or sent for that long.
    pub fn start(mode: Mode, port: u16, idle: Option<Duration>) -> Result<Share, String> {
        let real = |p: &Path| fs::canonicalize(p).map_err(|e| format!("{}: {}", p.display(), e));
        let mode = match mode {
            Mode::Send(p) => Mode::Send(real(&p)?),
            Mode::Receive(p) => {
                fs::create_dir_all(&p).map_err(|e| format!("{}: {}", p.display(), e))?;
                Mode::Receive(real(&p)?)
            }
        };
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("port {}: {}", port, e))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = random_token()?;
        let url = format!("http://{}:{}/{}/", lan_ip(), port, token);
        let state = State { transfers: Vec::new(), forgotten: 0, clients: 0, last_used: Instant::now() };
        let shared = Arc::new(Shared { mode, token, stop: AtomicBool::new(false), state: Mutex::new(state) });
        let server = shared.clone();
        std::thread::spawn(move || accept(&listener, &server, idle));
        Ok(Share { shared, url, port })
    }

    /// The address to open, secret included.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn running(&self) -> bool {
        !self.shared.stopped()
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }

    /// Everything fetched or sent so far, oldest first.
    pub fn transfers(&self) -> Vec<Transfer> {
        self.shared.state().transfers.clone()
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>, idle: Option<Duration>) {
    while !shared.stopped() {
        match listener.accept() {
            Ok((stream, peer)) => {
                {
                    let mut s = shared.state();
                    if s.clients >= MAX_CLIENTS {
                        continue;
                    }
                    s.clients += 1;
                }
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let _ = serve(stream, peer.ip(), &shared);
                    shared.state().clients -= 1;
                });
            }
            Err(_) => {
                let quiet = {
                    let s = shared.state();
                    let busy = s.transfers.iter().any(|t| t.progress == Progress::Running);
                    (!busy).then(|| s.last_used.elapsed())
                };
                if idle.zip(quiet).is_some_and(|(limit, quiet)| quiet >= limit) {
                    shared.stop.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// 128 random bits as letters that need no escaping in an address.
fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    // SAFETY: getrandom writes at most the given length.
    let n = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if n != bytes.len() as isize {
        return Err("no random numbers for the secret address".into());
    }
    Ok(bytes.iter().map(|b| format!("{:02x}", b)).collect())
}

/// Compared in full whatever differs, so the time taken tells nothing.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// The address of this machine on the way out; nothing is sent to find it.
fn lan_ip() -> String {
    let find = || {
        let s = UdpSocket::bind("0.0.0.0:0").ok()?;
        s.connect("192.0.2.1:9").ok()?;
        Some(s.local_addr().ok()?.ip().to_string())
    };
    find().unwrap_or_else(|| "127.0.0.1".into())
}

struct Request {
    method: String,
    path: String,
    length: Option<u64>,
    boundary: Option<String>,
}

fn read_head(reader: &mut impl BufRead) -> io::Result<Request> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad request");
    let mut head = reader.by_ref().take(MAX_HEAD);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (method, path) = (words.next().ok_or_else(bad)?.to_string(), words.next().ok_or_else(bad)?.to_string());
    let (mut length, mut boundary) = (None, None);
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Err(bad());
        }
        let text = line.trim_end();
        if text.is_empty() {
            return Ok(Request { method, path, length, boundary });
        }
        let Some((name, value)) = text.split_once(':') else { continue };
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse().map_err(|_| bad())?);
        } else if name.eq_ignore_ascii_case("content-type") {
            boundary = value.split(';').find_map(|p| p.trim().strip_prefix("boundary=")).map(|b| b.trim_matches('"').to_string());
        }
    }
}

fn reply(stream: &mut TcpStream, status: &str, body: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        status,
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())
}

fn not_found(stream: &mut TcpStream) -> io::Result<()> {
    reply(stream, "404 Not Found", "Not found")
}

fn page(body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>MooLux</title>\
         <style>body{{font:17px sans-serif;max-width:32rem;margin:2rem auto;padding:0 1rem}}li{{margin:.7rem 0;overflow-wrap:anywhere}}\
         button{{font:inherit;padding:.7rem 1.4rem}}</style></head><body>{}</body></html>",
        body
    )
}

fn serve(mut stream: TcpStream, peer: IpAddr, shared: &Arc<Shared>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut reader = BufReader::with_capacity(64 * 1024, stream.try_clone()?);
    let Ok(request) = read_head(&mut reader) else {
        return reply(&mut stream, "400 Bad Request", "Bad request");
    };
    let path = request.path.split('?').next().unwrap_or("");
    let (token, rest) = match path.trim_start_matches('/').split_once('/') {
        Some((t, r)) => (t, r),
        None => (path.trim_start_matches('/'), ""),
    };
    if !same(token.as_bytes(), shared.token.as_bytes()) {
        return not_found(&mut stream);
    }
    shared.state().last_used = Instant::now();
    match (&shared.mode, request.method.as_str()) {
        (Mode::Send(base), "GET" | "HEAD") => send(&mut stream, base, rest, request.method == "HEAD", peer, shared),
        (Mode::Receive(_), "GET" | "HEAD") => {
            let form = "<h3>Send files to this computer</h3><form method=\"POST\" enctype=\"multipart/form-data\">\
                <p><input type=\"file\" name=\"file\" multiple required></p><button>Send</button></form>";
            reply(&mut stream, "200 OK", &page(form))
        }
        (Mode::Receive(dir), "POST") => {
            let (Some(length), Some(boundary)) = (request.length, request.boundary) else {
                return reply(&mut stream, "400 Bad Request", "Bad request");
            };
            let mut body = reader.take(length);
            let (status, text) = match receive(&mut body, &boundary, dir, peer, shared) {
                Ok(names) if names.is_empty() => ("400 Bad Request", "Nothing was sent.".to_string()),
                Ok(names) => ("200 OK", format!("Received: {}", names.iter().map(|n| escape(n)).collect::<Vec<_>>().join(", "))),
                Err(e) => ("500 Internal Server Error", format!("Failed: {}", escape(&e.to_string()))),
            };
            reply(&mut stream, status, &page(&format!("<h3>{}</h3><a href=\"\">Send more</a>", text)))
        }
        _ => reply(&mut stream, "405 Method Not Allowed", "Not allowed"),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Everything but the plainest characters as `%XX`.
fn percent(bytes: &[u8]) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    bytes.iter().map(|&b| if plain(b) { (b as char).to_string() } else { format!("%{:02X}", b) }).collect()
}

fn unpercent(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut it = text.bytes();
    while let Some(b) = it.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let digit = |b: Option<u8>| (b? as char).to_digit(16);
        out.push((digit(it.next())? * 16 + digit(it.next())?) as u8);
    }
    Some(out)
}

/// The file `rest` names under `base`: no `..`, and no link that leads out of it.
fn below(base: &Path, rest: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let name = std::ffi::OsString::from_vec(unpercent(rest)?);
    let mut path = base.to_path_buf();
    for part in Path::new(&name).components() {
        match part {
            Component::Normal(n) => path.push(n),
            Component::CurDir => {}
            _ => return None,
        }
    }
    fs::canonicalize(path).ok().filter(|p| p.starts_with(base))
}

fn send(stream: &mut TcpStream, base: &Path, rest: &str, head_only: bool, peer: IpAddr, shared: &Arc<Shared>) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    if base.is_file() {
        return send_file(stream, base, head_only, peer, shared);
    }
    let Some(target) = below(base, rest) else { return not_found(stream) };
    if target.is_file() {
        return send_file(stream, &target, head_only, peer, shared);
    }
    if !target.is_dir() {
        return not_found(stream);
    }
    let mut entries: Vec<(bool, std::ffi::OsString)> = fs::read_dir(&target)?
        .flatten()
        .filter_map(|e| {
            // What a link leads to outside the folder is not offered.
            let real = fs::canonicalize(e.path()).ok().filter(|p| p.starts_with(base))?;
            Some((!real.is_dir(), e.file_name()))
        })
        .collect();
    entries.sort();
    // Full addresses: the page works with and without a slash at the end of its own.
    let inside: String = target
        .strip_prefix(base)
        .unwrap_or(Path::new(""))
        .components()
        .map(|c| format!("{}/", percent(c.as_os_str().as_bytes())))
        .collect();
    let mut list = String::new();
    if !inside.is_empty() {
        let up = inside.trim_end_matches('/').rsplit_once('/').map_or(String::new(), |(above, _)| format!("{}/", above));
        list += &format!("<li><a href=\"/{}/{}\">..</a></li>", shared.token, up);
    }
    for (is_file, name) in &entries {
        let slash = if *is_file { "" } else { "/" };
        list += &format!("<li><a href=\"/{}/{}{}{}\">{}{}</a></li>", shared.token, inside, percent(name.as_bytes()), slash, escape(&name.to_string_lossy()), slash);
    }
    let title = escape(&target.file_name().unwrap_or_default().to_string_lossy());
    reply(stream, "200 OK", &page(&format!("<h3>{}</h3><ul>{}</ul>", title, list)))
}

fn send_file(stream: &mut TcpStream, file: &Path, head_only: bool, peer: IpAddr, shared: &Arc<Shared>) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let Ok(mut f) = File::open(file) else { return not_found(stream) };
    let total = f.metadata()?.len();
    let name = file.file_name().unwrap_or_default();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename*=UTF-8''{}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        percent(name.as_bytes()),
        total
    );
    stream.write_all(head.as_bytes())?;
    if head_only {
        return Ok(());
    }
    let running = shared.begin(name.to_string_lossy().into_owned(), peer, Some(total));
    let mut left = total;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let want = buf.len().min(left.min(usize::MAX as u64) as usize);
        let n = f.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        stream.write_all(&buf[..n])?;
        running.add(n)?;
        left -= n as u64;
    }
    running.finish();
    Ok(())
}

/// A name to save under: the last part only, nothing hidden, no control characters.
fn safe_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim().trim_start_matches('.');
    // 255 bytes is what a file system takes; leave room for a number.
    let mut end = clean.len().min(200);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    if clean[..end].is_empty() { "file".into() } else { clean[..end].into() }
}

/// Move `from` to `name` in `dir`, or to `name (1)` and so on: nothing is replaced.
fn settle(from: &Path, dir: &Path, name: &str) -> io::Result<String> {
    let (stem, ending) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    for n in 0..10_000 {
        let candidate = if n == 0 { name.to_string() } else { format!("{} ({}){}", stem, n, ending) };
        // A link fails when the name is taken, where a rename would replace it.
        match fs::hard_link(from, dir.join(&candidate)) {
            Ok(()) => {
                fs::remove_file(from)?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            // FAT and some network folders have no links.
            Err(_) => {
                if fs::symlink_metadata(dir.join(&candidate)).is_err() {
                    fs::rename(from, dir.join(&candidate))?;
                    return Ok(candidate);
                }
            }
        }
    }
    Err(io::Error::other("no free name"))
}

/// Removes what was half received.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Read a form body, writing each file as it comes; only a small window is in memory.
fn receive(body: &mut impl Read, boundary: &str, dir: &Path, peer: IpAddr, shared: &Arc<Shared>) -> io::Result<Vec<String>> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    if boundary.is_empty() || boundary.len() > 200 {
        return Err(bad("bad form"));
    }
    let marker = format!("\r\n--{}", boundary).into_bytes();
    // The first marker has no line end before it: give it one.
    let mut window = b"\r\n".to_vec();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut more = |window: &mut Vec<u8>| -> io::Result<()> {
        let n = body.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the sender stopped"));
        }
        window.extend_from_slice(&chunk[..n]);
        Ok(())
    };
    while window.len() < marker.len() {
        more(&mut window)?;
    }
    if !window.starts_with(&marker) {
        return Err(bad("bad form"));
    }
    window.drain(..marker.len());
    let mut names = Vec::new();
    loop {
        while window.len() < 2 {
            more(&mut window)?;
        }
        if window.starts_with(b"--") {
            return Ok(names);
        }
        let head_end = loop {
            if let Some(i) = find(&window, b"\r\n\r\n") {
                break i;
            }
            if window.len() > MAX_HEAD as usize {
                return Err(bad("bad form"));
            }
            more(&mut window)?;
        };
        let head = String::from_utf8_lossy(&window[..head_end]).into_owned();
        window.drain(..head_end + 4);
        let raw = head.split("filename=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_string();
        // A form field, or no file chosen: read past it.
        let name = (!raw.is_empty()).then(|| safe_name(&raw));
        let mut out = None;
        if let Some(name) = &name {
            let path = dir.join(format!(".moolux-share-{}", random_token().map_err(io::Error::other)?));
            let file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
            out = Some((file, Partial(path), shared.begin(name.clone(), peer, None)));
        }
        let mut put = |data: &[u8]| -> io::Result<()> {
            if let Some((file, _, running)) = &mut out {
                file.write_all(data)?;
                running.add(data.len())?;
            }
            Ok(())
        };
        loop {
            if let Some(i) = find(&window, &marker) {
                put(&window[..i])?;
                window.drain(..i + marker.len());
                break;
            }
            // The end of the window may be the start of a marker.
            let sure = window.len().saturating_sub(marker.len() - 1);
            put(&window[..sure])?;
            window.drain(..sure);
            more(&mut window)?;
        }
        if let (Some((file, partial, running)), Some(name)) = (out, name) {
            file.sync_all()?;
            drop(file);
            let saved = settle(&partial.0, dir, &name)?;
            running.change(|t| t.name = saved.clone());
            running.finish();
            names.push(saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("moolux-share-{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        fs::canonicalize(p).unwrap()
    }

    fn ask(share: &Share, request: &[u8]) -> Vec<u8> {
        let mut s = TcpStream::connect(("127.0.0.1", share.port())).unwrap();
        s.write_all(request).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        out
    }

    fn get(share: &Share, path: &str) -> String {
        String::from_utf8_lossy(&ask(share, format!("GET {} HTTP/1.1\r\nHost: x\r\n\r\n", path).as_bytes())).into_owned()
    }

    fn secret(share: &Share) -> String {
        format!("/{}/", share.shared.token)
    }

    #[test]
    fn nothing_without_the_secret() {
        let d = folder("secret");
        fs::write(d.join("a b.txt"), "hello").unwrap();
        let share = Share::start(Mode::Send(d.clone()), 0, None).unwrap();
        assert_eq!(share.shared.token.len(), 32);
        let wrong = format!("/{}/", "0".repeat(32));
        for path in ["/", "/a%20b.txt", wrong.as_str(), &secret(&share)[..20]] {
            assert!(get(&share, path).starts_with("HTTP/1.1 404"), "{}", path);
        }
        let list = get(&share, &secret(&share));
        assert!(list.starts_with("HTTP/1.1 200") && list.contains("a%20b.txt"), "{}", list);
        assert!(get(&share, &format!("{}a%20b.txt", secret(&share))).ends_with("\r\n\r\nhello"));
        assert_eq!(share.transfers()[0].progress, Progress::Done);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn stays_in_the_folder() {
        let d = folder("inside");
        let out = folder("outside");
        fs::write(out.join("private"), "no").unwrap();
        std::os::unix::fs::symlink(&out, d.join("link")).unwrap();
        let share = Share::start(Mode::Send(d.clone()), 0, None).unwrap();
        let s = secret(&share);
        for path in ["../x", "%2e%2e/outside/private", "link/private", "link", "%00", "%zz"] {
            assert!(get(&share, &format!("{}{}", s, path)).starts_with("HTTP/1.1 404"), "{}", path);
        }
        assert!(!get(&share, &s).contains("link"));
        let _ = fs::remove_dir_all(d);
        let _ = fs::remove_dir_all(out);
    }

    fn post(share: &Share, path: &str, name: &str, data: &[u8]) -> String {
        let mut body = format!("--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\n\r\n", name).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n--XyZ--\r\n");
        let mut r = format!("POST {} HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XyZ\r\nContent-Length: {}\r\n\r\n", path, body.len()).into_bytes();
        r.extend(body);
        String::from_utf8_lossy(&ask(share, &r)).into_owned()
    }

    #[test]
    fn receives_without_replacing_anything() {
        let d = folder("receive");
        let share = Share::start(Mode::Receive(d.clone()), 0, None).unwrap();
        let s = secret(&share);
        assert!(!post(&share, "/", "x.txt", b"no").starts_with("HTTP/1.1 200"));
        // Larger than the window, with something like the marker in it.
        let mut data = vec![7u8; 300_000];
        data.extend_from_slice(b"\r\n--Xy not the end \r\n--XyY");
        assert!(post(&share, &s, "../../pic.jpg", &data).starts_with("HTTP/1.1 200"));
        assert!(post(&share, &s, "pic.jpg", b"two").contains("pic (1).jpg"));
        assert!(post(&share, &s, ".bashrc", b"three").contains("bashrc"));
        assert_eq!(fs::read(d.join("pic.jpg")).unwrap(), data);
        assert_eq!(fs::read(d.join("pic (1).jpg")).unwrap(), b"two");
        let mut names: Vec<_> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["bashrc", "pic (1).jpg", "pic.jpg"]);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn half_a_file_is_not_kept() {
        let d = folder("half");
        let share = Share::start(Mode::Receive(d.clone()), 0, None).unwrap();
        let r = format!("POST {} HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XyZ\r\nContent-Length: 90\r\n\r\n--XyZ\r\nContent-Disposition: form-data; filename=\"a\"\r\n\r\n{}", secret(&share), "z".repeat(60));
        ask(&share, r.as_bytes());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        assert_eq!(share.transfers()[0].progress, Progress::Failed);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn stops_when_told_and_when_idle() {
        let d = folder("stop");
        let share = Share::start(Mode::Send(d.clone()), 0, Some(Duration::from_millis(200))).unwrap();
        assert!(share.running());
        std::thread::sleep(Duration::from_millis(600));
        assert!(!share.running());
        assert!(TcpStream::connect(("127.0.0.1", share.port())).is_err());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("C:\\x\\..\\a.txt"), "a.txt");
        assert_eq!(safe_name("..\n"), "file");
        assert!(safe_name(&"é".repeat(300)).len() <= 200);
    }
}
