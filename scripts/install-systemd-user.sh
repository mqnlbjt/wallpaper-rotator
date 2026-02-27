#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

cd "$ROOT_DIR"

cargo build --release

install -Dm755 target/release/wallpaper-rotator "$HOME/.local/bin/wallpaper-rotator"
install -Dm644 systemd/wallpaper-rotator.service \
  "$HOME/.config/systemd/user/wallpaper-rotator.service"
install -Dm644 desktop/wallpaper-rotator.desktop \
  "$HOME/.local/share/applications/wallpaper-rotator.desktop"

systemctl --user daemon-reload
systemctl --user enable --now wallpaper-rotator.service

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true
fi

echo "Installed and started wallpaper-rotator (systemd --user)."
