//! S3-compatible storage sessions (Amazon S3, Backblaze B2, Cloudflare R2, ...):
//! the secret key is typed in the log terminal (or saved), then the bucket
//! browser is published.

use anyhow::{anyhow, bail};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

use super::browse::{maybe_save_secret, spawn_session, LinePrompter};
use super::{set_connected, SharedStatus};
use crate::config::{PasswordPolicy, Settings};
use crate::fs::s3::{S3Config, S3Fs};
use crate::fs::RemoteFs;
use crate::secrets;
use crate::session::{S3Params, S3Provider};
use crate::terminal::{BackendCmd, Feeder};

#[derive(Clone, Debug)]
pub struct S3Options {
    pub params: S3Params,
    pub password_policy: PasswordPolicy,
    pub require_hybrid_tls: bool,
}

impl S3Options {
    pub fn new(params: &S3Params, settings: &Settings) -> Self {
        S3Options {
            params: params.clone(),
            password_policy: settings.password_policy,
            require_hybrid_tls: settings.require_hybrid_tls,
        }
    }
}

pub fn spawn(opts: S3Options, feeder: Feeder, status: SharedStatus) -> UnboundedSender<BackendCmd> {
    let st = status.clone();
    spawn_session(feeder, status, move |p| run(opts, p, st))
}

fn is_http(endpoint: &str) -> bool {
    endpoint.split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("http"))
}

/// Host and port of an endpoint URL, for the credential key.
fn host_port(endpoint: &str) -> (String, u16) {
    let rest = endpoint.split("://").nth(1).unwrap_or(endpoint);
    let authority = rest.split('/').next().unwrap_or(rest);
    let default = if is_http(endpoint) { 80 } else { 443 };
    match authority.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            (h.to_owned(), p.parse().unwrap_or(default))
        }
        _ => (authority.to_owned(), default),
    }
}

fn is_credential_error(e: &anyhow::Error) -> bool {
    let msg = format!("{e:#}");
    ["SignatureDoesNotMatch", "InvalidAccessKeyId", "InvalidSecretAccessKey", "InvalidToken"]
        .iter()
        .any(|code| msg.contains(code))
}

async fn run(opts: S3Options, mut p: LinePrompter, status: SharedStatus) -> anyhow::Result<String> {
    let params = &opts.params;
    let endpoint = params.effective_endpoint();
    if endpoint.is_empty() {
        bail!("No endpoint URL configured");
    }
    if opts.require_hybrid_tls && is_http(&endpoint) {
        bail!("This policy requires hybrid TLS. Select an HTTPS endpoint for S3.");
    }
    let region = params.effective_region();
    let access_key = params.access_key_id.trim().to_owned();
    p.print(&format!(
        "\x1b[2mConnecting to {} ({endpoint}, region {region}) ...\x1b[0m\r\n",
        params.provider.label()
    ));
    let (host, port) = host_port(&endpoint);
    let cred_key = secrets::credential_key("s3", &access_key, &host, port);
    let mut saved = secrets::get_password(&cred_key);
    let mut failures = 0;
    let (fs, home) = loop {
        let (secret, from_saved) = match saved.take() {
            Some(s) => (s, true),
            None => {
                p.print(&format!("Secret access key for {access_key}: "));
                let s = p.read_line(false).await.ok_or_else(|| anyhow!("Authentication cancelled"))?;
                (s.trim().to_owned(), false)
            }
        };
        let fs = S3Fs::new(S3Config {
            endpoint: endpoint.clone(),
            require_hybrid_tls: opts.require_hybrid_tls,
            region: region.clone(),
            access_key: access_key.clone(),
            secret_key: secret.clone(),
            bucket: params.bucket.trim().to_owned(),
            path_style: params.path_style,
            aws: params.provider == S3Provider::Aws && params.endpoint.trim().is_empty(),
        })?;
        let home = fs.home();
        // Check the credentials with a first listing.
        let mut result = fs.list(&home).await;
        while result.is_err() && p.confirm_certificate(fs.verifier(), &host, port).await? {
            result = fs.list(&home).await;
        }
        match result {
            Ok(entries) => {
                if !from_saved {
                    let target = format!("{access_key} on {host}");
                    maybe_save_secret(opts.password_policy, &cred_key, &target, &secret, "secret key", &mut p).await;
                }
                let what = if home == "/" { "bucket(s)" } else { "item(s)" };
                p.print(&format!("{} {what} found.\r\n", entries.len()));
                break (fs, home);
            }
            Err(e) if is_credential_error(&e) => {
                p.print(&format!("\x1b[31mAccess denied: {e:#}\x1b[0m\r\n"));
                if from_saved {
                    p.print("\x1b[33mThe saved secret key was rejected and has been forgotten.\x1b[0m\r\n");
                    secrets::delete_password(&cred_key);
                }
                failures += 1;
                if failures >= 3 {
                    bail!("Authentication failed");
                }
            }
            Err(e) => return Err(e),
        }
    };

    set_connected(&status);
    p.print(&format!(
        "\x1b[1;32m{} session for {access_key} established.\x1b[0m\r\n",
        params.provider.label()
    ));
    let fs: Arc<dyn RemoteFs> = Arc::new(fs);
    status.lock().publish_fs(fs, home);
    p.wait_close().await;
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_host_and_port() {
        assert_eq!(host_port("https://s3.eu-west-1.amazonaws.com"), ("s3.eu-west-1.amazonaws.com".into(), 443));
        assert_eq!(host_port("http://127.0.0.1:9000"), ("127.0.0.1".into(), 9000));
        assert_eq!(host_port("http://minio.local"), ("minio.local".into(), 80));
        assert!(is_credential_error(&anyhow!("SignatureDoesNotMatch: bad (403 Forbidden)")));
        assert!(!is_credential_error(&anyhow!("AccessDenied: no (403 Forbidden)")));
    }
}
