#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_PNG_DIR="${HOME}/.local/share/icons/hicolor/512x512/apps"
ICON_SVG_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

case "$(uname -m)" in
    x86_64) rid=linux-x64 ;;
    aarch64|arm64) rid=linux-arm64 ;;
    *) echo "Unsupported Linux architecture: $(uname -m)" >&2; exit 1 ;;
esac

PUBLISH_DIR="${REPO_ROOT}/target/avalonia/install/${rid}"
RUNTIME_DIR="${HOME}/.local/lib/rsterm"
echo "Building rsterm (Avalonia, ${rid})..."
dotnet publish "${REPO_ROOT}/ui-avalonia/src/Rsterm.Desktop/Rsterm.Desktop.csproj" \
    -c Release -r "${rid}" -p:RstermStaticFfi=true -o "${PUBLISH_DIR}"

install -d "${BIN_DIR}" "${RUNTIME_DIR}"
for entry in "${PUBLISH_DIR}"/*; do
    case "${entry}" in
        *.dbg|*.pdb) continue ;;
        *) cp -R "${entry}" "${RUNTIME_DIR}/" ;;
    esac
done
chmod 755 "${RUNTIME_DIR}/rsterm"
ln -sfnT "${RUNTIME_DIR}/rsterm" "${BIN_DIR}/rsterm"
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
