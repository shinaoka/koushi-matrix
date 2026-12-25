#!/usr/bin/env bash
# Use the same offline Arch builder in the rehearsal and the native release.
set -euo pipefail
version=${1:?native version}
docker run --rm --network none --user "$(id -u):$(id -g)" -e HOME=/tmp \
  -v "$PWD/spikes/gpui-client/scripts:/scripts:ro" \
  -v "$PWD/release-assets:/assets" \
  archlinux:base-devel@sha256:754e5935939a70ad97ee24578ecab61bd0d04575d9d6ad0a4063bda57c825d36 \
  /scripts/package-pacman.sh "$version" /assets
cd release-assets && sha256sum --check ./*.sha256
