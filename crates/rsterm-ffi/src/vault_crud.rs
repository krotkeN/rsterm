use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::BufReader,
    net::IpAddr,
    path::{Path, PathBuf},
};

use rsterm::{
    domain::{
        folder::{
            FolderDefaults, find_folder_by_path, resolve_folder_inheritance,
            would_create_jump_cycle,
        },
        forward::{Destination, ForwardKind, ForwardRule},
        host::{AuthMethod, Host, HostOverrides, HostPlacement, KnownHostKey, RecordId},
        hosts_dashboard::folder_path_names,
        settings::{AppSettings, export_settings_json, import_settings_json},
        snippet::{Snippet, parse_snippet_variables, render_snippet_template},
        theme::{ThemeAppearance, ThemeDefinition, all_themes},
    },
    storage::{
        ssh_config::{load_default_config, parse_config},
        vault::SecretChange,
    },
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{FfiResult, RstermBytes, RstermVaultHandle, guard, utf8, with_vault};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IdResponse {
    id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NumericIdResponse {
    id: RecordId,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct HostOverridesDto {
    terminal_font_family: Option<String>,
    terminal_font_size: Option<f32>,
    terminal_theme: Option<String>,
    accent_color: Option<u32>,
}

impl From<HostOverrides> for HostOverridesDto {
    fn from(value: HostOverrides) -> Self {
        Self {
            terminal_font_family: value.terminal_font_family,
            terminal_font_size: value.terminal_font_size,
            terminal_theme: value.terminal_theme,
            accent_color: value.accent_color,
        }
    }
}

impl From<HostOverridesDto> for HostOverrides {
    fn from(value: HostOverridesDto) -> Self {
        Self {
            terminal_font_family: value.terminal_font_family,
            terminal_font_size: value.terminal_font_size,
            terminal_theme: value.terminal_theme,
            accent_color: value.accent_color,
        }
        .normalized()
    }
}

fn auth_to_str(auth: AuthMethod) -> &'static str {
    match auth {
        AuthMethod::Agent => "agent",
        AuthMethod::Key => "key",
        AuthMethod::Password => "password",
    }
}

fn parse_auth(raw: &str) -> FfiResult<AuthMethod> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "agent" | "ssh_agent" | "ssh agent" => Ok(AuthMethod::Agent),
        "key" | "private_key" | "private key" | "ssh key" => Ok(AuthMethod::Key),
        "password" => Ok(AuthMethod::Password),
        _ => Err("Unsupported authentication method.".into()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostDetailDto {
    id: String,
    alias: String,
    address: String,
    user: Option<String>,
    port: u16,
    auth: &'static str,
    identity_files: Vec<String>,
    proxy_jump: Vec<String>,
    jump_host_id: Option<String>,
    forward_agent: bool,
    folder_id: Option<RecordId>,
    folder_path: Vec<String>,
    tags: Vec<String>,
    startup_command: Option<String>,
    has_secret: bool,
    overrides: HostOverridesDto,
    effective_overrides: HostOverridesDto,
    ssh_command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveHostRequest {
    id: Option<String>,
    alias: String,
    address: String,
    user: Option<String>,
    port: u16,
    auth: String,
    #[serde(default)]
    identity_files: Vec<String>,
    #[serde(default)]
    proxy_jump: Vec<String>,
    jump_host_id: Option<String>,
    #[serde(default)]
    forward_agent: bool,
    #[serde(default)]
    folder_path: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    startup_command: Option<String>,
    #[serde(default)]
    overrides: Option<HostOverridesDto>,
    #[serde(default)]
    secret_action: String,
    secret_value: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportReportDto {
    added: usize,
    skipped: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FolderDefaultsDto {
    default_username: Option<String>,
    default_port: Option<u16>,
    default_auth: Option<String>,
    default_jump_host_id: Option<String>,
    default_forward_agent: Option<bool>,
    default_startup_command: Option<String>,
    default_overrides: Option<HostOverridesDto>,
}

impl From<FolderDefaults> for FolderDefaultsDto {
    fn from(value: FolderDefaults) -> Self {
        Self {
            default_username: value.default_username,
            default_port: value.default_port,
            default_auth: value.default_auth.map(|a| auth_to_str(a).to_owned()),
            default_jump_host_id: value.default_jump_host_id,
            default_forward_agent: value.default_forward_agent,
            default_startup_command: value.default_startup_command,
            default_overrides: Some(value.default_overrides.into()),
        }
    }
}

impl FolderDefaultsDto {
    fn try_into_domain(self) -> FfiResult<FolderDefaults> {
        let default_auth = self
            .default_auth
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(parse_auth)
            .transpose()?;
        Ok(FolderDefaults {
            default_username: self.default_username,
            default_port: self.default_port,
            default_auth,
            default_jump_host_id: self.default_jump_host_id,
            default_forward_agent: self.default_forward_agent,
            default_startup_command: self.default_startup_command,
            default_overrides: self.default_overrides.unwrap_or_default().into(),
        }
        .normalized())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderDefaultsItemDto {
    folder_id: RecordId,
    name: String,
    parent_id: Option<RecordId>,
    path: Vec<String>,
    defaults: FolderDefaultsDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveEffectiveHostRequest {
    host_id: Option<String>,
    #[serde(default)]
    folder_path: Vec<String>,
    candidate_jump_host_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InheritedHintDto {
    field: &'static str,
    folder: String,
    value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EffectiveHostResolutionDto {
    folder_id: Option<RecordId>,
    inherited_defaults: FolderDefaultsDto,
    hints: Vec<InheritedHintDto>,
    disallowed_jump_host_ids: Vec<String>,
    jump_cycle_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeychainIdentityDto {
    source: &'static str,
    host_id: Option<String>,
    label: String,
    detail: String,
    auth: &'static str,
    identity_files: Vec<String>,
    has_secret: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KnownHostDto {
    id: RecordId,
    address: String,
    port: u16,
    algorithm: String,
    fingerprint: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeychainSnapshotDto {
    identities: Vec<KeychainIdentityDto>,
    known_hosts: Vec<KnownHostDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveKnownHostRequest {
    id: Option<RecordId>,
    address: String,
    port: u16,
    algorithm: String,
    fingerprint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveSnippetRequest {
    id: Option<RecordId>,
    name: String,
    command: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    description: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SnippetVariableDto {
    name: String,
    default: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderSnippetRequest {
    template: String,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderSnippetResponse {
    rendered: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ForwardRuleDto {
    id: RecordId,
    name: String,
    host_id: Option<String>,
    host_alias: Option<String>,
    kind: &'static str,
    bind_ip: String,
    bind_port: u16,
    destination_host: Option<String>,
    destination_port: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveForwardRequest {
    id: Option<RecordId>,
    name: String,
    host_id: Option<String>,
    kind: String,
    bind_ip: String,
    bind_port: u16,
    destination_host: Option<String>,
    destination_port: Option<u16>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ThemeOptionDto {
    id: String,
    name: String,
    appearance: &'static str,
    background: u32,
    foreground: u32,
    cursor: u32,
    selection: u32,
    ansi: [u32; 16],
}

impl From<ThemeDefinition> for ThemeOptionDto {
    fn from(value: ThemeDefinition) -> Self {
        Self {
            id: value.id,
            name: value.name,
            appearance: match value.appearance {
                ThemeAppearance::Dark => "dark",
                ThemeAppearance::Light => "light",
            },
            background: value.terminal.background,
            foreground: value.terminal.foreground,
            cursor: value.terminal.cursor,
            selection: value.terminal.selection,
            ansi: value.terminal.ansi,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsBundleDto {
    starts_on_hosts_page: bool,
    settings: AppSettings,
    available_themes: Vec<ThemeOptionDto>,
}

fn parse_record_id(raw: &str, label: &str) -> FfiResult<RecordId> {
    raw.trim()
        .parse::<RecordId>()
        .map_err(|_| format!("Invalid {label} ID.").into())
}

fn forward_kind_to_str(kind: ForwardKind) -> &'static str {
    match kind {
        ForwardKind::Local => "local",
        ForwardKind::Remote => "remote",
        ForwardKind::Dynamic => "dynamic",
    }
}

fn parse_forward_kind(raw: &str) -> FfiResult<ForwardKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" | "-l" => Ok(ForwardKind::Local),
        "remote" | "-r" => Ok(ForwardKind::Remote),
        "dynamic" | "socks5" | "-d" => Ok(ForwardKind::Dynamic),
        _ => Err("Unsupported port-forwarding kind.".into()),
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

fn discover_local_ssh_keys() -> Vec<KeychainIdentityDto> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let ssh_dir = home.join(".ssh");
    let Ok(entries) = std::fs::read_dir(&ssh_dir) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("id_") || name.ends_with(".pub") {
            continue;
        }
        let pub_exists = path
            .with_extension(
                path.extension()
                    .map(|e| format!("{}.pub", e.to_string_lossy()))
                    .unwrap_or_else(|| "pub".to_owned()),
            )
            .is_file()
            || PathBuf::from(format!("{}.pub", path.display())).is_file();
        keys.push(KeychainIdentityDto {
            source: "local_key",
            host_id: None,
            label: name.to_owned(),
            detail: if pub_exists {
                format!("{} (public key present)", path.display())
            } else {
                path.display().to_string()
            },
            auth: "key",
            identity_files: vec![path.to_string_lossy().into_owned()],
            has_secret: false,
        });
    }
    keys.sort_by(|a, b| a.label.cmp(&b.label));
    keys
}

/// Returns the editable host record without leaking plaintext credentials.
///
/// # Safety
/// Any non-null handle must remain live. host_id_ptr must address host_id_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_get_host_json(
    handle: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let id = parse_record_id(&unsafe { utf8(host_id_ptr, host_id_len) }?, "saved host")?;
        unsafe {
            with_vault(handle, |state| {
                let snapshot = state.vault.snapshot()?;
                let entry = snapshot
                    .hosts
                    .iter()
                    .find(|item| item.id == id)
                    .ok_or("The selected host no longer exists.")?;
                let record = &entry.value;
                let host = &record.host;
                let dto = HostDetailDto {
                    id: entry.id.to_string(),
                    alias: host.alias.clone(),
                    address: host.address.clone(),
                    user: host.user.clone(),
                    port: host.port,
                    auth: auth_to_str(host.auth),
                    identity_files: host
                        .identity_files
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                    proxy_jump: host.proxy_jump.clone(),
                    jump_host_id: record.jump_host_id.clone(),
                    forward_agent: record.forward_agent || host.forward_agent,
                    folder_id: record.folder,
                    folder_path: snapshot.folder_path(record.folder),
                    tags: snapshot
                        .tag_names(&record.tags)
                        .map(str::to_owned)
                        .collect(),
                    startup_command: record.startup_command.clone(),
                    has_secret: record.has_secret,
                    overrides: host.overrides.clone().into(),
                    effective_overrides: snapshot
                        .effective_host(id)
                        .ok_or("The selected host no longer exists.")?
                        .host
                        .overrides
                        .into(),
                    ssh_command: host.ssh_command(cfg!(windows)),
                };
                Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
            })
        }
    })
}

/// Creates or updates a host record and stores any supplied secret in the OS credential store.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_host_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = Zeroizing::new(unsafe { utf8(json_ptr, json_len) }?);
        let mut req: SaveHostRequest = serde_json::from_str(&raw)?;
        let secret_text = req.secret_value.take().map(Zeroizing::new);
        let id = req
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw_id| parse_record_id(raw_id, "saved host"))
            .transpose()?;
        let auth = parse_auth(&req.auth)?;
        let jump_host_id = req
            .jump_host_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let host = Host {
            alias: req.alias.trim().to_owned(),
            address: req.address.trim().to_owned(),
            user: req
                .user
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            port: if req.port == 0 { 22 } else { req.port },
            auth,
            identity_files: req
                .identity_files
                .into_iter()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .collect(),
            proxy_jump: req
                .proxy_jump
                .into_iter()
                .map(|j| j.trim().to_owned())
                .filter(|j| !j.is_empty())
                .collect(),
            forward_agent: req.forward_agent,
            forward_agent_socket: None,
            overrides: req.overrides.unwrap_or_default().into(),
        };
        let placement = HostPlacement {
            folder_path: req
                .folder_path
                .into_iter()
                .map(|segment| segment.trim().to_owned())
                .filter(|segment| !segment.is_empty())
                .collect(),
            tags: req
                .tags
                .into_iter()
                .map(|tag| tag.trim().to_owned())
                .filter(|tag| !tag.is_empty())
                .collect(),
            startup_snippet: None,
            jump_host_id: jump_host_id.clone(),
            startup_command: req
                .startup_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
        let secret_change = match req.secret_action.trim().to_ascii_lowercase().as_str() {
            "set" => {
                let bytes = secret_text
                    .as_ref()
                    .map(|text| text.as_bytes().to_vec())
                    .unwrap_or_default();
                if bytes.is_empty() {
                    SecretChange::Keep
                } else {
                    SecretChange::Set(Zeroizing::new(bytes))
                }
            }
            "remove" | "clear" => SecretChange::Remove,
            _ => SecretChange::Keep,
        };
        unsafe {
            with_vault(handle, |state| {
                if let Some(jump_str) = jump_host_id.as_deref() {
                    let jump_id = parse_record_id(jump_str, "jump host")?;
                    let snapshot = state.vault.snapshot()?;
                    if would_create_jump_cycle(
                        id,
                        jump_id,
                        &snapshot.hosts,
                        &snapshot.folders,
                        &snapshot.folder_defaults,
                    ) {
                        return Err(
                            "Selecting that jump host would create a ProxyJump cycle or exceed the maximum hop depth."
                                .into(),
                        );
                    }
                }
                let saved_id = state.vault.save_host(id, host, &placement, secret_change)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(&IdResponse {
                    id: saved_id.to_string(),
                })?))
            })
        }
    })
}

/// Deletes a saved host and cascades its host-scoped port forwards.
///
/// # Safety
/// Any non-null handle must remain live. host_id_ptr must address host_id_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_delete_host(
    handle: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
) -> bool {
    guard(false, || {
        let id = parse_record_id(&unsafe { utf8(host_id_ptr, host_id_len) }?, "saved host")?;
        unsafe {
            with_vault(handle, |state| {
                state.vault.delete_host(id)?;
                Ok(true)
            })
        }
    })
}

/// Duplicates a saved host with a unique alias (without copying credentials).
///
/// # Safety
/// Any non-null handle must remain live. host_id_ptr must address host_id_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_duplicate_host(
    handle: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let id = parse_record_id(&unsafe { utf8(host_id_ptr, host_id_len) }?, "saved host")?;
        unsafe {
            with_vault(handle, |state| {
                let snapshot = state.vault.snapshot()?;
                let entry = snapshot
                    .hosts
                    .iter()
                    .find(|item| item.id == id)
                    .ok_or("The selected host no longer exists.")?;
                let duplicate = entry
                    .value
                    .host
                    .duplicate(snapshot.hosts.iter().map(|h| h.value.host.alias.as_str()));
                let placement = HostPlacement {
                    folder_path: snapshot.folder_path(entry.value.folder),
                    tags: snapshot
                        .tag_names(&entry.value.tags)
                        .map(str::to_owned)
                        .collect(),
                    startup_snippet: entry.value.startup_snippet,
                    jump_host_id: entry.value.jump_host_id.clone(),
                    startup_command: entry.value.startup_command.clone(),
                };
                let new_id =
                    state
                        .vault
                        .save_host(None, duplicate, &placement, SecretChange::Keep)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(&IdResponse {
                    id: new_id.to_string(),
                })?))
            })
        }
    })
}

/// Imports hosts from `~/.ssh/config` (when path_len == 0) or an explicit OpenSSH config file.
///
/// # Safety
/// Any non-null handle must remain live. When path_len > 0, path_ptr must be readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_import_ssh_config_json(
    handle: *mut RstermVaultHandle,
    path_ptr: *const u8,
    path_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let explicit_path = if path_len == 0 {
            None
        } else {
            let text = unsafe { utf8(path_ptr, path_len) }?;
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        };
        let hosts = match explicit_path {
            None => load_default_config()?,
            Some(path) => {
                let file = File::open(&path)?;
                let home = home_dir()
                    .or_else(|| path.parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| PathBuf::from("."));
                parse_config(&mut BufReader::new(file), &home)?
            }
        };
        unsafe {
            with_vault(handle, |state| {
                let report = state.vault.import_hosts(hosts)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(
                    &ImportReportDto {
                        added: report.added,
                        skipped: report.skipped,
                    },
                )?))
            })
        }
    })
}

/// Lists all folders along with their configured inheritable defaults.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_list_folder_defaults_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let snapshot = state.vault.snapshot()?;
            let items: Vec<FolderDefaultsItemDto> = snapshot
                .folders
                .iter()
                .map(|folder| {
                    let defaults = snapshot
                        .folder_defaults
                        .get(&folder.id)
                        .cloned()
                        .unwrap_or_default();
                    FolderDefaultsItemDto {
                        folder_id: folder.id,
                        name: folder.value.name.clone(),
                        parent_id: folder.value.parent,
                        path: folder_path_names(Some(folder.id), &snapshot.folders),
                        defaults: defaults.into(),
                    }
                })
                .collect();
            Ok(RstermBytes::from_vec(serde_json::to_vec(&items)?))
        })
    })
}

