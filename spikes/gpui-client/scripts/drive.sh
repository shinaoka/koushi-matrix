#!/bin/sh
# Drives the real client window through GPUI Kit's driver, without moving the
# system pointer. Needs `node scripts/sandbox.mjs serve` and a build with
# `cargo build -p koushi-gpui-client --features driver`.
#
#   drive.sh start NAME [WxH]     new viewer NAME, client on a fresh profile
#   drive.sh restart NAME [WxH]   same profile again (session restore)
#   drive.sh signin NAME          click through sign-in and identity setup
#   drive.sh cmd NAME 'click label:Send' 'screenshot /tmp/x.png' ...
#   drive.sh stop NAME
#
# Commands: https://gpui-kit.com/docs/driver.md. BIN overrides the binary.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=${SANDBOX_ROOT:-$here/../../../artifacts/gpui-sandbox}
bin=${BIN:-$here/../../../target/debug/koushi-gpui-client}
action=$1; name=$2; shift 2
sock=/tmp/koushi-gpui-$name.sock
drive() { for c in "$@"; do printf '%s\n' "$c"; done | nc -U "$sock"; }
launch() {
  mkdir -p "$root/profiles/$name-saved"
  KOUSHI_GPUI_SAVE="$root/profiles/$name-saved" GPUI_KIT_DRIVER="socket:$sock" GPUI_KIT_DRIVER_SIZE="${1:-1200x800}" \
    nohup "$bin" --data-dir "$root/profiles/$name" --login "$root/$name.json" \
    > "$root/profiles/$name.log" 2>&1 &
  n=0
  while [ ! -S "$sock" ]; do
    n=$((n + 1)); [ "$n" -lt 100 ] || { echo "client did not start" >&2; exit 1; }
    perl -e 'select undef, undef, undef, 0.1'
  done
}
case $action in
  start) node "$here/sandbox.mjs" viewer "$name" --root="$root"; launch "$@" ;;
  restart) launch "$@" ;;
  signin) drive 'click id:sign-in' 'wait 1500' 'click id:bootstrap' 'wait 2000' 'click id:save-key' 'wait 500' 'click id:saved' 'wait 2000' ;;
  cmd) drive "$@" ;;
  stop) drive quit ;;
  *) echo "unknown action $action" >&2; exit 2 ;;
esac
