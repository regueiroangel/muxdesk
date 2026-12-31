#!/bin/sh
# Install muxdesk for the current user. Usage: ./install.sh [--uninstall]
set -eu
cd "$(dirname "$0")"
prefix="${PREFIX:-$HOME/.local}"
bin="$prefix/bin"
apps="$prefix/share/applications"
icons="$prefix/share/icons/hicolor"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin/muxdesk" "$bin/muxdesk-gui" "$apps/muxdesk.desktop" \
        "$icons/scalable/apps/muxdesk.svg" "$icons/512x512/apps/muxdesk.png"
    echo "muxdesk removed from $prefix"
    exit 0
fi

mkdir -p "$bin" "$apps" "$icons/scalable/apps" "$icons/512x512/apps"
install -m 755 muxdesk muxdesk-gui "$bin/"
# Rewrite the .desktop with the real binary path. Plain POSIX sh, no sed
# quoting traps: any character in $bin (spaces, &, |, backslashes) lands intact.
while IFS= read -r line; do
    case "$line" in
        Exec=muxdesk-gui*) printf 'Exec="%s/muxdesk-gui" %%f\n' "$bin" ;;
        *) printf '%s\n' "$line" ;;
    esac
done < muxdesk.desktop > "$apps/muxdesk.desktop"
icon_svg=assets/icon/muxdesk.svg
[ -f "$icon_svg" ] || icon_svg=muxdesk.svg
icon_png=assets/icon/muxdesk-512.png
[ -f "$icon_png" ] || icon_png=muxdesk-512.png
install -m 644 "$icon_svg" "$icons/scalable/apps/muxdesk.svg"
install -m 644 "$icon_png" "$icons/512x512/apps/muxdesk.png"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" || true

echo "muxdesk installed in $bin"
case ":$PATH:" in *":$bin:"*) ;; *) echo "Add $bin to your PATH to run it from a terminal." ;; esac
command -v ffmpeg >/dev/null 2>&1 || echo "ffmpeg is missing: install it to apply changes, preview and export."