/// Persists inheritable defaults for a vault folder.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_folder_defaults_json(
    handle: *mut RstermVaultHandle,
    folder_id: i64,
    json_ptr: *const u8,
    json_len: usize,
) -> bool {
    guard(false, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let dto: FolderDefaultsDto = serde_json::from_str(&raw)?;
        let defaults = dto.try_into_domain()?;
        unsafe {
            with_vault(handle, |state| {
                state.vault.save_folder_defaults(folder_id, &defaults)?;
                Ok(true)
            })
        }
    })
}

/// Resolves folder inheritance hints and valid/cyclic ProxyJump candidates for a host editor.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_resolve_effective_host_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: ResolveEffectiveHostRequest = serde_json::from_str(&raw)?;
        let host_id = req
            .host_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|value| parse_record_id(value, "saved host"))
            .transpose()?;
        unsafe {
            with_vault(handle, |state| {
                let snapshot = state.vault.snapshot()?;
                let aliases: HashMap<RecordId, &str> = snapshot
                    .hosts
                    .iter()
                    .map(|entry| (entry.id, entry.value.host.alias.as_str()))
                    .collect();
                let folder_id = find_folder_by_path(&req.folder_path, &snapshot.folders);
                let (merged, sources) = resolve_folder_inheritance(
                    folder_id,
                    &snapshot.folders,
                    &snapshot.folder_defaults,
                );
                let mut hints = Vec::new();
                if let Some((folder, value)) = sources.username {
                    hints.push(InheritedHintDto {
                        field: "username",
                        folder,
                        value,
                    });
                }
                if let Some((folder, value)) = sources.port {
                    hints.push(InheritedHintDto {
                        field: "port",
                        folder,
                        value: value.to_string(),
                    });
                }
                if let Some((folder, value)) = sources.auth {
                    hints.push(InheritedHintDto {
                        field: "auth",
                        folder,
                        value: auth_to_str(value).to_owned(),
                    });
                }
                if let Some((folder, value)) = sources.jump_host_id {
                    let display = value
                        .parse::<RecordId>()
                        .ok()
                        .and_then(|id| aliases.get(&id).copied())
                        .map(str::to_owned)
                        .unwrap_or(value);
                    hints.push(InheritedHintDto {
                        field: "jumpHost",
                        folder,
                        value: display,
                    });
                }
                if let Some((folder, value)) = sources.forward_agent {
                    hints.push(InheritedHintDto {
                        field: "forwardAgent",
                        folder,
                        value: if value { "Enabled" } else { "Disabled" }.to_owned(),
                    });
                }
                if let Some((folder, value)) = sources.startup_command {
                    hints.push(InheritedHintDto {
                        field: "startupCommand",
                        folder,
                        value,
                    });
                }
                if let Some((folder, value)) = sources.terminal_theme {
                    hints.push(InheritedHintDto {
                        field: "terminalTheme",
                        folder,
                        value,
                    });
                }
                if let Some((folder, value)) = sources.terminal_font_family {
                    hints.push(InheritedHintDto {
                        field: "terminalFontFamily",
                        folder,
                        value,
                    });
                }
                if let Some((folder, value)) = sources.terminal_font_size {
                    hints.push(InheritedHintDto {
                        field: "terminalFontSize",
                        folder,
                        value: format!("{value:.0} pt"),
                    });
                }
                let mut disallowed = Vec::new();
                for candidate in &snapshot.hosts {
                    if would_create_jump_cycle(
                        host_id,
                        candidate.id,
                        &snapshot.hosts,
                        &snapshot.folders,
                        &snapshot.folder_defaults,
                    ) {
                        disallowed.push(candidate.id.to_string());
                    }
                }
                let jump_cycle_error = req
                    .candidate_jump_host_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(|raw_id| raw_id.parse::<RecordId>().ok())
                    .and_then(|candidate_id| {
                        would_create_jump_cycle(
                            host_id,
                            candidate_id,
                            &snapshot.hosts,
                            &snapshot.folders,
                            &snapshot.folder_defaults,
                        )
                        .then(|| {
                            "This jump host creates a ProxyJump cycle or exceeds the 5-hop limit."
                                .to_owned()
                        })
                    });
                let response = EffectiveHostResolutionDto {
                    folder_id,
                    inherited_defaults: merged.into(),
                    hints,
                    disallowed_jump_host_ids: disallowed,
                    jump_cycle_error,
                };
                Ok(RstermBytes::from_vec(serde_json::to_vec(&response)?))
            })
        }
    })
}

