use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    process::Command,
    ptr, slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use rsterm::{
    domain::{
        host::{Host, RecordId},
        quick_connect::parse_destination,
        trace::{HandshakeTrace, sanitize_trace_message},
        transfer::{
            RemotePath, SftpEntry, SftpKind, SftpSort, TransferDirection, TransferId,
            TransferProgress, TransferStatus, format_permissions, remote_path::display_name,
        },
    },
    sftp::edit_watch::{
        ContentFingerprint, EDIT_DEBOUNCE, EditWatchSession, MAX_LOCAL_EDIT_BYTES,
        PendingEditUpload, spawn_custom_editor,
    },
    ssh::{
        runtime::{ConnectionState, SessionControl, SessionEvent, SessionEvents},
        sftp::{SftpAccess, SftpClient, TransferControl, TransferRequest},
    },
    storage::keyring::Secret,
};
use serde::Serialize;
use tokio::sync::{oneshot, watch};
use zeroize::Zeroizing;

use crate::{
    FfiResult, RstermBytes, RstermVaultHandle, guard,
    session::{self, RstermSessionHandle, with_session},
    utf8,
};

static SFTP_SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Opaque SFTP handle sharing an active SSH session or owning a standalone SSH connection.
#[repr(C)]
pub struct RstermSftpHandle {
    _opaque: u8,
}

struct ActiveTransfer {
    id: u64,
    _control: TransferControl,
    progress: watch::Receiver<TransferProgress>,
    remote_dir: Option<String>,
    edit_id: Option<u64>,
    edit_digest: Option<ContentFingerprint>,
    last_bytes: u64,
    last_status: String,
    finished: bool,
}

