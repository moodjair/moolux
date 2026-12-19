//! Copying, moving, unpacking and packing on a thread of their own, so that the window keeps
//! answering: how far they are is shown in its bottom bar, with a button to stop them.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{free_name, human};

/// Copied a piece at a time: between pieces a cancel is seen and the count moves on.
const PIECE: usize = 1 << 20;
/// Written to the disk this often, so that the count is what reached it, not what waits in
/// memory to be written to a slow stick.
const FLUSH: u64 = 32 << 20;

/// What to do when a name is already taken in the folder pasted into.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Policy {
    /// Say that it is there (moving) or take a free name (copying).
    Fail,
    /// Keep both: the new one gets a free name.
    Keep,
    /// Put the new one in the place of the old.
    Replace,
    /// Leave that one out.
    Skip,
}

impl Policy {
    /// What drag and drop and other quiet pastes do.
    pub fn quiet(cut: bool) -> Policy {
        if cut { Policy::Fail } else { Policy::Keep }
    }
}

/// What a job and the window share.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// 0 when it cannot be known beforehand (packing and unpacking).
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// The file being worked on.
    pub current: Mutex<String>,
}

pub struct Job {
    pub what: &'static str,
    pub progress: Arc<Progress>,
    started: Instant,
    thread: Option<JoinHandle<String>>,
}

impl Job {
    fn start(what: &'static str, work: impl FnOnce(&Progress) -> String + Send + 'static) -> Job {
        let progress = Arc::new(Progress::default());
        let shared = progress.clone();
        Job { what, progress, started: Instant::now(), thread: Some(std::thread::spawn(move || work(&shared))) }
    }

    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// What it has to say at its end; waits for it.
    pub fn end(&mut self) -> String {
        self.thread.take().and_then(|t| t.join().ok()).unwrap_or_else(|| "the file operation failed".into())
    }

    pub fn cancel(&self) {
        self.progress.cancel.store(true, Relaxed);
    }

    /// The part done, when the whole is known.
    pub fn part(&self) -> Option<f64> {
        let total = self.progress.total.load(Relaxed);
        (total > 0).then(|| (self.progress.done.load(Relaxed) as f64 / total as f64).min(1.0))
    }

    /// "Copying film.mkv  45%  12.0 MB/s".
    pub fn line(&self) -> String {
        let done = self.progress.done.load(Relaxed);
        let name = self.progress.current.lock().map(|n| n.clone()).unwrap_or_default();
        let speed = (done as f64 / self.started.elapsed().as_secs_f64().max(0.5)) as u64;
        match self.part() {
            Some(p) => format!("{} {:.0}%  {}/s  {}", self.what, p * 100.0, human(speed), name),
            None => format!("{} {}  {}", self.what, human(done), name),
        }
    }

    /// Copy (or with `cut` move) `items` into a folder. `after` is told how many went when
    /// all did.
    pub fn paste(items: Vec<PathBuf>, into: PathBuf, cut: bool, policy: Policy, after: impl FnOnce() + Send + 'static) -> Job {
        Job::start(if cut { "Moving" } else { "Copying" }, move |p| {
            // What moves within one file system costs nothing: only the rest is counted.
            let here = fs::metadata(&into).map(|m| m.dev()).ok();
            let total = items.iter().filter(|i| !(cut && fs::symlink_metadata(i).map(|m| m.dev()).ok() == here)).map(|i| size(i)).sum();
            p.total.store(total, Relaxed);
            let (mut done, mut failed) = (0, None);
            for item in &items {
                if p.cancel.load(Relaxed) {
                    break;
                }
                match paste_policy(item, &into, cut, policy, p) {
                    Ok(()) => done += 1,
                    Err(e) => failed = Some(format!("{}: {}", item.file_name().unwrap_or_default().to_string_lossy(), e)),
                }
            }
            if p.cancel.load(Relaxed) {
                return format!("cancelled after {} item(s)", done);
            }
            match failed {
                Some(e) => e,
                None => {
                    after();
                    format!("{} item(s) {}", done, if cut { "moved" } else { "copied" })
                }
            }
        })
    }

    /// Run a packing or unpacking program that writes `made`, which is taken away again
    /// when it is cancelled (or fails, with `remove_on_failure`).
    pub fn run(what: &'static str, command: Command, made: PathBuf, remove_on_failure: bool, good: String, bad: &'static str) -> Job {
        Job::run_then(what, command, made, remove_on_failure, good, bad, |good| good)
    }

