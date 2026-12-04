#!/usr/bin/env bash
# mksnap.sh <commit> <dest>: history-free snapshot of <commit> with the SDK inlined.
set -euo pipefail
REPO=${KOUSHI_REPO:?set KOUSHI_REPO to a koushi-matrix checkout}
c=$1; d=$2
rm -rf "$d"; mkdir -p "$d"
git -C "$REPO" archive "$c" | tar -x -C "$d"
sdk=$(git -C "$REPO" ls-tree "$c" vendor/matrix-rust-sdk | awk '{print $3}')
mkdir -p "$d/vendor/matrix-rust-sdk"
git -C "$REPO/vendor/matrix-rust-sdk" archive "$sdk" | tar -x -C "$d/vendor/matrix-rust-sdk"
cd "$d"
git init -q -b main
git -c user.name=snap -c user.email=snap@localhost add -A
git -c user.name=snap -c user.email=snap@localhost commit -q -m snapshot
echo "$d $(git rev-parse --short HEAD)"