struct SftpState {
    access: SftpAccess,
    _standalone_control: Option<SessionControl>,
    standalone_events: Option<SessionEvents>,
    host_key: Option<oneshot::Sender<bool>>,
    credential: Option<oneshot::Sender<Option<Secret>>>,
    trace: HandshakeTrace,
    client: Option<SftpClient>,
    transfers: HashMap<u64, ActiveTransfer>,
    next_transfer_id: u64,
    edit_watch: EditWatchSession,
    pending_edit_changes: Arc<Mutex<HashMap<u64, Instant>>>,
    events: VecDeque<SftpEventDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SftpEntryDto {
    name: String,
    path: String,
    kind: &'static str,
    symlink_target: Option<String>,
    size: Option<u64>,
    permissions: Option<u32>,
    permissions_text: Option<String>,
    modified: Option<u32>,
    hidden: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SftpListingDto {
    path: String,
    entries: Vec<SftpEntryDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartedTransferDto {
    id: u64,
    name: String,
    direction: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartedEditDto {
    edit_id: u64,
    display_name: String,
    remote_path: String,
    local_path: String,
    status: &'static str,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SftpEventDto {
    Connecting,
    Connected {
        endpoint: String,
    },
    Disconnected {
        reason: &'static str,
    },
    HostKeyPrompt {
        endpoint: String,
        fingerprint: String,
        algorithm: String,
    },
    CredentialPrompt {
        endpoint: String,
        prompt: &'static str,
    },
    Error {
        message: String,
        trace: String,
    },
    TransferProgress {
        id: u64,
        name: String,
        direction: &'static str,
        status: &'static str,
        bytes: u64,
        total: Option<u64>,
        bytes_per_second: f64,
        error: Option<String>,
    },
    DirectoryInvalidated {
        path: String,
    },
    EditStatus {
        edit_id: u64,
        display_name: String,
        remote_path: String,
        local_path: String,
        status: &'static str,
        message: String,
    },
}

impl SftpState {
    fn new(access: SftpAccess, standalone: Option<(SessionControl, SessionEvents)>) -> Self {
        let session_num = SFTP_SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pending_edit_changes = Arc::new(Mutex::new(HashMap::new()));
        let change_sink = Arc::clone(&pending_edit_changes);
        let edit_watch = EditWatchSession::new(session_num, move |edit_id| {
            if let Ok(mut guard) = change_sink.lock() {
                guard.insert(edit_id, Instant::now());
            }
        });
        let (control, events) = match standalone {
            Some((c, e)) => (Some(c), Some(e)),
            None => (None, None),
        };
        Self {
            access,
            _standalone_control: control,
            standalone_events: events,
            host_key: None,
            credential: None,
            trace: HandshakeTrace::default(),
            client: None,
            transfers: HashMap::new(),
            next_transfer_id: 1,
            edit_watch,
            pending_edit_changes,
            events: VecDeque::new(),
        }
    }

    fn run_async<T: Send + 'static>(
        &self,
        fut: impl Future<Output = T> + Send + 'static,
    ) -> FfiResult<T> {
        let (tx, rx) = oneshot::channel();
        self.access.spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx.blocking_recv()
            .map_err(|_| "The SFTP worker stopped before responding.".into())
    }

    fn ensure_client(&mut self) -> FfiResult<SftpClient> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        let access = self.access.clone();
        let client = self
            .run_async(async move { access.open().await })?
            .map_err(|err| err.to_string())?;
        self.client = Some(client.clone());
        Ok(client)
    }

    fn queue_edit_upload(&mut self, pending: PendingEditUpload) {
        let Ok(client) = self.ensure_client() else {
            let reason = "The SSH session is not connected.".to_owned();
            if let Some((name, local)) = self
                .edit_watch
                .mark_upload_failed(pending.edit_id, reason.clone())
            {
                self.events.push_back(SftpEventDto::EditStatus {
                    edit_id: pending.edit_id,
                    display_name: name,
                    remote_path: pending.remote_path.to_string(),
                    local_path: local.display().to_string(),
                    status: "failed",
                    message: reason,
                });
            }
            return;
        };
        let id = self.next_transfer_id;
        self.next_transfer_id += 1;
        let parent_dir = pending.remote_path.parent().map(|p| p.to_string());
        let (control, progress) = self.access.start_transfer(
            client,
            TransferId(id),
            TransferRequest::UploadOverwrite {
                local: pending.local_path.clone(),
                remote: pending.remote_path.clone(),
                name: pending.display_name.clone(),
            },
        );
        self.transfers.insert(
            id,
            ActiveTransfer {
                id,
                _control: control,
                progress,
                remote_dir: parent_dir,
                edit_id: Some(pending.edit_id),
                edit_digest: Some(pending.digest),
                last_bytes: 0,
                last_status: String::new(),
                finished: false,
            },
        );
        self.events.push_back(SftpEventDto::EditStatus {
            edit_id: pending.edit_id,
            display_name: pending.display_name.clone(),
            remote_path: pending.remote_path.to_string(),
            local_path: pending.local_path.display().to_string(),
            status: "uploading",
            message: format!("Uploading {}…", pending.display_name),
        });
    }

    fn poll_standalone_events(&mut self) {
        let Some(events) = self.standalone_events.as_mut() else {
            return;
        };
        for _ in 0..32 {
            let Ok(message) = events.messages.try_recv() else {
                break;
            };
            match message {
                SessionEvent::Trace(trace) => self.trace = trace,
                SessionEvent::State(ConnectionState::Connecting) => {
                    self.events.push_back(SftpEventDto::Connecting);
                }
                SessionEvent::State(ConnectionState::Connected(info)) => {
                    self.events.push_back(SftpEventDto::Connected {
                        endpoint: info.endpoint,
                    });
                }
                SessionEvent::State(ConnectionState::Failed(msg)) => {
                    self.client = None;
                    self.events.push_back(SftpEventDto::Error {
                        message: sanitize_trace_message(&msg),
                        trace: self.trace.format_log(),
                    });
                }
                SessionEvent::State(
                    state @ (ConnectionState::Exited | ConnectionState::Disconnected),
                ) => {
                    self.client = None;
                    self.events.push_back(SftpEventDto::Disconnected {
                        reason: state.label(),
                    });
                }
                SessionEvent::HostKey(challenge) => {
                    self.host_key = Some(challenge.decision);
                    self.events.push_back(SftpEventDto::HostKeyPrompt {
                        endpoint: challenge.endpoint,
                        fingerprint: challenge.key.fingerprint,
                        algorithm: challenge.key.algorithm,
                    });
                }
                SessionEvent::Credential(challenge) => {
                    self.credential = Some(challenge.decision);
                    self.events.push_back(SftpEventDto::CredentialPrompt {
                        endpoint: challenge.endpoint,
                        prompt: challenge.kind.label(),
                    });
                }
                _ => {}
            }
        }
    }

    fn poll_debounced_edits(&mut self) {
        let ready: Vec<u64> = {
            let Ok(mut map) = self.pending_edit_changes.lock() else {
                return;
            };
            let now = Instant::now();
            let due: Vec<u64> = map
                .iter()
                .filter_map(|(&id, &when)| {
                    (now.duration_since(when) >= EDIT_DEBOUNCE).then_some(id)
                })
                .collect();
            for id in &due {
                map.remove(id);
            }
            due
        };

        for edit_id in ready {
            match self.edit_watch.check_file_changed(edit_id) {
                Ok(Some(pending)) => self.queue_edit_upload(pending),
                Ok(None) => {}
                Err(error) => {
                    let msg = error.to_string();
                    if let Some(entry) = self.edit_watch.entry(edit_id) {
                        let remote_path = entry.remote_path.to_string();
                        if let Some((name, local)) =
                            self.edit_watch.mark_upload_failed(edit_id, msg.clone())
                        {
                            self.events.push_back(SftpEventDto::EditStatus {
                                edit_id,
                                display_name: name,
                                remote_path,
                                local_path: local.display().to_string(),
                                status: "failed",
                                message: msg,
                            });
                        }
                    }
                }
            }
        }
    }

    fn poll_transfers(&mut self) {
        let mut completed_ids = Vec::new();
        let mut invalidated_dirs = Vec::new();
        let mut edit_outcomes: Vec<(u64, Option<ContentFingerprint>, Result<(), String>)> =
            Vec::new();

        for (&id, transfer) in &mut self.transfers {
            let p = transfer.progress.borrow().clone();
            let (status_str, error_msg) = match &p.status {
                TransferStatus::Queued => ("queued", None),
                TransferStatus::Active => ("active", None),
                TransferStatus::Completed => ("completed", None),
                TransferStatus::Cancelled => ("cancelled", None),
                TransferStatus::Failed(err) => ("failed", Some(err.clone())),
            };
            if p.bytes != transfer.last_bytes || status_str != transfer.last_status {
                transfer.last_bytes = p.bytes;
                transfer.last_status = status_str.to_owned();
                self.events.push_back(SftpEventDto::TransferProgress {
                    id: transfer.id,
                    name: p.name.clone(),
                    direction: match p.direction {
                        TransferDirection::Upload => "upload",
                        TransferDirection::Download => "download",
                    },
                    status: status_str,
                    bytes: p.bytes,
                    total: p.total,
                    bytes_per_second: p.bytes_per_second,
                    error: error_msg.clone(),
                });
            }
            if !p.status.is_running() && !transfer.finished {
                transfer.finished = true;
                completed_ids.push(id);
                if p.status == TransferStatus::Completed
                    && let Some(dir) = transfer.remote_dir.clone()
                {
                    invalidated_dirs.push(dir);
                }
                if let Some(edit_id) = transfer.edit_id {
                    let outcome = match p.status {
                        TransferStatus::Completed => Ok(()),
                        TransferStatus::Cancelled => Err("Upload cancelled.".into()),
                        TransferStatus::Failed(reason) => Err(reason),
                        _ => Err("Upload did not complete.".into()),
                    };
                    edit_outcomes.push((edit_id, transfer.edit_digest, outcome));
                }
            }
        }

        for id in completed_ids {
            self.transfers.remove(&id);
        }
        for dir in invalidated_dirs {
            self.events
                .push_back(SftpEventDto::DirectoryInvalidated { path: dir });
        }
        for (edit_id, digest, outcome) in edit_outcomes {
            let Some(remote_path) = self
                .edit_watch
                .entry(edit_id)
                .map(|e| e.remote_path.to_string())
            else {
                continue;
            };
            let local_path = self
                .edit_watch
                .entry(edit_id)
                .map(|e| e.local_path.display().to_string())
                .unwrap_or_default();
            match outcome {
                Ok(()) => {
                    if let Some(digest) = digest
                        && let Some(name) = self.edit_watch.mark_upload_succeeded(edit_id, digest)
                    {
                        self.events.push_back(SftpEventDto::EditStatus {
                            edit_id,
                            display_name: name.clone(),
                            remote_path,
                            local_path,
                            status: "uploaded",
                            message: format!("Uploaded {name}"),
                        });
                    }
                }
                Err(reason) => {
                    if let Some((name, local)) =
                        self.edit_watch.mark_upload_failed(edit_id, reason.clone())
                    {
                        self.events.push_back(SftpEventDto::EditStatus {
                            edit_id,
                            display_name: name,
                            remote_path,
                            local_path: local.display().to_string(),
                            status: "failed",
                            message: reason,
                        });
                    }
                }
            }
        }
    }
}

unsafe fn with_sftp<T>(
    handle: *mut RstermSftpHandle,
    operation: impl FnOnce(&mut SftpState) -> FfiResult<T>,
) -> FfiResult<T> {
    let mutex =
        unsafe { handle.cast::<Mutex<SftpState>>().as_ref() }.ok_or("The SFTP handle is null.")?;
    let mut state = mutex
        .lock()
        .map_err(|_| "The SFTP session is unavailable.")?;
    operation(&mut state)
}

fn entry_to_dto(entry: SftpEntry) -> SftpEntryDto {
    let hidden = entry.hidden();
    let (kind, symlink_target) = match entry.kind {
        SftpKind::Directory => ("directory", None),
        SftpKind::File => ("file", None),
        SftpKind::Symlink { target } => ("symlink", target.map(|b| display_name(&b))),
        SftpKind::Other => ("other", None),
    };
    SftpEntryDto {
        name: display_name(&entry.name),
        path: entry.path.to_string(),
        kind,
        symlink_target,
        size: entry.size,
        permissions: entry.permissions,
        permissions_text: entry.permissions.map(format_permissions),
        modified: entry.modified,
        hidden,
    }
}

fn remote_file_name(path: &RemotePath) -> Vec<u8> {
    path.as_bytes()
        .rsplit(|&b| b == b'/')
        .find(|s| !s.is_empty())
        .unwrap_or(b"item")
        .to_vec()
}

async fn remove_recursive(client: &SftpClient, target: RemotePath) -> Result<(), String> {
    let is_dir = client
        .is_directory(&target)
        .await
        .map_err(|e| e.to_string())?;
    if !is_dir {
        let entry = SftpEntry {
            name: remote_file_name(&target),
            path: target,
            kind: SftpKind::File,
            size: None,
            permissions: None,
            modified: None,
        };
        return client.remove(&entry).await.map_err(|e| e.to_string());
    }
    let mut stack = vec![(target, false)];
    while let Some((dir, visited)) = stack.pop() {
        if visited {
            let entry = SftpEntry {
                name: remote_file_name(&dir),
                path: dir,
                kind: SftpKind::Directory,
                size: None,
                permissions: None,
                modified: None,
            };
            client.remove(&entry).await.map_err(|e| e.to_string())?;
            continue;
        }
        let listing = client
            .list(dir.clone(), SftpSort::default())
            .await
            .map_err(|e| e.to_string())?;
        stack.push((dir, true));
        for child in listing.entries {
            if child.directory() {
                stack.push((child.path, false));
            } else {
                client.remove(&child).await.map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

fn launch_editor(local_path: &Path, editor_cmd: Option<&str>) -> Result<(), String> {
    if std::env::var_os("RSTERM_SKIP_EDITOR_LAUNCH").is_some() {
        return Ok(());
    }
    if let Some(custom) = editor_cmd.map(str::trim).filter(|s| !s.is_empty()) {
        return spawn_custom_editor(local_path, custom);
    }
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(local_path)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("Could not launch default editor: {err}"))
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(local_path)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("Could not launch default editor: {err}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(local_path)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("Could not launch default editor: {err}"))
    }
}

/// Opens an SFTP handle sharing an existing terminal session's SSH transport.
///
/// # Safety
/// The session handle must remain live during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_open_from_session(
    session_handle: *mut RstermSessionHandle,
) -> *mut RstermSftpHandle {
    guard(ptr::null_mut(), || unsafe {
        with_session(session_handle, |session| {
            if session.is_local() {
                return Err("SFTP is only available for SSH sessions.".into());
            }
            let state = SftpState::new(session.sftp_access(), None);
            Ok(Box::into_raw(Box::new(Mutex::new(state))).cast())
        })
    })
}

/// Opens a standalone SFTP connection for a saved host ID.
///
/// # Safety
/// The vault handle must remain live. host_id_ptr must address host_id_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_open_host(
    vault_handle: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
) -> *mut RstermSftpHandle {
    guard(ptr::null_mut(), || {
        let id = unsafe { utf8(host_id_ptr, host_id_len) }?
            .parse::<RecordId>()
            .map_err(|_| "Invalid saved host ID.")?;
        let (control, events) = unsafe { session::start_standalone_for_saved(vault_handle, id)? };
        let access = control.sftp();
        let state = SftpState::new(access, Some((control, events)));
        Ok(Box::into_raw(Box::new(Mutex::new(state))).cast())
    })
}

/// Opens a standalone SFTP connection for an ad-hoc `user@host[:port]` destination.
///
/// # Safety
/// The vault handle must remain live. dest_ptr must address dest_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_open_adhoc(
    vault_handle: *mut RstermVaultHandle,
    dest_ptr: *const u8,
    dest_len: usize,
) -> *mut RstermSftpHandle {
    guard(ptr::null_mut(), || {
        let input = unsafe { utf8(dest_ptr, dest_len) }?;
        let host: Host =
            parse_destination(&input).ok_or("Enter a destination such as user@host:22.")?;
        let (control, events) = unsafe { session::start_standalone_for_adhoc(vault_handle, host)? };
        let access = control.sftp();
        let state = SftpState::new(access, Some((control, events)));
        Ok(Box::into_raw(Box::new(Mutex::new(state))).cast())
    })
}

/// Answers a pending TOFU host-key prompt on a standalone SFTP handle.
///
/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_respond_host_key(
    handle: *mut RstermSftpHandle,
    trust: bool,
) -> bool {
    guard(false, || unsafe {
        with_sftp(handle, |state| {
            let reply = state
                .host_key
                .take()
                .ok_or("There is no pending SFTP host-key prompt.")?;
            reply
                .send(trust)
                .map_err(|_| "The SFTP host-key prompt expired.")?;
            Ok(true)
        })
    })
}

/// Answers a pending password or passphrase prompt on a standalone SFTP handle.
///
/// # Safety
/// The handle must remain live. Input must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_respond_credential(
    handle: *mut RstermSftpHandle,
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
        with_sftp(handle, |state| {
            let reply = state
                .credential
                .take()
                .ok_or("There is no pending SFTP credential prompt.")?;
            reply
                .send(secret)
                .map_err(|_| "The SFTP credential prompt expired.")?;
            Ok(true)
        })
    })
}

