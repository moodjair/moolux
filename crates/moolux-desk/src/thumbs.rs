//! Small pictures of pictures, for the icon view of the file manager. They are read in
//! another thread, one at a time, so that a folder of photos opens at once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Larger files keep the plain icon: decoding them takes more memory than it is worth.
const LARGEST: u64 = 25 << 20;
/// How many are remembered before all are forgotten and read again as needed.
const KEPT: usize = 600;

/// A file, when it was last changed, and the box it was fitted into.
type Key = (PathBuf, i64, (i32, i32));

pub struct Thumb {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

#[derive(Default)]
pub struct Thumbs {
    /// None: being read, or not a picture that can be shown.
    cache: HashMap<Key, Option<Rc<Thumb>>>,
    worker: Option<(Sender<Key>, Receiver<(Key, Option<Thumb>)>)>,
    waiting: usize,
}

impl Thumbs {
    /// The picture of a file fitted into `size`, if it has been read; asked for if not.
    pub fn get(&mut self, path: &Path, modified: i64, size: (i32, i32)) -> Option<Rc<Thumb>> {
        let key = (path.to_path_buf(), modified, size);
        if let Some(found) = self.cache.get(&key) {
            return found.clone();
        }
        if self.cache.len() >= KEPT && self.waiting == 0 {
            self.cache.clear();
        }
        let (ask, _) = self.worker.get_or_insert_with(start);
        if ask.send(key.clone()).is_ok() {
            self.waiting += 1;
            self.cache.insert(key, None);
        }
        None
    }

    /// Take what has been read; true if there is something new to show.
    pub fn take(&mut self) -> bool {
        let Some((_, done)) = &self.worker else { return false };
        let mut news = false;
        while let Ok((key, thumb)) = done.try_recv() {
            self.waiting = self.waiting.saturating_sub(1);
            news |= thumb.is_some();
            self.cache.insert(key, thumb.map(Rc::new));
        }
        news
    }

    pub fn waiting(&self) -> bool {
        self.waiting > 0
    }
}

fn start() -> (Sender<Key>, Receiver<(Key, Option<Thumb>)>) {
    let (ask, asked) = channel::<Key>();
    let (answer, done) = channel();
    std::thread::spawn(move || {
        for key in asked {
            let thumb = read(&key.0, key.2);
            if answer.send((key, thumb)).is_err() {
                return;
            }
        }
    });
    (ask, done)
}

fn read(path: &Path, (w, h): (i32, i32)) -> Option<Thumb> {
    // Only ordinary files: opening a pipe would hang.
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() <= LARGEST)?;
    drop(meta);
    let picture = moolux_picture::decode(path.to_str()?).ok()?;
    let small = moolux_picture::fit(&picture, w.max(1) as usize, h.max(1) as usize);
    let px = small.rgb.chunks_exact(3).map(|c| u32::from_be_bytes([0, c[0], c[1], c[2]])).collect();
    Some(Thumb { w: small.width as i32, h: small.height as i32, px })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_aside_and_others_are_left_alone() {
        let dir = std::env::temp_dir().join(format!("thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (red, text) = (dir.join("red.png"), dir.join("not.png"));
        moolux_picture::encode_png(std::fs::File::create(&red).unwrap(), 40, 20, &[200, 10, 20].repeat(800)).unwrap();
        std::fs::write(&text, "not a picture").unwrap();
        let mut thumbs = Thumbs::default();
        assert!(thumbs.get(&red, 1, (20, 18)).is_none() && thumbs.get(&text, 1, (20, 18)).is_none());
        for _ in 0..500 {
            thumbs.take();
            if !thumbs.waiting() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let t = thumbs.get(&red, 1, (20, 18)).expect("read");
        assert_eq!((t.w, t.h, t.px[0]), (20, 10, 0xc80a14));
        assert!(thumbs.get(&text, 1, (20, 18)).is_none() && !thumbs.waiting());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
