//! Native, copy-only exports. Snapshot the selection and its connection at
//! drag start. Never resolve a later request against the current tab or path.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::transfer::{download_to, local_component, local_path_for, walk_tree};
use super::{Event, FileBrowser, Transfer};
use crate::fs::{self, Entry, RemoteFs};
use crate::util::runtime;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) use wayland::{install, poll, shutdown};

#[cfg(all(unix, not(target_os = "macos")))]
fn uri_list(paths: Vec<PathBuf>) -> anyhow::Result<Vec<u8>> {
    let mut uris = String::new();
    for path in paths {
        let url = url::Url::from_file_path(path).map_err(|_| anyhow::anyhow!("Invalid drag path"))?;
        uris.push_str(url.as_str());
        uris.push_str("\r\n");
    }
    Ok(uris.into_bytes())
}

struct Offer {
    fs: Arc<dyn RemoteFs>,
    dir: String,
    entries: Vec<Entry>,
    transfer: Transfer,
}

struct Item {
    remote: String,
    relative: PathBuf,
    size: u64,
    directory: bool,
    link: bool,
}

impl FileBrowser {
    fn drag_selection(&mut self, visible: &[Entry], index: usize) -> Vec<Entry> {
        let name = &visible[index].name;
        if !self.selected.contains(name) {
            self.selected.clear();
            self.selected.insert(name.clone());
            self.anchor = Some(name.clone());
        }
        visible.iter().filter(|e| self.selected.contains(&e.name)).cloned().collect()
    }

    pub(super) fn drag_out(&mut self, visible: &[Entry], index: usize, ctx: &egui::Context) {
        let Some(fs) = self.fs.clone() else { return };
        let entries = self.drag_selection(visible, index);
        let label = if entries.len() == 1 { entries[0].name.clone() } else { format!("{} items", entries.len()) };
        let transfer = self.new_transfer(label, false, 0);
        self.drag_id = Some(transfer.id);
        let offer = Offer { fs, dir: self.cwd.clone(), entries, transfer: transfer.clone() };
        if let Err(e) = self.start_drag(offer, ctx) {
            transfer.complete(Some(format!("{e:#}")));
            return;
        }
        // The native drag loop takes the pointer, including the release.
        // Finish egui's gesture so the next drag can start immediately.
        // On X11 winit retains its grab and receives the real release.
        #[cfg(all(unix, not(target_os = "macos")))]
        if !wayland::active() {
            return;
        }
        ctx.stop_dragging();
        ctx.input_mut(|i| i.pointer = Default::default());
    }

    #[cfg(target_os = "macos")]
    fn start_drag(&self, offer: Offer, ctx: &egui::Context) -> anyhow::Result<()> {
        macos::start(offer, self.tx.clone(), ctx.clone())
    }

    #[cfg(not(target_os = "macos"))]
    fn start_drag(&self, offer: Offer, ctx: &egui::Context) -> anyhow::Result<()> {
        #[cfg(all(unix, not(target_os = "macos")))]
        if wayland::active() {
            return wayland::start(offer, self.tx.clone());
        }
        let ctx = ctx.clone();
        let tx = self.tx.clone();
        let transfer = offer.transfer.clone();
        #[cfg(windows)]
        windows::release_capture();
        std::thread::Builder::new().name("file-drag".into()).spawn(move || {
            #[cfg(windows)]
            let result = windows::run(offer);
            #[cfg(all(unix, not(target_os = "macos")))]
            let result = x11::run(offer, &ctx);
            match result {
                Ok(true) => transfer.complete(None),
                Ok(false) => {
                    let _ = tx.send(Event::DragCancelled(transfer.id));
                }
                Err(e) => transfer.complete(Some(format!("{e:#}"))),
            }
            ctx.request_repaint();
        })?;
        Ok(())
    }
}

impl Offer {
    /// Parents precede children, including empty directories. Reject aliases
    /// instead of silently turning two remote entries into one local file.
    async fn manifest(&self) -> anyhow::Result<Vec<Item>> {
        let progress = &self.transfer.progress;
        let mut items = Vec::new();
        let mut names = HashSet::new();
        let mut total = 0u64;
        let mut add = |remote: String, directory: bool, size: u64, link: bool| -> anyhow::Result<()> {
            let relative = local_path_for(Path::new(""), &self.dir, &remote)?;
            let mut key = relative.to_string_lossy().into_owned();
            if cfg!(any(windows, target_os = "macos")) {
                key = key.to_lowercase();
            }
            anyhow::ensure!(names.insert(key), "Two items have the same local name");
            total = total.saturating_add(size);
            items.push(Item { remote, relative, size, directory, link });
            Ok(())
        };
        for entry in &self.entries {
            progress.check()?;
            local_component(&entry.name)?;
            anyhow::ensure!(!entry.name.contains('/'), "Invalid file name");
            let root = fs::join(&self.dir, &entry.name);
            if entry.is_dir {
                anyhow::ensure!(!entry.is_link, "Cannot drag a linked directory");
                let (files, dirs) = walk_tree(&*self.fs, &root, Some(progress)).await?;
                for dir in dirs {
                    add(dir, true, 0, false)?;
                }
                for file in files.into_iter().filter(|f| !f.dir_link) {
                    add(file.path, false, file.size, file.is_link)?;
                }
            } else {
                add(root, false, entry.size, entry.is_link)?;
            }
        }
        self.transfer.total.fetch_add(total, Ordering::Relaxed);
        Ok(items)
    }

