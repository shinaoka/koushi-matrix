#!/usr/bin/env bash
# Exercise dpkg's file replacement without running either client, configuring
# packages, or touching the host package database. Run under fakeroot.
set -euo pipefail
stable=${1:?released deb}
beta=${2:?native deb}
echo "2050ab9fa965069bebe52816dbb8695c19e5b0aed0aab2763abb105be09bedcf  $stable" | sha256sum -c -
dpkg --compare-versions "$(dpkg-deb -f "$beta" Version)" gt 0.42.5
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
