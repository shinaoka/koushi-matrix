#!/usr/bin/env bash
# Exercise dpkg and rpm file replacement without running either client,
# configuring packages, or touching the host package database. Run under
# fakeroot.
set -euo pipefail
stable=${1:?released deb}
beta=${2:?native deb}
stable_rpm=${3:-}
beta_rpm=${4:-}
if [[ -n $stable_rpm || -n $beta_rpm ]]; then
  [[ -n $stable_rpm && -n $beta_rpm ]] || {
    echo "usage: $0 STABLE_DEB BETA_DEB [STABLE_RPM BETA_RPM]" >&2
    exit 2
  }
fi
echo "09053687088e294e1f420d1d5cb0ba56d1a17093a1387a78efc3fc1df8c0cde8  $stable" | sha256sum -c -
dpkg --compare-versions "$(dpkg-deb -f "$beta" Version)" gt 0.42.6
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/root"
for package in "$stable" "$beta" "$stable"; do
  dpkg --root="$tmp/root" --unpack "$package"
  installed=$(dpkg-query --admindir="$tmp/root/var/lib/dpkg" -W -f='${Version}' koushi)
  [[ $installed == "$(dpkg-deb -f "$package" Version)" ]]
  expected=$(mktemp -d "$tmp/expected.XXXXXX")
  dpkg-deb -x "$package" "$expected"
  diff -r "$expected/usr" "$tmp/root/usr"
done

if [[ -n $stable_rpm ]]; then
  echo "30dd53a362382790520e43f7790b27ef591267dc2f94158a803203b7c19d4600  $stable_rpm" | sha256sum -c -
  [[ $(rpm -qp --qf '%{NAME}' "$stable_rpm") == koushi ]]
  [[ $(rpm -qp --qf '%{NAME}' "$beta_rpm") == koushi ]]
  beta_version=$(rpm -qp --qf '%{VERSION}' "$beta_rpm")
  [[ $(rpm --eval "%{lua: print(rpm.vercmp('${beta_version}', '0.42.6'))}") == 1 ]]
  # rpm --root chroots, which fakeroot cannot emulate; relocate the install instead.
  rpm_root="$tmp/rpm-root"
  rpm_db="$rpm_root/var/lib/rpm"
  mkdir -p "$rpm_db"
  rpm --dbpath="$rpm_db" --initdb
  for package in "$stable_rpm" "$beta_rpm" "$stable_rpm"; do
    rpm --dbpath="$rpm_db" --relocate "/=$rpm_root" --badreloc \
      --nodeps --noscripts --oldpackage -U "$package" >/dev/null
    installed=$(rpm --dbpath="$rpm_db" -q --qf '%{VERSION}-%{RELEASE}' koushi)
    [[ $installed == "$(rpm -qp --qf '%{VERSION}-%{RELEASE}' "$package")" ]]
    expected=$(rpm -qp --qf '[%{FILEMODES:perms} %{FILENAMES}\n]' "$package" |
      awk '$1 !~ /^d/ { sub(/^\//, "", $2); print $2 }' | LC_ALL=C sort)
    actual=$(cd "$rpm_root" && find usr \( -type f -o -type l \) | LC_ALL=C sort)
    [[ $actual == "$expected" ]]
    rpm --dbpath="$rpm_db" -V --nodeps koushi
  done
fi