/// Lists a remote directory (or remote home directory when path_len == 0).
///
/// # Safety
/// The handle must remain live. When path_len > 0, path_ptr must address path_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_list_dir_json(
    handle: *mut RstermSftpHandle,
    path_ptr: *const u8,
    path_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let requested = if path_len == 0 {
            None
        } else {
            let raw = unsafe { utf8(path_ptr, path_len) }?;
            let trimmed = raw.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        unsafe {
            with_sftp(handle, |state| {
                let client = state.ensure_client()?;
                let listing = state.run_async(async move {
                    let target = match requested {
                        Some(path) => RemotePath::absolute(path).map_err(|e| e.to_string())?,
                        None => client.home().await.map_err(|e| e.to_string())?,
                    };
                    client
                        .list(target, SftpSort::default())
                        .await
                        .map_err(|e| e.to_string())
                })??;
                let dto = SftpListingDto {
                    path: listing.path.to_string(),
                    entries: listing.entries.into_iter().map(entry_to_dto).collect(),
                };
                Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
            })
        }
    })
}

/// Creates a remote directory.
///
/// # Safety
/// The handle must remain live. path_ptr must address path_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_mkdir(
    handle: *mut RstermSftpHandle,
    path_ptr: *const u8,
    path_len: usize,
) -> bool {
    guard(false, || {
        let path = RemotePath::absolute(unsafe { utf8(path_ptr, path_len) }?)?;
        unsafe {
            with_sftp(handle, |state| {
                let client = state.ensure_client()?;
                state.run_async(async move {
                    client.mkdir(&path).await.map_err(|e| e.to_string())
                })??;
                Ok(true)
            })
        }
    })
}

