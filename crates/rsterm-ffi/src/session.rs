use std::{
    collections::HashMap,
    path::PathBuf,
    ptr, slice,
    sync::{Arc, Mutex, OnceLock},
};

use rsterm::{
    domain::{
        host::{Host, RecordId},
        quick_connect::parse_destination_with_default_port,
        settings::Osc52Mode,
        theme::TerminalPalette,
        trace::{HandshakeTrace, sanitize_trace_message},
    },
    ssh::{
        local_pty::LocalShellRequest,
        runtime::{
            ConnectionRequest, ConnectionState, SessionAccess, SessionControl, SessionEvent,
            SessionEvents, SshClient, SshRuntime,
        },
        sftp::SftpAccess,
        terminal::{
            CellPosition, KeyStroke, MouseButtonKind, MouseEventKind, MouseModifiers, SearchQuery,
            SelectionMode, TermMode, TerminalCommand, TerminalFrame, TerminalMouseEvent,
            TerminalOptions, TerminalSize, encode_key, link_at,
        },
    },
    storage::keyring::Secret,
};
use serde::Serialize;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::{
    FfiResult, RstermBytes, RstermVaultHandle,
    grid::{self, RstermCell, RstermGridHeader},
    guard,
    tunnels::{ActiveForwardDto, ActiveTunnel},
    utf8, with_vault,
};

static RUNTIME: OnceLock<Result<SshRuntime, std::io::Error>> = OnceLock::new();

pub(crate) fn shared_runtime() -> FfiResult<&'static SshRuntime> {
    RUNTIME
        .get_or_init(|| SshRuntime::new(None))
        .as_ref()
        .map_err(|error| error.to_string().into())
}

/// Opaque SSH or local shell session. Close only after all concurrent calls have finished.
#[repr(C)]
pub struct RstermSessionHandle {
    _opaque: u8,
}

enum SessionKind {
    Ssh {
        host: Host,
        saved_id: Option<RecordId>,
    },
    Local {
        request: LocalShellRequest,
    },
}

pub(crate) struct Session {
    client: SshClient,
    kind: SessionKind,
    size: TerminalSize,
    control: SessionControl,
    events: SessionEvents,
    host_key: Option<oneshot::Sender<bool>>,
    credential: Option<oneshot::Sender<Option<Secret>>>,
    trace: HandshakeTrace,
    frame: Option<Arc<TerminalFrame>>,
    generation: u64,
    palette: TerminalPalette,
    options: TerminalOptions,
    tunnels: HashMap<u64, ActiveTunnel>,
    next_tunnel_id: u64,
}

impl Session {
    pub(crate) fn is_local(&self) -> bool {
        matches!(self.kind, SessionKind::Local { .. })
    }

    pub(crate) fn sftp_access(&self) -> SftpAccess {
        self.control.sftp()
    }

    pub(crate) fn access(&self) -> SessionAccess {
        self.control.access()
    }

    pub(crate) fn next_tunnel_id(&mut self) -> u64 {
        let id = self.next_tunnel_id;
        self.next_tunnel_id += 1;
        id
    }

    pub(crate) fn insert_tunnel(&mut self, tunnel: ActiveTunnel) {
        self.tunnels.insert(tunnel.id, tunnel);
    }

    pub(crate) fn remove_tunnel(&mut self, id: u64) -> bool {
        self.tunnels.remove(&id).is_some()
    }

    pub(crate) fn list_tunnels(&self) -> Vec<ActiveForwardDto> {
        let mut items: Vec<_> = self.tunnels.values().map(ActiveTunnel::to_dto).collect();
        items.sort_by_key(|item| item.id);
        items
    }
    fn start_kind(
        client: &SshClient,
        kind: &SessionKind,
        size: TerminalSize,
    ) -> (SessionControl, SessionEvents) {
        match kind {
            SessionKind::Ssh { host, saved_id } => {
                Self::start(client, host, *saved_id, size, false)
            }
            SessionKind::Local { request } => client.start_local(request.clone(), size),
        }
    }

