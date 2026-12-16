#!/usr/bin/env bash
set -euo pipefail

# Packages NativeAOT Linux or macOS publish output of rsterm into user-ready release bundles:
#   Linux (linux-x64 / linux-arm64):
#     - Portable .tar.gz
#     - Debian/Ubuntu .deb (when dpkg-deb is available)
#     - Arch/CachyOS .pkg.tar.zst (when bsdtar is available)
#     - Portable .AppImage (when appimagetool is available or APPIMAGETOOL is set)
#   macOS (osx-arm64 / osx-x64):
#     - Drag-to-Applications .dmg (when hdiutil is available)
#     - Portable .tar.gz containing rsterm.app
# Debug symbols (.dbg / .pdb / .dSYM) are separated into <output-dir>/symbols/.

usage() {
  echo "Usage: $0 <publish-dir> <output-dir> <rid> [version] [tag]" >&2
  exit 1
}

[[ $# -ge 3 ]] || usage

PUBLISH_DIR="$(cd "$1" && pwd)"
mkdir -p "$2"
OUTPUT_DIR="$(cd "$2" && pwd)"
RID="$3"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ $# -ge 4 && -n "${4:-}" ]]; then
  VERSION="${4#v}"
else
  VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n 1)"
  if [[ -z "$VERSION" ]]; then
    echo "Error: could not determine workspace version from Cargo.toml" >&2
    exit 1
  fi
fi

TAG="${5:-v${VERSION}}"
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
        if [[ ! -e "$SYM_STAGE/$base" ]]; then
          cp -R "$entry" "$SYM_STAGE/$base"
          SYMBOL_COUNT=$((SYMBOL_COUNT + 1))
        fi
        ;;
      *)
        cp -R "$entry" "$dest/$base"
        ;;
    esac
  done
  shopt -u nullglob
  chmod -R a+rX "$dest"
  chmod 0755 "$dest/rsterm"
}

if [[ "$RID" == linux-* ]]; then
  case "$RID" in
    linux-x64)
      PLATFORM="linux-x64"
      DEB_ARCH="amd64"
      ARCH_PKG_ARCH="x86_64"
      APPIMAGE_ARCH="x86_64"
      ;;
    linux-arm64)
      PLATFORM="linux-arm64"
      DEB_ARCH="arm64"
      ARCH_PKG_ARCH="aarch64"
      APPIMAGE_ARCH="aarch64"
      ;;
    *)
      echo "Error: unsupported Linux RID '$RID'" >&2
      exit 1
      ;;
  esac

  BUNDLE_NAME="rsterm-${TAG}-${PLATFORM}"

  # 1. Portable .tar.gz
  PORTABLE_DIR="$STAGE_ROOT/$BUNDLE_NAME"
  copy_runtime_files "$PORTABLE_DIR"
  install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$PORTABLE_DIR/rsterm.desktop"
  install -m644 "$REPO_ROOT/assets/icon.png" "$PORTABLE_DIR/rsterm.png"
  install -m644 "$REPO_ROOT/assets/icon.svg" "$PORTABLE_DIR/rsterm.svg"
  mkdir -p "$PORTABLE_DIR/share/applications" "$PORTABLE_DIR/share/icons/hicolor/512x512/apps" "$PORTABLE_DIR/share/icons/hicolor/scalable/apps"
  install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$PORTABLE_DIR/share/applications/rsterm.desktop"
  install -m644 "$REPO_ROOT/assets/icon.png" "$PORTABLE_DIR/share/icons/hicolor/512x512/apps/rsterm.png"
  install -m644 "$REPO_ROOT/assets/icon.svg" "$PORTABLE_DIR/share/icons/hicolor/scalable/apps/rsterm.svg"

  TAR_OUT="$OUTPUT_DIR/${BUNDLE_NAME}.tar.gz"
  tar -czf "$TAR_OUT" -C "$STAGE_ROOT" "$BUNDLE_NAME"
  echo "Packaged Linux portable tarball: $TAR_OUT"

  # 2. Debian / Ubuntu .deb
  if command -v dpkg-deb >/dev/null 2>&1; then
    DEB_ROOT="$STAGE_ROOT/deb-root"
    mkdir -p "$DEB_ROOT/DEBIAN" "$DEB_ROOT/usr/bin" "$DEB_ROOT/usr/lib/rsterm" \
             "$DEB_ROOT/usr/share/applications" \
             "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps" \
             "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps"
    copy_runtime_files "$DEB_ROOT/usr/lib/rsterm"
    ln -sf /usr/lib/rsterm/rsterm "$DEB_ROOT/usr/bin/rsterm"
    install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$DEB_ROOT/usr/share/applications/rsterm.desktop"
    install -m644 "$REPO_ROOT/assets/icon.png" "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps/rsterm.png"
    install -m644 "$REPO_ROOT/assets/icon.svg" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/rsterm.svg"

    INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
    DEB_VERSION="${VERSION//-/\~}"
    cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: rsterm