/// Lists non-secret identity metadata and trusted `known_hosts` fingerprints.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_list_keychain_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let snapshot = state.vault.snapshot()?;
            let mut identities = Vec::new();
            let mut seen_paths = std::collections::HashSet::<String>::new();
            for key in state.vault.registered_keys()? {
                let norm = key.private_key_path.to_lowercase();
                if seen_paths.insert(norm) {
                    identities.push(KeychainIdentityDto {
                        source: "local_key",
                        host_id: None,
                        label: key.name,
                        detail: if key.fingerprint.is_empty() {
                            key.private_key_path.clone()
                        } else {
                            format!("{} · {}", key.private_key_path, key.fingerprint)
                        },
                        auth: "key",
                        identity_files: vec![key.private_key_path],
                        has_secret: key.has_passphrase,
                    });
                }
            }
            for item in discover_local_ssh_keys() {
                let norm = item
                    .identity_files
                    .first()
                    .map(|p| p.to_lowercase())
                    .unwrap_or_default();
                if norm.is_empty() || seen_paths.insert(norm) {
                    identities.push(item);
                }
            }
            for entry in &snapshot.hosts {
                let host = &entry.value.host;
                if host.auth == AuthMethod::Agent
                    && host.identity_files.is_empty()
                    && !entry.value.has_secret
                {
                    continue;
                }
                let detail = if !host.identity_files.is_empty() {
                    host.identity_files
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(", ")
                } else if entry.value.has_secret {
                    format!("Stored in OS credential store ({})", host.endpoint())
                } else {
                    host.endpoint()
                };
                identities.push(KeychainIdentityDto {
                    source: "host_credential",
                    host_id: Some(entry.id.to_string()),
                    label: host.alias.clone(),
                    detail,
                    auth: auth_to_str(host.auth),
                    identity_files: host
                        .identity_files
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                    has_secret: entry.value.has_secret,
                });
            }
            let known_hosts = snapshot
                .known_keys
                .into_iter()
                .map(|entry| KnownHostDto {
                    id: entry.id,
                    address: entry.value.address,
                    port: entry.value.port,
                    algorithm: entry.value.algorithm,
                    fingerprint: entry.value.fingerprint,
                })
                .collect();
            Ok(RstermBytes::from_vec(serde_json::to_vec(
                &KeychainSnapshotDto {
                    identities,
                    known_hosts,
                },
            )?))
        })
    })
}

