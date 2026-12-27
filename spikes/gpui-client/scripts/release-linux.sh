#!/usr/bin/env bash
# Unsigned Linux x64 packages from the official build.
# Ubuntu: release-linux.sh BIN_DIR APPIMAGE_RUNTIME OUT
# Arch:   release-linux.sh --pacman-only BIN_DIR OUT
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$here/../../..
if [[ ${1:-} == --pacman-only ]]; then
  bin=$(realpath "${2:?release directory}")
  runtime=
else
  bin=$(realpath "${1:?release directory}")
  runtime=$(realpath "${2:?AppImage runtime}")
  echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $runtime" | sha256sum -c -
fi
out=${3:?new assets directory}
[[ $(uname -m) == x86_64 ]]
version_info=$(node "$root/scripts/native-release.mjs" version)
version=${version_info%%$'\n'*}
version=${version#version=}
mkdir "$out"
out=$(realpath "$out")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"

install -Dm755 "$bin/koushi-gpui-client" app/usr/bin/koushi-desktop
install -m755 "$bin/koushi-mcp" "$bin/koushi" app/usr/bin/
for program in app/usr/bin/*; do
  readelf -h "$program" | grep -q 'Advanced Micro Devices X86-64'
done
icons=$root/apps/desktop/src-tauri/icons
for size in 32x32 128x128 256x256@2 512x512; do
  file=$size
  if [[ $size == 256x256@2 ]]; then file=128x128@2x; fi
  if [[ $size == 512x512 ]]; then file=icon; fi
  install -Dm644 "$icons/$file.png" "app/usr/share/icons/hicolor/$size/apps/koushi-desktop.png"
done
mkdir -p app/usr/share/applications
cat > app/usr/share/applications/Koushi.desktop <<'ENTRY'
[Desktop Entry]
Categories=Network;
Comment=Koushi — a Matrix desktop client.
Exec=koushi-desktop %U
StartupWMClass=koushi-desktop
Icon=koushi-desktop
Name=Koushi
Terminal=false
Type=Application
MimeType=x-scheme-handler/com.github.shinaoka.koushi-matrix;x-scheme-handler/koushi-desktop;
ENTRY

# Keep the shipped pacman archive layout. Only this package opts out of
# application-managed updates via the distribution marker.
mkdir data
cp -al app/usr data/
install -Dm644 "$root/apps/desktop/src-tauri/packaging/package-managed" \
  data/usr/share/koushi-desktop/package-managed
archive=Koushi-linux-x64-pacman.tar.gz
tar --owner=0 --group=0 -czf "$out/$archive" data
(cd "$out" && sha256sum "$archive" > "$archive.sha256")
if [[ -z $runtime ]]; then
  "$here/package-pacman.sh" "$version" "$out"
  exit 0
fi

# Derive versioned library requirements from all three ELF files. Include
# desktop services and libraries loaded at runtime separately.
mkdir debian app/DEBIAN
cat > debian/control <<'CONTROL'
Source: koushi
Section: net
Priority: optional
Maintainer: Koushi contributors

Package: koushi
Architecture: amd64
Description: Koushi Matrix desktop client
CONTROL
libs=$(dpkg-shlibdeps -O app/usr/bin/*)
[[ $libs == shlibs:Depends=* ]]
cat > app/DEBIAN/control <<CONTROL
Package: koushi
Version: ${version/-/\~}
Architecture: amd64
Maintainer: Koushi contributors
Depends: ${libs#shlibs:Depends=}, xdg-utils, libvulkan1, libwayland-client0, libxkbcommon-x11-0, libx11-xcb1
Recommends: gnome-keyring, xdg-desktop-portal
Description: Koushi Matrix desktop client
CONTROL
deb=Koushi-linux-x64.deb
dpkg-deb --root-owner-group --build app "$out/$deb"
mv app/DEBIAN debian/binary
"$here/package-rpm.sh" "$tmp/app" "$version" "$out"

# Type 2 AppImage. Keep the helpers beside the executable in both formats.
ln -s usr/bin/koushi-desktop app/AppRun
ln -s usr/share/applications/Koushi.desktop app/Koushi.desktop
ln -s usr/share/icons/hicolor/512x512/apps/koushi-desktop.png app/koushi-desktop.png
ln -s koushi-desktop.png app/.DirIcon
image=Koushi-linux-x64.AppImage
mksquashfs app payload -noappend -all-root -no-progress -comp zstd
cat "$runtime" payload > "$out/$image"
chmod 755 "$out/$image"
cd "$out"
for asset in "$deb" "$image"; do
  sha256sum "$asset" > "$asset.sha256"
done
"$here/verify-linux.sh" "$version" "$bin" "$out"
