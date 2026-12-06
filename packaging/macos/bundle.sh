#!/bin/sh
# Build RustXterm.app in target/release (run on a Mac with the Xcode Command
# Line Tools). `--universal` builds one binary for Apple silicon and Intel.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
app=target/release/RustXterm.app
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)

if [ "${1:-}" = "--universal" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --target aarch64-apple-darwin
    cargo build --release --target x86_64-apple-darwin
    binary=$(mktemp -d)/rustxterm
    lipo -create -output "$binary" \
        target/aarch64-apple-darwin/release/rustxterm target/x86_64-apple-darwin/release/rustxterm
else
    cargo build --release
    binary=target/release/rustxterm
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/rustxterm"

# The icon at every size iconutil expects.
iconset="$(mktemp -d)/rustxterm.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/rustxterm.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" assets/rustxterm.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/rustxterm.icns"

cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>RustXterm</string>
    <key>CFBundleDisplayName</key>
    <string>RustXterm</string>
    <key>CFBundleIdentifier</key>
    <string>dev.rustxterm.RustXterm</string>
    <key>CFBundleExecutable</key>
    <string>rustxterm</string>
    <key>CFBundleIconFile</key>
    <string>rustxterm</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

# Ad-hoc signature: required to run on Apple silicon (not a Developer ID).
codesign --force --deep --sign - "$app" >/dev/null 2>&1 || true
echo "Built $app"
