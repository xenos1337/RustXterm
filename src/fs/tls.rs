//! TLS for FTPS, S3 and updates: rustls with the ring provider, certificates checked by
//! the platform verifier. Certificates the system does not trust can
//! be accepted by the user; accepted SHA-256 fingerprints are remembered per host.

mod hybrid;

use parking_lot::Mutex;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::path::PathBuf;
use std::sync::Arc;

use crate::util::{data_dir, write_atomic};

/// Why the last handshake's certificate was rejected.
#[derive(Clone, Debug)]
pub struct Rejection {
    pub error: String,
    pub fingerprint: String,
}

/// Delegates to the system verifier, but also accepts certificates whose
/// fingerprint the user approved for this host.
#[derive(Debug)]
pub struct Verifier {
    inner: Arc<dyn ServerCertVerifier>,
    accepted: Mutex<Vec<String>>,
    pub last_rejection: Mutex<Option<Rejection>>,
}

pub fn fingerprint(der: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, der);
    digest
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

impl Verifier {
    pub fn accept(&self, fingerprint: &str) {
        self.accepted.lock().push(fingerprint.to_owned());
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
            Ok(v) => Ok(v),
            Err(e) => {
                let fp = fingerprint(end_entity.as_ref());
                if self.accepted.lock().contains(&fp) {
                    return Ok(ServerCertVerified::assertion());
                }
                *self.last_rejection.lock() = Some(Rejection {
                    error: e.to_string(),
                    fingerprint: fp,
                });
                Err(e)
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

pub fn provider(required: bool) -> Arc<CryptoProvider> {
    // rustls deprecates ring's defaults because they lack hybrid exchange.
    #[allow(deprecated)]
    let mut provider = rustls::crypto::ring::default_provider();
    if required {
        use rustls::crypto::ring::cipher_suite::{TLS13_AES_256_GCM_SHA384, TLS13_CHACHA20_POLY1305_SHA256};
        provider.kx_groups.clear();
        provider.cipher_suites = vec![TLS13_AES_256_GCM_SHA384, TLS13_CHACHA20_POLY1305_SHA256];
    }
    provider.kx_groups.insert(0, &hybrid::Hybrid);
    Arc::new(provider)
}

/// A client configuration for `host:port` and its verifier (to inspect rejections
/// and accept certificates). Fingerprints saved for this host are trusted.
pub fn client_config(host: &str, port: u16, required: bool) -> anyhow::Result<(Arc<ClientConfig>, Arc<Verifier>)> {
    let provider = provider(required);
    let inner = rustls_platform_verifier::Verifier::new(provider.clone())?;
    let verifier = Arc::new(Verifier {
        inner: Arc::new(inner),
        accepted: Mutex::new(saved_fingerprints(host, port)),
        last_rejection: Mutex::new(None),
    });
    let versions = if required { &[&rustls::version::TLS13][..] } else { rustls::DEFAULT_VERSIONS };
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    Ok((Arc::new(config), verifier))
}

fn store_path() -> PathBuf {
    data_dir().join("trusted_certificates")
}

fn label(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_ascii_lowercase())
}

/// Lines: `host:port SHA256-FINGERPRINT`.
fn saved_fingerprints(host: &str, port: u16) -> Vec<String> {
    let label = label(host, port);
    std::fs::read_to_string(store_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(h, _)| *h == label)
        .map(|(_, fp)| fp.trim().to_owned())
        .collect()
}

pub fn remember(host: &str, port: u16, fingerprint: &str) -> std::io::Result<()> {
    let mut text = std::fs::read_to_string(store_path()).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("{} {fingerprint}\n", label(host, port)));
    write_atomic(&store_path(), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_format() {
        let fp = fingerprint(b"abc");
        assert!(fp.starts_with("BA:78:16:BF:8F:01:CF:EA"), "{fp}");
        assert_eq!(fp.len(), 32 * 3 - 1);
    }

    #[test]
    fn builds_config() {
        let (config, verifier) = client_config("example.com", 443, false).unwrap();
        assert!(!config.crypto_provider().cipher_suites.is_empty());
        assert!(verifier.last_rejection.lock().is_none());
    }
}
