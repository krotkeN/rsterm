//! C ABI for the encrypted rsterm vault. Byte buffers are owned by Rust.

mod dashboard;
mod grid;
mod keychain;
mod session;
mod sftp;
mod sync;
mod tunnels;
mod vault_crud;

use std::{
    cell::RefCell,
    env,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    ptr, slice, str,
    sync::Mutex,
};

use rsterm::{
    domain::{host::RecordId, theme::ThemeAppearance},
    storage::vault::Vault,
};

type FfiResult<T> = Result<T, Box<dyn std::error::Error>>;

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

static OPEN_VAULT: Mutex<()> = Mutex::new(());

/// Opaque handle. Concurrent operations are serialized on this handle.
#[repr(C)]
pub struct RstermVaultHandle {
    _opaque: u8,
}

struct VaultState {
    vault: Vault,
    allow_demo_seed: bool,
    path: Option<PathBuf>,
}

/// Length-delimited UTF-8 bytes. Release exactly once with rsterm_bytes_free.
#[repr(C)]
pub struct RstermBytes {
    pub ptr: *const u8,
    pub len: usize,
}

impl RstermBytes {
    const EMPTY: Self = Self {
        ptr: ptr::null(),
        len: 0,
    };

    fn from_vec(bytes: Vec<u8>) -> Self {
        if bytes.is_empty() {
            return Self::EMPTY;
        }
        let len = bytes.len();
        let ptr = Box::into_raw(bytes.into_boxed_slice()).cast::<u8>();
        Self { ptr, len }
    }
}

fn guard<T>(fallback: T, operation: impl FnOnce() -> FfiResult<T>) -> T {
    match catch_unwind(AssertUnwindSafe(|| {
        LAST_ERROR.with(|error| error.borrow_mut().clear());
        match operation() {
            Ok(value) => Ok(value),
            Err(error) => {
                LAST_ERROR.with(|slot| *slot.borrow_mut() = error.to_string());
                Err(())
            }
        }
    })) {
        Ok(Ok(value)) => value,
        Ok(Err(())) => fallback,
        Err(payload) => {
            // A panic payload can itself panic when dropped.
            std::mem::forget(payload);
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let _ = LAST_ERROR.try_with(|slot| {
                    *slot.borrow_mut() = "The native vault operation panicked.".into();
                });
            }));
            fallback
        }
    }
}

unsafe fn utf8(ptr: *const u8, len: usize) -> FfiResult<String> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() || len > isize::MAX as usize {
        return Err("Invalid UTF-8 buffer.".into());
    }
    // SAFETY: The FFI caller supplies len readable bytes for the duration of the call.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    Ok(str::from_utf8(bytes)?.to_owned())
}

unsafe fn with_vault<T>(
    handle: *mut RstermVaultHandle,
    operation: impl FnOnce(&mut VaultState) -> FfiResult<T>,
) -> FfiResult<T> {
    // SAFETY: The FFI caller keeps the handle open while the call is in progress.
    let handle = unsafe { handle.cast::<Mutex<VaultState>>().as_ref() }
        .ok_or("The vault handle is null.")?;
    let mut state = handle.lock().map_err(|_| "The vault is unavailable.")?;
    operation(&mut state)
}

fn open_vault(path: Option<&Path>) -> FfiResult<*mut RstermVaultHandle> {
    let _open = OPEN_VAULT.lock().map_err(|_| "The vault is unavailable.")?;
    let vault = match path {
        Some(path) if path.as_os_str().is_empty() => {
            return Err("RSTERM_VAULT_PATH must name a SQLite file.".into());
        }
        Some(path) => Vault::open_native_at(path)?,
        None => Vault::open_native()?,
    };
    let allow_demo_seed = path.is_some_and(|path| {
        let resolved = path.canonicalize();
        let temp = env::temp_dir().canonicalize();
        matches!((resolved, temp), (Ok(resolved), Ok(temp)) if resolved.starts_with(&temp))
    });
    Ok(Box::into_raw(Box::new(Mutex::new(VaultState {
        vault,
        allow_demo_seed,
        path: path.map(Path::to_path_buf),
    })))
    .cast())
}

/// Opens the explicit UTF-8 path, or RSTERM_VAULT_PATH when len is zero.
/// Returns null on error. Omit both paths to open the default GPUI vault.
///
/// # Safety
/// When len is nonzero, path_ptr must address len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_open(
    path_ptr: *const u8,
    path_len: usize,
) -> *mut RstermVaultHandle {
    guard(ptr::null_mut(), || {
        let path = if path_len == 0 {
            env::var_os("RSTERM_VAULT_PATH").map(PathBuf::from)
        } else {
            Some(PathBuf::from(unsafe { utf8(path_ptr, path_len) }?))
        };
        open_vault(path.as_deref())
    })
}

