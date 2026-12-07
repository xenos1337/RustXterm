//! Updates: asks GitHub which release is the latest, and installs it from inside
//! the app.
//!
//! `<repository>/releases/latest` redirects to `<repository>/releases/tag/vX.Y.Z`,
//! so the newest version is read from the redirect target (no API, no JSON).
//!
//! Installing depends on how this copy was installed (see [`Method`]): the
//! portable Windows build and the Linux tarball swap their executable, the macOS
//! app swaps its bundle, the Windows installer build runs the new setup silently
//! and the Linux package runs `pkexec dpkg -i`. Every download is checked against
//! the release's `SHA256SUMS` before anything is replaced.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use parking_lot::Mutex;

/// The repository from Cargo.toml (`https://github.com/<owner>/<name>`).
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Command-line flag of a restart after an update: reopen the sessions that were open.
pub const RESTORE_ARG: &str = "--restore";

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

/// HTTPS client for github.com and its download hosts. No overall timeout (a
/// download can take a while), but a connection that goes quiet fails.
fn client() -> anyhow::Result<reqwest::Client> {
    let (tls, _) = crate::fs::tls::client_config("github.com", 443)?;
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("RustXterm/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

async fn latest() -> anyhow::Result<String> {
    let response = client()?.get(format!("{REPOSITORY}/releases/latest")).send().await?;
    let url = response.url().to_string();
    version_from_url(&url).ok_or_else(|| anyhow::anyhow!("no release found ({})", response.status()))
}

/// Start a check in the background; `ctx` is repainted when the result is in.
pub fn spawn(ctx: egui::Context) -> Pending {
    let pending: Pending = Arc::new(Mutex::new(None));
    let slot = pending.clone();
    crate::util::runtime().spawn(async move {
        let outcome = match tokio::time::timeout(Duration::from_secs(30), latest()).await {
            Ok(Ok(version)) => Outcome::Latest(version),
            Ok(Err(e)) => Outcome::Failed(format!("{e:#}")),
            Err(_) => Outcome::Failed("GitHub did not answer".to_owned()),
        };
        *slot.lock() = Some(outcome);
        ctx.request_repaint();
    });
    pending
}

// ------------------------------------------------------------------ installing

/// How this copy of RustXterm replaces itself with a new release.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)] // each platform detects only its own kinds
pub enum Method {
    /// Swap the executable at this path (portable Windows build, Linux tarball).
    ReplaceExe(PathBuf),
    /// Installed by the Windows setup: run the new setup silently. `all_users`
    /// installs live in Program Files, so the setup asks for elevation.
    WindowsSetup { all_users: bool },
    /// The macOS app bundle at this path: swap it for the new one.
    MacBundle(PathBuf),
    /// Installed from the .deb (the executable at this path): `pkexec dpkg -i`.
    Deb(PathBuf),
}

impl Method {
    /// The release asset this method installs from.
    fn asset(&self, version: &str) -> String {
        match self {
            Method::ReplaceExe(_) if cfg!(windows) => format!("RustXterm-{version}-windows-x64-portable.exe"),
            Method::ReplaceExe(_) => format!("RustXterm-{version}-linux-x64.tar.gz"),
            Method::WindowsSetup { .. } => format!("RustXterm-{version}-windows-x64-setup.exe"),
            Method::MacBundle(_) => format!("RustXterm-{version}-macos-universal.zip"),
            Method::Deb(_) => format!("RustXterm-{version}-linux-amd64.deb"),
        }
    }

    /// Whether the download is installed only when RustXterm restarts (the new
    /// version is not in place until then).
    pub fn installs_on_restart(&self) -> bool {
        matches!(self, Method::WindowsSetup { .. } | Method::Deb(_))
    }

    /// Whether closing RustXterm installs a downloaded update by itself (only when
    /// that needs no elevation prompt, which would come out of nowhere).
    pub fn installs_on_exit(&self) -> bool {
        matches!(self, Method::WindowsSetup { all_users: false })
    }
}

/// This executable, as it was when RustXterm started (Linux renames the path of a
/// replaced executable to "... (deleted)").
fn current_exe() -> Option<PathBuf> {
    static EXE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    EXE.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let path = exe.to_str().map_or(exe.clone(), |s| PathBuf::from(s.strip_suffix(" (deleted)").unwrap_or(s)));
        Some(path)
    })
    .clone()
}

