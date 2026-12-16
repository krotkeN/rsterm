//! C ABI endpoints for opt-in zero-knowledge multi-device vault sync.
//!
//! Security invariants:
//! - Never returns the 24-word recovery key or WebDAV password in normal status DTOs.
//! - Only returns the recovery phrase from explicit `rsterm_sync_generate_key_json` or
//!   `rsterm_sync_reveal_key_json` calls.
//! - Zeroizes sensitive request strings on drop.
//! - Lazily starts the async HTTP Tokio runtime only when a network sync call is actually invoked,
//!   so opted-out (`sync_enabled == false`) sessions incur zero background threads or network I/O.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use rsterm::storage::{
    sync_crypto::{
        DerivedSyncKeys, PairingPayload, decode_pairing_code, encode_pairing_code,
        entropy_to_words, generate_pairing_pin, generate_sync_key, parse_sync_phrase,
    },
    sync_transport::{SyncCycleInput, SyncTransport, run_sync_cycle, validate_webdav_url},
    webdav::WebDavTransport,
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{FfiResult, RstermBytes, RstermVaultHandle, guard, utf8, with_vault};

static SYNC_RUNTIME: OnceLock<Result<tokio::runtime::Runtime, std::io::Error>> = OnceLock::new();
static RUNTIME_STATUS: OnceLock<Mutex<HashMap<String, RuntimeSyncEntry>>> = OnceLock::new();
static DEVICE_SYNC_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

#[derive(Clone, Debug, Default)]
struct RuntimeSyncEntry {
    state: SyncRuntimeState,
    last_error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum SyncRuntimeState {
    #[default]
    Idle,
    Syncing,
    Error,
}

impl SyncRuntimeState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Syncing => "syncing",
            Self::Error => "error",
        }
    }
}

fn sync_runtime() -> FfiResult<&'static tokio::runtime::Runtime> {
    let runtime = SYNC_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rsterm-sync")
            .enable_all()
            .build()
    });
    runtime
        .as_ref()
        .map_err(|err| format!("Could not start sync runtime: {err}").into())
}

