# RustXterm

[![CI](https://github.com/xenos1337/RustXterm/actions/workflows/ci.yml/badge.svg)](https://github.com/xenos1337/RustXterm/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-blue.svg)](LICENSE)

RustXterm is a MobaXterm-style all-in-one remote terminal for Windows, macOS and Linux, written in Rust. It runs in one native window and gives you tabbed terminals for SSH, Telnet, serial ports and local shells (PowerShell, cmd, WSL and Git Bash on Windows; your login shell, bash, zsh, fish or pwsh on macOS and Linux). It also has a graphical SFTP browser, local SSH tunnels, X11 forwarding, a remote monitoring bar, MultiExec, split view, and a session manager with folders that can import your existing MobaXterm bookmarks. You can save RDP and VNC sessions alongside the others, but they open in external viewers. The UI is built with egui/eframe, and terminal emulation comes from `alacritty_terminal`.

> Status: early development (`0.1.0`). Platforms:
>
> - **Windows** 10 1809 or later, x64. Local shells need ConPTY, which is why 1809 is the minimum.
> - **Linux** x64 or arm64, X11 or Wayland. Tested under WSLg (Ubuntu 22.04), including the end-to-end suite.
> - **macOS** 11 or later, Apple silicon or Intel. The code compiles for macOS, but it has had the least real-world testing. Please report what doesn't work.

## Features

### Terminal

- xterm-compatible emulation (`alacritty_terminal`):
  - 256 colors and 24-bit color
  - alternate screen, bracketed paste, synchronized updates
  - application cursor keys and xterm modifier encoding for function and cursor keys
  - mouse reporting in X10 and SGR (1006) modes, including drag and motion
- OSC sequences:
  - The window title shows as the tab tooltip.
  - OSC 8 hyperlinks.
  - OSC 52 lets remote programs write to the clipboard.
  - Color and text-area-size queries are answered.
- Custom egui renderer:
  - bold-as-bright (optional); dim, italic, underline, strikethrough, inverse and hidden text
  - keyword highlighting (on by default, Settings > Colors): words like error, failed, denied or `not found` show in red, warnings in yellow, ok, success, passed or done in green, info and notice in cyan. Only text the program left in the default colours is changed.
  - wide and combining characters
  - box-drawing, block and Powerline glyphs drawn to the pixel
  - block, underline or beam cursor, optionally blinking; custom cursor colour and bar/underline thickness; hollow when the terminal is not focused
  - smooth cursor (optional, on by default): the cursor glides to its new cell while you type and a blinking cursor fades; big jumps, redraws and heavy output snap
  - line height and letter spacing (the size reported to the server follows)
  - visual bell (a faint flash) and/or the system sound; IME composition
- Scrollback: 10,000 lines by default, configurable from 100 to 1,000,000, with a scrollbar that is shown while scrolled back or hovered (or always, or never). Mouse-wheel and touchpad scrolling is smooth (optional) and always rests on whole lines; lines per wheel notch are configurable. In the alternate screen, the mouse wheel sends arrow keys when the application asks for it. Typing jumps back to the bottom; new output can too (both optional).
- Find in terminal (Ctrl+Shift+F, F3 / Shift+F3, or the terminal menu): searches the screen and the scrollback, with match case and regular expression options, a match count, and every match highlighted.
- Selection:
  - drag to select; double-click selects a word (the word separators are configurable; a link is selected whole), triple-click a line
  - Alt+drag makes a block selection; Shift+click extends the current one
  - Selected text is copied automatically (optional), with trailing spaces trimmed (optional).
- Paste with right-click or middle-click (both optional). You can turn on a confirmation before pasting multiple lines. On Linux, selected text also becomes the PRIMARY selection, and middle-click pastes that, as in other Linux terminals.
- Ctrl+click (Cmd+click on macOS) opens a link: an OSC 8 hyperlink, or plain `http://`, `https://` or `ftp://` text.
- Fonts:
  - Installed monospace fonts are detected automatically: Consolas and Cascadia Mono/Code on Windows; SF Mono, Menlo and Monaco on macOS; DejaVu Sans Mono, Ubuntu Mono, Noto Sans Mono and Liberation Mono on Linux; and JetBrains Mono, Fira Code, Source Code Pro or Hack wherever they are installed. On Linux, the font folders are searched recursively.
  - A built-in Hack font is the fallback, and you can also pick any `.ttf`/`.otf` file.
  - Ctrl+wheel (Cmd+wheel on macOS) zooms the font, and each session can override the font size.
- Color schemes: MobaXterm (the default), Tango Dark, Solarized Dark, Monokai, Dracula and Light. You can also edit all 16 ANSI colors plus foreground, background, cursor and selection, with a live preview.
- Output capture:
  - Log a single tab on demand, or log every session automatically into a log folder (raw output).
  - "Save terminal output" writes the whole buffer as plain text.

### SSH

SSH is built on `russh` using the `ring` crypto backend.

- **Authentication** is tried in this order: `none` → the session's private key → SSH agent → default keys → saved password → password prompt → keyboard-interactive.
  - Private keys: OpenSSH, PEM, PKCS#8 and PuTTY `.ppk`. Encrypted keys ask for the passphrase in the terminal (3 attempts).
  - Agents: on Windows, the Windows OpenSSH agent (`\\.\pipe\openssh-ssh-agent`) and Pageant; on macOS and Linux, `ssh-agent` (or any agent) through `SSH_AUTH_SOCK`.
  - Default keys: unencrypted `~/.ssh/id_ed25519`, `id_ecdsa` and `id_rsa`, tried only when the session has no key configured.
  - Keyboard-interactive covers OTP/2FA prompts.
  - Passwords can be saved: Ask, Always or Never. If a saved password is rejected, it is deleted. How they are encrypted depends on the platform (see [Where data is stored](#where-data-is-stored)):
    - Windows: DPAPI.
    - macOS: AES-256-GCM, with the key in the login keychain.
    - Linux: AES-256-GCM, with the key in the Secret Service (GNOME Keyring, KWallet, KeePassXC). Without a keyring, the key is kept in a file only you can read.
- **Prompts** (`login as:`, password, passphrase, host key) appear inside the terminal tab, as in PuTTY or MobaXterm.
- **Host keys:**
  - RustXterm checks its own `known_hosts` and also `~/.ssh/known_hosts`.
  - New keys are accepted and remembered automatically (the default), or you can choose to be asked first.
  - A changed key always shows a warning and needs confirmation.
- **SSH gateway (jump host):** one per session. It can have its own port, user and key; empty fields reuse the session's values.
- **Local port forwarding (`-L`):**
  - Set per session, with any number of entries, each with its own bind address.
  - Tunnels start after login and stop when the session ends.
  - The "Active SSH tunnels" dialog lists the running ones.
- **X11 forwarding** to the local X server: VcXsrv or Xming on Windows, XQuartz on macOS, your desktop's X server or XWayland on Linux (see [X11 forwarding](#x11-forwarding)).
- **Other options:**
  - compression (zlib), keepalive interval and connect timeout
  - a remote command that runs instead of the login shell
  - the `TERM` value (default `xterm-256color`)
  - a short header after login: who you are connected to, how you logged in, and which features (compression, file browser, X11) are on
- **Remote monitoring:**
  - The status bar shows the remote hostname, CPU %, RAM used/total, network up/down rate, uptime, logged-in users and `/` disk usage.
  - Values update every 2 s from a second exec channel.
  - It reads `/proc`, so it only works on Linux hosts.

### SFTP browser

- **Where it appears:**
  - It opens on the same SSH connection when the session's "Display SFTP browser" option is on (the default) and the global auto-SFTP setting is on.
  - It shows in the sidebar's **Sftp** tab for the active SSH tab.
  - SFTP sessions show the full browser in the main area, with a small log terminal underneath.
- **Navigation:**
  - parent, home and refresh buttons, plus an editable path bar
  - sortable Name, Size and Modified columns, a Permissions column and a name filter
  - Ctrl/Shift multi-select; hidden files can be shown or hidden
- **File operations:**
  - Upload files or whole folders, either from a file picker or by dragging them from Explorer, Finder or your file manager.
  - Download files or folders (recursively) to a folder you pick.
  - Create folders, rename, delete recursively (after confirmation) and copy the remote path.
  - Each transfer shows a progress bar and can be cancelled.
- **Open / edit:**
  - Opening a file downloads it to RustXterm's temp folder (see [Temporary files](#temporary-files)) and opens it in its default application.
  - The local copy is watched for up to 8 hours. When it changes, an "Upload it?" banner appears.

### Other protocols

- **Local shells** (`portable-pty`: ConPTY on Windows, a pseudo-terminal on macOS and Linux):
  - Windows: Windows PowerShell, PowerShell 7 (`pwsh`, detected automatically), cmd, Git Bash (detected automatically) and any installed WSL distribution (from `wsl -l -q`).
  - macOS and Linux: your login shell (`$SHELL`, started as a login shell on macOS like Terminal.app), plus bash, zsh, fish and `pwsh` when they are installed.
  - Everywhere: a custom command line, and an optional startup directory (`~` works). Non-zero exit codes are reported.
  - Sessions saved on another platform still open: PowerShell becomes `pwsh` and "Login shell" becomes the Windows default shell. cmd, WSL and Git Bash sessions explain that they need Windows.
- **Telnet:** negotiates ECHO, SUPPRESS-GO-AHEAD, TERMINAL-TYPE and NAWS (window size). Enter sends CR LF.
- **Serial:**
  - any serial port (listed automatically, or typed in): `COM3` on Windows, `/dev/ttyUSB0` or `/dev/ttyACM0` on Linux (through `/sys/class/tty`; your user needs to be in the `dialout` group), `/dev/cu.usbserial-…` on macOS. Baud presets go from 300 to 921,600.
  - 5–8 data bits; parity None/Odd/Even; 1 or 2 stop bits
  - flow control None/Software/Hardware; optional local echo
- **RDP:** writes a temporary `.rdp` file (address, user, full screen or window size) and opens it in the system's client:
  - Windows: `mstsc.exe`.
  - macOS: Windows App (Microsoft Remote Desktop).
  - Linux: the first one installed of Remmina, KRDC and FreeRDP (`sdl-freerdp3`, `xfreerdp3`, `xfreerdp`, …).
- **VNC:** starts the viewer command set in Settings, where `{host}` and `{port}` are placeholders. If none is set:
  - Windows: looks for TightVNC, TigerVNC, RealVNC or UltraVNC under Program Files.
  - macOS: uses the built-in Screen Sharing app (`vnc://`).
  - Linux: the first one installed of Remmina, `vncviewer` (TigerVNC/TightVNC), KRDC, Vinagre and gvncviewer.

### Session management

- Saved sessions in nested folders under "User sessions". Folders can be created, renamed and deleted; deleting a folder also deletes its sessions.
- Session types: SSH, Telnet, RDP, VNC, SFTP, Serial and Shell. The session dialog has Advanced, Network (SSH), Terminal and Bookmark tabs, plus "Connect without saving".
- Session context menu: Execute, Edit, Duplicate, Copy address, Delete. Folder context menu: New session here, New sub-folder, Rename, Delete, Open all sessions in folder.
- Filter by name, address or folder. A session's comment shows as its tooltip.
- Recent sessions appear in the Sessions menu and on the Home tab.
- Optional: reopen the saved sessions that were open when you last exited.
- One-way import from MobaXterm (see [Importing from MobaXterm](#importing-from-mobaxterm)).

### UI

- **Menu bar:** Terminal, Sessions, View, Tools, Settings, Help.
- **Toolbar:** Session, Terminal, Sessions, Sftp, Split, MultiExec, Tunneling, Settings, Help, Exit.
- **Home tab:** buttons for a local terminal, a new session and Settings; quick connect; the MobaXterm import prompt; recent sessions.
- **Tab bar:**
  - Each tab has a connection status dot (connecting / connected / stopped), and inactive tabs with new output are highlighted.
  - Close a tab with its close button or a middle-click; "+" opens a new local terminal.
  - Tab context menu: Rename, Duplicate, Restart session, Save output, Close, Close all other tabs.
- **Sidebar:** resizable, with three tabs: **Sessions** (tree, filter, quick connect), **Sftp** and **Tools** (local shells, MultiExec, tunnels, import, config and log folders).
- **Status bar:** connection state and target, remote monitoring, tunnel count, terminal size, a `● LOG` indicator and `⚡ MultiExec ON`.
- **Other:**
  - split view (2 or 4 panes) and MultiExec
  - full screen (F11), UI zoom, dark theme
  - toast notifications
  - confirmation before exiting with running sessions

### Color themes

Settings > Appearance switches the interface theme instantly (live preview; Cancel reverts). Built-in themes: **RustXterm Dark** (default), **RustXterm Light**, **Midnight** (OLED black), **Nord**, **Catppuccin Mocha**, **Catppuccin Latte**, **Tokyo Night**, **Dracula**, **Gruvbox Dark**, **Solarized Dark**, **Solarized Light** and **One Dark**. Every theme keeps body text at 7:1 contrast or more (secondary text 4.5:1). Each has matching terminal colors, which the terminal uses while "Terminal uses the theme's colours" is on. You can also replace the theme's accent color with your own.

### Icon packs

You can choose an icon pack in Settings. Built-in packs: **Outline** (default), **Outline (thin)**, **Outline (bold)**, **Filled**, **Duotone** and **Colorful**. The monochrome packs follow the theme's text and accent colors. **Colorful** keeps its own colors and only fades for muted or disabled items.

## MobaXterm feature parity

✅ supported · ⚠️ partial · ❌ not available

| Feature | MobaXterm | RustXterm |
|---|---|---|
| Tabbed terminals, quick connect | ✅ | ✅ |
| Split view (2 / 4 panes) | ✅ | ✅ Fixed layouts: side by side, stacked, 2×2 |
| MultiExec (type in all terminals) | ✅ | ✅ |
| SSH: password, public key, keyboard-interactive/2FA | ✅ | ✅ |
| SSH agent | ✅ MobAgent, Pageant, forwarding | ⚠️ Uses an external agent: OpenSSH agent or Pageant on Windows, `ssh-agent` on macOS and Linux. No built-in agent, no agent forwarding |
| SSH gateway (jump host) | ✅ | ⚠️ One gateway per session |
| Local port forwarding | ✅ | ✅ Per session |
| Remote / dynamic (SOCKS) forwarding | ✅ | ❌ |
| Tunnel manager (MobaSSHTunnel) | ✅ | ⚠️ Read-only list of active tunnels; tunnels live and die with their session |
| HTTP/SOCKS proxy, Kerberos/GSSAPI for SSH | ✅ | ❌ |
| X11 forwarding | ✅ | ✅ To an external X server |
| Built-in X server | ✅ | ❌ Use VcXsrv or Xming (Windows), XQuartz (macOS) or the desktop's X server (Linux) |
| SFTP browser next to SSH sessions | ✅ | ✅ |
| Standalone SFTP sessions | ✅ | ✅ |
| SFTP drag & drop | ✅ Both directions | ⚠️ Upload only (Explorer → browser) |
| "Follow terminal folder" | ✅ | ❌ |
| Edit remote files | ✅ MobaTextEditor | ⚠️ Opens in the default app and offers to re-upload on change |
| Remote monitoring bar | ✅ | ✅ Linux hosts (`/proc`) |
| Telnet | ✅ | ✅ |
| Serial | ✅ | ✅ |
| Local shells | ✅ Windows shells / WSL | ✅ PowerShell, pwsh, cmd, WSL, Git Bash, custom (Windows); login shell, bash, zsh, fish, pwsh, custom (macOS, Linux) |
| Cygwin-based UNIX shell and toolbox (bash, Unix commands, MobApt) | ✅ | ❌ Use WSL or Git Bash |
| RDP | ✅ Embedded tab | ⚠️ Opens the system's RDP client in its own window (`mstsc.exe`, Windows App, Remmina/FreeRDP) |
| VNC | ✅ Embedded tab | ⚠️ Starts an external VNC viewer |
| FTP/FTPS, SCP, Mosh, rsh, XDMCP, AWS S3 sessions | ✅ | ❌ |
| Browser / File session types | ✅ | ❌ |
| Session folders / bookmarks | ✅ | ✅ |
| Session import/export | ✅ `.mxtsessions` | ⚠️ One-way import of `MobaXterm.ini`; no export (`sessions.toml` is plain text) |
| Saved passwords | ✅ Optional master password | ⚠️ Encrypted per user (DPAPI on Windows, a key in the keychain or Secret Service on macOS and Linux); no master password |
| Session logging, save output | ✅ | ✅ |
| Color schemes, font choice | ✅ | ✅ |
| Terminal keyword syntax highlighting | ✅ | ⚠️ One built-in keyword set (errors, warnings, success, info); no custom keyword lists or per-language presets |
| Macros (record/replay) | ✅ | ❌ |
| Network tools (port/network scanner, packet capture, …) | ✅ | ❌ |
| Embedded servers (FTP, TFTP, SSH, HTTP, NFS, VNC, …) | ✅ | ❌ |
| MobaTextEditor, MobaFoldersDiff | ✅ | ❌ |
| Plugins / packages | ✅ | ❌ |
| Games | ✅ | ❌ |
| Portable mode (config next to the exe) | ✅ | ⚠️ Single executable; config lives in the user's config folder unless `RUSTXTERM_HOME` points elsewhere |

### macOS and Linux notes

- Dragging files from the file manager into the SFTP browser doesn't work in a native Wayland session, because winit 0.30 has no Wayland drag and drop. Use the upload button, or start RustXterm on XWayland with `WAYLAND_DISPLAY= rustxterm`. It works on X11 and macOS.
- WSL sessions and the cmd and Git Bash shells exist only on Windows. Sessions of those types saved on Windows show an error on macOS and Linux and can be edited to use another shell.
- Remote monitoring, SFTP, tunnels, X11 forwarding, Telnet and serial work the same on every platform.

## Building

All platforms need a recent stable Rust from [rustup](https://rustup.rs). The crate uses edition 2024 and the Linux keyring crate needs Rust 1.95 or newer. NASM is **not** required: `russh` is built with `default-features = false` and the `ring` crypto backend instead of `aws-lc-rs`.

```sh
cargo build --release
```

The executable is `target/release/rustxterm` (`rustxterm.exe` on Windows).

### Windows

- Windows 10 1809+ (x64), Rust with the MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`).
- Visual Studio Build Tools with the "Desktop development with C++" workload. It provides the MSVC linker and Windows SDK, and compiles the C parts of `ring`.

Release builds use the Windows GUI subsystem, so they open no console window. Debug builds (`cargo run`) keep a console for diagnostic output.

Optional runtime companions: the Windows OpenSSH agent or Pageant, an X server (VcXsrv, Xming), a VNC viewer, WSL, Git for Windows, PowerShell 7.

### Linux

- A C compiler (`build-essential` on Debian/Ubuntu, `gcc` on Fedora) for `ring`. No other development packages are needed: serial ports are found through `/sys/class/tty` (no libudev), and the keyring is reached over D-Bus in pure Rust.
- At run time: a Wayland or X11 desktop with OpenGL (Mesa). The usual desktop libraries (`libxkbcommon`, `libwayland`, `libX11`/`libxcb`, GTK 3 for the file dialogs) are already installed on desktop systems.

Optional runtime companions: `ssh-agent` (most desktops start one), a keyring (GNOME Keyring, KWallet or KeePassXC with its Secret Service integration), `xauth` for X11 forwarding, Remmina or FreeRDP for RDP, Remmina or TigerVNC for VNC. To install a desktop entry and icon for your user:

```sh
sh packaging/linux/install.sh
```

### macOS

- The Xcode Command Line Tools (`xcode-select --install`).
- To build an app bundle, `RustXterm.app` in `target/release`:

```sh
sh packaging/macos/bundle.sh
```

`--universal` builds one binary for Apple silicon and Intel. The bundle is only ad-hoc signed (no Developer ID), so a copy downloaded on another Mac has to be opened with right-click ▸ Open the first time (or run `xattr -d com.apple.quarantine RustXterm.app`).

Optional runtime companions: XQuartz for X11 forwarding, Windows App (Microsoft Remote Desktop) for RDP, PowerShell 7.

## Usage

### Quick connect

Type a target into the quick-connect box, either on the Home tab or at the top of the Sessions sidebar, and press Enter. If the text matches the name of a saved session (case-insensitive), that session opens. Otherwise the text is parsed as follows:

| Input | Result |
|---|---|
| `host`, `user@host`, `user@host:2222` | SSH (port 22 by default) |
| `ssh://[user@]host[:port]` | SSH |
| `sftp://[user@]host[:port]` | SFTP-only tab |
| `telnet://host[:port]` | Telnet (port 23) |
| `rdp://[user@]host[:port]` | RDP in the system's RDP client (port 3389) |
| `vnc://host[:port]` | External VNC viewer (port 5900) |
| `[fe80::1]:2200`, `fe80::1` | SSH to an IPv6 address (brackets are needed to give a port) |
| `COM3` (any case), `/dev/ttyUSB0`, `/dev/cu.usbserial-…` | Serial port at 115200 8N1 |

If no user name is given, SSH asks `login as:` in the terminal. Unknown schemes, invalid ports and hosts containing spaces are rejected.

### Keyboard and mouse

Every shortcut can be changed in **Settings ▸ Keyboard** (search, record a key with "+", remove one with ×, reset one or all, "Import from MobaXterm" reads the `[HotKeys]` you changed in `MobaXterm.ini`). **Help ▸ Keyboard shortcuts** lists the current ones. The defaults are MobaXterm's hotkeys plus the usual modern ones:

| Shortcut | Action |
|---|---|
| Ctrl+Alt+T, Ctrl+Shift+T | New local terminal |
| Ctrl+Alt+Q, Ctrl+Shift+W | Close tab |
| Ctrl+Alt+Left / Right, Ctrl+Shift+Tab / Ctrl+Tab | Previous / next tab |
| Ctrl+Shift+U, Ctrl+F2 | Duplicate / rename tab |
| Ctrl+Insert, Ctrl+Shift+C | Copy |
| Shift+Insert, Ctrl+Shift+V | Paste |
| Ctrl+Shift+A | Select all |
| Ctrl+Shift+Insert | Paste into all terminals (MultiExec) |
| Ctrl+Shift+F, Ctrl+Shift+F3 (F3 in the find bar), Shift+F3 | Find, find next, find previous |
| Ctrl+Shift+S, Ctrl+Shift+P | Save / print terminal output |
| Shift+PageUp / PageDown, Ctrl+Shift+Home / End | Scroll back |
| Ctrl+Alt+1 / 2 / 3 / 4 | Single terminal, side by side, stacked, 2×2 |
| Ctrl+Plus (numpad), Ctrl+=, Ctrl+-, Ctrl+0, Ctrl+Wheel | Font size |
| Ctrl+Shift+B, F11 | Side panel, full screen |
| Ctrl+Shift+N, Ctrl+Shift+Q (Ctrl+K outside a terminal) | New session, search / quick connect |
| Ctrl+,, Ctrl+Shift+H, Alt+F4 | Settings, keyboard shortcuts, exit |

Restart session, MultiExec on/off, clear scrollback and reset terminal have no default key.

**On macOS** shortcuts use Cmd: every Ctrl shortcut above becomes Cmd (Cmd+Shift+T, Cmd+Option+T, Cmd+Shift+F, Cmd+=, Cmd+,, …), except Ctrl+Tab and Ctrl+Shift+Tab. The Mac standards come first: Cmd+T, Cmd+W, Cmd+C, Cmd+V, Cmd+A, Cmd+F, Cmd+G / Cmd+Shift+G, Cmd+N, Cmd+K (search / quick connect), Cmd+Shift+[ / ], Cmd+Ctrl+F (full screen) and Cmd+Q. The Control key always belongs to the terminal, so Ctrl+C sends `^C` and Ctrl+V sends `^V` by default. Cmd keys that aren't shortcuts send nothing, as in Terminal.app.

Terminal keys (Settings ▸ Keyboard ▸ Terminal keys):

- **Ctrl+C** copies the selection (and clears it, so the next Ctrl+C interrupts); without a selection it sends `^C`. **Ctrl+V** pastes. Both can be turned off.
- **Ctrl+Backspace** deletes the previous word: `^W` for SSH, Telnet, serial, WSL and Git Bash (readline), `^H` for PowerShell and cmd (ConPTY makes it Ctrl+Backspace). It can be fixed to `^W`, `^H`, `ESC DEL` or plain Backspace.
- **Ctrl+Delete** and **Ctrl+Left / Right** send the xterm sequences, which PSReadLine, bash and vim understand.
- **Alt** acts as Meta (ESC prefix) unless turned off. **AltGr** always types its character, also when pressed as Ctrl+Alt on layouts with AltGr (Ctrl+Alt+Q types `@` on a German keyboard instead of closing the tab).
- **Option** (macOS) types the layout's characters (`@`, `€`, `å`) by default, as in Terminal.app. With "Option is Meta" turned on, Option+key sends ESC and the key's own character (Option+B: word back). Option keys that type text are never taken as shortcuts.
- Keys that aren't bound reach the terminal unchanged; app shortcuts are never sent to it.

Mouse:

| Mouse | Action |
|---|---|
| Select | Copy (automatic, optional) |
| Right-click / middle-click | Paste (Ctrl+right-click: terminal menu; on Linux, middle-click pastes the PRIMARY selection) |
| Double / triple click | Select word / line |
| Alt+drag (Option+drag) | Block selection |
| Shift+click | Extend the selection |
| Ctrl+click (Cmd+click) | Open link |

Holding Shift lets you select text even when the program has mouse reporting on. If "Paste with right-click" is turned off in Settings, a plain right-click opens the terminal menu.

### When a session ends

When the remote side disconnects or the process exits, the tab stays open and shows the reason, then:

- **Return** closes the tab.
- **R** restarts the session in the same tab.
- **S** saves the terminal output to a file.

You can also restart from the tab context menu at any time.

### MultiExec

You can toggle MultiExec from the toolbar, **Tools ▸ MultiExec**, or the Tools sidebar panel. While it is on, keystrokes and pastes in the focused terminal are also sent to every other terminal tab that is connected. SFTP-only tabs are skipped. All terminals get an amber border, and the status bar shows `⚡ MultiExec ON`.

### Split view

The **Split** toolbar button cycles through single → 2 side by side → 2 stacked → 2×2 grid. The same layouts are in the **View** menu.

- Panes show terminal tabs in tab order, one page of 2 or 4 tabs at a time. The page shown is the one that contains the active tab.
- The active pane has a blue outline. Clicking a pane makes it active.
- Split view needs at least two terminal tabs. SFTP-only tabs always show alone.

### X11 forwarding

Enable "X11-Forwarding" in the SSH session. RustXterm gives the server a random MIT-MAGIC-COOKIE-1, checks it on every X11 channel (as OpenSSH does) and relays the channel to the local display set in **Settings ▸ SSH ▸ X11 display**.

- **Windows:** run an X server that listens on TCP port 6000 + display; the display defaults to `127.0.0.1:0.0`. Turn off its access control (for example VcXsrv with "Disable access control" / `-ac`): the connection is passed on without a cookie.
- **Linux:** leave the display empty to use `$DISPLAY`. `:0` or `unix:0` connect to the socket `/tmp/.X11-unix/X0`; `host:0` uses TCP.
- **macOS:** install and start XQuartz, then leave the display empty to use `$DISPLAY` (XQuartz's launchd socket), or enter `:0`.

On macOS and Linux, RustXterm replaces the cookie with the local display's real one from `xauth list` (XQuartz and Linux desktops include `xauth`), so the X server's access control can stay on. Without `xauth`, the connection is passed on without a cookie.

## Importing from MobaXterm

When it starts, RustXterm looks for `MobaXterm.ini` in these places, in order:

1. `%USERPROFILE%\Documents\MobaXterm\MobaXterm.ini`
2. `%APPDATA%\MobaXterm\MobaXterm.ini`
3. `C:\Program Files (x86)\Mobatek\MobaXterm\MobaXterm.ini`
4. `C:\Program Files\Mobatek\MobaXterm\MobaXterm.ini`

On macOS and Linux nothing is searched: copy `MobaXterm.ini` over and import it with the file picker. Windows paths such as `_MyDocuments_\key` become paths in your home folder (`~/Documents/key`).

If it finds one, the Home tab offers to import it. "Not now" hides the offer for good. You can import any file later from **Sessions ▸ Import sessions from MobaXterm…** or the Tools sidebar panel. Re-importing skips sessions that already exist (same folder, name and settings). Name clashes get a `(2)` suffix.

What is imported:

- **Bookmarks** from `[Bookmarks]` and `[Bookmarks_N]`, including the folder hierarchy (`SubRep`) and comments:
  - **SSH:** host, port, user, private key path, X11 forwarding, compression, remote command, and the SSH gateway's host, port and user. Path placeholders such as `_MyDocuments_`, `_ProfileDir_`, `_AppDataDir_`, `_Desktop_` and `_CurrentDrive_` are expanded.
  - **SFTP:** host, port, user.
  - **Telnet:** host, port.
  - **RDP:** host, port, user.
  - **VNC:** host, port.
  - **Serial:** COM port, baud rate.
  - **Local shell:** opens with the default shell.
  - **WSL:** opens the default distribution.
  - A per-bookmark font size, when it isn't MobaXterm's default.
- **Terminal colors** from `[Colors]`: the 8 normal and 8 bold/bright colors, plus foreground, background and cursor.
- **Font size** from `[Font]`.

What is **not** imported:

- Passwords. They stay in MobaXterm's own credential store.
- Gateway private keys, MobaSSHTunnel tunnels and font faces.
- Other session types (FTP, Mosh, Browser, …). They are listed as skipped in the import summary.

## Where data is stored

Everything lives in the user's configuration folder (`dirs::config_dir()`), or in the home folder if there is none. `RUSTXTERM_HOME` overrides it. To open it, use **Tools ▸ Open configuration folder**.

| Platform | Folder |
|---|---|
| Windows | `%APPDATA%\RustXterm` (roaming AppData) |
| macOS | `~/Library/Application Support/RustXterm` |
| Linux | `~/.config/RustXterm` (`$XDG_CONFIG_HOME`) |

| Path | Contents |
|---|---|
| `settings.toml` | All settings, plus UI state: sidebar width, recent sessions, sessions open at exit, the MobaXterm-import flag |
| `sessions.toml` | Saved sessions and folders (plain text, no passwords) |
| `known_hosts` | Host keys accepted by RustXterm, in OpenSSH format (**Tools ▸ Edit known hosts**) |
| `passwords.toml` | Saved passwords (sessions and gateways). Each key is `ssh:user@host:port`; each value is a base64 blob. On Windows it is DPAPI-encrypted, so only the same Windows user can decrypt it. On macOS and Linux it is AES-256-GCM-encrypted with a random key from the login keychain (macOS, item "RustXterm") or the Secret Service (Linux, "RustXterm saved passwords"). **Tools ▸ Forget saved passwords** clears them. |
| `secret.key` | macOS and Linux only, when no keyring is available: the encryption key, readable only by you (mode 0600) |
| `logs/` | Default folder for automatic session logs (`<session>_<YYYYmmdd_HHMMSS>.log`), configurable in Settings |
| `*.toml.bad` | Copy of a settings or sessions file that could not be parsed (defaults are used instead) |

Files are written atomically: written to `*.tmp` first, then renamed. Temporary `.rdp` files and local copies of remotely edited files go to RustXterm's temp folder (see [Temporary files](#temporary-files)).

## Architecture

| Module | Responsibility |
|---|---|
| `main.rs` | Entry point: starts the tokio runtime, loads settings, opens the eframe window |
| `app.rs` | `RustXtermApp`: menus, toolbar, tabs, sidebar, status bar, split view, modals, toasts, action queue, MultiExec broadcast |
| `session.rs` | Session model (`SessionKind`), `SessionStore` (`sessions.toml`), folders, quick-connect parser |
| `config.rs` | `Settings` (`settings.toml`) and color palettes |
| `mobaimport.rs` | `MobaXterm.ini` parser (bookmarks, colors, font size) |
| `secrets.rs` | Password store: DPAPI on Windows; AES-256-GCM with a key in the keychain (macOS) or Secret Service (Linux) |
| `launch.rs` | External RDP and VNC viewer launchers (per platform) |
| `sftp.rs` | SFTP browser widget, transfers, remote editing |
| `backend/mod.rs` | Shared `SessionStatus` / `ConnState`, "session stopped" footer, session header helpers |
| `backend/ssh.rs` | russh client: host keys, auth, shell, SFTP channel, tunnels, X11, gateway |
| `backend/monitor.rs` | Remote monitoring script and output parser |
| `backend/local.rs` | Local shells through `portable-pty` (ConPTY on Windows, a pseudo-terminal elsewhere) |
| `backend/telnet.rs` | Telnet option negotiation and I/O |
| `backend/serial.rs` | Serial ports (`serialport`) |
| `terminal/mod.rs` | `Terminal` wrapper around `alacritty_terminal::Term`, `Feeder`, `BackendCmd`, logging |
| `terminal/view.rs` | egui terminal widget: rendering, keyboard, mouse, selection, scrollbar, context menu |
| `terminal/input.rs` | Key, mouse-report and paste encoding |
| `terminal/boxdraw.rs` | Pixel-exact box-drawing, block and Powerline glyphs |
| `terminal/smooth.rs` | Cursor glide, blink fade and smooth-scroll math |
| `terminal/find.rs` | Find in terminal: regex search over screen + scrollback, find bar |
| `terminal/highlight.rs` | Keyword highlighting (error, warning, ok, ...) |
| `terminal/select.rs` | Word separators, URL spans, trailing-whitespace trimming |
| `dialogs/` | Session dialog and Settings dialog |
| `clipboard.rs`, `fonts.rs`, `theme.rs`, `icon.rs`, `util.rs` | Clipboard (`arboard`), font discovery, dark theme, generated app icon, helpers (data dir, runtime, atomic writes, WSL/Git Bash detection) |

**Threading model:**

- **UI thread (eframe/egui, immediate mode).** It owns all tabs. Each frame it reads session status, draws the UI and processes a queue of `Action`s (open, close, restart, paste, broadcast, …).
- **Tokio runtime.** One global multi-threaded runtime (`rustxterm-io`, 4 workers), started before the window. It runs SSH (shell, SFTP, tunnels, X11, monitoring), Telnet and SFTP transfers.
- **Standard threads:**
  - three per local shell (`pty-reader`, `pty-waiter`, `pty-writer`), because pseudo-terminal I/O is blocking
  - two per serial port (`serial-reader`, `serial-writer`)
  - one-off threads for WSL distribution detection and for watching remotely edited files

**Data flow:**

- **UI → backend:** a tokio unbounded channel of `BackendCmd` (`Input`, `Resize`, `Close`).
- **Backend → UI:** each backend writes output through a `Feeder`. The feeder locks the shared `alacritty_terminal` state, runs the VT parser, appends to the log file if logging is on, marks tab activity and requests a repaint.
- **Terminal replies** (device attributes, color queries, size reports) go back to the backend through the terminal's event listener.
- **Shared status:** connection state, the SFTP handle, monitoring stats and active tunnels are in `Arc<Mutex<SessionStatus>>`.
- **Restarts:** restarting a tab invalidates the old feeder, so a backend that is still shutting down can't write into the new session.

## Testing

```sh
cargo test
```

The suite runs on Windows, Linux and macOS; tests that need a particular platform are compiled only there. Unit tests cover:

- quick-connect parsing, session store round-trips and folder operations
- settings serialization and the xterm-256 palette
- the MobaXterm importer
- SSH helpers (X11 display parsing, `known_hosts` editing, `~` expansion)
- Telnet negotiation and the monitoring parser
- key, mouse and paste encoding
- keyboard shortcuts: chord parsing (incl. MobaXterm's spelling), defaults without conflicts, overrides, the matcher, AltGr, MobaXterm `[HotKeys]` import
- word-editing keys against real PowerShell, pwsh, cmd, WSL bash and Git Bash (Windows, `cargo test keys_e2e -- --ignored`)
- a real `/bin/sh` through the pseudo-terminal: output, `TERM`, window size, resize and exit codes (macOS, Linux)
- SFTP path helpers and utility functions
- the DPAPI round-trip (Windows) and the AES-GCM password encryption (macOS, Linux). `cargo test system_key_store -- --ignored` also stores the key in the real keychain or Secret Service.

### End-to-end tests

The end-to-end suite connects the real backends to local servers: `tools/test-sshd`
(SSH/SFTP, including legacy-algorithm modes) and Python's pyftpdlib / moto (FTP, FTPS, S3).
Set it up once, then run it:

```powershell
pwsh tools\setup-e2e.ps1          # Windows: builds tools/test-sshd, creates tools\.venv
```

```sh
sh tools/setup-e2e.sh             # macOS, Linux (uses uv when it is installed)
```

```sh
cargo test e2e -- --ignored
```

Everything runs in throwaway temp folders (with `RUSTXTERM_HOME` pointing there), so your
real settings, known hosts and passwords are never touched; the folders are removed
afterwards. `ssh-keygen` (OpenSSH's client tools) must be on `PATH`. To use another
Python, set `RUSTXTERM_FTP_PYTHON`. See `tools/test-sshd/README.md` to run the SSH test
server by hand.

### Continuous integration

`.github/workflows/ci.yml` builds and tests on Windows, Ubuntu and macOS, and runs the end-to-end suite on Ubuntu.

### Temporary files

RustXterm keeps remote files opened for editing and generated `.rdp` files in its temp
folder: `%TEMP%\RustXterm` on Windows, `$TMPDIR/RustXterm` on macOS (both per user) and
`~/.cache/RustXterm/temp` on Linux (where `/tmp` is shared by all users). Anything older
than three days is removed at startup.

## Contributing

Bug reports and pull requests are welcome at
[github.com/xenos1337/RustXterm](https://github.com/xenos1337/RustXterm). See
[CONTRIBUTING.md](CONTRIBUTING.md) for how to build, test and structure a change.

## License

Copyright (C) 2026 xenos.

RustXterm is free software: you can redistribute it and/or modify it under the terms of
the GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. See [LICENSE](LICENSE).

The bundled icons are adapted from [Lucide](https://lucide.dev) (ISC license, see
`assets/icons/*/LICENSE-lucide.txt`). RustXterm is not affiliated with Mobatek or
MobaXterm.
