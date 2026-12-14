# AGENTS.md — Native Rust/GPUI SSH & SFTP Client

## 1. Mission & Product Principles

Build a fast, genuinely native cross-platform desktop SSH & SFTP client (Windows, Linux Wayland/X11, macOS) in **Rust** using **GPUI**.

- **Zero web tech:** No Electron, Tauri, WebView, HTML/CSS, or embedded browser engines. Every widget, terminal cell, and icon renders natively via GPUI's GPU pipeline.
- **Zed-grade responsiveness:** UI interactions target 120 FPS. Never block the GPUI foreground thread with networking, disk I/O, crypto, or SSH handshakes.
- **Design fidelity:** The audited Figma file below is the single source of truth for layout, proportions, tokens, and states. Pull exact values via Figma MCP—do not eyeball or invent styles.

---

## 2. UI Design Source of Truth (Figma MCP)

- **Figma File Key:** `Xufl9HkQjFqskj1VzhsClE`
- **Component Library Frame:** `WorkspaceComponents` (`5:3`)

### Screens (Top-Level Frames)

| Frame                 | Node ID | Reference Size | Purpose                                                                                                  |
| :-------------------- | :------ | :------------- | :------------------------------------------------------------------------------------------------------- |
| `WorkspaceMain`       | `5:2`   | `1440 × 900`   | Primary shell: `TitleTabBar`, `HostSidebar`, `WorkspaceSplit` (`TerminalPane` + `SftpPane`), `StatusBar` |
| `QuickConnectPalette` | `9:102` | `560 × 391`    | `Cmd/Ctrl+K` fuzzy command palette (quick SSH connect, recent hosts, saved snippets)                     |
| `HostEditorDrawer`    | `9:179` | `420 × 900`    | Slide-over host create/edit drawer (General, Auth, Advanced, Test Connection / Save)                     |
| `StatesReference`     | `9:267` | `800 × 702`    | `EmptyVaultState`, `HostKeyVerifyDialog`, `ConnectionErrorBanner`, component variant strip               |

### Reusable Components (`WorkspaceComponents` — `5:3`)

| Component      | Node ID | Variants                                          |
| :------------- | :------ | :------------------------------------------------ |
| `HostRow`      | `9:328` | `State`: `Default` \| `Hover` \| `Selected`       |
| `TabItem`      | `9:339` | `State`: `Inactive` \| `Active` \| `Disconnected` |
| `FileRow`      | `5:18`  | —                                                 |
| `ActionButton` | `9:100` | —                                                 |

### Design Tokens

- **`Theme` collection:** `Dark` (default) and `Light` modes — 14 semantic color variables (`bg/*`, `border/*`, `text/*`, `accent/*`, `status/*`).
- **`Metrics` collection:** 7 numeric variables (`space/*`, `radius/*`).

### Mandatory Figma MCP Workflow

Before implementing or modifying any view or component:

1. Call `get_variable_defs` on file `Xufl9HkQjFqskj1VzhsClE` (node `5:2`) to extract the exact `Theme` (Dark + Light) and `Metrics` token values into `src/theme/tokens.rs`.
2. Call `get_design_context` on the target Frame or Component Node ID before coding that module.
3. Call `get_screenshot` on the target node when verifying alignment, padding, borders, or visual hierarchy.
4. **Never hardcode hex colors, magic pixel paddings, or radii** when a `Theme` or `Metrics` token applies. Only fixed structural dimensions (e.g., `TitleTabBar` height, `HostSidebar` width, `StatusBar` height, `1px` hairline borders) remain literal `px(...)` values matching the Figma spec.

---

## 3. Recommended Tech Stack & Crate Selection

Pin exact compatible versions in `Cargo.toml` during Phase 0 and keep `Cargo.lock` committed.

### UI & Rendering

