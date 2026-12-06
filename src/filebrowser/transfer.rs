//! Transfers between the local disk and a [`RemoteFs`]: safe local names,
//! junction-safe local walks and partial-file handling.

use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

use crate::fs::{self, Progress, RemoteFs};

/// Windows device names (`CON`, `COM1`, …) that open a device instead of a file,
/// whatever extension follows them.
fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        s if s.starts_with("COM") || s.starts_with("LPT") => {
            let mut rest = s[3..].chars();
            matches!((rest.next(), rest.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
        }
        _ => false,
    }
}

/// Turn a name coming from the server into a single, safe local path component:
/// no separators or traversal; on Windows also no drive letters, alternate data
/// streams or device names; on macOS no `:` (Finder shows it as `/`).
pub fn local_component(name: &str) -> anyhow::Result<String> {
    let windows = cfg!(windows);
    let mac = cfg!(target_os = "macos");
    let mut s: String = name
        .chars()
        .map(|c| match c {
            '/' => '_',
            '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' if windows => '_',
            ':' if mac => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if windows {
        // Windows silently drops trailing dots and spaces.
        let len = s.trim_end_matches([' ', '.']).len();
        s.truncate(len);
    }
    if s.is_empty() || s == "." || s == ".." {
        anyhow::bail!("unsupported file name \"{name}\"");
    }
    if windows && is_reserved_device_name(&s) {
        s.insert(0, '_');
    }
    Ok(s)
}

/// Map `remote` (a path below the remote directory `base`) to a local path below `dest`.
pub fn local_path_for(dest: &Path, base: &str, remote: &str) -> anyhow::Result<PathBuf> {
    let rel = remote.strip_prefix(base).unwrap_or(remote);
    let mut out = dest.to_path_buf();
    let mut depth = 0;
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        out.push(local_component(part)?);
        depth += 1;
    }
    anyhow::ensure!(depth > 0, "unsupported remote path \"{remote}\"");
    Ok(out)
}

/// A non-directory entry found by [`walk_remote`].
pub struct WalkedFile {
    pub path: String,
    pub size: u64,
    pub is_link: bool,
    /// Symlink to a directory: not followed (it may loop) and cannot be opened as a file.
    pub dir_link: bool,
}

/// Collect every file below `root` (directories, parents first, are returned separately).
pub async fn walk_remote(fs: &dyn RemoteFs, root: &str) -> anyhow::Result<(Vec<WalkedFile>, Vec<String>)> {
    let mut files = Vec::new();
    let mut dirs = vec![root.to_owned()];
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for e in fs.list(&dir).await? {
            let path = fs::join(&dir, &e.name);
            if e.is_dir && !e.is_link {
                dirs.push(path.clone());
                stack.push(path);
            } else {
                files.push(WalkedFile {
                    path,
                    size: e.size,
                    is_link: e.is_link,
                    dir_link: e.is_dir && e.is_link,
                });
            }
        }
    }
    Ok((files, dirs))
}

/// Files with their sizes, directories (parents first) and the number of skipped entries.
pub type LocalWalk = (Vec<(PathBuf, u64)>, Vec<PathBuf>, usize);

/// Collect every file and directory below the local directory `root`. Skipped entries:
/// links to directories/junctions (they can loop), special files, and subdirectories
/// that cannot be read.
pub fn walk_local(root: &Path) -> std::io::Result<LocalWalk> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut skipped = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = match std::fs::read_dir(&d) {
            Ok(entries) => entries,
            Err(e) if d == root => return Err(e),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        dirs.push(d);
        for e in entries {
            let Ok(e) = e else {
                skipped += 1;
                continue;
            };
            let Ok(ft) = e.file_type() else {
                skipped += 1;
                continue;
            };
            let p = e.path();
            if ft.is_symlink() {
                // Junctions report as symlinks too; only links to plain files are followed.
                match std::fs::metadata(&p) {
                    Ok(m) if m.is_file() => files.push((p, m.len())),
                    _ => skipped += 1,
                }
            } else if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                files.push((p, e.metadata().map(|m| m.len()).unwrap_or(0)));
            } else {
                skipped += 1;
            }
        }
    }
    Ok((files, dirs, skipped))
}