Version: ${DEB_VERSION}
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: rsterm <noreply@github.com>
Depends: libfontconfig1, libfreetype6, libice6, libsm6, libx11-6, libxext6, libxrandr2, libxi6, libxcursor1, libdbus-1-3
Description: Native cross-platform SSH & SFTP desktop client
 Fast, genuinely native SSH & SFTP client with encrypted local vault,
 split terminal panes, local shell panes, built-in ed25519 keygen,
 live SFTP browser, port forwarding, and opt-in zero-knowledge WebDAV sync.
EOF
    DEB_OUT="$OUTPUT_DIR/${BUNDLE_NAME}.deb"
    dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_OUT"
    echo "Packaged Debian/Ubuntu .deb: $DEB_OUT"
  fi

  # 3. Arch Linux / CachyOS .pkg.tar.zst (for `sudo pacman -U`)
  if command -v bsdtar >/dev/null 2>&1; then
    PKG_ROOT="$STAGE_ROOT/arch-root"
    mkdir -p "$PKG_ROOT/usr/bin" "$PKG_ROOT/usr/lib/rsterm" \
             "$PKG_ROOT/usr/share/applications" \
             "$PKG_ROOT/usr/share/icons/hicolor/512x512/apps" \
             "$PKG_ROOT/usr/share/icons/hicolor/scalable/apps"
    copy_runtime_files "$PKG_ROOT/usr/lib/rsterm"
    ln -sf /usr/lib/rsterm/rsterm "$PKG_ROOT/usr/bin/rsterm"
    install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$PKG_ROOT/usr/share/applications/rsterm.desktop"
    install -m644 "$REPO_ROOT/assets/icon.png" "$PKG_ROOT/usr/share/icons/hicolor/512x512/apps/rsterm.png"
    install -m644 "$REPO_ROOT/assets/icon.svg" "$PKG_ROOT/usr/share/icons/hicolor/scalable/apps/rsterm.svg"

    ARCH_PKGVER="${VERSION//-/_}"
    PKG_SIZE="$(du -sb "$PKG_ROOT/usr" | awk '{print $1}')"
    BUILD_DATE="$(date -u +%s)"
    cat > "$PKG_ROOT/.PKGINFO" <<EOF
pkgname = rsterm
pkgbase = rsterm
pkgver = ${ARCH_PKGVER}-1
pkgdesc = Native cross-platform SSH & SFTP desktop client
url = https://github.com/${GITHUB_REPOSITORY:-krotkeN/rsterm}
builddate = ${BUILD_DATE}
packager = rsterm CI <noreply@github.com>
size = ${PKG_SIZE}
arch = ${ARCH_PKG_ARCH}
depend = fontconfig
depend = freetype2
depend = libice
depend = libsm
depend = libx11
depend = libxext
depend = libxrandr
depend = libxi
depend = libxcursor
depend = dbus
EOF
    PKG_OUT="$OUTPUT_DIR/${BUNDLE_NAME}.pkg.tar.zst"
    (
      cd "$PKG_ROOT"
      LANG=C bsdtar -czf .MTREE \
        --format=mtree \
        --options='!all,use-set,type,uid,gid,mode,time,size,md5,sha256,link' \
        .PKGINFO usr
      LANG=C bsdtar --zstd -cf "$PKG_OUT" .PKGINFO .MTREE usr
    )
    echo "Packaged Arch/CachyOS .pkg.tar.zst: $PKG_OUT"
  fi

  # 4. Portable .AppImage
  APPIMAGETOOL_BIN="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
  if [[ -n "$APPIMAGETOOL_BIN" && -x "$APPIMAGETOOL_BIN" ]]; then
    APPDIR="$STAGE_ROOT/rsterm.AppDir"
    mkdir -p "$APPDIR/usr/bin" \
             "$APPDIR/usr/share/applications" \
             "$APPDIR/usr/share/icons/hicolor/512x512/apps" \
             "$APPDIR/usr/share/icons/hicolor/scalable/apps"
    copy_runtime_files "$APPDIR/usr/bin"
    install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$APPDIR/rsterm.desktop"
    install -m644 "$REPO_ROOT/assets/linux/rsterm.desktop" "$APPDIR/usr/share/applications/rsterm.desktop"
    install -m644 "$REPO_ROOT/assets/icon.png" "$APPDIR/rsterm.png"
    install -m644 "$REPO_ROOT/assets/icon.png" "$APPDIR/.DirIcon"
    install -m644 "$REPO_ROOT/assets/icon.png" "$APPDIR/usr/share/icons/hicolor/512x512/apps/rsterm.png"
    install -m644 "$REPO_ROOT/assets/icon.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/rsterm.svg"

    cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/rsterm" "$@"
