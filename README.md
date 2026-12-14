# rsterm

A fast, genuinely native cross-platform SSH & SFTP desktop client built in **Rust** with **GPUI**, `alacritty_terminal`, and `russh` — zero Electron, Tauri, or WebView.

## Features

- **GPU-accelerated SSH terminal** with truecolor, scrollback, selection/copy/paste, and horizontal/vertical split panes
- **Encrypted local vault** (SQLite + XChaCha20-Poly1305) backed by the OS native credential store (`keyring`), plus `~/.ssh/config` import
- **Live SFTP browser** with breadcrumb navigation, hidden-files toggle, drag-and-drop upload, downloads, and live transfer progress
- **Keychain, Snippets & Port Forwards** (`-L` Local, `-R` Remote, `-D` Dynamic SOCKS5) with live active tunnel counts and clean teardown
- **Keyboard-first workflow** with `Cmd/Ctrl+K` Quick Connect command palette and Dark/Light themes

## Installing from Releases

Download the asset for your platform from the **GitHub Releases** page (every release includes a `SHA256SUMS.txt` file for checksum verification):

- **Windows (x64 & Windows 11 ARM64):**
  - Run `rsterm-<tag>-windows-x64-setup.exe` or `rsterm-<tag>-windows-arm64-setup.exe` (per-user installer, no admin prompt required), or extract the matching portable `.zip` and launch `rsterm.exe`.
- **Ubuntu / Debian (x64 & ARM64):**
  ```bash
  sudo apt install ./rsterm-<tag>-linux-x64.deb     # or -linux-arm64.deb
  ```
- **Arch Linux / CachyOS (x64 & ARM64):**
  ```bash
  sudo pacman -U rsterm-<tag>-linux-x64.pkg.tar.zst # or -linux-arm64.pkg.tar.zst
  ```
- **Linux AppImage / Portable Tarball (x64 & ARM64):**
  ```bash
  chmod +x rsterm-<tag>-linux-x64.AppImage          # or -linux-arm64.AppImage
  ./rsterm-<tag>-linux-x64.AppImage
  ```
  *(Or extract `rsterm-<tag>-linux-<arch>.tar.gz` and run `./rsterm`.)*
- **macOS (Apple Silicon / ARM64):**
  - Open `rsterm-<tag>-macos-arm64.dmg` and drag `rsterm.app` into `/Applications`.
  - Release builds are currently unsigned ad-hoc binaries; if macOS Gatekeeper blocks the first launch, clear the quarantine attribute once:
    ```bash
    xattr -cr /Applications/rsterm.app
    ```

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

Install [`cargo-packager`](https://github.com/crabnebula-dev/cargo-packager), build the release binary for your target, and package from the repository root:

```bash
cargo install cargo-packager --locked
cargo build --release --locked
cargo packager --config Packager.toml --release
```

For explicit or cross-compiled targets (for example Windows ARM64 from x64 Windows):

```powershell
cargo build --release --locked --target aarch64-pc-windows-msvc
cargo packager --config Packager.toml --release --target aarch64-pc-windows-msvc --binaries-dir target/aarch64-pc-windows-msvc/release --formats nsis
```

`Packager.toml` outputs platform packages into `./dist`:

- **Windows (x64 / ARM64):** NSIS installer (`.exe`)
- **Linux:** `.deb`, `.AppImage`, and Pacman `PKGBUILD` archive (GitHub Releases also builds a direct `.pkg.tar.zst` package)
- **macOS:** `.app` bundle and `.dmg` disk image

## Verification

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo test --no-default-features --locked
```