    fn start(
        client: &SshClient,
        host: &Host,
        saved_id: Option<RecordId>,
        size: TerminalSize,
        sftp_only: bool,
    ) -> (SessionControl, SessionEvents) {
        let start = if sftp_only {
            SshClient::start_sftp
        } else {
            SshClient::start
        };
        start(
            client,
            ConnectionRequest {
                host: host.clone(),
                saved_id,
                jump_host_id: None,
                startup_command: None,
                inline_secret: None,
                probe: false,
            },
            size,
        )
    }

    fn send(&self, command: TerminalCommand) -> FfiResult<bool> {
        if self.control.command(command) {
            Ok(true)
        } else {
            Err("The session is closed or its input queue is full.".into())
        }
    }

    fn refresh_frame(&mut self) {
        let current = self.events.frames.borrow();
        if let Some(frame) = current.as_ref()
            && self
                .frame
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, frame))
        {
            self.frame = Some(Arc::clone(frame));
            self.generation = self.generation.wrapping_add(1).max(1);
        }
    }
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Event {
    Connecting,
    HostKeyPrompt {
        endpoint: String,
        fingerprint: String,
        algorithm: String,
    },
    CredentialPrompt {
        endpoint: String,
        prompt: &'static str,
    },
    Connected {
        endpoint: String,
        authentication: &'static str,
        latency_ms: u64,
    },
    Disconnected {
        reason: String,
    },
    Error {
        message: String,
        trace: String,
    },
    Title {
        text: Option<String>,
    },
    Clipboard {
        text: String,
    },
    Cwd {
        text: String,
    },
    Bell,
    Latency {
        latency_ms: u64,
    },
    InputWarning {
        message: &'static str,
    },
}

pub(crate) unsafe fn with_session<T>(
    handle: *mut RstermSessionHandle,
    operation: impl FnOnce(&mut Session) -> FfiResult<T>,
) -> FfiResult<T> {
    let mutex =
        unsafe { handle.cast::<Mutex<Session>>().as_ref() }.ok_or("The session handle is null.")?;
    let mut session = mutex.lock().map_err(|_| "The session is unavailable.")?;
    operation(&mut session)
}

pub(crate) unsafe fn start_standalone_for_saved(
    vault: *mut RstermVaultHandle,
    id: RecordId,
) -> FfiResult<(SessionControl, SessionEvents)> {
    unsafe { start_standalone(vault, Destination::Saved(id)) }
}

pub(crate) unsafe fn start_standalone_for_adhoc(
    vault: *mut RstermVaultHandle,
    host: Host,
) -> FfiResult<(SessionControl, SessionEvents)> {
    unsafe { start_standalone(vault, Destination::Adhoc(Box::new(host))) }
}

pub(crate) unsafe fn parse_adhoc(vault: *mut RstermVaultHandle, input: &str) -> FfiResult<Host> {
    let port = unsafe {
        with_vault(vault, |state| {
            Ok(state.vault.app_settings()?.default_ssh_port)
        })
    }?;
    parse_destination_with_default_port(input, port)
        .ok_or_else(|| "Enter a destination such as user@host:22.".into())
}

unsafe fn start_standalone(
    vault: *mut RstermVaultHandle,
    destination: Destination,
) -> FfiResult<(SessionControl, SessionEvents)> {
    unsafe {
        with_vault(vault, |state| {
            let settings = state.vault.app_settings()?;
            let (host, saved_id) = match destination {
                Destination::Saved(id) => {
                    let entry = state
                        .vault
                        .snapshot()?
                        .effective_host(id)
                        .ok_or("The saved host no longer exists.")?;
                    (entry.host, Some(id))
                }
                Destination::Adhoc(host) => (*host, None),
            };
            let runtime = RUNTIME
                .get_or_init(|| SshRuntime::new(None))
                .as_ref()
                .map_err(|error| error.to_string())?;
            let options = TerminalOptions::from(&settings);
            let client = runtime.client_with_settings(
                state.path.clone(),
                settings.keepalive_seconds,
                options,
            );
            Ok(Session::start(&client, &host, saved_id, size(80, 24), true))
        })
    }
}