/// Saves or updates a trusted `known_hosts` entry.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_known_host_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: SaveKnownHostRequest = serde_json::from_str(&raw)?;
        let key = KnownHostKey {
            address: req.address.trim().to_owned(),
            port: req.port,
            algorithm: req.algorithm.trim().to_owned(),
            fingerprint: req.fingerprint.trim().to_owned(),
        };
        unsafe {
            with_vault(handle, |state| {
                let id = state.vault.save_known_host_key(req.id, &key)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(
                    &NumericIdResponse { id },
                )?))
            })
        }
    })
}

/// Removes a trusted `known_hosts` fingerprint entry.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_delete_known_host(
    handle: *mut RstermVaultHandle,
    known_host_id: i64,
) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            state.vault.delete_known_host_key(known_host_id)?;
            Ok(true)
        })
    })
}

/// Retires and removes a saved host's password or key passphrase from the OS keychain.
///
/// # Safety
/// Any non-null handle must remain live. host_id_ptr must address host_id_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_clear_host_secret(
    handle: *mut RstermVaultHandle,
    host_id_ptr: *const u8,
    host_id_len: usize,
) -> bool {
    guard(false, || {
        let id = parse_record_id(&unsafe { utf8(host_id_ptr, host_id_len) }?, "saved host")?;
        unsafe {
            with_vault(handle, |state| {
                state.vault.clear_host_secret(id)?;
                Ok(true)
            })
        }
    })
}

