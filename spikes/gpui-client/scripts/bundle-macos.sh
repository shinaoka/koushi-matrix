#!/bin/sh
# Wraps a built client in an application bundle, which macOS wants before it
# shows notification banners or returns from the browser, and signs it for this
# machine only.
#
#   bundle-macos.sh [BINARY] [OUT.app]
#   open -n OUT.app --args --data-dir DIR
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin=${1:-$here/../target/release/koushi-gpui-client}
out=${2:-$here/../target/Koushi GPUI.app}
icon=$here/../../../apps/desktop/src-tauri/icons/icon.icns
case $out in *.app) ;; *) echo "the bundle must end in .app" >&2; exit 2 ;; esac
rm -rf "$out"
mkdir -p "$out/Contents/MacOS" "$out/Contents/Resources"
cp "$bin" "$out/Contents/MacOS/koushi-gpui-client"
cp "$icon" "$out/Contents/Resources/icon.icns"
cat > "$out/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>invalid.example.koushi-gpui-experiment</string>
  <key>CFBundleName</key><string>Koushi GPUI</string>
  <key>CFBundleExecutable</key><string>koushi-gpui-client</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.0.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>Koushi GPUI sign-in</string>
    <key>CFBundleURLSchemes</key><array><string>com.github.shinaoka.koushi-gpui</string></array>
  </dict></array>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$out"
echo "$out"