fn status_map() -> &'static Mutex<HashMap<String, RuntimeSyncEntry>> {
    RUNTIME_STATUS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn device_lock(device_id: &str) -> Arc<Mutex<()>> {
    let map = DEVICE_SYNC_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(device_id.to_owned())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn set_runtime_status(device_id: &str, state: SyncRuntimeState, last_error: Option<String>) {
    let mut guard = status_map().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(device_id.to_owned(), RuntimeSyncEntry { state, last_error });
}

fn get_runtime_status(device_id: &str) -> RuntimeSyncEntry {
    let guard = status_map().lock().unwrap_or_else(|e| e.into_inner());
    guard.get(device_id).cloned().unwrap_or_default()
}

fn clear_runtime_status(device_id: &str) {
    let mut guard = status_map().lock().unwrap_or_else(|e| e.into_inner());
    guard.remove(device_id);
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .clamp(1, i64::MAX as u128) as i64
}

fn default_true() -> bool {
    true
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncOptionsDto {
    include_settings: bool,
    include_secrets: bool,
    auto_sync: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncStatusDto {
    enabled: bool,
    state: &'static str,
    last_synced_at_ms: Option<i64>,
    webdav_url: String,
    username: String,
    options: SyncOptionsDto,
    last_error: Option<String>,
    lan_http_warning: bool,
    device_id: String,
    blob_filename: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncKeyPhraseDto {
    words: Vec<String>,
    phrase: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestConnectionRequest {
    #[serde(default)]
    webdav_url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    app_password: String,
    #[serde(default)]
    use_saved_credentials: bool,
}

impl Drop for TestConnectionRequest {
    fn drop(&mut self) {
        self.app_password.zeroize();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestConnectionResultDto {
    normalized_url: String,
    lan_http_warning: bool,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigureManualSyncRequest {
    webdav_url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    app_password: String,
    recovery_phrase: String,
    #[serde(default = "default_true")]
    include_settings: bool,
    #[serde(default)]
    include_secrets: bool,
    #[serde(default = "default_true")]
    auto_sync: bool,
}

impl Drop for ConfigureManualSyncRequest {
    fn drop(&mut self) {
        self.app_password.zeroize();
        self.recovery_phrase.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinPairingRequest {
    pairing_code: String,
    pin: String,
    #[serde(default = "default_true")]
    include_settings: bool,
    #[serde(default)]
    include_secrets: bool,
    #[serde(default = "default_true")]
    auto_sync: bool,
}

impl Drop for JoinPairingRequest {
    fn drop(&mut self) {
        self.pairing_code.zeroize();
        self.pin.zeroize();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairingCodeResponseDto {
    pairing_code: String,
    pin: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateSyncOptionsRequest {
    include_settings: bool,
    include_secrets: bool,
    auto_sync: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncOperationResultDto {
    status: SyncStatusDto,
    synced_at_ms: i64,
    hosts_count: usize,
    folder_defaults_count: usize,
    snippets_count: usize,
    forwards_count: usize,
    pulled_remote: bool,
    retried_conflict: bool,
    settings_updated: bool,
}

fn build_status_dto(vault: &rsterm::storage::vault::Vault) -> FfiResult<SyncStatusDto> {
    let settings = vault.app_settings()?;
    let meta = vault.sync_metadata()?;
    let lan_http_warning = !settings.webdav_url.trim().is_empty()
        && validate_webdav_url(&settings.webdav_url)
            .map(|info| info.is_local_http)
            .unwrap_or(false);

    if !settings.sync_enabled {
        return Ok(SyncStatusDto {
            enabled: false,
            state: "disabled",
            last_synced_at_ms: None,
            webdav_url: String::new(),
            username: String::new(),
            options: SyncOptionsDto {
                include_settings: settings.sync_include_settings,
                include_secrets: settings.sync_include_secrets,
                auto_sync: settings.sync_auto,
            },
            last_error: None,
            lan_http_warning: false,
            device_id: meta.device_id,
            blob_filename: None,
        });
    }

    let runtime_entry = get_runtime_status(&meta.device_id);
    let blob_filename = vault
        .load_sync_entropy()
        .ok()
        .flatten()
        .and_then(|entropy| DerivedSyncKeys::from_entropy(&entropy).ok())
        .map(|keys| keys.blob_filename());

    Ok(SyncStatusDto {
        enabled: true,
        state: runtime_entry.state.as_str(),
        last_synced_at_ms: meta.last_synced_at_ms,
        webdav_url: settings.webdav_url,
        username: settings.webdav_username,
        options: SyncOptionsDto {
            include_settings: settings.sync_include_settings,
            include_secrets: settings.sync_include_secrets,
            auto_sync: settings.sync_auto,
        },
        last_error: runtime_entry.last_error,
        lan_http_warning,
        device_id: meta.device_id,
        blob_filename,
    })
}

struct SyncConfigParams {
    raw_url: String,
    username: String,
    app_password: Zeroizing<String>,
    entropy: Zeroizing<[u8; 32]>,
    include_settings: bool,
    include_secrets: bool,
    auto_sync: bool,
}

fn configure_and_sync(
    vault: &mut rsterm::storage::vault::Vault,
    params: SyncConfigParams,
) -> FfiResult<SyncOperationResultDto> {
    let url_info = validate_webdav_url(&params.raw_url)?;
    let keys = DerivedSyncKeys::from_entropy(&params.entropy)?;
    let device_id = vault.device_id()?;
    let lock = device_lock(&device_id);
    let _sync_guard = lock
        .lock()
        .map_err(|_| "Another sync operation encountered an internal error.")?;

    let transport = WebDavTransport::new(
        &url_info.normalized_url,
        params.username.clone(),
        params.app_password.clone(),
    )?;
    let rt = sync_runtime()?;

    // Verify connectivity before persisting credentials or mutating sync settings.
    rt.block_on(transport.test_connection())?;

    let now_ms = now_epoch_ms();
    let local_payload =
        vault.export_sync_payload(params.include_settings, params.include_secrets, now_ms)?;
    let output = rt.block_on(run_sync_cycle(
        &transport,
        &keys,
        SyncCycleInput {
            device_id: device_id.clone(),
            local_payload,
            include_secrets: params.include_secrets,
            now_ms,
        },
    ))?;

    // Persist credentials in OS keychain first; if keychain fails, leave local vault unconfigured.
    vault.save_sync_credentials(&params.entropy, &params.app_password)?;

    // Apply merged payload to local vault (preserves local sync fields if settings changed).
    let settings_updated = vault
        .apply_sync_payload(
            &output.merged_payload,
            params.include_settings,
            params.include_secrets,
        )?
        .is_some();

    // Persist non-secret sync configuration in AppSettings.
    let mut settings = vault.app_settings()?;
    settings.sync_enabled = true;
    settings.webdav_url = url_info.normalized_url;
    settings.webdav_username = params.username.trim().to_owned();
    settings.sync_include_settings = params.include_settings;
    settings.sync_include_secrets = params.include_secrets;
    settings.sync_auto = params.auto_sync;
    vault.save_app_settings(&settings)?;
    vault.save_sync_metadata(output.new_remote_etag.as_deref(), Some(output.synced_at_ms))?;

    set_runtime_status(&device_id, SyncRuntimeState::Idle, None);
    let status = build_status_dto(vault)?;
    Ok(SyncOperationResultDto {
        status,
        synced_at_ms: output.synced_at_ms,
        hosts_count: output.merged_payload.hosts.len(),
        folder_defaults_count: output.merged_payload.folder_defaults.len(),
        snippets_count: output.merged_payload.snippets.len(),
        forwards_count: output.merged_payload.port_forwards.len(),
        pulled_remote: output.pulled_remote,
        retried_conflict: output.retried_conflict,
        settings_updated,
    })
}

/// Returns non-secret vault sync status (never returns the 24-word key or WebDAV password).
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_get_status_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let dto = build_status_dto(&state.vault)?;
            Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
        })
    })
}

/// Generates a fresh 256-bit 24-word English BIP-39 Sync Key without persisting it.
#[unsafe(no_mangle)]
pub extern "C" fn rsterm_sync_generate_key_json() -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let (_entropy, words) = generate_sync_key()?;
        let phrase = words.join(" ");
        let dto = SyncKeyPhraseDto { words, phrase };
        Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
    })
}

/// Validates a WebDAV folder URL and credentials without persisting any changes.
///
/// When `useSavedCredentials` is `true`, tests the active sync chain's stored WebDAV URL and
/// keychain password via `handle` without ever exposing the password to the caller.
///
/// # Safety
/// When `json_len > 0`, `json_ptr` must address `json_len` readable UTF-8 bytes.
/// When `useSavedCredentials` is `true`, `handle` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_test_connection_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: TestConnectionRequest = serde_json::from_str(&raw)?;
        let (url, username, password) = if req.use_saved_credentials {
            unsafe {
                with_vault(handle, |state| {
                    let settings = state.vault.app_settings()?;
                    if !settings.sync_enabled || settings.webdav_url.trim().is_empty() {
                        return Err("Sync is not currently configured.".into());
                    }
                    let pass = state
                        .vault
                        .load_sync_webdav_password()?
                        .ok_or("Saved WebDAV password is missing from the OS credential store.")?;
                    Ok((settings.webdav_url, settings.webdav_username, pass))
                })?
            }
        } else {
            (
                req.webdav_url.clone(),
                req.username.clone(),
                Zeroizing::new(req.app_password.clone()),
            )
        };

        let info = validate_webdav_url(&url)?;
        let transport = WebDavTransport::new(&info.normalized_url, username, password)?;
        let rt = sync_runtime()?;
        rt.block_on(transport.test_connection())?;

        let result = TestConnectionResultDto {
            normalized_url: info.normalized_url,
            lan_http_warning: info.is_local_http,
            message: if info.is_local_http {
                "Connected to local/LAN WebDAV folder over plain HTTP.".into()
            } else {
                "Connected to WebDAV folder over HTTPS.".into()
            },
        };
        Ok(RstermBytes::from_vec(serde_json::to_vec(&result)?))
    })
}

/// Initializes a new zero-knowledge sync chain, stores secrets in the OS keychain, and pushes the
/// initial encrypted vault blob.
///
/// # Safety
/// `handle` must be live; `json_ptr` must address `json_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_setup_chain_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: ConfigureManualSyncRequest = serde_json::from_str(&raw)?;
        let entropy = parse_sync_phrase(&req.recovery_phrase)?;
        unsafe {
            with_vault(handle, |state| {
                let result = configure_and_sync(
                    &mut state.vault,
                    SyncConfigParams {
                        raw_url: req.webdav_url.clone(),
                        username: req.username.clone(),
                        app_password: Zeroizing::new(req.app_password.clone()),
                        entropy,
                        include_settings: req.include_settings,
                        include_secrets: req.include_secrets,
                        auto_sync: req.auto_sync,
                    },
                )?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(&result)?))
            })
        }
    })
}

