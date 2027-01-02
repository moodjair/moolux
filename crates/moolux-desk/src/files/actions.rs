//! What the file manager does: menus, clicks, typing and file operations.

use super::*;

impl Files {
    pub(super) fn quick_look(&mut self) {
        let Some(&i) = self.chosen.iter().next() else { return };
        let Some(e) = self.entries.get(i) else { return };
        let path = self.dir().join(&e.name);
        let size = fs::metadata(&path).ok().filter(|m| m.is_file()).map(|m| human(m.len())).unwrap_or_default();
        self.preview = Some(preview::Preview::new(&path, size, self.size));
    }

    /// What the archive list asked for: close it, or take members out and close it.
    pub(super) fn archive_act(&mut self, act: archive::Act) {
        match act {
            archive::Act::None => {}
            archive::Act::Close => self.archive = None,
            archive::Act::Extract(members) => {
                if let Some(b) = self.archive.take() {
                    self.extract_members(&b.path, &members);
                }
            }
        }
    }

    pub(super) fn set_zoom(&mut self, by: i32) {
        self.zoom = (self.zoom + by).clamp(1, 4);
        self.follow();
    }

    pub(super) fn open(&mut self, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let (path, kind) = (self.dir().join(&e.name), e.kind);
        if kind == Kind::Folder {
            self.go(path, true);
            return;
        }
        // Only ordinary files: opening a device or pipe could hang.
        if !fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            self.message = "this is not an ordinary file".into();
            return;
        }
        let name = e.name.clone();
        note_recent(&self.home, &path);
        // What the user chose in ~/.config/mimeapps.list for this kind of file.
        if let Some(open) = crate::xdg::chosen(&self.home.to_string_lossy(), &path) {
            if let Err(e) = crate::ipc::open_remote(&open) {
                self.message = e;
            }
            return;
        }
        if let Some(addon) = addon_for(&name) {
            if crate::apps::version(addon).is_some() {
                if let Err(e) = ipc::open(&["app", addon, &path.to_string_lossy()]) {
                    self.message = e;
                }
                return;
            }
            if addon == "onlyoffice" {
                self.message = "install OnlyOffice from Software to open this".into();
                return;
            }
        }
        let app = match kind {
            Kind::Picture => "view",
            _ if crate::play::is_audio(&name) || crate::play::is_video(&name) => "play",
            _ if crate::pdf::is_pdf(&name) => "pdf",
            Kind::Text => "edit",
            Kind::Archive => {
                self.archive = Some(archive::Browser::new(&path));
                return;
            }
            _ => {
                // Unknown names are opened if they look like text.
                let mut head = [0u8; 4096];
                let n = fs::File::open(&path).and_then(|mut f| io::Read::read(&mut f, &mut head)).unwrap_or(0);
                if head[..n].contains(&0) {
                    self.message = "no program for this kind of file".into();
                    return;
                }
                "edit"
            }
        };
        if let Err(e) = ipc::open(&[app, &path.to_string_lossy()]) {
            self.message = e;
        }
    }

    /// Start a long piece of work; one at a time.
    /// Start a paste; a move is noted for Ctrl+Z.
    pub(super) fn paste_items(&mut self, items: Vec<PathBuf>, dir: PathBuf, cut: bool, policy: job::Policy) {
        if self.job.is_some() {
            self.work(|| unreachable!());
            return;
        }
        if cut {
            // Only what did not displace anything can be put back by moving it.
            let steps = items.iter().filter(|i| i.parent() != Some(dir.as_path())).filter_map(|i| {
                let to = dir.join(i.file_name()?);
                (fs::symlink_metadata(&to).is_err()).then(|| undo::Step::Move { from: i.clone(), to })
            });
            self.history.note(steps.collect());
        }
        self.work(|| job::Job::paste(items, dir, cut, policy, move || {
            // What was cut is gone from where it was.
            if cut {
                let _ = fs::remove_file(files_clipboard());
            }
        }));
    }

    /// The answer to "that name is taken": R, S or K; Esc gives up.
    pub(super) fn answer_conflict(&mut self, key: u8) {
        let policy = match key.to_ascii_lowercase() {
            b'r' => job::Policy::Replace,
            b's' => job::Policy::Skip,
            b'k' => job::Policy::Keep,
            27 => {
                self.conflict = None;
                self.message = "paste cancelled".into();
                return;
            }
            _ => return,
        };
        if let Some((items, dir, cut, _)) = self.conflict.take() {
            self.paste_items(items, dir, cut, policy);
        }
    }

    pub(super) fn work(&mut self, job: impl FnOnce() -> job::Job) {
        if self.job.is_some() {
            self.message = "wait for the current operation, or cancel it".into();
            return;
        }
        self.message.clear();
        self.job = Some(job());
    }

    /// Unpack into a new folder, so that nothing existing is overwritten.
    pub(super) fn extract(&mut self, path: &Path) {
        self.extract_members(path, &[]);
    }

    /// Unpack the named members (all, when there are none) into a new folder.
    pub(super) fn extract_members(&mut self, path: &Path, members: &[String]) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let to = free_name(&self.dir(), archive_stem(&name));
        // Chosen by the first bytes: tar itself tells gzip, xz, bzip2 and zstd apart.
        let cmd = archive::extract_command(path, &to, members, is_zip(path));
        if self.job.is_none() && fs::create_dir(&to).is_err() {
            self.message = "could not extract".into();
            return;
        }
        let good = format!("extracted into {}", to.display());
        let made = to.clone();
        // An archive whose contents are one folder gives that folder, not a folder in a folder.
        self.work(|| {
            job::Job::run_then("Extracting", cmd, to, false, good, "could not extract", move |good| match job::lift_single_folder(&made) {
                Some(now) => format!("extracted into {}", now.display()),
                None => good,
            })
        });
    }

    /// Pack the chosen items into a .tar.gz (or a .zip) beside them, named after the first one.
    pub(super) fn compress(&mut self, paths: &[PathBuf], zip: bool) {
        let Some(first) = paths.first() else { return };
        let dir = self.dir();
        let name = archive_name(paths.len(), &first.file_name().unwrap_or_default().to_string_lossy(), if zip { "zip" } else { "tar.gz" });
        let to = free_name(&dir, &name);
        let names: Vec<String> = paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        let operands = archive_operands(&names);
        let cmd = if zip {
            let mut c = Command::new("/bin/zip");
            c.current_dir(&dir).arg("-r").arg("-q").arg("-y").arg(&to).args(&operands);
            c
        } else {
            let mut c = Command::new("/bin/tar");
            c.arg("-czf").arg(&to).arg("-C").arg(&dir).args(&operands);
            c
        };
        let good = format!("{} item(s) packed into {}", names.len(), to.file_name().unwrap_or_default().to_string_lossy());
        self.work(|| job::Job::run("Compressing", cmd, to, true, good, "could not compress"));
    }

    pub(super) fn eject(&mut self, path: &Path) {
        let Some(device) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
        // Standing inside it would keep it busy.
        for i in 0..self.tabs.len() {
            if self.tabs[i].dir.starts_with(path) {
                self.tabs[i] = Tab::at(self.home.clone());
            }
        }
        self.reload();
        self.message = ipc::eject(&device).err().unwrap_or_else(|| format!("ejecting {}...", device));
    }

    /// Make something new with a free name and let the user name it.
    pub(super) fn create(&mut self, folder: bool) {
        let to = free_name(&self.dir(), if folder { "Untitled Folder" } else { "Untitled Document" });
        let made = if folder { fs::create_dir(&to) } else { fs::OpenOptions::new().write(true).create_new(true).open(&to).map(drop) };
        if let Err(e) = made {
            self.message = e.to_string();
            return;
        }
        self.tab_mut().search.clear();
        self.reload();
        let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Some(i) = self.entries.iter().position(|e| e.name == name) {
            self.select_only(i);
            self.typing = Typing::Rename(i, name);
        }
    }

    pub(super) fn bookmark(&mut self, path: PathBuf, add: bool) {
        self.bookmarks.retain(|b| *b != path);
        if add {
            self.bookmarks.push(path.clone());
        }
        self.message = match save_bookmarks(&self.home, &self.bookmarks) {
            Ok(()) if add => format!("{} added to the bookmarks", path.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned())),
            Ok(()) => "bookmark removed".into(),
            Err(e) => e.to_string(),
        };
    }

    pub(super) fn act(&mut self, what: Do) {
        if what != Do::Delete {
            self.deleting.clear();
        }
        let paths = self.paths();
        match what {
            Do::Open => {
                if let Some(&i) = self.chosen.iter().next() {
                    self.open(i);
                }
            }
            Do::OpenWithEditor => {
                for p in paths.iter().filter(|p| p.is_file()) {
                    if let Err(e) = ipc::open(&["edit", &p.to_string_lossy()]) {
                        self.message = e;
                    }
                }
            }
            Do::OpenWith(app) => {
                for p in paths.iter().filter(|p| p.is_file()) {
                    let path = p.to_string_lossy();
                    let sent = if is_addon(app) { ipc::open(&["app", app, &path]) } else { ipc::open(&[app, &path]) };
                    if let Err(e) = sent {
                        self.message = e;
                    }
                }
            }
            Do::OpenWithEntry(_, entry) => {
                for p in paths.iter().filter(|p| p.is_file()) {
                    if let Err(e) = ipc::open(&["app", "artcraft", "--entry", &entry.to_string_lossy(), &p.to_string_lossy()]) {
                        self.message = e;
                    }
                }
            }
            Do::OpenTab(path) => self.new_tab(path),
            Do::ConnectServer => self.typing = Typing::Location("sftp://".into()),
            Do::Receive(dir) => {
                if let Err(e) = ipc::open(&["share", "--receive", &dir.to_string_lossy()]) {
                    self.message = e;
                }
            }
            Do::Share(path) => {
                if let Err(e) = ipc::open(&["share", &path.to_string_lossy()]) {
                    self.message = e;
                }
            }
            Do::Go(path) => self.go(path, true),
            Do::Copy | Do::Cut => {
                let mut text = String::from(if what == Do::Cut { "cut\n" } else { "copy\n" });
                for p in &paths {
                    text += &format!("{}\n", p.display());
                }
                let _ = fs::write(files_clipboard(), text);
                clip::copy(&paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"));
                self.message = format!("{} item(s) ready to paste", paths.len());
            }
            Do::Paste => {
                let text = fs::read_to_string(files_clipboard()).unwrap_or_default();
                let mut lines = text.lines();
                let cut = lines.next() == Some("cut");
                let items: Vec<PathBuf> = lines.map(PathBuf::from).collect();
                if items.is_empty() {
                    return;
                }
                let dir = self.dir();
                let taken = taken_names(&items, &dir);
                if taken.is_empty() {
                    self.paste_items(items, dir, cut, job::Policy::quiet(cut));
                } else {
                    self.conflict = Some((items, dir, cut, taken));
                }
            }
            Do::SetBackground(path) => self.message = crate::settings::set_background(&path),
            Do::Rename => {
                if let Some(&i) = self.chosen.iter().next() {
                    self.typing = Typing::Rename(i, base_name(&self.entries[i].name).to_string());
                }
            }
            Do::Extract => {
                if let Some(p) = paths.first() {
                    self.extract(p);
                }
            }
            Do::Compress => self.compress(&paths, false),
            Do::CompressZip => self.compress(&paths, true),
            Do::Trash if !self.in_trash() => {
                let (mut steps, mut failed) = (Vec::new(), None);
                for p in &paths {
                    match trash(&self.home, p) {
                        Ok(bin) => steps.push(undo::Step::Trashed { orig: p.clone(), bin }),
                        Err(e) => failed = Some(e),
                    }
                }
                self.history.note(steps);
                self.reload();
                self.message = failed.map_or_else(|| format!("{} item(s) moved to the trash", paths.len()), |e| e.to_string());
            }
            Do::Restore => {
                let names: Vec<String> = self.chosen.iter().map(|&i| self.entries[i].name.clone()).collect();
                let failed = names.iter().filter_map(|n| restore(&self.home, n).err()).fold(None, |_, e| Some(e));
                self.reload();
                self.message = failed.map_or_else(|| "restored".into(), |e| e.to_string());
            }
            Do::Trash | Do::Delete => {
                if !paths.is_empty() && self.deleting == paths {
                    let failed = paths.iter().filter_map(|p| remove(p).err()).fold(None, |_, e| Some(e));
                    self.deleting.clear();
                    self.reload();
                    self.message = failed.map_or_else(|| "deleted".into(), |e| e.to_string());
                } else {
                    self.message = format!("once more to delete {} item(s) permanently", paths.len());
                    self.deleting = paths;
                }
            }
            Do::EmptyTrash => {
                for e in fs::read_dir(self.home.join(".Trash")).into_iter().flatten().flatten() {
                    let _ = remove(&e.path());
                }
                self.reload();
                self.message = "the trash is empty".into();
            }
            Do::NewFolder => self.create(true),
            Do::NewDocument => self.create(false),
            Do::SelectAll => self.chosen = (0..self.entries.len()).collect(),
            Do::Terminal => {
                let dir = paths.iter().find(|p| p.is_dir()).cloned().unwrap_or_else(|| self.dir());
                let command = format!("cd {} && exec sh -l", quote(&dir.to_string_lossy()));
                if let Err(e) = ipc::open(&["term", &command]) {
                    self.message = e;
                }
            }
            Do::AddBookmark(path) => self.bookmark(path, true),
            Do::RemoveBookmark(path) => self.bookmark(path, false),
            Do::SortBy(s) => self.sort_by(s),
            Do::Hidden => {
                self.hidden = !self.hidden;
                // A search has to look again, through the hidden folders or without them.
                self.reload();
            }
            Do::Eject(path) => self.eject(&path),
            Do::Properties => self.show_properties(paths.first().cloned().unwrap_or_else(|| self.dir())),
            Do::CopyPath(p) => {
                crate::clip::copy(&p.to_string_lossy());
                self.message = "path copied".into();
            }
            Do::ToggleExec(p) => {
                self.message = match fs::metadata(&p).and_then(|m| fs::set_permissions(&p, fs::Permissions::from_mode(toggled_exec(m.mode() & 0o7777)))) {
                    Ok(()) => "permissions changed".into(),
                    Err(e) => e.to_string(),
                };
                self.reload();
            }
        }
    }

    pub(super) fn sort_by(&mut self, s: Sort) {
        // The same column again turns the order round.
        self.reverse = self.sort == s && !self.reverse;
        self.sort = s;
        self.refresh();
    }

    pub(super) fn show_properties(&mut self, path: PathBuf) {
        let Ok(m) = fs::symlink_metadata(&path) else { return };
        let mut left = 20_000;
        let size = tree_size(&path, &mut left);
        let owner = |uid| moolux_users::all().into_iter().find(|u| u.uid == uid).map_or_else(|| uid.to_string(), |u| u.name);
        let name = path.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned());
        let kind = if m.is_symlink() { "Link".into() } else { type_label(&name, kind_of(&name, m.is_dir())) };
        self.properties = Some(vec![
            format!("Name:      {}", name),
            format!("Type:      {}", kind),
            format!("Location:  {}", path.parent().map_or("/".into(), |p| p.display().to_string())),
            format!("Size:      {}{}", human(size), if left == 0 { " or more" } else { "" }),
            if m.is_dir() { format!("Items:     {}", tree_count(&path, &mut 20_000)) } else { String::new() },
            format!("Modified:  {}", date(m.mtime())),
            format!("Owner:     {}", owner(m.uid())),
            format!("Rights:    {:o}", m.mode() & 0o7777),
            format!("Free:      {}", free_space(&path).map_or("?".into(), human)),
        ]);
        if let Some(lines) = self.properties.as_mut() {
            lines.retain(|l| !l.is_empty());
        }
    }

    pub(super) fn item_menu(&self, i: usize) -> Vec<Option<Do>> {
        if self.in_trash() {
            return vec![Some(Do::Restore), Some(Do::Delete), None, Some(Do::Properties)];
        }
        let e = &self.entries[i];
        let path = self.dir().join(&e.name);
        let mut v = vec![Some(Do::Open)];
        if e.kind == Kind::Folder {
            v.push(Some(Do::OpenTab(path.clone())));
            v.push(Some(Do::Terminal));
        } else {
            v.push(Some(Do::OpenWithEditor));
            v.extend(others(&e.name).into_iter().filter(|a| !is_addon(a) || crate::apps::version(a).is_some()).map(|a| Some(Do::OpenWith(a))));
            let home = self.home.to_string_lossy().into_owned();
            v.extend(crate::apps::entries_for_file(&home, &e.name).into_iter().map(|(name, entry)| Some(Do::OpenWithEntry(name, entry))));
        }
        if e.kind != Kind::Folder && moolux_picture::is_image(&e.name) {
            v.push(Some(Do::SetBackground(path.clone())));
        }
        if e.kind == Kind::Archive {
            v.push(Some(Do::Extract));
        }
        v.push(Some(Do::Compress));
        v.push(Some(Do::CompressZip));
        v.push(Some(Do::Share(path.clone())));
        v.extend([None, Some(Do::Cut), Some(Do::Copy), Some(Do::CopyPath(path.clone())), None, Some(Do::Rename), Some(Do::Trash), Some(Do::Delete), None]);
        if e.kind == Kind::Folder {
            v.push(Some(Do::AddBookmark(path)));
        } else {
            v.push(Some(Do::ToggleExec(path)));
        }
        v.push(Some(Do::Properties));
        v
    }

    pub(super) fn background_menu(&self) -> Vec<Option<Do>> {
        let mut v = vec![Some(Do::NewFolder), Some(Do::NewDocument), None, Some(Do::Paste), Some(Do::SelectAll), None, Some(Do::Terminal), Some(Do::AddBookmark(self.dir())), None];
        v.extend([Sort::Name, Sort::Size, Sort::Type, Sort::Modified].map(|s| Some(Do::SortBy(s))));
        v.extend([Some(Do::Hidden), Some(Do::ConnectServer), Some(Do::Receive(self.dir())), None, Some(Do::CopyPath(self.dir())), Some(Do::Properties)]);
        if self.in_trash() {
            v.push(Some(Do::EmptyTrash));
        }
        v
    }

    /// The menu entry at a point.
    pub(super) fn popup_hit(&self, x: i32, y: i32) -> Option<Do> {
        let r = self.popup_rect()?;
        if !r.has(x, y) {
            return None;
        }
        let mut at = r.y + 4;
        for item in &self.popup.as_ref()?.items {
            let h = if item.is_some() { MENU_ROW } else { 9 };
            if y >= at && y < at + h {
                return item.clone();
            }
            at += h;
        }
        None
    }

    /// Typing into a line of text. True when Enter was pressed.
    pub(super) fn edit(text: &mut String, bytes: &[u8], ctrl_v: bool) -> Option<bool> {
        if ctrl_v {
            text.push_str(clip::paste().lines().next().unwrap_or(""));
            return None;
        }
        match bytes {
            [b'\r'] => return Some(true),
            [0x1b] => return Some(false),
            [0x7f] => {
                text.pop();
            }
            [b] if (32..127).contains(b) && text.len() < 255 => text.push(*b as char),
            _ => {}
        }
        None
    }

    pub(super) fn typed(&mut self, bytes: &[u8], ctrl_v: bool) {
        match std::mem::replace(&mut self.typing, Typing::None) {
            Typing::None => {}
            Typing::Search => {
                let mut text = self.tab().search.clone();
                let done = Self::edit(&mut text, bytes, ctrl_v);
                if done == Some(false) {
                    // Esc stops a search that is still looking, keeping what it found; a
                    // finished one it ends.
                    if let Some(f) = self.finder.as_ref().filter(|f| f.running()) {
                        return f.stop();
                    }
                    text.clear();
                }
                if text != self.tab().search {
                    self.tab_mut().search = text;
                    self.reload();
                }
                match done {
                    None => self.typing = Typing::Search,
                    Some(true) if !self.entries.is_empty() => self.select_only(0),
                    _ => {}
                }
            }
            Typing::Location(mut text) => match Self::edit(&mut text, bytes, ctrl_v) {
                None => self.typing = Typing::Location(text),
                Some(false) => {}
                // A server: its files are handled in a terminal.
                Some(true) if text.starts_with("sftp://") => match sftp_command(&text) {
                    Some(command) => {
                        if let Err(e) = ipc::open(&["term", &command]) {
                            self.message = e;
                        }
                    }
                    None => self.message = "write it as sftp://user@host:port/folder".into(),
                },
                Some(true) if text.starts_with("smb://") => match smb_command(&text) {
                    Some(command) => {
                        if let Err(e) = ipc::open(&["term", &command]) {
                            self.message = e;
                        }
                    }
                    None => self.message = "write it as smb://host/share  or  smb://user:password@host/share".into(),
                },
                Some(true) => {
                    let path = match text.strip_prefix('~') {
                        Some(rest) => self.home.join(rest.trim_start_matches('/')),
                        None => PathBuf::from(&text),
                    };
                    if path.is_dir() {
                        self.go(path, true);
                    } else {
                        self.message = format!("{} is not a folder", text);
                    }
                }
            },
            Typing::Batch(mut text) => match Self::edit(&mut text, bytes, ctrl_v) {
                None => self.typing = Typing::Batch(text),
                Some(false) => {}
                Some(true) => {
                    let dir = self.dir();
                    let chosen: Vec<String> = self.chosen.iter().filter_map(|&i| self.entries.get(i)).map(|e| e.name.clone()).collect();
                    let news = batch_names(&text, &chosen);
                    if news.iter().any(|n| n.is_empty() || n.contains('/')) || news.iter().collect::<std::collections::HashSet<_>>().len() != news.len() {
                        self.message = "not usable names".into();
                        return;
                    }
                    let (mut steps, mut failed) = (Vec::new(), None);
                    for (old, new) in chosen.iter().zip(&news) {
                        if old == new {
                            continue;
                        }
                        let (from, to) = (dir.join(old), dir.join(new));
                        match move_to(&from, &to) {
                            Ok(()) => steps.push(undo::Step::Move { from, to }),
                            Err(e) => failed = Some(format!("{}: {}", old, e)),
                        }
                    }
                    self.message = failed.unwrap_or_else(|| format!("{} item(s) renamed", steps.len()));
                    self.history.note(steps);
                    self.reload();
                }
            },
            Typing::Rename(i, mut text) => match Self::edit(&mut text, bytes, ctrl_v) {
                None => self.typing = Typing::Rename(i, text),
                Some(false) => {}
                Some(true) => {
                    let name = text;
                    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                        self.message = "not a usable name".into();
                        return;
                    }
                    let dir = self.dir();
                    // A hit of a search is renamed where it is, in its own folder.
                    let result = match self.entries.get(i) {
                        Some(e) if base_name(&e.name) != name => {
                            let from = dir.join(&e.name);
                            let to = from.with_file_name(&name);
                            let moved = move_to(&from, &to);
                            if moved.is_ok() {
                                self.history.note(vec![undo::Step::Move { from, to }]);
                            }
                            moved
                        }
                        _ => Ok(()),
                    };
                    self.reload();
                    self.message = result.err().map(|e| e.to_string()).unwrap_or_default();
                    if let Some(i) = self.entries.iter().position(|e| e.name == name) {
                        self.select_only(i);
                    }
                }
            },
        }
    }

    pub(super) fn history_step(&mut self, again: bool) {
        self.message = if again { self.history.redo(&self.home) } else { self.history.undo(&self.home) };
        self.reload();
    }

    pub(super) fn status(&self) -> String {
        if let Some((_, _, _, names)) = &self.conflict {
            let first = names.first().map_or("", String::as_str);
            return format!("\"{}\"{} already there: R replace, S skip, K keep both, Esc cancel", first, if names.len() > 1 { format!(" and {} more are", names.len() - 1) } else { " is".into() });
        }
        if let Typing::Batch(t) = &self.typing {
            return format!("Rename {} items to: {}_   (# is the number; Enter renames, Esc cancels)", self.chosen.len(), t);
        }
        if !self.message.is_empty() {
            return self.message.clone();
        }
        if let (Some(f), true) = (&self.finder, self.chosen.is_empty()) {
            let n = self.entries.len();
            return if f.running() {
                format!("Searching... {} found so far (Esc stops)", n)
            } else if f.full() {
                format!("The first {} found: type more of the name to find fewer", n)
            } else {
                format!("{} found in this folder and below", n)
            };
        }
        if self.chosen.is_empty() {
            let free = free_space(&self.dir()).map_or_else(String::new, |f| format!(", Free space: {}", human(f)));
            return format!("{} items{}", self.entries.len(), free);
        }
        let files: u64 = self.chosen.iter().filter_map(|&i| self.entries.get(i)).filter(|e| e.kind != Kind::Folder).map(|e| e.size).sum();
        let one = (self.chosen.len() == 1).then(|| self.chosen.iter().next().and_then(|&i| self.entries.get(i))).flatten();
        match one {
            Some(e) if e.kind == Kind::Folder => format!("\"{}\" selected", e.name),
            Some(e) => format!("\"{}\" selected ({})", e.name, human(e.size)),
            None if files > 0 => format!("{} items selected ({})", self.chosen.len(), human(files)),
            None => format!("{} items selected", self.chosen.len()),
        }
    }

    pub(super) fn click_content(&mut self, x: i32, y: i32, double: bool) {
        if self.view == View::List && y >= self.top() && y < self.top() + HEADER_H {
            let right = self.size.0 - 8;
            let s = if x >= right - 168 {
                Sort::Modified
            } else if x >= right - 308 {
                Sort::Type
            } else if x >= right - 398 {
                Sort::Size
            } else {
                Sort::Name
            };
            return self.sort_by(s);
        }
        let Some(i) = self.at(x, y) else {
            if self.mods & 4 == 0 {
                self.chosen.clear();
            }
            self.lasso_press(x, y);
            return;
        };
        let cursor = self.tab().cursor;
        if self.mods & 4 != 0 {
            if !self.chosen.remove(&i) {
                self.chosen.insert(i);
            }
        } else if self.mods & 1 != 0 {
            self.chosen.extend(cursor.min(i)..=cursor.max(i));
        } else {
            self.chosen = [i].into();
        }
        self.tab_mut().cursor = i;
        self.drag_press(x, y);
        if double && self.mods & 5 == 0 {
            self.open(i);
        }
    }
}
