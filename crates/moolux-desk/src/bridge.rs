//! What a sandboxed program may ask of the desktop: to open an address (`xdg-open`, a browser's
//! sign-in callback such as `antigravity://...`), and nothing else.
//!
//! The sandbox sees only its Wayland socket, not the session's `desk.sock`, so that a program
//! cannot make the desktop start anything it likes. This is the one narrow door: a socket in
//! the sandbox's `/run` (`/run/moolux-open.sock`), served by a helper outside that runs as the
//! user. A request is one line, `open ADDRESS`; the address must be a plain one (no spaces, no
//! control characters, at most 2000 bytes, a scheme that cannot name a local file or script),
//! and only a few are taken a minute. What is opened is decided as for the user's own
//! `xdg-open` (`~/.config/mimeapps.list`, then the built-in choice): the program asking can
//! not choose the program that opens it.
//!
//!   xdg-open ADDRESS          (the same program as `desk`, mounted in the sandbox under that name)
//!   desk open-bridge ADDRESS  (the client by its own name)
//!   desk open-serve ...       (the server; started by the launcher with the socket as input)

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

/// Where the sandbox finds the door.
pub const SOCKET_IN: &str = "/run/moolux-open.sock";
const LONGEST: usize = 2000;
/// At most this many in `WINDOW`.
const BURST: usize = 6;
const WINDOW: Duration = Duration::from_secs(60);

/// What a program may ask for.
#[derive(Debug, PartialEq)]
pub enum Request {
    /// An address, opened as the user's own `xdg-open` would.
    Open(String),
    /// A web page in one of the other browsers (`chromium` or `chrome`), http(s) only.
    Browser(&'static str, String),
}

/// What a request line asks for, if it may be done.
pub fn request(line: &str) -> Result<Request, String> {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(rest) = line.strip_prefix("browser ") {
        let (name, address) = rest.split_once(' ').ok_or("browser NAME ADDRESS")?;
        let name = ["chromium", "chrome"].into_iter().find(|n| *n == name).ok_or("only chromium and chrome can be asked for")?;
        let address = allowed(&format!("open {}", address))?;
        let web = address.split_once(':').is_some_and(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"));
        return if web { Ok(Request::Browser(name, address)) } else { Err("a browser is asked to show web pages only".into()) };
    }
    allowed(line).map(Request::Open)
}

/// The address in a request line, if it may be opened.
pub fn allowed(line: &str) -> Result<String, String> {
    let address = line.trim_end_matches(['\r', '\n']).strip_prefix("open ").ok_or("only `open ADDRESS` is understood")?;
    if address.is_empty() || address.len() > LONGEST {
        return Err("the address is empty or too long".into());
    }
    if address.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("the address has spaces or control characters".into());
    }
    let (scheme, rest) = address.split_once(':').ok_or("an address has a scheme (https:, mailto: ...)")?;
    let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    if !scheme_ok || scheme.len() > 32 {
        return Err("not a scheme".into());
    }
    // A file of the sandbox is not a file of the desktop, a script is not a page, and
    // `data:` is a way round both.
    if matches!(scheme.to_ascii_lowercase().as_str(), "file" | "javascript" | "data" | "blob" | "about" | "view-source" | "chrome" | "ftp") || rest.is_empty() {
        return Err(format!("{}: addresses are not opened from a program", scheme));
    }
    Ok(address.to_string())
}

/// Counts requests: `take` says whether one more is allowed now.
pub struct Limit {
    seen: Vec<Instant>,
}

impl Limit {
    pub fn new() -> Limit {
        Limit { seen: Vec::new() }
    }

