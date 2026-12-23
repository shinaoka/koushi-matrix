#!/bin/sh
# Wraps a built client in an application bundle, which macOS wants before it
# shows notification banners or returns from the browser.
#
#   bundle-macos.sh [BINARY] [OUT.app]            a trial, signed for this machine
#   bundle-macos.sh --official VERSION HELPERS BINARY OUT.app
#
# The official one takes the place of the Tauri client: its identifier, its
# links, and the programs for assistants (koushi-mcp and koushi, from the folder
# HELPERS). SIGN_IDENTITY names its signature; without one it is signed for this
# machine. Never open it on a computer whose Koushi data is in use.
#
#   open -n OUT.app --args --data-dir DIR
set -eu
here=$(cd "$(dirname "$0")" && pwd)
icons=$here/../../../apps/desktop/src-tauri/icons
if [ "${1:-}" = --official ]; then
  [ $# -eq 5 ] || { echo "usage: $0 --official VERSION HELPERS BINARY OUT.app" >&2; exit 2; }
  version=$2 helpers=$3 bin=$4 out=$5
  # The Tauri client, updated to this one, starts it by the old program's name.
  program=koushi-desktop
  id=chat.koushi.desktop name=Koushi system=12.0
  schemes='<string>com.github.shinaoka.koushi-matrix</string><string>koushi-desktop</string>'
else
  version=0.0.0 helpers= bin=${1:-$here/../target/release/koushi-gpui-client}
  out=${2:-$here/../target/Koushi GPUI.app}
  program=koushi-gpui-client
  id=invalid.example.koushi-gpui-experiment name='Koushi GPUI' system=13.0
  schemes='<string>com.github.shinaoka.koushi-gpui</string>'
fi
case $out in *.app) ;; *) echo "the bundle must end in .app" >&2; exit 2 ;; esac
rm -rf "$out"
mkdir -p "$out/Contents/MacOS" "$out/Contents/Resources"
cp "$bin" "$out/Contents/MacOS/$program"
for helper in ${helpers:+koushi-mcp koushi}; do
  cp "$helpers/$helper" "$out/Contents/MacOS/$helper"
done
cp "$icons/icon.icns" "$out/Contents/Resources/icon.icns"
cat > "$out/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$id</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundleDisplayName</key><string>$name</string>
  <key>CFBundleExecutable</key><string>$program</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>$name sign-in</string>
    <key>CFBundleURLSchemes</key><array>$schemes</array>
  </dict></array>
  <key>LSApplicationCategoryType</key><string>public.app-category.social-networking</string>
  <key>LSMinimumSystemVersion</key><string>$system</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Copyright 2026 Koushi contributors</string>
</dict>
</plist>
PLIST
plutil -lint -s "$out/Contents/Info.plist"
sign() {
  if [ -n "${SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$1"
  else
    codesign --force --options runtime --sign - "$1"
  fi
}
# What is inside comes first: the outer signature covers it.
for helper in ${helpers:+koushi-mcp koushi}; do sign "$out/Contents/MacOS/$helper"; done
if [ -n "$helpers" ]; then sign "$out"; else codesign --force --sign - "$out"; fi
echo "$out"
