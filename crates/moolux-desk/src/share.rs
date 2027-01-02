//! Share on Wi-Fi: a window with the code a phone scans to fetch a file or folder, or to
//! send files here. Sharing lasts as long as the window (see the `moolux-share` crate).

use std::path::{Path, PathBuf};
use std::time::Duration;

use moolux_share::{qr, Mode, Progress, Share as Server, Transfer};

use crate::app::{App, Press};
use crate::canvas::{Canvas, GLYPH_H};
use crate::keys::bytes_for;
use crate::theme;
use crate::ui::{self, Rect};

const W: i32 = 460;
const H: i32 = 600;
const CODE: i32 = 264;
const CODE_Y: i32 = 62;
const LIST_Y: i32 = CODE_Y + CODE + 108;
const SHOWN: usize = 4;
/// Forgotten windows do not share for ever.
const IDLE: Duration = Duration::from_secs(600);

pub struct Share {
    mode: Mode,
    server: Result<Server, String>,
    transfers: Vec<Transfer>,
    was_running: bool,
    copied: bool,
    finished: bool,
}

/// What `desk share [--receive] PATH` asks for.
fn wanted(args: &[String]) -> Result<Mode, String> {
    match args {
        [flag, dir] if flag == "--receive" => Ok(Mode::Receive(PathBuf::from(dir))),
        [path] if path != "--receive" => Ok(Mode::Send(PathBuf::from(path))),
        _ => Err("usage: desk share FILE_OR_DIR | --receive DIR".into()),
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    crate::app::run(&mut Share::new(wanted(args)?))
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{} B", bytes),
        1024..=1_048_575 => format!("{} KB", bytes >> 10),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", bytes as f64 / 1_073_741_824.0),
    }
}

fn line(t: &Transfer) -> String {
    let how = match (t.progress, t.total) {
        (Progress::Done, _) => format!("done, {}", size(t.bytes)),
        (Progress::Failed, _) => "failed".into(),
        (Progress::Running, Some(total)) => format!("{}%", t.bytes * 100 / total.max(1)),
        (Progress::Running, None) => size(t.bytes),
    };
    format!("{}  {}", ui::clip(&t.name, 34), how)
}

/// The buttons at the bottom: copy, stop or start again, close.
fn buttons() -> [Rect; 3] {
    [0, 1, 2].map(|i| Rect { x: 16 + i * 146, y: H - 48, w: 136, h: 32 })
}

impl Share {
    fn new(mode: Mode) -> Share {
        let server = Server::start(mode.clone(), 0, Some(IDLE));
        Share { mode, was_running: server.is_ok(), server, transfers: Vec::new(), copied: false, finished: false }
    }

    fn running(&self) -> bool {
        self.server.as_ref().is_ok_and(Server::running)
    }

    fn press(&mut self, button: usize) {
        match button {
            0 => {
                if let Some(s) = self.server.as_ref().ok().filter(|s| s.running()) {
                    crate::clip::copy(s.url());
                    self.copied = true;
                }
            }
            1 => {
                if self.running() {
                    if let Ok(s) = &self.server {
                        s.stop();
                    }
                } else {
                    // A new address: whoever had the old one has to be given this one.
                    *self = Share::new(self.mode.clone());
                }
            }
            _ => self.finished = true,
        }
    }
}

impl App for Share {
    fn size(&self) -> (i32, i32) {
        (W, H)
    }

    fn title(&self) -> String {
        "Share on Wi-Fi".into()
    }

