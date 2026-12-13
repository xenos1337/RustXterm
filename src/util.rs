//! Small shared helpers: the tokio runtime, the data and temp folders, atomic file
//! writes, size/uptime formatting, command-line splitting and opening files or URLs
//! with the system's default application.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Global tokio runtime used by all network backends. It lives for the whole
/// program so that dropping the app never blocks on runtime shutdown.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("rustxterm-io")
            .enable_all()
            .build()
            .expect("failed to start tokio runtime")
    })
}

/// Folder next to the executable that turns on portable mode.
pub const PORTABLE_DIR: &str = "RustXterm-data";

/// Directory holding settings, sessions, known hosts and saved passwords:
/// `RUSTXTERM_HOME` if set (isolated tests), else a `RustXterm-data` folder next
/// to the executable if there is one (portable mode), else the user's config folder.
pub fn data_dir() -> PathBuf {
    let portable = || {
        let dir = std::env::current_exe().ok()?.parent()?.join(PORTABLE_DIR);
        dir.is_dir().then_some(dir)
    };
    let dir = match std::env::var_os("RUSTXTERM_HOME").filter(|v| !v.is_empty()) {
        Some(custom) => PathBuf::from(custom),
        None => portable().unwrap_or_else(|| {
            dirs::config_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("RustXterm")
        }),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// The operating system, for messages.
pub const OS_NAME: &str = if cfg!(windows) {
    "Windows"
} else if cfg!(target_os = "macos") {
    "macOS"
} else {
    "Linux"
};

/// RustXterm's own temp folder: remote files opened for editing, generated .rdp files.
/// Linux's `/tmp` is shared by all users, so there it lives in `~/.cache` (the
/// Windows and macOS temp folders are per user).
pub fn temp_dir() -> PathBuf {
    let shared_tmp = cfg!(all(unix, not(target_os = "macos")));
    match dirs::cache_dir().filter(|_| shared_tmp) {
        Some(cache) => cache.join("RustXterm").join("temp"),
        None => std::env::temp_dir().join("RustXterm"),
    }
}

/// Delete entries of [`temp_dir`] not modified for `max_age` (left by earlier runs).
pub fn clean_temp(max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(temp_dir()) else { return };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > max_age));
        if !old {
            continue;
        }
        let path = entry.path();
        let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
}

/// Seconds since the Unix epoch (0 if the clock is before it).
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Write app data through a fresh file in the same directory. A stale
/// temporary file may already be readable by other users.
#[cfg(unix)]
pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::fs::{self, OpenOptions, Permissions};
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let result = (|| {
        // A restrictive umask can remove owner bits even on a new file.
        file.set_permissions(Permissions::from_mode(0o600))?;
        file.write_all(contents)?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(not(unix))]
pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

/// Open a log or known_hosts file. Tighten older files on the same handle
/// used for writes, before appending any new data.
pub(crate) fn private_append(path: &Path, read: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(read).append(true).create(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        options.mode(0o600).custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(std::io::Error::other("expected a regular file with a single link"));
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    options.open(path)
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// Split a command line into program + arguments: Windows rules (double quotes)
/// on Windows, shell rules (quotes and backslash escapes) elsewhere.
pub fn split_command_line(line: &str) -> Vec<String> {
    if cfg!(windows) { split_windows(line) } else { split_posix(line) }
}

/// Like a POSIX shell (without expansions): `'...'` is literal, `"..."` keeps
/// `\"`, `\\`, `\$` and `` \` `` escapes, and a backslash outside quotes escapes
/// the next character.
fn split_posix(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has_token = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    current.push(c);
                }
            }
            '"' => {
                has_token = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some(e @ ('"' | '\\' | '$' | '`')) => current.push(e),
                            Some(other) => {
                                current.push('\\');
                                current.push(other);
                            }
                            None => current.push('\\'),
                        },
                        c => current.push(c),
                    }
                }
            }
            '\\' => {
                has_token = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            c if c.is_whitespace() => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(current);
    }
    args
}

/// Windows rules: double quotes group, backslashes are ordinary characters
/// (except before a quote).
pub fn split_windows(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            '\\' if chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(current);
    }
    args
}

