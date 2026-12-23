#!/usr/bin/env bash
# Check both packages without launching a client against the runner's profile.
set -euo pipefail
version=${1:?version} binaries=$(realpath "${2:?release directory}")
assets=$(realpath "${3:?assets directory}")
cd "$assets"
deb=Koushi-linux-x64.deb
image=Koushi-linux-x64.AppImage
sha256sum --check "$deb.sha256" "$image.sha256"
[[ $(dpkg-deb -f "$deb" Package) == koushi ]]
[[ $(dpkg-deb -f "$deb" Architecture) == amd64 ]]
[[ $(dpkg-deb -f "$deb" Version) == "${version/-/\~}" ]]
depends=$(dpkg-deb -f "$deb" Depends)
[[ $depends == *libc6* && $depends != *webkit* ]]

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
dpkg-deb -x "$deb" "$tmp/deb"
cd "$tmp"
"$assets/$image" --appimage-extract >/dev/null
[[ -x squashfs-root/AppRun && squashfs-root/AppRun -ef squashfs-root/usr/bin/koushi-desktop ]]
[[ squashfs-root/Koushi.desktop -ef squashfs-root/usr/share/applications/Koushi.desktop ]]
[[ -s squashfs-root/koushi-desktop.png ]]
diff -r deb/usr squashfs-root/usr
for name in koushi-desktop koushi-mcp koushi; do
  source=$name
  if [[ $name == koushi-desktop ]]; then source=koushi-gpui-client; fi
  for tree in deb squashfs-root; do
    [[ -x $tree/usr/bin/$name ]]
    cmp "$binaries/$source" "$tree/usr/bin/$name"
  done
done
entry=deb/usr/share/applications/Koushi.desktop
desktop-file-validate "$entry"
grep -Fxq 'Exec=koushi-desktop %U' "$entry"
grep -Fxq 'Icon=koushi-desktop' "$entry"
grep -Fxq 'MimeType=x-scheme-handler/com.github.shinaoka.koushi-matrix;x-scheme-handler/koushi-desktop;' "$entry"

# Only the pacman payload carries the distribution update opt-out.
archive=Koushi-linux-x64-pacman.tar.gz
(cd "$assets" && sha256sum -c "$archive.sha256")
tar -xzf "$assets/$archive"
marker=usr/share/koushi-desktop/package-managed
[[ ! -e deb/$marker && -f data/$marker && ! -s data/$marker ]]
install -Dm644 /dev/null "deb/$marker"
diff -r deb data
