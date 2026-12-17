# rsterm

rsterm is a native SSH and SFTP desktop client. Releases use **Avalonia** with a Rust backend for SSH, terminal emulation, SFTP and encrypted storage. The separate GPUI frontend shares the Rust backend.

## Features

- **GPU-accelerated SSH terminal** with truecolor, scrollback, selection/copy/paste, and horizontal/vertical split panes
- **Encrypted local vault** (SQLite + XChaCha20-Poly1305) backed by the OS native credential store (`keyring`), plus `~/.ssh/config` import
- **Live SFTP browser** with breadcrumb navigation, hidden-files toggle, drag-and-drop upload, downloads, and live transfer progress
- **Keychain, Snippets & Port Forwards** (`-L` Local, `-R` Remote, `-D` Dynamic SOCKS5) with live active tunnel counts and clean teardown
- **Keyboard-first workflow** with `Cmd/Ctrl+K` Quick Connect command palette and Dark/Light themes

## Avalonia shortcuts

| Action | Windows and Linux | macOS |
| --- | --- | --- |
| Quick Connect | Ctrl+K or Ctrl+T | Cmd+K or Cmd+T |
| Local terminal | Ctrl+Shift+T | Cmd+Shift+T |
| Close pane | Ctrl+W | Cmd+W |
| Close tab | Middle-click or Ctrl+Shift+W | Middle-click or Cmd+Shift+W |
| Switch tabs | Ctrl+Tab or Ctrl+Shift+Tab | Ctrl+Tab or Ctrl+Shift+Tab |
| Toggle sidebar | Ctrl+Alt+B | Cmd+B |
| Toggle SFTP | Ctrl+Shift+E | Cmd+Shift+E |
| Split horizontally | Ctrl+Alt+D or Ctrl+D by default | Cmd+D |
| Split vertically | Ctrl+Shift+D | Cmd+Shift+D |

Use Settings → Terminal to send Ctrl+D to the shell on Windows and Linux. Ctrl+B reaches the terminal for tmux. Workspace startup opens a local terminal. Restore Last remembers whether you were on the dashboard or in a terminal and leaves SSH reconnects to you.

If an edit upload fails, use **Reveal** to find the working copy. Closing a session keeps unsynced copies in the system temporary directory under `rsterm-sftp-edit-*`. Move them to a permanent location before temporary files are cleared.

## Linux appearance

Open **Settings → Appearance** or choose **Appearance** in the top-right menu. **Automatic** integrates tabs and window controls on GNOME. On Plasma and other desktops it uses the window manager's titlebar above a compact tab strip. Choose **System** to keep your window manager's controls everywhere or **Integrated** for a single header.

The desktop font family and GNOME window button layout are read at startup. Disable **Use desktop font** for bundled Inter. **System** follows the desktop light or dark preference. You can still select a separate terminal palette. The titlebar, desktop font switch and system theme switch are local to this device.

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

Install stable Rust and the .NET 10 or 11 SDK. The desktop project builds the Rust library automatically. The live integration tests also need Python with Paramiko.

### Ubuntu / Debian

```bash
sudo apt-get update
sudo apt-get install -y \
  clang zlib1g-dev \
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
  clang zlib \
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
dotnet build ui-avalonia/Rsterm.slnx
```

### macOS

Install Xcode Command Line Tools with `xcode-select --install`.

## Running locally

Launch the Avalonia desktop app from the repository root.

```bash
dotnet run --project ui-avalonia/src/Rsterm.Desktop
```

For an isolated development vault, set `RSTERM_VAULT_PATH` before launching.

```bash
RSTERM_VAULT_PATH=/tmp/rsterm-dev.sqlite3 dotnet run --project ui-avalonia/src/Rsterm.Desktop
```

```powershell
$env:RSTERM_VAULT_PATH = "$env:TEMP\rsterm-dev.sqlite3"
dotnet run --project ui-avalonia/src/Rsterm.Desktop
```

Use `cargo run --locked` to work on the GPUI frontend.

## Installing on Linux

Run `./scripts/install-linux.sh` on x64 or ARM64 Linux. The script publishes the Avalonia app with NativeAOT and installs the runtime under `~/.local/lib/rsterm`. Ensure `~/.local/bin` is on your `PATH`.

## Packaging releases

[The release workflow](.github/workflows/release.yml) publishes the desktop app with a statically linked Rust backend and packages it using [the Windows script](scripts/package-avalonia.ps1) or [the Linux and macOS script](scripts/package-avalonia.sh). For a local Linux x64 build run

```bash
dotnet publish ui-avalonia/src/Rsterm.Desktop -c Release -r linux-x64 -p:RstermStaticFfi=true -o publish-out
```

Keep the executable and the other runtime files together. `Packager.toml` is for the GPUI frontend.

## Verification

```bash
dotnet build ui-avalonia/Rsterm.slnx -warnaserror
dotnet test ui-avalonia/Rsterm.slnx --no-build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo test --no-default-features --locked
```
