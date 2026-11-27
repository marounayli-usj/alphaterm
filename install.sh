#!/usr/bin/env bash
# Build alphaterm and install it for the current user (binary, icon, start menu entry).
set -euo pipefail
cd "$(dirname "$0")"

cargo build --release
install -Dm755 target/release/alphaterm "$HOME/.local/bin/alphaterm"
install -Dm644 assets/alphaterm.svg "$HOME/.local/share/icons/hicolor/scalable/apps/alphaterm.svg"
sed "s|^Exec=alphaterm|Exec=$HOME/.local/bin/alphaterm|g" assets/alphaterm.desktop \
    > "$HOME/.local/share/applications/alphaterm.desktop"
chmod 644 "$HOME/.local/share/applications/alphaterm.desktop"

update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
# Open shell scripts (.sh) in alphaterm by default.
xdg-mime default alphaterm.desktop text/x-shellscript application/x-shellscript
# -t: ~/.local/share/icons/hicolor has no index.theme; without it the cache is not rebuilt
# and a stale one hides the new icon from the taskbar.
gtk-update-icon-cache -q -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
echo "Installed alphaterm to ~/.local/bin and added it to the application menu."
