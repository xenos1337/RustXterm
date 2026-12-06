//! Filesystems behind the file browser: SFTP, FTP/FTPS, S3-compatible object
//! storage and local folders, all seen through [`RemoteFs`].
//!
//! Paths are always absolute, `/`-separated strings. Each implementation maps
//! them to its own namespace (S3: `/bucket/key`, Windows: `/C:/Users/...`).

pub mod ftp;
pub mod listing;
pub mod local;
pub mod s3;
pub mod sftp;
pub mod sigv4;
pub mod tls;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// One directory entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// A directory, or a link to one.
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Modification time (Unix seconds).
    pub mtime: Option<i64>,
    /// `rwxr-xr-x`-style permissions, empty when unknown.
    pub perms: String,
    pub owner: String,
    pub group: String,
    /// Hidden by a file attribute (dot files are hidden by name).
    pub hidden: bool,
}

/// What a filesystem supports, so the browser can hide or explain missing features.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub rename_files: bool,
    pub rename_dirs: bool,
    /// Owner/group columns carry information.
    pub ownership: bool,
}

/// Transfer progress shared with the UI.
#[derive(Clone, Default)]
pub struct Progress {
    pub done: Arc<AtomicU64>,
    pub cancel: Arc<AtomicBool>,
}

impl Progress {
    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> anyhow::Result<()> {
        if self.cancelled() {
            anyhow::bail!("cancelled");
        }
        Ok(())
    }
}

/// "No such file or directory" from any backend, so callers can tell it apart.
#[derive(Debug)]
pub struct NotFound(pub String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: no such file or directory", self.0)
    }
}

impl std::error::Error for NotFound {}

pub fn is_not_found(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.is::<NotFound>() || c.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

pub type DynRead<'a> = &'a mut (dyn AsyncRead + Send + Unpin);
pub type DynWrite<'a> = &'a mut (dyn AsyncWrite + Send + Unpin);

#[async_trait::async_trait]
pub trait RemoteFs: Send + Sync {
    /// Short protocol name for messages ("SFTP", "FTP", ...).
    fn protocol(&self) -> &'static str;

    fn caps(&self) -> Caps;

    /// How `path` is shown to the user.
    fn display_path(&self, path: &str) -> String {
        path.to_owned()
    }

    /// Turn what the user typed (absolute, or relative to `cwd`) into a path.
    fn parse_path(&self, input: &str, cwd: &str) -> String {
        resolve(cwd, input.trim())
    }

    /// Refuse removals that must never happen (drive roots, whole buckets) before
    /// anything below them is deleted.
    fn check_remove(&self, _path: &str) -> anyhow::Result<()> {
        Ok(())
    }

    /// Absolute form of the directory `path`; fails if it is not a directory.
    async fn canonicalize(&self, path: &str) -> anyhow::Result<String>;

    async fn list(&self, dir: &str) -> anyhow::Result<Vec<Entry>>;

    async fn exists(&self, path: &str) -> anyhow::Result<bool>;

    /// Stream the file at `path` into `dst` (not flushed or closed).
    async fn read(&self, path: &str, dst: DynWrite<'_>, progress: &Progress) -> anyhow::Result<()>;

    /// Store `src` (`size` bytes) as `path`, replacing an existing file. Success
    /// means the server accepted all the data. A file created by a failed upload
    /// is removed; an existing file being overwritten is not deleted.
    async fn write(&self, path: &str, src: DynRead<'_>, size: u64, progress: &Progress) -> anyhow::Result<()>;

    async fn mkdir(&self, path: &str) -> anyhow::Result<()>;

    async fn remove_file(&self, path: &str) -> anyhow::Result<()>;

    /// Remove an empty directory.
    async fn remove_dir(&self, path: &str) -> anyhow::Result<()>;

    async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()>;
}

/// Copy `reader` into `writer` (without closing it), counting progress.
pub async fn copy<R, W>(reader: &mut R, writer: &mut W, progress: &Progress) -> anyhow::Result<u64>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
{
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        progress.check()?;
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n]).await?;
        progress.add(n as u64);
        total += n as u64;
    }
    Ok(total)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent(dir: &str) -> String {
    let trimmed = dir.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => trimmed[..i].to_owned(),
    }
}

/// Last component of `path`.
pub fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// Lexically resolve `input` against the absolute directory `cwd`
/// (handles `.`, `..` and repeated slashes).
pub fn resolve(cwd: &str, input: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let start = if input.starts_with('/') { "" } else { cwd };
    for part in start.split('/').chain(input.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Remove control characters from server-provided text before printing it.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_helpers() {
        assert_eq!(join("/home/a", "b"), "/home/a/b");
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(parent("/home/a"), "/home");
        assert_eq!(parent("/home"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(parent("/home/a/"), "/home");
        assert_eq!(base_name("/a/b/"), "b");
        assert_eq!(resolve("/home/u", "docs"), "/home/u/docs");
        assert_eq!(resolve("/home/u", "../x/./y//z"), "/home/x/y/z");
        assert_eq!(resolve("/home/u", "/etc/"), "/etc");
        assert_eq!(resolve("/", ".."), "/");
        assert_eq!(resolve("/a", ""), "/a");
    }

    #[test]
    fn not_found_detection() {
        let e = anyhow::Error::new(NotFound("/x".into())).context("download");
        assert!(is_not_found(&e));
        let e = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(is_not_found(&e));
        assert!(!is_not_found(&anyhow::anyhow!("permission denied")));
    }

    #[tokio::test]
    async fn copy_counts_and_cancels() {
        let progress = Progress::default();
        let data = vec![7u8; 600_000];
        let mut out = Vec::new();
        let n = copy(&mut &data[..], &mut out, &progress).await.unwrap();
        assert_eq!(n, 600_000);
        assert_eq!(out, data);
        assert_eq!(progress.done.load(Ordering::Relaxed), 600_000);
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(copy(&mut &data[..], &mut Vec::new(), &progress).await.is_err());
    }
}
