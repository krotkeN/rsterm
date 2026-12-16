#!/usr/bin/env bash
set -euo pipefail

# Packages NativeAOT Linux or macOS publish output of rsterm into a clean portable archive
# (Linux AppDir/tar.gz with .desktop + icons; macOS .app bundle tar.gz) and separates
# debug symbols (.dbg / .dSYM / .pdb) into a dedicated symbols archive.

usage() {
  echo "Usage: $0 <publish-dir> <output-dir> <rid> [version]" >&2
  exit 1
}

[[ $# -ge 3 ]] || usage

PUBLISH_DIR="$(cd "$1" && pwd)"
mkdir -p "$2"
OUTPUT_DIR="$(cd "$2" && pwd)"
RID="$3"
VERSION="${4:-0.1.0}"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_PATH="$PUBLISH_DIR/rsterm"

if [[ ! -f "$BIN_PATH" ]]; then
  echo "Error: expected published binary at $BIN_PATH" >&2
  exit 1
fi

for forbidden in librsterm_ffi.so librsterm_ffi.dylib rsterm_ffi.dll; do
  if [[ -e "$PUBLISH_DIR/$forbidden" ]]; then
    echo "Error: found unexpected dynamic $forbidden in static NativeAOT publish output." >&2
    exit 1
  fi
done

STAGE_ROOT="$(mktemp -d)"
trap 'rm -rf "$STAGE_ROOT"' EXIT

SYM_STAGE="$STAGE_ROOT/symbols"
mkdir -p "$SYM_STAGE"
SYMBOL_COUNT=0

copy_runtime_files() {
  local dest="$1"
  mkdir -p "$dest"
  shopt -s nullglob
  for entry in "$PUBLISH_DIR"/*; do
    local base
    base="$(basename "$entry")"
    case "$base" in
      *.dbg|*.pdb|*.dSYM)
        cp -R "$entry" "$SYM_STAGE/$base"
        SYMBOL_COUNT=$((SYMBOL_COUNT + 1))
        ;;
      *)
        cp -R "$entry" "$dest/$base"
        ;;
    esac
  done
  shopt -u nullglob
  chmod +x "$dest/rsterm"
}

if [[ "$RID" == linux-* ]]; then
  BUNDLE_NAME="rsterm-${VERSION}-${RID}"
  APP_DIR="$STAGE_ROOT/$BUNDLE_NAME"
  copy_runtime_files "$APP_DIR"
  install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$APP_DIR/rsterm.desktop"
  install -m644 "$REPO_ROOT/assets/icon.png" "$APP_DIR/rsterm.png"
  install -m644 "$REPO_ROOT/assets/icon.svg" "$APP_DIR/rsterm.svg"

  # Also emit a ready-to-use AppDir layout metadata helper inside share/
  mkdir -p "$APP_DIR/share/applications" "$APP_DIR/share/icons/hicolor/512x512/apps" "$APP_DIR/share/icons/hicolor/scalable/apps"
  install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$APP_DIR/share/applications/rsterm.desktop"
  install -m644 "$REPO_ROOT/assets/icon.png" "$APP_DIR/share/icons/hicolor/512x512/apps/rsterm.png"
  install -m644 "$REPO_ROOT/assets/icon.svg" "$APP_DIR/share/icons/hicolor/scalable/apps/rsterm.svg"

  OUT_ARCHIVE="$OUTPUT_DIR/${BUNDLE_NAME}.tar.gz"
  tar -czf "$OUT_ARCHIVE" -C "$STAGE_ROOT" "$BUNDLE_NAME"
  echo "Packaged Linux portable tarball: $OUT_ARCHIVE"

elif [[ "$RID" == osx-* ]]; then
  BUNDLE_NAME="rsterm-${VERSION}-${RID}"
  APP_BUNDLE="$STAGE_ROOT/rsterm.app"
  MACOS_DIR="$APP_BUNDLE/Contents/MacOS"
  RES_DIR="$APP_BUNDLE/Contents/Resources"
  mkdir -p "$MACOS_DIR" "$RES_DIR"

  copy_runtime_files "$MACOS_DIR"
  sed "s/@VERSION@/${VERSION}/g" \
    "$REPO_ROOT/ui-avalonia/src/Rsterm.Desktop/packaging/Info.plist.template" \
    > "$APP_BUNDLE/Contents/Info.plist"
  install -m644 "$REPO_ROOT/assets/icon.png" "$RES_DIR/rsterm.png"

  OUT_ARCHIVE="$OUTPUT_DIR/${BUNDLE_NAME}.tar.gz"
  tar -czf "$OUT_ARCHIVE" -C "$STAGE_ROOT" "rsterm.app"
  echo "Packaged macOS .app bundle tarball: $OUT_ARCHIVE"
else
  echo "Error: unsupported RID '$RID' for package-avalonia.sh" >&2
  exit 1
fi

if [[ "$SYMBOL_COUNT" -gt 0 ]]; then
  SYM_ARCHIVE="$OUTPUT_DIR/rsterm-${VERSION}-${RID}-symbols.tar.gz"
  tar -czf "$SYM_ARCHIVE" -C "$SYM_STAGE" .
  echo "Packaged debug symbols ($SYMBOL_COUNT items): $SYM_ARCHIVE"
fi

ls -lh "$OUTPUT_DIR"
