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

const MAX_ASSET: u64 = 256 * 1024 * 1024;
const MAX_CHECKSUMS: u64 = 1024 * 1024;
const TAR: &str = "/usr/bin/tar";
const TAR_ALT: &str = "/bin/tar";
const DITTO: &str = "/usr/bin/ditto";
const PKEXEC: &str = "/usr/bin/pkexec";
const DPKG: &str = "/usr/bin/dpkg";
const DPKG_DEB: &str = "/usr/bin/dpkg-deb";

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
pub struct Pending {
    pub result: Arc<Mutex<Option<Outcome>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        // A superseded check must not keep following redirects.
        self.task.abort();
    }
}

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
fn client(require_hybrid_tls: bool) -> anyhow::Result<reqwest::Client> {
    Ok(https_client("github.com", 443, require_hybrid_tls)?.0)
}

fn https_client(
    host: &str,
    port: u16,
    require_hybrid_tls: bool,
) -> anyhow::Result<(reqwest::Client, Arc<crate::fs::tls::Verifier>)> {
    let (tls, verifier) = crate::fs::tls::client_config(host, port, require_hybrid_tls)?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .tls_backend_preconfigured(Arc::unwrap_or_clone(tls))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("RustXterm/", env!("CARGO_PKG_VERSION")))
        .build()?;
    Ok((client, verifier))
}

async fn latest(require_hybrid_tls: bool) -> anyhow::Result<String> {
    let response = client(require_hybrid_tls)?.get(format!("{REPOSITORY}/releases/latest")).send().await?;
    let url = response.url().to_string();
    version_from_url(&url).ok_or_else(|| anyhow::anyhow!("no release found ({})", response.status()))
}

/// Start a check in the background; `ctx` is repainted when the result is in.
pub fn spawn(ctx: egui::Context, require_hybrid_tls: bool) -> Pending {
    spawn_check(ctx, latest(require_hybrid_tls))
}