    pub fn take(&mut self, now: Instant) -> bool {
        self.seen.retain(|t| now.duration_since(*t) < WINDOW);
        if self.seen.len() >= BURST {
            return false;
        }
        self.seen.push(now);
        true
    }
}

fn answer(mut stream: UnixStream, limit: &std::sync::Mutex<Limit>, run: &dyn Fn(Request) -> Result<(), String>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    let said = match BufReader::new((&stream).take(LONGEST as u64 + 64)).read_line(&mut line) {
        Ok(n) if n > 0 => request(&line).and_then(|a| if limit.lock().is_ok_and(|mut l| l.take(Instant::now())) { run(a) } else { Err("too many requests; try again in a minute".into()) }),
        _ => Err("nothing was asked".into()),
    };
    let _ = match said {
        Ok(()) => stream.write_all(b"ok\n"),
        Err(e) => stream.write_all(format!("error: {}\n", e).as_bytes()),
    };
}

/// Serve a socket, giving each accepted address to `run`.
pub fn serve(listener: UnixListener, run: impl Fn(Request) -> Result<(), String> + Send + Sync + 'static) {
    let limit = std::sync::Arc::new(std::sync::Mutex::new(Limit::new()));
    let run = std::sync::Arc::new(run);
    for stream in listener.incoming().flatten() {
        let (limit, run) = (limit.clone(), run.clone());
        std::thread::spawn(move || answer(stream, &limit, &*run));
    }
}

/// `desk open-serve`: the launcher's helper, with the listening socket as standard input. It
/// ends with the program it serves. Opening is `desk xdg-open`, as the user.
pub fn run_server() -> Result<(), String> {
    // SAFETY: the launcher hands over the socket as descriptor 0 and nothing else uses it.
    let listener = unsafe { UnixListener::from(OwnedFd::from_raw_fd(0)) };
    // SAFETY: plain syscalls; the parent is the program this one serves.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        if libc::getppid() == 1 {
            return Ok(());
        }
    }
    serve(listener, |asked| {
        let args: Vec<String> = match asked {
            Request::Open(address) => vec!["xdg-open".into(), address],
            Request::Browser(name, address) => vec![name.into(), address],
        };
        let mut child = std::process::Command::new("/bin/desk")
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        // Reaped without waiting for what it opened.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    });
    Ok(())
}

/// Make the socket at `path` (in the program's `/run`) for the program running as `uid`:`gid`,
/// and start the server as the session's own user (`run_uid`:`run_gid`: for a root session the
/// program runs as nobody, but what it asks is opened in root's session).
/// `runtime` and `home` are the user's own (the helper opens things as the user would).
pub fn start(path: &str, (uid, gid): (u32, u32), (run_uid, run_gid): (u32, u32), runtime: &str, home: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).map_err(|e| format!("{}: {}", path, e))?;
    std::os::unix::fs::chown(path, Some(uid), Some(gid)).map_err(|e| format!("{}: {}", path, e))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    let mut helper = std::process::Command::new("/proc/self/exe");
    helper.arg("open-serve").stdin(std::process::Stdio::from(OwnedFd::from(listener))).env_clear().env("XDG_RUNTIME_DIR", runtime).env("HOME", home).env("PATH", "/bin");
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        helper.pre_exec(move || {
            if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(run_gid) != 0 || libc::setuid(run_uid) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    helper.spawn().map(|_| ()).map_err(|e| format!("open bridge: {}", e))
}

/// The client: `xdg-open ADDRESS` / `desk open-bridge ADDRESS`, inside the sandbox.
pub fn client(args: &[String]) -> Result<(), String> {
    let address = args.iter().find(|a| !a.starts_with('-')).ok_or("usage: xdg-open ADDRESS")?;
    let sock = std::env::var("MOOLUX_OPEN_SOCKET").unwrap_or_else(|_| SOCKET_IN.into());
    if !Path::new(&sock).exists() {
        return Err("xdg-open: this program has no way to ask the desktop to open things".into());
    }
    let mut stream = UnixStream::connect(&sock).map_err(|e| format!("xdg-open: {}", e))?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    stream.write_all(format!("open {}\n", address).as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" => Ok(()),
        other => Err(format!("xdg-open: {}", other.trim_start_matches("error: "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_addresses_are_let_through() {
        assert_eq!(allowed("open https://example.com/a?b=c\n").unwrap(), "https://example.com/a?b=c");
        assert_eq!(allowed("open antigravity://oauth/callback?code=x").unwrap(), "antigravity://oauth/callback?code=x");
        assert!(allowed("open mailto:a@b.c").is_ok());
        for bad in ["open file:///etc/shadow", "open javascript:alert(1)", "open DATA:text/html,x", "open https://a b", "open https://a\u{0}b", "open", "open ", "open nocolon", "open 1http://x", "open -x://y", "open https:", "run https://x", "open ftp://x", "open about:blank"] {
            assert!(allowed(bad).is_err(), "{:?}", bad);
        }
        assert!(allowed(&format!("open https://x/{}", "a".repeat(LONGEST))).is_err());
    }

    #[test]
    fn another_browser_may_be_asked_for_web_pages_only() {
        assert_eq!(request("browser chromium https://example.com/x\n").unwrap(), Request::Browser("chromium", "https://example.com/x".into()));
        assert_eq!(request("open mailto:a@b.c").unwrap(), Request::Open("mailto:a@b.c".into()));
        for bad in ["browser firefox https://x", "browser chromium mailto:a@b.c", "browser chromium file:///etc/passwd", "browser chromium", "browser /bin/sh https://x", "browser chromium https://x --no-sandbox"] {
            assert!(request(bad).is_err(), "{:?}", bad);
        }
    }

    #[test]
    fn a_program_cannot_ask_for_ever() {
        let mut l = Limit::new();
        let t = Instant::now();
        assert!((0..BURST).all(|_| l.take(t)));
        assert!(!l.take(t));
        assert!(l.take(t + WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn the_door_takes_an_address_and_refuses_the_rest() {
        let dir = std::env::temp_dir().join(format!("moolux-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s");
        let listener = UnixListener::bind(&path).unwrap();
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = got.clone();
        std::thread::spawn(move || serve(listener, move |a| { seen.lock().unwrap().push(format!("{:?}", a)); Ok(()) }));
        let ask = |text: &str| -> String {
            let mut s = UnixStream::connect(&path).unwrap();
            s.write_all(text.as_bytes()).unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            r
        };
        assert_eq!(ask("open https://example.com/\n"), "ok\n");
        assert!(ask("open file:///etc/passwd\n").starts_with("error:"));
        assert!(ask("exec /bin/sh\n").starts_with("error:"));
        assert_eq!(*got.lock().unwrap(), ["Open(\"https://example.com/\")"]);
        // The rate limit: six taken in all (refused ones are not counted), so five more.
        for _ in 0..5 {
            assert_eq!(ask("open https://a.example/\n"), "ok\n");
        }
        assert!(ask("open https://b.example/\n").contains("too many"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