/// Creates or updates a saved snippet.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_snippet_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: SaveSnippetRequest = serde_json::from_str(&raw)?;
        let snippet = Snippet {
            name: req.name.trim().to_owned(),
            command: req.command,
            tags: req
                .tags
                .into_iter()
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect(),
            description: req.description.trim().to_owned(),
        };
        unsafe {
            with_vault(handle, |state| {
                let id = state.vault.save_snippet(req.id, &snippet)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(
                    &NumericIdResponse { id },
                )?))
            })
        }
    })
}

/// Deletes a saved snippet.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_delete_snippet(
    handle: *mut RstermVaultHandle,
    snippet_id: i64,
) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            state.vault.delete_snippet(snippet_id)?;
            Ok(true)
        })
    })
}

/// Parses `{{var}}` and `{{var:default}}` placeholders from a snippet command template.
///
/// # Safety
/// When template_len > 0, template_ptr must address template_len readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_snippet_parse_variables_json(
    template_ptr: *const u8,
    template_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let template = unsafe { utf8(template_ptr, template_len) }?;
        let variables: Vec<SnippetVariableDto> = parse_snippet_variables(&template)
            .into_iter()
            .map(|var| SnippetVariableDto {
                name: var.name,
                default: var.default,
            })
            .collect();
        Ok(RstermBytes::from_vec(serde_json::to_vec(&variables)?))
    })
}

