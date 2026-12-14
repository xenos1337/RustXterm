//! FTP and FTPS (explicit `AUTH TLS` or implicit TLS) through suppaftp.
//!
//! An FTP control connection runs one command or transfer at a time, so the
//! filesystem keeps a small pool of logged-in connections: browsing stays
//! responsive while files are transferred.

use anyhow::{anyhow, bail};
use parking_lot::Mutex;
use rustls::ClientConfig;
use std::sync::Arc;
use std::time::{Duration, Instant};
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Mode, Status};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::listing;
use super::{Caps, DynRead, DynWrite, Entry, NotFound, Progress, RemoteFs};
use crate::session::FtpSecurity;

pub type FtpStream = AsyncRustlsFtpStream;

/// Limit per filesystem. Grow on demand and honor a smaller server limit.
const MAX_CONNECTIONS: usize = 16;
/// Keep at most the original two additional logins in flight.
const MAX_OPENING: usize = 2;
/// Keep the original three logins between transfers. Consecutive batches
/// can immediately reuse recently returned connections.
const MAX_IDLE: usize = 3;
const IDLE_GRACE: Duration = Duration::from_secs(3);
/// Idle connections older than this are checked with NOOP before reuse.
const IDLE_CHECK: Duration = Duration::from_secs(15);
/// Most symlinks probed per listing to find out whether they point to folders.
const MAX_LINK_PROBES: usize = 64;

#[derive(Clone)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub security: FtpSecurity,
    pub passive: bool,
    pub connect_timeout: Duration,
    pub tls: Option<Arc<ClientConfig>>,
}

/// User name sent for anonymous logins.
pub const ANONYMOUS: &str = "anonymous";

pub fn ftp_err(e: FtpError) -> anyhow::Error {
    match e {
        FtpError::UnexpectedResponse(r) => {
            let text = String::from_utf8_lossy(&r.body);
            let text = super::sanitize(text.trim());
            if text.is_empty() { anyhow!("server replied {}", r.status.code()) } else { anyhow!(text) }
        }
        e => anyhow!(e),
    }
}

/// A reply error leaves the control connection usable; anything else breaks it.
fn breaks_connection(e: &FtpError) -> bool {
    !matches!(e, FtpError::UnexpectedResponse(_))
}

fn is_reply(e: &FtpError, status: Status) -> bool {
    matches!(e, FtpError::UnexpectedResponse(r) if r.status == status)
}

/// Is the login error a rejected user/password (as opposed to a network problem)?
pub fn is_login_rejected(e: &FtpError) -> bool {
    matches!(e, FtpError::UnexpectedResponse(r) if r.status == Status::NotLoggedIn || r.status.code() / 100 == 5)
}

/// Open the control connection (and TLS) and read the welcome message.
pub async fn open(cfg: &FtpConfig) -> anyhow::Result<FtpStream> {
    let tcp = tokio::time::timeout(cfg.connect_timeout, TcpStream::connect((cfg.host.as_str(), cfg.port)))
        .await
        .map_err(|_| anyhow!("Network error: connection to {}:{} timed out", cfg.host, cfg.port))?
        .map_err(|e| anyhow!("Network error: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let connector = || -> anyhow::Result<AsyncRustlsConnector> {
        let tls = cfg.tls.clone().ok_or_else(|| anyhow!("TLS is not configured"))?;
        Ok(AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(tls)))
    };
    let domain = cfg.host.trim_matches(['[', ']']);
    let greeting = Duration::from_secs(30);
    let mut ftp = match cfg.security {
        FtpSecurity::Implicit => tokio::time::timeout(
            greeting,
            FtpStream::connect_secure_implicit_with_stream(tcp, connector()?, domain),
        )
        .await
        .map_err(|_| anyhow!("timed out waiting for the server greeting"))?
        .map_err(ftp_err)?,
        FtpSecurity::None | FtpSecurity::Explicit => {
            let ftp = tokio::time::timeout(greeting, FtpStream::connect_with_stream(tcp))
                .await
                .map_err(|_| anyhow!("timed out waiting for the server greeting"))?
                .map_err(ftp_err)?;
            if cfg.security == FtpSecurity::Explicit {
                ftp.into_secure(connector()?, domain).await.map_err(ftp_err)?
            } else {
                ftp
            }
        }
    };
    if cfg.passive {
        ftp.set_mode(Mode::Passive);
        // Servers behind NAT often announce their private address.
        ftp.set_passive_nat_workaround(true);
    } else {
        ftp = ftp.active_mode(Duration::from_secs(30));
    }
    Ok(ftp)
}