EOF
    chmod 0755 "$APPDIR/AppRun"

    APPIMAGE_OUT="$OUTPUT_DIR/${BUNDLE_NAME}.AppImage"
    ARCH="$APPIMAGE_ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL_BIN" --no-appstream "$APPDIR" "$APPIMAGE_OUT"
    chmod +x "$APPIMAGE_OUT"
    echo "Packaged Linux AppImage: $APPIMAGE_OUT"
  fi

elif [[ "$RID" == osx-* ]]; then
  case "$RID" in
    osx-arm64) PLATFORM="macos-arm64" ;;
    osx-x64)   PLATFORM="macos-x64" ;;
    *)
      echo "Error: unsupported macOS RID '$RID'" >&2
      exit 1
      ;;
  esac

  BUNDLE_NAME="rsterm-${TAG}-${PLATFORM}"
  APP_BUNDLE="$STAGE_ROOT/rsterm.app"
  MACOS_DIR="$APP_BUNDLE/Contents/MacOS"
  RES_DIR="$APP_BUNDLE/Contents/Resources"
  mkdir -p "$MACOS_DIR" "$RES_DIR"

  copy_runtime_files "$MACOS_DIR"
  sed "s/@VERSION@/${VERSION}/g" \
    "$REPO_ROOT/ui-avalonia/src/Rsterm.Desktop/packaging/Info.plist.template" \
    > "$APP_BUNDLE/Contents/Info.plist"
  install -m644 "$REPO_ROOT/assets/icon.png" "$RES_DIR/rsterm.png"

  # Generate native multi-resolution .icns icon on macOS
  if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    ICONSET="$STAGE_ROOT/rsterm.iconset"
    mkdir -p "$ICONSET"
    for sz in 16 32 128 256 512; do
      sips -z "$sz" "$sz" "$REPO_ROOT/assets/icon.png" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
      sz2=$((sz * 2))
      sips -z "$sz2" "$sz2" "$REPO_ROOT/assets/icon.png" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET" -o "$RES_DIR/rsterm.icns"
  fi

  # Ad-hoc sign the app bundle so Gatekeeper / Apple Silicon local execution is smooth
  if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$APP_BUNDLE" || true
  fi

  TAR_OUT="$OUTPUT_DIR/${BUNDLE_NAME}.tar.gz"
  tar -czf "$TAR_OUT" -C "$STAGE_ROOT" "rsterm.app"
  echo "Packaged macOS .app tarball: $TAR_OUT"

  if command -v hdiutil >/dev/null 2>&1; then
    DMG_STAGE="$STAGE_ROOT/dmg-stage"
    mkdir -p "$DMG_STAGE"
    cp -R "$APP_BUNDLE" "$DMG_STAGE/rsterm.app"
    ln -s /Applications "$DMG_STAGE/Applications"
    DMG_OUT="$OUTPUT_DIR/${BUNDLE_NAME}.dmg"
    hdiutil create -volname "rsterm" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_OUT"
    echo "Packaged macOS .dmg: $DMG_OUT"
  fi
else
  echo "Error: unsupported RID '$RID' for package-avalonia.sh" >&2
  exit 1
fi

if [[ "$SYMBOL_COUNT" -gt 0 ]]; then
  mkdir -p "$OUTPUT_DIR/symbols"
  SYM_ARCHIVE="$OUTPUT_DIR/symbols/${BUNDLE_NAME}-symbols.tar.gz"
  tar -czf "$SYM_ARCHIVE" -C "$SYM_STAGE" .
  echo "Packaged debug symbols ($SYMBOL_COUNT items): $SYM_ARCHIVE"
fi

ls -lh "$OUTPUT_DIR"
