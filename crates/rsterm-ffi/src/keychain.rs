//! C ABI endpoints for built-in OpenSSH `ed25519` key generation, public-key extraction,
//! and 1-click `ssh-copy-id` deployment to saved hosts.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rsterm::{
    domain::host::{AuthMethod, HostPlacement, RecordId},
    ssh::keygen::{
        DeployKeyOutcome, DeployKeyParams, GenerateKeyRequest, default_ssh_dir,
        deploy_public_key_to_host, generate_ed25519_key, read_public_key,
    },
    storage::vault::{RegisteredKey, SecretChange},
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{FfiResult, RstermBytes, RstermVaultHandle, guard, session, utf8, with_vault};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenerateEd25519Request {
    name: String,
    #[serde(default)]
    directory: Option<String>,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    save_passphrase_to_keychain: bool,
    #[serde(default)]
    overwrite: bool,
}

impl Drop for GenerateEd25519Request {
    fn drop(&mut self) {
        if let Some(p) = self.passphrase.as_mut() {
            p.zeroize();
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeneratedKeyResponse {
    name: String,
    private_key_path: String,
    public_key_path: String,
    public_key: String,
    comment: String,
    fingerprint: String,
    encrypted: bool,
    passphrase_saved: bool,
    default_ssh_dir: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicKeyResponse {
    public_key: String,
    algorithm: String,
    fingerprint: String,
    comment: String,
    public_key_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeployKeyRequest {
    host_id: String,
    key_path: String,
    #[serde(default)]
    switch_host_auth: bool,
    #[serde(default)]
    trust_unknown_host_key: bool,
    #[serde(default)]
    inline_secret: Option<String>,
}

impl Drop for DeployKeyRequest {
    fn drop(&mut self) {
        if let Some(s) = self.inline_secret.as_mut() {
            s.zeroize();
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeployKeyResponse {
    status: &'static str,
    message: String,
    host_auth_switched: bool,
    endpoint: Option<String>,
    algorithm: Option<String>,
    fingerprint: Option<String>,
    prompt: Option<String>,
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .clamp(1, i64::MAX as u128) as i64
}

fn parse_record_id(raw: &str) -> FfiResult<RecordId> {
    raw.trim()
        .parse::<RecordId>()
        .map_err(|_| "Invalid saved host ID.".into())
}

/// Generates an OpenSSH-format `ed25519` keypair (with optional passphrase encryption),
/// saves private (`0600` / restricted ACL) + `.pub` files, registers it in the Vault Keychain,
/// and optionally stores the passphrase in the OS credential store.
///
/// # Safety
/// `handle` must be live; `json_ptr` must address `json_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_keychain_generate_ed25519_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = Zeroizing::new(unsafe { utf8(json_ptr, json_len) }?);
        let req: GenerateEd25519Request = serde_json::from_str(&raw)?;
        let directory = req
            .directory
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let passphrase = req
            .passphrase
            .as_deref()
            .filter(|p| !p.is_empty())
            .map(|p| Zeroizing::new(p.to_owned()));

        let generated = generate_ed25519_key(GenerateKeyRequest {
            name: req.name.clone(),
            directory,
            comment: req.comment.clone(),
            passphrase: passphrase.clone(),
            overwrite: req.overwrite,
        })?;

        let private_key_str = generated.private_key_path.to_string_lossy().into_owned();
        let public_key_str = generated.public_key_path.to_string_lossy().into_owned();
        let passphrase_bytes = if req.save_passphrase_to_keychain {
            passphrase.as_ref().map(|p| p.as_bytes())
        } else {
            None
        };

        let registered = unsafe {
            with_vault(handle, |state| {
                let entry = RegisteredKey {
                    id: String::new(),
                    name: generated.name.clone(),
                    private_key_path: private_key_str.clone(),
                    public_key_path: public_key_str.clone(),
                    comment: generated.comment.clone(),
                    fingerprint: generated.fingerprint.clone(),
                    has_passphrase: passphrase_bytes.is_some(),
                    created_at_ms: now_epoch_ms(),
                };
                Ok(state.vault.register_key(entry, passphrase_bytes)?)
            })?
        };

        let default_dir = default_ssh_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let response = GeneratedKeyResponse {
            name: generated.name,
            private_key_path: private_key_str,
            public_key_path: public_key_str,
            public_key: generated.public_key,
            comment: generated.comment,
            fingerprint: generated.fingerprint,
            encrypted: generated.encrypted,
            passphrase_saved: registered.has_passphrase,
            default_ssh_dir: default_dir,
        };
        Ok(RstermBytes::from_vec(serde_json::to_vec(&response)?))
    })
}

/// Reads an OpenSSH public key line (`ssh-ed25519 ...`) and SHA-256 fingerprint from either a
/// `.pub` file or its paired OpenSSH private key file.
///
/// # Safety
/// `key_path_ptr` must address `key_path_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_keychain_get_public_key_json(
    key_path_ptr: *const u8,
    key_path_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let key_path = unsafe { utf8(key_path_ptr, key_path_len) }?;
        let trimmed = key_path.trim();
        if trimmed.is_empty() {
            return Err("Enter a path to an SSH key file.".into());
        }
        let info = read_public_key(Path::new(trimmed))?;
        let response = PublicKeyResponse {
            public_key: info.public_key,
            algorithm: info.algorithm,
            fingerprint: info.fingerprint,
            comment: info.comment,
            public_key_path: info
                .public_key_path
                .map(|p| p.to_string_lossy().into_owned()),
        };
        Ok(RstermBytes::from_vec(serde_json::to_vec(&response)?))
    })
}

/// Deploys a public key to a saved host's `~/.ssh/authorized_keys` via `rsterm`'s `russh` engine
/// (1-click `ssh-copy-id`), honoring folder defaults, `ProxyJump`, and TOFU host-key verification.
///
/// # Safety
/// `handle` must be live; `json_ptr` must address `json_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_keychain_deploy_key_json(
    handle: *mut RstermVaultHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = Zeroizing::new(unsafe { utf8(json_ptr, json_len) }?);
        let req: DeployKeyRequest = serde_json::from_str(&raw)?;
        let host_id = parse_record_id(&req.host_id)?;
        let key_path_trimmed = req.key_path.trim();
        if key_path_trimmed.is_empty() {
            return Err("Select an SSH key to deploy.".into());
        }
        let pub_info = read_public_key(Path::new(key_path_trimmed))?;

        let (effective_host, jump_host_id, vault_path, keepalive_seconds) = unsafe {
            with_vault(handle, |state| {
                let settings = state.vault.app_settings()?;
                let snapshot = state.vault.snapshot()?;
                let effective = snapshot
                    .effective_host(host_id)
                    .ok_or("The selected saved host no longer exists.")?;
                Ok((
                    effective.host,
                    effective.jump_host_id,
                    state.path.clone(),
                    settings.keepalive_seconds,
                ))
            })?
        };

        let inline_secret = req
            .inline_secret
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| Zeroizing::new(s.as_bytes().to_vec()));

