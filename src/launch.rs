//! Sessions handled by external programs (RDP, VNC).

use std::path::PathBuf;

use crate::session::{RdpParams, VncParams};
use crate::util::split_command_line;

/// Drop control characters (a CR/LF would start a new `.rdp` setting) and
/// surrounding whitespace.
fn sanitize(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned()
}

fn clean_host(host: &str) -> anyhow::Result<String> {
    let host = sanitize(host);
    if host.is_empty() {
        anyhow::bail!("the remote host is empty");
    }
    Ok(host)
}

fn rdp_file(p: &RdpParams, host: &str) -> String {
    let mut rdp = format!("full address:s:{host}:{}\r\n", p.port);
    let username = sanitize(&p.username);
    if !username.is_empty() {
        rdp.push_str(&format!("username:s:{username}\r\n"));
    }
    if p.fullscreen {
        rdp.push_str("screen mode id:i:2\r\n");
    } else {
        rdp.push_str("screen mode id:i:1\r\n");
        rdp.push_str(&format!("desktopwidth:i:{}\r\ndesktopheight:i:{}\r\n", p.width, p.height));
    }
    rdp.push_str("prompt for credentials:i:1\r\nautoreconnection enabled:i:1\r\n");
    rdp
}

/// Where RDP sessions open (shown in the session dialog).
pub const RDP_CLIENT_NOTE: &str = if cfg!(windows) {
    "RDP sessions open in the Windows Remote Desktop client (mstsc)."
} else if cfg!(target_os = "macos") {
    "RDP sessions open in Windows App (Microsoft Remote Desktop), from the App Store."
} else {
    "RDP sessions open in Remmina, KRDC or FreeRDP (the first one installed)."
};

/// Placeholder of the VNC viewer setting.
pub const VNC_VIEWER_EXAMPLE: &str = if cfg!(windows) {
    r#""C:\Program Files\TightVNC\tvnviewer.exe" {host}::{port}"#
} else {
    "vncviewer {host}::{port}"
};

/// Hint under the VNC viewer setting.
pub const VNC_VIEWER_HINT: &str = if cfg!(windows) {
    "Leave empty to auto-detect TightVNC, TigerVNC, RealVNC or UltraVNC. Use {host} and {port}."
} else if cfg!(target_os = "macos") {
    "Leave empty to use the built-in Screen Sharing app. Use {host} and {port}."
} else {
    "Leave empty to auto-detect Remmina, TigerVNC/TightVNC (vncviewer), KRDC or Vinagre. Use {host} and {port}."
};

pub fn launch_rdp(p: &RdpParams) -> anyhow::Result<()> {
    let host = clean_host(&p.host)?;
    let rdp = rdp_file(p, &host);
    let dir = crate::util::temp_dir();
    std::fs::create_dir_all(&dir)?;
    let safe: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let file = dir.join(format!("{safe}.rdp"));
    std::fs::write(&file, rdp)?;
    open_rdp(&file, p, &host)
}

#[cfg(windows)]
fn open_rdp(file: &std::path::Path, _p: &RdpParams, _host: &str) -> anyhow::Result<()> {
    std::process::Command::new("mstsc.exe")
        .arg(file)
        .spawn()
        .map_err(|e| anyhow::anyhow!("could not start the Remote Desktop client (mstsc.exe): {e}"))?;
    Ok(())
}

/// macOS: the `.rdp` file opens in Windows App / Microsoft Remote Desktop.
#[cfg(target_os = "macos")]
fn open_rdp(file: &std::path::Path, _p: &RdpParams, _host: &str) -> anyhow::Result<()> {
    let status = std::process::Command::new("open").arg(file).status()?;
    anyhow::ensure!(
        status.success(),
        "no app opens .rdp files: install Windows App (Microsoft Remote Desktop) from the App Store"
    );
    Ok(())
}

/// Linux: the first RDP client installed.
#[cfg(all(unix, not(target_os = "macos")))]
fn open_rdp(file: &std::path::Path, p: &RdpParams, host: &str) -> anyhow::Result<()> {
    let (program, args) = linux_rdp_command(file, p, host, &|name| crate::util::which(name))
        .ok_or_else(|| anyhow::anyhow!("no RDP client found: install Remmina (or KRDC / FreeRDP)"))?;
    std::process::Command::new(&program)
        .args(&args)
        .spawn()
        .map_err(|e| anyhow::anyhow!("could not start {}: {e}", program.display()))?;
    Ok(())
}

