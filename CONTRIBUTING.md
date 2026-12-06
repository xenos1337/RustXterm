# Contributing to RustXterm

Thanks for helping. This page covers building, testing and how the code is laid out.

## Build and run

You need a stable Rust toolchain (Rust 1.96 or newer).

```sh
cargo run            # debug build
cargo build --release
```

Platform prerequisites (a C compiler on Linux, Build Tools on Windows, the Xcode
Command Line Tools on macOS) are listed in README.md.

## Tests

```sh
cargo test                 # unit tests (fast, no network)
cargo clippy --all-targets # must be warning-free
```

The end-to-end suite connects the real backends to local test servers. Set it up once:

```sh
pwsh tools/setup-e2e.ps1   # Windows
sh tools/setup-e2e.sh      # macOS, Linux
cargo test e2e -- --ignored
```

It never touches your real settings, known hosts or saved passwords (`RUSTXTERM_HOME`
points at a throwaway folder). CI runs the unit tests on Windows, Linux and macOS and the
end-to-end suite on Linux.

To run the app against an isolated data folder (handy while testing UI changes):

```sh
RUSTXTERM_HOME=/tmp/rx-test cargo run          # macOS, Linux
$env:RUSTXTERM_HOME="$env:TEMP\rx-test"; cargo run   # PowerShell
```

## Code layout

| Path | What lives there |
|---|---|
| `src/app.rs`, `src/app/` | The main window: tabs, sidebar, top bar, workspace, dialogs plumbing |
| `src/backend/` | Session backends (local shells, SSH, Telnet, serial, FTP/S3/local file sessions) |
| `src/terminal/` | Terminal emulation widget on top of `alacritty_terminal` |
| `src/fs/`, `src/filebrowser/` | The `RemoteFs` filesystems and the file browser UI |
| `src/dialogs/` | Session and Settings editors, modals and question popups |
| `src/theme.rs`, `src/ui_kit.rs`, `src/motion.rs` | Design tokens, themed controls, animations |
| `src/keybinds.rs` | Configurable shortcuts and their defaults |
| `tools/test-sshd/` | The SSH/SFTP server the end-to-end tests run against |
| `packaging/` | Linux install script and desktop file, macOS `.app` bundler |

Each module starts with a `//!` comment describing what it does; start there.
`DESIGN.md` describes the look and the motion rules every UI change follows.

## Conventions

- Keep changes small and focused; match the style of the surrounding code.
- UI code queues an `Action` instead of changing app state mid-frame.
- Use the theme token functions (`theme::TEXT()`, ...) and `ui_kit` controls, never raw
  colors or default egui widgets.
- Animations go through `motion.rs` (one ease-in-out curve, subtle, no idle repaints).
- Backends must never block the UI thread; they run on the shared tokio runtime.
- Add a test for new logic (parsers, protocol handling, key encoding, ...).
- Never break a saved user's settings or sessions: bump `SETTINGS_VERSION` and migrate.

## Releasing

Releases are automatic. Bump `version` in `Cargo.toml` (run `cargo build` so `Cargo.lock`
follows) and merge or push it to `main`. Once every CI job passes, CI tags the commit
`vX.Y.Z` and publishes a GitHub release with the Windows, Linux and macOS builds and notes
generated from the merged pull requests. Pushes that don't change the version don't release.

## Reporting bugs

Open an issue with your OS and version, the session type, what you expected and what
happened. For connection problems, the text the terminal printed while connecting helps
(remove host names and user names you'd rather not share).

## License

By contributing you agree that your contribution is licensed under the GPL-3.0-or-later,
the same license as the rest of RustXterm.