/// Renames a remote file or directory.
///
/// # Safety
/// The handle must remain live. Both buffers must be readable for their specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_rename(
    handle: *mut RstermSftpHandle,
    old_ptr: *const u8,
    old_len: usize,
    new_ptr: *const u8,
    new_len: usize,
) -> bool {
    guard(false, || {
        let old = RemotePath::absolute(unsafe { utf8(old_ptr, old_len) }?)?;
        let new = RemotePath::absolute(unsafe { utf8(new_ptr, new_len) }?)?;
        unsafe {
            with_sftp(handle, |state| {
                let client = state.ensure_client()?;
                state.run_async(async move {
                    client.rename(&old, &new).await.map_err(|e| e.to_string())
                })??;
                Ok(true)
            })
        }
    })
}

/// Deletes a remote file or directory (recursively when recursive == true).
///
/// # Safety
/// The handle must remain live. path_ptr must address path_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_delete(
    handle: *mut RstermSftpHandle,
    path_ptr: *const u8,
    path_len: usize,
    recursive: bool,
) -> bool {
    guard(false, || {
        let target = RemotePath::absolute(unsafe { utf8(path_ptr, path_len) }?)?;
        unsafe {
            with_sftp(handle, |state| {
                let client = state.ensure_client()?;
                state.run_async(async move {
                    if recursive {
                        remove_recursive(&client, target).await
                    } else {
                        let is_dir = client
                            .is_directory(&target)
                            .await
                            .map_err(|e| e.to_string())?;
                        let entry = SftpEntry {
                            name: remote_file_name(&target),
                            path: target,
                            kind: if is_dir {
                                SftpKind::Directory
                            } else {
                                SftpKind::File
                            },
                            size: None,
                            permissions: None,
                            modified: None,
                        };
                        client.remove(&entry).await.map_err(|e| e.to_string())
                    }
                })??;
                Ok(true)
            })
        }
    })
}