/// The command line of the first Linux RDP client `which` finds.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn linux_rdp_command(
    file: &std::path::Path,
    p: &RdpParams,
    host: &str,
    which: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<(PathBuf, Vec<String>)> {
    let user = sanitize(&p.username);
    // Remmina and KRDC ask for credentials and certificates in their own windows.
    if let Some(remmina) = which("remmina") {
        return Some((remmina, vec!["-c".into(), file.to_string_lossy().into_owned()]));
    }
    if let Some(krdc) = which("krdc") {
        let at = if user.is_empty() { String::new() } else { format!("{user}@") };
        return Some((krdc, vec![format!("rdp://{at}{host}:{}", p.port)]));
    }
    // FreeRDP: the SDL client has dialogs; the X11 one prompts in a terminal.
    let freerdp = ["sdl-freerdp3", "sdl-freerdp", "xfreerdp3", "xfreerdp", "wlfreerdp3", "wlfreerdp"];
    let exe = freerdp.iter().find_map(|name| which(name))?;
    let mut args = vec![format!("/v:{host}:{}", p.port), "/cert:tofu".into(), "+clipboard".into()];
    if !user.is_empty() {
        args.push(format!("/u:{user}"));
    }
    if p.fullscreen {
        args.push("/f".into());
    } else {
        args.push(format!("/size:{}x{}", p.width, p.height));
    }
    Some((exe, args))
}

