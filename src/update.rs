//! Update check: asks GitHub which release is the latest and tells the UI when it
//! is newer than this build. Nothing is downloaded or installed; the user gets a
//! link to the release page.
//!
//! `<repository>/releases/latest` redirects to `<repository>/releases/tag/vX.Y.Z`,
//! so the newest version is read from the redirect target (no API, no JSON).

use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

/// The repository from Cargo.toml (`https://github.com/<owner>/<name>`).
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Result of one check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The latest release, as `X.Y.Z` (without the `v`).
    Latest(String),
    Failed(String),
}

/// Filled in by a background check; the UI takes it when it is ready.
pub type Pending = Arc<Mutex<Option<Outcome>>>;

/// The page of release `version`.
pub fn release_url(version: &str) -> String {
    format!("{REPOSITORY}/releases/tag/v{version}")
}

/// `X.Y.Z` (an optional leading `v`) as numbers; `None` for anything else,
/// including pre-releases such as `1.0.0-beta`, which are never offered.
fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Whether `latest` is a newer release than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse(latest), parse(current)), (Some(l), Some(c)) if l > c)
}

/// The version in a `.../releases/tag/vX.Y.Z` URL.
fn version_from_url(url: &str) -> Option<String> {
    let tag = url.trim_end_matches('/').rsplit_once("/releases/tag/")?.1;
    let version = tag.trim_start_matches('v');
    parse(version).map(|_| version.to_owned())
}

async fn latest() -> anyhow::Result<String> {
    let (tls, _) = crate::fs::tls::client_config("github.com", 443)?;
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("RustXterm/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let response = client.get(format!("{REPOSITORY}/releases/latest")).send().await?;
    let url = response.url().to_string();
    version_from_url(&url).ok_or_else(|| anyhow::anyhow!("no release found ({})", response.status()))
}

/// Start a check in the background; `ctx` is repainted when the result is in.
pub fn spawn(ctx: egui::Context) -> Pending {
    let pending: Pending = Arc::new(Mutex::new(None));
    let slot = pending.clone();
    crate::util::runtime().spawn(async move {
        let outcome = match latest().await {
            Ok(version) => Outcome::Latest(version),
            Err(e) => Outcome::Failed(format!("{e:#}")),
        };
        *slot.lock() = Some(outcome);
        ctx.request_repaint();
    });
    pending
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_compares_numerically_and_ignores_pre_releases() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("1.0.0-beta", "0.1.0"));
        assert!(!is_newer("0.2", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn version_comes_from_the_release_redirect() {
        let url = "https://github.com/owner/repo/releases/tag/v0.2.0";
        assert_eq!(version_from_url(url).as_deref(), Some("0.2.0"));
        // No release yet: GitHub stays on the releases page.
        assert_eq!(version_from_url("https://github.com/owner/repo/releases"), None);
        assert_eq!(version_from_url("https://github.com/owner/repo/releases/tag/nightly"), None);
        assert!(release_url("1.2.3").ends_with("/releases/tag/v1.2.3"));
        assert!(REPOSITORY.starts_with("https://github.com/"));
    }

    /// Asks GitHub for real: `cargo test update_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn update_live_check_finds_the_latest_release() {
        let version = crate::util::runtime().block_on(latest()).unwrap();
        println!("latest release: {version}");
        assert!(parse(&version).is_some());
    }
}
