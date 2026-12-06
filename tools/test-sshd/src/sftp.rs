//! SFTP subsystem backed by the real local filesystem below `--root`.
//! SFTP paths are virtual absolute paths ("/", "/sub/file"); ".." can never
//! climb above the root.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use russh_sftp::protocol::{
    Attrs, Data, File as SftpFile, FileAttributes, FileMode, Handle, Name, OpenFlags, SftpHandle,
    Status, StatusCode, Version,
};
use russh_sftp::server::StatusReply;

use crate::session::ChanCtx;

const READDIR_BATCH: usize = 128;
const MAX_READ: u32 = 256 * 1024;

enum OpenHandle {
    File { file: fs::File, vpath: String },
    Dir { entries: VecDeque<SftpFile> },
}

pub struct SftpFs {
    ctx: ChanCtx,
    handles: HashMap<String, OpenHandle>,
    next_handle: u64,
}

type SftpResult<T> = Result<T, StatusReply>;

fn io_err(e: std::io::Error) -> StatusReply {
    let code = match e.kind() {
        ErrorKind::NotFound => StatusCode::NoSuchFile,
        ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    };
    code.with_message(e.to_string())
}

fn ok_status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".to_string(),
        language_tag: "en-US".to_string(),
    }
}

fn flags_str(f: OpenFlags) -> String {
    let names = [
        (OpenFlags::READ, "READ"),
        (OpenFlags::WRITE, "WRITE"),
        (OpenFlags::APPEND, "APPEND"),
        (OpenFlags::CREATE, "CREATE"),
        (OpenFlags::TRUNCATE, "TRUNCATE"),
        (OpenFlags::EXCLUDE, "EXCLUDE"),
    ];
    let set: Vec<&str> = names
        .iter()
        .filter(|(flag, _)| f.contains(*flag))
        .map(|(_, name)| *name)
        .collect();
    format!("[{}]", set.join("|"))
}

fn unix_secs(t: std::io::Result<SystemTime>) -> u32 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as u32)
}

impl SftpFs {
    pub fn new(ctx: ChanCtx) -> Self {
        Self {
            ctx,
            handles: HashMap::new(),
            next_handle: 0,
        }
    }

    fn log(&self, msg: impl AsRef<str>) {
        self.ctx.log(format!("sftp: {}", msg.as_ref()));
    }

    /// Normalize an SFTP path (absolute or relative to the home "/") into
    /// root-relative components.
    fn components(path: &str) -> SftpResult<Vec<String>> {
        let mut comps: Vec<String> = Vec::new();
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    comps.pop();
                }
                p if p.contains(':') => {
                    return Err(StatusCode::PermissionDenied
                        .with_message(format!("invalid path component {p:?}")));
                }
                p => comps.push(p.to_string()),
            }
        }
        Ok(comps)
    }

    /// Returns (virtual absolute path, real path, is_root).
    fn resolve(&self, path: &str) -> SftpResult<(String, PathBuf, bool)> {
        let comps = Self::components(path)?;
        let vpath = format!("/{}", comps.join("/"));
        let mut real = self.ctx.app.root.clone();
        for c in &comps {
            real.push(c);
        }
        Ok((vpath, real, comps.is_empty()))
    }

    fn attrs(&self, meta: &fs::Metadata) -> FileAttributes {
        let (kind, perms) = if meta.is_dir() {
            (FileMode::DIR, 0o755)
        } else if meta.is_symlink() {
            (FileMode::LNK, 0o777)
        } else if meta.permissions().readonly() {
            (FileMode::REG, 0o444)
        } else {
            (FileMode::REG, 0o644)
        };
        FileAttributes {
            size: Some(if meta.is_dir() { 0 } else { meta.len() }),
            uid: Some(1000),
            user: Some(self.ctx.user.clone()),
            gid: Some(1000),
            group: Some(self.ctx.user.clone()),
            permissions: Some(perms | kind.bits()),
            atime: Some(unix_secs(meta.accessed())),
            mtime: Some(unix_secs(meta.modified())),
        }
    }

    fn new_handle(&mut self, h: OpenHandle) -> String {
        self.next_handle += 1;
        let key = format!("h{}", self.next_handle);
        self.handles.insert(key.clone(), h);
        key
    }

    fn handle_key(handle: &SftpHandle) -> String {
        String::from_utf8_lossy(handle.as_bytes()).into_owned()
    }

    fn file_mut(&mut self, handle: &SftpHandle) -> SftpResult<&mut fs::File> {
        match self.handles.get_mut(&Self::handle_key(handle)) {
            Some(OpenHandle::File { file, .. }) => Ok(file),
            _ => Err(StatusCode::Failure.with_message("invalid file handle")),
        }
    }
}