/// Binary transfers and UTF-8 names; returns whether `MLSD`/`MLST` are supported.
pub async fn setup(ftp: &mut FtpStream) -> bool {
    let features = ftp.feat().await.unwrap_or_default();
    let has = |name: &str| features.keys().any(|k| k.eq_ignore_ascii_case(name));
    if has("UTF8") {
        let _ = ftp.opts("UTF8", Some("ON")).await;
    }
    let _ = ftp.transfer_type(FileType::Binary).await;
    has("MLST")
}

struct Pool {
    state: Arc<Mutex<PoolState>>,
    returned: tokio::sync::Notify,
}

struct PoolState {
    idle: Vec<(FtpStream, Instant)>,
    live: usize,
    opening: usize,
    max: usize,
    timer: Option<tokio::task::JoinHandle<()>>,
}

impl PoolState {
    fn has_idle_surplus(&self) -> bool {
        self.live > MAX_IDLE && !self.idle.is_empty()
    }
}

impl Drop for PoolState {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

impl Pool {
    // One timer per pool. A long transfer on one socket must not keep
    // other logins alive. The timer never holds the pool across a wait.
    fn trim_when_idle(&self, state: &mut PoolState) {
        if !state.has_idle_surplus() || state.timer.is_some() {
            return;
        }
        let weak = Arc::downgrade(&self.state);
        let mut deadline = state.idle[0].1 + IDLE_GRACE;
        state.timer = Some(crate::util::runtime().spawn(async move {
            loop {
                tokio::time::sleep_until(deadline.into()).await;
                let Some(pool) = weak.upgrade() else { return };
                let mut state = pool.lock();
                while state.has_idle_surplus() {
                    // Returns append to the end and checkouts pop from it.
                    deadline = state.idle[0].1 + IDLE_GRACE;
                    if Instant::now() < deadline {
                        break;
                    }
                    state.idle.remove(0);
                    state.live -= 1;
                }
                if !state.has_idle_surplus() {
                    state.timer = None;
                    return;
                }
            }
        }));
    }

    /// An empty lease owns one opening slot until login succeeds or the
    /// caller drops the future. No lock is held during network operations.
    async fn reserve(&self) -> Lease<'_> {
        loop {
            let returned = self.returned.notified();
            tokio::pin!(returned);
            // Register before checking availability so simultaneous returns
            // can wake distinct waiters even before they reach the await.
            returned.as_mut().enable();
            {
                let mut state = self.state.lock();
                if let Some((ftp, at)) = state.idle.pop() {
                    return Lease { pool: self, ftp: Some(ftp), broken: at.elapsed() > IDLE_CHECK };
                }
                if state.opening < MAX_OPENING && state.live + state.opening < state.max {
                    state.opening += 1;
                    return Lease { pool: self, ftp: None, broken: false };
                }
            }
            returned.await;
        }
    }
}

pub struct FtpFs {
    cfg: FtpConfig,
    mlsd: bool,
    pool: Pool,
}

/// A connection borrowed from the pool; returned on drop unless marked broken.
struct Lease<'a> {
    pool: &'a Pool,
    ftp: Option<FtpStream>,
    broken: bool,
}

