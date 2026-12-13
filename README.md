# RustXterm

[![CI](https://github.com/xenos1337/RustXterm/actions/workflows/ci.yml/badge.svg)](https://github.com/xenos1337/RustXterm/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-blue.svg)](LICENSE)

A remote terminal with a built-in SFTP browser, for Windows, macOS and Linux. SSH,
Telnet, serial ports and local shells open as tabs in one window, next to a file browser
for the server you're connected to. Written in Rust with [egui](https://github.com/emilk/egui)
and [alacritty_terminal](https://github.com/alacritty/alacritty).

> **Status:** early development. Windows and Linux are tested; macOS builds but has seen the
> least real use, so please report what doesn't work.

## Features

- **Sessions:** SSH, SFTP, FTP/FTPS, S3-compatible storage (AWS, Cloudflare R2, Backblaze B2, or a custom endpoint such as MinIO), Telnet,
  serial ports, local shells (PowerShell, cmd, WSL, Git Bash on Windows; your login shell,
  bash, zsh, fish on macOS and Linux), plus RDP and VNC through the system's viewer.
- **SSH:** keys (OpenSSH, PEM, PuTTY `.ppk`), agent, password and 2FA, jump hosts, local
  port forwarding, X11 forwarding, and older servers that only speak legacy algorithms.
- **File browser:** opens next to every SSH session. Drag files and folders in to upload,
  or drag a selection out to Explorer, Finder or a Linux file manager to download a copy.
  Rename and delete files, edit remote files in your own editor and follow the
  terminal's current folder. Click an image icon or select an image and press
  Space to preview it. Use ← and → to browse the visible images
  in order, and Esc to close. Right-click and choose **Open / edit** for your editor.
- **Terminal:** full xterm emulation, 24-bit color, find in scrollback, clickable links,
  smooth cursor and scrolling, keyword highlighting.
- **Workflow:** saved sessions in folders, quick connect, split view, MultiExec (type into
  every terminal at once), and a status bar with the server's CPU, memory, network and disk.
- **Yours to customize:** 12 color themes, 6 icon packs, and every keyboard shortcut.
- **Imports your MobaXterm sessions**, colors and shortcuts from `MobaXterm.ini`.

## Install

Each [release](https://github.com/xenos1337/RustXterm/releases/latest) has an installer and a
portable build for every OS:

| | Installer | Portable |
|---|---|---|
| Windows 10+ | `…-windows-x64-setup.exe` | `…-windows-x64-portable.exe` |
| macOS 11+ | `…-macos-universal.dmg` (drag to Applications) | `…-macos-universal.zip` |
| Linux | `…-linux-amd64.deb` (Debian, Ubuntu) | `…-linux-x64.tar.gz` |

The builds aren't code-signed yet: Windows may show a SmartScreen warning (More info ▸ Run
anyway), and macOS needs right-click ▸ Open the first time.

Or build it yourself with a recent stable [Rust](https://rustup.rs) (1.96 or newer):

```sh
git clone https://github.com/xenos1337/RustXterm
cd RustXterm
cargo build --release   # -> target/release/rustxterm
```

| Platform | You also need |
|---|---|
| Windows 10 1809+ | Visual Studio Build Tools ("Desktop development with C++") |
| Linux (X11 or Wayland) | A C compiler (`build-essential` / `gcc`). `sh packaging/linux/install.sh` adds a menu entry. |
| macOS 11+ | Xcode Command Line Tools. `sh packaging/macos/bundle.sh` builds `RustXterm.app` (unsigned: open it with right-click ▸ Open the first time). |

## Usage

**Quick connect:** type into the search box at the top and press Enter. A saved session's
name opens it; otherwise:

| Input | Opens |
|---|---|
| `host`, `user@host`, `user@host:2222` | SSH |
| `sftp://`, `telnet://`, `rdp://`, `vnc://` + `[user@]host[:port]` | That protocol |
| `COM3`, `/dev/ttyUSB0` | Serial port at 115200 8N1 |

**Keyboard:** the defaults match MobaXterm's (Ctrl+Alt+T new tab, Shift+Insert paste, ...)
plus the usual modern ones: Ctrl+Shift+C/V or Ctrl+C/V to copy and paste, Ctrl+Shift+F to
find, and Ctrl+Backspace to delete a word. On macOS they use Cmd. **Help ▸ Keyboard
shortcuts** lists them all, and **Settings ▸ Keyboard** changes any of them.

**Mouse:** selecting text copies it, right-click pastes, Ctrl+click opens a link.

**When a session ends** the tab stays open: press Enter to close it, R to reconnect, or S
to save the output.

**Updates:** once a day RustXterm asks GitHub whether a newer release exists. If so, it
downloads it in the background, checks it against the release's SHA-256 checksums and
installs it: the Home tab offers to restart right away, otherwise the new version runs the
next time RustXterm starts. The portable Windows build and the Linux tarball replace their
executable, the macOS app replaces its bundle, the Windows installer build runs the new
setup silently, and the .deb install asks for your password (`pkexec`) when you restart.
Where RustXterm can't write to its own folder, the Home tab links to the release page
instead. **Help ▸ Check for updates** checks right away, and **Settings ▸ General** turns
off the automatic install (the Home tab then asks first) or the daily check.

### Post-quantum SSH

In **Settings → SSH → Post-quantum SSH**, choose a policy for new SSH and SFTP
connections. Reconnect existing tabs to apply it. Hover over the tab to see
the negotiated key exchange, host signature and ciphers for each hop.

| Policy | Connection requirements |
|---|---|
| Prefer hybrid (default) | Try hybrid ML-KEM or sntrup exchanges first. Classical servers can still connect. |
| Require hybrid | Every SSH hop must negotiate a hybrid exchange and ChaCha20-Poly1305 or AES-256-GCM. Legacy DSA and SHA-1 host signatures are excluded. |
| Hybrid + ML-DSA | Also require a composite ML-DSA-44 with Ed25519 or ML-DSA-87 with P-384 server key. Both the jump host and destination must support this. |

The two required modes refuse incompatible connections. Check the host
fingerprint using a trusted channel, especially on first use. These settings
do not change your login key or password, replace host trust checks, protect
traffic beyond an SSH tunnel, or apply to TLS, Telnet or plain FTP.

### Post-quantum TLS

FTPS, S3 over HTTPS and the built-in update client offer X25519MLKEM768
first. Classical TLS remains available for compatibility. To disable fallback,
enable **Settings → General → Require hybrid TLS for FTPS, S3 and updates**.
New connections then require TLS 1.3, X25519MLKEM768 and either AES-256-GCM
or ChaCha20-Poly1305. Plain FTP and S3 over HTTP are blocked. Reconnect open
sessions to apply the policy. Updates may fail if a download host or an
intermediary cannot negotiate this group.

Hybrid exchange protects session key establishment. Certificate signatures
still use the existing verifier. Only accept a certificate exception after
verifying it independently. This setting does not protect Telnet or connections
opened by external applications, such as a browser.

## Your data

Settings, sessions and known hosts are kept in:

| Windows | macOS | Linux |
|---|---|---|
| `%APPDATA%\RustXterm` | `~/Library/Application Support/RustXterm` | `~/.config/RustXterm` |

For a fully portable setup, create a folder named `RustXterm-data` next to the program:
everything is then kept there instead (`RUSTXTERM_HOME` also picks a folder). Saved passwords are
encrypted for your user account: with DPAPI on Windows, and with a key in the keychain
(macOS) or Secret Service (Linux) elsewhere.

## Known limitations

- RDP and VNC open in an external viewer, not inside a tab.
- Port forwarding is local (`-L`) only; there's no SOCKS or remote forwarding yet.
- The server stats in the status bar need a Linux server.
- On Linux, dragging out creates a temporary local copy. Some Wayland file managers
  request it as soon as you hover. Wait for the copy cursor before releasing, or use
  **Download** to save directly to a folder.
- In a native Wayland session you can't drag files into the browser (use the upload
  button, or run `WAYLAND_DISPLAY= rustxterm`).

## Contributing

Bug reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains how
to build, run the tests (including the end-to-end suite against local test servers) and
find your way around the code.

## License

Copyright (C) 2026 xenos. RustXterm is free software, licensed under the
[GNU General Public License v3.0](LICENSE) or (at your option) any later version.

The icons are adapted from [Lucide](https://lucide.dev) (ISC license). RustXterm is not
affiliated with Mobatek or MobaXterm.