/// How this copy can update itself; `None` when it can't (a development build,
/// a read-only location, an unknown packaging), then the user gets the release page.
pub fn method() -> Option<Method> {
    if cfg!(debug_assertions) {
        return None;
    }
    detect(&current_exe()?)
}

#[cfg(windows)]
fn detect(exe: &Path) -> Option<Method> {
    let dir = exe.parent()?;
    let writable = writable(dir);
    // The Inno Setup uninstaller sits next to an installed copy.
    if dir.join("unins000.exe").is_file() {
        return Some(Method::WindowsSetup { all_users: !writable });
    }
    writable.then(|| Method::ReplaceExe(exe.to_owned()))
}

#[cfg(target_os = "macos")]
fn detect(exe: &Path) -> Option<Method> {
    // RustXterm.app/Contents/MacOS/rustxterm
    let macos = exe.parent()?;
    let app = macos.parent()?.parent()?;
    let bundled = macos.ends_with("Contents/MacOS") && app.extension().is_some_and(|e| e == "app");
    // A translocated app (started from a quarantined download) is on a read-only mount.
    (bundled && writable(app.parent()?)).then(|| Method::MacBundle(app.to_owned()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect(exe: &Path) -> Option<Method> {
    // Releases are built for x86-64 only.
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    if exe.starts_with("/usr") {
        let packaged = ["/var/lib/dpkg/info/rustxterm.list", "/usr/bin/dpkg", "/usr/bin/pkexec"]
            .iter()
            .all(|p| Path::new(p).is_file());
        return packaged.then(|| Method::Deb(exe.to_owned()));
    }
    writable(exe.parent()?).then(|| Method::ReplaceExe(exe.to_owned()))
}

/// Whether files can be created in `dir`.
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".rustxterm-write-test-{}", std::process::id()));
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Where downloads wait until they are installed.
fn download_dir() -> PathBuf {
    crate::util::temp_dir().join("update")
}

/// `path` with `suffix` added to its file name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Where an update currently stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Downloading { received: u64, total: Option<u64> },
    /// Downloaded and checked (and, unless [`Method::installs_on_restart`], already
    /// in place): restart to run the new version.
    Ready,
    Failed(String),
}

/// One update to `version`, running in the background.
pub struct Job {
    pub version: String,
    pub method: Method,
    pub stage: Arc<Mutex<Stage>>,
    /// The "ready" toast was shown.
    pub announced: bool,
    /// The downloaded release asset.
    file: PathBuf,
}

/// Download, check and (where that needs no restart) put in place `version`.
pub fn start(ctx: egui::Context, version: String, method: Method) -> Job {
    let stage = Arc::new(Mutex::new(Stage::Downloading { received: 0, total: None }));
    let file = download_dir().join(method.asset(&version));
    let job = Job {
        version: version.clone(),
        method: method.clone(),
        stage: stage.clone(),
        announced: false,
        file: file.clone(),
    };
    crate::util::runtime().spawn(async move {
        let result = async {
            download(&version, &file, &stage, &ctx).await?;
            tokio::task::spawn_blocking(move || prepare(&method, &file)).await?
        }
        .await;
        *stage.lock() = match result {
            Ok(()) => Stage::Ready,
            Err(e) => Stage::Failed(format!("{e:#}")),
        };
        ctx.request_repaint();
    });
    job
}

/// The SHA-256 (lowercase hex) that a `sha256sum` listing gives for `name`.
fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        let hex = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        (file == name && hex).then(|| hash.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        context.update(&buf[..n]);
    }
    Ok(hex(context.finish().as_ref()))
}

