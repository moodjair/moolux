//! The privacy indicator: a small red notice in the corner while a program records from the
//! microphone or holds the camera open, so that nobody listens or watches unseen.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use super::State;
use crate::canvas::{text_width, Canvas};
use crate::ui::Rect;

const LOOK: Duration = Duration::from_secs(2);
const RED: u32 = 0xd32f2f;

#[derive(Default)]
pub struct Privacy {
    looked: Option<Instant>,
    pub mic: bool,
    pub camera: bool,
}

/// Is a capture stream of any sound card running? (`/proc/asound/cardN/pcmMc/subK/status`)
pub fn mic_active(asound: &Path) -> bool {
    let cards = fs::read_dir(asound).into_iter().flatten().flatten();
    cards.filter(|c| c.file_name().to_string_lossy().starts_with("card")).any(|card| {
        fs::read_dir(card.path()).into_iter().flatten().flatten().filter(|p| {
            let n = p.file_name().to_string_lossy().into_owned();
            n.starts_with("pcm") && n.ends_with('c')
        }).any(|pcm| {
            fs::read_dir(pcm.path()).into_iter().flatten().flatten().any(|sub| fs::read_to_string(sub.path().join("status")).is_ok_and(|s| s.contains("RUNNING")))
        })
    })
}

/// Does any process hold a video device open? (`/proc/PID/fd/N` pointing at `/dev/video*`)
pub fn camera_in_use(proc_dir: &Path) -> bool {
    fs::read_dir(proc_dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())).any(|p| {
        fs::read_dir(p.path().join("fd")).into_iter().flatten().flatten().any(|fd| fs::read_link(fd.path()).is_ok_and(|t| t.to_string_lossy().starts_with("/dev/video")))
    })
}

/// What the notice says.
pub fn label(mic: bool, camera: bool) -> Option<&'static str> {
    match (mic, camera) {
        (false, false) => None,
        (true, false) => Some("Microphone in use"),
        (false, true) => Some("Camera in use"),
        (true, true) => Some("Camera and microphone in use"),
    }
}

impl State {
    pub(super) fn privacy_tick(&mut self) {
        let p = &mut self.ext.privacy;
        if p.looked.is_some_and(|t| t.elapsed() < LOOK) {
            return;
        }
        p.looked = Some(Instant::now());
        // Without a video device there is nothing to scan the processes for.
        let has_camera = fs::read_dir("/dev").into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("video"));
        let now = (mic_active(Path::new("/proc/asound")), has_camera && camera_in_use(Path::new("/proc")));
        if now != (p.mic, p.camera) {
            (p.mic, p.camera) = now;
            self.dirty = true;
        }
    }

    pub(super) fn draw_privacy(&self, c: &mut Canvas) {
        let Some(text) = label(self.ext.privacy.mic, self.ext.privacy.camera) else { return };
        if self.greeting() {
            return;
        }
        let w = text_width(text) + 40;
        let r = Rect { x: self.screen.0 - w - 12, y: self.top_inset() + 4, w, h: 26 };
        c.round(r.x, r.y, r.w, r.h, 13, RED);
        c.round(r.x + 10, r.y + 9, 8, 8, 4, 0xffffff);
        c.text(r.x + 26, r.y + 5, text, 0xffffff);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("desk-privacy-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_running_capture_stream_is_a_microphone_in_use() {
        let d = scratch("mic");
        let sub = d.join("card0/pcm0c/sub0");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(d.join("card0/pcm0p/sub0")).unwrap();
        // A playing stream is not the microphone.
        fs::write(d.join("card0/pcm0p/sub0/status"), "state: RUNNING\n").unwrap();
        fs::write(sub.join("status"), "closed\n").unwrap();
        assert!(!mic_active(&d));
        fs::write(sub.join("status"), "state: RUNNING\nowner_pid: 7\n").unwrap();
        assert!(mic_active(&d));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_process_holding_a_video_device_is_the_camera_in_use() {
        let d = scratch("cam");
        fs::create_dir_all(d.join("12/fd")).unwrap();
        fs::create_dir_all(d.join("self/fd")).unwrap();
        std::os::unix::fs::symlink("/dev/null", d.join("12/fd/3")).unwrap();
        assert!(!camera_in_use(&d));
        std::os::unix::fs::symlink("/dev/video0", d.join("12/fd/4")).unwrap();
        assert!(camera_in_use(&d));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_notice_names_what_is_in_use() {
        assert_eq!(label(false, false), None);
        assert_eq!(label(true, false), Some("Microphone in use"));
        assert_eq!(label(true, true), Some("Camera and microphone in use"));
    }
}