/// Download `remote` to `local`. The data goes to a temporary file next to it that
/// replaces `local` only once complete, so a failed or cancelled transfer never
/// leaves a truncated file (nor destroys an existing one).
pub async fn download_to(fs: &dyn RemoteFs, remote: &str, local: &Path, progress: &Progress) -> anyhow::Result<()> {
    let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let part = local.with_file_name(format!(".{name}.{tag}.part"));
    let mut file = tokio::fs::File::create(&part).await?;
    let result: anyhow::Result<()> = async {
        fs.read(remote, &mut file, progress).await?;
        file.flush().await?;
        Ok(())
    }
    .await;
    drop(file);
    let result = match result {
        Ok(()) => tokio::fs::rename(&part, local).await.map_err(anyhow::Error::from),
        Err(e) => Err(e),
    };
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    result
}

/// Upload the local file `local` as `remote`.
pub async fn upload_from(fs: &dyn RemoteFs, local: &Path, remote: &str, progress: &Progress) -> anyhow::Result<()> {
    let mut file = tokio::fs::File::open(local).await?;
    let size = file.metadata().await?.len();
    fs.write(remote, &mut file, size, progress).await
}

pub fn skipped_note(skipped: usize) -> String {
    if skipped == 0 { String::new() } else { format!(" ({skipped} item(s) skipped)") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::local::{from_native, LocalFs};
    use std::sync::atomic::Ordering;

    #[test]
    fn local_component_rejects_traversal() {
        for bad in ["", ".", ".."] {
            assert!(local_component(bad).is_err(), "{bad:?} should be rejected");
        }
        assert_eq!(local_component("../../etc/passwd").unwrap(), ".._.._etc_passwd");
        assert_eq!(local_component("/etc/passwd").unwrap(), "_etc_passwd");
        assert_eq!(local_component("a\tb\nc\u{7f}").unwrap(), "a_b_c_");
        if cfg!(windows) {
            for bad in ["...", " ", ". .", ".. "] {
                assert!(local_component(bad).is_err(), "{bad:?} should be rejected");
            }
            assert_eq!(local_component(r"..\..\x.bat").unwrap(), ".._.._x.bat");
        } else {
            // Backslashes, dots and spaces are ordinary characters on Unix.
            for name in ["...", " ", ". .", r"..\..\x.bat", "x*?\"<>|"] {
                assert_eq!(local_component(name).unwrap(), name);
            }
            let colon = if cfg!(target_os = "macos") { "a_b" } else { "a:b" };
            assert_eq!(local_component("a:b").unwrap(), colon);
        }
    }

    #[cfg(windows)]
    #[test]
    fn local_component_neutralizes_absolute_paths_and_streams() {
        assert_eq!(local_component(r"C:\x").unwrap(), "C__x");
        assert_eq!(local_component(r"C:\Windows\evil.exe").unwrap(), "C__Windows_evil.exe");
        assert_eq!(local_component("/etc/passwd").unwrap(), "_etc_passwd");
        assert_eq!(local_component(r"\\server\share").unwrap(), "__server_share");
        assert_eq!(local_component("a:b").unwrap(), "a_b");
        assert_eq!(local_component("file.txt:Zone.Identifier").unwrap(), "file.txt_Zone.Identifier");
        assert_eq!(local_component("a::$DATA").unwrap(), "a__$DATA");
        assert_eq!(local_component("x*?\"<>|").unwrap(), "x______");
        assert_eq!(local_component("a\tb\nc\u{7f}").unwrap(), "a_b_c_");
        assert_eq!(local_component("name. . ").unwrap(), "name");
    }

    #[cfg(windows)]
    #[test]
    fn local_component_escapes_reserved_names() {
        for (name, safe) in [
            ("CON", "_CON"),
            ("con", "_con"),
            ("Con.txt", "_Con.txt"),
            ("nul.tar.gz", "_nul.tar.gz"),
            ("AUX", "_AUX"),
            ("prn.log", "_prn.log"),
            ("COM1", "_COM1"),
            ("com9.txt", "_com9.txt"),
            ("LPT1", "_LPT1"),
            ("lpt5.doc", "_lpt5.doc"),
            ("COM¹", "_COM¹"),
            ("CON ", "_CON"),
            ("CON .txt", "_CON .txt"),
            ("conout$", "_conout$"),
        ] {
            assert_eq!(local_component(name).unwrap(), safe, "{name:?}");
        }
        for name in ["CONSOLE", "COM10", "COM", "LPT", "icon", "my CON", "CON_x", ".con", "auxiliary.txt"] {
            assert_eq!(local_component(name).unwrap(), name, "{name:?}");
        }
    }

    #[test]
    fn local_component_keeps_normal_names() {
        for name in [
            "report.pdf",
            ".bashrc",
            "my file (1).tar.gz",
            "Привет мир.txt",
            "日本語ファイル.md",
            "emoji 🎉.png",
            "a&b%c!d.txt",
        ] {
            assert_eq!(local_component(name).unwrap(), name);
        }
    }

    #[test]
    fn local_paths_stay_below_destination() {
        let dest = Path::new("dl");
        assert_eq!(
            local_path_for(dest, "/home/u", "/home/u/dir/sub/f.txt").unwrap(),
            dest.join("dir").join("sub").join("f.txt")
        );
        assert_eq!(local_path_for(dest, "/", "/dir/f").unwrap(), dest.join("dir").join("f"));
        let (drive, device) = if cfg!(windows) {
            ("C_", "_CON")
        } else if cfg!(target_os = "macos") {
            ("C_", "CON")
        } else {
            ("C:", "CON")
        };
        let path = local_path_for(dest, "/home/u", "/home/u/dir/C:/CON").unwrap();
        assert_eq!(path, dest.join("dir").join(drive).join(device));
        assert!(local_path_for(dest, "/home/u", "/home/u/dir/../../x").is_err());
        assert!(local_path_for(dest, "/home/u", "/home/u/dir/./x").is_err());
        assert!(local_path_for(dest, "/home/u", "/home/u").is_err());
    }

    #[test]
    fn walk_local_skips_directory_links() {
        let root = std::env::temp_dir().join(format!("rustxterm-walk-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        std::fs::write(root.join("a").join("b").join("f.txt"), b"hello").unwrap();
        std::fs::write(root.join("top.txt"), b"x").unwrap();
        // A link back to the root would recurse forever if followed.
        let link = root.join("a").join("loop");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&root, &link).is_ok();
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&root)
            .output()
            .is_ok_and(|o| o.status.success());
        let walked = walk_local(&root);
        let _ = std::fs::remove_dir_all(&root);

        let (files, dirs, skipped) = walked.unwrap();
        let mut names: Vec<_> = files.iter().map(|(p, _)| p.file_name().unwrap().to_owned()).collect();
        names.sort();
        assert_eq!(names, ["f.txt", "top.txt"]);
        assert_eq!(files.iter().map(|f| f.1).sum::<u64>(), 6);
        assert_eq!(skipped, usize::from(linked));
        assert_eq!(dirs.len(), 3);
        assert_eq!(dirs[0], root);
        let pos = |p: &Path| dirs.iter().position(|d| d == p).unwrap();
        assert!(pos(&root.join("a")) < pos(&root.join("a").join("b")));
        assert!(walk_local(&root).is_err());
    }

    #[tokio::test]
    async fn download_replaces_only_when_complete() {
        let root = std::env::temp_dir().join(format!("rustxterm-dl-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("data.bin"), vec![5u8; 100_000]).unwrap();
        std::fs::write(root.join("existing.bin"), b"keep me").unwrap();
        let fs = LocalFs;
        let remote = from_native(&root.join("src").join("data.bin")).unwrap();

        // Cancelled: the existing local file is untouched and no partial file remains.
        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        assert!(download_to(&fs, &remote, &root.join("existing.bin"), &cancelled).await.is_err());
        assert_eq!(std::fs::read(root.join("existing.bin")).unwrap(), b"keep me");
        // Missing remote file.
        let missing = from_native(&root.join("src").join("nope")).unwrap();
        let err = download_to(&fs, &missing, &root.join("existing.bin"), &Progress::default()).await.unwrap_err();
        assert!(crate::fs::is_not_found(&err));
        assert_eq!(std::fs::read(root.join("existing.bin")).unwrap(), b"keep me");

        let progress = Progress::default();
        download_to(&fs, &remote, &root.join("existing.bin"), &progress).await.unwrap();
        assert_eq!(std::fs::read(root.join("existing.bin")).unwrap().len(), 100_000);
        assert_eq!(progress.done.load(Ordering::Relaxed), 100_000);
        let leftovers = std::fs::read_dir(&root).unwrap().filter(|e| {
            e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part")
        });
        assert_eq!(leftovers.count(), 0);

        // Remote walk over the local filesystem.
        let (files, dirs) = walk_remote(&fs, &from_native(&root).unwrap()).await.unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(dirs.len(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
