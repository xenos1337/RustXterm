//! Bounded folder operations. The browser still treats each selection as one transfer.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::future::join_all;

use super::transfer::{
    WIDTH, download_to, independent, local_path_for, run, run_files, upload_from, walk_local, walk_remote, walk_tree,
};
use super::{Progress, RemoteFs, Transfer, fs};

// Interior spaces and brackets survive local name conversion. Keep the
// stricter set for remote mutations, where server name handling can vary.
const LOCAL_PUNCTUATION: &[u8] = b"._- ()[]";
const REMOTE_PUNCTUATION: &[u8] = b"._-";

// The selected root is common to all operations. Retain every component
// below it for alias checks, rejecting malformed or repeated separators.
fn independent_descendants<'a>(root: &str, paths: impl Iterator<Item = &'a String>, punctuation: &[u8]) -> bool {
    let prefix = fs::join(root, "");
    independent(paths.map(|path| {
        path.strip_prefix(&prefix).filter(|name| !name.starts_with('/')).unwrap_or("")
    }), punctuation)
}

pub(super) async fn download(fs: &dyn RemoteFs, remote: &str, dest: &Path, t: &Transfer) -> anyhow::Result<usize> {
    let (files, dirs) = walk_tree(fs, remote, Some(&t.progress)).await?;
    let total = files.iter().filter(|f| !f.dir_link).map(|f| f.size).sum();
    t.total.store(total, Ordering::Relaxed);
    t.progress.check()?;
    let base = &fs::parent(remote);
    let root = local_path_for(dest, base, remote)?;
    // Existing trees can contain directory links or junctions, so only use
    // concurrent writers when we created the root ourselves.
    tokio::fs::create_dir_all(dest).await?;
    let fresh = match tokio::fs::create_dir(&root).await {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            tokio::fs::create_dir_all(&root).await?;
            false
        }
        Err(e) => return Err(e.into()),
    };
    for d in dirs.iter().skip(1) {
        t.progress.check()?;
        tokio::fs::create_dir_all(local_path_for(dest, base, d)?).await?;
    }
    let destinations = files.iter().filter(|f| !f.dir_link).map(|f| &f.path);
    let parallel = fresh && independent_descendants(remote, dirs.iter().skip(1).chain(destinations), LOCAL_PUNCTUATION);
    let files = &files;
    let jobs = |i: usize| async move {
        let f = &files[i];
        if f.dir_link {
            return Ok(1);
        }
        t.progress.check()?;
        let local = local_path_for(dest, base, &f.path)?;
        match download_to(fs, &f.path, &local, &t.progress).await {
            Err(e) if f.is_link && fs::is_not_found(&e) => Ok(1),
            result => result.map(|()| 0),
        }
    };
    let width = if parallel { WIDTH } else { 1 };
    let skips = run_files(files.len(), width, |i| files[i].size, jobs).await?;
    Ok(skips.into_iter().sum())
}

fn upload_name(base: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(base).unwrap_or(path);
    let parts: Vec<_> = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    parts.join("/")
}

pub(super) async fn upload(fs: &dyn RemoteFs, path: &Path, remote: &str, t: &Transfer) -> anyhow::Result<usize> {
    let root = path.to_owned();
    let (files, dirs, skipped) = tokio::task::spawn_blocking(move || walk_local(&root)).await??;
    t.total.store(files.iter().map(|f| f.1).sum(), Ordering::Relaxed);
    let base = path.parent().unwrap_or_else(|| Path::new(""));
    let (root, children) = dirs.split_first().expect("local walk includes root");
    let prefix = fs::join(remote, &upload_name(base, root));
    let fresh = create(fs, &prefix, &t.progress).await?;
    // Only names below a freshly created root can be independent. Build
    // complete remote paths only as their operations start.
    let destinations = children.iter().chain(files.iter().map(|(f, _)| f));
    let mut parallel = fresh && independent(destinations.map(|p| upload_name(root, p)), REMOTE_PUNCTUATION);
    let target = |p: &Path| fs::join(&prefix, &upload_name(root, p));

    for batch in children.chunks(WIDTH) {
        parallel = create_batch(fs, batch, target, &t.progress, parallel).await?;
    }
    let files = &files;
    let stopped = &AtomicBool::new(false);
    let jobs = |i: usize| async move {
        let (f, _) = &files[i];
        t.progress.check()?;
        mutate(stopped, upload_from(fs, f, &target(f), &t.progress)).await
    };
    let width = if parallel { WIDTH } else { 1 };
    run_files(files.len(), width, |i| files[i].1, jobs).await?;
    Ok(skipped)
}