/// Generates a fresh 1-paste PIN-protected `rsterm-sync-v1:...` pairing code and 6-digit PIN from
/// the active sync chain.
///
/// # Safety
/// `handle` must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_create_pairing_code_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let settings = state.vault.app_settings()?;
            if !settings.sync_enabled || settings.webdav_url.trim().is_empty() {
                return Err("Enable vault sync before creating a device pairing code.".into());
            }
            let entropy = state
                .vault
                .load_sync_entropy()?
                .ok_or("The 24-word Sync Key is missing from the OS credential store.")?;
            let app_password = state
                .vault
                .load_sync_webdav_password()?
                .ok_or("The WebDAV password is missing from the OS credential store.")?;
            let pin = generate_pairing_pin()?;
            let payload = PairingPayload::new_webdav(
                settings.webdav_url,
                settings.webdav_username,
                app_password.as_str().to_owned(),
                &entropy,
            );
            let pairing_code = encode_pairing_code(&payload, &pin)?;
            let dto = PairingCodeResponseDto {
                pairing_code: pairing_code.as_str().to_owned(),
                pin: pin.as_str().to_owned(),
            };
            Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
        })
    })
}

/// Decrypts a 1-paste pairing code with its 6-digit PIN, configures WebDAV + keychain credentials,
/// and performs the initial pull-merge-push sync.
///
/// # Safety
/// `handle` must be live; `json_ptr` must address `json_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_join_pairing_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: JoinPairingRequest = serde_json::from_str(&raw)?;
        let payload = decode_pairing_code(&req.pairing_code, &req.pin)?;
        let entropy = payload.decode_entropy()?;
        let url = payload.webdav_url.clone();
        let username = payload.username.clone();
        let app_password = Zeroizing::new(payload.app_password.clone());
        unsafe {
            with_vault(handle, |state| {
                let result = configure_and_sync(
                    &mut state.vault,
                    SyncConfigParams {
                        raw_url: url,
                        username,
                        app_password,
                        entropy,
                        include_settings: req.include_settings,
                        include_secrets: req.include_secrets,
                        auto_sync: req.auto_sync,
                    },
                )?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(&result)?))
            })
        }
    })
}