- **Single UI dependency:** Depend ONLY on `gpui-kit = "0.13.0"` (do NOT add `gpui`, `gpui-component`, or `gpui-base` separately). Import GPUI via `use gpui_kit::*;` and layers via `gpui_kit::component`, `gpui_kit::base`, `gpui_kit::assets`, `gpui_kit::platform`.
- **Entry point:** Bootstrap with `gpui_kit::init(cx)` and `gpui_kit::open_window(...)` (mounts the required `Root`).
- **Per-component docs:** Before using any `gpui_kit::component` widget, check `.agents/skills/gpui-kit/` or fetch `https://gpui-kit.com/component/{name}.md` instead of guessing method names.
- **Dev performance:** Add `[profile.dev.package]` `opt-level = 3` overrides in root `Cargo.toml` for `gpui-kit`, `gpui-component`, `gpui-kit-assets`, `gpui`, `gpui_platform`, and `rustybuzz` so debug builds run smoothly.
- **`gpui`:** Core GPU-accelerated UI framework (Flexbox via Taffy, entities, actions, focus/keymaps).
- **`gpui-component`** (`longbridge/gpui-kit` + `gpui-kit-assets`): Pre-built desktop primitives (resizable split panes, inputs, selects, dialogs, scrollable lists, Lucide SVG icons). Override its theme palette with our `Theme` tokens so every control matches Figma seamlessly.
- **Typography:** Bundle or load **Inter** (UI chrome, 12–13px) and **JetBrains Mono** (terminal, hostnames, paths, fingerprints, ports).
- **Icons:** 16px Lucide stroke icons from `gpui-kit-assets` (no rasterized PNGs or custom web icon fonts).

### Terminal Emulation

- **`alacritty_terminal`:** Battle-tested VT100/ANSI parser, grid state, scrollback buffer, cursor modes, selection, and URL/regex helpers.
- **Rendering:** Implement a dedicated GPUI `TerminalView` (`Element` / custom `paint`) that renders visible cells from `alacritty_terminal::Term` using shaped monospace text runs and batched background rects—supporting truecolor (24-bit RGB), bold/italic/underline, selection highlight, and crisp cursor rendering.

### SSH, SFTP & Networking (Pure Rust Async)

- **`tokio`:** Multi-threaded background runtime owning all network I/O, SSH channels, SFTP transfers, and port forwards.
- **`russh` & `russh-keys`:** Async SSH-2 client, ed25519/RSA/ECDSA key auth, OpenSSH agent auth (Unix socket + Windows OpenSSH named pipe), `ProxyJump` tunneling, keepalives, PTY resize (`window_change`), and local/remote/dynamic port forwarding.
- **`russh-sftp`:** Async SFTP subsystem running over a secondary channel on the active SSH session for browsing, stat, rename, delete, mkdir, upload, and download with byte-level progress events.
- **`ssh2-config` (or custom parser):** Import hosts, `HostName`, `User`, `Port`, `IdentityFile`, and `ProxyJump` entries from `~/.ssh/config`.

### Storage & Security

- **`rusqlite` (bundled) + `chacha20poly1305` (or SQLCipher):** Local vault storing hosts, folder tree, tags, snippets, port-forward rules, and trusted host key fingerprints.
- **`keyring`:** Store the vault encryption key and any saved host passwords/passphrases in the OS native credential store (Windows Credential Manager, Linux Secret Service/KWallet, macOS Keychain). Never store plaintext secrets on disk.
- **`tracing` + `tracing-subscriber`:** Structured logging (strictly redact private keys, passwords, and passphrases).

---

## 4. Target Repository & Module Architecture

Keep UI views strictly separated from SSH/storage state so backend logic is unit-testable headless.

