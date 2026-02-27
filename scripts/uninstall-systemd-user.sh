#!/usr/bin/env bash
set -euo pipefail

systemctl --user disable --now wallpaper-rotator.service >/dev/null 2>&1 || true

rm -f "$HOME/.config/systemd/user/wallpaper-rotator.service"
rm -f "$HOME/.local/bin/wallpaper-rotator"
rm -f "$HOME/.local/share/applications/wallpaper-rotator.desktop"

systemctl --user daemon-reload

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true
fi

echo "Uninstalled wallpaper-rotator (systemd --user)."
