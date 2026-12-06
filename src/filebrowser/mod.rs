//! Graphical file browser (MobaXterm's "Sftp" side panel and the file-browser
//! tabs) over any [`RemoteFs`]: SFTP, FTP/FTPS, S3-compatible storage and local folders.

mod transfer;
mod ui;

use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::fs::{self, Entry, Progress, RemoteFs};
use crate::util::{open_with_default_app, runtime};
use transfer::{download_to, local_component, local_path_for, skipped_note, upload_from, walk_local, walk_remote};

enum Event {
    /// Result of the navigation numbered `seq`.
    Listing { seq: u64, path: String, entries: Vec<Entry> },
    NavError { seq: u64, msg: String },
    Error(String),
    Info(String),
    Refresh,
    LocalEdited { local: PathBuf, remote: String },
}

#[derive(Clone)]
struct Transfer {
    /// Stable id for animations.
    id: u64,
    name: String,
    upload: bool,
    total: Arc<AtomicU64>,
    progress: Progress,
    finished: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    finished_at: Option<Instant>,
}

impl Transfer {
    fn complete(&self, error: Option<String>) {
        *self.error.lock() = error;
        self.finished.store(true, Ordering::Relaxed);
    }

    /// How long a finished transfer stays listed before it fades out.
    fn linger(&self) -> Duration {
        Duration::from_secs(if self.error.lock().is_some() { 15 } else { 4 })
    }
}

