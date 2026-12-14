#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_PNG_DIR="${HOME}/.local/share/icons/hicolor/512x512/apps"
ICON_SVG_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

echo "Building rsterm (release)..."
cargo build --release --locked --manifest-path "${REPO_ROOT}/Cargo.toml"

install -Dm755 "${REPO_ROOT}/target/release/rsterm" "${BIN_DIR}/rsterm"
install -Dm644 "${REPO_ROOT}/assets/icon.png" "${ICON_PNG_DIR}/rsterm.png"
install -Dm644 "${REPO_ROOT}/assets/icon.svg" "${ICON_SVG_DIR}/rsterm.svg"
install -Dm644 "${REPO_ROOT}/assets/linux/rsterm.desktop" "${APP_DIR}/rsterm.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${HOME}/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "Installed rsterm to ${BIN_DIR}/rsterm and ${APP_DIR}/rsterm.desktop"
