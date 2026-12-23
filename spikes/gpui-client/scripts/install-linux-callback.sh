#!/bin/sh
# Register only the GPUI sign-in scheme for the current desktop user.
set -eu
binary=$(realpath "${1:?pass the path to koushi-gpui-client}")
test -x "$binary" && test -f "$binary" || exit 1
# Only interpolate a plain executable path into the desktop Exec field.
case "$binary" in
    *[!a-zA-Z0-9_./+-]*) echo "Use a simple executable path without spaces or special characters" >&2; exit 1 ;;
esac
name=com.github.shinaoka.koushi-gpui
dir=${XDG_DATA_HOME:-"$HOME/.local/share"}/applications
mkdir -p "$dir"
tmp=$(mktemp -d)
trap 'rm -f "$tmp/$name.desktop"; rmdir "$tmp"' EXIT
cat > "$tmp/$name.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Koushi GPUI Browser Sign-In
NoDisplay=true
DBusActivatable=true
Exec=$binary --open-url %u
MimeType=x-scheme-handler/$name;
DESKTOP
desktop-file-install --dir="$dir" "$tmp/$name.desktop"
update-desktop-database "$dir"
xdg-mime default "$name.desktop" "x-scheme-handler/$name"
