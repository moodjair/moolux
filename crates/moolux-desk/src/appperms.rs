//! What a program from Software may reach: the camera, the microphone, the network and the
//! user's home folder. Everything is allowed until it is switched off for one program
//! (`desk app-permission ID camera off`), and the choice is kept in the user's own
//! `~/.config/moolux/app-permissions`, one `ID PERMISSION=on|off` a line. It can only take
//! things away: a line that does not parse changes nothing, and the file is read as text of
//! a limited size, whoever wrote it.

use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Perm {
    Camera,
    Microphone,
    Network,
    Home,
}

pub const ALL: [Perm; 4] = [Perm::Camera, Perm::Microphone, Perm::Network, Perm::Home];

impl Perm {
    pub fn name(self) -> &'static str {
        match self {
            Perm::Camera => "camera",
            Perm::Microphone => "microphone",
            Perm::Network => "network",
            Perm::Home => "home",
        }
    }

    pub fn parse(text: &str) -> Option<Perm> {
        ALL.into_iter().find(|p| p.name() == text)
    }
}

/// What one program may do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Permissions {
    pub camera: bool,
    pub microphone: bool,
    pub network: bool,
    pub home: bool,
}

impl Default for Permissions {
    fn default() -> Self {
        Permissions { camera: true, microphone: true, network: true, home: true }
    }
}

impl Permissions {
    pub fn get(&self, p: Perm) -> bool {
        match p {
            Perm::Camera => self.camera,
            Perm::Microphone => self.microphone,
            Perm::Network => self.network,
            Perm::Home => self.home,
        }
    }

    fn put(&mut self, p: Perm, on: bool) {
        match p {
            Perm::Camera => self.camera = on,
            Perm::Microphone => self.microphone = on,
            Perm::Network => self.network = on,
            Perm::Home => self.home = on,
        }
    }

    /// The device files of `/dev` (names below it, such as `video0` and `snd/pcmC0D0c`)
    /// that this program must not see.
    pub fn hidden<'a>(&self, devices: &'a [String]) -> Vec<&'a str> {
        devices
            .iter()
            .filter(|d| {
                let name = d.rsplit('/').next().unwrap_or("");
                let camera = !self.camera && (name.starts_with("video") || name.starts_with("media")) && name.bytes().last().is_some_and(|b| b.is_ascii_digit());
                // The capture side of a sound card: `pcmC0D0c` (play is `...p`), and the controls
                // and sequencer stay.
                let mic = !self.microphone && name.starts_with("pcmC") && name.ends_with('c');
                camera || mic
            })
            .map(String::as_str)
            .collect()
    }
}

fn path(home: &str) -> PathBuf {
    PathBuf::from(home).join(".config/moolux/app-permissions")
}

/// The choices for `id` in `text`: the last line for a permission counts.
pub fn parse(text: &str, id: &str) -> Permissions {
    let mut out = Permissions::default();
    for line in text.lines() {
        let Some((who, setting)) = line.trim().split_once(' ') else { continue };
        let Some((name, value)) = setting.trim().split_once('=') else { continue };
        if who != id {
            continue;
        }
        if let (Some(p), on) = (Perm::parse(name.trim()), value.trim()) {
            match on {
                "on" => out.put(p, true),
                "off" => out.put(p, false),
                _ => {}
            }
        }
    }
    out
}

fn read(home: &str) -> String {
    use std::io::Read;
    let mut text = String::new();
    if let Ok(f) = fs::File::open(path(home)) {
        let _ = f.take(64 << 10).read_to_string(&mut text);
    }
    text
}

pub fn load(home: &str, id: &str) -> Permissions {
    parse(&read(home), id)
}

/// The text with `id`'s `p` set: its old lines go, a switched-on permission leaves no line.
pub fn with(text: &str, id: &str, p: Perm, on: bool) -> String {
    let mut out: Vec<String> = text
        .lines()
        .filter(|l| l.trim().split_once(' ').is_none_or(|(who, s)| who != id || s.trim().split_once('=').is_none_or(|(n, _)| n.trim() != p.name())))
        .map(String::from)
        .collect();
    if !on {
        out.push(format!("{} {}=off", id, p.name()));
    }
    out.into_iter().map(|l| l + "\n").collect()
}

pub fn set(home: &str, id: &str, p: Perm, on: bool) -> Result<(), String> {
    let file = path(home);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    }
    fs::write(&file, with(&read(home), id, p, on)).map_err(|e| format!("{}: {}", file.display(), e))
}

/// `desk app-permission ID [camera|microphone|network|home on|off]`: show, or set.
pub fn command(args: &[String]) -> Result<(), String> {
    let id = args.first().filter(|id| crate::apps::find(id).is_some()).ok_or("usage: desk app-permission ID [camera|microphone|network|home on|off]")?;
    let home = std::env::var("HOME").map_err(|_| "no HOME".to_string())?;
    match args.get(1..) {
        Some([name, value]) => {
            let p = Perm::parse(name).ok_or("the permissions are camera, microphone, network and home")?;
            let on = match value.as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("say on or off".into()),
            };
            set(&home, id, p, on)?;
            println!("{}: {} {}", id, p.name(), if on { "on" } else { "off" });
        }
        Some([]) | None => {
            let now = load(&home, id);
            for p in ALL {
                println!("{} {}", p.name(), if now.get(p) { "on" } else { "off" });
            }
        }
        _ => return Err("usage: desk app-permission ID [camera|microphone|network|home on|off]".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_allowed_until_it_is_switched_off() {
        assert_eq!(parse("", "vlc"), Permissions::default());
        let text = "vlc camera=off\nvlc network=off\nfirefox home=off\nvlc microphone=maybe\nnonsense\nvlc camera=on\n";
        let vlc = parse(text, "vlc");
        // The last line counts; a bad value changes nothing; others' lines are theirs.
        assert!(vlc.camera && vlc.microphone && vlc.home && !vlc.network);
        assert!(!parse(text, "firefox").home && parse(text, "firefox").network);
    }

    #[test]
    fn a_choice_replaces_the_old_one_and_on_leaves_no_line() {
        let text = with("", "vlc", Perm::Camera, false);
        assert_eq!(text, "vlc camera=off\n");
        let text = with(&text, "vlc", Perm::Network, false);
        let text = with(&text, "firefox", Perm::Camera, false);
        let text = with(&text, "vlc", Perm::Camera, true);
        assert_eq!(text, "vlc network=off\nfirefox camera=off\n");
        // Twice off is one line.
        assert_eq!(with(&with("", "vlc", Perm::Home, false), "vlc", Perm::Home, false), "vlc home=off\n");
    }

    #[test]
    fn the_devices_a_program_may_not_see() {
        let dev: Vec<String> = ["video0", "video12", "media0", "videobuf", "null", "snd/pcmC0D0c", "snd/pcmC0D0p", "snd/controlC0", "snd/timer"].map(String::from).to_vec();
        let all = Permissions::default();
        assert!(all.hidden(&dev).is_empty());
        let no_cam = Permissions { camera: false, ..all };
        assert_eq!(no_cam.hidden(&dev), ["video0", "video12", "media0"]);
        let no_mic = Permissions { microphone: false, ..all };
        // Playing and the mixer controls are not the microphone.
        assert_eq!(no_mic.hidden(&dev), ["snd/pcmC0D0c"]);
    }

    #[test]
    fn names_of_permissions() {
        for p in ALL {
            assert_eq!(Perm::parse(p.name()), Some(p));
        }
        assert_eq!(Perm::parse("Camera"), None);
    }
}
