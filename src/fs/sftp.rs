//! SFTP through an SSH connection (russh-sftp).

use anyhow::anyhow;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{OpenFlags, StatusCode};
use tokio::io::AsyncWriteExt;

use super::listing;
use super::{Caps, DynRead, DynWrite, Entry, NotFound, Progress, RemoteFs};

pub struct SftpFs {
    sftp: SftpSession,
    /// Optional second channel used for listings: unlike `SftpSession::read_dir`
    /// it keeps the `ls -l` style long names, which carry owner and group names.
    raw: Option<RawSftpSession>,
}

fn map_err(path: &str, e: SftpError) -> anyhow::Error {
    match e {
        SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile => anyhow::Error::new(NotFound(path.to_owned())),
        e => anyhow!(e),
    }
}

impl SftpFs {
    pub fn new(sftp: SftpSession, raw: Option<RawSftpSession>) -> Self {
        SftpFs { sftp, raw }
    }

    /// Start SFTP on `stream`, plus the optional listing channel `raw_stream`.
    pub async fn connect<S, R>(stream: S, raw_stream: Option<R>) -> anyhow::Result<(Self, String)>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
        R: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        // Bound each file's pipeline to 6 MiB in either direction at the
        // default packet sizes. Keep 32 KiB writes for older servers.
        let config = russh_sftp::client::Config {
            max_concurrent_reads: 24,
            max_concurrent_writes: 192,
            ..Default::default()
        };
        let sftp = SftpSession::new_with_config(stream, config).await.map_err(|e| anyhow!("SFTP: {e}"))?;
        let home = sftp.canonicalize(".").await.unwrap_or_else(|_| "/".to_owned());
        let raw = match raw_stream {
            Some(s) => {
                let raw = RawSftpSession::new(s);
                raw.init().await.ok().map(|_| raw)
            }
            None => None,
        };
        Ok((SftpFs::new(sftp, raw), home))
    }

    /// Owner and group names by entry name, from the long names of the raw channel.
    async fn long_names(&self, path: &str) -> Option<std::collections::HashMap<String, (String, String)>> {
        let raw = self.raw.as_ref()?;
        let handle = raw.opendir(path).await.ok()?.handle;
        let mut map = std::collections::HashMap::new();
        let now = chrono::Utc::now().naive_utc();
        loop {
            match raw.readdir(handle.clone()).await {
                Ok(name) => {
                    for f in name.files {
                        if let Some(p) = listing::parse_unix_with_now(&f.longname, now) {
                            map.insert(f.filename, (p.entry.owner, p.entry.group));
                        }
                    }
                }
                Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => break,
                Err(_) => {
                    let _ = raw.close(handle).await;
                    return None;
                }
            }
        }
        let _ = raw.close(handle).await;
        Some(map)
    }
}

#[async_trait::async_trait]
impl RemoteFs for SftpFs {
    fn protocol(&self) -> &'static str {
        "SFTP"
    }

    fn caps(&self) -> Caps {
        Caps {
            rename_files: true,
            rename_dirs: true,
            ownership: true,
        }
    }

    async fn canonicalize(&self, path: &str) -> anyhow::Result<String> {
        Ok(self.sftp.canonicalize(path).await.unwrap_or_else(|_| path.to_owned()))
    }

    async fn list(&self, path: &str) -> anyhow::Result<Vec<Entry>> {
        let (dir, names) = tokio::join!(self.sftp.read_dir(path), self.long_names(path));
        let dir = dir.map_err(|e| map_err(path, e))?;
        let names = names.unwrap_or_default();
        let mut entries = Vec::new();
        for entry in dir {
            let name = entry.file_name();
            let meta = entry.metadata();
            let ft = entry.file_type();
            let is_link = ft.is_symlink();
            let mut is_dir = ft.is_dir();
            let mut size = meta.len();
            if is_link && let Ok(target) = self.sftp.metadata(super::join(path, &name)).await {
                is_dir = target.is_dir();
                size = target.len();
            }
            let (owner, group) = names.get(&name).cloned().unwrap_or_else(|| {
                (
                    meta.user.clone().or(meta.uid.map(|u| u.to_string())).unwrap_or_default(),
                    meta.group.clone().or(meta.gid.map(|g| g.to_string())).unwrap_or_default(),
                )
            });
            entries.push(Entry {
                name,
                is_dir,
                is_link,
                size: if is_dir { 0 } else { size },
                mtime: meta.mtime.map(i64::from),
                perms: meta.permissions().to_string(),
                owner,
                group,
                hidden: false,
            });
        }
        Ok(entries)
    }

    async fn exists(&self, path: &str) -> anyhow::Result<bool> {
        self.sftp.try_exists(path).await.map_err(|e| map_err(path, e))
    }

    async fn read(&self, path: &str, dst: DynWrite<'_>, progress: &Progress) -> anyhow::Result<()> {
        let mut src = self.sftp.open(path).await.map_err(|e| map_err(path, e))?;
        let result = super::copy(&mut src, dst, progress).await;
        let _ = src.shutdown().await;
        result.map(|_| ())
    }

    async fn write(&self, path: &str, src: DynRead<'_>, _size: u64, progress: &Progress) -> anyhow::Result<()> {
        let new_file = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
        let (mut dst, created) = match self.sftp.open_with_flags(path, new_file).await {
            Ok(f) => (f, true),
            // Most likely the file already exists: overwrite it.
            Err(SftpError::Status(_)) => (self.sftp.create(path).await.map_err(|e| map_err(path, e))?, false),
            Err(e) => return Err(e.into()),
        };
        let result: anyhow::Result<()> = async {
            super::copy(src, &mut dst, progress).await?;
            // Waits for every pending write to be acknowledged and closes the handle.
            dst.shutdown().await?;
            Ok(())
        }
        .await;
        if result.is_err() && created {
            let _ = self.sftp.remove_file(path).await;
        }
        result
    }

    async fn mkdir(&self, path: &str) -> anyhow::Result<()> {
        self.sftp.create_dir(path).await.map_err(|e| map_err(path, e))
    }

    async fn remove_file(&self, path: &str) -> anyhow::Result<()> {
        self.sftp.remove_file(path).await.map_err(|e| map_err(path, e))
    }

    async fn remove_dir(&self, path: &str) -> anyhow::Result<()> {
        self.sftp.remove_dir(path).await.map_err(|e| map_err(path, e))
    }

    async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        self.sftp.rename(from, to).await.map_err(|e| map_err(from, e))
    }
}