impl russh_sftp::server::Handler for SftpFs {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        StatusReply::new(StatusCode::OpUnsupported)
    }

    async fn init(
        &mut self,
        version: u32,
        extensions: HashMap<String, String>,
    ) -> SftpResult<Version> {
        self.log(format!(
            "init: client protocol version {version}, extensions {:?}",
            extensions.keys().collect::<Vec<_>>()
        ));
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, path: String) -> SftpResult<Name> {
        let (vpath, _, _) = self.resolve(&path)?;
        Ok(Name {
            id,
            files: vec![SftpFile::dummy(vpath)],
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> SftpResult<Attrs> {
        let (_, real, _) = self.resolve(&path)?;
        let meta = fs::metadata(&real).map_err(io_err)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&meta),
        })
    }

    async fn lstat(&mut self, id: u32, path: String) -> SftpResult<Attrs> {
        let (_, real, _) = self.resolve(&path)?;
        let meta = fs::symlink_metadata(&real).map_err(io_err)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&meta),
        })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> SftpResult<Attrs> {
        let meta = self.file_mut(&handle)?.metadata().map_err(io_err)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&meta),
        })
    }

    async fn opendir(&mut self, id: u32, path: String) -> SftpResult<Handle> {
        let (vpath, real, is_root) = self.resolve(&path)?;
        let read = fs::read_dir(&real).map_err(io_err)?;
        let mut entries: Vec<SftpFile> = Vec::new();
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            entries.push(SftpFile::new(name, self.attrs(&meta)));
        }
        entries.sort_by(|a, b| a.filename.cmp(&b.filename));
        // Like OpenSSH's sftp-server, list "." and ".." too (clients should hide them).
        if let Ok(meta) = fs::metadata(&real) {
            let parent_meta = if is_root {
                Ok(meta.clone())
            } else {
                real.parent().map_or(Ok(meta.clone()), fs::metadata)
            };
            let mut dots = vec![SftpFile::new(".", self.attrs(&meta))];
            if let Ok(pm) = parent_meta {
                dots.push(SftpFile::new("..", self.attrs(&pm)));
            }
            entries.splice(0..0, dots);
        }
        self.log(format!("opendir {vpath} ({} entries)", entries.len()));
        let key = self.new_handle(OpenHandle::Dir {
            entries: entries.into(),
        });
        Ok(Handle {
            id,
            handle: key.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> SftpResult<Name> {
        match self.handles.get_mut(&Self::handle_key(&handle)) {
            Some(OpenHandle::Dir { entries }) => {
                if entries.is_empty() {
                    return Err(StatusReply::new(StatusCode::Eof));
                }
                let n = entries.len().min(READDIR_BATCH);
                Ok(Name {
                    id,
                    files: entries.drain(..n).collect(),
                })
            }
            _ => Err(StatusCode::Failure.with_message("invalid directory handle")),
        }
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> SftpResult<Handle> {
        let (vpath, real, is_root) = self.resolve(&filename)?;
        if is_root {
            return Err(StatusCode::Failure.with_message("cannot open the root directory as a file"));
        }
        let flags = flags_str(pflags);
        let file = fs::OpenOptions::from(pflags).open(&real).map_err(|e| {
            self.log(format!("open {vpath} {flags} failed: {e}"));
            io_err(e)
        })?;
        self.log(format!("open {vpath} {flags}"));
        let key = self.new_handle(OpenHandle::File { file, vpath });
        Ok(Handle {
            id,
            handle: key.into(),
        })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> SftpResult<Data> {
        let file = self.file_mut(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(io_err)?;
        let mut buf = vec![0u8; len.min(MAX_READ) as usize];
        let mut filled = 0;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(io_err(e)),
            }
        }
        if filled == 0 {
            return Err(StatusReply::new(StatusCode::Eof));
        }
        buf.truncate(filled);
        Ok(Data { id, data: buf })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> SftpResult<Status> {
        let file = self.file_mut(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(io_err)?;
        file.write_all(&data).map_err(io_err)?;
        Ok(ok_status(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> SftpResult<Status> {
        match self.handles.remove(&Self::handle_key(&handle)) {
            Some(OpenHandle::File { file, vpath }) => {
                let size = file.metadata().map(|m| m.len()).unwrap_or(0);
                self.log(format!("close {vpath} (size now {size} bytes)"));
                Ok(ok_status(id))
            }
            Some(OpenHandle::Dir { .. }) => Ok(ok_status(id)),
            None => Err(StatusCode::Failure.with_message("invalid handle")),
        }
    }

    async fn mkdir(&mut self, id: u32, path: String, _attrs: FileAttributes) -> SftpResult<Status> {
        let (vpath, real, _) = self.resolve(&path)?;
        let r = fs::create_dir(&real);
        self.log(format!("mkdir {vpath} -> {r:?}"));
        r.map_err(io_err)?;
        Ok(ok_status(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> SftpResult<Status> {
        let (vpath, real, is_root) = self.resolve(&path)?;
        if is_root {
            return Err(StatusCode::PermissionDenied.with_message("cannot remove the root"));
        }
        let r = fs::remove_dir(&real);
        self.log(format!("rmdir {vpath} -> {r:?}"));
        r.map_err(io_err)?;
        Ok(ok_status(id))
    }

    async fn remove(&mut self, id: u32, filename: String) -> SftpResult<Status> {
        let (vpath, real, is_root) = self.resolve(&filename)?;
        if is_root {
            return Err(StatusCode::PermissionDenied.with_message("cannot remove the root"));
        }
        let r = fs::remove_file(&real);
        self.log(format!("remove {vpath} -> {r:?}"));
        r.map_err(io_err)?;
        Ok(ok_status(id))
    }

    async fn rename(&mut self, id: u32, oldpath: String, newpath: String) -> SftpResult<Status> {
        let (old_v, old_real, old_root) = self.resolve(&oldpath)?;
        let (new_v, new_real, new_root) = self.resolve(&newpath)?;
        if old_root || new_root {
            return Err(StatusCode::PermissionDenied.with_message("cannot rename the root"));
        }
        if fs::symlink_metadata(&new_real).is_ok() {
            self.log(format!("rename {old_v} -> {new_v} refused: target exists"));
            return Err(StatusCode::Failure.with_message("target already exists"));
        }
        let r = fs::rename(&old_real, &new_real);
        self.log(format!("rename {old_v} -> {new_v} -> {r:?}"));
        r.map_err(io_err)?;
        Ok(ok_status(id))
    }

    async fn setstat(&mut self, id: u32, path: String, attrs: FileAttributes) -> SftpResult<Status> {
        let (vpath, real, _) = self.resolve(&path)?;
        fs::symlink_metadata(&real).map_err(io_err)?;
        self.log(format!("setstat {vpath} {attrs:?} (ignored)"));
        Ok(ok_status(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: SftpHandle,
        _attrs: FileAttributes,
    ) -> SftpResult<Status> {
        self.file_mut(&handle)?;
        Ok(ok_status(id))
    }
}