/// Joins an existing sync chain manually using WebDAV URL, credentials, and the 24-word BIP-39
/// recovery phrase, then performs an initial pull-merge-push sync.
///
/// # Safety
/// `handle` must be live; `json_ptr` must address `json_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_join_manual_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: ConfigureManualSyncRequest = serde_json::from_str(&raw)?;
        let entropy = parse_sync_phrase(&req.recovery_phrase)?;
        unsafe {
            with_vault(handle, |state| {
                let result = configure_and_sync(
                    &mut state.vault,
                    SyncConfigParams {
                        raw_url: req.webdav_url.clone(),
                        username: req.username.clone(),
                        app_password: Zeroizing::new(req.app_password.clone()),
                        entropy,
                        include_settings: req.include_settings,
                        include_secrets: req.include_secrets,
                        auto_sync: req.auto_sync,
                    },
                )?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(&result)?))
            })
        }
    })
}

/// Executes an immediate pull -> decrypt -> merge -> re-encrypt -> push cycle for the active chain.
///
/// # Safety
/// `handle` must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_now_json(handle: *mut RstermVaultHandle) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let settings = state.vault.app_settings()?;
            if !settings.sync_enabled || settings.webdav_url.trim().is_empty() {
                return Err("Vault sync is disabled.".into());
            }
            let device_id = state.vault.device_id()?;
            let lock = device_lock(&device_id);
            let _sync_guard = lock
                .lock()
                .map_err(|_| "Another sync operation encountered an internal error.")?;

            set_runtime_status(&device_id, SyncRuntimeState::Syncing, None);

            let outcome: FfiResult<SyncOperationResultDto> = (|| {
                let entropy = state
                    .vault
                    .load_sync_entropy()?
                    .ok_or("The 24-word Sync Key is missing from the OS credential store.")?;
                let app_password = state
                    .vault
                    .load_sync_webdav_password()?
                    .ok_or("The WebDAV password is missing from the OS credential store.")?;
                let keys = DerivedSyncKeys::from_entropy(&entropy)?;
                let transport = WebDavTransport::new(
                    &settings.webdav_url,
                    settings.webdav_username.clone(),
                    app_password,
                )?;
                let now_ms = now_epoch_ms();
                let local_payload = state.vault.export_sync_payload(
                    settings.sync_include_settings,
                    settings.sync_include_secrets,
                    now_ms,
                )?;
                let rt = sync_runtime()?;
                let output = rt.block_on(run_sync_cycle(
                    &transport,
                    &keys,
                    SyncCycleInput {
                        device_id: device_id.clone(),
                        local_payload,
                        include_secrets: settings.sync_include_secrets,
                        now_ms,
                    },
                ))?;
                let settings_updated = state
                    .vault
                    .apply_sync_payload(
                        &output.merged_payload,
                        settings.sync_include_settings,
                        settings.sync_include_secrets,
                    )?
                    .is_some();
                state.vault.save_sync_metadata(
                    output.new_remote_etag.as_deref(),
                    Some(output.synced_at_ms),
                )?;
                set_runtime_status(&device_id, SyncRuntimeState::Idle, None);
                let status = build_status_dto(&state.vault)?;
                Ok(SyncOperationResultDto {
                    status,
                    synced_at_ms: output.synced_at_ms,
                    hosts_count: output.merged_payload.hosts.len(),
                    folder_defaults_count: output.merged_payload.folder_defaults.len(),
                    snippets_count: output.merged_payload.snippets.len(),
                    forwards_count: output.merged_payload.port_forwards.len(),
                    pulled_remote: output.pulled_remote,
                    retried_conflict: output.retried_conflict,
                    settings_updated,
                })
            })();

            match outcome {
                Ok(result) => Ok(RstermBytes::from_vec(serde_json::to_vec(&result)?)),
                Err(err) => {
                    set_runtime_status(&device_id, SyncRuntimeState::Error, Some(err.to_string()));
                    Err(err)
                }
            }
        })
    })
}