    /// `run`, and when the program succeeds `then` gets the good message and gives the one
    /// to show (it may tidy up what was made first).
    pub fn run_then(what: &'static str, mut command: Command, made: PathBuf, remove_on_failure: bool, good: String, bad: &'static str, then: impl FnOnce(String) -> String + Send + 'static) -> Job {
        Job::start(what, move |p| {
            if let Ok(mut n) = p.current.lock() {
                *n = made.file_name().unwrap_or_default().to_string_lossy().into_owned();
            }
            let remove = || {
                let _ = if made.is_dir() { fs::remove_dir_all(&made) } else { fs::remove_file(&made) };
            };
            let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
                remove();
                return bad.into();
            };
            let mut measured = Instant::now();
            loop {
                if p.cancel.load(Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    remove();
                    return "cancelled".into();
                }
                match child.try_wait() {
                    Ok(None) => {}
                    Ok(Some(status)) if status.success() => return then(good),
                    _ => {
                        if remove_on_failure {
                            remove();
                        }
                        return bad.into();
                    }
                }
                if measured.elapsed() >= Duration::from_millis(500) {
                    measured = Instant::now();
                    p.done.store(size(&made), Relaxed);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    }
}

/// An archive unpacked into the new folder `made` that holds one folder alone (`pack.zip`
/// with everything under `pack/`) loses the extra level: that folder takes `made`'s place
/// beside it, as "Extract here" does elsewhere. Only when nothing of that name is there; no
/// rename ever replaces anything (RENAME_NOREPLACE). Gives where the files are now.
pub fn lift_single_folder(made: &Path) -> Option<PathBuf> {
    let parent = made.parent()?;
    let mut inside = fs::read_dir(made).ok()?;
    let only = inside.next()?.ok()?;
    if inside.next().is_some() || !only.file_type().ok()?.is_dir() {
        return None;
    }
    let name = only.file_name();
    let target = parent.join(&name);
    if target != made && fs::symlink_metadata(&target).is_ok() {
        return None;
    }
    // Out of `made` to a hidden name first, since `target` may be `made` itself.
    let tmp = parent.join(format!(".moolux-extract-{}-{}", std::process::id(), name.to_string_lossy()));
    rename_new(&only.path(), &tmp).ok()?;
    if fs::remove_dir(made).is_err() {
        let _ = rename_new(&tmp, &only.path());
        return None;
    }
    if rename_new(&tmp, &target).is_err() {
        // Taken meanwhile: put it back into a folder of the old name.
        let _ = fs::create_dir(made).and_then(|()| rename_new(&tmp, &made.join(&name)));
        return None;
    }
    Some(target)
}

/// rename(2) that fails instead of replacing what is at `to`.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (a, b) = (CString::new(from.as_os_str().as_bytes())?, CString::new(to.as_os_str().as_bytes())?);
    // SAFETY: two valid C strings; renameat2 only reads them.
    let r = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The bytes of the ordinary files at and under a path (links are not followed).
fn size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    fs::read_dir(path).map(|d| d.flatten().map(|e| size(&e.path())).sum()).unwrap_or(0)
}

fn stopped(p: &Progress) -> io::Result<()> {
    if p.cancel.load(Relaxed) {
        return Err(io::Error::other("cancelled"));
    }
    Ok(())
}

/// Copy a file, folder or link to a name that is free.
pub fn copy(from: &Path, to: &Path, p: &Progress) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::other("a file of that name is already there"));
    }
    stopped(p)?;
    let meta = fs::symlink_metadata(from)?;
    if meta.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if meta.is_dir() {
        fs::create_dir(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()), p)?;
        }
        Ok(())
    } else if meta.is_file() {
        if let Ok(mut n) = p.current.lock() {
            *n = from.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
        let mut source = File::open(from)?;
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        let mut piece = vec![0; PIECE];
        let mut waiting = 0;
        loop {
            stopped(p)?;
            let n = source.read(&mut piece)?;
            if n == 0 {
                break;
            }
            out.write_all(&piece[..n])?;
            waiting += n as u64;
            if waiting >= FLUSH {
                out.sync_data()?;
                waiting = 0;
            }
            p.done.fetch_add(n as u64, Relaxed);
        }
        out.sync_data()?;
        // A stick's file system may not keep permissions; the copy is good without.
        let _ = out.set_permissions(meta.permissions());
        Ok(())
    } else {
        Err(io::Error::other("devices and pipes are not copied"))
    }
}

/// Take `from` into the folder `into`: under a free name when copying, under its own when
/// moving. A copy that did not finish is removed; the source then stays.
pub fn paste_one(from: &Path, into: &Path, cut: bool, p: &Progress) -> io::Result<()> {
    paste_policy(from, into, cut, Policy::quiet(cut), p)
}

