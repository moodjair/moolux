//! Software: the add-ons (browsers, programs, developer tools) and what `moolux pkg` offers, to install and remove with
//! a click.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::time::Duration;

use crate::addons;
use crate::admin::{self, as_root};
use crate::app::{App, Press};
use crate::canvas::{glyph_w, Canvas};
use crate::chromium::Browser;
use crate::keys::bytes_for;
use crate::ui::{self, Rect};

const W: i32 = 660;
const H: i32 = 460;
const ROW: i32 = 44;
const LIST: i32 = 44;
const SHOWN: usize = 7;
const FILTERS: [&str; 4] = ["All", "Apps", "CLI packages", "Installed"];

#[derive(Debug, PartialEq)]
struct Package {
    name: String,
    version: String,
    /// "yes", "old" or nothing.
    have: String,
    about: String,
    /// One of the add-ons rather than a `moolux pkg` package: its name for `desk addon`.
    addon: Option<&'static str>,
}

/// The table `moolux pkg list` prints.
fn parse(table: &str) -> Vec<Package> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace().peekable();
            let (name, version) = (words.next()?.to_string(), words.next()?.to_string());
            let have = words.next_if(|w| *w == "yes" || *w == "old").unwrap_or("").to_string();
            Some(Package { name, version, have, about: words.collect::<Vec<_>>().join(" "), addon: None })
        })
        .collect()
}

struct Job {
    /// Package key (`addon` id, `moolux pkg` name, or `"__check__"`).
    key: String,
    name: String,
    rx: mpsc::Receiver<Result<String, String>>,
}

struct QueuedJob {
    key: String,
    name: String,
    action: &'static str,
    args: Vec<String>,
}

fn job_key(p: &Package) -> String {
    p.addon.map(String::from).unwrap_or_else(|| p.name.clone())
}

#[derive(Default)]
pub struct Store {
    packages: Vec<Package>,
    top: usize,
    password: String,
    input: ui::TextInput,
    message: String,
    /// The add-on whose terms were shown; the next click on its Install accepts them.
    asked: Option<&'static str>,
    search: String,
    search_input: ui::TextInput,
    /// Which of `FILTERS`.
    filter: usize,
    /// The keyboard types into the search box, not the password.
    searching: bool,
    bar: ui::Scrollbar,
    grab: Option<i32>,
    glide: ui::Glide,
    since: Option<std::time::Instant>,
    /// Live `(percent, stage)` read from `/run/desk-store.progress`.
    progress: Option<(u32, String)>,
    /// Currently running install/remove/check job.
    active: Option<Job>,
    /// Queued installs/removals executed sequentially so add-on overlays/dpkg never collide.
    queue: VecDeque<QueuedJob>,
}

fn button(row: usize) -> Rect {
    Rect { x: W - 124, y: LIST + row as i32 * ROW + 8, w: 96, h: 26 }
}

/// Beside "Remove", to install an add-on anew over the old one.
fn renew(row: usize) -> Rect {
    Rect { x: W - 228, ..button(row) }
}

/// The add-ons, listed above the packages.
fn offers() -> impl Iterator<Item = Package> {
    let newer = addons::updates();
    addons::all().into_iter().map(move |a| {
        let (version, have) = match (addons::version(a.id), newer.iter().find(|(id, _)| id == a.id)) {
            (Some(v), Some((_, new))) => (format!("{} -> {}", v, new), "old"),
            (Some(v), None) => (v, "yes"),
            (None, _) => (String::new(), ""),
        };
        Package { name: a.name.into(), version, have: have.into(), about: a.about.into(), addon: Some(a.id) }
    })
}

fn search_box() -> Rect {
    Rect { x: 8, y: 10, w: 220, h: 24 }
}

fn filters() -> Vec<Rect> {
    ui::row(236, 10, &FILTERS)
}

/// The places in the list of what the filter and the words searched for leave.
fn shown(packages: &[Package], filter: usize, search: &str) -> Vec<usize> {
    let words = search.to_lowercase();
    (0..packages.len())
        .filter(|&i| {
            let p = &packages[i];
            let kind = match filter {
                1 => p.addon.is_some(),
                2 => p.addon.is_none(),
                3 => !p.have.is_empty(),
                _ => true,
            };
            let text = format!("{} {}", p.name, p.about).to_lowercase();
            kind && words.split_whitespace().all(|w| text.contains(w))
        })
        .collect()
}

