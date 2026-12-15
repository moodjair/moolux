//! Recording the screen (Ctrl+Alt+Shift+R): ten pictures a second are handed to a
//! program of the user's own, which writes the file.

use std::io::Write;
use std::process::Stdio;
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::time::Instant;

use super::State;
use crate::canvas::Canvas;
use crate::recorder::FPS;

pub struct Recording {
    frames: SyncSender<(u32, Vec<u32>)>,
    started: Instant,
    /// Tenths of a second handed over so far.
    sent: u64,
    size: (i32, i32),
    /// The second last shown on the panel.
    shown: u64,
}

impl State {
    pub(super) fn toggle_recording(&mut self) {
        if self.recording.is_some() {
            return self.stop_recording();
        }
        let Some(session) = &self.session else { return };
        let size = self.screen;
        let (w, h) = (size.0.to_string(), size.1.to_string());
        // With the microphone when Settings -> Sound says so.
        let sound = super::setting(Some(&session.user.home), "record-audio=").as_deref() == Some("on");
        let mut args = vec!["record", w.as_str(), h.as_str()];
        if sound {
            args.push("audio");
        }
        let mut command = session.command(&args);
        let child = command.stdin(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(e) => return self.notify(format!("recording: {}", e)),
        };
        let Some(mut pipe) = child.stdin.take() else { return };
        // Writing waits for the encoder, so it has a thread of its own.
        let (frames, incoming) = sync_channel::<(u32, Vec<u32>)>(1);
        // It is not one of the applications that logging out ends: it has a file to finish.
        std::thread::spawn(move || {
            for (count, pixels) in incoming {
                // SAFETY: any u32 is four valid bytes, and bytes need no alignment.
                let bytes = unsafe { pixels.align_to::<u8>().1 };
                if pipe.write_all(&count.to_le_bytes()).and_then(|()| pipe.write_all(bytes)).is_err() {
                    break;
                }
            }
            drop(pipe);
            let _ = child.wait();
        });
        self.recording = Some(Recording { frames, started: Instant::now(), sent: 0, size, shown: 0 });
        self.flash("Recording: Ctrl+Alt+Shift+R stops".into());
    }

    /// Closing the channel ends the thread, then the program's input, then the file.
    pub(super) fn stop_recording(&mut self) {
        if self.recording.take().is_some() {
            self.dirty = true;
        }
    }

    /// Hand over the picture for the time that has passed.
    pub(super) fn record_tick(&mut self, frame: &[u32]) {
        let Some(r) = &mut self.recording else { return };
        if r.size != self.screen {
            return self.stop_recording();
        }
        let now = r.started.elapsed();
        // The clock on the panel moves each second.
        if now.as_secs() != r.shown {
            r.shown = now.as_secs();
            self.dirty = true;
        }
        let due = (now.as_millis() as u64 * FPS as u64 / 1000).saturating_sub(r.sent);
        if due == 0 {
            return;
        }
        match r.frames.try_send((due.min(u32::MAX as u64) as u32, frame.to_vec())) {
            Ok(()) => r.sent += due,
            // The encoder is behind: the next picture stands for this time too.
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => {
                self.stop_recording();
                self.notify("The recording ended".into());
            }
        }
    }

    /// A red dot and the time, on the panel.
    pub(super) fn draw_recording(&self, c: &mut Canvas) {
        let Some(r) = &self.recording else { return };
        let seconds = r.started.elapsed().as_secs();
        let (x, y) = (self.bell_x() - 74, self.bar_top());
        if seconds % 2 == 0 {
            c.circle(x, y + super::PANEL_H / 2, 5, 0xe04848);
        }
        c.text(x + 10, y + 9, &format!("{}:{:02}", seconds / 60, seconds % 60), 0xe0e0e0);
    }
}