/// Queues chunked uploads for one or more local file or directory paths into `remote_dir`.
///
/// # Safety
/// The handle must remain live. Both buffers must be readable UTF-8 for their specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_upload_paths_json(
    handle: *mut RstermSftpHandle,
    local_paths_json_ptr: *const u8,
    local_paths_json_len: usize,
    remote_dir_ptr: *const u8,
    remote_dir_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let paths_json = unsafe { utf8(local_paths_json_ptr, local_paths_json_len) }?;
        let local_paths: Vec<String> = serde_json::from_str(&paths_json)?;
        if local_paths.is_empty() {
            return Err("Select at least one local file or folder to upload.".into());
        }
        let remote_dir = RemotePath::absolute(unsafe { utf8(remote_dir_ptr, remote_dir_len) }?)?;
        let remote_dir_text = remote_dir.to_string();
        unsafe {
            with_sftp(handle, |state| {
                let client = state.ensure_client()?;
                let mut started = Vec::with_capacity(local_paths.len());
                for raw_local in local_paths {
                    let local = PathBuf::from(raw_local.trim());
                    let id = state.next_transfer_id;
                    state.next_transfer_id += 1;
                    let name = local
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Upload".into());
                    let (control, progress) = state.access.start_transfer(
                        client.clone(),
                        TransferId(id),
                        TransferRequest::Upload {
                            local,
                            directory: remote_dir.clone(),
                        },
                    );
                    state.transfers.insert(
                        id,
                        ActiveTransfer {
                            id,
                            _control: control,
                            progress,
                            remote_dir: Some(remote_dir_text.clone()),
                            edit_id: None,
                            edit_digest: None,
                            last_bytes: 0,
                            last_status: String::new(),
                            finished: false,
                        },
                    );
                    started.push(StartedTransferDto {
                        id,
                        name,
                        direction: "upload",
                    });
                }
                Ok(RstermBytes::from_vec(serde_json::to_vec(&started)?))
            })
        }
    })
}