/// Download the release asset `file` names into `file`, checked against the
/// release's `SHA256SUMS`. A complete earlier download is reused.
async fn download(version: &str, file: &Path, stage: &Mutex<Stage>, ctx: &egui::Context) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;

    let name = file.file_name().and_then(|n| n.to_str()).context("bad file name")?;
    let base = format!("{REPOSITORY}/releases/download/v{version}");
    let client = client()?;
    let sums = client
        .get(format!("{base}/SHA256SUMS"))
        .send()
        .await?
        .error_for_status()
        .context("this release has no checksums")?
        .text()
        .await?;
    let expected = checksum_for(&sums, name).with_context(|| format!("this release has no {name}"))?;
    if sha256_file(file).is_ok_and(|actual| actual == expected) {
        return Ok(());
    }

    let mut response = client.get(format!("{base}/{name}")).send().await?.error_for_status()?;
    let total = response.content_length();
    tokio::fs::create_dir_all(file.parent().context("bad path")?).await?;
    let part = with_suffix(file, ".part");
    let mut out = tokio::fs::File::create(&part).await?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut received = 0;
    while let Some(chunk) = response.chunk().await? {
        context.update(&chunk);
        out.write_all(&chunk).await?;
        received += chunk.len() as u64;
        *stage.lock() = Stage::Downloading { received, total };
        ctx.request_repaint();
    }
    out.flush().await?;
    drop(out);
    if hex(context.finish().as_ref()) != expected {
        let _ = tokio::fs::remove_file(&part).await;
        anyhow::bail!("the download is damaged (checksum mismatch)");
    }
    tokio::fs::rename(&part, file).await?;
    Ok(())
}

/// Put the downloaded update in place where that needs no restart.
fn prepare(method: &Method, file: &Path) -> anyhow::Result<()> {
    match method {
        Method::WindowsSetup { .. } | Method::Deb(_) => Ok(()),
        Method::ReplaceExe(exe) if cfg!(windows) => replace_exe(exe, file),
        Method::ReplaceExe(exe) => {
            let dir = with_suffix(file, ".extracted");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir)?;
            run(std::process::Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(&dir).arg("rustxterm"))?;
            let result = replace_exe(exe, &dir.join("rustxterm"));
            let _ = std::fs::remove_dir_all(&dir);
            result
        }
        Method::MacBundle(app) => {
            let dir = with_suffix(file, ".extracted");
            let _ = std::fs::remove_dir_all(&dir);
            run(std::process::Command::new("ditto").arg("-x").arg("-k").arg(file).arg(&dir))?;
            let result = replace_bundle(app, &dir.join("RustXterm.app"));
            let _ = std::fs::remove_dir_all(&dir);
            result
        }
    }
}

fn run(command: &mut std::process::Command) -> anyhow::Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command.output().with_context(|| format!("couldn't run {program}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{program} failed: {}", err.trim());
    }
    Ok(())
}

/// Replace the executable `exe` with `new`.
fn replace_exe(exe: &Path, new: &Path) -> anyhow::Result<()> {
    // Copy next to the executable first, so the swap is a rename on one volume.
    let staged = with_suffix(exe, ".new");
    std::fs::copy(new, &staged).context("couldn't write the new version")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
        // The running process keeps the old file; the path now names the new one.
        std::fs::rename(&staged, exe).context("couldn't replace the executable")?;
    }
    #[cfg(windows)]
    {
        // A running executable can be renamed but not overwritten. The old one is
        // deleted at the next start (see `clean_up`).
        let old = with_suffix(exe, ".old");
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(exe, &old) {
            let _ = std::fs::remove_file(&staged);
            return Err(anyhow::Error::new(e).context("couldn't move the running version aside"));
        }
        if let Err(e) = std::fs::rename(&staged, exe) {
            let _ = std::fs::rename(&old, exe);
            return Err(anyhow::Error::new(e).context("couldn't replace the executable"));
        }
    }
    Ok(())
}