impl Lease<'_> {
    fn ftp(&mut self) -> &mut FtpStream {
        self.ftp.as_mut().expect("leased connection")
    }

    /// Publish an authenticated connection before freeing its opening slot.
    fn connected(&mut self, ftp: FtpStream) {
        let mut state = self.pool.state.lock();
        self.ftp = Some(ftp);
        state.opening -= 1;
        state.live += 1;
        // Another login may have succeeded alongside a refusal.
        state.max = state.max.max(state.live);
        // Earlier leases may all have returned while this login was pending.
        self.pool.trim_when_idle(&mut state);
        drop(state);
        self.pool.returned.notify_one();
    }

    /// Record the outcome of a command and convert its error.
    fn check<T>(&mut self, r: Result<T, FtpError>) -> anyhow::Result<T> {
        r.map_err(|e| {
            if breaks_connection(&e) {
                self.broken = true;
            }
            ftp_err(e)
        })
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.state.lock();
        match self.ftp.take() {
            None => state.opening -= 1,
            Some(_) if self.broken => state.live -= 1,
            Some(ftp) => state.idle.push((ftp, Instant::now())),
        }
        self.pool.trim_when_idle(&mut state);
        drop(state);
        self.pool.returned.notify_one();
    }
}

impl FtpFs {
    /// Wrap an already logged-in connection (see [`open`] and [`setup`]).
    pub fn new(cfg: FtpConfig, first: FtpStream, mlsd: bool) -> Self {
        FtpFs {
            cfg,
            mlsd,
            pool: Pool {
                state: Arc::new(Mutex::new(PoolState {
                    idle: vec![(first, Instant::now())],
                    live: 1,
                    opening: 0,
                    max: MAX_CONNECTIONS,
                    timer: None,
                })),
                returned: tokio::sync::Notify::new(),
            },
        }
    }

    async fn connect_more(&self) -> anyhow::Result<FtpStream> {
        let mut ftp = open(&self.cfg).await?;
        ftp.login(self.cfg.user.as_str(), self.cfg.password.as_str())
            .await
            .map_err(ftp_err)?;
        setup(&mut ftp).await;
        Ok(ftp)
    }

    async fn lease(&self) -> anyhow::Result<Lease<'_>> {
        let mut refusal = None;
        loop {
            let mut lease = self.pool.reserve().await;
            if lease.ftp.is_none() {
                // A fresh opening slot means the other replacement also
                // failed or was cancelled. Never start a retry loop here.
                if let Some(e) = refusal {
                    return Err(e);
                }
                match self.connect_more().await {
                    Ok(ftp) => lease.connected(ftp),
                    Err(e) => {
                        let mut state = self.pool.state.lock();
                        if state.live == 0 {
                            if state.opening == 1 {
                                return Err(e);
                            }
                            // The last old session expired, but another login
                            // is still in flight. Wait for it to be returned.
                            refusal = Some(e);
                        }
                        // Probably a per-user limit. Share the working sessions.
                        state.max = state.live.max(1);
                        continue;
                    }
                }
            } else if lease.broken {
                // A stale connection stays marked broken until NOOP succeeds,
                // including when the caller cancels during the check.
                if lease.ftp().noop().await.is_err() {
                    continue;
                }
                lease.broken = false;
            }
            return Ok(lease);
        }
    }

    async fn lines(&self, c: &mut Lease<'_>, dir: &str) -> anyhow::Result<Vec<listing::Parsed>> {
        if self.mlsd {
            let r = c.ftp().mlsd(Some(dir)).await;
            let lines = c.check(r).map_err(|e| not_found_if_550(dir, e))?;
            return Ok(lines.iter().filter_map(|l| listing::parse_mlsd(l)).collect());
        }
        let r = c.ftp().cwd(dir).await;
        c.check(r).map_err(|e| not_found_if_550(dir, e))?;
        // `-a` shows dot files on most Unix servers; others reject it as a path.
        let lines = match c.ftp().list(Some("-a")).await {
            Ok(lines) if !lines.is_empty() => lines,
            Ok(_) => {
                let r = c.ftp().list(None).await;
                c.check(r)?
            }
            Err(e) if !breaks_connection(&e) => {
                let r = c.ftp().list(None).await;
                c.check(r)?
            }
            Err(e) => return Err(c.check::<()>(Err(e)).unwrap_err()),
        };
        Ok(lines.iter().filter_map(|l| listing::parse_list_line(l)).collect())
    }
}