/// Renders a parameterized snippet template with supplied variable values.
///
/// # Safety
/// json_ptr must address json_len readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_snippet_render_template_json(
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: RenderSnippetRequest = serde_json::from_str(&raw)?;
        let rendered = render_snippet_template(&req.template, &req.values);
        Ok(RstermBytes::from_vec(serde_json::to_vec(
            &RenderSnippetResponse { rendered },
        )?))
    })
}

/// Lists saved Local (-L), Remote (-R), and SOCKS5 (-D) port-forwarding rules.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_list_forwards_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let snapshot = state.vault.snapshot()?;
            let aliases: HashMap<RecordId, &str> = snapshot
                .hosts
                .iter()
                .map(|entry| (entry.id, entry.value.host.alias.as_str()))
                .collect();
            let forwards: Vec<ForwardRuleDto> = snapshot
                .forwards
                .into_iter()
                .map(|entry| {
                    let rule = entry.value;
                    ForwardRuleDto {
                        id: entry.id,
                        name: rule.name,
                        host_id: rule.host.map(|id| id.to_string()),
                        host_alias: rule
                            .host
                            .and_then(|id| aliases.get(&id).copied())
                            .map(str::to_owned),
                        kind: forward_kind_to_str(rule.kind),
                        bind_ip: rule.bind_ip.to_string(),
                        bind_port: rule.bind_port,
                        destination_host: rule.destination.as_ref().map(|d| d.host.clone()),
                        destination_port: rule.destination.as_ref().map(|d| d.port),
                    }
                })
                .collect();
            Ok(RstermBytes::from_vec(serde_json::to_vec(&forwards)?))
        })
    })
}