```text
src/
├── main.rs                    # App bootstrap, Tokio bridge, font loading, window creation
├── app.rs                     # Root AppState entity, active sessions, global keybindings/actions
├── theme/
│   ├── mod.rs                 # Dark/Light theme switching + gpui-component Theme sync
│   └── tokens.rs              # 1:1 mirror of Figma Theme (14 colors) & Metrics (7 values)
├── domain/
│   ├── host.rs                # Host, Folder, Tag, AuthMethod, JumpHost, PortForward models
│   ├── snippet.rs             # Saved command snippets
│   ├── session.rs             # SessionId, ConnectionState, Latency, ActiveTunnels
│   └── transfer.rs            # SFTP TransferTask, progress, status
├── storage/
│   ├── vault.rs               # Encrypted SQLite persistence + migrations
│   ├── keyring.rs             # OS keychain wrapper
│   └── ssh_config.rs          # ~/.ssh/config importer
├── ssh/
│   ├── runtime.rs             # Background Tokio runtime + GPUI channel bridge
│   ├── client.rs              # russh Handler, SHA-256 host key verification, auth cascade
│   ├── session.rs             # PTY channel loop -> alacritty_terminal Term + resize + input
│   ├── sftp.rs                # russh-sftp client, directory listing, streaming transfer tasks
│   └── tunnels.rs             # Local (-L) / Remote (-R) / Dynamic (-D) port forwarding
└── ui/
    ├── components/
    │   ├── host_row.rs        # Figma HostRow (9:328)
    │   ├── tab_item.rs        # Figma TabItem (9:339)
    │   ├── file_row.rs        # Figma FileRow (5:18)
    │   └── action_button.rs   # Figma ActionButton (9:100)
    ├── workspace_main.rs      # Figma WorkspaceMain (5:2): TitleTabBar, BodyRow, StatusBar
    ├── host_sidebar.rs        # Tree groups, filter input, bottom nav strip
    ├── terminal_pane.rs       # PaneHeader + alacritty_terminal GPUI canvas
    ├── sftp_pane.rs           # Breadcrumb, file table, TransferBar
    ├── quick_connect.rs       # Figma QuickConnectPalette (9:102)
    ├── host_editor_drawer.rs  # Figma HostEditorDrawer (9:179)
    └── states/
        ├── empty_vault.rs     # EmptyVaultState (from 9:267)
        ├── host_key_dialog.rs # HostKeyVerifyDialog (from 9:267)
        └── error_banner.rs    # ConnectionErrorBanner (from 9:267)
```

---

## 5. Strict GPUI & UI Implementation Rules

1. **Preserve semantic PascalCase names:** Structs and GPUI element IDs should mirror Figma layer names (`WorkspaceMain`, `TitleTabBar`, `HostSidebar`, `WorkspaceSplit`, `TerminalPane`, `SftpPane`, `StatusBar`, `HostRow`, `TabItem`, `FileRow`, `ActionButton`).
2. **Flexbox only:** Translate every Figma Auto Layout container into GPUI `.flex()`, `.flex_row()` / `.flex_col()`, `.gap(...)`, `.p(...)`, `.flex_1()`, `.w(...)`, `.h(...)`. Do not use absolute positioning except for modal/drawer overlays (`QuickConnectPalette`, `HostEditorDrawer`, `HostKeyVerifyDialog`) and tiny status indicators where required.
3. **1px hairline aesthetics:** All dividers and borders use `px(1.0)` with `border/subtle` (or `border/focus` when focused). No heavy drop shadows, blur blobs, or bloated padding.
4. **Tokio ↔ GPUI concurrency contract:**
   - Spawn a dedicated background `tokio::runtime::Runtime` at startup.
   - SSH/SFTP tasks run exclusively on Tokio and communicate back via bounded `async_channel` / `tokio::sync::mpsc` streams consumed inside GPUI `cx.spawn(...)` foreground tasks.
   - Batch terminal screen repaints (coalesce incoming SSH bytes per frame / ~8ms cap) before calling `cx.notify()` so high-throughput output (`cat` / `journalctl`) never stalls UI input.
5. **Keyboard-first UX:** Define typed GPUI `actions!` for every primary shortcut and bind them via `KeyContext`:
   - `Cmd/Ctrl+K`: Toggle `QuickConnectPalette`
   - `Cmd/Ctrl+T`: New tab / Quick Connect
   - `Cmd/Ctrl+W`: Close active tab/pane
   - `Cmd/Ctrl+B`: Toggle `HostSidebar`
   - `Cmd/Ctrl+Shift+E`: Toggle `SftpPane`
   - `Cmd/Ctrl+D` / `Cmd/Ctrl+Shift+D`: Split terminal pane
   - `Esc`: Close active modal/drawer and return focus to active terminal.
6. **Security hygiene:**
   - Never silently auto-trust unknown SSH host keys. Pause the handshake, display `HostKeyVerifyDialog` with the exact SHA-256 fingerprint, and require explicit **Trust & Connect** or **Reject**.
   - Never log credentials, key material, or decrypted vault contents.

---

## 6. Phased Execution Plan

Work through phases strictly in order. Do not start the next phase until the current phase compiles cleanly and passes its verification gates.