        let runtime = session::shared_runtime()?;
        let outcome = runtime.client(vault_path.clone()).tokio_handle().block_on(
            deploy_public_key_to_host(DeployKeyParams {
                host: effective_host,
                saved_id: Some(host_id),
                jump_host_id,
                public_key_line: pub_info.public_key,
                vault_path,
                keepalive_seconds,
                trust_unknown_host_key: req.trust_unknown_host_key,
                inline_secret,
            }),
        )?;

        let mut host_auth_switched = false;
        let private_key_path = key_path_trimmed
            .strip_suffix(".pub")
            .unwrap_or(key_path_trimmed);

        if req.switch_host_auth
            && matches!(
                outcome,
                DeployKeyOutcome::Added | DeployKeyOutcome::AlreadyPresent
            )
        {
            unsafe {
                with_vault(handle, |state| {
                    let snapshot = state.vault.snapshot()?;
                    let entry = snapshot
                        .hosts
                        .iter()
                        .find(|h| h.id == host_id)
                        .ok_or("The selected saved host no longer exists.")?;
                    let record = &entry.value;
                    let mut updated_host = record.host.clone();
                    updated_host.auth = AuthMethod::Key;
                    let key_buf = PathBuf::from(private_key_path);
                    updated_host.identity_files.retain(|p| {
                        p.to_string_lossy().to_lowercase() != private_key_path.to_lowercase()
                    });
                    updated_host.identity_files.insert(0, key_buf);

                    let placement = HostPlacement {
                        folder_path: snapshot.folder_path(record.folder),
                        tags: snapshot
                            .tag_names(&record.tags)
                            .map(str::to_owned)
                            .collect(),
                        startup_snippet: record.startup_snippet,
                        jump_host_id: record.jump_host_id.clone(),
                        startup_command: record.startup_command.clone(),
                    };
                    let secret_change = match state
                        .vault
                        .load_registered_key_passphrase(private_key_path)?
                    {
                        Some(pass) => SecretChange::Set(pass),
                        None => SecretChange::Keep,
                    };
                    state.vault.save_host(
                        Some(host_id),
                        updated_host,
                        &placement,
                        secret_change,
                    )?;
                    host_auth_switched = true;
                    Ok(())
                })?;
            }
        }

        let response = match outcome {
            DeployKeyOutcome::Added => DeployKeyResponse {
                status: "added",
                message: if host_auth_switched {
                    "Public key added to ~/.ssh/authorized_keys and host authentication switched to this key.".into()
                } else {
                    "Public key added to ~/.ssh/authorized_keys.".into()
                },
                host_auth_switched,
                endpoint: None,
                algorithm: None,
                fingerprint: None,
                prompt: None,
            },
            DeployKeyOutcome::AlreadyPresent => DeployKeyResponse {
                status: "alreadyPresent",
                message: if host_auth_switched {
                    "Public key was already present in ~/.ssh/authorized_keys. Host authentication switched to this key.".into()
                } else {
                    "Public key is already present in ~/.ssh/authorized_keys (no duplicate added)."
                        .into()
                },
                host_auth_switched,
                endpoint: None,
                algorithm: None,
                fingerprint: None,
                prompt: None,
            },
            DeployKeyOutcome::HostKeyPrompt {
                endpoint,
                algorithm,
                fingerprint,
            } => DeployKeyResponse {
                status: "hostKeyPrompt",
                message: format!(
                    "Verify unknown host key for {endpoint} ({algorithm} {fingerprint}) before deploying."
                ),
                host_auth_switched: false,
                endpoint: Some(endpoint),
                algorithm: Some(algorithm),
                fingerprint: Some(fingerprint),
                prompt: None,
            },
            DeployKeyOutcome::CredentialPrompt { endpoint, prompt } => DeployKeyResponse {
                status: "credentialPrompt",
                message: format!("Authentication required for {endpoint} ({prompt})."),
                host_auth_switched: false,
                endpoint: Some(endpoint),
                algorithm: None,
                fingerprint: None,
                prompt: Some(prompt.to_owned()),
            },
        };
        Ok(RstermBytes::from_vec(serde_json::to_vec(&response)?))
    })
}