    async fn save(&self, item: &Item, path: &Path) -> anyhow::Result<()> {
        self.transfer.progress.check()?;
        download_to(&*self.fs, &item.remote, path, &self.transfer.progress).await?;
        self.transfer.progress.check()
    }

    #[cfg(any(unix, test))]
    async fn prepare(&self, dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
        use super::transfer::{WIDTH, run_files};
        let mut items = self.manifest().await?;
        let mut roots = Vec::new();
        for item in &items {
            self.transfer.progress.check()?;
            let path = dir.join(&item.relative);
            if item.directory {
                tokio::fs::create_dir(&path).await?;
            }
            if item.relative.components().count() == 1 {
                roots.push(path);
            }
        }
        items.retain(|i| !i.directory);
        let files = &items;
        run_files(files.len(), WIDTH, |i| files[i].size, |i| async move {
            let item = &files[i];
            match self.save(item, &dir.join(&item.relative)).await {
                Err(e) if item.link && item.relative.components().count() > 1 && fs::is_not_found(&e) => Ok(()),
                result => result,
            }
        }).await?;
        self.transfer.progress.check()?;
        Ok(roots)
    }
}

/// Private staging area under the same age-based cleanup as external edits.
/// A failed or cancelled drag drops the guard and removes its files immediately.
#[cfg(not(target_os = "macos"))]
fn staging() -> anyhow::Result<tempfile::TempDir> {
    let base = crate::util::temp_dir();
    std::fs::create_dir_all(&base)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("drag-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(base)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::local::{LocalFs, from_native};

    pub(super) fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry { name: name.into(), is_dir, size, ..Default::default() }
    }

    pub(super) fn local_offer(dir: &Path, entries: Vec<Entry>) -> Offer {
        Offer {
            entries,
            fs: Arc::new(LocalFs),
            dir: from_native(dir).unwrap(),
            transfer: FileBrowser::default().new_transfer("Copy".into(), false, 0),
        }
    }

    #[test]
    fn dragging_a_selection_keeps_only_visible_rows_in_display_order() {
        let mut browser = FileBrowser::default();
        let rows = [entry("folder", true, 0), entry("a", false, 0), entry("b", false, 0)];
        browser.selected.extend(["folder".into(), "b".into(), "filtered".into()]);
        assert_eq!(browser.drag_selection(&rows, 2), [rows[0].clone(), rows[2].clone()]);
        assert_eq!(browser.drag_selection(&rows, 1), [rows[1].clone()]);
        assert_eq!(browser.selected_names(), ["a"]);
    }

    #[tokio::test]
    async fn exports_complete_trees_and_never_moves_the_source() -> anyhow::Result<()> {
        let source = tempfile::tempdir()?;
        let dest = tempfile::tempdir()?;
        std::fs::create_dir_all(source.path().join("folder/empty"))?;
        std::fs::write(source.path().join("folder/file.txt"), b"hello")?;
        std::fs::write(source.path().join("a #1"), b"ok")?;
        let offer = local_offer(source.path(), vec![entry("folder", true, 0), entry("a #1", false, 2)]);
        let roots = offer.prepare(dest.path()).await?;
        assert_eq!(roots, [dest.path().join("folder"), dest.path().join("a #1")]);
        for root in [dest.path(), source.path()] {
            assert_eq!(std::fs::read(root.join("folder/file.txt"))?, b"hello");
            assert_eq!(std::fs::read(root.join("a #1"))?, b"ok");
            assert!(root.join("folder/empty").is_dir());
        }
        assert_eq!(offer.transfer.total.load(Ordering::Relaxed), 7);
        assert_eq!(offer.transfer.progress.done.load(Ordering::Relaxed), 7);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_names_collisions_and_cancellation_publish_nothing() -> anyhow::Result<()> {
        let source = tempfile::tempdir()?;
        let dest = tempfile::tempdir()?;
        std::fs::write(source.path().join("file"), b"ok")?;
        for entries in [
            vec![entry("../file", false, 2)],
            vec![entry("file", false, 2), entry("file", false, 2)],
            vec![entry("file", false, 2)],
        ] {
            let offer = local_offer(source.path(), entries);
            if offer.entries.len() == 1 && offer.entries[0].name == "file" {
                offer.transfer.progress.cancel.store(true, Ordering::Relaxed);
            }
            assert!(offer.prepare(dest.path()).await.is_err());
            assert!(std::fs::read_dir(dest.path())?.next().is_none());
        }
        Ok(())
    }
}