fn not_found_if_550(path: &str, e: anyhow::Error) -> anyhow::Error {
    if e.to_string().starts_with("550") {
        anyhow::Error::new(NotFound(path.to_owned())).context(e.to_string())
    } else {
        e
    }
}

const DOWNLOAD_BLOCK: usize = 256 * 1024;

// Short TCP reads and individual TLS records would each schedule a blocking
// file write. Fill one block directly, writing sooner on slow connections
// so the progress display keeps moving.
async fn download(src: &mut (impl AsyncRead + Unpin), dst: DynWrite<'_>, progress: &Progress) -> anyhow::Result<()> {
    let mut buf = Vec::with_capacity(DOWNLOAD_BLOCK);
    let mut last_write = Instant::now();
    loop {
        progress.check()?;
        let n = src.read_buf(&mut buf).await?;
        if n == 0 || buf.len() >= DOWNLOAD_BLOCK || last_write.elapsed() >= Duration::from_millis(100) {
            progress.check()?;
            dst.write_all(&buf).await?;
            progress.add(buf.len() as u64);
            if n == 0 {
                return Ok(());
            }
            buf.clear();
            last_write = Instant::now();
        }
    }
}

#[async_trait::async_trait]
impl RemoteFs for FtpFs {
    fn protocol(&self) -> &'static str {
        if self.cfg.security == FtpSecurity::None { "FTP" } else { "FTPS" }
    }

    fn caps(&self) -> Caps {
        Caps {
            rename_files: true,
            rename_dirs: true,
            ownership: true,
        }
    }

    async fn canonicalize(&self, path: &str) -> anyhow::Result<String> {
        let mut c = self.lease().await?;
        let r = c.ftp().cwd(path).await;
        c.check(r).map_err(|e| not_found_if_550(path, e))?;
        let r = c.ftp().pwd().await;
        match c.check(r) {
            Ok(p) if p.starts_with('/') => Ok(p),
            // Non-Unix servers may report other path styles: keep ours.
            _ => Ok(path.to_owned()),
        }
    }

    async fn list(&self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        let mut c = self.lease().await?;
        let parsed = self.lines(&mut c, dir).await?;
        let mut entries = Vec::with_capacity(parsed.len());
        let mut probes = 0;
        for p in parsed {
            let mut e = p.entry;
            if e.is_link && !e.is_dir && probes < MAX_LINK_PROBES {
                probes += 1;
                let r = c.ftp().cwd(super::join(dir, &e.name)).await;
                e.is_dir = c.check(r).is_ok();
                if e.is_dir {
                    e.size = 0;
                }
            }
            entries.push(e);
        }
        Ok(entries)
    }

    async fn exists(&self, path: &str) -> anyhow::Result<bool> {
        let mut c = self.lease().await?;
        if self.mlsd {
            let r = c.ftp().mlst(Some(path)).await;
            return match r {
                Ok(_) => Ok(true),
                Err(e) if !breaks_connection(&e) => Ok(false),
                Err(e) => Err(c.check::<()>(Err(e)).unwrap_err()),
            };
        }
        let r = c.ftp().size(path).await;
        match r {
            Ok(_) => return Ok(true),
            Err(e) if breaks_connection(&e) => return Err(c.check::<()>(Err(e)).unwrap_err()),
            Err(_) => {}
        }
        let r = c.ftp().cwd(path).await;
        match r {
            Ok(()) => Ok(true),
            Err(e) if !breaks_connection(&e) => Ok(false),
            Err(e) => Err(c.check::<()>(Err(e)).unwrap_err()),
        }
    }

    async fn read(&self, path: &str, dst: DynWrite<'_>, progress: &Progress) -> anyhow::Result<()> {
        progress.check()?;
        let mut c = self.lease().await?;
        progress.check()?;
        let r = c.ftp().retr_as_stream(path).await;
        let mut stream = match r {
            Ok(s) => s,
            Err(e) if is_reply(&e, Status::FileUnavailable) => {
                return Err(anyhow::Error::new(NotFound(path.to_owned())).context(ftp_err(e).to_string()));
            }
            Err(e) => return Err(c.check::<()>(Err(e)).unwrap_err()),
        };
        match download(&mut stream, dst, progress).await {
            Ok(()) => {
                let r = stream.finish().await;
                c.check(r)
            }
            Err(e) => {
                drop(stream);
                c.broken = true;
                Err(e)
            }
        }
    }

    async fn write(&self, path: &str, src: DynRead<'_>, _size: u64, progress: &Progress) -> anyhow::Result<()> {
        let existed = self.exists(path).await.unwrap_or(true);
        let result = async {
            let mut c = self.lease().await?;
            let r = c.ftp().put_with_stream(path).await;
            let mut stream = c.check(r)?;
            match super::copy(src, &mut stream, progress).await {
                Ok(_) => {
                    let r = stream.finish().await;
                    c.check(r)
                }
                Err(e) => {
                    drop(stream);
                    c.broken = true;
                    Err(e)
                }
            }
        }
        .await;
        if result.is_err() && !existed && let Ok(mut c) = self.lease().await {
            let r = c.ftp().rm(path).await;
            let _ = c.check(r);
        }
        result
    }

    async fn mkdir(&self, path: &str) -> anyhow::Result<()> {
        let mut c = self.lease().await?;
        let r = c.ftp().mkdir(path).await;
        c.check(r)
    }

    async fn remove_file(&self, path: &str) -> anyhow::Result<()> {
        let mut c = self.lease().await?;
        let r = c.ftp().rm(path).await;
        c.check(r)
    }

    async fn remove_dir(&self, path: &str) -> anyhow::Result<()> {
        if path.trim_matches('/').is_empty() {
            bail!("Refusing to delete the root folder");
        }
        let mut c = self.lease().await?;
        let r = c.ftp().rmdir(path).await;
        c.check(r)
    }

    async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        let mut c = self.lease().await?;
        let r = c.ftp().rename(from, to).await;
        c.check(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn download_batches_short_reads_and_writes_the_tail() {
        let progress = Progress::default();
        let mut out = Vec::new();
        let (mut tx, mut rx) = tokio::io::duplex(DOWNLOAD_BLOCK);
        let mut transfer = Box::pin(download(&mut rx, &mut out, &progress));
        tx.write_all(&vec![1; DOWNLOAD_BLOCK - 1]).await.unwrap();
        assert!(futures_util::poll!(&mut transfer).is_pending());
        assert_eq!(progress.done.load(Ordering::Relaxed), 0);

        tx.write_all(&[2, 3]).await.unwrap();
        assert!(futures_util::poll!(&mut transfer).is_pending());
        assert_eq!(progress.done.load(Ordering::Relaxed), DOWNLOAD_BLOCK as u64);

        drop(tx);
        transfer.await.unwrap();
        assert_eq!(progress.done.load(Ordering::Relaxed), DOWNLOAD_BLOCK as u64 + 1);
        assert_eq!(&out[DOWNLOAD_BLOCK - 1..], &[2, 3]);
    }

    #[tokio::test]
    async fn cancelled_download_discards_pending_bytes() {
        let progress = Progress::default();
        let mut out = Vec::new();
        let (mut tx, mut rx) = tokio::io::duplex(16);
        let mut transfer = Box::pin(download(&mut rx, &mut out, &progress));
        tx.write_all(b"partial").await.unwrap();
        assert!(futures_util::poll!(&mut transfer).is_pending());
        progress.cancel.store(true, Ordering::Relaxed);
        drop(tx);
        assert!(transfer.await.is_err());
        assert!(out.is_empty());
        assert_eq!(progress.done.load(Ordering::Relaxed), 0);
    }
}