/// Installed VNC viewers and the arguments they take.
fn known_vnc_viewers() -> Vec<(PathBuf, Vec<&'static str>)> {
    let mut out = Vec::new();
    if cfg!(windows) {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
        for base in [&pf, &pf86] {
            out.push((PathBuf::from(base).join(r"TightVNC\tvnviewer.exe"), vec!["{host}::{port}"]));
            out.push((PathBuf::from(base).join(r"TigerVNC\vncviewer.exe"), vec!["{host}::{port}"]));
            out.push((PathBuf::from(base).join(r"RealVNC\VNC Viewer\vncviewer.exe"), vec!["{host}:{port}"]));
            out.push((PathBuf::from(base).join(r"uvnc bvba\UltraVNC\vncviewer.exe"), vec!["{host}::{port}"]));
        }
    } else if cfg!(target_os = "macos") {
        // The built-in Screen Sharing app handles vnc:// URLs.
        out.push((PathBuf::from("/usr/bin/open"), vec!["vnc://{host}:{port}"]));
    } else {
        let viewers: [(&str, &[&'static str]); 5] = [
            ("remmina", &["-c", "vnc://{host}:{port}"]),
            ("vncviewer", &["{host}::{port}"]),
            ("krdc", &["vnc://{host}:{port}"]),
            ("vinagre", &["vnc://{host}:{port}"]),
            ("gvncviewer", &["{host}::{port}"]),
        ];
        for (name, args) in viewers {
            if let Some(exe) = crate::util::which(name) {
                out.push((exe, args.to_vec()));
            }
        }
    }
    out
}

/// Replace `{host}` and `{port}` in a single pass (text coming from the host is
/// never re-scanned for placeholders).
fn fill_placeholders(arg: &str, host: &str, port: &str) -> String {
    let mut out = String::with_capacity(arg.len() + host.len());
    let mut rest = arg;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(after) = rest.strip_prefix("{host}") {
            out.push_str(host);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{port}") {
            out.push_str(port);
            rest = after;
        } else {
            out.push('{');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Split the viewer template, then fill in the placeholders of each argument,
/// so the host can never add arguments of its own.
fn vnc_command(template: &str, host: &str, port: u16) -> Vec<String> {
    let port = port.to_string();
    let mut parts = split_command_line(template);
    for arg in parts.iter_mut().skip(1) {
        *arg = fill_placeholders(arg, host, &port);
    }
    parts
}

fn clean_vnc_host(host: &str) -> anyhow::Result<String> {
    let host = clean_host(host)?;
    // The host ends up on the viewer's command line: don't let it pose as an option.
    if host.starts_with(['-', '/']) {
        anyhow::bail!("invalid VNC host: {host}");
    }
    Ok(host)
}

pub fn launch_vnc(p: &VncParams, viewer_template: &str) -> anyhow::Result<()> {
    let host = clean_vnc_host(&p.host)?;
    if !viewer_template.trim().is_empty() {
        let mut parts = vnc_command(viewer_template, &host, p.port);
        if parts.is_empty() {
            anyhow::bail!("the VNC viewer command is empty");
        }
        let program = parts.remove(0);
        std::process::Command::new(&program)
            .args(parts)
            .spawn()
            .map_err(|e| anyhow::anyhow!("could not start {program}: {e}"))?;
        return Ok(());
    }
    let port = p.port.to_string();
    for (exe, args) in known_vnc_viewers() {
        if exe.is_file() {
            std::process::Command::new(&exe)
                .args(args.iter().map(|a| fill_placeholders(a, &host, &port)))
                .spawn()?;
            return Ok(());
        }
    }
    let install = if cfg!(windows) { "TightVNC, TigerVNC or RealVNC" } else { "Remmina or TigerVNC" };
    anyhow::bail!("No VNC viewer found. Install {install} or set a viewer in Settings ▸ General.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rdp_file_cannot_be_injected() {
        let p = RdpParams {
            host: " evil\r\nalternate shell:s:cmd.exe \n".into(),
            username: "bob\r\nremoteapplicationprogram:s:x".into(),
            ..Default::default()
        };
        let host = clean_host(&p.host).unwrap();
        let rdp = rdp_file(&p, &host);
        assert!(rdp.starts_with("full address:s:evilalternate shell:s:cmd.exe:3389\r\n"));
        assert!(rdp.contains("username:s:bobremoteapplicationprogram:s:x\r\n"));
        assert!(!rdp.lines().any(|l| l.starts_with("alternate shell") || l.starts_with("remoteapp")));
        assert!(clean_host(" \r\n\t ").is_err());
    }

    #[test]
    fn linux_rdp_client_order_and_arguments() {
        let p = RdpParams { host: "box".into(), username: "bob".into(), width: 1280, height: 720, ..Default::default() };
        let file = std::path::Path::new("/tmp/box.rdp");
        let only = |names: &'static [&'static str]| {
            move |name: &str| names.contains(&name).then(|| PathBuf::from(format!("/usr/bin/{name}")))
        };
        let (exe, args) = linux_rdp_command(file, &p, "box", &only(&["xfreerdp", "remmina"])).unwrap();
        assert_eq!((exe, args), (PathBuf::from("/usr/bin/remmina"), vec!["-c".to_owned(), "/tmp/box.rdp".to_owned()]));
        let (exe, args) = linux_rdp_command(file, &p, "box", &only(&["xfreerdp"])).unwrap();
        assert_eq!(exe, PathBuf::from("/usr/bin/xfreerdp"));
        assert_eq!(args, ["/v:box:3389", "/cert:tofu", "+clipboard", "/u:bob", "/size:1280x720"]);
        let (_, args) = linux_rdp_command(file, &p, "box", &only(&["krdc"])).unwrap();
        assert_eq!(args, ["rdp://bob@box:3389"]);
        assert!(linux_rdp_command(file, &p, "box", &only(&[])).is_none());
    }

    #[test]
    fn vnc_host_stays_one_argument() {
        let host = r#"h" "-via" "evil {port}"#;
        let cmd = vnc_command(r#""C:\Program Files\V\v.exe" -x {host}::{port} {nope}"#, host, 5901);
        assert_eq!(
            cmd,
            vec![
                r"C:\Program Files\V\v.exe".to_owned(),
                "-x".to_owned(),
                format!("{host}::5901"),
                "{nope}".to_owned(),
            ]
        );
        assert!(clean_vnc_host("-via=evil").is_err());
        assert!(clean_vnc_host("/password").is_err());
        assert_eq!(clean_vnc_host(" box\r\n").unwrap(), "box");
    }
}
