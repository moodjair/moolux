//! The taskbar's shortcuts, which the user pins, removes and reorders, and the shortcuts
//! put on the desktop. They are written by helpers that run as the session's user.

use std::fs;

use wayland_server::Resource;

use super::{menu, Popup, State, QUICK};

/// No more than these fit beside the windows.
const MOST: usize = 10;

/// The program and its arguments of each shortcut, in order.
pub(super) struct Pins {
    pub list: Vec<Vec<String>>,
    /// The programs started by the desktop, to know which one a window belongs to.
    pub launched: Vec<(u32, Vec<String>)>,
    /// The menu's programs by name, for the desktop's shortcuts; read when `~/Desktop` changes.
    pub programs: Vec<(String, Vec<String>)>,
}

impl Default for Pins {
    fn default() -> Pins {
        Pins { list: QUICK.iter().map(|q| vec![q.0.to_string()]).collect(), launched: Vec::new(), programs: Vec::new() }
    }
}

/// `pinned=` of `~/.desk.conf`: shortcuts apart by `|`, arguments by tabs.
fn parse(text: &str) -> Vec<Vec<String>> {
    text.split('|').filter(|p| !p.is_empty()).take(MOST).map(|p| p.split('\t').map(String::from).collect()).collect()
}

fn format(list: &[Vec<String>]) -> String {
    list.iter().map(|p| p.join("\t")).collect::<Vec<_>>().join("|")
}

/// The parent of a process, from `/proc/PID/stat`.
fn parent(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// What a right click was on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// A shortcut of the taskbar, by its place.
    Panel(usize),
    /// An entry of the start menu, by its place in the menu's list.
    Entry(usize),
}

/// The icon of a shortcut.
pub(super) fn icon(args: &[String]) -> &str {
    match args.first().map(String::as_str) {
        Some("files") if args.len() == 1 => "folder",
        Some("osk") => "keyboard",
        _ => menu::icon(args),
    }
}

impl State {
    /// The shortcuts of the user who logged in.
    pub(super) fn load_pins(&mut self, saved: Option<String>) {
        self.pins = Pins::default();
        if let Some(saved) = saved {
            self.pins.list = parse(&saved);
        }
    }

    fn set_pins(&mut self, list: Vec<Vec<String>>) {
        self.pins.list = list;
        let value = format(&self.pins.list);
        self.helper(&["save-pins", &value]);
        self.dirty = true;
    }

    pub(super) fn helper(&mut self, args: &[&str]) {
        let Some(session) = &self.session else { return };
        match session.command(args).spawn() {
            Ok(child) => self.children.push(child),
            Err(e) => self.notify(format!("cannot save: {}", e)),
        }
    }

    /// What started a window: its program, or a parent of it, was launched by the desktop.
    pub(super) fn program_of(&self, window: usize) -> Option<Vec<String>> {
        let client = self.windows.get(window)?.surface.client()?;
        let mut pid = client.get_credentials(&self.display).ok()?.pid as u32;
        for _ in 0..8 {
            if let Some((_, args)) = self.pins.launched.iter().rev().find(|l| l.0 == pid) {
                return Some(args.clone());
            }
            pid = parent(pid)?;
        }
        None
    }

    pub(super) fn is_pinned(&self, args: &[String]) -> bool {
        self.pins.list.iter().any(|p| p == args)
    }

    pub(super) fn toggle_pin(&mut self, args: Vec<String>) {
        let mut list = self.pins.list.clone();
        match list.iter().position(|p| *p == args) {
            Some(k) => {
                list.remove(k);
            }
            None if list.len() < MOST => list.push(args),
            None => return self.notify("The taskbar is full: unpin something first".into()),
        }
        self.set_pins(list);
    }

    pub(super) fn open_pin_menu(&mut self, target: Target, x: i32, y: i32) {
        (self.menu, self.popup, self.dirty) = (false, Some(Popup::Pin(target, x, y)), true);
    }

    pub(super) fn pin_items(&self, target: Target) -> Vec<&'static str> {
        match target {
            Target::Panel(_) => vec!["Open", "Move left", "Move right", "Unpin"],
            Target::Entry(i) => {
                let pinned = self.entry_args(i).is_some_and(|a| self.is_pinned(&a));
                vec![if pinned { "Unpin from taskbar" } else { "Pin to taskbar" }, "Add to desktop"]
            }
        }
    }

    pub(super) fn pin_click(&mut self, target: Target, item: usize) {
        match target {
            Target::Panel(k) => {
                let mut list = self.pins.list.clone();
                if k >= list.len() {
                    return;
                }
                match item {
                    0 => {
                        let args = list[k].clone();
                        return self.launch(&args.iter().map(String::as_str).collect::<Vec<_>>());
                    }
                    1 if k > 0 => list.swap(k, k - 1),
                    2 if k + 1 < list.len() => list.swap(k, k + 1),
                    3 => {
                        list.remove(k);
                    }
                    _ => return,
                }
                self.set_pins(list);
            }
            Target::Entry(i) => {
                let Some(args) = self.entry_args(i) else { return };
                match item {
                    0 => self.toggle_pin(args),
                    1 => {
                        let label = self.start_menu.entries[i].label.clone();
                        self.helper(&["add-shortcut", &label]);
                    }
                    _ => {}
                }
            }
        }
    }

    fn entry_args(&self, i: usize) -> Option<Vec<String>> {
        self.start_menu.entries.get(i).map(|e| e.args.clone())
    }
}

/// `desk add-shortcut NAME`, as the user: `~/Desktop/NAME.desktop`. The desktop starts
/// what the menu calls NAME; nothing in the file is ever run.
pub fn add_shortcut(args: &[String]) -> Result<(), String> {
    let name = args.first().filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.')).ok_or("add-shortcut NAME")?;
    let dir = std::path::PathBuf::from(std::env::var("HOME").map_err(|_| "no home")?).join("Desktop");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{}.desktop", name));
    let text = std::format!("[Desktop Entry]\nType=Application\nName={}\n", name);
    match fs::OpenOptions::new().write(true).create_new(true).open(file) {
        Ok(mut f) => std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_saved_and_read_back() {
        let list = vec![vec!["files".to_string()], vec!["app".into(), "artcraft".into(), "--entry".into(), "/home/a b/x".into()]];
        assert_eq!(parse(&format(&list)), list);
        assert!(parse("").is_empty());
        assert_eq!(Pins::default().list.len(), QUICK.len());
        assert_eq!(icon(&["osk".to_string()]), "keyboard");
        assert_eq!(parent(std::process::id()), Some(std::os::unix::process::parent_id()));
    }
}