fn size(cols: u16, rows: u16) -> TerminalSize {
    let cols = cols.clamp(2, 512);
    let rows = rows.clamp(1, 256);
    TerminalSize {
        cols,
        rows,
        width: cols * 8,
        height: rows * 20,
    }
}

enum Destination {
    Saved(RecordId),
    Adhoc(Box<Host>),
}

unsafe fn open(
    vault: *mut RstermVaultHandle,
    destination: Destination,
    size: TerminalSize,
) -> FfiResult<*mut RstermSessionHandle> {
    unsafe {
        with_vault(vault, |state| {
            let settings = state.vault.app_settings()?;
            let (host, saved_id) = match destination {
                Destination::Saved(id) => {
                    let entry = state
                        .vault
                        .snapshot()?
                        .effective_host(id)
                        .ok_or("The saved host no longer exists.")?;
                    (entry.host, Some(id))
                }
                Destination::Adhoc(host) => (*host, None),
            };
            let runtime = shared_runtime()?;
            let options = TerminalOptions::from(&settings);
            let client = runtime.client_with_settings(
                state.path.clone(),
                settings.keepalive_seconds,
                options,
            );
            let palette = settings
                .resolved_terminal_theme(host.overrides.terminal_theme.as_deref())
                .terminal;
            let kind = SessionKind::Ssh { host, saved_id };
            let (control, events) = Session::start_kind(&client, &kind, size);
            Ok(Box::into_raw(Box::new(Mutex::new(Session {
                client,
                kind,
                size,
                control,
                events,
                host_key: None,
                credential: None,
                trace: HandshakeTrace::default(),
                frame: None,
                generation: 0,
                palette,
                options,
                tunnels: HashMap::new(),
                next_tunnel_id: 1,
            })))
            .cast())
        })
    }
}

/// Opens a local interactive shell via `portable-pty` feeding into the identical
/// `alacritty_terminal` grid, resize, search, scrollback, and OSC pipeline as SSH.
///
/// When `shell_len == 0`, honors `AppSettings.local_shell_override` or auto-detects the OS shell.
/// When `cwd_len == 0`, starts in the user's home directory.
///
/// # Safety
/// The vault must be live. Nonempty buffers must address readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_open_local(
    vault: *mut RstermVaultHandle,
    shell_ptr: *const u8,
    shell_len: usize,
    cwd_ptr: *const u8,
    cwd_len: usize,
    cols: u16,
    rows: u16,
) -> *mut RstermSessionHandle {
    guard(ptr::null_mut(), || {
        let explicit_shell = if shell_len == 0 {
            None
        } else {
            let s = unsafe { utf8(shell_ptr, shell_len) }?;
            let trimmed = s.trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        let cwd = if cwd_len == 0 {
            None
        } else {
            let dir = unsafe { utf8(cwd_ptr, cwd_len) }?;
            let trimmed = dir.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        };
        let initial_size = size(cols, rows);
        unsafe {
            with_vault(vault, |state| {
                let settings = state.vault.app_settings()?;
                let shell = explicit_shell.or_else(|| {
                    let configured = settings.local_shell_override.trim();
                    (!configured.is_empty()).then(|| configured.to_owned())
                });
                let runtime = shared_runtime()?;
                let options = TerminalOptions::from(&settings);
                let client = runtime.client_with_settings(
                    state.path.clone(),
                    settings.keepalive_seconds,
                    options,
                );
                let palette = settings.resolved_terminal_theme(None).terminal;
                let kind = SessionKind::Local {
                    request: LocalShellRequest { shell, cwd },
                };
                let (control, events) = Session::start_kind(&client, &kind, initial_size);
                Ok(Box::into_raw(Box::new(Mutex::new(Session {
                    client,
                    kind,
                    size: initial_size,
                    control,
                    events,
                    host_key: None,
                    credential: None,
                    trace: HandshakeTrace::default(),
                    frame: None,
                    generation: 0,
                    palette,
                    options,
                    tunnels: HashMap::new(),
                    next_tunnel_id: 1,
                })))
                .cast())
            })
        }
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_set_osc52(
    handle: *mut RstermSessionHandle,
    writes: bool,
) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            let mut options = session.options;
            options.osc52_clipboard = if writes {
                Osc52Mode::AllowWrite
            } else {
                Osc52Mode::Disabled
            };
            session.send(TerminalCommand::ApplyOptions(options))?;
            session.client.set_terminal_options(options);
            session.options = options;
            Ok(true)
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_get_osc52(handle: *mut RstermSessionHandle) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            Ok(session.options.osc52_clipboard == Osc52Mode::AllowWrite)
        })
    })
}