/// # Safety
/// A non-null handle must come from rsterm_vault_open. Close it once,
/// after all calls that use it have returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_close(handle: *mut RstermVaultHandle) {
    guard((), || {
        if !handle.is_null() {
            drop(unsafe { Box::from_raw(handle.cast::<Mutex<VaultState>>()) });
        }
        Ok(())
    });
}

/// Returns a UTF-8 dashboard snapshot, or an empty buffer on error.
///
/// # Safety
/// Any non-null handle must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_list_hosts_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, dashboard::list)
    })
}

/// Returns true on success and false on error.
///
/// # Safety
/// Any non-null handle must be live. host_id_ptr must address host_id_len
/// readable bytes when host_id_len is nonzero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_toggle_pin(
    handle: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
    pinned: bool,
) -> bool {
    guard(false, || {
        let host_id = unsafe { utf8(host_id_ptr, host_id_len) }?
            .parse::<RecordId>()
            .map_err(|_| "Invalid saved host ID.")?;
        unsafe {
            with_vault(handle, |state| {
                state.vault.set_host_pinned(host_id, pinned)?;
                Ok(true)
            })
        }
    })
}

/// Returns 0 (Dark), 1 (Light), or -1 on error.
///
/// # Safety
/// Any non-null handle must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_get_theme_mode(handle: *mut RstermVaultHandle) -> i32 {
    guard(-1, || unsafe {
        with_vault(handle, |state| {
            let settings = state.vault.app_settings()?;
            Ok(match settings.resolved_ui_theme().appearance {
                ThemeAppearance::Dark => 0,
                ThemeAppearance::Light => 1,
            })
        })
    })
}

/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_get_terminal_font_size(
    handle: *mut RstermVaultHandle,
) -> f32 {
    guard(0.0, || unsafe {
        with_vault(handle, |state| {
            Ok(state.vault.terminal_font_size()?.unwrap_or(14.0))
        })
    })
}

/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_set_terminal_font_size(
    handle: *mut RstermVaultHandle,
    size: f32,
) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            state.vault.save_terminal_font_size(size)?;
            Ok(true)
        })
    })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SnippetDisplay {
    id: RecordId,
    name: String,
    command: String,
    tags: Vec<String>,
    description: String,
}

/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_list_snippets_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let snippets: Vec<_> = state
                .vault
                .snapshot()?
                .snippets
                .into_iter()
                .map(|entry| SnippetDisplay {
                    id: entry.id,
                    name: entry.value.name,
                    command: entry.value.command,
                    tags: entry.value.tags,
                    description: entry.value.description,
                })
                .collect();
            Ok(RstermBytes::from_vec(serde_json::to_vec(&snippets)?))
        })
    })
}

/// Seeds a fresh, explicitly selected temporary vault.
///
/// # Safety
/// Any non-null handle must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_seed_demo_hosts(handle: *mut RstermVaultHandle) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            if !state.allow_demo_seed {
                return Err(
                    "Select a fresh SQLite path in the temporary directory to seed demo hosts."
                        .into(),
                );
            }
            dashboard::seed(&mut state.vault)?;
            state.allow_demo_seed = false;
            Ok(true)
        })
    })
}

/// Returns a copy of the calling thread's last error, or an empty buffer.
/// Read it on the same thread immediately after a failed operation.
#[unsafe(no_mangle)]
pub extern "C" fn rsterm_last_error() -> RstermBytes {
    catch_unwind(AssertUnwindSafe(|| {
        LAST_ERROR.with(|error| RstermBytes::from_vec(error.borrow().as_bytes().to_vec()))
    }))
    .unwrap_or_else(|payload| {
        std::mem::forget(payload);
        RstermBytes::EMPTY
    })
}

/// # Safety
/// A nonempty buffer must be the unchanged result of an FFI call.
/// Release each buffer exactly once after all readers finish.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_bytes_free(bytes: RstermBytes) {
    // Preserve the last operation's error when called by a cleanup path.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| {
        if !bytes.ptr.is_null() {
            let buffer = ptr::slice_from_raw_parts_mut(bytes.ptr.cast_mut(), bytes.len);
            drop(unsafe { Box::from_raw(buffer) });
        }
    })) {
        std::mem::forget(payload);
    }
}

#[cfg(test)]
mod tests;
