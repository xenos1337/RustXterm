//! FTP / FTPS file-browser sessions: connect, log in (password typed in the log
//! terminal or saved), then publish the filesystem to the browser.

use anyhow::{anyhow, bail};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use super::browse::{maybe_save_secret, spawn_session, LinePrompter};
use super::{set_connected, SharedStatus};
use crate::config::{PasswordPolicy, Settings};
use crate::fs::ftp::{self as ftpfs, FtpConfig, FtpFs, FtpStream, ANONYMOUS};
use crate::fs::{sanitize, tls, RemoteFs};
use crate::secrets;
use crate::session::{FtpParams, FtpSecurity};
use crate::terminal::{BackendCmd, Feeder};

#[derive(Clone, Debug)]
pub struct FtpOptions {
    pub params: FtpParams,
    pub password_policy: PasswordPolicy,
    pub require_hybrid_tls: bool,
    pub connect_timeout_secs: u64,
}

impl FtpOptions {
    pub fn new(params: &FtpParams, settings: &Settings) -> Self {
        FtpOptions {
            params: params.clone(),
            password_policy: settings.password_policy,
            require_hybrid_tls: settings.require_hybrid_tls,
            connect_timeout_secs: settings.ssh_connect_timeout_secs,
        }
    }
}

pub fn spawn(opts: FtpOptions, feeder: Feeder, status: SharedStatus) -> UnboundedSender<BackendCmd> {
    let st = status.clone();
    spawn_session(feeder, status, move |p| run(opts, p, st))
}

/// Connect, asking about untrusted certificates.
async fn connect(cfg: &FtpConfig, verifier: Option<&tls::Verifier>, p: &mut LinePrompter) -> anyhow::Result<FtpStream> {
    loop {
        match ftpfs::open(cfg).await {
            Ok(ftp) => return Ok(ftp),
            Err(e) => {
                if let Some(v) = verifier && p.confirm_certificate(v, &cfg.host, cfg.port).await? {
                    continue;
                }
                return Err(e);
            }
        }
    }
}

async fn run(opts: FtpOptions, mut p: LinePrompter, status: SharedStatus) -> anyhow::Result<String> {
    let params = &opts.params;
    let host = params.host.trim().to_owned();
    let port = params.port;
    let anonymous = params.username.trim().is_empty();
    let user = if anonymous { ANONYMOUS.to_owned() } else { params.username.trim().to_owned() };
    let scheme = if params.security == FtpSecurity::None { "ftp" } else { "ftps" };
    p.print(&format!("\x1b[2mConnecting to {scheme}://{host}:{port} ...\x1b[0m\r\n"));

    let (tls_config, verifier) = match params.security {
        FtpSecurity::None if opts.require_hybrid_tls => bail!("This policy requires hybrid TLS. Select FTPS for this session."),
        FtpSecurity::None => (None, None),
        _ => {
            let (c, v) = tls::client_config(&host, port, opts.require_hybrid_tls)?;
            (Some(c), Some(v))
        }
    };
    let mut cfg = FtpConfig {
        host: host.clone(),
        port,
        user: user.clone(),
        password: String::new(),
        security: params.security,
        passive: params.passive,
        connect_timeout: Duration::from_secs(opts.connect_timeout_secs.max(1)),
        tls: tls_config,
    };
    let mut ftp = connect(&cfg, verifier.as_deref(), &mut p).await?;
    if let Some(welcome) = ftp.get_welcome_msg() {
        let welcome = sanitize(welcome);
        if !welcome.trim().is_empty() {
            p.print(&format!("{}\r\n", welcome.trim_end().replace('\n', "\r\n").replace("\r\r", "\r")));
        }
    }

    let cred_key = secrets::credential_key("ftp", &user, &host, port);
    let mut saved = if anonymous { None } else { secrets::get_password(&cred_key) };
    let mut failures = 0;
    loop {
        let (password, from_saved) = if anonymous {
            ("anonymous@".to_owned(), false)
        } else if let Some(pw) = saved.take() {
            (pw, true)
        } else {
            p.print(&format!("{user}@{host}'s password: "));
            let pw = p.read_line(false).await.ok_or_else(|| anyhow!("Authentication cancelled"))?;
            (pw, false)
        };
        match ftp.login(user.as_str(), password.as_str()).await {
            Ok(()) => {
                if !anonymous && !from_saved {
                    let target = format!("{user}@{host}");
                    maybe_save_secret(opts.password_policy, &cred_key, &target, &password, "password", &mut p).await;
                }
                cfg.password = password;
                break;
            }
            Err(e) if ftpfs::is_login_rejected(&e) => {
                p.print(&format!("\x1b[31m{}\x1b[0m\r\n", ftpfs::ftp_err(e)));
                if from_saved {
                    p.print("\x1b[33mThe saved password was rejected and has been forgotten.\x1b[0m\r\n");
                    secrets::delete_password(&cred_key);
                }
                if anonymous {
                    bail!("Anonymous login refused: enter a user name in the session settings");
                }
                failures += 1;
                if failures >= 3 {
                    bail!("Authentication failed");
                }
                // Many servers drop the connection after a failed login: start over.
                ftp = connect(&cfg, verifier.as_deref(), &mut p).await?;
            }
            Err(e) => return Err(ftpfs::ftp_err(e).context("login failed")),
        }
    }

    let mlsd = ftpfs::setup(&mut ftp).await;
    let mut home = ftp.pwd().await.ok().filter(|h| h.starts_with('/')).unwrap_or_else(|| "/".to_owned());
    let start = params.start_dir.trim();
    if !start.is_empty() {
        let target = crate::fs::resolve(&home, start);
        match ftp.cwd(&target).await {
            Ok(()) => home = ftp.pwd().await.ok().filter(|h| h.starts_with('/')).unwrap_or(target),
            Err(e) => p.print(&format!(
                "\x1b[33mCannot open the start folder {target}: {}\x1b[0m\r\n",
                ftpfs::ftp_err(e)
            )),
        }
    }

    set_connected(&status);
    let fs: Arc<dyn RemoteFs> = Arc::new(FtpFs::new(cfg, ftp, mlsd));
    let security = match params.security {
        FtpSecurity::None => "plain FTP",
        FtpSecurity::Explicit => "explicit TLS",
        FtpSecurity::Implicit => "implicit TLS",
    };
    p.print(&format!(
        "\x1b[1;32mFTP session to {user}@{host} established ({security}).\x1b[0m\r\n"
    ));
    if params.security == FtpSecurity::None && !anonymous {
        p.print("\x1b[33mNote: plain FTP sends the password and files unencrypted.\x1b[0m\r\n");
    }
    status.lock().publish_fs(fs, home);
    p.wait_close().await;
    Ok(String::new())
}