/// Updates the default 16 ANSI colors from 0xRRGGBB entries.
///
/// # Safety
/// The handle must remain live. A non-null palette must address 16 aligned u32 values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_set_palette(
    handle: *mut RstermSessionHandle,
    palette: *const u32,
) -> bool {
    guard(false, || unsafe {
        if palette.is_null() {
            return Err("The ANSI palette is null.".into());
        }
        let colors = slice::from_raw_parts(palette, 16);
        with_session(handle, |session| {
            if session.palette.ansi != colors {
                session.palette.ansi.copy_from_slice(colors);
                session.generation = session.generation.wrapping_add(1).max(1);
            }
            Ok(true)
        })
    })
}

/// # Safety
/// The vault must be live. The input must address host_id_len bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_connect(
    vault: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
    cols: u16,
    rows: u16,
) -> *mut RstermSessionHandle {
    guard(ptr::null_mut(), || {
        let id = unsafe { utf8(host_id_ptr, host_id_len) }?
            .parse::<RecordId>()
            .map_err(|_| "Invalid saved host ID.")?;
        unsafe { open(vault, Destination::Saved(id), size(cols, rows)) }
    })
}

/// Opens user@host[:port]. Agent forwarding requires forward_agent=true.
///
/// # Safety
/// The vault must be live. The input must address destination_len bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_connect_adhoc(
    vault: *mut RstermVaultHandle,
    destination_ptr: *const u8,
    destination_len: usize,
    cols: u16,
    rows: u16,
    forward_agent: bool,
) -> *mut RstermSessionHandle {
    guard(ptr::null_mut(), || {
        let input = unsafe { utf8(destination_ptr, destination_len) }?;
        let mut host = unsafe { parse_adhoc(vault, &input)? };
        host.forward_agent = forward_agent;
        unsafe { open(vault, Destination::Adhoc(Box::new(host)), size(cols, rows)) }
    })
}

/// Returns 0 when unchanged, -1 on failure, or -2 when the buffer is too small
/// (out_header then contains the dimensions needed for a retry).
///
/// # Safety
/// The handle must remain live. Outputs must be writable, aligned and disjoint.
/// A null out_cells is allowed only with zero capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_copy_grid(
    handle: *mut RstermSessionHandle,
    last_generation: u64,
    out_header: *mut RstermGridHeader,
    out_cells: *mut RstermCell,
    cell_capacity: usize,
) -> i32 {
    guard(-1, || unsafe {
        with_session(handle, |session| {
            session.refresh_frame();
            if session.generation == last_generation {
                return Ok(0);
            }
            let Some(frame) = &session.frame else {
                return Ok(0);
            };
            let header = RstermGridHeader::for_frame(frame, session.generation);
            let count = header.cell_count();
            if out_header.is_null() || (out_cells.is_null() && cell_capacity != 0) {
                return Err("Invalid grid buffer.".into());
            }
            out_header.write(header);
            if cell_capacity < count {
                return Ok(-2);
            }
            grid::pack(
                frame,
                &session.palette,
                slice::from_raw_parts_mut(out_cells, count),
            );
            Ok(count as i32)
        })
    })
}