enum Dialog {
    NewFolder(String),
    NewFile(String),
    Rename { from: String, to: String },
    ConfirmDelete(Vec<String>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SortKey {
    Name,
    Size,
    Modified,
    Owner,
    Group,
    Perms,
}

/// Most recent folders offered by the path box.
const HISTORY: usize = 20;

pub struct FileBrowser {
    generation: u64,
    fs: Option<Arc<dyn RemoteFs>>,
    pub cwd: String,
    home: String,
    path_edit: String,
    history: Vec<String>,
    entries: Vec<Entry>,
    selected: BTreeSet<String>,
    anchor: Option<String>,
    loading: bool,
    /// Number of the latest navigation; older listings arriving late are ignored.
    nav_seq: u64,
    /// Bumped when a different folder is shown (the listing fades in).
    listing_gen: u64,
    next_transfer_id: u64,
    /// The current folder came from a previous connection: go home if it is gone.
    fallback_home: bool,
    error: Option<String>,
    info: Option<(String, Instant)>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    transfers: Vec<Transfer>,
    dialog: Option<Dialog>,
    sort: (SortKey, bool),
    edited: Vec<(PathBuf, String)>,
    filter: String,
    /// Hidden-files toggle from the toolbar (overrides the setting).
    show_hidden: Option<bool>,
    /// Follow the terminal's working directory (see [`Self::set_terminal_folder_hint`]).
    pub follow_terminal_folder: bool,
    /// Set for one frame when the "Remote monitoring" button is clicked.
    pub remote_monitoring_toggled: bool,
    /// Shows the "Remote monitoring" button as active.
    pub remote_monitoring_active: bool,
    terminal_hint: Option<String>,
    hint_pending: bool,
}

impl Default for FileBrowser {
    fn default() -> Self {
        let (tx, rx) = channel();
        FileBrowser {
            generation: u64::MAX,
            fs: None,
            cwd: String::new(),
            home: String::new(),
            path_edit: String::new(),
            history: Vec::new(),
            entries: Vec::new(),
            selected: BTreeSet::new(),
            anchor: None,
            loading: false,
            nav_seq: 0,
            listing_gen: 0,
            next_transfer_id: 0,
            fallback_home: false,
            error: None,
            info: None,
            tx,
            rx,
            transfers: Vec::new(),
            dialog: None,
            sort: (SortKey::Name, true),
            edited: Vec::new(),
            filter: String::new(),
            show_hidden: None,
            follow_terminal_folder: true,
            remote_monitoring_toggled: false,
            remote_monitoring_active: false,
            terminal_hint: None,
            hint_pending: false,
        }
    }
}

/// Extract the working directory from a terminal title such as `user@host: /etc`,
/// `user@host:~/dir` or an OSC 7 `file://host/path` URL.
pub fn cwd_from_title(title: &str) -> Option<String> {
    let t = title.trim();
    if let Some(rest) = t.strip_prefix("file://") {
        let path = &rest[rest.find('/')?..];
        return Some(percent_decode(path)).filter(|p| !p.is_empty());
    }
    let at = t.find('@')?;
    let colon = at + t[at..].find(':')?;
    let path = t[colon + 1..].trim().trim_end_matches(['$', '#', '>', '%']).trim_end();
    if path.starts_with('/') || path == "~" || path.starts_with("~/") {
        Some(path.to_owned())
    } else {
        None
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len()
            && let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl FileBrowser {
    pub fn active_transfers(&self) -> usize {
        self.transfers
            .iter()
            .filter(|t| !t.finished.load(Ordering::Relaxed))
            .count()
    }

    /// Attach (or detach) the filesystem published by the session backend.
    pub fn sync_session(&mut self, fs: Option<Arc<dyn RemoteFs>>, home: &str, generation: u64, ctx: &egui::Context) {
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        self.fs = fs;
        self.entries.clear();
        self.selected.clear();
        self.error = None;
        // Drop listings still in flight on the previous session.
        self.nav_seq += 1;
        self.loading = false;
        if self.fs.is_some() {
            self.home = if home.is_empty() { "/".into() } else { home.to_owned() };
            self.fallback_home = !self.cwd.is_empty();
            if self.cwd.is_empty() {
                self.cwd = self.home.clone();
            }
            self.navigate(self.cwd.clone(), ctx);
        }
    }

    /// The terminal's current folder (from its title or OSC 7). When "Follow
    /// terminal folder" is on, the browser goes there whenever it changes.
    pub fn set_terminal_folder_hint(&mut self, path: Option<String>) {
        if path != self.terminal_hint {
            self.terminal_hint = path;
            self.hint_pending = self.terminal_hint.is_some();
        }
    }

    fn effective_hidden(&self, setting: bool) -> bool {
        self.show_hidden.unwrap_or(setting)
    }

    fn spawn<F, Fut>(&self, ctx: &egui::Context, f: F)
    where
        F: FnOnce(Arc<dyn RemoteFs>, Sender<Event>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let Some(fs) = self.fs.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        runtime().spawn(async move {
            f(fs, tx).await;
            ctx.request_repaint();
        });
    }

    /// Expand `~` against the home folder.
    fn expand_home(&self, path: &str) -> String {
        if path == "~" {
            self.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/") {
            fs::join(&self.home, rest)
        } else {
            path.to_owned()
        }
    }

    pub fn navigate(&mut self, path: String, ctx: &egui::Context) {
        let path = self.expand_home(&path);
        self.nav_seq += 1;
        let seq = self.nav_seq;
        self.loading = true;
        if let Some(fs) = &self.fs {
            self.path_edit = fs.display_path(&path);
        }
        self.spawn(ctx, move |fs, tx| async move {
            let result = async {
                let resolved = fs.canonicalize(&path).await?;
                let entries = fs.list(&resolved).await?;
                anyhow::Ok((resolved, entries))
            }
            .await;
            let _ = tx.send(match result {
                Ok((path, entries)) => Event::Listing { seq, path, entries },
                Err(e) => Event::NavError {
                    seq,
                    msg: format!("{}: {e:#}", fs.display_path(&path)),
                },
            });
        });
    }

    /// Navigate to what the user typed in the path box.
    fn navigate_input(&mut self, input: &str, ctx: &egui::Context) {
        let Some(fs) = &self.fs else { return };
        let input = input.trim();
        let path = if input == "~" || input.starts_with("~/") {
            self.expand_home(input)
        } else {
            fs.parse_path(input, &self.cwd)
        };
        self.navigate(path, ctx);
    }

    pub fn refresh(&mut self, ctx: &egui::Context) {
        let cwd = self.cwd.clone();
        if !cwd.is_empty() {
            self.navigate(cwd, ctx);
        }
    }

    fn new_transfer(&mut self, name: String, upload: bool, total: u64) -> Transfer {
        self.next_transfer_id += 1;
        let t = Transfer {
            id: self.next_transfer_id,
            name,
            upload,
            total: Arc::new(AtomicU64::new(total)),
            progress: Progress::default(),
            finished: Arc::new(AtomicBool::new(false)),
            error: Arc::new(Mutex::new(None)),
            finished_at: None,
        };
        self.transfers.push(t.clone());
        t
    }

    /// Download entries (files or folders) of the current folder into a local folder.
    pub fn download(&mut self, names: Vec<String>, dest: PathBuf, ctx: &egui::Context) {
        for name in names {
            let Some(entry) = self.entries.iter().find(|e| e.name == name).cloned() else {
                continue;
            };
            let remote = fs::join(&self.cwd, &name);
            let t = self.new_transfer(name.clone(), false, if entry.is_dir { 0 } else { entry.size });
            let dest = dest.clone();
            self.spawn(ctx, move |fs, tx| async move {
                let result: anyhow::Result<usize> = async {
                    let mut skipped = 0;
                    if entry.is_dir {
                        let (files, dirs) = walk_remote(&*fs, &remote).await?;
                        let total = files.iter().filter(|f| !f.dir_link).map(|f| f.size).sum();
                        t.total.store(total, Ordering::Relaxed);
                        let base = fs::parent(&remote);
                        for d in &dirs {
                            tokio::fs::create_dir_all(local_path_for(&dest, &base, d)?).await?;
                        }
                        for f in &files {
                            if f.dir_link {
                                skipped += 1;
                                continue;
                            }
                            let local = local_path_for(&dest, &base, &f.path)?;
                            match download_to(&*fs, &f.path, &local, &t.progress).await {
                                // Dangling symlink.
                                Err(e) if f.is_link && fs::is_not_found(&e) => skipped += 1,
                                r => r?,
                            }
                        }
                    } else {
                        let local = dest.join(local_component(&name)?);
                        download_to(&*fs, &remote, &local, &t.progress).await?;
                    }
                    Ok(skipped)
                }
                .await;
                match result {
                    Ok(skipped) => {
                        t.complete(None);
                        let _ = tx.send(Event::Info(format!("Downloaded {name}{}", skipped_note(skipped))));
                    }
                    Err(e) => t.complete(Some(format!("{e:#}"))),
                }
            });
        }
    }

    /// Upload local files or folders into the remote folder `remote_dir`.
    pub fn upload(&mut self, paths: Vec<PathBuf>, remote_dir: String, ctx: &egui::Context) {
        for path in paths {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let t = self.new_transfer(name.clone(), true, if path.is_dir() { 0 } else { size });
            let remote_dir = remote_dir.clone();
            self.spawn(ctx, move |fs, tx| async move {
                let result: anyhow::Result<usize> = async {
                    if path.is_dir() {
                        let root = path.clone();
                        let (files, dirs, skipped) = tokio::task::spawn_blocking(move || walk_local(&root)).await??;
                        t.total.store(files.iter().map(|f| f.1).sum(), Ordering::Relaxed);
                        let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                        let remote_of = |p: &std::path::Path| -> String {
                            let rel = p.strip_prefix(&base).unwrap_or(p);
                            let rel: Vec<String> = rel
                                .components()
                                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                                .collect();
                            fs::join(&remote_dir, &rel.join("/"))
                        };
                        for d in &dirs {
                            let r = remote_of(d);
                            if !fs.exists(&r).await.unwrap_or(false) {
                                fs.mkdir(&r).await?;
                            }
                        }
                        for (f, _) in &files {
                            upload_from(&*fs, f, &remote_of(f), &t.progress).await?;
                        }
                        Ok(skipped)
                    } else {
                        upload_from(&*fs, &path, &fs::join(&remote_dir, &name), &t.progress).await?;
                        Ok(0)
                    }
                }
                .await;
                match result {
                    Ok(skipped) => {
                        t.complete(None);
                        if skipped > 0 {
                            let _ = tx.send(Event::Info(format!("Uploaded {name}{}", skipped_note(skipped))));
                        }
                    }
                    Err(e) => t.complete(Some(format!("{e:#}"))),
                }
                let _ = tx.send(Event::Refresh);
            });
        }
    }

    fn upload_file_to(&mut self, local: PathBuf, remote: String, ctx: &egui::Context) {
        let name = local
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
        let t = self.new_transfer(name.clone(), true, size);
        self.spawn(ctx, move |fs, tx| async move {
            match upload_from(&*fs, &local, &remote, &t.progress).await {
                Ok(()) => {
                    t.complete(None);
                    let _ = tx.send(Event::Info(format!("Uploaded {name}")));
                }
                Err(e) => t.complete(Some(format!("{e:#}"))),
            }
            let _ = tx.send(Event::Refresh);
        });
    }

    /// Download to a temp folder, open with the default application and watch for edits.
    fn open_remote_file(&mut self, name: String, ctx: &egui::Context) {
        let remote = fs::join(&self.cwd, &name);
        let dir = crate::util::temp_dir().join(&uuid::Uuid::new_v4().simple().to_string()[..8]);
        let size = self.entries.iter().find(|e| e.name == name).map(|e| e.size).unwrap_or(0);
        let t = self.new_transfer(name.clone(), false, size);
        self.spawn(ctx, move |fs, tx| async move {
            let result: anyhow::Result<PathBuf> = async {
                // Keep shell metacharacters out of the path handed to the opener.
                let local = dir.join(local_component(&name.replace(['&', '^', '%', '!', ',', ';', '='], "_"))?);
                tokio::fs::create_dir_all(&dir).await?;
                download_to(&*fs, &remote, &local, &t.progress).await?;
                Ok(local)
            }
            .await;
            let local = match result {
                Ok(local) => {
                    t.complete(None);
                    local
                }
                Err(e) => {
                    t.complete(Some(format!("{e:#}")));
                    let _ = tokio::fs::remove_dir(&dir).await;
                    return;
                }
            };
            // Baseline taken before the editor starts, so an early save is not missed.
            let start = std::fs::metadata(&local).and_then(|m| m.modified()).ok();
            if let Err(e) = open_with_default_app(&local.to_string_lossy()) {
                let _ = tx.send(Event::Error(format!("Open {name}: {e}")));
                return;
            }
            // Watch the local copy for changes for up to 8 hours. Editors that save by
            // delete + rename make the file vanish briefly, so only give up after it has
            // been missing for a while.
            std::thread::spawn(move || {
                let mut last = start;
                let mut misses = 0;
                let deadline = Instant::now() + Duration::from_secs(8 * 3600);
                while Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1000));
                    let Ok(m) = std::fs::metadata(&local).and_then(|m| m.modified()) else {
                        misses += 1;
                        if misses >= 30 {
                            break;
                        }
                        continue;
                    };
                    misses = 0;
                    if Some(m) != last {
                        last = Some(m);
                        if tx
                            .send(Event::LocalEdited {
                                local: local.clone(),
                                remote: remote.clone(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            });
        });
    }

    fn delete(&mut self, names: Vec<String>, ctx: &egui::Context) {
        let cwd = self.cwd.clone();
        let entries: Vec<Entry> = self
            .entries
            .iter()
            .filter(|e| names.contains(&e.name))
            .cloned()
            .collect();
        self.spawn(ctx, move |fs, tx| async move {
            for e in entries {
                let path = fs::join(&cwd, &e.name);
                let result: anyhow::Result<()> = async {
                    fs.check_remove(&path)?;
                    if e.is_dir && !e.is_link {
                        let (files, dirs) = walk_remote(&*fs, &path).await?;
                        // Symlinks (including links to directories) are removed, not followed.
                        for f in files {
                            fs.remove_file(&f.path).await?;
                        }
                        // Deepest directories first.
                        let mut dirs = dirs;
                        dirs.sort_by_key(|d| std::cmp::Reverse(d.matches('/').count()));
                        for d in dirs {
                            fs.remove_dir(&d).await?;
                        }
                    } else {
                        fs.remove_file(&path).await?;
                    }
                    Ok(())
                }
                .await;
                if let Err(err) = result {
                    let _ = tx.send(Event::Error(format!("Delete {}: {err:#}", e.name)));
                }
            }
            let _ = tx.send(Event::Refresh);
        });
    }

    fn valid_name(&mut self, name: &str) -> bool {
        if name.contains('/') || name == "." || name == ".." {
            self.error = Some(format!("Invalid name \"{name}\""));
            return false;
        }
        true
    }

    fn mkdir(&mut self, name: String, ctx: &egui::Context) {
        if !self.valid_name(&name) {
            return;
        }
        let path = fs::join(&self.cwd, &name);
        self.spawn(ctx, move |fs, tx| async move {
            if let Err(e) = fs.mkdir(&path).await {
                let _ = tx.send(Event::Error(format!("Create folder: {e:#}")));
            }
            let _ = tx.send(Event::Refresh);
        });
    }

    fn new_file(&mut self, name: String, ctx: &egui::Context) {
        if !self.valid_name(&name) {
            return;
        }
        let path = fs::join(&self.cwd, &name);
        self.spawn(ctx, move |fs, tx| async move {
            let result: anyhow::Result<()> = async {
                if fs.exists(&path).await? {
                    anyhow::bail!("\"{name}\" already exists");
                }
                fs.write(&path, &mut tokio::io::empty(), 0, &Progress::default()).await
            }
            .await;
            if let Err(e) = result {
                let _ = tx.send(Event::Error(format!("Create file: {e:#}")));
            }
            let _ = tx.send(Event::Refresh);
        });
    }

    fn rename(&mut self, from: String, to: String, ctx: &egui::Context) {
        let Some(fs_ref) = &self.fs else { return };
        let is_dir = self.entries.iter().any(|e| e.name == from && e.is_dir && !e.is_link);
        let caps = fs_ref.caps();
        if (is_dir && !caps.rename_dirs) || (!is_dir && !caps.rename_files) {
            self.error = Some(format!("{} cannot rename {}", fs_ref.protocol(), if is_dir { "folders" } else { "files" }));
            return;
        }
        let a = fs::join(&self.cwd, &from);
        let b = if to.starts_with('/') { to } else { fs::join(&self.cwd, &to) };
        let case_only = a.to_lowercase() == b.to_lowercase();
        self.spawn(ctx, move |fs, tx| async move {
            let result: anyhow::Result<()> = async {
                // Never silently replace another file.
                if !case_only && fs.exists(&b).await.unwrap_or(false) {
                    anyhow::bail!("\"{}\" already exists", fs::base_name(&b));
                }
                fs.rename(&a, &b).await
            }
            .await;
            if let Err(e) = result {
                let _ = tx.send(Event::Error(format!("Rename: {e:#}")));
            }
            let _ = tx.send(Event::Refresh);
        });
    }

    fn remember(&mut self, path: &str) {
        self.history.retain(|p| p != path);
        self.history.insert(0, path.to_owned());
        self.history.truncate(HISTORY);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Listing { seq, path, entries } => {
                    if seq != self.nav_seq {
                        continue;
                    }
                    if path != self.cwd || self.entries.is_empty() {
                        self.listing_gen += 1;
                    }
                    if path != self.cwd {
                        self.selected.clear();
                        self.filter.clear();
                    }
                    self.cwd = path.clone();
                    self.remember(&path);
                    if let Some(fs) = &self.fs {
                        self.path_edit = fs.display_path(&path);
                    }
                    self.entries = entries;
                    self.selected.retain(|n| self.entries.iter().any(|e| &e.name == n));
                    self.loading = false;
                    self.fallback_home = false;
                    self.error = None;
                    self.sort_entries();
                }
                Event::NavError { seq, msg } => {
                    if seq == self.nav_seq {
                        self.loading = false;
                        if std::mem::take(&mut self.fallback_home) && self.cwd != self.home {
                            // The folder of a previous connection is gone: start at home.
                            let home = self.home.clone();
                            self.navigate(home, ctx);
                        } else {
                            self.error = Some(msg);
                            if let Some(fs) = &self.fs {
                                self.path_edit = fs.display_path(&self.cwd);
                            }
                        }
                    }
                }
                Event::Error(e) => self.error = Some(e),
                Event::Info(msg) => self.info = Some((msg, Instant::now())),
                Event::Refresh => self.refresh(ctx),
                Event::LocalEdited { local, remote } => {
                    if !self.edited.iter().any(|(l, _)| l == &local) {
                        self.edited.push((local, remote));
                    }
                }
            }
        }
        for t in &mut self.transfers {
            if t.finished.load(Ordering::Relaxed) && t.finished_at.is_none() {
                t.finished_at = Some(Instant::now());
            }
        }
        // Finished transfers fade out in `ui`; drop those left over while hidden.
        self.transfers
            .retain(|t| t.finished_at.is_none_or(|f| f.elapsed() < t.linger() + Duration::from_secs(2)));
        if self.active_transfers() > 0 {
            // Progress comes from background tasks: refresh the bars a few times a second.
            ctx.request_repaint_after(Duration::from_millis(200));
        } else if let Some(wait) = self
            .transfers
            .iter()
            .filter_map(|t| t.finished_at.map(|f| t.linger().saturating_sub(f.elapsed())))
            .min()
        {
            // Wake up once, when the next finished transfer starts fading out.
            ctx.request_repaint_after(wait);
        }
        if self.hint_pending && self.follow_terminal_folder && self.fs.is_some() {
            self.hint_pending = false;
            if let Some(hint) = self.terminal_hint.clone() {
                let target = self.expand_home(&hint);
                if target != self.cwd {
                    self.navigate(target, ctx);
                }
            }
        }
    }

    fn sort_entries(&mut self) {
        let (key, asc) = self.sort;
        self.entries.sort_by(|a, b| {
            let dirs_first = b.is_dir.cmp(&a.is_dir);
            let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
            let ord = match key {
                SortKey::Name => by_name(),
                SortKey::Size => a.size.cmp(&b.size).then_with(by_name),
                SortKey::Modified => a.mtime.cmp(&b.mtime).then_with(by_name),
                SortKey::Owner => a.owner.cmp(&b.owner).then_with(by_name),
                SortKey::Group => a.group.cmp(&b.group).then_with(by_name),
                SortKey::Perms => a.perms.cmp(&b.perms).then_with(by_name),
            };
            dirs_first.then(if asc { ord } else { ord.reverse() })
        });
    }

    fn selected_names(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_titles() {
        assert_eq!(cwd_from_title("root@server: /etc").as_deref(), Some("/etc"));
        assert_eq!(cwd_from_title("user@host: ~/projects/x").as_deref(), Some("~/projects/x"));
        assert_eq!(cwd_from_title("user@host:~").as_deref(), Some("~"));
        assert_eq!(cwd_from_title("user@host:/var/log$").as_deref(), Some("/var/log"));
        assert_eq!(cwd_from_title("file://host/home/me/My%20Dir").as_deref(), Some("/home/me/My Dir"));
        assert_eq!(cwd_from_title("vim notes.txt"), None);
        assert_eq!(cwd_from_title("user@host: vim"), None);
        assert_eq!(cwd_from_title("Windows PowerShell"), None);
        assert_eq!(percent_decode("a%2"), "a%2");
    }

    #[test]
    fn follows_terminal_folder_hint() {
        let ctx = egui::Context::default();
        let mut b = FileBrowser {
            fs: Some(Arc::new(fs::local::LocalFs)),
            home: "/home".into(),
            cwd: "/x".into(),
            ..Default::default()
        };
        b.set_terminal_folder_hint(Some("~/dir".into()));
        b.poll(&ctx);
        assert!(!b.hint_pending);
        assert!(b.loading, "navigation started");
        assert_eq!(b.path_edit, b.fs.as_ref().unwrap().display_path("/home/dir"));

        // Unchanged hints do nothing; following can be switched off.
        b.loading = false;
        b.set_terminal_folder_hint(Some("~/dir".into()));
        b.poll(&ctx);
        assert!(!b.loading);
        b.follow_terminal_folder = false;
        b.set_terminal_folder_hint(Some("/etc".into()));
        b.poll(&ctx);
        assert!(!b.loading && b.hint_pending);
    }
}
