//! Local folders. On Windows paths are mapped as `/C:/Users/...`, and `/` lists
//! the drives ("This PC").

use anyhow::{bail, Context as _};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

use super::{Caps, DynRead, DynWrite, Entry, Progress, RemoteFs};

#[derive(Default)]
pub struct LocalFs;

#[cfg(windows)]
const ROOT_LABEL: &str = "This PC";

fn is_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Internal path -> native path. `None` for the virtual root.
#[cfg(windows)]
pub fn to_native(path: &str) -> anyhow::Result<Option<PathBuf>> {
    let p = path.trim_matches('/');
    if p.is_empty() {
        return Ok(None);
    }
    let (drive, rest) = p.split_once('/').unwrap_or((p, ""));
    if !is_drive(drive) {
        bail!("not a local path: {path}");
    }
    let mut out = PathBuf::from(format!("{}\\", drive.to_ascii_uppercase()));
    for part in rest.split('/').filter(|s| !s.is_empty()) {
        if part == "." || part == ".." || part.contains(['\\', ':']) {
            bail!("invalid path: {path}");
        }
        out.push(part);
    }
    Ok(Some(out))
}

#[cfg(not(windows))]
pub fn to_native(path: &str) -> anyhow::Result<Option<PathBuf>> {
    Ok(Some(PathBuf::from(if path.is_empty() { "/" } else { path })))
}

/// Native path -> internal path.
#[cfg(windows)]
pub fn from_native(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if s.len() < 2 || !is_drive(&s[..2]) {
        return None;
    }
    let rest: Vec<&str> = s[2..].split(['\\', '/']).filter(|c| !c.is_empty()).collect();
    let mut out = format!("/{}", s[..2].to_ascii_uppercase());
    for c in rest {
        out.push('/');
        out.push_str(c);
    }
    Some(out)
}

#[cfg(not(windows))]
pub fn from_native(p: &Path) -> Option<String> {
    Some(super::resolve("/", &p.to_string_lossy()))
}

fn native(path: &str) -> anyhow::Result<PathBuf> {
    to_native(path)?.ok_or_else(|| anyhow::anyhow!("\"This PC\" is not a folder"))
}

pub fn home_dir() -> String {
    dirs::home_dir()
        .and_then(|h| from_native(&h))
        .unwrap_or_else(|| "/".to_owned())
}

fn mtime(m: &std::fs::Metadata) -> Option<i64> {
    let t = m.modified().ok()?;
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => Some(d.as_secs() as i64),
        Err(e) => Some(-(e.duration().as_secs() as i64)),
    }
}

#[cfg(windows)]
fn hidden(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn hidden(_m: &std::fs::Metadata) -> bool {
    false
}

#[cfg(windows)]
fn perms(m: &std::fs::Metadata) -> String {
    if m.permissions().readonly() { "r--".into() } else { "rw-".into() }
}

/// `rwxr-xr-x` from the mode bits.
#[cfg(unix)]
fn perms(m: &std::fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mode = m.permissions().mode();
    (0..9).rev().map(|bit| if (mode >> bit) & 1 == 1 { b"xwr"[bit % 3] as char } else { '-' }).collect()
}

fn list_native(dir: &Path) -> anyhow::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(lmeta) = e.metadata().or_else(|_| std::fs::symlink_metadata(e.path())) else {
            continue;
        };
        let is_link = lmeta.file_type().is_symlink();
        // Follow links for type and size; a dangling link stays a link.
        let meta = if is_link { std::fs::metadata(e.path()).unwrap_or(lmeta.clone()) } else { lmeta.clone() };
        entries.push(Entry {
            name,
            is_dir: meta.is_dir(),
            is_link,
            size: if meta.is_dir() { 0 } else { meta.len() },
            mtime: mtime(&meta),
            perms: perms(&meta),
            hidden: hidden(&lmeta),
            ..Default::default()
        });
    }
    Ok(entries)
}

#[cfg(windows)]
fn list_drives() -> Vec<Entry> {
    // A: and B: are skipped: probing empty floppy drives can be slow.
    (b'C'..=b'Z')
        .map(|c| format!("{}:", c as char))
        .filter(|d| std::fs::metadata(format!("{d}\\")).is_ok())
        .map(|name| Entry {
            name,
            is_dir: true,
            ..Default::default()
        })
        .collect()
}