// Keep a fixed slice of the depth-first walk. A parent outside this
// batch has already succeeded. Within it, wait for the direct parent.
async fn create_batch(
    fs: &dyn RemoteFs,
    dirs: &[PathBuf],
    target: impl Fn(&Path) -> String,
    progress: &Progress,
    mut parallel: bool,
) -> anyhow::Result<bool> {
    let mut pending: Vec<_> = (0..dirs.len()).collect();
    let mut failure = None;
    while !pending.is_empty() && !progress.cancelled() {
        let stopped = &AtomicBool::new(false);
        let mut ready = Vec::new();
        for &i in &pending {
            let parent = dirs[i].parent();
            if pending.iter().any(|&j| j < i && Some(dirs[j].as_path()) == parent) {
                continue;
            }
            let path = target(&dirs[i]);
            ready.push(async move { (i, mutate(stopped, create(fs, &path, progress)).await) });
            if !parallel {
                break;
            }
        }
        // Drain this round. After a failure only unresolved paths earlier
        // in walk order can still change which error must be reported.
        for (i, result) in join_all(ready).await {
            match result {
                Ok(fresh) => {
                    parallel &= fresh;
                    pending.retain(|&j| j != i);
                }
                Err(err) => {
                    pending.retain(|&j| j < i);
                    failure = Some(err);
                    break;
                }
            }
        }
    }
    if let Some(err) = failure {
        return Err(err);
    }
    progress.check()?;
    Ok(parallel)
}

fn depth(path: &str) -> usize {
    path.bytes().filter(|&b| b == b'/').count()
}

// Keep the existing mkdir attempt when the existence check itself fails.
// In that case we cannot assume that the destination is fresh.
async fn create(fs: &dyn RemoteFs, dir: &str, progress: &Progress) -> anyhow::Result<bool> {
    progress.check()?;
    let exists = fs.exists(dir).await;
    let fresh = matches!(exists, Ok(false));
    if !exists.unwrap_or(false) {
        progress.check()?;
        fs.mkdir(dir).await?;
    }
    Ok(fresh)
}

// A batch can observe a synchronous failure before polling its remaining
// operations. Drain active siblings, but never start another mutation.
// The earlier error always wins over a skipped sibling's unused result.
async fn mutate<T: Default>(stopped: &AtomicBool, request: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
    if stopped.load(Ordering::Relaxed) {
        return Ok(T::default());
    }
    request.await.inspect_err(|_| stopped.store(true, Ordering::Relaxed))
}

pub(super) async fn remove(fs: &dyn RemoteFs, path: &str) -> anyhow::Result<()> {
    let (files, mut dirs) = walk_remote(fs, path).await?;
    // The caller checked the selection before walking it. Check descendants
    // before submitting any destructive operation.
    let descendants = dirs.iter().skip(1).chain(files.iter().map(|f| &f.path));
    for child in descendants.clone() {
        fs.check_remove(child)?;
    }
    let parallel = independent_descendants(path, descendants, REMOTE_PUNCTUATION);
    let width = if parallel { WIDTH } else { 1 };
    // Directory links are leaves too. Never remove a parent before its
    // children have all been successfully removed.
    let stopped = AtomicBool::new(false);
    run(files.len(), width, |i| mutate(&stopped, fs.remove_file(&files[i].path))).await?;
    dirs.sort_by_key(|dir| std::cmp::Reverse(depth(dir)));
    for level in dirs.chunk_by(|a, b| depth(a) == depth(b)) {
        run(level.len(), width, |i| mutate(&stopped, fs.remove_dir(&level[i]))).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_downloads_allow_common_names_but_reject_possible_aliases() {
        let files = ["/root/My photos/Trip (1).jpg", "/root/My photos/Trip [2].jpg"].map(String::from);
        assert!(independent_descendants("/root", files.iter(), LOCAL_PUNCTUATION));
        assert!(!independent_descendants("/root", files.iter(), REMOTE_PUNCTUATION));
        for name in ["trip (1).JPG", "file ", "file.", "CON .txt", "FILE~1", "a:b", "a\\b", "é"] {
            let other = format!("/root/My photos/{name}");
            let paths = files.iter().chain([&other]);
            assert!(!independent_descendants("/root", paths, LOCAL_PUNCTUATION), "{name}");
        }
    }
}