/// # Safety
/// The handle must remain live. Input must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_send_bytes(
    handle: *mut RstermSessionHandle,
    ptr: *const u8,
    len: usize,
) -> bool {
    guard(false, || unsafe {
        if len == 0 {
            return Ok(true);
        }
        if ptr.is_null() || len > 1024 * 1024 {
            return Err("Invalid terminal input buffer.".into());
        }
        let bytes = slice::from_raw_parts(ptr, len).to_vec();
        with_session(handle, |session| session.send(TerminalCommand::Raw(bytes)))
    })
}

fn modifiers(bits: u8) -> MouseModifiers {
    MouseModifiers {
        shift: bits & 1 != 0,
        alt: bits & 2 != 0,
        ctrl: bits & 4 != 0,
    }
}

fn key(name: String, text: Option<String>, bits: u8) -> KeyStroke {
    let modifiers = modifiers(bits);
    KeyStroke {
        key: name,
        text,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        shift: modifiers.shift,
    }
}

/// # Safety
/// The handle must remain live. Input must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_send_key(
    handle: *mut RstermSessionHandle,
    ptr: *const u8,
    len: usize,
    bits: u8,
) -> bool {
    guard(false, || unsafe {
        let key = key(utf8(ptr, len)?, None, bits);
        with_session(handle, |session| session.send(TerminalCommand::Key(key)))
    })
}

/// Encodes a keystroke using the same encoder as live PTY input.
///
/// # Safety
/// Each nonempty input must be readable for its specified length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_terminal_encode_key(
    name_ptr: *const u8,
    name_len: usize,
    text_ptr: *const u8,
    text_len: usize,
    bits: u8,
    application_cursor: bool,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        let text = if text_len == 0 {
            None
        } else {
            Some(utf8(text_ptr, text_len)?)
        };
        let key = key(utf8(name_ptr, name_len)?, text, bits);
        let mode = if application_cursor {
            TermMode::APP_CURSOR
        } else {
            TermMode::empty()
        };
        Ok(RstermBytes::from_vec(encode_key(&key, mode)))
    })
}

/// # Safety
/// The handle must remain live. Input must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_paste(
    handle: *mut RstermSessionHandle,
    ptr: *const u8,
    len: usize,
) -> bool {
    guard(false, || unsafe {
        if len > 1024 * 1024 {
            return Err("The paste exceeds 1 MiB.".into());
        }
        let text = utf8(ptr, len)?;
        with_session(handle, |session| session.send(TerminalCommand::Paste(text)))
    })
}