### Phase 0 — Bootstrap & Design Token Extraction

- Initialize Cargo project, pin `gpui`, `gpui-component`, `tokio`, `russh`, `russh-sftp`, `alacritty_terminal`, `rusqlite`, `keyring`.
- Query Figma MCP (`Xufl9HkQjFqskj1VzhsClE`) for `Theme` and `Metrics` variables and generate `src/theme/tokens.rs` with full `Dark` and `Light` structs.
- Bundle/register **Inter** and **JetBrains Mono** fonts and verify an empty GPUI window opens with the `bg/window` token.

### Phase 1 — Static UI Shell & Component Library (Design Fidelity)

- Pull `get_design_context` for `5:3`, `5:2`, `9:102`, `9:179`, and `9:267`.
- Implement `HostRow`, `TabItem`, `FileRow`, and `ActionButton` with all Figma variants (`Default`, `Hover`, `Selected`, `Inactive`, `Active`, `Disconnected`).
- Assemble `WorkspaceMain`, `QuickConnectPalette`, `HostEditorDrawer`, `EmptyVaultState`, `HostKeyVerifyDialog`, and `ConnectionErrorBanner` backed by mock state.
- Wire sidebar toggle, SFTP drawer toggle, `Cmd/Ctrl+K` palette toggle, Host Editor drawer open/close, and Dark/Light theme switching.

### Phase 2 — Local Vault, `~/.ssh/config` Import & Host Management

- Implement `storage/vault.rs`, `storage/keyring.rs`, and `storage/ssh_config.rs`.
- Wire `HostSidebar` tree groups, real-time host/tag filtering, `EmptyVaultState` actions ("Add Host" and "Import `~/.ssh/config`"), and full CRUD in `HostEditorDrawer`.
- Wire `QuickConnectPalette` fuzzy search across saved hosts, recent sessions, ad-hoc `user@host[:port]` strings, and snippets.

### Phase 3 — Real SSH Sessions & GPUI Terminal Canvas

- Implement `ssh/runtime.rs`, `ssh/client.rs`, and `ssh/session.rs` using `russh` + `alacritty_terminal`.
- Wire authentication cascade (SSH Agent → Key file + optional passphrase prompt → Password), `ProxyJump`, and `HostEditorDrawer`'s **Test Connection** button.
- Wire `HostKeyVerifyDialog` to the `russh::client::Handler::check_server_key` handshake hook via a oneshot channel.
- Wire `ConnectionErrorBanner` with actionable **Edit Auth** recovery.
- Implement `TerminalPane` GPU rendering: keyboard input (including Ctrl/Alt/Function/Arrow sequences), PTY resize on layout change, scrollback wheel, copy/paste, and live latency/dimensions in `StatusBar`.

### Phase 4 — Live SFTP Browser & Transfer Bar

- Open an SFTP subsystem channel per active SSH session (`ssh/sftp.rs`).
- Wire `SftpPane`: clickable breadcrumb navigation, hidden-files toggle, refresh, sorting, `FileRow` rendering (Name, Size, Perms, Modified), drag-and-drop or file-picker upload, and download to local disk.
- Wire `TransferBar` with live progress percentage, speed, cancel action, and non-blocking concurrent transfers.

### Phase 5 — Split Panes, Snippets, Tunnels & Polish

- Wire recursive/horizontal+vertical split panes inside `WorkspaceSplit` with active-pane focus borders (`border/focus`).
- Wire the bottom sidebar navigation views (`Hosts`, `Keychain`, `Snippets`, `Port Forwards`).
- Implement Snippet execution (send to active terminal or broadcast) and active tunnel count in `StatusBar`.

---

## 7. Verification & Definition of Done

Before declaring any phase or task complete, run and pass all checks:

1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test` (include unit tests for `~/.ssh/config` parsing, vault encryption/decryption, host key fingerprint formatting, and SFTP path joining)
4. **Visual check:** Confirm layout matches the corresponding Figma node (`get_screenshot`) in both **Dark** and **Light** modes with zero clipped text, broken Flexbox overflow, or hardcoded colors.
5. **Summary report:** After each phase, summarize files changed, any deviations from Figma or crate API constraints, and exact manual test steps.