/// Queues a chunked download from `remote_path` to `local_dest_path`. Returns transfer ID or 0 on error.
///
/// # Safety
/// The handle must remain live. Both buffers must be readable UTF-8 for their specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_download(
    handle: *mut RstermSftpHandle,
    remote_path_ptr: *const u8,
    remote_path_len: usize,
    local_dest_ptr: *const u8,
    local_dest_len: usize,
) -> u64 {
    guard(0, || {
        let remote = RemotePath::absolute(unsafe { utf8(remote_path_ptr, remote_path_len) }?)?;
        let local = PathBuf::from(unsafe { utf8(local_dest_ptr, local_dest_len) }?);
        let name = remote_file_name(&remote);
        unsafe {
            with_sftp(handle, |state| {
                let client = state.ensure_client()?;
                let id = state.next_transfer_id;
                state.next_transfer_id += 1;
                let (control, progress) = state.access.start_transfer(
                    client,
                    TransferId(id),
                    TransferRequest::Download {
                        remote,
                        name,
                        local,
                    },
                );
                state.transfers.insert(
                    id,
                    ActiveTransfer {
                        id,
                        _control: control,
                        progress,
                        remote_dir: None,
                        edit_id: None,
                        edit_digest: None,
                        last_bytes: 0,
                        last_status: String::new(),
                        finished: false,
                    },
                );
                Ok(id)
            })
        }
    })
}

