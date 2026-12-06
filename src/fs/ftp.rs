//! FTP and FTPS (explicit `AUTH TLS` or implicit TLS) through suppaftp.
//!
//! An FTP control connection runs one command or transfer at a time, so the
//! filesystem keeps a small pool of logged-in connections: browsing stays
//! responsive while files are transferred.

use anyhow::{anyhow, bail};
use parking_lot::Mutex;
use rustls::ClientConfig;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Mode, Status};
use tokio::net::TcpStream;

use super::listing;
use super::{Caps, DynRead, DynWrite, Entry, NotFound, Progress, RemoteFs};
use crate::session::FtpSecurity;

pub type FtpStream = AsyncRustlsFtpStream;

/// Most connections opened to one server.
const MAX_CONNECTIONS: usize = 3;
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

/// Count one more connection if fewer than `max` are open.
fn reserve_slot(live: &AtomicUsize, max: usize) -> bool {
    let mut n = live.load(Ordering::SeqCst);
    while n < max {
        match live.compare_exchange_weak(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => n = now,
        }
    }
    false
}

struct Pool {
    idle: Mutex<Vec<(FtpStream, Instant)>>,
    live: AtomicUsize,
    max: AtomicUsize,
    returned: tokio::sync::Notify,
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
        if let Some(ftp) = self.ftp.take() {
            if self.broken {
                self.pool.live.fetch_sub(1, Ordering::SeqCst);
            } else {
                self.pool.idle.lock().push((ftp, Instant::now()));
            }
            self.pool.returned.notify_one();
        }
    }
}

impl FtpFs {
    /// Wrap an already logged-in connection (see [`open`] and [`setup`]).
    pub fn new(cfg: FtpConfig, first: FtpStream, mlsd: bool) -> Self {
        FtpFs {
            cfg,
            mlsd,
            pool: Pool {
                idle: Mutex::new(vec![(first, Instant::now())]),
                live: AtomicUsize::new(1),
                max: AtomicUsize::new(MAX_CONNECTIONS),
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
        loop {
            let idle = self.pool.idle.lock().pop();
            if let Some((mut ftp, at)) = idle {
                if at.elapsed() > IDLE_CHECK && ftp.noop().await.is_err() {
                    // Timed out by the server: drop it and try again.
                    self.pool.live.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                return Ok(Lease {
                    pool: &self.pool,
                    ftp: Some(ftp),
                    broken: false,
                });
            }
            let max = self.pool.max.load(Ordering::SeqCst);
            let reserved = reserve_slot(&self.pool.live, max);
            if reserved {
                match self.connect_more().await {
                    Ok(ftp) => {
                        return Ok(Lease {
                            pool: &self.pool,
                            ftp: Some(ftp),
                            broken: false,
                        });
                    }
                    Err(e) => {
                        let live = self.pool.live.fetch_sub(1, Ordering::SeqCst) - 1;
                        if live == 0 {
                            return Err(e);
                        }
                        // Probably a per-user connection limit: share the open ones.
                        self.pool.max.store(live, Ordering::SeqCst);
                        continue;
                    }
                }
            }
            self.pool.returned.notified().await;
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
        let mut c = self.lease().await?;
        let r = c.ftp().retr_as_stream(path).await;
        let mut stream = match r {
            Ok(s) => s,
            Err(e) if is_reply(&e, Status::FileUnavailable) => {
                return Err(anyhow::Error::new(NotFound(path.to_owned())).context(ftp_err(e).to_string()));
            }
            Err(e) => return Err(c.check::<()>(Err(e)).unwrap_err()),
        };
        match super::copy(&mut stream, dst, progress).await {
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
