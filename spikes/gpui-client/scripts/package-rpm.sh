#!/usr/bin/env bash
# Build the unsigned x86_64 RPM from the staged application tree. The package
# keeps the Tauri client's RPM name (koushi) and file layout so it upgrades the
# released package in place.
set -euo pipefail
app=$(realpath "${1:?staged app directory}")
version=${2:?native version}
out=${3:?output directory}
[[ $(uname -m) == x86_64 ]]
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z][A-Za-z0-9.-]*)?$ ]]
# RPM has no SemVer hyphen: 0.43.0-beta.5 becomes 0.43.0~beta.5, which sorts
# after 0.42.6 and before 0.43.0.
rpm_version=${version%%-*}
if [[ $version == *-* ]]; then
  rpm_version+="~${version#*-}"
fi
rpm_version=${rpm_version//-/.}
command -v rpmbuild >/dev/null || {
  echo "package-rpm.sh: rpmbuild is required (install the rpm package)" >&2
  exit 1
}
mkdir -p "$out"
out=$(realpath "$out")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
top=$tmp/top
mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
cat > "$tmp/koushi.spec" <<SPEC
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
Name: koushi
Version: ${rpm_version}
Release: 1
Summary: Koushi — a Matrix desktop client.
License: MIT OR Apache-2.0
URL: https://github.com/shinaoka/koushi-matrix
BuildArch: x86_64
AutoReqProv: yes
Requires: xdg-utils
# Loaded through the desktop integration rather than DT_NEEDED.
Requires: libvulkan.so.1()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libX11-xcb.so.1()(64bit)
Recommends: gnome-keyring
Recommends: xdg-desktop-portal
%description
Koushi is a Matrix desktop client used to validate Matrix Rust SDK desktop integration, encrypted local stores, search, and Element-like desktop workflows.
%install
mkdir -p %{buildroot}
cp -a "${app}/usr" %{buildroot}/
%files
/usr/bin/koushi-desktop
/usr/bin/koushi-mcp
/usr/bin/koushi
/usr/share/applications/Koushi.desktop
/usr/share/icons/hicolor/32x32/apps/koushi-desktop.png
/usr/share/icons/hicolor/128x128/apps/koushi-desktop.png
/usr/share/icons/hicolor/256x256@2/apps/koushi-desktop.png
/usr/share/icons/hicolor/512x512/apps/koushi-desktop.png
SPEC
if ! rpmbuild --define "_topdir $top" -bb "$tmp/koushi.spec" >"$tmp/rpmbuild.log" 2>&1; then
  cat "$tmp/rpmbuild.log" >&2
  exit 1
fi
mapfile -t rpms < <(find "$top/RPMS" -maxdepth 2 -name '*.rpm' -print)
[[ ${#rpms[@]} == 1 ]]
install -m 644 "${rpms[0]}" "$out/Koushi-linux-x64.rpm"
(cd "$out" && sha256sum Koushi-linux-x64.rpm > Koushi-linux-x64.rpm.sha256)