/// Cancels a running upload or download transfer.
///
/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_cancel_transfer(
    handle: *mut RstermSftpHandle,
    transfer_id: u64,
) -> bool {
    guard(false, || unsafe {
        with_sftp(handle, |state| {
            let transfer = state
                .transfers
                .get(&transfer_id)
                .ok_or("The transfer has already finished.")?;
            transfer._control.cancel();
            Ok(true)
        })
    })
}

/// Downloads a remote file (<= 5 MiB) into an isolated scratch directory, opens it in the configured
/// or OS default editor, and watches its parent directory with 250 ms debounce + SHA-256 change detection.
///
/// # Safety
/// The handle must remain live. Non-empty buffers must be readable UTF-8 for their specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_edit_locally(
    handle: *mut RstermSftpHandle,
    remote_path_ptr: *const u8,
    remote_path_len: usize,
    editor_cmd_ptr: *const u8,
    editor_cmd_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let remote = RemotePath::absolute(unsafe { utf8(remote_path_ptr, remote_path_len) }?)?;
        let editor_cmd = if editor_cmd_len == 0 {
            None
        } else {
            let text = unsafe { utf8(editor_cmd_ptr, editor_cmd_len) }?;
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        let remote_name = remote_file_name(&remote);
        let display_name = display_name(&remote_name);

        unsafe {
            with_sftp(handle, |state| {
                if let Some(existing) = state.edit_watch.find_by_remote(&remote) {
                    let local_path = existing.local_path.clone();
                    let edit_id = existing.id;
                    let name = existing.display_name.clone();
                    launch_editor(&local_path, editor_cmd.as_deref())?;
                    return Ok(RstermBytes::from_vec(serde_json::to_vec(
                        &StartedEditDto {
                            edit_id,
                            display_name: name,
                            remote_path: remote.to_string(),
                            local_path: local_path.display().to_string(),
                            status: "watching",
                        },
                    )?));
                }

                let client = state.ensure_client()?;
                let (edit_id, parent_dir, local_path) = state
                    .edit_watch
                    .prepare_scratch_path(&remote, &remote_name)?;
                let remote_clone = remote.clone();
                let local_clone = local_path.clone();
                state.run_async(async move {
                    client
                        .download_for_edit(&remote_clone, &local_clone, MAX_LOCAL_EDIT_BYTES)
                        .await
                        .map_err(|e| e.to_string())
                })??;
                let digest = ContentFingerprint::from_file(&local_path, MAX_LOCAL_EDIT_BYTES)?;
                state.edit_watch.register_watched_file(
                    edit_id,
                    remote.clone(),
                    display_name.clone(),
                    parent_dir,
                    local_path.clone(),
                    digest,
                )?;
                launch_editor(&local_path, editor_cmd.as_deref())?;
                state.events.push_back(SftpEventDto::EditStatus {
                    edit_id,
                    display_name: display_name.clone(),
                    remote_path: remote.to_string(),
                    local_path: local_path.display().to_string(),
                    status: "watching",
                    message: format!("Watching {display_name} for saves"),
                });
                Ok(RstermBytes::from_vec(serde_json::to_vec(
                    &StartedEditDto {
                        edit_id,
                        display_name,
                        remote_path: remote.to_string(),
                        local_path: local_path.display().to_string(),
                        status: "watching",
                    },
                )?))
            })
        }
    })
}

