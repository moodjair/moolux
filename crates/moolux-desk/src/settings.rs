//! Settings: the system at a glance, time zone, background, network, Bluetooth, accounts
//! and power.

use std::fs;
use std::process::{Command, Stdio};

use crate::admin::{self, as_root};
use crate::app::{App, Press};
use crate::dialog::{Dialog, Outcome};
use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::keys::bytes_for;
use crate::ui::{self, Rect};
use crate::ipc;
use crate::light;
use crate::wallpaper;
use moolux_desk::print;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

const W: i32 = 660;
const H: i32 = 480;
const SIDE: i32 = 130;
const LEFT: i32 = SIDE + 16;
/// Which preset the firewall file holds: "home" (SSH and mDNS only), "public" (nothing
/// open) or neither. No file: the firewall is off.
fn firewall_profile(conf: &Option<String>) -> Option<&'static str> {
    let mut ports: Vec<&str> = conf.as_deref()?.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).filter_map(|l| l.strip_prefix("allow ")).collect();
    ports.sort_unstable();
    match ports.as_slice() {
        [] => Some("public"),
        ["22/tcp", "5353/udp"] => Some("home"),
        _ => None,
    }
}

/// The charge limit the `moolux power` output tells of ("BAT0: 85% (Charging, limit 80%)").
fn battery_limit(lines: &[String]) -> Option<u8> {
    lines.iter().find_map(|l| l.split("limit ").nth(1)?.split('%').next()?.trim().parse().ok())
}

/// One line for each radio the keys or the firmware switched off, as `rfkill` has it.
fn rfkill_lines(root: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let read = |f: &str| fs::read_to_string(e.path().join(f)).ok().map(|t| t.trim() == "1");
            let kind = fs::read_to_string(e.path().join("type")).ok()?.trim().to_string();
            let (soft, hard) = (read("soft")?, read("hard")?);
            (soft || hard).then(|| format!("{} is off ({})", kind, if hard { "switch on the computer" } else { "blocked by software" }))
        })
        .collect();
    v.sort();
    v
}

/// The programs that can be set to start at login: the name for `desk`, and what the list calls it.
pub const STARTUP: [(&str, &str); 7] = [("term", "Terminal"), ("files", "Files"), ("browser", "Browser"), ("edit", "Text Editor"), ("calc", "Calculator"), ("tasks", "Task Manager"), ("chromium", "Chromium")];

/// The programs a `startup=` setting names (comma separated), the known ones only, once each.
pub fn startup_list(value: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for name in value.split(',').map(str::trim) {
        if let Some((n, _)) = STARTUP.iter().find(|(n, _)| *n == name) {
            if !out.contains(n) {
                out.push(n);
            }
        }
    }
    out
}

/// The same with `name` switched on or off.
pub fn startup_toggled(value: &str, name: &str) -> String {
    let mut list = startup_list(value);
    match list.iter().position(|n| *n == name) {
        Some(i) => {
            list.remove(i);
        }
        None => {
            if let Some((n, _)) = STARTUP.iter().find(|(n, _)| *n == name) {
                list.push(n);
            }
        }
    }
    list.join(",")
}

const PAGES: [&str; 21] = ["About", "Time", "Appearance", "Screen", "Network", "Bluetooth", "Sound", "Users", "Timers", "Print & Scan", "Update", "Backup", "Power", "Battery", "Remote", "Web", "Touchpad", "Startup", "Shortcuts", "Web Apps", "App Access"];
/// For everybody; each user's own choice is in `~/.desk.conf`.
pub const CONFIG: &str = "/etc/desk.conf";
pub const BACKGROUNDS: [(&str, u32); 5] = [("Mint", 0x1f2b24), ("Blue", 0x1d2b3a), ("Purple", 0x2c2140), ("Grey", 0x2a2a2a), ("Red", 0x3a1d22)];

/// The text fields, by number.
const MINE: usize = 0;
const ADDRESS: usize = 1;
const GATEWAY: usize = 2;
const DNS: usize = 3;
const NEW_NAME: usize = 4;
const NEW_PASS: usize = 5;
const CHANGE: usize = 6;
const CHANGE_AGAIN: usize = 7;
const SOURCE: usize = 8;
const FILE: usize = 9;
const TIMER_NAME: usize = 10;
const TIMER_WHEN: usize = 11;
const TIMER_COMMAND: usize = 12;
const PRINTER_NAME: usize = 13;
const PRINTER_ADDRESS: usize = 14;
const AB_TARGET: usize = 15;
const AB_TIME: usize = 16;
const AB_KEEP: usize = 17;
const UPD_SOURCE: usize = 18;
const VPN_FILE: usize = 19;
const SC_KEYS: usize = 20;
const SC_ACTION: usize = 21;
const WA_NAME: usize = 22;
const WA_URL: usize = 23;
const FIELDS: usize = 24;
/// Written by `moolux update apply`: `phase percent text`.
const UPDATE_PROGRESS: &str = "/run/moolux/update.progress";

/// Change one `key=value` of the user's settings, keeping the others.
pub fn save_setting(key: &str, value: &str) -> Result<(), String> {
    let path = format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default());
    let old = fs::read_to_string(&path).unwrap_or_default();
    let mut text: String = old.lines().filter(|l| l.split_once('=').is_none_or(|p| p.0 != key)).map(|l| format!("{}\n", l)).collect();
    text += &format!("{}={}\n", key, value);
    fs::write(&path, text).map_err(|e| e.to_string())
}

/// One of the user's settings, empty when not set.
fn read_setting(key: &str) -> Option<String> {
    let text = fs::read_to_string(format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())).ok()?;
    text.lines().find_map(|l| l.split_once('=').filter(|p| p.0 == key).map(|p| p.1.to_string()))
}

/// Make a picture file the desktop's background; says what happened.
pub fn set_background(path: &std::path::Path) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    match path.to_str().filter(|p| !p.contains('\n')) {
        Some(p) => save_setting("background", p).map_or_else(|e| e, |()| "set as background".into()),
        None => "this file's name cannot be used".into(),
    }
}