/// Replace the app bundle `app` with `new` (macOS).
fn replace_bundle(app: &Path, new: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(new.join("Contents/MacOS/rustxterm").is_file(), "the download holds no RustXterm.app");
    let parent = app.parent().context("bad path")?;
    let name = app.file_name().context("bad path")?.to_string_lossy();
    let staged = parent.join(format!(".{name}.new"));
    let old = parent.join(format!(".{name}.old"));
    let _ = std::fs::remove_dir_all(&staged);
    let _ = std::fs::remove_dir_all(&old);
    // ditto copies across volumes and keeps the signature's extended attributes.
    run(std::process::Command::new("ditto").arg(new).arg(&staged))?;
    if let Err(e) = std::fs::rename(app, &old) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(anyhow::Error::new(e).context("couldn't move the running version aside"));
    }
    if let Err(e) = std::fs::rename(&staged, app) {
        let _ = std::fs::rename(&old, app);
        return Err(anyhow::Error::new(e).context("couldn't replace the app"));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

impl Job {
    /// Start what finishes the update once this process exits: the new version
    /// (`relaunch`), or the setup or package install that puts it in place.
    pub fn finish(&self, relaunch: bool) -> std::io::Result<()> {
        use std::process::Command;
        let pid = std::process::id().to_string();
        let mut command = match &self.method {
            Method::ReplaceExe(exe) => {
                if !relaunch {
                    return Ok(());
                }
                let mut c = Command::new(exe);
                c.arg(RESTORE_ARG);
                c
            }
            Method::WindowsSetup { all_users } => {
                let mut c = Command::new(&self.file);
                c.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]);
                c.arg(if *all_users { "/ALLUSERS" } else { "/CURRENTUSER" });
                if relaunch {
                    // The setup starts the new version (see packaging/windows/rustxterm.iss).
                    c.arg("/RELAUNCH=1");
                }
                c
            }
            Method::MacBundle(app) => {
                if !relaunch {
                    return Ok(());
                }
                // Wait for this process to exit, so the new one is not opened next to it.
                let mut c = Command::new("/bin/sh");
                c.args(["-c", r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec open -n "$2" --args "$3""#, "sh", &pid]);
                c.arg(app).arg(RESTORE_ARG);
                c
            }
            Method::Deb(exe) => {
                let script = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done
pkexec dpkg -i "$2"
[ "$3" = 1 ] && exec "$4" "$5""#;
                let mut c = Command::new("/bin/sh");
                c.args(["-c", script, "sh", &pid]).arg(&self.file);
                c.arg(if relaunch { "1" } else { "0" }).arg(exe).arg(RESTORE_ARG);
                c
            }
        };
        #[cfg(unix)]
        {
            // Own process group: a terminal RustXterm was started from can't stop it.
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command.spawn().map(drop)
    }
}

/// Remove what earlier updates left: the executable a Windows update moved aside
/// (it can only go once that process has exited) and downloads of versions that
/// are not newer than this one. Blocks for a while; run it on its own thread.
pub fn clean_up() {
    if let Ok(entries) = std::fs::read_dir(download_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let version = name.strip_prefix("RustXterm-").and_then(|rest| rest.split('-').next()).unwrap_or("");
            if !is_newer(version, env!("CARGO_PKG_VERSION")) {
                let path = entry.path();
                let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            }
        }
    }
    let Some(exe) = current_exe() else { return };
    let old = with_suffix(&exe, ".old");
    for _ in 0..40 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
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

    #[test]
    fn checksums_are_read_from_a_sha256sum_listing() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  RustXterm-1.0.0-linux-x64.tar.gz\n{b} *RustXterm-1.0.0-windows-x64-setup.exe\nshort  other\n");
        assert_eq!(checksum_for(&sums, "RustXterm-1.0.0-linux-x64.tar.gz"), Some(a));
        assert_eq!(checksum_for(&sums, "RustXterm-1.0.0-windows-x64-setup.exe"), Some("b".repeat(64)));
        assert_eq!(checksum_for(&sums, "RustXterm-1.0.0-linux-x64"), None);
        assert_eq!(checksum_for(&sums, "other"), None);
    }

    #[test]
    fn assets_match_the_release_packages() {
        let version = "1.2.3";
        let setup = Method::WindowsSetup { all_users: false };
        assert_eq!(setup.asset(version), "RustXterm-1.2.3-windows-x64-setup.exe");
        assert_eq!(Method::MacBundle(PathBuf::new()).asset(version), "RustXterm-1.2.3-macos-universal.zip");
        assert_eq!(Method::Deb(PathBuf::new()).asset(version), "RustXterm-1.2.3-linux-amd64.deb");
        let exe = Method::ReplaceExe(PathBuf::new()).asset(version);
        let expected = if cfg!(windows) { "RustXterm-1.2.3-windows-x64-portable.exe" } else { "RustXterm-1.2.3-linux-x64.tar.gz" };
        assert_eq!(exe, expected);
        assert!(setup.installs_on_exit() && !Method::WindowsSetup { all_users: true }.installs_on_exit());
        assert!(setup.installs_on_restart() && !Method::MacBundle(PathBuf::new()).installs_on_restart());
    }

    #[test]
    fn replacing_an_executable_swaps_the_file() {
        let dir = std::env::temp_dir().join(format!("rustxterm-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("rustxterm.exe");
        let new = dir.join("download");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        replace_exe(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(!with_suffix(&exe, ".new").exists());
        if cfg!(windows) {
            assert_eq!(std::fs::read(with_suffix(&exe, ".old")).unwrap(), b"old");
        }
        let _ = std::fs::remove_dir_all(&dir);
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
