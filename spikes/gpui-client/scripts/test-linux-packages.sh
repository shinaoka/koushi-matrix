#!/usr/bin/env bash
# Run on a disposable Ubuntu 22.04 runner, after release-linux.sh.
set -euo pipefail

mode=full
case ${1:-} in
  --deb-only|--appimage-only|--rpm-only) mode=$1; shift ;;
  -*) echo "usage: $0 [--deb-only|--appimage-only|--rpm-only] RELEASE-ASSETS [RELEASED_DEB]" >&2; exit 2 ;;
esac
assets=$(realpath "${1:?usage: $0 [--deb-only|--appimage-only|--rpm-only] RELEASE-ASSETS [RELEASED_DEB]}")
released_deb=${2:-}
if [[ -n $released_deb ]]; then released_deb=$(realpath "$released_deb"); fi
root=$(realpath "$(dirname "$0")/../../..")
deb="$assets/Koushi-linux-x64.deb"
rpm="$assets/Koushi-linux-x64.rpm"
image="$assets/Koushi-linux-x64.AppImage"
if [[ $mode == --deb-only || $mode == full ]]; then
  package=$(dpkg-deb --field "$deb" Package)
  if dpkg-query -W "$package" >/dev/null 2>&1; then
    echo "$package already exists; use a clean runner" >&2
    exit 1
  fi
fi
work=$(mktemp -d)
installed=false
cleanup() {
  local status=$?
  if "$installed"; then sudo dpkg --purge "$package" || status=1; fi
  if ! rm -rf -- "$work"; then
    echo "warning: could not remove $work (ignored)" >&2
  fi
  exit "$status"
}
trap cleanup EXIT

# Inspect the version needs of every shipped ELF, including the outer runtime.
check_abi() {
  local label=$1 binary=$2 info versions version
  info=$(LC_ALL=C readelf --version-info --wide "$binary")
  versions=$(awk '/Version needs section/ { needs=1 }
    needs { while (match($0, /GLIBC_[[:alnum:]_.]+/)) {
      print substr($0, RSTART, RLENGTH); $0 = substr($0, RSTART + RLENGTH)
    } }' <<< "$info" | sort -Vu)
  # The static AppImage runtime may have no glibc dependency.
  [[ -n $versions || $label == AppImage/runtime ]]
  printf '%s: %s\n' "$label" "${versions//$'\n'/ }"
  while IFS= read -r version; do
    [[ -z $version ]] && continue
    if [[ ! $version =~ ^GLIBC_[0-9]+(\.[0-9]+)+$ ]] ||
      dpkg --compare-versions "${version#GLIBC_}" gt 2.35; then
      echo "$label needs $version, above the Ubuntu 22.04 ABI baseline" >&2
      return 1
    fi
  done <<< "$versions"
}

if [[ $mode == --appimage-only || $mode == full ]]; then
  cp -- "$image" "$work/Koushi.AppImage"
  chmod +x "$work/Koushi.AppImage"
  (cd "$work" && ./Koushi.AppImage --appimage-extract >/dev/null)
  check_abi AppImage/runtime "$work/Koushi.AppImage"
  for program in koushi-desktop koushi-mcp koushi; do
    check_abi "AppImage/$program" "$work/squashfs-root/usr/bin/$program"
  done
fi
if [[ $mode == --deb-only || $mode == full ]]; then
  dpkg-deb --extract "$deb" "$work/deb"
  for program in koushi-desktop koushi-mcp koushi; do
    check_abi "deb/$program" "$work/deb/usr/bin/$program"
  done
fi
if [[ $mode == --rpm-only || $mode == full ]]; then
  mkdir "$work/rpm"
  (cd "$work/rpm" && rpm2cpio "$rpm" | cpio -idm --quiet)
  for program in koushi-desktop koushi-mcp koushi; do
    check_abi "rpm/$program" "$work/rpm/usr/bin/$program"
  done
fi
if [[ $mode == --rpm-only ]]; then exit 0; fi

launch() {
  local label=$1 executable=$2 profile="$work/$1"
  mkdir -p "$profile"/{home,config,data,cache,state,runtime,tmp}
  chmod 700 "$profile/runtime"
  # No host session bus, GPU, display, home, or external network. Check the
  # visible main window, not merely process lifetime. Exclude the error
  # dialogs, which can share its title but not its normal window size.
  if ! sudo unshare --net -- sudo -u "$(id -un)" env -i PATH=/usr/bin:/bin \
    HOME="$profile/home" XDG_CONFIG_HOME="$profile/config" \
    XDG_DATA_HOME="$profile/data" XDG_CACHE_HOME="$profile/cache" \
    XDG_STATE_HOME="$profile/state" XDG_RUNTIME_DIR="$profile/runtime" \
    TMPDIR="$profile/tmp" APPIMAGE_EXTRACT_AND_RUN=1 \
    VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json \
    timeout --kill-after=5s 45s dbus-run-session -- xvfb-run -a \
    -s '-screen 0 1280x900x24 -nolisten tcp' bash -eu -c '
      setsid "$1" --data-dir "$2" &
      pid=$!
      stop() {
        kill -TERM -- "-$pid" 2>/dev/null || true
        for _ in {1..50}; do
          kill -0 -- "-$pid" 2>/dev/null || break
          sleep 0.1
        done
        kill -KILL -- "-$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
      }
      trap stop EXIT
      while kill -0 "$pid"; do
        for window in $(xdotool search --onlyvisible --name "^Koushi$" || true); do
          if xdotool getwindowgeometry "$window" | awk '\''/Geometry:/ {
            split($2, size, "x"); ready = (size[1] >= 640 && size[2] >= 420)
          } END { exit !ready }'\''; then
            kill -0 "$pid"
            exit 0
          fi
        done
        sleep 0.2
      done
      exit 1
    ' bash "$executable" "$profile/client" >"$profile/launch.log" 2>&1; then
    echo "$label did not open the Koushi window" >&2
    tail -n 100 "$profile/launch.log" >&2
    return 1
  fi
  echo "$label opened the Koushi window"
}

# In a full run, launch the AppImage before APT changes the host for the deb.
if [[ $mode == --appimage-only || $mode == full ]]; then
  launch AppImage "$work/Koushi.AppImage"
  rm -f -- "$work/Koushi.AppImage" || echo "warning: could not remove the AppImage copy (ignored)" >&2
  if ! rm -rf -- "$work/AppImage" "$work/squashfs-root"; then
    echo "warning: could not remove the AppImage extraction directory (ignored)" >&2
  fi
fi
if [[ $mode == --appimage-only ]]; then exit 0; fi

installed=true
"$root/scripts/ci-apt-install.sh" "$deb"
[[ $(dpkg-query -W -f='${Status}' "$package") == 'install ok installed' ]]
launch deb /usr/bin/koushi-desktop
if [[ -n $released_deb ]]; then
  # The way back: install the released Tauri deb over the native one and
  # start the installed client.
  "$root/scripts/ci-apt-install.sh" --allow-downgrades "$released_deb"
  [[ $(dpkg-query -W -f='${Status}' "$package") == 'install ok installed' ]]
  [[ $(dpkg-query -W -f='${Version}' "$package") == "$(dpkg-deb -f "$released_deb" Version)" ]]
  launch released-deb /usr/bin/koushi-desktop
fi
sudo dpkg --purge "$package"
installed=false
[[ ! -e /usr/bin/koushi-desktop ]]
echo 'deb purge removed /usr/bin/koushi-desktop'