/// Retries uploading a failed Edit-on-Save file from its retained local scratch copy.
///
/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_retry_edit(
    handle: *mut RstermSftpHandle,
    edit_id: u64,
) -> bool {
    guard(false, || unsafe {
        with_sftp(handle, |state| {
            let pending = state.edit_watch.prepare_retry(edit_id)?;
            state.queue_edit_upload(pending);
            Ok(true)
        })
    })
}

/// Stops watching an Edit-on-Save entry (deleting cleanly synced scratch files and retaining failed copies).
///
/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_stop_edit(
    handle: *mut RstermSftpHandle,
    edit_id: u64,
) -> bool {
    guard(false, || unsafe {
        with_sftp(handle, |state| {
            let _retained = state.edit_watch.stop_watching(edit_id);
            Ok(true)
        })
    })
}

/// Drains transfer progress, directory invalidation, standalone connection, and Edit-on-Save events.
///
/// # Safety
/// The handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_poll_events_json(
    handle: *mut RstermSftpHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_sftp(handle, |state| {
            state.poll_standalone_events();
            state.poll_debounced_edits();
            state.poll_transfers();
            if state.events.is_empty() {
                return Ok(RstermBytes::EMPTY);
            }
            let drained: Vec<_> = state.events.drain(..).collect();
            Ok(RstermBytes::from_vec(serde_json::to_vec(&drained)?))
        })
    })
}

/// Closes an SFTP handle, cancelling active transfers and cleaning up synced edit scratch files.
///
/// # Safety
/// Close each non-null handle once after all concurrent calls have returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sftp_close(handle: *mut RstermSftpHandle) {
    guard((), || {
        if !handle.is_null() {
            drop(unsafe { Box::from_raw(handle.cast::<Mutex<SftpState>>()) });
        }
        Ok(())
    });
}
