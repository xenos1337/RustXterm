#!/bin/sh
# Wrap target/release/RustXterm.app (from bundle.sh) in a disk image with an
# Applications shortcut, so it installs by dragging. Usage: dmg.sh <output.dmg>
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:?usage: dmg.sh <output.dmg>}
app="$root/target/release/RustXterm.app"
[ -d "$app" ] || { echo "Build the app first: sh packaging/macos/bundle.sh" >&2; exit 1; }

staging=$(mktemp -d)
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
mkdir -p "$(dirname "$out")"
hdiutil create -volname RustXterm -srcfolder "$staging" -ov -format UDZO "$out" >/dev/null
rm -rf "$staging"
echo "Built $out"