/// Explicitly reads the active 24-word BIP-39 Sync Key from the OS credential store.
///
/// # Safety
/// `handle` must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_reveal_key_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let settings = state.vault.app_settings()?;
            if !settings.sync_enabled {
                return Err("Vault sync is not enabled.".into());
            }
            let entropy = state
                .vault
                .load_sync_entropy()?
                .ok_or("The 24-word Sync Key is missing from the OS credential store.")?;
            let words = entropy_to_words(&entropy)?;
            let phrase = words.join(" ");
            let dto = SyncKeyPhraseDto { words, phrase };
            Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
        })
    })
}

/// Updates non-secret sync options (`includeSettings`, `includeSecrets`, `autoSync`).
///
/// # Safety
/// `handle` must be live; `json_ptr` must address `json_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_update_options_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: UpdateSyncOptionsRequest = serde_json::from_str(&raw)?;
        unsafe {
            with_vault(handle, |state| {
                let mut settings = state.vault.app_settings()?;
                settings.sync_include_settings = req.include_settings;
                settings.sync_include_secrets = req.include_secrets;
                settings.sync_auto = req.auto_sync;
                state.vault.save_app_settings(&settings)?;
                let status = build_status_dto(&state.vault)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(&status)?))
            })
        }
    })
}

/// Leaves the active sync chain while preserving all local vault records intact.
/// Disables sync, clears remote sync metadata, and deletes sync secrets from the OS keychain.
///
/// # Safety
/// `handle` must be live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_sync_leave_chain(handle: *mut RstermVaultHandle) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            let device_id = state.vault.device_id()?;
            let mut settings = state.vault.app_settings()?;
            settings.clear_sync_config();
            state.vault.save_app_settings(&settings)?;
            state.vault.clear_sync_metadata()?;
            state.vault.clear_sync_credentials()?;
            clear_runtime_status(&device_id);
            Ok(true)
        })
    })
}
