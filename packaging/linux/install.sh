#!/bin/sh
# Install RustXterm for the current user: builds the release binary and puts it
# in ~/.local/bin, with a desktop entry and icon so it shows up in the
# application menu. Re-run it to update; `--uninstall` removes it again.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
bin="$HOME/.local/bin/rustxterm"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
desktop="$data/applications/rustxterm.desktop"
icon="$data/icons/hicolor/256x256/apps/rustxterm.png"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin" "$desktop" "$icon"
    echo "Removed RustXterm (settings in ~/.config/RustXterm are kept)."
    exit 0
fi

cargo build --release --manifest-path "$root/Cargo.toml"
install -Dm755 "$root/target/release/rustxterm" "$bin"
install -Dm644 "$root/assets/rustxterm.png" "$icon"
mkdir -p "$(dirname "$desktop")"
sed "s|^Exec=.*|Exec=$bin|" "$root/packaging/linux/rustxterm.desktop" >"$desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q "$data/icons/hicolor" 2>/dev/null || true
echo "Installed $bin and a desktop entry."