/// # Safety
/// The handle must remain live. Input must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_insert_snippet(
    handle: *mut RstermSessionHandle,
    ptr: *const u8,
    len: usize,
) -> bool {
    guard(false, || unsafe {
        if len > 1024 * 1024 {
            return Err("The snippet exceeds 1 MiB.".into());
        }
        let command = utf8(ptr, len)?;
        with_session(handle, |session| {
            session.send(TerminalCommand::Snippet {
                command,
                execute: false,
            })
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_resize(
    handle: *mut RstermSessionHandle,
    cols: u16,
    rows: u16,
) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            session.size = size(cols, rows);
            session.control.resize(session.size);
            Ok(true)
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_scroll(
    handle: *mut RstermSessionHandle,
    delta_lines: i32,
) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            session.send(TerminalCommand::Scroll(delta_lines))
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_wheel(
    handle: *mut RstermSessionHandle,
    lines: i32,
    row: u16,
    col: u16,
    bits: u8,
) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            session.send(TerminalCommand::Wheel {
                lines: lines.clamp(-120, 120),
                row: row.into(),
                col: col.into(),
                modifiers: modifiers(bits),
            })
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_mouse(
    handle: *mut RstermSessionHandle,
    action: u8,
    button: u8,
    row: u16,
    col: u16,
    bits: u8,
) -> bool {
    guard(false, || unsafe {
        let button = match button {
            1 => MouseButtonKind::Middle,
            2 => MouseButtonKind::Right,
            _ => MouseButtonKind::Left,
        };
        let kind = match action {
            0 => MouseEventKind::Press(button),
            1 => MouseEventKind::Release(button),
            2 => MouseEventKind::Drag(button),
            3 => MouseEventKind::Motion,
            _ => return Err("Invalid terminal mouse action.".into()),
        };
        with_session(handle, |session| {
            session.send(TerminalCommand::Mouse(TerminalMouseEvent {
                kind,
                row: row.into(),
                col: col.into(),
                modifiers: modifiers(bits),
            }))
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_select(
    handle: *mut RstermSessionHandle,
    action: u8,
    row: u16,
    col: u16,
    right_half: bool,
) -> bool {
    guard(false, || unsafe {
        let pos = CellPosition {
            row: row.into(),
            col: col.into(),
            right_half,
        };
        let command = match action {
            0 => TerminalCommand::SelectStart {
                pos,
                mode: SelectionMode::Simple,
            },
            1 => TerminalCommand::SelectStart {
                pos,
                mode: SelectionMode::Semantic,
            },
            2 => TerminalCommand::SelectStart {
                pos,
                mode: SelectionMode::Lines,
            },
            3 => TerminalCommand::SelectUpdate(pos),
            4 => TerminalCommand::Copy,
            5 => TerminalCommand::SelectClear,
            _ => return Err("Invalid terminal selection action.".into()),
        };
        with_session(handle, |session| session.send(command))
    })
}

/// # Safety
/// The handle must remain live. Input must address query_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_search(
    handle: *mut RstermSessionHandle,
    query_ptr: *const u8,
    query_len: usize,
) -> bool {
    guard(false, || unsafe {
        if query_len > 4096 {
            return Err("The search query is too long.".into());
        }
        let command = if query_len == 0 {
            TerminalCommand::SearchClear
        } else {
            TerminalCommand::SearchSet(SearchQuery {
                pattern: utf8(query_ptr, query_len)?,
                case_sensitive: false,
            })
        };
        with_session(handle, |session| session.send(command))
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_search_step(
    handle: *mut RstermSessionHandle,
    forward: bool,
) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            session.send(TerminalCommand::SearchStep { forward })
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_link_at(
    handle: *mut RstermSessionHandle,
    generation: u64,
    row: u16,
    col: u16,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_session(handle, |session| {
            if session.generation != generation {
                return Ok(RstermBytes::EMPTY);
            }
            Ok(session
                .frame
                .as_ref()
                .and_then(|frame| link_at(&frame.links, row.into(), col.into()))
                .map_or(RstermBytes::EMPTY, |link| {
                    RstermBytes::from_vec(link.uri.as_bytes().to_vec())
                }))
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_reconnect(handle: *mut RstermSessionHandle) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            let (control, events) =
                Session::start_kind(&session.client, &session.kind, session.size);
            session.control = control;
            session.events = events;
            session.frame = None;
            session.trace = HandshakeTrace::default();
            session.host_key = None;
            session.credential = None;
            session.tunnels.clear();
            Ok(true)
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_respond_host_key(
    handle: *mut RstermSessionHandle,
    trust: bool,
) -> bool {
    guard(false, || unsafe {
        with_session(handle, |session| {
            let reply = session
                .host_key
                .take()
                .ok_or("There is no pending host-key prompt.")?;
            reply
                .send(trust)
                .map_err(|_| "The host-key prompt expired.")?;
            Ok(true)
        })
    })
}

/// # Safety
/// The handle must remain live. Input must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_respond_credential(
    handle: *mut RstermSessionHandle,
    ptr: *const u8,
    len: usize,
    submit: bool,
) -> bool {
    guard(false, || unsafe {
        if len > 64 * 1024 || (len != 0 && ptr.is_null()) {
            return Err("Invalid credential buffer.".into());
        }
        let secret = submit.then(|| {
            let bytes = if len == 0 {
                Vec::new()
            } else {
                slice::from_raw_parts(ptr, len).to_vec()
            };
            Zeroizing::new(bytes)
        });
        with_session(handle, |session| {
            let reply = session
                .credential
                .take()
                .ok_or("There is no pending credential prompt.")?;
            reply
                .send(secret)
                .map_err(|_| "The credential prompt expired.")?;
            Ok(true)
        })
    })
}

/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_poll_events_json(
    handle: *mut RstermSessionHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_session(handle, |session| {
            let mut events = Vec::new();
            for _ in 0..48 {
                let Ok(message) = session.events.messages.try_recv() else {
                    break;
                };
                let event = match message {
                    SessionEvent::Trace(trace) => {
                        session.trace = trace;
                        continue;
                    }
                    SessionEvent::State(ConnectionState::Connecting) => Event::Connecting,
                    SessionEvent::State(
                        ConnectionState::Authenticating | ConnectionState::WaitingForHostKey,
                    ) => continue,
                    SessionEvent::State(ConnectionState::Connected(info)) => Event::Connected {
                        endpoint: info.endpoint,
                        authentication: info.authentication.label(),
                        latency_ms: info.latency.as_millis() as u64,
                    },
                    SessionEvent::State(ConnectionState::Failed(message)) => Event::Error {
                        message: sanitize_trace_message(&message),
                        trace: session.trace.format_log(),
                    },
                    SessionEvent::State(ConnectionState::ExitedWithCode(code)) => {
                        Event::Disconnected {
                            reason: format!("Exited ({code})"),
                        }
                    }
                    SessionEvent::State(
                        state @ (ConnectionState::Exited | ConnectionState::Disconnected),
                    ) => Event::Disconnected {
                        reason: state.label().to_owned(),
                    },
                    SessionEvent::HostKey(challenge) => {
                        session.host_key = Some(challenge.decision);
                        Event::HostKeyPrompt {
                            endpoint: challenge.endpoint,
                            fingerprint: challenge.key.fingerprint,
                            algorithm: challenge.key.algorithm,
                        }
                    }
                    SessionEvent::Credential(challenge) => {
                        session.credential = Some(challenge.decision);
                        Event::CredentialPrompt {
                            endpoint: challenge.endpoint,
                            prompt: challenge.kind.label(),
                        }
                    }
                    SessionEvent::Clipboard(text) => Event::Clipboard { text },
                    SessionEvent::Title(text) => Event::Title { text },
                    SessionEvent::Latency(value) => Event::Latency {
                        latency_ms: value.as_millis() as u64,
                    },
                    SessionEvent::RemoteCwd(path) => Event::Cwd {
                        text: path.to_string(),
                    },
                    SessionEvent::Bell => Event::Bell,
                    SessionEvent::InputWarning(message) => Event::InputWarning { message },
                };
                events.push(event);
            }
            if events.is_empty() {
                Ok(RstermBytes::EMPTY)
            } else {
                Ok(RstermBytes::from_vec(serde_json::to_vec(&events)?))
            }
        })
    })
}

/// # Safety
/// Close a non-null handle once, after all calls that use it have finished.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_close(handle: *mut RstermSessionHandle) {
    guard((), || {
        if !handle.is_null() {
            drop(unsafe { Box::from_raw(handle.cast::<Mutex<Session>>()) });
        }
        Ok(())
    });
}