/// A `Command` that never flashes a console window on Windows.
pub fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Open a file or URL with the default application.
///
/// On Windows this calls `ShellExecuteW` directly (never `cmd /C start`, which
/// would interpret `&`, `|`, `^`... inside file names and URLs).
pub fn open_with_default_app(target: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        if target.is_empty() || target.contains('\0') {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid target"));
        }
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let file = wide(target);
        // ShellExecute wants COM initialized on the calling thread; use a short-lived
        // thread so callers (UI thread, tokio workers) are never affected.
        std::thread::spawn(move || {
            let verb = wide("open");
            // SAFETY: plain Win32 calls with valid NUL-terminated UTF-16 buffers.
            let result = unsafe {
                CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            // Values above 32 mean success.
            if result as isize > 32 {
                Ok(())
            } else {
                Err(std::io::Error::other(format!("ShellExecute failed with code {}", result as isize)))
            }
        })
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("ShellExecute thread panicked")))
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(target).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(target).spawn().map(|_| ())
    }
}

/// Decode the UTF-16LE output produced by `wsl.exe`.
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    let looks_utf16 = bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).take(16).all(|b| *b == 0);
    if looks_utf16 {
        let units: Vec<u16> = bytes
            .as_chunks::<2>().0.iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

pub fn parse_wsl_list(output: &str) -> Vec<String> {
    output
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '\0'))
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Installed WSL distributions (empty when WSL is not available).
pub fn list_wsl_distros() -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    match hidden_command("wsl.exe").args(["-l", "-q"]).output() {
        Ok(out) if out.status.success() => parse_wsl_list(&decode_wsl_output(&out.stdout)),
        _ => Vec::new(),
    }
}

/// Find an executable on PATH.
pub fn which(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Apps started from Finder only get /usr/bin:/bin:/usr/sbin:/sbin: also look
    // where Homebrew and MacPorts install.
    let extra: &[&str] = if cfg!(target_os = "macos") { &["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] } else { &[] };
    std::env::split_paths(&path)
        .chain(extra.iter().map(PathBuf::from))
        .map(|dir| dir.join(exe))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The user's login shell on macOS and Linux: `$SHELL`, else the first of zsh
/// (macOS), bash and sh that exists.
pub fn login_shell() -> PathBuf {
    let from_env = std::env::var_os("SHELL").map(PathBuf::from).filter(|p| p.is_absolute() && is_executable(p));
    let fallbacks: &[&str] =
        if cfg!(target_os = "macos") { &["/bin/zsh", "/bin/bash", "/bin/sh"] } else { &["/bin/bash", "/bin/sh"] };
    from_env
        .or_else(|| fallbacks.iter().map(PathBuf::from).find(|p| is_executable(p)))
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

pub fn git_bash_path() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ];
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .or_else(|| {
            dirs::data_local_dir()
                .map(|d| d.join(r"Programs\Git\bin\bash.exe"))
                .filter(|p| p.is_file())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_command_lines() {
        for split in [split_windows, split_posix] {
            assert_eq!(split("cmd.exe /k echo hi"), vec!["cmd.exe", "/k", "echo", "hi"]);
            assert_eq!(
                split(r#""C:\Program Files\Git\bin\bash.exe" --login -i"#),
                vec![r"C:\Program Files\Git\bin\bash.exe", "--login", "-i"]
            );
            assert_eq!(split(r#"a "" b"#), vec!["a", "", "b"]);
            assert!(split("   ").is_empty());
        }
        // Shell rules: single quotes, backslash escapes.
        assert_eq!(split_posix(r#"ssh -o 'ProxyCommand nc %h %p' my\ host"#), vec!["ssh", "-o", "ProxyCommand nc %h %p", "my host"]);
        assert_eq!(split_posix(r#"echo "a \"b\" \$HOME \n""#), vec!["echo", r#"a "b" $HOME \n"#]);
        assert_eq!(split_posix("''"), vec![""]);
    }

    #[cfg(unix)]
    #[test]
    fn login_shell_is_an_absolute_path() {
        assert!(login_shell().is_absolute());
    }

    #[test]
    fn decodes_wsl_utf16() {
        let text = "Ubuntu\r\nkali-linux\r\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let decoded = decode_wsl_output(&bytes);
        assert_eq!(parse_wsl_list(&decoded), vec!["Ubuntu", "kali-linux"]);
    }

    #[test]
    fn formats_sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_uptime(90061), "1d 1h");
        assert_eq!(format_uptime(3700), "1h 1m");
    }
}
