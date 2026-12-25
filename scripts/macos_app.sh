#!/usr/bin/env bash
# Make the macOS app bundle rsvsim-vision.app around a built rsvsim-vision
# binary, with the indigo icon (assets/icons/rsvsim-vision.icns). The release
# workflow runs it; locally:
#
#   cargo build --release -p rsvsim-vision
#   bash scripts/macos_app.sh target/release/rsvsim-vision dist
#
# Then drag dist/rsvsim-vision.app to Applications (`rsvsim vision` finds it
# there, or next to rsvsim). Opened from Finder it asks for a waveform file.
# The bundle is signed ad hoc (no Apple Developer ID): a downloaded copy
# needs right-click > Open the first time, or
# `xattr -dr com.apple.quarantine rsvsim-vision.app`.
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: $0 path/to/rsvsim-vision out-dir" >&2; exit 2; }
bin="$1"
out="$2"
root="$(cd "$(dirname "$0")/.." && pwd)"
[ -f "$bin" ] || { echo "not found: $bin" >&2; exit 1; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
app="$out/rsvsim-vision.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/rsvsim-vision"
cp "$root/assets/icons/rsvsim-vision.icns" "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>rsvsim vision</string>
  <key>CFBundleDisplayName</key><string>rsvsim vision</string>
  <key>CFBundleIdentifier</key><string>org.rsvsim.vision</string>
  <key>CFBundleExecutable</key><string>rsvsim-vision</string>
  <key>CFBundleIconFile</key><string>rsvsim-vision</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>MPL-2.0</string>
</dict>
</plist>
EOF
if command -v plutil > /dev/null; then plutil -lint -s "$app/Contents/Info.plist"; fi
# ad-hoc signature over the whole bundle (Apple silicon needs a signature;
# the linker's covers only the bare binary)
if command -v codesign > /dev/null; then
  codesign --force --sign - "$app"
fi
echo "made $app ($version)"