fn check_button() -> Rect {
    Rect { x: W - 166, y: H - 67, w: 150, h: 26 }
}

/// Beside "Check for updates": updates everything that has a newer version.
fn upgrade_button() -> Rect {
    Rect { x: check_button().x - 146, w: 140, ..check_button() }
}

/// The places in the list of what is installed and has a newer version.
fn behind(packages: &[Package]) -> Vec<usize> {
    (0..packages.len()).filter(|&i| packages[i].have == "old").collect()
}

fn field() -> Rect {
    Rect { x: 160, y: H - 66, w: 180, h: 24 }
}

impl Store {
    pub fn new() -> Store {
        let mut s = Store { searching: admin::am_root(), ..Store::default() };
        s.reload();
        s
    }

    /// Open with a word already in the search box (`desk store chromium`: the welcome wizard's
    /// "Get a full web browser" lands on the browser, one click from its Install button).
    pub fn searching_for(mut self, word: Option<&str>) -> Store {
        if let Some(word) = word.map(str::trim).filter(|w| !w.is_empty()) {
            self.search = word.chars().take(64).collect();
        }
        self
    }

    fn reload(&mut self) {
        let table = std::process::Command::new("/bin/moolux").args(["pkg", "list"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        self.packages = offers().chain(parse(&table.unwrap_or_default())).collect();
    }

    fn is_running(&self, key: &str) -> bool {
        self.active.as_ref().is_some_and(|j| j.key == key)
    }

    fn is_queued(&self, key: &str) -> bool {
        self.queue.iter().any(|j| j.key == key)
    }

    fn is_busy(&self, key: &str) -> bool {
        self.is_running(key) || self.is_queued(key)
    }

    fn change(&mut self, i: usize, renewing: bool) {
        let Some(p) = self.packages.get(i) else { return };
        let key = job_key(p);
        if self.is_busy(&key) {
            return;
        }
        // The first button removes what is installed, or updates what is behind; the second
        // one is "Reinstall", or "Remove" while there is an update.
        let removing = match p.have.as_str() {
            "yes" => !renewing,
            "old" => p.addon.is_some() && renewing,
            _ => false,
        };
        let action = if removing { "remove" } else { "install" };
        if !admin::am_root() && self.password.is_empty() {
            self.message = "type your password first".into();
            return;
        }
        let args: Vec<String> = match p.addon {
            None => vec!["/bin/moolux".into(), "pkg".into(), action.into(), p.name.clone()],
            Some(id) => {
                let mut args: Vec<String> = vec!["/bin/desk".into(), "addon".into(), action.into(), id.into()];
                if action == "install" {
                    if id == "chromium" {
                        match addons::source() {
                            Some(from) => args.push(from),
                            None => {
                                self.message = "put moolux-chromium.tar.gz in ~/Downloads or on a USB stick".into();
                                return;
                            }
                        }
                    } else if !matches!(id, "claude" | "agy" | "devtools" | "uv" | "cloudflared" | "opencode") && !Browser::Chromium.installed() {
                        self.message = "install Chromium first: this runs on its libraries".into();
                        return;
                    }
                    let terms = addons::all().into_iter().find(|a| a.id == id).and_then(|a| a.terms);
                    if let Some(terms) = terms.filter(|_| p.have.is_empty() && self.asked != Some(id)) {
                        self.asked = Some(id);
                        self.message = format!("Terms: {}. Click again to accept and download", terms);
                        return;
                    }
                }
                args
            }
        };
        self.asked = None;
        let name = p.name.clone();
        self.enqueue(QueuedJob { key, name: name.clone(), action, args });
    }

    /// One click: every installed program and add-on that has a newer version is queued.
    fn upgrade_all(&mut self) {
        let rows = behind(&self.packages);
        if rows.is_empty() {
            self.message = "everything is up to date (use Check for updates to ask again)".into();
            return;
        }
        for i in rows {
            self.change(i, false);
        }
    }

    fn check(&mut self) {
        if self.is_busy("__check__") {
            return;
        }
        if !admin::am_root() && self.password.is_empty() {
            self.message = "type your password first".into();
            return;
        }
        self.enqueue(QueuedJob {
            key: "__check__".into(),
            name: "updates".into(),
            action: "check",
            args: ["/bin/desk", "addon", "check"].map(String::from).to_vec(),
        });
    }

    /// Queue a root command and start it immediately if nothing else is running.
    fn enqueue(&mut self, job: QueuedJob) {
        if self.active.is_none() {
            self.start_job(job);
        } else {
            let name = job.name.clone();
            self.queue.push_back(job);
            let running = self.active.as_ref().map(|j| j.name.as_str()).unwrap_or("");
            self.message = format!("queued {} (working on {}, {} in queue)", name, running, self.queue.len());
        }
    }

    fn start_job(&mut self, job: QueuedJob) {
        let password = self.password.clone();
        let (send, rx) = mpsc::channel();
        let args = job.args;
        std::thread::spawn(move || {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let _ = send.send(as_root(&password, &args, ""));
        });
        self.message = if job.action == "check" {
            "asking the publishers for newer versions...".into()
        } else if self.queue.is_empty() {
            format!("{} {}... this can take several minutes", if job.action == "install" { "installing" } else { "removing" }, job.name)
        } else {
            format!("{} {}... ({} more in queue)", if job.action == "install" { "installing" } else { "removing" }, job.name, self.queue.len())
        };
        self.active = Some(Job { key: job.key, name: job.name, rx });
        self.since = Some(std::time::Instant::now());
    }

    fn shown(&self) -> Vec<usize> {
        shown(&self.packages, self.filter, &self.search)
    }

    fn scroll_to(&mut self, top: i64) {
        let most = self.shown().len().saturating_sub(SHOWN) as i64;
        let top = top.clamp(0, most) as usize;
        self.glide.moved((top as i32 - self.top as i32) * ROW);
        self.top = top;
    }
}

impl App for Store {
    fn size(&self) -> (i32, i32) {
        (W, H)
    }

    fn title(&self) -> String {
        "Software".into()
    }

    fn draw(&mut self, c: &mut Canvas) {
        c.fill(0, 0, W, H, ui::BACK);
        let list = self.shown();
        self.top = self.top.min(list.len().saturating_sub(SHOWN));
        let offset = self.glide.offset();
        // A few rows beyond both ends, for the glide to bring into view; what strays out
        // of the list is painted over afterwards.
        for at in self.top.saturating_sub(3)..(self.top + SHOWN + 3).min(list.len()) {
            let p = &self.packages[list[at]];
            let row = at as i32 - self.top as i32;
            let y = LIST + row * ROW + offset;
            c.fill(8, y + 2, W - 28, ROW - 4, ui::FIELD);
            c.text(18, y + 6, &format!("{}  {}", p.name, p.version), ui::TEXT);
            let key = job_key(p);
            let running = self.is_running(&key);
            let queued = self.is_queued(&key);
            let busy = running || queued;
            let both = !busy && p.addon.is_some() && !p.have.is_empty();
            let room = if both { W - 262 } else { W - 162 };
            c.text(18, y + 23, &ui::clip(&p.about, (room / glyph_w()) as usize), ui::DIM);
            let slot = |r: Rect| Rect { y: y + 8, ..r };
            if both {
                ui::button(c, slot(renew(0)), if p.have == "old" { "Remove" } else { "Reinstall" }, ui::BUTTON);
            }
            let (label, colour) = if running {
                ("Working...", ui::BUTTON)
            } else if queued {
                ("Queued", ui::BUTTON)
            } else {
                match p.have.as_str() {
                    "yes" => ("Remove", ui::BUTTON),
                    "old" => ("Update", ui::ACCENT),
                    _ => ("Install", ui::ACCENT),
                }
            };
            ui::button(c, slot(button(0)), label, colour);
        }
        let end = LIST + SHOWN as i32 * ROW;
        c.fill(0, 0, W, LIST, ui::BACK);
        c.fill(0, end, W, H - end, ui::BACK);
        if list.is_empty() {
            c.text(20, LIST + 12, if self.packages.is_empty() { "No packages listed" } else { "Nothing matches" }, ui::DIM);
        }
        let s = search_box();
        c.fill(s.x, s.y, s.w, s.h, ui::FIELD);
        if self.search.is_empty() && !self.searching {
            c.text(s.x + 6, s.y + 4, "Search", ui::DIM);
        }
        self.search_input.draw(c, (s.x + 6, s.y + 4), ((s.w - 12) / glyph_w()) as usize, &self.search, false, self.searching);
        for (i, r) in filters().into_iter().enumerate() {
            ui::button(c, r, FILTERS[i], if i == self.filter { ui::ACCENT } else { ui::BUTTON });
        }
        self.bar = ui::Scrollbar { track: Rect { x: W - 16, y: LIST, w: ui::SCROLL_W, h: end - LIST }, total: list.len(), shown: SHOWN, top: self.top };
        self.bar.draw(c);
        if let (Some(_), Some(since)) = (&self.active, self.since) {
            let track = W - 32;
            c.fill(16, H - 38, track, 6, ui::FIELD);
            if let Some((pct, _)) = &self.progress {
                let fill = (track * (*pct as i32).clamp(0, 100)) / 100;
                c.round(16, H - 38, fill.max(6), 6, 3, ui::ACCENT);
            } else {
                // Indeterminate fallback when the command does not report a percentage.
                let lamp = 140;
                let at = (since.elapsed().as_millis() as i32 / 4) % (2 * (track - lamp));
                c.round(16 + at.min(2 * (track - lamp) - at), H - 38, lamp, 6, 3, ui::ACCENT);
            }
        }
        if !admin::am_root() {
            let f = field();
            c.text(16, f.y + 4, "Your password", ui::TEXT);
            c.fill(f.x, f.y, f.w, f.h, ui::FIELD);
            let room = ((f.w - 12) / glyph_w()).max(1) as usize;
            self.input.draw(c, (f.x + 6, f.y + 4), room, &self.password, true, !self.searching);
        }
        let old = behind(&self.packages).len();
        if old > 0 {
            ui::button(c, upgrade_button(), &format!("Upgrade all ({})", old), ui::ACCENT);
        }
        ui::button(c, check_button(), if self.is_busy("__check__") { "Checking..." } else { "Check for updates" }, ui::BUTTON);
        c.text(16, H - 28, &ui::clip(&self.message, ((W - 24) / glyph_w()) as usize), ui::NOTE);
    }

    fn key(&mut self, p: Press) {
        let bytes = bytes_for(p.code, p.mods, p.locked, false);
        if self.searching {
            let before = self.search.clone();
            self.search_input.key(&mut self.search, &bytes, p.mods & 4 != 0, 64);
            if before != self.search {
                (self.top, self.glide) = (0, Default::default());
            }
        } else {
            self.input.key(&mut self.password, &bytes, p.mods & 4 != 0, 128);
        }
    }

    fn click(&mut self, x: i32, y: i32, _: bool) {
        if let Some(grab) = self.bar.press(x, y) {
            self.grab = Some(grab);
            return self.scroll_to(self.bar.top_at(y, grab) as i64);
        }
        let s = search_box();
        if s.has(x, y) {
            self.searching = true;
            self.search_input.click(x - s.x - 6, ((s.w - 12) / glyph_w()) as usize, &self.search, false);
            return;
        }
        if let Some(i) = filters().iter().position(|r| r.has(x, y)) {
            (self.filter, self.top, self.glide) = (i, 0, Default::default());
            return;
        }
        let f = field();
        if !admin::am_root() && f.has(x, y) {
            self.searching = false;
            let room = ((f.w - 12) / glyph_w()).max(1) as usize;
            self.input.click(x - f.x - 6, room, &self.password, true);
            return;
        }
        let list = self.shown();
        let at = |row: usize| list.get(self.top + row).copied();
        if check_button().has(x, y) {
            self.check();
        } else if upgrade_button().has(x, y) && !behind(&self.packages).is_empty() {
            self.upgrade_all();
        } else if let Some(i) = (0..SHOWN).find(|&r| button(r).has(x, y)).and_then(at) {
            self.change(i, false);
        } else if let Some(i) = (0..SHOWN).find(|&r| renew(r).has(x, y)).and_then(at) {
            if self.packages.get(i).is_some_and(|p| p.addon.is_some() && !p.have.is_empty()) {
                self.change(i, true);
            }
        }
    }

    fn scroll(&mut self, steps: i32) {
        self.scroll_to(self.top as i64 + steps as i64);
    }

    fn motion(&mut self, _: i32, y: i32) {
        if let Some(grab) = self.grab {
            self.scroll_to(self.bar.top_at(y, grab) as i64);
        }
    }

    fn release(&mut self, _: i32, _: i32) {
        self.grab = None;
    }

    fn tick(&self) -> Option<Duration> {
        if self.glide.active() {
            Some(Duration::from_millis(16))
        } else {
            self.active.is_some().then(|| Duration::from_millis(50))
        }
    }

    fn ready(&mut self) -> bool {
        let moving = self.glide.step() || self.active.is_some();
        if self.active.is_some() {
            let next = std::fs::read_to_string("/run/desk-store.progress")
                .ok()
                .and_then(|t| {
                    let (pct, stage) = t.trim().split_once(' ')?;
                    Some((pct.parse::<u32>().ok()?.min(100), stage.trim().to_string()))
                });
            if next != self.progress {
                if let Some((pct, stage)) = &next {
                    self.message = format!("{}%  {}", pct, stage);
                }
                self.progress = next;
            }
        }
        let finished = match &self.active {
            Some(job) => match job.rx.try_recv() {
                Ok(res) => Some(res),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("task stopped unexpectedly".into())),
            },
            None => None,
        };
        let Some(res) = finished else { return moving };
        self.active = None;
        self.progress = None;
        self.reload();
        let text = res.unwrap_or_else(|e| e);
        if let Some(next) = self.queue.pop_front() {
            self.start_job(next);
            self.message = format!("{} | {}", text, self.message);
        } else {
            self.since = None;
            self.message = text;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_words_narrow_the_list() {
        let mut all = parse("H\nrg 1.0 yes search text\nfd 2.1 find files\n");
        all.push(Package { name: "VLC".into(), version: String::new(), have: String::new(), about: "plays videos".into(), addon: Some("vlc") });
        assert_eq!(shown(&all, 0, ""), [0, 1, 2]);
        assert_eq!((shown(&all, 1, ""), shown(&all, 2, ""), shown(&all, 3, "")), (vec![2], vec![0, 1], vec![0]));
        assert_eq!(shown(&all, 0, "vid PLAY"), [2]);
        assert!(shown(&all, 2, "vlc").is_empty());
    }

    #[test]
    fn what_is_behind_is_found_and_its_button_does_not_cover_another() {
        let all = parse("H\nrg 1.0 yes search text\nfd 2.2 old find files\nbat 1.0 old cat\njq 1.8 cat json\n");
        assert_eq!(behind(&all), [1, 2]);
        let (a, b) = (upgrade_button(), check_button());
        assert!(a.x + a.w <= b.x && a.y == b.y, "the two buttons sit side by side");
        // And neither overlaps the password field on the left.
        assert!(field().x + field().w <= a.x);
    }

    #[test]
    fn it_can_open_with_a_word_already_searched_for() {
        let mut s = Store::default();
        s.packages = vec![
            Package { name: "Chromium".into(), version: String::new(), have: String::new(), about: "web browser".into(), addon: Some("chromium") },
            Package { name: "VLC".into(), version: String::new(), have: String::new(), about: "plays videos".into(), addon: Some("vlc") },
        ];
        let s = s.searching_for(Some("  chromium "));
        assert_eq!(s.search, "chromium");
        assert_eq!(s.shown(), [0], "only the browser is listed");
        assert_eq!(Store::default().searching_for(None).search, "");
        assert_eq!(Store::default().searching_for(Some("   ")).search, "");
    }

    #[test]
    fn table() {
        let t = "NAME       VERSION   HAVE ABOUT\nrg         1.0       yes  search text\nfd         2.1            find files\n";
        let p = parse(t);
        assert_eq!((p[0].have.as_str(), p[0].about.as_str()), ("yes", "search text"));
        assert_eq!((p[1].name.as_str(), p[1].have.as_str(), p[1].about.as_str()), ("fd", "", "find files"));
    }
}