/// Creates or updates a saved port-forwarding rule.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_forward_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let req: SaveForwardRequest = serde_json::from_str(&raw)?;
        let kind = parse_forward_kind(&req.kind)?;
        let bind_ip: IpAddr = req
            .bind_ip
            .trim()
            .parse()
            .map_err(|_| "Enter a valid IPv4 or IPv6 bind address.")?;
        let host = req
            .host_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|v| parse_record_id(v, "saved host"))
            .transpose()?;
        let destination = if kind == ForwardKind::Dynamic {
            None
        } else {
            let dest_host = req
                .destination_host
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            let dest_port = req.destination_port.unwrap_or(0);
            Some(Destination {
                host: dest_host,
                port: dest_port,
            })
        };
        let rule = ForwardRule {
            name: req.name.trim().to_owned(),
            host,
            kind,
            bind_ip,
            bind_port: req.bind_port,
            destination,
        };
        unsafe {
            with_vault(handle, |state| {
                let id = state.vault.save_forward(req.id, &rule)?;
                Ok(RstermBytes::from_vec(serde_json::to_vec(
                    &NumericIdResponse { id },
                )?))
            })
        }
    })
}

/// Deletes a saved port-forwarding rule.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_delete_forward(
    handle: *mut RstermVaultHandle,
    forward_id: i64,
) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            state.vault.delete_forward(forward_id)?;
            Ok(true)
        })
    })
}