/// The same, with a say in what happens when the name is taken.
pub fn paste_policy(from: &Path, into: &Path, cut: bool, policy: Policy, p: &Progress) -> io::Result<()> {
    let name = from.file_name().ok_or_else(|| io::Error::other("nothing to paste"))?.to_string_lossy().into_owned();
    // Into itself would never end.
    if into.starts_with(from) {
        return Err(io::Error::other("a folder cannot go into itself"));
    }
    if from.parent() == Some(into) && cut {
        return Ok(());
    }
    // Pasted over itself, a copy is a second one beside it.
    let policy = if from.parent() == Some(into) { Policy::Keep } else { policy };
    let mut to = into.join(&name);
    if fs::symlink_metadata(&to).is_ok() {
        match policy {
            Policy::Skip => return Ok(()),
            Policy::Keep => to = free_name(into, &name),
            Policy::Replace => super::remove(&to)?,
            Policy::Fail if cut => return Err(io::Error::other("a file of that name is already there")),
            Policy::Fail => to = free_name(into, &name),
        }
    }
    if cut && fs::rename(from, &to).is_ok() {
        return Ok(());
    }
    if let Err(e) = copy(from, &to, p) {
        let _ = if fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir()) { fs::remove_dir_all(&to) } else { fs::remove_file(&to) };
        return Err(e);
    }
    if cut {
        super::remove(from)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_folder_alone_takes_the_new_folders_place() {
        let base = std::env::temp_dir().join(format!("lift-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // pack.zip -> pack/pack/a.txt becomes pack/a.txt.
        fs::create_dir_all(base.join("pack/pack")).unwrap();
        fs::write(base.join("pack/pack/a.txt"), "1").unwrap();
        assert_eq!(lift_single_folder(&base.join("pack")), Some(base.join("pack")));
        assert_eq!(fs::read_to_string(base.join("pack/a.txt")).unwrap(), "1");
        // Another name, free beside it.
        fs::create_dir_all(base.join("tool-1.0/tool")).unwrap();
        fs::write(base.join("tool-1.0/tool/b"), "2").unwrap();
        assert_eq!(lift_single_folder(&base.join("tool-1.0")), Some(base.join("tool")));
        assert!(base.join("tool/b").exists() && !base.join("tool-1.0").exists());
        // That name is taken: nothing moves.
        fs::create_dir_all(base.join("again/tool")).unwrap();
        assert_eq!(lift_single_folder(&base.join("again")), None);
        assert!(base.join("again/tool").is_dir() && base.join("tool/b").exists());
        // Two things, or a file alone: as unpacked.
        fs::create_dir_all(base.join("two/x")).unwrap();
        fs::write(base.join("two/y"), "").unwrap();
        assert_eq!(lift_single_folder(&base.join("two")), None);
        fs::create_dir_all(base.join("one-file")).unwrap();
        fs::write(base.join("one-file/z"), "").unwrap();
        assert_eq!(lift_single_folder(&base.join("one-file")), None);
        assert!(fs::read_dir(&base).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".moolux-extract")));
        fs::remove_dir_all(&base).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("desk-job-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("from/sub")).unwrap();
        fs::create_dir_all(d.join("to")).unwrap();
        fs::write(d.join("from/a.bin"), vec![7u8; 3 * PIECE]).unwrap();
        fs::write(d.join("from/sub/b.txt"), "b").unwrap();
        d
    }

    #[test]
    fn a_job_counts_what_it_copied_and_says_so() {
        let d = scratch("count");
        let mut job = Job::paste(vec![d.join("from")], d.join("to"), false, Policy::Keep, || {});
        assert_eq!(job.end(), "1 item(s) copied");
        assert_eq!((job.progress.done.load(Relaxed), job.progress.total.load(Relaxed)), (3 * PIECE as u64 + 1, 3 * PIECE as u64 + 1));
        assert_eq!(job.part(), Some(1.0));
        assert_eq!(fs::read(d.join("to/from/a.bin")).unwrap().len(), 3 * PIECE);
        // Moving within one disk counts nothing and leaves nothing behind.
        let mut job = Job::paste(vec![d.join("from/sub")], d.join("to"), true, Policy::Fail, || {});
        assert_eq!((job.end().as_str(), job.progress.total.load(Relaxed)), ("1 item(s) moved", 0));
        assert!(!d.join("from/sub").exists() && d.join("to/sub/b.txt").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_taken_name_is_replaced_skipped_or_kept() {
        let d = scratch("policy");
        fs::write(d.join("to/b.txt"), "old").unwrap();
        let src = d.join("from/sub/b.txt");
        let p = Progress::default();
        paste_policy(&src, &d.join("to"), false, Policy::Skip, &p).unwrap();
        assert_eq!(fs::read_to_string(d.join("to/b.txt")).unwrap(), "old");
        paste_policy(&src, &d.join("to"), false, Policy::Keep, &p).unwrap();
        assert_eq!(fs::read_to_string(d.join("to/b (2).txt")).unwrap(), "b");
        assert_eq!(fs::read_to_string(d.join("to/b.txt")).unwrap(), "old");
        paste_policy(&src, &d.join("to"), true, Policy::Replace, &p).unwrap();
        assert_eq!(fs::read_to_string(d.join("to/b.txt")).unwrap(), "b");
        assert!(!src.exists(), "moved");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cancelled_copy_leaves_no_half() {
        let d = scratch("cancel");
        let p = Progress::default();
        p.cancel.store(true, Relaxed);
        assert!(paste_one(&d.join("from"), &d.join("to"), false, &p).is_err());
        assert!(paste_one(&d.join("from"), &d.join("to"), true, &Progress::default()).is_ok());
        assert_eq!(fs::read_dir(d.join("to")).unwrap().count(), 1);
        // A packing program stopped takes its half-made file with it.
        let made = d.join("x.tar");
        fs::write(&made, "half").unwrap();
        let mut sleep = Command::new("sleep");
        sleep.arg("30");
        let mut job = Job::run("Compressing", sleep, made.clone(), true, "done".into(), "bad");
        job.cancel();
        assert_eq!(job.end(), "cancelled");
        assert!(!made.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