fn spawn_check(ctx: egui::Context, query: impl Future<Output = anyhow::Result<String>> + Send + 'static) -> Pending {
    let result = Arc::new(Mutex::new(None));
    let slot = result.clone();
    let task = crate::util::runtime().spawn(async move {
        let outcome = match tokio::time::timeout(Duration::from_secs(30), query).await {
            Ok(Ok(version)) => Outcome::Latest(version),
            Ok(Err(e)) => Outcome::Failed(format!("{e:#}")),
            Err(_) => Outcome::Failed("GitHub did not answer".to_owned()),
        };
        *slot.lock() = Some(outcome);
        ctx.request_repaint();
    });
    Pending { result, task }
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
        let packaged = ["/var/lib/dpkg/info/rustxterm.list", DPKG, PKEXEC, DPKG_DEB]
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

fn download_path(dir: &Path, method: &Method, version: &str) -> PathBuf {
    // Deferred installers reopen the asset after RustXterm exits. Give each
    // job its own verified file, even for two attempts at the same release.
    let asset = method.asset(version);
    if method.installs_on_restart() {
        let id = uuid::Uuid::new_v4().simple();
        dir.join(format!("RustXterm-{version}-{id}")).join(asset)
    } else {
        dir.join(asset)
    }
}

/// Download, check and (where that needs no restart) put in place `version`.
pub fn start(ctx: egui::Context, version: String, method: Method, require_hybrid_tls: bool) -> Job {
    let stage = Arc::new(Mutex::new(Stage::Downloading { received: 0, total: None }));
    let file = download_path(&download_dir(), &method, &version);
    let job = Job {
        version: version.clone(),
        method: method.clone(),
        stage: stage.clone(),
        announced: false,
        file: file.clone(),
    };
    crate::util::runtime().spawn(async move {
        let base = format!("{REPOSITORY}/releases/download/v{version}");
        let result = match client(require_hybrid_tls) {
            Ok(client) => download_and_prepare(&client, &base, method, file, &stage, &ctx).await,
            Err(e) => Err(e),
        };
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

async fn download_and_prepare(
    client: &reqwest::Client,
    base: &str,
    method: Method,
    file: PathBuf,
    stage: &Mutex<Stage>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    check_release(&method, &file)?;
    let deferred = method.installs_on_restart();
    let result = async {
        download_from(client, base, &file, stage, ctx, MAX_ASSET).await?;
        let verified = file.clone();
        tokio::task::spawn_blocking(move || prepare(&method, &verified)).await?
    }.await;
    if deferred && result.is_err() {
        // This job owns its file. Remove its directory only if empty.
        let _ = tokio::fs::remove_file(&file).await;
        if let Some(dir) = file.parent() {
            let _ = tokio::fs::remove_dir(dir).await;
        }
    }
    result
}

/// Verify a complete earlier download before reusing it. Deferred installers
/// use private job paths, so they always get their own download.
async fn download_from(
    client: &reqwest::Client,
    base: &str,
    file: &Path,
    stage: &Mutex<Stage>,
    ctx: &egui::Context,
    limit: u64,
) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;

    let name = file.file_name().and_then(|n| n.to_str()).context("bad file name")?;
    let mut listing = client.get(format!("{base}/SHA256SUMS")).send().await?
        .error_for_status().context("this release has no checksums")?;
    let mut sums = Vec::new();
    while let Some(chunk) = listing.chunk().await? {
        anyhow::ensure!((sums.len() + chunk.len()) as u64 <= MAX_CHECKSUMS, "checksum listing is too large");
        sums.extend_from_slice(&chunk);
    }
    let expected = checksum_for(std::str::from_utf8(&sums)?, name).with_context(|| format!("this release has no {name}"))?;
    if file.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= limit)
        && sha256_file(file).is_ok_and(|actual| actual == expected)
    {
        return Ok(());
    }

    let mut response = client.get(format!("{base}/{name}")).send().await?.error_for_status()?;
    let total = response.content_length();
    anyhow::ensure!(total.is_none_or(|n| n <= limit), "update exceeds the download limit");
    tokio::fs::create_dir_all(file.parent().context("bad path")?).await?;
    let part = Scratch::beside(file, ".part");
    let mut out = tokio::fs::File::create_new(&part.0).await?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(chunk.len() as u64 <= limit - received, "update exceeds the download limit");
        context.update(&chunk);
        out.write_all(&chunk).await?;
        received += chunk.len() as u64;
        *stage.lock() = Stage::Downloading { received, total };
        ctx.request_repaint();
    }
    out.flush().await?;
    drop(out);
    anyhow::ensure!(hex(context.finish().as_ref()) == expected, "the download is damaged (checksum mismatch)");
    tokio::fs::rename(&part.0, file).await?;
    Ok(())
}

/// Each attempt has its own staging names. A failed operation must not
/// remove a directory or partial download belonging to another instance.
struct Scratch(PathBuf);

impl Scratch {
    fn beside(path: &Path, suffix: &str) -> Self {
        Self(path.with_file_name(format!(".rustxterm-{}{suffix}", uuid::Uuid::new_v4().simple())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = std::fs::remove_dir_all(&self.0);
        } else {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

fn check_release<'a>(method: &Method, file: &'a Path) -> anyhow::Result<&'a str> {
    let name = file.file_name().and_then(|n| n.to_str()).context("bad update file name")?;
    let version = name.strip_prefix("RustXterm-").and_then(|s| s.split_once('-')).context("bad release name")?.0;
    anyhow::ensure!(method.asset(version) == name && is_newer(version, env!("CARGO_PKG_VERSION")),
                    "expected a newer RustXterm release");
    Ok(version)
}

/// Run the actual candidate, with a deadline and a small bounded reply.
/// Called on the install worker, never the UI thread.
fn smoke(exe: &Path, version: &str) -> anyhow::Result<()> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    anyhow::ensure!(exe.symlink_metadata()?.is_file(), "missing staged executable");
    crate::util::runtime().block_on(async {
        let mut command = tokio::process::Command::new(exe);
        command.arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // A concurrent fork can briefly inherit the write handle of the
        // staged copy. Retry only until that handle closes on exec.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let mut child = loop {
            match command.spawn() {
                Ok(child) => break child,
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(e) => return Err(e).context("couldn't start the staged update"),
            }
        };
        let mut pipe = child.stdout.take().context("no version output")?.take(128);
        let mut answer = String::new();
        let check = async {
            pipe.read_to_string(&mut answer).await?;
            if answer.len() == 128 {
                return Err(std::io::Error::other("excessive version output"));
            }
            child.wait().await
        };
        let status = tokio::time::timeout(Duration::from_secs(10), check).await.context("update self-check timed out")??;
        anyhow::ensure!(status.success() && answer.trim_end() == format!("RustXterm {version}"),
                        "the staged update failed its version check");
        Ok(())
    })
}

fn prepare(method: &Method, file: &Path) -> anyhow::Result<()> {
    let version = check_release(method, file)?;
    let dir = Scratch::beside(file, ".extracted");
    match method {
        // The installer checks its embedded executable before installation.
        Method::WindowsSetup { .. } => Ok(()),
        Method::ReplaceExe(exe) if cfg!(windows) => replace_exe(exe, file, |path| smoke(path, version)),
        Method::ReplaceExe(exe) => {
            std::fs::create_dir(&dir.0)?;
            // Some tar implementations spawn gzip. Give the extractor
            // only system tool directories and no inherited tar options.
            let tar = if Path::new(TAR).is_file() { TAR } else { TAR_ALT };
            run(std::process::Command::new(tar)
                .env_clear().env("PATH", "/usr/bin:/bin")
                .arg("-xzf").arg(file).arg("-C").arg(&dir.0).arg("rustxterm"))?;
            replace_exe(exe, &dir.0.join("rustxterm"), |path| smoke(path, version))
        }
        Method::MacBundle(app) => {
            std::fs::create_dir(&dir.0)?;
            run(std::process::Command::new(DITTO).arg("-x").arg("-k").arg(file).arg(&dir.0))?;
            replace_bundle(app, &dir.0.join("RustXterm.app"), version)
        }
        Method::Deb(_) => {
            std::fs::create_dir(&dir.0)?;
            // cargo-deb can append a Debian revision to the release version.
            for (field, expected) in [("Package", "rustxterm"), ("Version", version)] {
                let output = std::process::Command::new(DPKG_DEB).arg("--field").arg(file).arg(field).output()?;
                let value = std::str::from_utf8(&output.stdout)?.trim_end();
                let matches = value == expected || (field == "Version" &&
                    value.rsplit_once('-').is_some_and(|(v, rev)| v == version && !rev.is_empty()));
                anyhow::ensure!(output.status.success() && matches, "unexpected Debian package {field}");
            }
            run(std::process::Command::new(DPKG_DEB).arg("--extract").arg(file).arg(&dir.0))?;
            smoke(&dir.0.join("usr/bin/rustxterm"), version)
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

/// Keep the old copy until the second rename succeeds. A failed rollback
/// must leave the backup in place for manual recovery.
fn swap_with_backup(current: &Path, staged: &Path, old: &Path) -> anyhow::Result<()> {
    std::fs::rename(current, old).context("couldn't move the running version aside")?;
    if let Err(e) = std::fs::rename(staged, current) {
        std::fs::rename(old, current).with_context(|| format!("replacement failed ({e}) and rollback failed, backup at {}", old.display()))?;
        return Err(anyhow::Error::new(e).context("couldn't replace the application"));
    }
    Ok(())
}

fn replace_exe(exe: &Path, new: &Path, verify: impl FnOnce(&Path) -> anyhow::Result<()>) -> anyhow::Result<()> {
    // Copy and verify next to the executable, so the final rename is on one volume.
    let staged = Scratch::beside(exe, ".new.exe");
    anyhow::ensure!(new.symlink_metadata()?.is_file(), "missing new executable");
    std::fs::copy(new, &staged.0).context("couldn't write the new version")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged.0, std::fs::Permissions::from_mode(0o755))?;
    }
    verify(&staged.0)?;
    #[cfg(unix)]
    std::fs::rename(&staged.0, exe).context("couldn't replace the executable")?;
    #[cfg(windows)]
    {
        // The running file can be renamed, but it can only be deleted on restart.
        let old = with_suffix(exe, ".old");
        let _ = std::fs::remove_file(&old);
        swap_with_backup(exe, &staged.0, &old)?;
    }
    Ok(())
}

fn replace_bundle(app: &Path, new: &Path, version: &str) -> anyhow::Result<()> {
    let staged = Scratch::beside(app, ".new.app");
    // ditto copies across volumes and keeps the signature's extended attributes.
    run(std::process::Command::new(DITTO).arg(new).arg(&staged.0))?;
    smoke(&staged.0.join("Contents/MacOS/rustxterm"), version)?;
    install_bundle(app, &staged.0)
}

fn install_bundle(app: &Path, staged: &Path) -> anyhow::Result<()> {
    // Don't reuse or clean up a previous failed rollback's backup.
    let old = with_suffix(staged, ".old");
    swap_with_backup(app, staged, &old)?;
    let _ = std::fs::remove_dir_all(old);
    Ok(())
}

const INSTALL_DEB: &str = r#"while kill -0 "$1" 2>/dev/null; do /bin/sleep 0.2; done
"$6" "$7" -i "$2"
status=$?
/bin/rm -f -- "$2"
/bin/rmdir -- "$8" 2>/dev/null
if [ "$3" = 1 ]; then exec "$4" "$5"; fi
exit "$status""#;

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
                c.args(["/UPDATE=1", "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]);
                c.arg(format!("/EXPECTED={}", self.version));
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
                c.args(["-c", r#"while kill -0 "$1" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open -n "$2" --args "$3""#, "sh", &pid]);
                c.arg(app).arg(RESTORE_ARG);
                c
            }
            Method::Deb(exe) => {
                let mut c = Command::new("/bin/sh");
                c.args(["-c", INSTALL_DEB, "sh", &pid]).arg(&self.file);
                c.arg(if relaunch { "1" } else { "0" }).arg(exe).arg(RESTORE_ARG).arg(PKEXEC).arg(DPKG);
                c.arg(self.file.parent().expect("download has a private directory"));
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
        let mut candidate = PathBuf::new();
        replace_exe(&exe, &new, |staged| {
            candidate = staged.to_owned();
            assert_eq!(std::fs::read(&exe)?, b"old");
            assert_eq!(std::fs::read(staged)?, b"new");
            Ok(())
        }).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(!with_suffix(&exe, ".new").exists());
        assert!(!candidate.exists());
        if cfg!(windows) {
            assert_eq!(std::fs::read(with_suffix(&exe, ".old")).unwrap(), b"old");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Asks GitHub for real: `cargo test update_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn update_live_check_finds_the_latest_release() {
        let version = crate::util::runtime().block_on(latest(false)).unwrap();
        println!("latest release: {version}");
        assert!(parse(&version).is_some());
    }
}