/// # Safety
/// The vault handle must remain live throughout this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_last_view(
    handle: *mut RstermVaultHandle,
    hosts_page: bool,
) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            state.vault.save_last_active_view_hosts_page(hosts_page)?;
            Ok(true)
        })
    })
}

/// # Safety
/// The vault handle must remain live throughout this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_mark_connected(
    handle: *mut RstermVaultHandle,
    id: i64,
    timestamp_ms: i64,
) -> bool {
    guard(false, || unsafe {
        with_vault(handle, |state| {
            state.vault.mark_host_connected(id, timestamp_ms)?;
            Ok(true)
        })
    })
}

/// Returns the normalized `AppSettings` alongside all available built-in and custom themes.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_get_settings_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let settings = state.vault.app_settings()?;
            let available_themes = all_themes(&settings.custom_themes)
                .into_iter()
                .map(ThemeOptionDto::from)
                .collect();
            Ok(RstermBytes::from_vec(serde_json::to_vec(
                &SettingsBundleDto {
                    starts_on_hosts_page: settings
                        .starts_on_hosts_page(state.vault.last_active_view_hosts_page()?),
                    settings,
                    available_themes,
                },
            )?))
        })
    })
}

/// Persists normalized `AppSettings` to the encrypted vault while preserving sync transport
/// configuration managed exclusively by the `rsterm_sync_*` endpoints.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_save_settings_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> bool {
    guard(false, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let mut settings: AppSettings = serde_json::from_str(&raw)?;
        unsafe {
            with_vault(handle, |state| {
                let current = state.vault.app_settings()?;
                preserve_sync_fields(&mut settings, &current);
                state.vault.save_app_settings(&settings)?;
                Ok(true)
            })
        }
    })
}

/// Exports secret-free `AppSettings` as a versioned JSON backup string.
///
/// # Safety
/// Any non-null handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_export_settings_json(
    handle: *mut RstermVaultHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_vault(handle, |state| {
            let settings = state.vault.app_settings()?;
            let exported = export_settings_json(&settings)?;
            Ok(RstermBytes::from_vec(exported.into_bytes()))
        })
    })
}

/// Validates and imports a secret-free versioned `AppSettings` JSON backup into the vault.
///
/// # Safety
/// Any non-null handle must remain live. json_ptr must address json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_vault_import_settings_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> bool {
    guard(false, || {
        let raw = unsafe { utf8(json_ptr, json_len) }?;
        let mut imported = import_settings_json(&raw)?;
        unsafe {
            with_vault(handle, |state| {
                let current = state.vault.app_settings()?;
                preserve_sync_fields(&mut imported, &current);
                state.vault.save_app_settings(&imported)?;
                Ok(true)
            })
        }
    })
}

fn preserve_sync_fields(target: &mut AppSettings, current: &AppSettings) {
    target.sync_enabled = current.sync_enabled;
    target.webdav_url = current.webdav_url.clone();
    target.webdav_username = current.webdav_username.clone();
    target.sync_include_settings = current.sync_include_settings;
    target.sync_include_secrets = current.sync_include_secrets;
    target.sync_auto = current.sync_auto;
}