    fn draw(&mut self, c: &mut Canvas) {
        c.fill(0, 0, c.w, c.h, ui::BACK);
        let name = |p: &Path| ui::clip(&p.file_name().unwrap_or(p.as_os_str()).to_string_lossy(), 32);
        let (title, hint) = match &self.mode {
            Mode::Send(p) => (format!("Send {}", name(p)), "Scan with the phone's camera to fetch it."),
            Mode::Receive(p) => (format!("Receive into {}", name(p)), "Scan with the phone's camera to send files here."),
        };
        c.text(16, 14, &title, ui::TEXT);
        c.text(16, 14 + GLYPH_H + 6, hint, ui::DIM);
        let x = (W - CODE) / 2;
        let running = self.running();
        let code = self.server.as_ref().ok().filter(|_| running).and_then(|s| qr::encode(s.url()));
        match &code {
            // Black on white in every theme: phones read nothing else reliably.
            Some(code) => theme::as_is(|| {
                c.fill(x, CODE_Y, CODE, CODE, 0xffffff);
                let n = code.len() as i32;
                let dot = CODE / (n + 8);
                let edge = (CODE - n * dot) / 2;
                for (r, row) in code.iter().enumerate() {
                    for (i, dark) in row.iter().enumerate() {
                        if *dark {
                            c.fill(x + edge + i as i32 * dot, CODE_Y + edge + r as i32 * dot, dot, dot, 0x000000);
                        }
                    }
                }
            }),
            None => {
                c.fill(x, CODE_Y, CODE, CODE, ui::FIELD);
                let text = if self.server.is_err() { "Cannot share" } else { "Sharing has stopped" };
                c.text(x + (CODE - crate::canvas::text_width(text)) / 2, CODE_Y + (CODE - GLYPH_H) / 2, text, ui::DIM);
            }
        }
        let mut y = CODE_Y + CODE + 10;
        match &self.server {
            Ok(s) if running => {
                let (base, secret) = s.url().trim_end_matches('/').rsplit_once('/').unwrap_or((s.url(), ""));
                c.mono(16, y, &format!("{}/", base), ui::TEXT);
                c.mono(16, y + GLYPH_H + 2, &format!("{}/", secret), ui::TEXT);
            }
            Ok(_) => c.text(16, y, "Start again makes a new address.", ui::DIM),
            Err(e) => c.text(16, y, &ui::clip(e.split(" (os error").next().unwrap_or(e), 54), ui::WARN),
        }
        y += 2 * GLYPH_H + 10;
        c.text(16, y, "Only who has this address can use it.", ui::DIM);
        c.text(16, y + GLYPH_H + 2, "Not encrypted: do not use it on a network you do not trust.", ui::NOTE);
        for (i, t) in self.transfers.iter().rev().take(SHOWN).enumerate() {
            let colour = match t.progress {
                Progress::Failed => ui::WARN,
                _ => ui::TEXT,
            };
            c.text(16, LIST_Y + i as i32 * (GLYPH_H + 5), &line(t), colour);
        }
        if self.transfers.is_empty() {
            let on = std::fs::metadata("/etc/firewall.conf").is_ok();
            if let Some(s) = self.server.as_ref().ok().filter(|_| running && on) {
                c.text(16, LIST_Y, &format!("The firewall is on and may block port {}.", s.port()), ui::NOTE);
            }
        }
        let [copy, stop, close] = buttons();
        ui::button(c, copy, if self.copied { "Copied" } else { "Copy address" }, ui::BUTTON);
        ui::button(c, stop, if running { "Stop" } else { "Start again" }, if running { ui::WARN } else { ui::ACCENT });
        ui::button(c, close, "Close", ui::BUTTON);
    }

    fn key(&mut self, p: Press) {
        if bytes_for(p.code, p.mods, p.locked, false).as_slice() == [0x1b] {
            self.finished = true;
        }
    }

    fn click(&mut self, x: i32, y: i32, _double: bool) {
        if let Some(i) = buttons().iter().position(|b| b.has(x, y)) {
            self.press(i);
        }
    }

    fn tick(&self) -> Option<Duration> {
        Some(Duration::from_millis(500))
    }

    fn ready(&mut self) -> bool {
        let running = self.running();
        let now = self.server.as_ref().map(Server::transfers).unwrap_or_default();
        let key = |list: &[Transfer]| list.iter().rev().take(SHOWN).map(line).collect::<Vec<_>>();
        let changed = running != self.was_running || now.len() != self.transfers.len() || key(&now) != key(&self.transfers);
        (self.transfers, self.was_running) = (now, running);
        changed
    }

    fn done(&self) -> bool {
        self.finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(matches!(wanted(&v(&["/a b"])), Ok(Mode::Send(p)) if p == Path::new("/a b")));
        assert!(matches!(wanted(&v(&["--receive", "/d"])), Ok(Mode::Receive(p)) if p == Path::new("/d")));
        assert!(wanted(&v(&["--receive"])).is_err() && wanted(&[]).is_err());
    }

    #[test]
    fn stop_and_start_again_change_the_address() {
        let mut s = Share::new(Mode::Send(std::env::temp_dir()));
        let first = s.server.as_ref().unwrap().url().to_string();
        assert!(qr::encode(&first).is_some());
        s.press(1);
        assert!(!s.running() && s.ready());
        s.press(1);
        assert!(s.running());
        assert_ne!(s.server.as_ref().unwrap().url(), first);
        let mut px = vec![0; (W * H) as usize];
        let mut c = Canvas { px: &mut px, w: W, h: H };
        s.draw(&mut c);
    }
}
