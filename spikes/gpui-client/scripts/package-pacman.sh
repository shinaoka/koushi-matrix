#!/usr/bin/env bash
# Run unprivileged in Arch base-devel. Use the local archive even before the
# GitHub release exists, and let makepkg check the same digest an AUR user gets.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
version=${1:?native version}
assets=$(realpath "${2:?assets directory}")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+-[a-zA-Z][a-zA-Z0-9.]*$ ]]
archive=Koushi-linux-x64-pacman.tar.gz
(cd "$assets" && sha256sum -c "$archive.sha256")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
digest=$(sha512sum "$assets/$archive")
sed -e "s/@VERSION@/$version/g" -e "s/@SHA512@/${digest%% *}/" "$here/PKGBUILD.in" > PKGBUILD
ln -s "$assets/$archive" "Koushi_${version}_x86_64.tar.gz"
makepkg --printsrcinfo > .SRCINFO
# No dependency installation in the builder. Dependencies remain on the package.
makepkg --nodeps --noconfirm
pkg=$(makepkg --packagelist)
[[ $pkg == */koushi-matrix-bin-*-1-x86_64.pkg.tar.zst ]]
[[ $(vercmp "${version/-/}" "${version%%-*}") == -1 ]]
mkdir unpacked
bsdtar -xf "$pkg" -C unpacked
grep -Fxq 'pkgname = koushi-matrix-bin' unpacked/.PKGINFO
grep -Fxq "pkgver = ${version/-/}-1" unpacked/.PKGINFO
grep -Fxq 'provides = koushi-desktop' unpacked/.PKGINFO
grep -Fxq 'conflict = koushi-matrix' unpacked/.PKGINFO
diff -r src/data/usr unpacked/usr
cp PKGBUILD "$assets/Koushi-linux-x64.PKGBUILD"
cp .SRCINFO "$assets/Koushi-linux-x64.SRCINFO"
cp "$pkg" "$assets/"
cd "$assets"
for file in Koushi-linux-x64.{PKGBUILD,SRCINFO} "${pkg##*/}"; do
  sha256sum "$file" > "$file.sha256"
done
