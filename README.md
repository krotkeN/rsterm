# rsterm

A fast, genuinely native cross-platform SSH & SFTP desktop client built in **Rust** with **GPUI**, `alacritty_terminal`, and `russh` — zero Electron, Tauri, or WebView.

## Features

- **GPU-accelerated SSH terminal** with truecolor, scrollback, selection/copy/paste, and horizontal/vertical split panes
- **Encrypted local vault** (SQLite + XChaCha20-Poly1305) backed by the OS native credential store (`keyring`), plus `~/.ssh/config` import
- **Live SFTP browser** with breadcrumb navigation, hidden-files toggle, drag-and-drop upload, downloads, and live transfer progress
- **Keychain, Snippets & Port Forwards** (`-L` Local, `-R` Remote, `-D` Dynamic SOCKS5) with live active tunnel counts and clean teardown
- **Keyboard-first workflow** with `Cmd/Ctrl+K` Quick Connect command palette and Dark/Light themes

## Build Prerequisites

### Ubuntu / Debian

```bash
sudo apt-get update
sudo apt-get install -y \
  libfontconfig-dev \
  libfreetype-dev \
  libxkbcommon-dev \
  libxkbcommon-x11-dev \
  libxcb1-dev \
  libxcb-render0-dev \
  libxcb-shape0-dev \
  libxcb-xfixes0-dev \
  libwayland-dev \
  libvulkan-dev \
  libdbus-1-dev \
  cmake \
  pkg-config
```

### Arch Linux / CachyOS

```bash
sudo pacman -S --needed \
  fontconfig \
  freetype2 \
  libxkbcommon \
  libxkbcommon-x11 \
  libxcb \
  wayland \
  vulkan-icd-loader \
  vulkan-headers \
  dbus \
  cmake \
  pkgconf
```

### Windows

Install Rust (MSVC toolchain) and C++ Build Tools. Set `AWS_LC_SYS_PREBUILT_NASM=1` so `aws-lc-sys` builds in release mode without a separate NASM installation:

```powershell
$env:AWS_LC_SYS_PREBUILT_NASM = "1"
cargo build --release --locked
```

Release builds on Windows use `#![windows_subsystem = "windows"]` so no background console window spawns, while debug builds (`cargo run`) print logs normally.

### macOS

Install Xcode Command Line Tools (`xcode-select --install`), then run `cargo build --release --locked`.

## Running Locally

```bash
cargo run
```

To run against an isolated vault without touching your real SQLite vault:

```bash
RSTERM_VAULT_PATH=/tmp/rsterm-dev.sqlite3 cargo run
```

```powershell
$env:RSTERM_VAULT_PATH = "$env:TEMP\rsterm-dev.sqlite3"
cargo run
```

## Installing on Linux (`~/.local`)

Run the bundled install script:

```bash
./scripts/install-linux.sh
```

Or install manually after building:

```bash
cargo build --release --locked
install -Dm755 target/release/rsterm ~/.local/bin/rsterm
install -Dm644 assets/icon.png ~/.local/share/icons/hicolor/512x512/apps/rsterm.png
install -Dm644 assets/icon.svg ~/.local/share/icons/hicolor/scalable/apps/rsterm.svg
install -Dm644 assets/linux/rsterm.desktop ~/.local/share/applications/rsterm.desktop
update-desktop-database ~/.local/share/applications 2>/dev/null || true
```

Ensure `~/.local/bin` is on your `PATH`.

## Packaging Installers (`cargo-packager`)

Install [`cargo-packager`](https://github.com/crabnebula-dev/cargo-packager) and run from the repository root:

```bash
cargo install cargo-packager --locked
cargo packager --release
```

`Packager.toml` builds release binaries with `cargo build --release --locked` and outputs platform packages into `./dist`:

- **Windows:** NSIS installer (`.exe`)
- **Linux:** `.deb`, `.AppImage`, and Pacman `PKGBUILD` archive
- **macOS:** `.app` bundle and `.dmg` disk image

## Verification

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo test --no-default-features --locked
```