#[async_trait::async_trait]
impl RemoteFs for LocalFs {
    fn protocol(&self) -> &'static str {
        "Local"
    }

    fn caps(&self) -> Caps {
        Caps {
            rename_files: true,
            rename_dirs: true,
            ownership: false,
        }
    }

    #[cfg(windows)]
    fn display_path(&self, path: &str) -> String {
        match to_native(path) {
            Ok(Some(p)) => p.to_string_lossy().into_owned(),
            _ => ROOT_LABEL.to_owned(),
        }
    }

    #[cfg(windows)]
    fn parse_path(&self, input: &str, cwd: &str) -> String {
        let input = input.trim().trim_matches('"');
        if input.is_empty() {
            return cwd.to_owned();
        }
        if input.eq_ignore_ascii_case(ROOT_LABEL) {
            return "/".to_owned();
        }
        let slashed = input.replace('\\', "/");
        if slashed.len() >= 2 && is_drive(&slashed[..2]) {
            return super::resolve("/", &format!("/{}/{}", slashed[..2].to_ascii_uppercase(), &slashed[2..]));
        }
        if input.starts_with('\\') {
            // `\dir` is relative to the current drive.
            let drive = cwd.trim_start_matches('/').split('/').next().unwrap_or("");
            if is_drive(drive) {
                return super::resolve("/", &format!("/{drive}{slashed}"));
            }
        }
        super::resolve(cwd, &slashed)
    }

    fn check_remove(&self, path: &str) -> anyhow::Result<()> {
        let p = path.trim_matches('/');
        if p.is_empty() || (cfg!(windows) && is_drive(p)) {
            bail!("Refusing to delete a whole drive");
        }
        Ok(())
    }

    async fn canonicalize(&self, path: &str) -> anyhow::Result<String> {
        let path = super::resolve("/", path);
        let Some(p) = to_native(&path)? else {
            return Ok("/".to_owned());
        };
        let meta = tokio::fs::metadata(&p).await.with_context(|| p.display().to_string())?;
        if !meta.is_dir() {
            bail!("{}: not a folder", p.display());
        }
        Ok(from_native(&p).unwrap_or(path))
    }

    async fn list(&self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        match to_native(dir)? {
            None => {
                #[cfg(windows)]
                return Ok(tokio::task::spawn_blocking(list_drives).await?);
                #[cfg(not(windows))]
                unreachable!()
            }
            Some(p) => Ok(tokio::task::spawn_blocking(move || list_native(&p)).await??),
        }
    }

    async fn exists(&self, path: &str) -> anyhow::Result<bool> {
        match to_native(path)? {
            None => Ok(true),
            Some(p) => Ok(tokio::fs::symlink_metadata(p).await.is_ok()),
        }
    }

    async fn read(&self, path: &str, dst: DynWrite<'_>, progress: &Progress) -> anyhow::Result<()> {
        let mut src = tokio::fs::File::open(native(path)?).await?;
        super::copy(&mut src, dst, progress).await?;
        Ok(())
    }

    async fn write(&self, path: &str, src: DynRead<'_>, _size: u64, progress: &Progress) -> anyhow::Result<()> {
        let p = native(path)?;
        let (mut dst, created) = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&p).await {
            Ok(f) => (f, true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (tokio::fs::File::create(&p).await?, false),
            Err(e) => return Err(e.into()),
        };
        let result: anyhow::Result<()> = async {
            super::copy(src, &mut dst, progress).await?;
            dst.shutdown().await?;
            Ok(())
        }
        .await;
        drop(dst);
        if result.is_err() && created {
            let _ = tokio::fs::remove_file(&p).await;
        }
        result
    }

    async fn mkdir(&self, path: &str) -> anyhow::Result<()> {
        Ok(tokio::fs::create_dir(native(path)?).await?)
    }

    async fn remove_file(&self, path: &str) -> anyhow::Result<()> {
        self.check_remove(path)?;
        let p = native(path)?;
        match tokio::fs::remove_file(&p).await {
            Ok(()) => Ok(()),
            Err(e) => {
                // Directory symlinks and junctions are removed like directories (the
                // link itself, never the target's contents).
                let is_link = tokio::fs::symlink_metadata(&p).await.is_ok_and(|m| m.file_type().is_symlink());
                if is_link && tokio::fs::remove_dir(&p).await.is_ok() {
                    return Ok(());
                }
                Err(e.into())
            }
        }
    }

    async fn remove_dir(&self, path: &str) -> anyhow::Result<()> {
        self.check_remove(path)?;
        Ok(tokio::fs::remove_dir(native(path)?).await?)
    }

    async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        Ok(tokio::fs::rename(native(from)?, native(to)?).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[cfg(unix)]
    #[test]
    fn unix_paths_and_permissions() {
        assert_eq!(to_native("/etc/hosts").unwrap(), Some(PathBuf::from("/etc/hosts")));
        assert_eq!(from_native(Path::new("/home/me/")).as_deref(), Some("/home/me"));
        assert!(LocalFs.check_remove("/").is_err());
        assert!(LocalFs.check_remove("/tmp/x").is_ok());
        use std::os::unix::fs::PermissionsExt;
        let file = std::env::temp_dir().join(format!("rustxterm-perms-{}", uuid::Uuid::new_v4().simple()));
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o751)).unwrap();
        assert_eq!(perms(&std::fs::metadata(&file).unwrap()), "rwxr-x--x");
        std::fs::remove_file(&file).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn path_mapping() {
        assert_eq!(to_native("/").unwrap(), None);
        assert_eq!(to_native("/c:").unwrap(), Some(PathBuf::from(r"C:\")));
        assert_eq!(to_native("/C:/Users/x y").unwrap(), Some(PathBuf::from(r"C:\Users\x y")));
        assert!(to_native("/etc/passwd").is_err());
        assert!(to_native("/C:/a/../b").is_err());
        assert_eq!(from_native(Path::new(r"C:\Users\me")).as_deref(), Some("/C:/Users/me"));
        assert_eq!(from_native(Path::new(r"\\?\d:\x\")).as_deref(), Some("/D:/x"));
        assert_eq!(from_native(Path::new(r"C:\")).as_deref(), Some("/C:"));
        assert_eq!(from_native(Path::new(r"\\server\share")), None);

        let fs = LocalFs;
        assert_eq!(fs.display_path("/"), "This PC");
        assert_eq!(fs.display_path("/C:"), r"C:\");
        assert_eq!(fs.display_path("/C:/Windows/System32"), r"C:\Windows\System32");
        assert_eq!(fs.parse_path(r"d:\data\..\x", "/C:/a"), "/D:/x");
        assert_eq!(fs.parse_path(r"\Temp", "/C:/a/b"), "/C:/Temp");
        assert_eq!(fs.parse_path(r"sub\dir", "/C:/a"), "/C:/a/sub/dir");
        assert_eq!(fs.parse_path("..", "/C:"), "/");
        assert_eq!(fs.parse_path("This PC", "/C:/a"), "/");
        assert_eq!(fs.parse_path("\"C:\\Program Files\"", "/"), "/C:/Program Files");
        assert!(fs.check_remove("/C:").is_err());
        assert!(fs.check_remove("/").is_err());
        assert!(fs.check_remove("/C:/x").is_ok());
    }

    #[tokio::test]
    async fn operations_in_temp_dir() {
        let root = std::env::temp_dir().join(format!("rustxterm-localfs-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let base = from_native(&root).unwrap();
        let fs = LocalFs;
        let progress = Progress::default();

        assert_eq!(fs.canonicalize(&base).await.unwrap(), base);
        let dir = super::super::join(&base, "sub dir");
        fs.mkdir(&dir).await.unwrap();
        assert!(fs.exists(&dir).await.unwrap());
        assert!(fs.mkdir(&dir).await.is_err());

        let file = super::super::join(&dir, "a.txt");
        fs.write(&file, &mut &b"hello world"[..], 11, &progress).await.unwrap();
        assert_eq!(progress.done.load(Ordering::Relaxed), 11);
        let mut out = Vec::new();
        fs.read(&file, &mut out, &Progress::default()).await.unwrap();
        assert_eq!(out, b"hello world");
        // Overwrite.
        fs.write(&file, &mut &b"bye"[..], 3, &Progress::default()).await.unwrap();
        assert_eq!(std::fs::read(root.join("sub dir").join("a.txt")).unwrap(), b"bye");

        let listing = fs.list(&dir).await.unwrap();
        assert_eq!(listing.len(), 1);
        assert_eq!((listing[0].name.as_str(), listing[0].size, listing[0].is_dir), ("a.txt", 3, false));
        assert!(listing[0].mtime.is_some());
        let top = fs.list(&base).await.unwrap();
        assert!(top.iter().any(|e| e.name == "sub dir" && e.is_dir));

        let renamed = super::super::join(&dir, "b.txt");
        fs.rename(&file, &renamed).await.unwrap();
        assert!(!fs.exists(&file).await.unwrap());
        assert!(fs.canonicalize(&renamed).await.is_err(), "a file is not a folder");

        // A cancelled upload of a new file leaves nothing behind.
        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let partial = super::super::join(&dir, "partial.bin");
        assert!(fs.write(&partial, &mut &[1u8; 10][..], 10, &cancelled).await.is_err());
        assert!(!fs.exists(&partial).await.unwrap());

        assert!(fs.remove_dir(&dir).await.is_err(), "not empty");
        fs.remove_file(&renamed).await.unwrap();
        fs.remove_dir(&dir).await.unwrap();
        assert!(fs.list(&base).await.unwrap().is_empty());
        assert!(super::super::is_not_found(&fs.read(&renamed, &mut Vec::new(), &progress).await.unwrap_err()));

        if cfg!(windows) {
            let drives = fs.list("/").await.unwrap();
            assert!(drives.iter().all(|d| d.is_dir && d.name.ends_with(':')));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
