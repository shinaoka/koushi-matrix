#!/bin/bash
# Makes what a Mac release consists of, from built programs:
#
#   release-macos.sh [--dry-run] VERSION HELPERS BINARY OUTDIR
#
#   Koushi-macos-arm64.dmg           for a first installation
#   Koushi-macos-arm64.app.tar.gz    for the updater, with its signature (.sig)
#   and a .sha256 of each
#
# Wants SIGN_IDENTITY, APPLE_API_KEY, APPLE_API_KEY_PATH and APPLE_API_ISSUER
# (Developer ID signature and notarization), and TAURI_SIGNING_PRIVATE_KEY with
# its password for the updater. --dry-run does without Apple: it signs for this
# machine only and leaves the checks out that need a ticket.
set -euo pipefail
dry=
if [[ "${1:-}" == --dry-run ]]; then dry=1; shift; fi
[[ $# -eq 4 ]] || { echo "usage: $0 [--dry-run] VERSION HELPERS BINARY OUTDIR" >&2; exit 2; }
version=$1 helpers=$2 binary=$3 outdir=$4
here=$(cd "$(dirname "$0")" && pwd)
desktop=$here/../../../apps/desktop
if [[ -n "$dry" ]]; then
  unset SIGN_IDENTITY
else
  : "${SIGN_IDENTITY:?}" "${APPLE_API_KEY:?}" "${APPLE_API_KEY_PATH:?}" "${APPLE_API_ISSUER:?}"
fi
: "${TAURI_SIGNING_PRIVATE_KEY:?}"

work=$(mktemp -d "${TMPDIR:-/tmp}/koushi-release.XXXXXX")
mounted=
cleanup() {
  [[ -z "$mounted" ]] || hdiutil detach "$work/mount" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "release-macos: $1" >&2; exit 1; }

# Only what every Mac has may be needed to start, on the oldest system named in
# the bundle.
for program in "$binary" "$helpers/koushi-mcp" "$helpers/koushi"; do
  [[ "$(lipo -archs "$program")" == arm64 ]] || fail "$program is not for arm64 alone"
  others=$(otool -L "$program" | tail -n +2 | awk '{print $1}' | grep -v '^/usr/lib/\|^/System/Library/' || true)
  [[ -z "$others" ]] || fail "$program needs $others"
  minimum=$(otool -l "$program" | awk '/LC_BUILD_VERSION/ {found=1} found && /minos/ {print $2; exit}')
  [[ "${minimum%%.*}" -le 12 ]] || fail "$program needs macOS $minimum"
done

# Apple's lookup of a ticket can fail for a while after the ticket was granted.
# Only that is tried again; the last answer decides.
ticket() {
  local delay
  for delay in 15 30 60 120 120; do
    xcrun stapler "$@" && return 0
    echo "stapler $1 failed; again in ${delay}s" >&2
    sleep "$delay"
  done
  xcrun stapler "$@"
}
notarize() {
  xcrun notarytool submit "$1" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" \
    --issuer "$APPLE_API_ISSUER" --wait
}
check_app() {
  codesign --verify --deep --strict --verbose=2 "$1"
  [[ "$(plutil -extract CFBundleShortVersionString raw -o - "$1/Contents/Info.plist")" == "$version" ]] \
    || fail "wrong version in $1"
  for program in koushi-desktop koushi-mcp koushi; do
    [[ -x "$1/Contents/MacOS/$program" ]] || fail "$program is missing in $1"
  done
  [[ -n "$dry" ]] && return
  # How the Tauri client starts it after an update: it understands the call, and
  # fails only since there is nothing to open. No data is touched.
  local code=0
  "$1/Contents/MacOS/koushi-desktop" --koushi-relaunch-helper 999999 /nonexistent.app || code=$?
  [[ $code == 1 ]] || fail "$1 does not take over from the Tauri client"
  ticket validate "$1"
  spctl --assess --type execute --verbose=4 "$1"
}

app=$work/image/Koushi.app
mkdir -p "$work/image" "$work/mount" "$work/unpacked" "$outdir"
sh "$here/bundle-macos.sh" --official "$version" "$helpers" "$binary" "$app" >/dev/null
if [[ -z "$dry" ]]; then
  ditto -c -k --keepParent "$app" "$work/app.zip"
  notarize "$work/app.zip"
  ticket staple "$app"
fi
check_app "$app"

archive=$outdir/Koushi-macos-arm64.app.tar.gz
# No AppleDouble files: the updater would not know them.
COPYFILE_DISABLE=1 tar --no-xattrs -czf "$archive" -C "$work/image" Koushi.app
tar -xzf "$archive" -C "$work/unpacked"
check_app "$work/unpacked/Koushi.app"
rm -f "$archive.sig"
npm --prefix "$desktop" exec -- tauri signer sign "$(cd "$outdir" && pwd)/${archive##*/}" >/dev/null
[[ -s "$archive.sig" ]] || fail "the archive for the updater has no signature"

dmg=$outdir/Koushi-macos-arm64.dmg
ln -s /Applications "$work/image/Applications"
hdiutil create -volname Koushi -srcfolder "$work/image" -fs HFS+ -format UDZO -ov -quiet "$dmg"
if [[ -z "$dry" ]]; then
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$dmg"
  notarize "$dmg"
  ticket staple "$dmg"
  codesign --verify --verbose=2 "$dmg"
  ticket validate "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose=4 "$dmg"
fi
hdiutil attach "$dmg" -nobrowse -readonly -quiet -mountpoint "$work/mount"
mounted=1
check_app "$work/mount/Koushi.app"

cd "$outdir"
for asset in Koushi-macos-arm64.dmg Koushi-macos-arm64.app.tar.gz; do
  shasum -a 256 "$asset" > "$asset.sha256"
done
ls -l