#[derive(Clone, PartialEq)]
enum Do {
    Zone(String),
    Background(&'static str),
    PickPicture,
    Layout(&'static str),
    Pad(&'static str, &'static str),
    LockAfter(u32),
    Mode(String),
    Scale(u32),
    Rotate(u32),
    Keyboard(&'static str),
    Night(light::Schedule),
    Strength(u32),
    Theme(&'static str),
    Accent(&'static str),
    Daylight(&'static str),
    Sound(&'static str),
    /// Choose a device: "output" or "input", and its number in the list (none: auto).
    SoundDevice(&'static str, Option<usize>),
    /// Adjust per-app stream volume on soundd: (id, new_volume, optional muted).
    AppVolume(u64, i64, Option<bool>),
    /// Toggle Wi-Fi Hotspot (AP) on/off via `/bin/wifi hotspot`.
    HotspotToggle,
    Interface(String),
    Dhcp,
    /// Add a ready-made web app, or take it away when it is there.
    WebPreset(usize),
    AppPerm(&'static str, crate::appperms::Perm),
    AddWebApp,
    DropWebApp(String),
    /// Whether the screen recording also records the microphone.
    RecordAudio,
    AddShortcut,
    DropShortcut(usize),
    /// Show a VPN profile as a QR code, for the phone's WireGuard app.
    VpnQr(String),
    /// The keyboard's light, in percent.
    KeyboardLight(u8),
    /// Start this program at login, or not any more.
    Startup(&'static str),
    /// Stop charging the battery at this percent (80 keeps it healthy, 100 is full).
    Battery(u8),
    /// The firewall preset: Home (SSH and mDNS) or Public Wi-Fi (everything blocked).
    Firewall(&'static str),
    Static,
    SetDns,
    Wifi,
    VpnImport,
    /// A profile, and whether it is on now.
    Vpn(String, bool),
    Logs,
    Select(String),
    AdminBox,
    AddUser,
    DeleteUser,
    ChangePassword,
    Update,
    UpdateSave,
    UpdateCheck,
    UpdateInstall,
    UpdateRestart,
    /// Restart into the version in the other slot.
    GoBack,
    Backup,
    Restore,
    AutoWhen(&'static str),
    AutoSameDisk,
    AutoUsb,
    AutoSave,
    AutoNow,
    AutoRestore,
    AutoMakeKey,
    AutoShowKey,
    AutoServerKey,
    AutoTrust,
    Power(&'static str),
    Suspend,
    Profile(&'static str),
    PickTimer(String),
    TimerNow,
    TimerToggle,
    TimerRemove,
    TimerLogs,
    AddTimer,
    Bt(crate::bluetooth::Act),
    PickPrinter(String),
    SearchPrinters,
    /// A found printer, saved in one click under a name made from its own.
    AddFound(String),
    /// The Printers or the Scanners side of the page.
    ScanTab(bool),
    SearchScanners,
    PickScanner(String),
    /// Scan a page into `~/Scans` as "pdf" or "jpg".
    ScanTo(&'static str),
    ScanGray,
    ScanDpi,
    PrinterStatus,
    TestPage,
    DefaultPrinter,
    RemovePrinter,
    AddPrinter,
    /// The remote screen: on, off, disconnect, show the password, a new one.
    Remote(&'static str),
    /// MooLux Web on or off (true = on).
    Web(bool),
}

/// Answers from the network, which take seconds, arrive from threads.
enum PrinterNews {
    Found(Result<Vec<print::mdns::Found>, String>),
    Scanners(Result<Vec<print::scan::Scanner>, String>),
    /// A short message and the lines to show under the list.
    Said(String, Vec<String>),
    /// A message, and the page's own state to read again.
    Reload(String),
    /// The result of a check or an install, for the Update page.
    Updated(String),
}

/// A name for a found printer that `print add` takes: "HP LaserJet M110w (1A2B)" -> "hp-laserjet-m110w".
/// A new file name in `dir` for a scan: the date and time, and a number if that is taken.
fn scan_file(dir: &str, kind: &str) -> String {
    let stamp = {
        // SAFETY: time and localtime_r only fill what they are given.
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() {
                format!("{}", t)
            } else {
                format!("{:04}{:02}{:02}-{:02}{:02}{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
            }
        }
    };
    let mut file = format!("{}/scan-{}.{}", dir, stamp, kind);
    let mut n = 2;
    while std::path::Path::new(&file).exists() {
        file = format!("{}/scan-{}-{}.{}", dir, stamp, n, kind);
        n += 1;
    }
    file
}

fn printer_name(found: &str) -> String {
    let base = found.split('(').next().unwrap_or(found).trim().to_lowercase();
    let mut out = String::new();
    for c in base.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(32).collect::<String>().trim_end_matches('-').to_string()
}

/// `name`, or `name-2`, `name-3`...: one that is not saved for another address.
fn free_name(conf: &print::conf::Conf, name: &str, uri: &str) -> String {
    let free = |n: &String| conf.uri(n).is_none_or(|u| u == uri);
    std::iter::once(name.to_string()).chain((2..).map(|i| format!("{}-{}", name, i))).find(free).unwrap_or_default()
}

fn printer_report(uri: &str) -> (String, Vec<String>) {
    match print::client::printer_info(uri, &print::user()) {
        Ok(info) => {
            let reasons: Vec<String> = info.reasons().iter().map(|r| print::client::reason_text(r)).collect();
            let mut lines = vec![
                format!("{}: {}{}", info.model(), info.state(), if info.accepting() { "" } else { ", not accepting jobs" }),
                if reasons.is_empty() { "No problems reported.".into() } else { format!("Problems: {}", reasons.join(", ")) },
                format!("Paper: {}", info.media_default().unwrap_or_else(|| "?".into())),
                format!("Colour: {}   Two-sided: {}", if info.color() { "yes" } else { "no" }, if info.duplex() { "yes" } else { "no" }),
            ];
            let supplies = info.supplies();
            if !supplies.is_empty() {
                lines.push(supplies.join(", "));
            }
            ("status read".into(), lines)
        }
        Err(e) => (e, Vec::new()),
    }
}

/// A timed service, as the service manager keeps it (all readable without root).
struct Timer {
    name: String,
    when: String,
    status: String,
    disabled: bool,
}

fn timers() -> Vec<Timer> {
    let mut out: Vec<Timer> = fs::read_dir("/etc/services")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().strip_suffix(".conf")?.to_string();
            let conf = fs::read_to_string(e.path()).ok()?;
            let when = conf.lines().find_map(|l| l.strip_prefix("schedule "))?.trim().to_string();
            let status = fs::read_to_string(format!("/run/services/{}.status", name)).unwrap_or_default().trim().to_string();
            let disabled = fs::metadata(format!("/etc/services/{}.disabled", name)).is_ok();
            Some(Timer { name, when, status, disabled })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `every 30m`, `at 02:00,14:30` or `cron */5 * * * *` as `service add` options.
fn when_options(text: &str) -> Option<(String, String)> {
    let (kind, rest) = text.trim().split_once(char::is_whitespace)?;
    matches!(kind, "every" | "at" | "cron").then(|| (format!("--{}", kind), rest.trim().to_string()))
}

enum Widget {
    Text(String),
    Button(String, Do, u32),
    Field(usize, bool),
    /// The brightness slider, at this percentage.
    Slider(u32),
    /// A theme as a small picture, by its name and label; whether it is the chosen one.
    Theme(&'static str, &'static str, bool),
}

/// Where the brightness and night light controls are, right of the desktop colours.
const LIGHT_X: i32 = LEFT + 276;
const LIGHT_W: i32 = W - 16 - LIGHT_X;
/// The night light's strengths offered, in percent.
const STRENGTHS: [(&str, u32); 3] = [("Low", 25), ("Medium", light::STRENGTH), ("Strong", 75)];

#[derive(Default)]
pub struct Settings {
    page: usize,
    lines: Vec<String>,
    zones: Vec<String>,
    scroll: usize,
    message: String,
    fields: [String; FIELDS],
    /// The caret of the field that has the keyboard.
    input: ui::TextInput,
    focus: Option<usize>,
    interfaces: Vec<String>,
    interface: String,
    selected: String,
    /// `~/.desk.conf`, as the Touchpad page shows it.
    pad: String,
    /// The `startup=` setting: the programs that open at login.
    startup: String,
    /// The user's own shortcuts.
    shortcuts: Vec<crate::shortcuts::Shortcut>,
    /// The web apps: name and address.
    webapps: Vec<(String, String)>,
    /// The programs of the catalog that are installed, with what each may use.
    app_perms: Vec<(&'static str, &'static str, crate::appperms::Permissions)>,
    new_admin: bool,
    /// A dangerous button pressed once.
    armed: Option<String>,
    timer: String,
    /// The screen's brightness in percent, when it has a backlight; the slider is held.
    brightness: Option<u32>,
    sliding: bool,
    night: Option<light::Schedule>,
    strength: u32,
    /// The Printers page: what the network answered, the chosen printer (by address),
    /// what to show about it, and the channel threads report on.
    found: Vec<print::mdns::Found>,
    printer: String,
    printer_lines: Vec<String>,
    /// The Sound page's devices, as `sound` lists them.
    outputs: Vec<String>,
    inputs: Vec<String>,
    /// Active per-app audio streams reported by `sound streams`.
    streams: Vec<moolux_sound::daemon::StreamInfo>,
    /// Whether Wi-Fi Hotspot (AP) is enabled in `/etc/wifi-hotspot.conf`.
    hotspot_on: bool,
    searching: bool,
    /// The Scanners side of the Print & Scan page: what answered, the chosen one (its address),
    /// colour or grey, and the resolution.
    scan_tab: bool,
    scanners: Vec<print::scan::Scanner>,
    scanner: String,
    scan_gray: bool,
    scan_dpi: u32,
    finding_scanners: bool,
    news: Option<(Sender<PrinterNews>, Receiver<PrinterNews>)>,
    waiting: usize,
    bt: crate::bluetooth::Page,
    /// The remote screen's password, once asked for.
    shown: String,
    /// The file chooser for a background picture, while open.
    picker: Option<Dialog>,
    /// `classic` (also when unset) or `modern`.
    layout: String,
    /// The Backup page: the schedule chosen (off, daily, weekly) and whether a backup on
    /// the same disk as the data is accepted.
    auto_when: String,
    auto_same: bool,
    /// The Update page: what the last check found, and the install's progress file.
    update_note: String,
    progress: String,
}

/// `phase percent text` as two lines: a bar and the text.
fn progress_lines(line: &str) -> Vec<String> {
    let mut p = line.trim().splitn(3, ' ');
    let (phase, percent, text) = (p.next().unwrap_or(""), p.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(100), p.next().unwrap_or(""));
    if phase.is_empty() {
        return Vec::new();
    }
    match phase {
        "done" | "failed" => vec![format!("{}: {}", if phase == "done" { "Ready" } else { "Failed" }, text)],
        _ => vec![format!("{} [{}{}] {}%", phase, "#".repeat(percent / 5), "-".repeat(20 - percent / 5), percent), text.to_string()],
    }
}

fn side(i: usize) -> Rect {
    Rect { x: 8, y: 4 + i as i32 * 22, w: SIDE - 16, h: 20 }
}

/// The version in the other slot, which `moolux rollback` returns to: its slot, and a name
/// with the day it was built, as two builds may have the same version.
fn previous() -> Option<(String, String)> {
    name_previous(&fs::read_to_string("/run/moolux/previous").ok()?)
}

fn name_previous(line: &str) -> Option<(String, String)> {
    let mut words = line.split_whitespace();
    let (slot, version, serial) = (words.next()?, words.next()?, words.next()?);
    let part = |from: usize, to: usize| serial.get(from..to);
    let name = match (part(0, 4), part(4, 6), part(6, 8), part(8, 10), part(10, 12)) {
        (Some(y), Some(m), Some(d), Some(h), Some(min)) if version != "?" => format!("{} of {}-{}-{} {}:{} UTC", version, y, m, d, h, min),
        _ => "the version before".into(),
    };
    Some((slot.into(), name))
}

/// A theme to choose: a little desktop window in its colours, and its name under it.
fn draw_theme(c: &mut Canvas, r: Rect, name: &str, label: &str, on: bool) {
    ui::spot(r, ui::Cursor::Hand);
    c.round(r.x, r.y, r.w, r.h - 20, 6, if on { ui::ACCENT } else { ui::BORDER });
    let accent = read_setting("accent").unwrap_or_default();
    // "Auto" is half of each.
    let parts = if name == "auto" { vec![("light", 0, r.w / 2), ("dark", r.w / 2, r.w)] } else { vec![(name, 0, r.w)] };
    for (theme, from, to) in parts {
        crate::theme::as_is(|| {
            let mut fill = |x: i32, y: i32, w: i32, h: i32, colour: u32| {
                let (x0, x1) = (x.max(from), (x + w).min(to));
                if x0 < x1 {
                    c.fill(r.x + x0, r.y + y, x1 - x0, h, crate::theme::preview(theme, &accent, colour));
                }
            };
            let h = r.h - 24;
            fill(2, 2, r.w - 4, h, ui::BACK);
            fill(2, 2, r.w - 4, 11, 0x2b2b2b);
            fill(r.w - 12, 5, 5, 5, ui::ACCENT);
            fill(2, 13, 26, h - 11, ui::BAR);
            for k in 0..3 {
                fill(6, 19 + k * 9, 18, 4, if k == 0 { ui::ACCENT } else { ui::BUTTON });
            }
            fill(36, 19, 52, 3, ui::TEXT);
            fill(36, 26, 40, 3, ui::DIM);
            fill(36, 34, r.w - 46, 8, ui::FIELD);
            fill(36, 47, 28, 9, ui::ACCENT);
            fill(68, 47, 28, 9, ui::BUTTON);
        });
    }
    let text = if on { format!("{} *", label) } else { label.to_string() };
    c.text(r.x + (r.w - crate::canvas::text_width(&text)) / 2, r.y + r.h - 17, &text, if on { ui::TEXT } else { ui::DIM });
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned())
        .unwrap_or_else(|e| e.to_string())
}

/// A line of `sound output`: whether it is the chosen one, its number (none for "auto")
/// and its name.
fn device_line(line: &str) -> Option<(bool, Option<usize>, String)> {
    let chosen = line.starts_with('*');
    let rest = line.get(2..)?.trim();
    if rest == "auto" {
        return Some((chosen, None, "Automatic".into()));
    }
    let (number, name) = rest.split_once(' ')?;
    Some((chosen, Some(number.parse().ok()?), name.to_string()))
}

/// Move the mark to the line of number `which`.
fn mark(lines: &mut [String], which: Option<usize>) {
    for line in lines {
        let Some((_, number, _)) = device_line(line) else { continue };
        line.replace_range(..1, if number == which { "*" } else { " " });
    }
}

impl Settings {
    pub fn new(page: Option<&str>) -> Settings {
        let mut s = Settings::default();
        s.show(PAGES.iter().position(|&p| Some(p) == page).unwrap_or(0));
        s
    }

    /// The installed programs of the catalog and their permissions.
    fn load_app_perms(&mut self) {
        let home = std::env::var("HOME").unwrap_or_default();
        self.app_perms = crate::apps::APPS.iter().filter(|a| crate::addons::version(a.id).is_some()).map(|a| (a.id, a.name, crate::appperms::load(&home, a.id))).collect();
    }

    fn show(&mut self, page: usize) {
        (self.page, self.scroll, self.armed, self.focus) = (page, 0, None, None);
        self.message.clear();
        for f in &mut self.fields {
            f.clear();
        }
        self.shown.clear();
        self.reload();
    }

    fn reload(&mut self) {
        self.lines = match PAGES[self.page] {
            "About" => {
                let read = |p: &str| fs::read_to_string(p).unwrap_or_default().trim().to_string();
                let memory = read("/proc/meminfo");
                let mem = |key: &str| memory.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) / 1024;
                let cpus = read("/proc/cpuinfo");
                vec![
                    "MooLux desktop".into(),
                    String::new(),
                    format!("Computer name : {}", read("/proc/sys/kernel/hostname")),
                    format!("Logged in as  : {}", admin::me()),
                    format!("Kernel        : {}", read("/proc/sys/kernel/osrelease")),
                    format!("Processor     : {}", cpus.lines().find_map(|l| l.strip_prefix("model name")?.split_once(':')).map_or("?", |(_, v)| v.trim())),
                    format!("Memory        : {} MB, {} MB free", mem("MemTotal:"), mem("MemAvailable:")),
                    format!("Storage       : {}", if read("/proc/mounts").contains(" /persist ") { "changes are kept" } else { "RAM only, lost at reboot" }),
                ]
            }
            "Time" => {
                self.zones = output("/bin/timezone", &["list"]).lines().filter_map(|l| l.split_whitespace().next().map(String::from)).collect();
                vec![format!("Zone: {}   Now: {}", output("/bin/timezone", &[]).trim(), output("/bin/date", &["+%H:%M"]).trim())]
            }
            "Network" => {
                self.interfaces = fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != "lo").collect();
                self.interfaces.sort();
                if !self.interfaces.contains(&self.interface) {
                    self.interface = self.interfaces.first().cloned().unwrap_or_default();
                }
                if self.fields[DNS].is_empty() {
                    self.fields[DNS] = fs::read_to_string("/etc/resolv.conf").unwrap_or_default().lines().filter_map(|l| l.strip_prefix("nameserver ")).collect::<Vec<_>>().join(" ");
                }
                self.hotspot_on = output("/bin/wifi", &["hotspot", "status"]).contains("enabled=yes");
                output("/bin/ip", &["-br", "addr"]).lines().map(String::from).collect()
            }
            "Web" => output("/bin/moolux-web", &["status"]).lines().map(String::from).collect(),
            "Update" => {
                if self.fields[UPD_SOURCE].is_empty() {
                    let conf = fs::read_to_string("/etc/update.conf").unwrap_or_default();
                    self.fields[UPD_SOURCE] = conf.lines().find_map(|l| l.strip_prefix("source=")).unwrap_or("off").trim().to_string();
                }
                self.progress = fs::read_to_string(UPDATE_PROGRESS).unwrap_or_default();
                let read = |p: &str| fs::read_to_string(p).unwrap_or_default().trim().to_string();
                let release = read("/usr/lib/moolux/release");
                let value = |key: &str| release.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("?").to_string();
                let slot = read("/proc/cmdline").split_whitespace().find_map(|w| w.strip_prefix("moolux.slot=")).unwrap_or("?").to_string();
                let last = read("/var/log/update.log").lines().last().unwrap_or("none yet").to_string();
                vec![format!("Running {} (build {}), slot {}", value("version"), value("serial"), slot), format!("Last: {}", last)]
            }
            "Backup" => {
                if self.fields[AB_TARGET].is_empty() {
                    let conf = fs::read_to_string("/etc/backup.conf").unwrap_or_default();
                    let value = |key: &str| conf.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().to_string());
                    self.fields[AB_TARGET] = value("target").unwrap_or_else(|| "usb".into());
                    self.fields[AB_TIME] = value("time").unwrap_or_else(|| "02:00".into());
                    self.fields[AB_KEEP] = value("keep").unwrap_or_else(|| "7".into());
                    self.auto_when = value("schedule").unwrap_or_else(|| "off".into());
                    self.auto_same = value("same-disk").as_deref() == Some("yes");
                }
                if self.fields[FILE].is_empty() {
                    // A plugged in stick is the natural place.
                    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
                    let place = mounts.lines().filter_map(|l| l.split_whitespace().nth(1)).find(|p| p.starts_with("/media/")).unwrap_or("/data");
                    self.fields[FILE] = format!("{}/moolux-backup.tar.gz", place);
                }
                // Where it goes, how many there are, how the last one went.
                output("/bin/moolux", &["autobackup", "status"]).lines().map(String::from).collect()
            }
            "Sound" => {
                let to = moolux_sound::bluetooth::device().map_or_else(|| "the speakers".into(), |name| format!("{} (Bluetooth)", name));
                let list = |kind: &str| output("/bin/sound", &[kind]).lines().map(String::from).collect();
                (self.outputs, self.inputs) = (list("output"), list("input"));
                self.streams = moolux_sound::daemon::parse_list(&output("/bin/sound", &["streams"]));
                vec![format!("Volume: {}", output("/bin/sound", &["volume"]).trim()), format!("Sound goes to {}", to)]
            }
            "Power" => output("/bin/moolux", &["power"]).lines().map(str::to_string).collect(),
            "Startup" => {
                self.startup = read_setting("startup").unwrap_or_default();
                Vec::new()
            }
            "Web Apps" => {
                self.webapps = crate::webapps::load(&std::env::var("HOME").unwrap_or_default());
                Vec::new()
            }
            "App Access" => {
                self.load_app_perms();
                Vec::new()
            }
            "Shortcuts" => {
                self.shortcuts = crate::shortcuts::parse(&read_setting("shortcuts").unwrap_or_default());
                Vec::new()
            }
            "Touchpad" | "Battery" => {
                self.pad = fs::read_to_string(format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())).unwrap_or_default();
                Vec::new()
            }
            "Screen" => {
                // Reading the backlight needs no rights; the desktop writes it.
                self.brightness = light::Backlight::find(std::path::Path::new(light::BACKLIGHTS)).and_then(|b| b.percent());
                let config = fs::read_to_string(format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())).unwrap_or_default();
                let value = |key: &str| config.lines().find_map(|l| l.strip_prefix(key).map(str::to_string)).unwrap_or_default();
                self.night = Some(light::Schedule::parse(&value("nightlight=")));
                self.strength = value("nightlight-strength=").trim().parse().unwrap_or(light::STRENGTH);
                Vec::new()
            }
            "Appearance" => {
                self.layout = read_setting("layout").unwrap_or_default();
                Vec::new()
            }
            "Print & Scan" => {
                if self.found.is_empty() && !self.searching {
                    self.search_printers();
                }
                Vec::new()
            }
            "Remote" => {
                // What the desktop says about it (no password in there).
                let status = fs::read_to_string(crate::server::remote::STATUS).unwrap_or_default();
                let get = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("").to_string();
                vec![match get("state").as_str() {
                    "listening" => format!("On: waiting for a viewer at {}", get("address")),
                    "connected" => "On: a viewer is connected".into(),
                    "error" => format!("On, but not working: {}", get("error")),
                    _ => "Off".into(),
                }]
            }
            "Bluetooth" => {
                self.bt.look();
                self.bt.refresh(&self.fields[MINE]);
                Vec::new()
            }
            _ => Vec::new(),
        };
    }

    /// Everything on the page, with its place.
    fn widgets(&self) -> Vec<(Rect, Widget)> {
        let mut out: Vec<(Rect, Widget)> = Vec::new();
        let width = W - LEFT - 16;
        let text = |out: &mut Vec<(Rect, Widget)>, y: i32, t: String| out.push((Rect { x: LEFT, y, w: width, h: GLYPH_H }, Widget::Text(t)));
        let button = |out: &mut Vec<(Rect, Widget)>, x: i32, y: i32, w: i32, label: &str, d: Do, colour: u32| out.push((Rect { x, y, w, h: 24 }, Widget::Button(label.into(), d, colour)));
        let field = |out: &mut Vec<(Rect, Widget)>, y: i32, label: &str, i: usize, secret: bool| {
            out.push((Rect { x: LEFT, y: y + 4, w: 150, h: GLYPH_H }, Widget::Text(label.into())));
            out.push((Rect { x: LEFT + 156, y, w: 250, h: 24 }, Widget::Field(i, secret)));
        };
        let colour = |armed: bool| if armed { ui::WARN } else { ui::BUTTON };
        match PAGES[self.page] {
            "About" => {
                for (i, l) in self.lines.iter().enumerate() {
                    text(&mut out, 16 + i as i32 * 20, l.clone());
                }
                // When something misbehaves, the logs are the first place to look.
                button(&mut out, LEFT, 32 + self.lines.len() as i32 * 20, 180, "Open system logs", Do::Logs, ui::BUTTON);
            }
            "Time" => {
                text(&mut out, 16, self.lines.first().cloned().unwrap_or_default());
                for (i, zone) in self.zones.iter().skip(self.scroll).take(12).enumerate() {
                    button(&mut out, LEFT, 44 + i as i32 * 28, 260, zone, Do::Zone(zone.clone()), ui::BUTTON);
                }
            }
            "Web Apps" => {
                text(&mut out, 12, "Web sites in a window of their own, in the Start Menu (need Chromium)".into());
                for (i, (name, url)) in crate::webapps::PRESETS.into_iter().enumerate() {
                    let on = self.webapps.iter().any(|(n, u)| n == name && u == url);
                    button(&mut out, LEFT + (i as i32 % 3) * 168, 40 + (i as i32 / 3) * 32, 162, &format!("{} {}", if on { "[x]" } else { "[ ]" }, name), Do::WebPreset(i), if on { ui::ACCENT } else { ui::BUTTON });
                }
                let custom: Vec<&(String, String)> = self.webapps.iter().filter(|(n, u)| !crate::webapps::PRESETS.iter().any(|p| p.0 == n && p.1 == u)).take(4).collect();
                for (i, (name, _)) in custom.into_iter().enumerate() {
                    button(&mut out, LEFT + (i as i32 % 3) * 168, 108 + (i as i32 / 3) * 32, 162, &format!("{} (remove)", name), Do::DropWebApp(name.clone()), ui::BUTTON);
                }
                text(&mut out, 190, "Your own".into());
                field(&mut out, 214, "Name", WA_NAME, false);
                field(&mut out, 244, "Address (https://...)", WA_URL, false);
                button(&mut out, LEFT + 156, 278, 180, "Add web app", Do::AddWebApp, ui::ACCENT);
            }
            "App Access" => {
                text(&mut out, 12, "What each installed program may use (it applies when it starts)".into());
                if self.app_perms.is_empty() {
                    text(&mut out, 44, "No program from the Software list is installed.".into());
                }
                for (i, (id, name, p)) in self.app_perms.iter().take(8).enumerate() {
                    let y = 40 + i as i32 * 48;
                    text(&mut out, y, (*name).to_string());
                    for (k, perm) in crate::appperms::ALL.into_iter().enumerate() {
                        let on = p.get(perm);
                        button(&mut out, LEFT + k as i32 * 126, y + 18, 120, &format!("{} {}", if on { "[x]" } else { "[ ]" }, perm.name()), Do::AppPerm(id, perm), if on { ui::ACCENT } else { ui::BUTTON });
                    }
                }
            }
            "Shortcuts" => {
                text(&mut out, 12, "Your own shortcuts (a program such as files, or a command)".into());
                for (i, sc) in self.shortcuts.iter().take(8).enumerate() {
                    button(&mut out, LEFT, 38 + i as i32 * 30, 330, &format!("{}  ->  {}", crate::shortcuts::name(sc), sc.action), Do::DropShortcut(i), ui::BUTTON);
                }
                if !self.shortcuts.is_empty() {
                    text(&mut out, 290, "Click one to remove it.".into());
                }
                field(&mut out, 316, "Keys (Super+B)", SC_KEYS, false);
                field(&mut out, 346, "Program or command", SC_ACTION, false);
                button(&mut out, LEFT + 156, 380, 180, "Add shortcut", Do::AddShortcut, ui::ACCENT);
            }
            "Startup" => {
                text(&mut out, 12, "Programs that open when you log in".into());
                let on = startup_list(&self.startup);
                for (i, (name, label)) in STARTUP.into_iter().enumerate() {
                    let at = on.contains(&name);
                    button(&mut out, LEFT, 40 + i as i32 * 34, 260, &format!("{} {}", if at { "[x]" } else { "[ ]" }, label), Do::Startup(name), if at { ui::ACCENT } else { ui::BUTTON });
                }
            }
            "Battery" => {
                let value = |key: &str| self.pad.lines().find_map(|l| l.split_once('=').filter(|p| p.0 == key).map(|p| p.1));
                let rows: [(&str, &str, &str, &[(&str, &str)]); 3] = [
                    ("Sleep when left alone on the battery", "sleep_idle", "0", &[("Never", "0"), ("10 min", "10"), ("20 min", "20"), ("30 min", "30")]),
                    ("Warn when the battery falls to", "battery_low", "15", &[("10%", "10"), ("15%", "15"), ("20%", "20"), ("30%", "30")]),
                    ("At 5%, unless it is plugged in", "battery_critical_action", "suspend", &[("Sleep", "suspend"), ("Shut down", "shutdown"), ("Only warn", "warn")]),
                ];
                for (i, (label, key, usual, choices)) in rows.into_iter().enumerate() {
                    let y = 16 + i as i32 * 70;
                    text(&mut out, y, label.into());
                    let now = value(key).unwrap_or(usual);
                    for (k, &(name, v)) in choices.iter().enumerate() {
                        button(&mut out, LEFT + k as i32 * 116, y + 24, 108, name, Do::Pad(key, v), if now == v { ui::ACCENT } else { ui::BUTTON });
                    }
                }
                if crate::panel::battery().is_none() {
                    text(&mut out, 240, "This computer has no battery: these settings do nothing.".into());
                }
                text(&mut out, 270, "Sleeping locks the screen first. Nothing happens on the mains.".into());
            }
            "Touchpad" => {
                let value = |key: &str| self.pad.lines().find_map(|l| l.split_once('=').filter(|p| p.0 == key).map(|p| p.1));
                let rows: [(&str, &str, &str, &[(&str, &str)]); 5] = [
                    ("Tap to click (two fingers: right button)", "tap", "on", &[("On", "on"), ("Off", "off")]),
                    ("Scrolling with two fingers", "natural", "off", &[("Natural", "on"), ("Like a wheel", "off")]),
                    ("Ignore the touchpad while typing", "typing", "on", &[("On", "on"), ("Off", "off")]),
                    ("Pointer speed", "pointer_speed", "100", &[("Slow", "60"), ("Normal", "100"), ("Fast", "150"), ("Faster", "220")]),
                    ("Pointer acceleration (a fast sweep goes further)", "pointer_accel", "on", &[("On", "on"), ("Off", "off")]),
                ];
                for (i, (label, key, usual, choices)) in rows.into_iter().enumerate() {
                    let y = 16 + i as i32 * 70;
                    text(&mut out, y, label.into());
                    let now = value(key).unwrap_or(usual);
                    for (k, &(name, v)) in choices.iter().enumerate() {
                        button(&mut out, LEFT + k as i32 * 116, y + 24, 108, name, Do::Pad(key, v), if now == v { ui::ACCENT } else { ui::BUTTON });
                    }
                }
            }
            "Appearance" => {
                let look = |key: &str| read_setting(key).unwrap_or_default();
                let (theme, accent, daylight) = (look("theme"), look("accent"), look("daylight"));
                let pick = |on: bool| if on { ui::ACCENT } else { ui::BUTTON };
                for (i, (name, label)) in crate::theme::THEMES.into_iter().enumerate() {
                    let on = theme == name || i == 0 && !crate::theme::THEMES.iter().any(|t| t.0 == theme);
                    let r = Rect { x: LEFT + (i % 4) as i32 * 126, y: 12 + (i / 4) as i32 * 92, w: 118, h: 86 };
                    out.push((r, Widget::Theme(name, label, on)));
                }
                let chosen = if accent.is_empty() { crate::theme::own_accent(&theme) } else { &accent };
                text(&mut out, 204, "Accent".into());
                for (i, (name, main, _)) in crate::theme::ACCENTS.into_iter().enumerate() {
                    let mut label = name[..1].to_uppercase();
                    label.push_str(&name[1..]);
                    label.push_str(if chosen == name { " *" } else { "" });
                    // One step off: the palette's own accent would be shown as the chosen one.
                    button(&mut out, LEFT + i as i32 * 76, 224, 72, &label, Do::Accent(name), main ^ 1);
                }
                let auto = accent == "auto" || accent.starts_with("auto:");
                button(&mut out, LEFT + 380, 224, 116, "From wallpaper", Do::Accent("auto"), pick(auto));
                text(&mut out, 256, "Auto is light during".into());
                for (i, (label, ..)) in crate::theme::DAYS.into_iter().enumerate() {
                    let on = daylight == label || daylight.is_empty() && i == 1;
                    button(&mut out, LEFT + i as i32 * 126, 276, 118, label, Do::Daylight(label), pick(on));
                }
                text(&mut out, 308, "Desktop background".into());
                let names = std::iter::once(wallpaper::BUILT_IN).chain(BACKGROUNDS.iter().map(|b| b.0));
                let mut next = 0;
                for name in names {
                    button(&mut out, LEFT + (next % 4) * 126, 328 + (next / 4) * 28, 118, name, Do::Background(name), ui::BUTTON);
                    next += 1;
                }
                button(&mut out, LEFT + (next % 4) * 126, 328 + (next / 4) * 28, 118, "Picture...", Do::PickPicture, ui::BUTTON);
                text(&mut out, 390, "Layout".into());
                let modern = self.layout == "modern";
                for (i, (label, name, on)) in [("Classic", "classic", !modern), ("Modern", "modern", modern)].into_iter().enumerate() {
                    button(&mut out, LEFT + i as i32 * 126, 410, 118, label, Do::Layout(name), pick(on));
                }
                out.push((Rect { x: LEFT + 252, y: 390, w: 244, h: GLYPH_H }, Widget::Text("Animations".into())));
                let still = look("animations").trim() == "off";
                for (i, (label, value, on)) in [("On", "on", !still), ("Off", "off", still)].into_iter().enumerate() {
                    button(&mut out, LEFT + 252 + i as i32 * 126, 410, 118, label, Do::Pad("animations", value), pick(on));
                }
            }
            "Screen" => {
                text(&mut out, 16, "Lock the screen when left alone for".into());
                for (i, (label, minutes)) in [("never", 0), ("5 min", 5), ("10 min", 10), ("30 min", 30)].into_iter().enumerate() {
                    button(&mut out, LEFT + i as i32 * 66, 38, 62, label, Do::LockAfter(minutes), ui::BUTTON);
                }
                text(&mut out, 78, "Turned".into());
                for (i, (label, n)) in [("0°", 0), ("90°", 90), ("180°", 180), ("270°", 270)].into_iter().enumerate() {
                    button(&mut out, LEFT + i as i32 * 66, 98, 62, label, Do::Rotate(n), ui::BUTTON);
                }
                text(&mut out, 190, "Size of everything (large sizes need room)".into());
                for (i, (label, n)) in [("100%", 100), ("125%", 125), ("150%", 150), ("175%", 175), ("200%", 200)].into_iter().enumerate() {
                    button(&mut out, LEFT + i as i32 * 66, 210, 62, label, Do::Scale(n), ui::BUTTON);
                }
                text(&mut out, 250, "Resolution".into());
                let modes = fs::read_to_string("/run/desk/modes").unwrap_or_default();
                for (i, size) in modes.lines().take(8).enumerate() {
                    button(&mut out, LEFT + (i % 4) as i32 * 126, 270 + (i / 4) as i32 * 28, 118, size, Do::Mode(size.into()), ui::BUTTON);
                }
                text(&mut out, 342, "Keyboard".into());
                for (i, name) in crate::keys::LAYOUTS.into_iter().enumerate() {
                    button(&mut out, LEFT + i as i32 * 96, 362, 90, name, Do::Keyboard(name), ui::BUTTON);
                }
                // Only a screen with a backlight (a laptop's, mostly) can be dimmed.
                let at = |x: i32, y: i32, w: i32| Rect { x, y, w, h: GLYPH_H };
                if let Some(percent) = self.brightness {
                    out.push((at(LIGHT_X, 16, LIGHT_W), Widget::Text(format!("Brightness  {}%", percent))));
                    out.push((Rect { x: LIGHT_X, y: 36, w: LIGHT_W, h: 28 }, Widget::Slider(percent)));
                }
                let pick = |on: bool| if on { ui::ACCENT } else { ui::BUTTON };
                out.push((at(LIGHT_X, 78, LIGHT_W), Widget::Text("Night light (warmer colours)".into())));
                let night = self.night.unwrap_or(light::Schedule::Off);
                let schedules = [("Off", light::Schedule::Off, 50), ("Always", light::Schedule::Always, 66), ("At night", light::Schedule::Evening, LIGHT_W - 128)];
                let mut x = LIGHT_X;
                for (label, schedule, w) in schedules {
                    button(&mut out, x, 98, w, label, Do::Night(schedule), pick(night == schedule));
                    x += w + 6;
                }
                out.push((at(LIGHT_X, 132, LIGHT_W), Widget::Text("Strength".into())));
                for (i, (label, strength)) in STRENGTHS.into_iter().enumerate() {
                    button(&mut out, LIGHT_X + i as i32 * 74, 152, 68, label, Do::Strength(strength), pick(self.strength == strength));
                }
            }
            "Network" => {
                for (i, l) in self.lines.iter().take(5).enumerate() {
                    text(&mut out, 12 + i as i32 * 18, l.clone());
                }
                let mut x = LEFT;
                for name in self.interfaces.iter().take(4) {
                    button(&mut out, x, 108, 100, name, Do::Interface(name.clone()), if *name == self.interface { ui::ACCENT } else { ui::BUTTON });
                    x += 106;
                }
                button(&mut out, LEFT, 140, 180, "Automatic (DHCP)", Do::Dhcp, ui::BUTTON);
                button(&mut out, LEFT + 186, 140, 140, "Choose WiFi...", Do::Wifi, ui::BUTTON);
                let hs_label = if self.hotspot_on { "Hotspot: on" } else { "Hotspot: off" };
                button(&mut out, LEFT + 332, 140, 140, hs_label, Do::HotspotToggle, if self.hotspot_on { ui::ACCENT } else { ui::BUTTON });
                field(&mut out, 178, "Address/prefix", ADDRESS, false);
                field(&mut out, 208, "Gateway", GATEWAY, false);
                button(&mut out, LEFT + 156, 238, 180, "Set fixed address", Do::Static, ui::BUTTON);
                field(&mut out, 276, "DNS servers", DNS, false);
                button(&mut out, LEFT + 156, 306, 180, "Set DNS", Do::SetDns, ui::BUTTON);
                field(&mut out, 340, "VPN .conf file", VPN_FILE, false);
                button(&mut out, LEFT + 414, 340, 90, "Import", Do::VpnImport, ui::BUTTON);
                for (i, (name, up)) in crate::vpn::profiles().into_iter().take(3).enumerate() {
                    let label = format!("{}: {}", name, if up { "on" } else { "off" });
                    button(&mut out, LEFT + i as i32 * 168, 372, 162, &label, Do::Vpn(name, up), if up { ui::ACCENT } else { ui::BUTTON });
                }
                for (i, (name, _)) in crate::vpn::profiles().into_iter().take(3).enumerate() {
                    button(&mut out, LEFT + i as i32 * 168, 436, 162, &format!("QR for phone: {}", name), Do::VpnQr(name), ui::BUTTON);
                }
                text(&mut out, 408, "Firewall".into());
                let now = firewall_profile(&fs::read_to_string("/etc/firewall.conf").ok());
                for (i, (label, mode)) in [("Home", "home"), ("Public Wi-Fi", "public")].into_iter().enumerate() {
                    button(&mut out, LEFT + 156 + i as i32 * 168, 404, 162, label, Do::Firewall(mode), if now == Some(mode) { ui::ACCENT } else { ui::BUTTON });
                }
            }
            "Users" => {
                let users = moolux_users::accounts();
                let mut x = LEFT;
                for u in users.iter().take(8) {
                    let label = format!("{}{}", u.name, if moolux_users::is_admin(&u.name) { " *" } else { "" });
                    let w = crate::canvas::text_width(&label) + 24;
                    button(&mut out, x, 12, w, &label, Do::Select(u.name.clone()), if u.name == self.selected { ui::ACCENT } else { ui::BUTTON });
                    x += w + 6;
                }
                text(&mut out, 44, "* = administrator".into());
                if !self.selected.is_empty() && self.selected != "root" && self.selected != admin::me() {
                    button(&mut out, LEFT + 156, 40, 180, &format!("Delete {}", self.selected), Do::DeleteUser, colour(self.armed.as_deref() == Some("delete")));
                }
                text(&mut out, 76, "New user".into());
                field(&mut out, 96, "Name", NEW_NAME, false);
                field(&mut out, 126, "Password", NEW_PASS, true);
                button(&mut out, LEFT + 156, 156, 180, if self.new_admin { "[x] Administrator" } else { "[ ] Administrator" }, Do::AdminBox, ui::BUTTON);
                button(&mut out, LEFT + 342, 156, 110, "Add user", Do::AddUser, ui::ACCENT);
                text(&mut out, 200, format!("Change the password of {}", admin::me()));
                field(&mut out, 220, "New password", CHANGE, true);
                field(&mut out, 250, "Once more", CHANGE_AGAIN, true);
                button(&mut out, LEFT + 156, 280, 180, "Change password", Do::ChangePassword, ui::BUTTON);
            }
            "Timers" => {
                text(&mut out, 8, "Commands that run at set times (like cron).".into());
                let list = timers();
                if list.is_empty() {
                    text(&mut out, 34, "None yet: add one below.".into());
                }
                for (i, t) in list.iter().take(6).enumerate() {
                    let y = 30 + i as i32 * 26;
                    let picked = t.name == self.timer;
                    button(&mut out, LEFT, y, 120, &t.name, Do::PickTimer(t.name.clone()), if picked { ui::ACCENT } else { ui::BUTTON });
                    let state = if t.disabled { "off".to_string() } else { t.status.replace("waiting ", "") };
                    out.push((Rect { x: LEFT + 128, y: y + 4, w: width - 128, h: GLYPH_H }, Widget::Text(format!("{}  {}", t.when, state))));
                }
                if let Some(t) = list.iter().find(|t| t.name == self.timer) {
                    button(&mut out, LEFT, 192, 100, "Run now", Do::TimerNow, ui::BUTTON);
                    button(&mut out, LEFT + 106, 192, 100, if t.disabled { "Turn on" } else { "Turn off" }, Do::TimerToggle, ui::BUTTON);
                    button(&mut out, LEFT + 212, 192, 100, "Output", Do::TimerLogs, ui::BUTTON);
                    button(&mut out, LEFT + 318, 192, 100, "Remove", Do::TimerRemove, colour(self.armed.as_deref() == Some("timer")));
                }
                text(&mut out, 228, format!("New timer (runs as {})", admin::me()));
                field(&mut out, 248, "Name", TIMER_NAME, false);
                field(&mut out, 278, "When", TIMER_WHEN, false);
                field(&mut out, 308, "Command", TIMER_COMMAND, false);
                button(&mut out, LEFT + 156, 338, 120, "Add timer", Do::AddTimer, ui::ACCENT);
                text(&mut out, 372, "When: every 30m | at 02:00,14:30 | cron */5 * * * *".into());
            }
            "Print & Scan" => {
                button(&mut out, LEFT + width - 250, 2, 120, "Printers", Do::ScanTab(false), if self.scan_tab { ui::BUTTON } else { ui::ACCENT });
                button(&mut out, LEFT + width - 124, 2, 120, "Scanners", Do::ScanTab(true), if self.scan_tab { ui::ACCENT } else { ui::BUTTON });
                if self.scan_tab {
                    text(&mut out, 8, "Network scanners (eSCL, AirScan)".into());
                    if self.scanners.is_empty() {
                        text(&mut out, 34, if self.finding_scanners { "Searching the network...".into() } else { "None found: press Search.".into() });
                    }
                    for (i, sc) in self.scanners.iter().take(5).enumerate() {
                        let label = format!("{} ({})", sc.name.chars().take(26).collect::<String>(), print::short_address(&sc.base));
                        button(&mut out, LEFT, 28 + i as i32 * 26, width - 130, &label, Do::PickScanner(sc.base.clone()), if sc.base == self.scanner { ui::ACCENT } else { ui::BUTTON });
                    }
                    button(&mut out, LEFT + width - 120, 28, 120, if self.finding_scanners { "Searching" } else { "Search" }, Do::SearchScanners, ui::BUTTON);
                    let dpi = if self.scan_dpi == 0 { 300 } else { self.scan_dpi };
                    button(&mut out, LEFT, 170, 130, "Scan to PDF", Do::ScanTo("pdf"), ui::ACCENT);
                    button(&mut out, LEFT + 138, 170, 130, "Scan to JPG", Do::ScanTo("jpg"), ui::ACCENT);
                    button(&mut out, LEFT + 276, 170, 110, if self.scan_gray { "Grey" } else { "Colour" }, Do::ScanGray, ui::BUTTON);
                    button(&mut out, LEFT + 394, 170, 110, &format!("{} dpi", dpi), Do::ScanDpi, ui::BUTTON);
                    text(&mut out, 206, "One page from the glass, saved in the Scans folder of your home.".into());
                } else {
                    text(&mut out, 8, "No driver needed (IPP, AirPrint).".into());
                let list = print::choices(&print::conf::Conf::load(), &self.found);
                if list.is_empty() {
                    text(&mut out, 34, if self.searching { "Searching the network...".into() } else { "None found: add one by its address below.".into() });
                }
                for (i, p) in list.iter().take(5).enumerate() {
                    let y = 28 + i as i32 * 26;
                    let label = if p.saved {
                        format!("{}{}", if p.default { "* " } else { "" }, p.name)
                    } else {
                        // Names are the printer's own choice: the address tells them apart.
                        let name: String = p.name.chars().take(22).collect();
                        format!("{} (found at {})", name, print::short_address(&p.uri))
                    };
                    // A printer that was found and not saved has its own Add button: one click.
                    let room = if p.saved { width - 130 } else { width - 206 };
                    button(&mut out, LEFT, y, room, &label, Do::PickPrinter(p.uri.clone()), if p.uri == self.printer { ui::ACCENT } else { ui::BUTTON });
                    if !p.saved {
                        button(&mut out, LEFT + width - 200, y, 66, "Add", Do::AddFound(p.uri.clone()), ui::ACCENT);
                    }
                }
                button(&mut out, LEFT + width - 120, 28, 120, if self.searching { "Searching" } else { "Search" }, Do::SearchPrinters, ui::BUTTON);
                if let Some(p) = list.iter().find(|p| p.uri == self.printer) {
                    button(&mut out, LEFT, 164, 90, "Status", Do::PrinterStatus, ui::BUTTON);
                    button(&mut out, LEFT + 96, 164, 110, "Test page", Do::TestPage, ui::BUTTON);
                    if p.saved {
                        if !p.default {
                            button(&mut out, LEFT + 212, 164, 110, "Default", Do::DefaultPrinter, ui::BUTTON);
                        }
                        button(&mut out, LEFT + 328, 164, 90, "Remove", Do::RemovePrinter, colour(self.armed.as_deref() == Some("printer")));
                    }
                }
                field(&mut out, 198, "Name", PRINTER_NAME, false);
                field(&mut out, 228, "Address", PRINTER_ADDRESS, false);
                button(&mut out, LEFT + 156, 258, 130, "Save printer", Do::AddPrinter, ui::ACCENT);
                for (i, l) in self.printer_lines.iter().take(5).enumerate() {
                    text(&mut out, 292 + i as i32 * 18, l.clone());
                }
                }
            }
            "Bluetooth" => {
                for item in self.bt.items(LEFT, width) {
                    match item {
                        crate::bluetooth::Item::Text(r, t) => out.push((r, Widget::Text(t))),
                        crate::bluetooth::Item::Button(r, label, act, c) => out.push((r, Widget::Button(label, Do::Bt(act), c))),
                    }
                }
            }
            "Sound" => {
                text(&mut out, 16, self.lines.first().cloned().unwrap_or_default());
                for (i, (label, what)) in [("Quieter", "-10"), ("Louder", "+10"), ("Mute", "mute"), ("Unmute", "unmute"), ("Test tone", "test")].into_iter().enumerate() {
                    button(&mut out, LEFT, 44 + i as i32 * 30, 200, label, Do::Sound(what), ui::BUTTON);
                }
                let with = read_setting("record-audio").as_deref() == Some("on");
                button(&mut out, LEFT + 220, 44, 300, if with { "Screen recording with microphone: on" } else { "Screen recording with microphone: off" }, Do::RecordAudio, if with { ui::ACCENT } else { ui::BUTTON });
                text(&mut out, 200, self.lines.get(1).cloned().unwrap_or_default());
                // The devices as `sound output` and `sound input` list them; the chosen
                // one is marked.
                let mut y = 224;
                for (title, kind, lines) in [("Plays on", "output", &self.outputs), ("Records from", "input", &self.inputs)] {
                    text(&mut out, y, title.into());
                    y += 20;
                    for line in lines.iter().take(4) {
                        let Some((chosen, which, name)) = device_line(line) else { continue };
                        button(&mut out, LEFT, y, 360, &name, Do::SoundDevice(kind, which), if chosen { ui::ACCENT } else { ui::BUTTON });
                        y += 30;
                    }
                    y += 8;
                }
                if !self.streams.is_empty() {
                    text(&mut out, y, "Applications (soundd)".into());
                    y += 20;
                    for s in self.streams.iter().take(4) {
                        let label = format!("{}: {}%{}", s.name, s.volume, if s.muted { " muted" } else { "" });
                        text(&mut out, y + 4, label);
                        button(&mut out, LEFT + 210, y, 42, "-10", Do::AppVolume(s.id, (s.volume - 10).clamp(0, 100), None), ui::BUTTON);
                        button(&mut out, LEFT + 258, y, 42, "+10", Do::AppVolume(s.id, (s.volume + 10).clamp(0, 100), None), ui::BUTTON);
                        let m_label = if s.muted { "Unmute" } else { "Mute" };
                        button(&mut out, LEFT + 306, y, 66, m_label, Do::AppVolume(s.id, s.volume, Some(!s.muted)), if s.muted { ui::ACCENT } else { ui::BUTTON });
                        y += 30;
                    }
                }
            }
            "Update" => {
                for (i, l) in self.lines.iter().take(2).enumerate() {
                    text(&mut out, 8 + i as i32 * 18, l.clone());
                }
                text(&mut out, 52, "Update source: a web address, or usb".into());
                out.push((Rect { x: LEFT, y: 70, w: W - LEFT - 16, h: 24 }, Widget::Field(UPD_SOURCE, false)));
                button(&mut out, LEFT, 102, 70, "Save", Do::UpdateSave, ui::BUTTON);
                button(&mut out, LEFT + 76, 102, 170, "Check for update", Do::UpdateCheck, ui::BUTTON);
                button(&mut out, LEFT + 252, 102, 150, "Install update", Do::UpdateInstall, ui::ACCENT);
                let shown = progress_lines(&self.progress);
                text(&mut out, 138, self.update_note.clone());
                for (i, l) in shown.iter().enumerate() {
                    text(&mut out, 160 + i as i32 * 18, l.clone());
                }
                if self.progress.starts_with("done ") {
                    button(&mut out, LEFT, 202, 200, "Restart now", Do::UpdateRestart, colour(self.armed.as_deref() == Some("update-restart")));
                }
                text(&mut out, 248, "Or install a signed file or web address:".into());
                out.push((Rect { x: LEFT, y: 268, w: W - LEFT - 16, h: 24 }, Widget::Field(SOURCE, false)));
                button(&mut out, LEFT, 300, 200, "Install and restart", Do::Update, ui::BUTTON);
                text(&mut out, 332, "Only images signed with this system's key, never older ones. If the".into());
                text(&mut out, 350, "new version does not start, the old one comes back by itself.".into());
                if let Some((_, name)) = previous() {
                    let armed = self.armed.as_deref() == Some("go-back");
                    button(&mut out, LEFT, 376, 340, &format!("Go back to {}", name), Do::GoBack, colour(armed));
                }
            }
            "Backup" => {
                text(&mut out, 8, "Automatic backup: accounts, settings, homes, browser profiles.".into());
                field(&mut out, 28, "Save to", AB_TARGET, false);
                button(&mut out, LEFT + 412, 28, 80, "A stick", Do::AutoUsb, ui::BUTTON);
                text(&mut out, 62, "When".into());
                for (i, (label, what)) in [("Off", "off"), ("Daily", "daily"), ("Weekly", "weekly")].into_iter().enumerate() {
                    button(&mut out, LEFT + 156 + i as i32 * 84, 58, 78, label, Do::AutoWhen(what), if self.auto_when == what { ui::ACCENT } else { ui::BUTTON });
                }
                field(&mut out, 88, "Time (HH:MM)", AB_TIME, false);
                field(&mut out, 118, "Keep the last", AB_KEEP, false);
                let same = if self.auto_same { "Same disk allowed: yes" } else { "Same disk allowed: no" };
                button(&mut out, LEFT, 148, 250, same, Do::AutoSameDisk, if self.auto_same { ui::WARN } else { ui::BUTTON });
                button(&mut out, LEFT, 178, 90, "Save", Do::AutoSave, ui::ACCENT);
                button(&mut out, LEFT + 96, 178, 120, "Back up now", Do::AutoNow, ui::BUTTON);
                button(&mut out, LEFT + 222, 178, 150, "Restore latest", Do::AutoRestore, colour(self.armed.as_deref() == Some("auto-restore")));
                for (i, l) in self.lines.iter().skip(3).take(4).enumerate() {
                    text(&mut out, 210 + i as i32 * 17, l.clone());
                }
                text(&mut out, 280, "Backups are encrypted. LOSE THE KEY = LOSE THE BACKUPS.".into());
                button(&mut out, LEFT, 298, 100, if self.armed.as_deref() == Some("make-key") { "Replace key" } else { "Make a key" }, Do::AutoMakeKey, colour(self.armed.as_deref() == Some("make-key")));
                button(&mut out, LEFT + 106, 298, 100, "Show key", Do::AutoShowKey, ui::BUTTON);
                button(&mut out, LEFT + 212, 298, 150, "Server SSH key", Do::AutoServerKey, ui::BUTTON);
                button(&mut out, LEFT + 368, 298, 120, "Trust server", Do::AutoTrust, colour(self.armed.as_deref() == Some("trust")));
                text(&mut out, 330, "Save to: usb, /folder, or sftp://user@host/folder".into());
                out.push((Rect { x: LEFT, y: 350, w: W - LEFT - 16, h: 24 }, Widget::Field(FILE, false)));
                button(&mut out, LEFT, 380, 150, "Back up", Do::Backup, ui::BUTTON);
                button(&mut out, LEFT + 160, 380, 150, "Restore", Do::Restore, colour(self.armed.as_deref() == Some("restore")));
                text(&mut out, 336 - 2, "".into());
            }
            "Remote" => {
                let on = self.lines.first().is_some_and(|l| l.starts_with("On"));
                let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
                text(&mut out, 16, format!("Remote screen: {}", self.lines.first().cloned().unwrap_or_default()));
                text(&mut out, 44, "See and control this screen from another computer (VNC).".into());
                text(&mut out, 64, "It listens on this computer only. On the other one, run:".into());
                text(&mut out, 88, format!("  ssh -L 5900:127.0.0.1:5900 root@{}", host.trim()));
                text(&mut out, 108, "then open a VNC viewer at localhost:5900.".into());
                button(&mut out, LEFT, 140, 150, if on { "Turn off" } else { "Turn on" }, Do::Remote(if on { "off" } else { "on" }), if on { ui::ACCENT } else { ui::BUTTON });
                if self.lines.first().is_some_and(|l| l.contains("viewer is connected")) {
                    button(&mut out, LEFT + 160, 140, 180, "Disconnect viewer", Do::Remote("disconnect"), ui::WARN);
                }
                button(&mut out, LEFT, 180, 150, "Show password", Do::Remote("show"), ui::BUTTON);
                button(&mut out, LEFT + 160, 180, 150, "New password", Do::Remote("newpass"), ui::BUTTON);
                if !self.shown.is_empty() {
                    text(&mut out, 216, format!("Password: {}", self.shown));
                }
                text(&mut out, 252, "The login screen and the lock stay: the viewer".into());
                text(&mut out, 272, "sees them and types the account password there.".into());
                text(&mut out, 292, "A red bar on this screen shows while someone watches.".into());
            }
            "Web" => {
                // The admin panel in a browser: off until switched on; only this computer's
                // own address, reached through an SSH tunnel.
                let on = self.lines.first().is_some_and(|l| l.contains(": on"));
                for (i, l) in self.lines.iter().take(8).enumerate() {
                    text(&mut out, 16 + i as i32 * 20, l.clone());
                }
                let (label, what) = if on { ("Turn off", false) } else { ("Turn on", true) };
                button(&mut out, LEFT, 200, 180, label, Do::Web(what), if on { ui::BUTTON } else { ui::ACCENT });
            }
            _ => {
                text(&mut out, 16, "Press a button twice to confirm.".into());
                for (i, (label, what)) in [("Restart", "restart"), ("Shut down", "off")].into_iter().enumerate() {
                    button(&mut out, LEFT, 44 + i as i32 * 30, 260, label, Do::Power(what), colour(self.armed.as_deref() == Some(what)));
                }
                button(&mut out, LEFT, 104, 260, "Suspend (sleep)", Do::Suspend, ui::BUTTON);
                text(&mut out, 148, "Power profile (needs your password)".into());
                for (i, (label, what)) in [("Performance", "performance"), ("Balanced", "balanced"), ("Power saver", "power-saver")].into_iter().enumerate() {
                    button(&mut out, LEFT + i as i32 * 128, 170, 120, label, Do::Profile(what), ui::BUTTON);
                }
                for (i, l) in self.lines.iter().take(6).enumerate() {
                    text(&mut out, 204 + i as i32 * 20, l.clone());
                }
                // Only a computer with a battery that can stop charging early.
                if let Some(limit) = battery_limit(&self.lines) {
                    text(&mut out, 336, "Battery charging (needs your password)".into());
                    for (i, (label, at)) in [("Charge fully", 100u8), ("Conserve: stop at 80%", 80)].into_iter().enumerate() {
                        button(&mut out, LEFT + i as i32 * 188, 358, 180, label, Do::Battery(at), if limit == at { ui::ACCENT } else { ui::BUTTON });
                    }
                }
                if crate::server::has_keyboard_light() {
                    text(&mut out, 392, "Keyboard light".into());
                    for (i, (label, at)) in [("Off", 0u8), ("Low", 33), ("Medium", 66), ("High", 100)].into_iter().enumerate() {
                        button(&mut out, LEFT + i as i32 * 94, 412, 88, label, Do::KeyboardLight(at), ui::BUTTON);
                    }
                }
                for (i, l) in rfkill_lines(std::path::Path::new("/sys/class/rfkill")).iter().take(2).enumerate() {
                    text(&mut out, 448 + i as i32 * 18, l.clone());
                }
            }
        }
        // Changing the system takes an administrator's own password.
        if !admin::am_root() && matches!(PAGES[self.page], "Time" | "Network" | "Bluetooth" | "Users" | "Timers" | "Print & Scan" | "Remote" | "Web" | "Backup" | "Update" | "Power") {
            field(&mut out, H - 72, "Your password", MINE, true);
        }
        out
    }

    /// Save one choice about the desktop's looks and tell it.
    fn look(&mut self, key: &str, value: &str) {
        self.message = save_setting(key, value).and_then(|()| ipc::night_light_changed()).map_or_else(|e| e, |()| "saved".into());
        crate::theme::follow_settings();
    }

    fn report(&mut self, result: Result<String, String>, done: &str) {
        let said = match result {
            Ok(s) if s.is_empty() => done.to_string(),
            Ok(s) => s,
            Err(e) => e,
        };
        self.reload();
        self.message = said;
    }

    /// `moolux WHAT FIELD` in a terminal: to watch it, and to type the password there.
    fn in_terminal(&mut self, what: &str, field: usize) {
        let value = self.fields[field].trim().to_string();
        if value.is_empty() {
            self.message = "give the file first".into();
            return;
        }
        let quoted = format!("'{}'", value.replace('\'', "'\\''"));
        let sudo = if admin::am_root() { "" } else { "sudo " };
        let after = if what == "update" { " --reboot" } else { "" };
        let command = format!("{}moolux {} {}{}; echo; echo Press Enter to close; read answer", sudo, what, quoted, after);
        if let Err(e) = ipc::open(&["term", &command]) {
            self.message = e;
        }
    }

    /// Run `work` in a thread; what it returns shows up through `ready`.
    fn in_background(&mut self, work: impl FnOnce() -> PrinterNews + Send + 'static) {
        let tx = self.news.get_or_insert_with(channel).0.clone();
        self.waiting += 1;
        std::thread::spawn(move || drop(tx.send(work())));
    }

    fn search_printers(&mut self) {
        self.searching = true;
        self.in_background(|| PrinterNews::Found(print::mdns::browse(Duration::from_secs(3))));
    }

    fn act(&mut self, what: Do) {
        let mine = self.fields[MINE].clone();
        if !matches!(what, Do::DeleteUser | Do::Power(_) | Do::Restore | Do::AutoRestore | Do::AutoMakeKey | Do::AutoTrust | Do::UpdateRestart | Do::GoBack | Do::TimerRemove | Do::RemovePrinter) {
            self.armed = None;
        }
        match what {
            Do::Zone(zone) => {
                let r = as_root(&mine, &["/bin/timezone", &zone], "");
                self.report(r, "time zone set");
            }
            Do::Background(name) => {
                self.message = save_setting("background", name).map_or_else(|e| e, |()| "changed".into());
            }
            Do::Layout(name) => {
                self.layout = name.into();
                self.message = save_setting("layout", name).map_or_else(|e| e, |()| "changed".into());
            }
            Do::PickPicture => {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
                self.picker = Some(Dialog::open(std::path::Path::new(&home), &["png", "jpg", "jpeg"]));
            }
            Do::LockAfter(minutes) => {
                self.message = save_setting("lock", &minutes.to_string()).map_or_else(|e| e, |()| "saved".into());
            }
            Do::Night(schedule) => {
                self.night = Some(schedule);
                self.message = save_setting("nightlight", schedule.name()).and_then(|()| ipc::night_light_changed()).map_or_else(|e| e, |()| "night light saved".into());
            }
            Do::Theme(name) => self.look("theme", name),
            Do::Accent(name) => self.look("accent", name),
            Do::Daylight(hours) => self.look("daylight", hours),
            Do::Strength(strength) => {
                self.strength = strength;
                self.message = save_setting("nightlight-strength", &strength.to_string()).and_then(|()| ipc::night_light_changed()).map_or_else(|e| e, |()| "night light saved".into());
            }
            Do::Mode(size) => self.message = save_setting("mode", &size).map_or_else(|e| e, |()| "changes in a few seconds".into()),
            Do::Scale(n) => self.message = save_setting("scale", &n.to_string()).map_or_else(|e| e, |()| "changes in a few seconds".into()),
            Do::Pad(key, value) => {
                self.message = save_setting(key, value).map_or_else(|e| e, |()| "saved: applies within a few seconds".into());
                self.pad = fs::read_to_string(format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())).unwrap_or_default();
            }
            Do::Rotate(n) => self.message = save_setting("rotate", &n.to_string()).map_or_else(|e| e, |()| "changes in a few seconds".into()),
            Do::Keyboard(name) => {
                crate::keys::set_layout(name);
                self.message = save_setting("keyboard", name).map_or_else(|e| e, |()| "saved: applies to windows opened from now".into());
            }
            Do::Sound(what) => {
                let r = match what {
                    "test" => admin::feed("/bin/sound", &["test"], ""),
                    "mute" | "unmute" => admin::feed("/bin/sound", &[what], ""),
                    step => admin::feed("/bin/sound", &["volume", step], ""),
                };
                if let Some(level) = output("/bin/sound", &["volume"]).split('%').next().and_then(|v| v.trim().parse::<u32>().ok()) {
                    let _ = save_setting("volume", &level.to_string());
                }
                self.report(r, "done");
            }
            Do::SoundDevice(kind, which) => {
                let number = which.map_or_else(|| "auto".to_string(), |n| n.to_string());
                // The choice is for the whole machine: the desktop writes it.
                match ipc::sound_device(kind, &number) {
                    Ok(()) => {
                        let lines = if kind == "output" { &mut self.outputs } else { &mut self.inputs };
                        mark(lines, which);
                        self.message = "chosen: programs started from now use it".into();
                    }
                    Err(e) => self.message = e,
                }
            }
            Do::AppVolume(id, vol, muted) => {
                let mut args = vec!["app-volume".to_string(), id.to_string(), vol.to_string()];
                if let Some(m) = muted {
                    args.push(if m { "mute" } else { "unmute" }.into());
                }
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                let r = admin::feed("/bin/sound", &refs, "");
                self.streams = moolux_sound::daemon::parse_list(&output("/bin/sound", &["streams"]));
                self.report(r, "app volume updated");
            }
            Do::HotspotToggle => {
                let sub = if self.hotspot_on { "off" } else { "on" };
                let r = admin::feed("/bin/wifi", &["hotspot", sub], "");
                if r.is_ok() {
                    self.hotspot_on = !self.hotspot_on;
                }
                self.report(r, if self.hotspot_on { "hotspot on" } else { "hotspot off" });
            }
            Do::Interface(name) => self.interface = name,
            Do::Firewall(mode) => {
                let r = as_root(&mine, &["/bin/netctl", "firewall", "profile", mode], "");
                self.report(r, "applying the firewall preset");
            }
            Do::Dhcp => {
                let r = as_root(&mine, &["/bin/netctl", "set-dhcp", &self.interface], "");
                self.report(r, "asking the network for an address");
            }
            Do::Static => {
                let (address, gateway) = (self.fields[ADDRESS].clone(), self.fields[GATEWAY].clone());
                if !address.contains('/') {
                    self.message = "write the address like 192.168.1.20/24".into();
                    return;
                }
                let mut args = vec!["/bin/netctl", "set-ip", &self.interface, &address];
                if !gateway.is_empty() {
                    args.push(&gateway);
                }
                let r = as_root(&mine, &args, "");
                self.report(r, "address set");
            }
            Do::SetDns => {
                let dns = self.fields[DNS].clone();
                let mut args = vec!["/bin/netctl", "set-dns"];
                args.extend(dns.split_whitespace());
                let r = as_root(&mine, &args, "");
                self.report(r, "DNS set");
            }
            Do::VpnImport => {
                let file = self.fields[VPN_FILE].trim().to_string();
                let home = std::env::var("HOME").unwrap_or_default();
                let file = file.strip_prefix("~/").map_or_else(|| file.clone(), |rest| format!("{}/{}", home, rest));
                let Some(name) = crate::vpn::name_of(&file) else {
                    self.message = "give a file like kantor.conf, its name short and plain".into();
                    return;
                };
                // Read with the user's own rights; only the text goes to root.
                let text = match fs::read_to_string(&file) {
                    Ok(t) if t.contains("[Interface]") && t.len() < 65536 => t,
                    Ok(_) => {
                        self.message = "this is not a WireGuard configuration".into();
                        return;
                    }
                    Err(e) => {
                        self.message = format!("{}: {}", file, e);
                        return;
                    }
                };
                // The key is for root alone.
                let script = format!("mkdir -p {dir} && umask 077 && cat > {dir}/{name}.conf", dir = crate::vpn::DIR, name = name);
                let r = as_root(&mine, &["/bin/sh", "-c", &script], &text);
                self.report(r.map(|_| String::new()), "imported: switch it on below");
            }
            Do::Vpn(name, up) => {
                let r = as_root(&mine, &["/bin/netctl", "wg", if up { "down" } else { "up" }, &name], "");
                self.report(r, if up { "VPN off" } else { "VPN on" });
            }
            Do::Wifi => {
                if let Err(e) = ipc::open(&["network"]) {
                    self.message = e;
                }
            }
            Do::Logs => {
                if let Err(e) = ipc::open(&["logs"]) {
                    self.message = e;
                }
            }
            Do::Select(name) => self.selected = name,
            Do::AdminBox => self.new_admin = !self.new_admin,
            Do::AddUser => {
                let (name, password) = (self.fields[NEW_NAME].clone(), self.fields[NEW_PASS].clone());
                if !moolux_users::valid_name(&name) {
                    self.message = "names: small letters, digits, _ and -, starting with a letter".into();
                    return;
                }
                if password.chars().count() < moolux_users::MIN_PASSWORD {
                    self.message = format!("the password needs {} characters or more", moolux_users::MIN_PASSWORD);
                    return;
                }
                let mut args = vec!["/bin/adduser"];
                if self.new_admin {
                    args.push("--admin");
                }
                args.push(&name);
                let r = as_root(&mine, &args, "").and_then(|_| as_root(&mine, &["/bin/passwd", &name], &format!("{}\n{}\n", password, password)));
                if r.is_ok() {
                    self.fields[NEW_NAME].clear();
                    self.fields[NEW_PASS].clear();
                }
                self.report(r.map(|_| String::new()), &format!("{} can log in now", name));
            }
            Do::DeleteUser => {
                if self.armed.as_deref() != Some("delete") {
                    self.armed = Some("delete".into());
                    self.message = "press again to delete (the files are kept)".into();
                    return;
                }
                self.armed = None;
                let r = as_root(&mine, &["/bin/deluser", &self.selected], "");
                self.selected.clear();
                self.report(r, "deleted");
            }
            Do::ChangePassword => {
                let (new, again) = (self.fields[CHANGE].clone(), self.fields[CHANGE_AGAIN].clone());
                if new != again {
                    self.message = "the two are not the same".into();
                    return;
                }
                let r = if admin::am_root() {
                    admin::feed("/bin/passwd", &["root"], &format!("{}\n{}\n", new, new))
                } else if mine.is_empty() {
                    Err("type your current password below".into())
                } else {
                    admin::feed("/bin/mypasswd", &["-S"], &format!("{}\n{}\n", mine, new))
                };
                if r.is_ok() {
                    for i in [CHANGE, CHANGE_AGAIN, MINE] {
                        self.fields[i].clear();
                    }
                }
                self.report(r, "password changed");
            }
            Do::Backup => self.in_terminal("backup", FILE),
            Do::Restore => {
                if self.armed.as_deref() != Some("restore") {
                    self.armed = Some("restore".into());
                    self.message = "press again: files of the same name are replaced".into();
                    return;
                }
                self.armed = None;
                self.in_terminal("restore", FILE);
            }
            Do::AutoWhen(when) => self.auto_when = when.into(),
            Do::AutoSameDisk => self.auto_same = !self.auto_same,
            Do::AutoUsb => self.fields[AB_TARGET] = "usb".into(),
            Do::AutoSave => {
                let f = |i: usize| self.fields[i].trim().to_string();
                let (target, time, keep) = (format!("target={}", f(AB_TARGET)), format!("time={}", f(AB_TIME)), format!("keep={}", f(AB_KEEP)));
                let (when, same) = (format!("schedule={}", self.auto_when), format!("same-disk={}", if self.auto_same { "yes" } else { "no" }));
                let r = as_root(&mine, &["/bin/moolux", "autobackup", "set", &target, &when, &time, &keep, &same], "");
                self.report(r.map(|_| String::new()), "backup settings saved");
            }
            Do::AutoNow => {
                if mine.is_empty() && !admin::am_root() {
                    self.message = "type your password below first".into();
                    return;
                }
                self.message = "backing up...".into();
                self.in_background(move || {
                    let r = as_root(&mine, &["/bin/moolux", "autobackup", "run"], "");
                    PrinterNews::Reload(match r {
                        Ok(_) => "backup made and checked".into(),
                        Err(e) => e.lines().last().unwrap_or("backup failed").to_string(),
                    })
                });
            }
            Do::AutoMakeKey => {
                let replace = std::path::Path::new("/etc/backup.key").exists();
                if replace && self.armed.as_deref() != Some("make-key") {
                    self.armed = Some("make-key".into());
                    self.message = "press again: backups made with the old key cannot be opened with the new one".into();
                    return;
                }
                self.armed = None;
                let mut args = vec!["/bin/moolux", "autobackup", "key", "generate"];
                if replace {
                    args.push("--replace");
                }
                match as_root(&mine, &args, "") {
                    Ok(key) => self.message = format!("KEY {} : write it down, keep it elsewhere", key),
                    Err(e) => self.message = e,
                }
            }
            Do::AutoShowKey => {
                self.message = match as_root(&mine, &["/bin/moolux", "autobackup", "key", "show"], "") {
                    Ok(key) => format!("KEY {} : without it the backups cannot be opened", key),
                    Err(e) => e,
                };
            }
            Do::AutoServerKey => {
                self.message = match as_root(&mine, &["/bin/moolux", "autobackup", "sftp-key"], "") {
                    Ok(key) => format!("add to the server's authorized_keys: {}", key),
                    Err(e) => e,
                };
            }
            Do::AutoTrust => {
                // First the fingerprint, to compare with the server's; the second press pins it.
                let confirm = self.armed.as_deref() == Some("trust");
                self.armed = None;
                let r = as_root(&mine, &["/bin/moolux", "autobackup", "sftp-trust", if confirm { "--yes" } else { "--show" }], "");
                self.message = match r {
                    Ok(said) => said,
                    Err(e) if e.contains("not trusted yet") || e.contains("not known") => {
                        self.armed = Some("trust".into());
                        format!("{} - compare it with the server's, then press Trust server again", e)
                    }
                    Err(e) => e,
                };
            }
            Do::AutoRestore => {
                if self.armed.as_deref() != Some("auto-restore") {
                    self.armed = Some("auto-restore".into());
                    self.message = "press again: files of the same name are replaced".into();
                    return;
                }
                self.armed = None;
                self.message = "restoring...".into();
                self.in_background(move || {
                    let r = as_root(&mine, &["/bin/moolux", "autobackup", "restore"], "");
                    PrinterNews::Reload(match r {
                        Ok(_) => "restored; restart to apply the settings".into(),
                        Err(e) => e.lines().last().unwrap_or("restore failed").to_string(),
                    })
                });
            }
            Do::UpdateSave => {
                let value = self.fields[UPD_SOURCE].trim().to_string();
                let r = as_root(&mine, &["/bin/moolux", "update", "source", &value], "");
                self.report(r.map(|_| String::new()), "update source saved");
            }
            Do::UpdateCheck | Do::UpdateInstall => {
                if mine.is_empty() && !admin::am_root() {
                    self.message = "type your password below first".into();
                    return;
                }
                let install = what == Do::UpdateInstall;
                self.message = if install { "installing...".into() } else { "checking...".into() };
                self.update_note.clear();
                if install {
                    let _ = fs::remove_file(UPDATE_PROGRESS);
                    self.progress.clear();
                }
                self.in_background(move || {
                    let r = as_root(&mine, &["/bin/moolux", "update", if install { "apply" } else { "check" }], "");
                    let said = match r {
                        Ok(o) => o.lines().last().unwrap_or("done").to_string(),
                        Err(e) => e.lines().last().unwrap_or("failed").to_string(),
                    };
                    PrinterNews::Updated(said)
                });
            }
            Do::UpdateRestart => {
                if self.armed.as_deref() != Some("update-restart") {
                    self.armed = Some("update-restart".into());
                    self.message = "press again to restart into the new version".into();
                } else if let Err(e) = ipc::power("restart") {
                    self.message = e;
                }
            }
            Do::GoBack => {
                if mine.is_empty() && !admin::am_root() {
                    self.message = "type your password below first".into();
                } else if self.armed.as_deref() != Some("go-back") {
                    self.armed = Some("go-back".into());
                    self.message = "press again to restart into it; your files and settings stay".into();
                } else {
                    self.armed = None;
                    match as_root(&mine, &["/bin/moolux", "rollback"], "").and_then(|_| ipc::power("restart")) {
                        Ok(()) => self.message = "restarting...".into(),
                        Err(e) => self.message = e,
                    }
                }
            }
            Do::Update => self.in_terminal("update", SOURCE),
            Do::PickTimer(name) => self.timer = name,
            Do::TimerNow => {
                let r = as_root(&mine, &["/bin/service", "start", &self.timer], "");
                self.report(r, "started");
            }
            Do::TimerToggle => {
                let off = fs::metadata(format!("/etc/services/{}.disabled", self.timer)).is_ok();
                let r = as_root(&mine, &["/bin/service", if off { "enable" } else { "disable" }, &self.timer], "");
                self.report(r, "done");
            }
            Do::TimerLogs => {
                let command = format!("service logs -n 200 {}; echo; echo Press Enter to close; read answer", self.timer);
                if let Err(e) = ipc::open(&["term", &command]) {
                    self.message = e;
                }
            }
            Do::TimerRemove => {
                if self.armed.as_deref() != Some("timer") {
                    self.armed = Some("timer".into());
                    self.message = format!("press again to remove {}", self.timer);
                    return;
                }
                self.armed = None;
                let r = as_root(&mine, &["/bin/service", "remove", &self.timer], "");
                self.timer.clear();
                self.report(r, "removed");
            }
            Do::AddTimer => {
                let (name, when, command) = (self.fields[TIMER_NAME].trim().to_string(), self.fields[TIMER_WHEN].clone(), self.fields[TIMER_COMMAND].trim().to_string());
                let Some((option, value)) = when_options(&when) else {
                    self.message = "When: every 30m, at 02:00 or cron */5 * * * *".into();
                    return;
                };
                if name.is_empty() || command.is_empty() {
                    self.message = "give a name and a command".into();
                    return;
                }
                let me = admin::me();
                let mut args = vec!["/bin/service", "add", &name, &option, &value];
                if me != "root" {
                    args.extend(["--user", &me]);
                }
                args.extend(["--", &command]);
                let r = as_root(&mine, &args, "");
                if r.is_ok() {
                    for i in [TIMER_NAME, TIMER_WHEN, TIMER_COMMAND] {
                        self.fields[i].clear();
                    }
                    self.timer = name;
                }
                self.report(r, "added");
            }
            Do::PickPrinter(uri) => {
                // A found printer fills in the form, ready to be saved under a short name.
                if let Some(f) = self.found.iter().find(|f| f.uri() == uri) {
                    self.fields[PRINTER_NAME] = free_name(&print::conf::Conf::load(), &printer_name(&f.name), &uri);
                    self.fields[PRINTER_ADDRESS] = uri.clone();
                }
                self.printer_lines.clear();
                self.printer = uri;
            }
            Do::SearchPrinters => {
                if !self.searching {
                    self.search_printers();
                }
            }
            Do::AddFound(uri) => {
                let Some(f) = self.found.iter().find(|f| f.uri() == uri) else { return };
                let name = free_name(&print::conf::Conf::load(), &printer_name(&f.name), &uri);
                let r = as_root(&mine, &["/bin/print", "add", &name, &uri], "");
                if r.is_ok() {
                    self.printer = uri;
                }
                self.report(r, "printer added");
            }
            Do::ScanTab(on) => {
                self.scan_tab = on;
                if on && self.scanners.is_empty() && !self.finding_scanners {
                    self.finding_scanners = true;
                    self.in_background(|| PrinterNews::Scanners(print::scan::discover()));
                }
            }
            Do::SearchScanners => {
                if !self.finding_scanners {
                    self.finding_scanners = true;
                    self.in_background(|| PrinterNews::Scanners(print::scan::discover()));
                }
            }
            Do::PickScanner(base) => self.scanner = base,
            Do::ScanGray => self.scan_gray = !self.scan_gray,
            Do::ScanDpi => {
                let next = |d: u32| match d {
                    0 | 300 => 600,
                    600 => 150,
                    _ => 300,
                };
                self.scan_dpi = next(self.scan_dpi);
            }
            Do::ScanTo(kind) => {
                if self.scanner.is_empty() {
                    self.message = "no scanner chosen: press Search".into();
                    return;
                }
                let dir = format!("{}/Scans", std::env::var("HOME").unwrap_or_default());
                if let Err(e) = fs::create_dir_all(&dir) {
                    self.message = format!("{}: {}", dir, e);
                    return;
                }
                let file = scan_file(&dir, kind);
                let (base, gray, dpi) = (self.scanner.clone(), self.scan_gray, if self.scan_dpi == 0 { 300 } else { self.scan_dpi });
                self.message = "scanning...".into();
                self.in_background(move || match print::scan::scan_to(&base, &file, gray, dpi) {
                    Ok(n) => PrinterNews::Said(format!("saved {} ({} kB)", file, n / 1024), Vec::new()),
                    Err(e) => PrinterNews::Said(e, Vec::new()),
                });
            }
            Do::PrinterStatus => {
                let uri = self.printer.clone();
                self.message = "asking the printer...".into();
                self.in_background(move || {
                    let (said, lines) = printer_report(&uri);
                    PrinterNews::Said(said, lines)
                });
            }
            Do::TestPage => {
                let uri = self.printer.clone();
                let name = print::choices(&print::conf::Conf::load(), &self.found).into_iter().find(|p| p.uri == uri).map_or_else(|| uri.clone(), |p| p.name);
                self.message = "sending a test page...".into();
                self.in_background(move || match print::test_page(&name, &uri) {
                    Ok(id) => PrinterNews::Said(format!("test page sent (job {})", id), Vec::new()),
                    Err(e) => PrinterNews::Said(e, Vec::new()),
                });
            }
            Do::DefaultPrinter | Do::RemovePrinter => {
                let conf = print::conf::Conf::load();
                let Some((name, _)) = conf.printers.iter().find(|(_, u)| *u == self.printer) else { return };
                let name = name.clone();
                if what == Do::RemovePrinter && self.armed.as_deref() != Some("printer") {
                    self.armed = Some("printer".into());
                    self.message = format!("press again to remove {}", name);
                    return;
                }
                self.armed = None;
                let verb = if what == Do::RemovePrinter { "remove" } else { "default" };
                let r = as_root(&mine, &["/bin/print", verb, &name], "");
                self.report(r, "done");
            }
            Do::AddPrinter => {
                let (name, address) = (self.fields[PRINTER_NAME].trim().to_string(), self.fields[PRINTER_ADDRESS].trim().to_string());
                if !print::conf::valid_name(&name) || address.is_empty() {
                    self.message = "give a short name (letters, digits, -) and the address".into();
                    return;
                }
                let r = as_root(&mine, &["/bin/print", "add", &name, &address], "");
                if r.is_ok() {
                    if let Ok(uri) = print::client::normalize(&address) {
                        self.printer = uri;
                    }
                    self.fields[PRINTER_NAME].clear();
                    self.fields[PRINTER_ADDRESS].clear();
                }
                self.report(r, "saved");
            }
            Do::Bt(act) => {
                if let Some(note) = self.bt.act(act, &mine) {
                    self.message = note;
                }
            }
            Do::Remote(what) => {
                let args: &[&str] = match what {
                    "show" => &["/bin/desk", "remote", "password"],
                    "newpass" => &["/bin/desk", "remote", "password", "new"],
                    other => &["/bin/desk", "remote", other],
                };
                let r = as_root(&mine, args, "");
                if matches!(what, "show" | "newpass") {
                    self.shown = r.clone().unwrap_or_default();
                    self.message = r.err().unwrap_or_else(|| if what == "show" { "type it into the viewer".into() } else { "new password: viewers must use it".into() });
                    return;
                }
                // The desktop notices the change within a second.
                std::thread::sleep(std::time::Duration::from_millis(1500));
                self.report(r.map(|_| String::new()), if what == "on" { "on: waiting for a viewer" } else { "done" });
            }
            Do::Web(on) => {
                let r = as_root(&mine, &["/bin/moolux-web", if on { "on" } else { "off" }], "");
                self.report(r, if on { "MooLux Web is on" } else { "MooLux Web is off" });
            }
            Do::Suspend => {
                if let Err(e) = ipc::power("suspend") {
                    self.message = e;
                }
            }
            Do::RecordAudio => {
                let now = if read_setting("record-audio").as_deref() == Some("on") { "off" } else { "on" };
                self.message = save_setting("record-audio", now).map_or_else(|e| e, |()| format!("screen recording with microphone: {}", now));
            }
            Do::AppPerm(id, perm) => {
                let home = std::env::var("HOME").unwrap_or_default();
                let now = crate::appperms::load(&home, id).get(perm);
                self.message = crate::appperms::set(&home, id, perm, !now).map_or_else(|e| e, |()| format!("{}: {} {}", id, perm.name(), if now { "off" } else { "on" }));
                self.load_app_perms();
            }
            Do::WebPreset(i) => {
                let home = std::env::var("HOME").unwrap_or_default();
                let (name, url) = crate::webapps::PRESETS[i];
                let on = self.webapps.iter().any(|(n, u)| n == name && u == url);
                self.message = if on { crate::webapps::remove(&home, name) } else { crate::webapps::add(&home, name, url) }.map_or_else(|e| e, |()| "done".into());
                self.webapps = crate::webapps::load(&home);
            }
            Do::AddWebApp => {
                let home = std::env::var("HOME").unwrap_or_default();
                self.message = match crate::webapps::add(&home, &self.fields[WA_NAME], &self.fields[WA_URL]) {
                    Ok(()) => {
                        self.fields[WA_NAME].clear();
                        self.fields[WA_URL].clear();
                        "added".into()
                    }
                    Err(e) => e,
                };
                self.webapps = crate::webapps::load(&home);
            }
            Do::DropWebApp(name) => {
                let home = std::env::var("HOME").unwrap_or_default();
                self.message = crate::webapps::remove(&home, &name).map_or_else(|e| e, |()| "removed".into());
                self.webapps = crate::webapps::load(&home);
            }
            Do::AddShortcut => {
                let mut list = self.shortcuts.clone();
                match crate::shortcuts::add(&mut list, &self.fields[SC_KEYS], &self.fields[SC_ACTION]) {
                    Ok(()) => {
                        self.message = save_setting("shortcuts", &crate::shortcuts::render(&list)).map_or_else(|e| e, |()| "saved; applies at the next login".into());
                        self.shortcuts = list;
                        self.fields[SC_KEYS].clear();
                        self.fields[SC_ACTION].clear();
                    }
                    Err(e) => self.message = e,
                }
            }
            Do::DropShortcut(i) => {
                if i < self.shortcuts.len() {
                    self.shortcuts.remove(i);
                    self.message = save_setting("shortcuts", &crate::shortcuts::render(&self.shortcuts)).map_or_else(|e| e, |()| "removed; applies at the next login".into());
                }
            }
            Do::Startup(name) => {
                let now = startup_toggled(&self.startup, name);
                self.message = save_setting("startup", &now).map_or_else(|e| e, |()| "saved; applies at the next login".into());
                self.startup = now;
            }
            Do::VpnQr(name) => {
                // The name is one of the profile files, but a terminal would run anything: only plain names.
                if !name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) || name.starts_with('-') {
                    self.message = "this profile name cannot be shown".into();
                } else if let Err(e) = ipc::open(&["term", &format!("netctl wg export-qr {}; echo; echo Press Enter to close; read x", name)]) {
                    self.message = e;
                }
            }
            Do::KeyboardLight(at) => {
                let r = as_root(&mine, &["/bin/moolux", "kbd-backlight", &at.to_string()], "");
                self.report(r, "keyboard light set");
            }
            Do::Battery(at) => {
                let r = as_root(&mine, &["/bin/moolux", "battery", "limit", &at.to_string()], "");
                self.report(r, "battery limit set");
                self.lines = output("/bin/moolux", &["power"]).lines().map(str::to_string).collect();
            }
            Do::Profile(what) => {
                let r = as_root(&mine, &["/bin/moolux", "power", what], "");
                self.report(r, "profile set");
                self.lines = output("/bin/moolux", &["power"]).lines().map(str::to_string).collect();
            }
            Do::Power(how) => {
                if self.armed.as_deref() != Some(how) {
                    self.armed = Some(how.into());
                } else if let Err(e) = ipc::power(how) {
                    self.message = e;
                }
            }
        }
    }
}

impl App for Settings {
    fn size(&self) -> (i32, i32) {
        (W, H)
    }

    fn title(&self) -> String {
        "Settings".into()
    }

    fn draw(&mut self, c: &mut Canvas) {
        c.fill(0, 0, W, H, ui::BACK);
        c.fill(0, 0, SIDE, H, ui::BAR);
        for (i, name) in PAGES.iter().enumerate() {
            ui::button(c, side(i), name, if i == self.page { ui::ACCENT } else { ui::BUTTON });
        }
        for (r, w) in self.widgets() {
            let room = (r.w / glyph_w()).max(0) as usize;
            match w {
                Widget::Text(t) => c.text(r.x, r.y, &ui::clip(&t, room), ui::TEXT),
                Widget::Button(label, d, colour) => {
                    ui::button(c, r, &label, colour);
                    if let Do::Background(name) = d {
                        if let Some(&(_, colour)) = BACKGROUNDS.iter().find(|b| b.0 == name) {
                            c.fill(r.x + 6, r.y + 5, 14, 14, colour);
                        }
                    }
                }
                Widget::Theme(name, label, on) => draw_theme(c, r, name, label, on),
                Widget::Slider(percent) => {
                    // As the panel's volume: a track, the part up to the level, a knob.
                    let (tx, tw, ty) = (r.x + 10, r.w - 20, r.y + r.h / 2 - 3);
                    c.round(tx, ty, tw, 6, 3, 0x474747);
                    let filled = tw * percent as i32 / 100;
                    c.round(tx, ty, filled.max(6), 6, 3, ui::ACCENT);
                    c.circle(tx + filled, ty + 3, 9, if self.sliding { 0xffffff } else { 0xdadada });
                }
                Widget::Field(i, secret) => {
                    c.fill(r.x, r.y, r.w, r.h, ui::FIELD);
                    if self.focus == Some(i) {
                        c.fill(r.x, r.y + r.h - 2, r.w, 2, ui::ACCENT);
                    }
                    let typing = self.focus == Some(i);
                    let input = if typing { self.input } else { Default::default() };
                    input.draw(c, (r.x + 6, r.y + 4), room.saturating_sub(2), &self.fields[i], secret, typing);
                }
            }
        }
        c.text(LEFT, H - 28, &ui::clip(&self.message, ((W - LEFT - 8) / glyph_w()) as usize), ui::NOTE);
        if let Some(d) = &mut self.picker {
            d.draw(c);
        }
    }

    fn key(&mut self, p: Press) {
        if let Some(d) = &mut self.picker {
            let outcome = d.press(&bytes_for(p.code, p.mods, p.locked, false), p.mods & 4 != 0);
            return self.picked(outcome);
        }
        let fields: Vec<usize> = self.widgets().iter().filter_map(|(_, w)| if let Widget::Field(i, _) = w { Some(*i) } else { None }).collect();
        // Tab walks the fields, or the pages when there are none.
        if p.code == 15 {
            if fields.is_empty() {
                self.show((self.page + 1) % PAGES.len());
            } else {
                let next = self.focus.and_then(|f| fields.iter().position(|&i| i == f)).map_or(0, |k| (k + 1) % fields.len());
                (self.focus, self.input) = (Some(fields[next]), Default::default());
            }
            return;
        }
        let Some(f) = self.focus else { return };
        self.input.key(&mut self.fields[f], &bytes_for(p.code, p.mods, p.locked, false), p.mods & 4 != 0, 128);
    }

    fn click(&mut self, x: i32, y: i32, double: bool) {
        if let Some(d) = &mut self.picker {
            let outcome = d.click(x, y, double);
            return self.picked(outcome);
        }
        if let Some(i) = (0..PAGES.len()).find(|&i| side(i).has(x, y)) {
            return self.show(i);
        }
        let hit = self.widgets().into_iter().find(|(r, w)| r.has(x, y) && !matches!(w, Widget::Text(_)));
        match hit {
            Some((_, Widget::Theme(name, ..))) => self.act(Do::Theme(name)),
            Some((r, Widget::Slider(_))) => {
                self.sliding = true;
                self.slide_to(r, x);
            }
            Some((r, Widget::Field(i, secret))) => {
                if self.focus != Some(i) {
                    (self.focus, self.input) = (Some(i), Default::default());
                }
                let room = ((r.w / glyph_w()) as usize).saturating_sub(2);
                self.input.click(x - r.x - 6, room, &self.fields[i], secret);
            }
            Some((_, Widget::Button(_, d, _))) => self.act(d),
            _ => self.focus = None,
        }
    }

    fn motion(&mut self, x: i32, _: i32) {
        if self.sliding {
            if let Some(r) = self.slider() {
                self.slide_to(r, x);
            }
        }
    }

    fn release(&mut self, _: i32, _: i32) {
        // Kept for the next login once the slider is let go, not at every step of a drag.
        if std::mem::take(&mut self.sliding) {
            if let Some(percent) = self.brightness {
                self.message = save_setting("brightness", &percent.to_string()).map_or_else(|e| e, |()| "brightness saved".into());
            }
        }
    }

    fn tick(&self) -> Option<Duration> {
        let printers = (self.waiting > 0).then(|| Duration::from_millis(200));
        match (printers, self.bt.tick()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn ready(&mut self) -> bool {
        let mut changed = self.bt.ready();
        if changed {
            if let Some(m) = self.bt.take_message() {
                self.message = m;
            }
            // After pairing, connecting or removing: the paired list again.
            if self.bt.take_stale() {
                self.bt.refresh(&self.fields[MINE]);
            }
        }
        // While an install runs, its progress file is what the page shows.
        if self.waiting > 0 && PAGES[self.page] == "Update" {
            let now = fs::read_to_string(UPDATE_PROGRESS).unwrap_or_default();
            if now != self.progress {
                (self.progress, changed) = (now, true);
            }
        }
        let Some((_, rx)) = &self.news else { return changed };
        let mut again = None;
        while let Ok(news) = rx.try_recv() {
            (self.waiting, changed) = (self.waiting.saturating_sub(1), true);
            match news {
                PrinterNews::Found(Ok(found)) => (self.found, self.searching) = (found, false),
                PrinterNews::Found(Err(e)) => (self.message, self.searching) = (e, false),
                PrinterNews::Scanners(Ok(list)) => {
                    if self.scanner.is_empty() || !list.iter().any(|s| s.base == self.scanner) {
                        self.scanner = list.first().map(|s| s.base.clone()).unwrap_or_default();
                    }
                    (self.scanners, self.finding_scanners) = (list, false);
                }
                PrinterNews::Scanners(Err(e)) => (self.message, self.finding_scanners) = (e, false),
                PrinterNews::Reload(said) => again = Some(said),
                PrinterNews::Updated(said) => {
                    self.update_note = said;
                    self.message.clear();
                    again = Some(String::new());
                }
                PrinterNews::Said(said, lines) => {
                    self.message = said;
                    if !lines.is_empty() {
                        self.printer_lines = lines;
                    }
                }
            }
        }
        if let Some(said) = again {
            self.reload();
            self.message = said;
        }
        changed
    }

    fn scroll(&mut self, steps: i32) {
        if let Some(d) = &mut self.picker {
            return d.scroll(steps);
        }
        // Over the Screen page the wheel moves the brightness, a step at a time.
        if PAGES[self.page] == "Screen" {
            if let Some(percent) = self.brightness {
                let mut next = percent;
                for _ in 0..steps.unsigned_abs() {
                    next = light::step(next, steps < 0);
                }
                self.set_brightness(next);
                let _ = save_setting("brightness", &next.to_string());
            }
            return;
        }
        let len = self.zones.len().saturating_sub(12);
        self.scroll = (self.scroll as i64 + steps as i64 * 3).clamp(0, len as i64) as usize;
    }
}

impl Settings {
    fn picked(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Stay => {}
            Outcome::Cancel => self.picker = None,
            Outcome::Pick(path) => {
                self.picker = None;
                self.message = set_background(&path);
            }
        }
    }

    fn slider(&self) -> Option<Rect> {
        self.widgets().into_iter().find_map(|(r, w)| matches!(w, Widget::Slider(_)).then_some(r))
    }

    /// The slider taken to `x`: the nearest step of five, and the desktop told at once.
    fn slide_to(&mut self, r: Rect, x: i32) {
        let (tx, tw) = (r.x + 10, (r.w - 20).max(1));
        let raw = ((x - tx).clamp(0, tw) * 100 + tw / 2) / tw;
        let percent = ((raw as u32 + light::STEP / 2) / light::STEP * light::STEP).clamp(light::LOWEST, 100);
        if Some(percent) != self.brightness {
            self.set_brightness(percent);
        }
    }

    fn set_brightness(&mut self, percent: u32) {
        self.brightness = Some(percent);
        if let Err(e) = ipc::brightness(percent) {
            self.message = e;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_scan_gets_a_new_name_each_time() {
        use crate::settings::scan_file;
        let d = std::env::temp_dir().join(format!("desk-scans-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let dir = d.to_str().unwrap();
        let first = scan_file(dir, "pdf");
        assert!(first.starts_with(&format!("{}/scan-", dir)) && first.ends_with(".pdf"), "{}", first);
        std::fs::write(&first, b"x").unwrap();
        let second = scan_file(dir, "pdf");
        assert_ne!(first, second, "an earlier scan is never overwritten");
        assert!(scan_file(dir, "jpg").ends_with(".jpg"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_version_to_go_back_to() {
        use super::name_previous;
        assert_eq!(name_previous("b 7.1.18 20261230035809\n"), Some(("b".into(), "7.1.18 of 2026-12-30 03:58 UTC".into())));
        assert_eq!(name_previous("a ? 0\n"), Some(("a".into(), "the version before".into())));
        assert_eq!(name_previous(""), None);
    }

    #[test]
    fn what_a_page_shows_stays_on_it_and_apart() {
        use super::*;
        for page in ["Appearance", "Screen"] {
            let mut s = Settings::new(Some(page));
            s.brightness = Some(50);
            let all = s.widgets();
            assert!(all.len() > 15, "{}", page);
            for (i, (a, _)) in all.iter().enumerate() {
                assert!(a.x >= LEFT && a.x + a.w <= W && a.y + a.h <= H - 28, "{} {}: {:?}", page, i, (a.x, a.y, a.w, a.h));
                for (b, w) in &all[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    // A label's room is the whole row; only what is to be clicked counts.
                    let label = matches!(w, Widget::Text(_)) || matches!(all[i].1, Widget::Text(_));
                    assert!(apart || label, "{}: {:?} on {:?}", page, (a.x, a.y), (b.x, b.y));
                }
            }
        }
        assert!(side(PAGES.len() - 1).y + 20 <= H);
    }

    #[test]
    fn the_print_and_scan_page_offers_one_click_add_and_scanning() {
        use crate::settings::{Do, Settings, Widget};
        // The scanners side: a found scanner is listed, and the scan buttons are there.
        let mut s = Settings::new(Some("Print & Scan"));
        s.scan_tab = true;
        s.scanners = vec![moolux_desk::print::scan::Scanner { name: "HP Scanner".into(), base: "http://10.0.0.5:80/eSCL".into() }];
        s.scanner = s.scanners[0].base.clone();
        let acts: Vec<Do> = s.widgets().into_iter().filter_map(|(_, w)| if let Widget::Button(_, d, _) = w { Some(d) } else { None }).collect();
        for want in [Do::ScanTo("pdf"), Do::ScanTo("jpg"), Do::SearchScanners, Do::ScanGray, Do::ScanDpi, Do::PickScanner("http://10.0.0.5:80/eSCL".into()), Do::ScanTab(false)] {
            assert!(acts.contains(&want), "missing a button");
        }
        // Colour/grey and resolution go round.
        s.act(Do::ScanGray);
        assert!(s.scan_gray);
        let seen: Vec<u32> = (0..3).map(|_| { s.act(Do::ScanDpi); s.scan_dpi }).collect();
        assert_eq!(seen, [600, 150, 300]);
        // Nothing chosen: no scan, and it says why.
        s.scanner.clear();
        s.act(Do::ScanTo("pdf"));
        assert!(s.message.contains("no scanner"));
    }

    #[test]
    fn the_startup_list_keeps_known_programs_once_and_toggles() {
        use crate::settings::{startup_list, startup_toggled};
        assert_eq!(startup_list("files, nonsense,term,files"), ["files", "term"]);
        assert_eq!(startup_toggled("files", "term"), "files,term");
        assert_eq!(startup_toggled("files,term", "files"), "term");
        assert_eq!(startup_toggled("", "rm -rf"), "");
    }

    #[test]
    fn the_battery_limit_and_blocked_radios_are_read() {
        use crate::settings::{battery_limit, rfkill_lines};
        use std::fs;
        assert_eq!(battery_limit(&["Profile: balanced".into(), "BAT0: 85% (Charging, limit 80%)".into()]), Some(80));
        assert_eq!(battery_limit(&["no battery detected".into()]), None);
        let d = std::env::temp_dir().join(format!("desk-rfkill-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for (n, kind, soft, hard) in [("rfkill0", "wlan", "1", "0"), ("rfkill1", "bluetooth", "0", "0"), ("rfkill2", "wwan", "0", "1")] {
            fs::create_dir_all(d.join(n)).unwrap();
            for (f, v) in [("type", kind), ("soft", soft), ("hard", hard)] {
                fs::write(d.join(n).join(f), format!("{}\n", v)).unwrap();
            }
        }
        assert_eq!(rfkill_lines(&d), ["wlan is off (blocked by software)", "wwan is off (switch on the computer)"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_firewall_preset_is_read_from_its_file() {
        use crate::settings::firewall_profile;
        let file = |t: &str| Some(format!("# MooLux firewall\n{}", t));
        assert_eq!(firewall_profile(&None), None);
        assert_eq!(firewall_profile(&file("")), Some("public"));
        assert_eq!(firewall_profile(&file("allow 5353/udp\nallow 22/tcp\n")), Some("home"));
        assert_eq!(firewall_profile(&file("allow 22/tcp\nallow 80/tcp\n")), None);
    }

    use super::{device_line, mark, progress_lines};

    #[test]
    fn progress_is_shown_as_a_bar_and_a_result() {
        assert!(progress_lines("").is_empty());
        let l = progress_lines("downloading 50 50 of 100 MiB\n");
        assert_eq!(l, ["downloading [##########----------] 50%", "50 of 100 MiB"]);
        assert_eq!(progress_lines("downloading 999 x").len(), 2);
        assert_eq!(progress_lines("done 100 1.0 is ready"), ["Ready: 1.0 is ready"]);
        assert_eq!(progress_lines("failed 0 not signed"), ["Failed: not signed"]);
    }

    #[test]
    fn sound_device_lines() {
        let mut lines = vec!["* auto".to_string(), "  1 PCH: ALC Analog".to_string()];
        assert_eq!(device_line(&lines[1]), Some((false, Some(1), "PCH: ALC Analog".to_string())));
        mark(&mut lines, Some(1));
        assert_eq!(lines, ["  auto", "* 1 PCH: ALC Analog"]);
    }
}
