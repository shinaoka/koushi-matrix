#!/usr/bin/env bash
# Installs Ubuntu archive packages on GitHub-hosted Linux runners.
#
# GitHub's ubuntu-latest images preinstall Microsoft's third-party APT repo
# (`packages.microsoft.com`), which intermittently answers `apt-get update`
# with `403 Forbidden` (exit 100) even though Koushi installs only stock Ubuntu
# packages. Drop any unused Microsoft source files before refreshing APT, and
# configure acquire timeouts and retries so transient mirror glitches recover.
set -euo pipefail

usage() {
  echo "Usage: $0 [--update-only | <package> [<package>...]]" >&2
  exit 2
}

update_only=false
if [[ $# -eq 0 ]]; then
  usage
elif [[ "$1" == "--update-only" ]]; then
  if [[ $# -ne 1 ]]; then
    usage
  fi
  update_only=true
fi

APT_SOURCES_DIR="${KOUSHI_CI_APT_SOURCES_DIR:-/etc/apt/sources.list.d}"
APT_GET="${KOUSHI_CI_APT_GET:-apt-get}"
SUDO="${KOUSHI_CI_SUDO-sudo}"

run_priv() {
  if [[ -n "$SUDO" ]]; then
    "$SUDO" "$@"
  else
    "$@"
  fi
}

if [[ -d "$APT_SOURCES_DIR" ]]; then
  shopt -s nullglob
  for file in "$APT_SOURCES_DIR"/*; do
    [[ -f "$file" ]] || continue
    if run_priv grep -qF 'packages.microsoft.com' "$file"; then
      echo "Removing unused Microsoft APT source: $file"
      run_priv rm -f "$file"
    fi
  done
  shopt -u nullglob
fi

APT_OPTS=(
  -o Acquire::http::Timeout=20
  -o Acquire::https::Timeout=20
  -o Acquire::Retries=3
)

run_priv "$APT_GET" "${APT_OPTS[@]}" update
if [[ "$update_only" == "false" ]]; then
  run_priv env DEBIAN_FRONTEND=noninteractive "$APT_GET" "${APT_OPTS[@]}" install -y --no-install-recommends "$@"
fi
