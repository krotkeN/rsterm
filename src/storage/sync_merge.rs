//! Deterministic per-record LWW + tombstone merge and Vault sync export/apply transactions.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::IpAddr,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::domain::{
    folder::FolderDefaults,
    forward::{Destination, ForwardKind, ForwardRule},
    host::{AuthMethod, Host, HostOverrides, RecordId},
    settings::AppSettings,
    snippet::Snippet,
};

use super::vault::{
    ENTITY_TYPE_FOLDER_DEFAULT, ENTITY_TYPE_HOST, ENTITY_TYPE_PORT_FORWARD, ENTITY_TYPE_SNIPPET,
    HostData, META_SETTINGS_UPDATED_AT_MS, Table, Vault, VaultError, canonical_folder_path_key,
    decode_record, delete_record, find_or_create_folder, folded, folder_path_for_id, folders,
    list_records, now_epoch_ms, open, put_record, retire_credential, seal, write_sync_meta,
};

/// Tombstones older than 90 days are pruned on export and merge.
pub const TOMBSTONE_RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncHost {
    pub sync_id: String,
    pub updated_at_ms: i64,
    pub device_id: String,
    pub host: Host,
    #[serde(default)]
    pub folder_path: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub startup_snippet_sync_id: Option<String>,
    #[serde(default)]
    pub last_connected_at_ms: Option<i64>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub jump_host_sync_id: Option<String>,
    #[serde(default)]
    pub forward_agent: bool,
    #[serde(default)]
    pub startup_command: Option<String>,
    /// Optional base64-encoded host password/passphrase (strictly omitted unless `sync_include_secrets == true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_b64: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncFolderDefault {
    pub path_key: String,
    pub folder_path: Vec<String>,
    pub updated_at_ms: i64,
    pub device_id: String,
    pub defaults: FolderDefaults,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncSnippet {
    pub sync_id: String,
    pub updated_at_ms: i64,
    pub device_id: String,
    pub snippet: Snippet,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncPortForward {
    pub sync_id: String,
    pub updated_at_ms: i64,
    pub device_id: String,
    #[serde(default)]
    pub host_sync_id: Option<String>,
    pub name: String,
    pub kind: ForwardKind,
    pub bind_ip: IpAddr,
    pub bind_port: u16,
    #[serde(default)]
    pub destination: Option<Destination>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncTombstone {
    pub entity_type: String,
    pub entity_id: String,
    pub deleted_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedAppSettings {
    pub updated_at_ms: i64,
    pub device_id: String,
    pub settings: AppSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncVaultPayload {
    #[serde(default)]
    pub hosts: Vec<SyncHost>,
    #[serde(default)]
    pub folder_defaults: Vec<SyncFolderDefault>,
    #[serde(default)]
    pub snippets: Vec<SyncSnippet>,
    #[serde(default)]
    pub port_forwards: Vec<SyncPortForward>,
    #[serde(default)]
    pub tombstones: Vec<SyncTombstone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_settings: Option<SyncedAppSettings>,
}

fn lww_wins(candidate: (i64, &str), incumbent: (i64, &str)) -> bool {
    candidate.0 > incumbent.0 || (candidate.0 == incumbent.0 && candidate.1 > incumbent.1)
}

fn merge_max_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// Deterministically merges local and remote vault snapshots per entity ID using
/// `(updated_at_ms, device_id)` LWW rules and tombstone deletion timestamps.
///
/// Guarantees:
/// - Deleting a bastion host on Device A cleanly clears orphaned `jump_host_sync_id`
///   pointers on hosts and `folder_defaults` on Device B.
/// - `last_connected_at_ms` is max-merged across devices regardless of which edit won LWW.
/// - Host secrets are strictly stripped when `include_secrets == false`.
/// - Tombstones older than 90 days are pruned.
pub fn merge_sync_payloads(
    local: &SyncVaultPayload,
    remote: &SyncVaultPayload,
    include_secrets: bool,
    now_ms: i64,
) -> SyncVaultPayload {
    let min_tombstone_ts = now_ms.saturating_sub(TOMBSTONE_RETENTION_MS);
    let mut tombstones: BTreeMap<(String, String), i64> = BTreeMap::new();
    for t in local.tombstones.iter().chain(remote.tombstones.iter()) {
        if t.deleted_at_ms < min_tombstone_ts {
            continue;
        }
        let key = (t.entity_type.clone(), t.entity_id.clone());
        tombstones
            .entry(key)
            .and_modify(|ts| *ts = (*ts).max(t.deleted_at_ms))
            .or_insert(t.deleted_at_ms);
    }

    // 1. Merge Hosts
    let mut host_map: BTreeMap<String, SyncHost> = BTreeMap::new();
    for h in &local.hosts {
        let mut entry = h.clone();
        if !include_secrets {
            entry.secret_b64 = None;
        }
        host_map.insert(entry.sync_id.clone(), entry);
    }
    for r in &remote.hosts {
        let mut remote_entry = r.clone();
        if !include_secrets {
            remote_entry.secret_b64 = None;
        }
        match host_map.get_mut(&remote_entry.sync_id) {
            Some(existing) => {
                let merged_last_connected = merge_max_opt(
                    existing.last_connected_at_ms,
                    remote_entry.last_connected_at_ms,
                );
                if lww_wins(
                    (remote_entry.updated_at_ms, &remote_entry.device_id),
                    (existing.updated_at_ms, &existing.device_id),
                ) {
                    remote_entry.last_connected_at_ms = merged_last_connected;
                    *existing = remote_entry;
                } else {
                    existing.last_connected_at_ms = merged_last_connected;
                }
            }
            None => {
                host_map.insert(remote_entry.sync_id.clone(), remote_entry);
            }
        }
    }
    let mut hosts: Vec<SyncHost> = Vec::new();
    for (id, host) in host_map {
        let key = (ENTITY_TYPE_HOST.to_owned(), id);
        if let Some(&deleted_at) = tombstones.get(&key) {
            if deleted_at >= host.updated_at_ms {
                continue;
            }
            tombstones.remove(&key);
        }
        hosts.push(host);
    }

    // 2. Merge Snippets
    let mut snippet_map: BTreeMap<String, SyncSnippet> = BTreeMap::new();
    for s in &local.snippets {
        snippet_map.insert(s.sync_id.clone(), s.clone());
    }
    for r in &remote.snippets {
        match snippet_map.get_mut(&r.sync_id) {
            Some(existing) => {
                if lww_wins(
                    (r.updated_at_ms, &r.device_id),
                    (existing.updated_at_ms, &existing.device_id),
                ) {
                    *existing = r.clone();
                }
            }
            None => {
                snippet_map.insert(r.sync_id.clone(), r.clone());
            }
        }
    }
    let mut snippets: Vec<SyncSnippet> = Vec::new();
    for (id, snippet) in snippet_map {
        let key = (ENTITY_TYPE_SNIPPET.to_owned(), id);
        if let Some(&deleted_at) = tombstones.get(&key) {
            if deleted_at >= snippet.updated_at_ms {
                continue;
            }
            tombstones.remove(&key);
        }
        snippets.push(snippet);
    }

    // 3. Merge Folder Defaults
    let mut folder_default_map: BTreeMap<String, SyncFolderDefault> = BTreeMap::new();
    for fd in &local.folder_defaults {
        folder_default_map.insert(fd.path_key.clone(), fd.clone());
    }
    for r in &remote.folder_defaults {
        match folder_default_map.get_mut(&r.path_key) {
            Some(existing) => {
                if lww_wins(
                    (r.updated_at_ms, &r.device_id),
                    (existing.updated_at_ms, &existing.device_id),
                ) {
                    *existing = r.clone();
                }
            }
            None => {
                folder_default_map.insert(r.path_key.clone(), r.clone());
            }
        }
    }
    let mut folder_defaults: Vec<SyncFolderDefault> = Vec::new();
    for (id, fd) in folder_default_map {
        let key = (ENTITY_TYPE_FOLDER_DEFAULT.to_owned(), id);
        if let Some(&deleted_at) = tombstones.get(&key) {
            if deleted_at >= fd.updated_at_ms {
                continue;
            }
            tombstones.remove(&key);
        }
        folder_defaults.push(fd);
    }

    // 4. Merge Port Forwards
    let mut forward_map: BTreeMap<String, SyncPortForward> = BTreeMap::new();
    for f in &local.port_forwards {
        forward_map.insert(f.sync_id.clone(), f.clone());
    }
    for r in &remote.port_forwards {
        match forward_map.get_mut(&r.sync_id) {
            Some(existing) => {
                if lww_wins(
                    (r.updated_at_ms, &r.device_id),
                    (existing.updated_at_ms, &existing.device_id),
                ) {
                    *existing = r.clone();
                }
            }
            None => {
                forward_map.insert(r.sync_id.clone(), r.clone());
            }
        }
    }
    let mut port_forwards: Vec<SyncPortForward> = Vec::new();
    for (id, fwd) in forward_map {
        let key = (ENTITY_TYPE_PORT_FORWARD.to_owned(), id);
        if let Some(&deleted_at) = tombstones.get(&key) {
            if deleted_at >= fwd.updated_at_ms {
                continue;
            }
            tombstones.remove(&key);
        }
        port_forwards.push(fwd);
    }

    // 5. Post-merge referential integrity cleanup
    let surviving_hosts: HashSet<String> = hosts.iter().map(|h| h.sync_id.clone()).collect();
    let surviving_snippets: HashSet<String> = snippets.iter().map(|s| s.sync_id.clone()).collect();

    for host in &mut hosts {
        if let Some(jump_id) = host.jump_host_sync_id.as_deref()
            && (!surviving_hosts.contains(jump_id) || jump_id == host.sync_id)
        {
            host.jump_host_sync_id = None;
        }
        if let Some(snippet_id) = host.startup_snippet_sync_id.as_deref()
            && !surviving_snippets.contains(snippet_id)
        {
            host.startup_snippet_sync_id = None;
        }
        host.host.overrides = host.host.overrides.clone().normalized();
    }

    for fd in &mut folder_defaults {
        if let Some(jump_id) = fd.defaults.default_jump_host_id.as_deref()
            && !surviving_hosts.contains(jump_id)
        {
            fd.defaults.default_jump_host_id = None;
        }
        fd.defaults = fd.defaults.clone().normalized();
    }
    folder_defaults.retain(|fd| !fd.defaults.is_empty());

    port_forwards.retain(|fwd| {
        fwd.host_sync_id
            .as_deref()
            .is_none_or(|hid| surviving_hosts.contains(hid))
    });

    // Deterministic alias disambiguation when two devices independently created hosts with the same alias.
    disambiguate_host_aliases(&mut hosts);
    hosts.sort_by(|a, b| a.sync_id.cmp(&b.sync_id));
    folder_defaults.sort_by(|a, b| a.path_key.cmp(&b.path_key));
    snippets.sort_by(|a, b| a.sync_id.cmp(&b.sync_id));
    port_forwards.sort_by(|a, b| a.sync_id.cmp(&b.sync_id));

    let merged_tombstones: Vec<SyncTombstone> = tombstones
        .into_iter()
        .map(|((entity_type, entity_id), deleted_at_ms)| SyncTombstone {
            entity_type,
            entity_id,
            deleted_at_ms,
        })
        .collect();

    // 6. Merge optional portable AppSettings
    let app_settings = match (&local.app_settings, &remote.app_settings) {
        (Some(l), Some(r)) => {
            if lww_wins(
                (r.updated_at_ms, &r.device_id),
                (l.updated_at_ms, &l.device_id),
            ) {
                Some(SyncedAppSettings {
                    updated_at_ms: r.updated_at_ms,
                    device_id: r.device_id.clone(),
                    settings: r.settings.to_synced_settings(),
                })
            } else {
                Some(SyncedAppSettings {
                    updated_at_ms: l.updated_at_ms,
                    device_id: l.device_id.clone(),
                    settings: l.settings.to_synced_settings(),
                })
            }
        }
        (Some(s), None) | (None, Some(s)) => Some(SyncedAppSettings {
            updated_at_ms: s.updated_at_ms,
            device_id: s.device_id.clone(),
            settings: s.settings.to_synced_settings(),
        }),
        (None, None) => None,
    };

    SyncVaultPayload {
        hosts,
        folder_defaults,
        snippets,
        port_forwards,
        tombstones: merged_tombstones,
        app_settings,
    }
}

fn disambiguate_host_aliases(hosts: &mut [SyncHost]) {
    // Priority order: newer timestamp wins original alias, tie broken by device_id then sync_id.
    let mut order: Vec<usize> = (0..hosts.len()).collect();
    order.sort_by(|&i, &j| {
        hosts[j]
            .updated_at_ms
            .cmp(&hosts[i].updated_at_ms)
            .then_with(|| hosts[j].device_id.cmp(&hosts[i].device_id))
            .then_with(|| hosts[i].sync_id.cmp(&hosts[j].sync_id))
    });
    let mut used = HashSet::<String>::new();
    for idx in order {
        let base = hosts[idx].host.alias.trim().to_owned();
        if used.insert(folded(&base)) {
            continue;
        }
        let mut candidate = format!("{base} (synced)");
        let mut n = 2usize;
        while !used.insert(folded(&candidate)) {
            candidate = format!("{base} (synced {n})");
            n += 1;
        }
        hosts[idx].host.alias = candidate;
    }
}

impl Vault {
    /// Exports the local vault into a canonical `SyncVaultPayload` ready for encryption and upload.
    ///
    /// Strictly excludes private key files, OS keychain master keys, `known_hosts`, and
    /// host passwords/passphrases (unless `include_secrets == true`).
    pub fn export_sync_payload(
        &self,
        include_settings: bool,
        include_secrets: bool,
        now_ms: i64,
    ) -> Result<SyncVaultPayload, VaultError> {
        let meta = self.sync_metadata()?;
        let device_id = meta.device_id;
        let all_folders = folders(&self.connection, &self.cipher)?;
        let all_tags = list_records::<String>(&self.connection, &self.cipher, Table::Tags)?;
        let tag_by_id: HashMap<RecordId, String> =
            all_tags.into_iter().map(|t| (t.id, t.value)).collect();

        // Map local snippet IDs <-> sync_ids
        let mut snippet_id_to_sync = HashMap::<RecordId, String>::new();
        let mut snippets = Vec::new();
        {
            let mut stmt = self
                .connection
                .prepare("SELECT id, payload, sync_id, updated_at_ms FROM snippets ORDER BY id")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: RecordId = row.get(0)?;
                let payload: Vec<u8> = row.get(1)?;
                let sync_id: String = row.get(2)?;
                let updated_at_ms: i64 = row.get(3)?;
                let snippet: Snippet = decode_record(&self.cipher, Table::Snippets, id, &payload)?;
                snippet_id_to_sync.insert(id, sync_id.clone());
                snippets.push(SyncSnippet {
                    sync_id,
                    updated_at_ms,
                    device_id: device_id.clone(),
                    snippet,
                });
            }
        }

        // Map local host_tags
        let mut host_tag_links = HashMap::<RecordId, Vec<String>>::new();
        {
            let mut stmt = self
                .connection
                .prepare("SELECT host, tag FROM host_tags ORDER BY tag")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, RecordId>(0)?, row.get::<_, RecordId>(1)?))
            })?;
            for entry in rows {
                let (host_id, tag_id) = entry?;
                if let Some(name) = tag_by_id.get(&tag_id) {
                    host_tag_links
                        .entry(host_id)
                        .or_default()
                        .push(name.clone());
                }
            }
        }

        // First pass: collect local host ID -> sync_id mapping so jump_host_id & port_forwards resolve cleanly
        let mut host_id_to_sync = HashMap::<RecordId, String>::new();
        {
            let mut stmt = self
                .connection
                .prepare("SELECT id, sync_id FROM hosts ORDER BY id")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, RecordId>(0)?, row.get::<_, String>(1)?))
            })?;
            for entry in rows {
                let (id, sync_id) = entry?;
                host_id_to_sync.insert(id, sync_id);
            }
        }

        // Export hosts
        let mut hosts = Vec::new();
        {
            let mut stmt = self.connection.prepare(
                "SELECT id, payload, folder, startup_snippet, overrides, last_connected_at_ms,
                        pinned, jump_host_id, forward_agent, startup_command, sync_id, updated_at_ms
                 FROM hosts ORDER BY id",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: RecordId = row.get(0)?;
                let payload: Vec<u8> = row.get(1)?;
                let folder_id: Option<RecordId> = row.get(2)?;
                let startup_snippet: Option<RecordId> = row.get(3)?;
                let overrides_blob: Option<Vec<u8>> = row.get(4)?;
                let last_connected_at_ms: Option<i64> = row.get(5)?;
                let pinned: bool = row.get::<_, i64>(6)? != 0;
                let jump_host_id: Option<String> = row.get(7)?;
                let forward_agent_col: bool = row.get::<_, i64>(8)? != 0;
                let startup_command_blob: Option<Vec<u8>> = row.get(9)?;
                let sync_id: String = row.get(10)?;
                let updated_at_ms: i64 = row.get(11)?;

                let mut data: HostData = decode_record(&self.cipher, Table::Hosts, id, &payload)?;
                if let Some(blob) = overrides_blob {
                    let aad = format!("hosts:{id}:overrides");
                    let plain = open(&self.cipher, &aad, &blob)?;
                    let overrides: HostOverrides =
                        serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
                    data.host.overrides = overrides.normalized();
                } else {
                    data.host.overrides = data.host.overrides.normalized();
                }
                let forward_agent = forward_agent_col || data.host.forward_agent;
                data.host.forward_agent = forward_agent;
                let startup_command = if let Some(blob) = startup_command_blob {
                    let aad = format!("hosts:{id}:startup_command");
                    let plain = open(&self.cipher, &aad, &blob)?;
                    let cmd: String =
                        serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
                    let trimmed = cmd.trim().to_owned();
                    (!trimmed.is_empty()).then_some(trimmed)
                } else {
                    None
                };

                let folder_path = folder_id
                    .map(|fid| folder_path_for_id(&all_folders, fid))
                    .unwrap_or_default();
                let mut tags = host_tag_links.remove(&id).unwrap_or_default();
                tags.sort();
                let startup_snippet_sync_id =
                    startup_snippet.and_then(|sid| snippet_id_to_sync.get(&sid).cloned());
                let jump_host_sync_id = jump_host_id
                    .as_deref()
                    .and_then(|raw| raw.trim().parse::<RecordId>().ok())
                    .and_then(|jid| host_id_to_sync.get(&jid).cloned());

                let secret_b64 = if include_secrets {
                    match data.credential.as_deref() {
                        Some(cred_name) => self
                            .secrets
                            .get(cred_name)?
                            .map(|sec| STANDARD.encode(sec.as_slice())),
                        None => None,
                    }
                } else {
                    None
                };

                hosts.push(SyncHost {
                    sync_id,
                    updated_at_ms,
                    device_id: device_id.clone(),
                    host: data.host,
                    folder_path,
                    tags,
                    startup_snippet_sync_id,
                    last_connected_at_ms,
                    pinned,
                    jump_host_sync_id,
                    forward_agent,
                    startup_command,
                    secret_b64,
                });
            }
        }

        // Export folder defaults
        let mut folder_defaults = Vec::new();
        {
            let mut stmt = self.connection.prepare(
                "SELECT folder, payload, updated_at_ms FROM folder_defaults ORDER BY folder",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let folder_id: RecordId = row.get(0)?;
                let bytes: Vec<u8> = row.get(1)?;
                let updated_at_ms: i64 = row.get(2)?;
                let aad = format!("folder_defaults:{folder_id}");
                let plain = open(&self.cipher, &aad, &bytes)?;
                let mut defaults: FolderDefaults =
                    serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
                defaults = defaults.normalized();
                if defaults.is_empty() {
                    continue;
                }
                defaults.default_jump_host_id = defaults
                    .default_jump_host_id
                    .as_deref()
                    .and_then(|raw| raw.trim().parse::<RecordId>().ok())
                    .and_then(|jid| host_id_to_sync.get(&jid).cloned());
                let folder_path = folder_path_for_id(&all_folders, folder_id);
                let path_key = canonical_folder_path_key(&folder_path);
                if path_key.is_empty() {
                    continue;
                }
                folder_defaults.push(SyncFolderDefault {
                    path_key,
                    folder_path,
                    updated_at_ms,
                    device_id: device_id.clone(),
                    defaults,
                });
            }
        }

        // Export port forwards
        let mut port_forwards = Vec::new();
        {
            let mut stmt = self.connection.prepare(
                "SELECT id, payload, sync_id, updated_at_ms FROM port_forwards ORDER BY id",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: RecordId = row.get(0)?;
                let payload: Vec<u8> = row.get(1)?;
                let sync_id: String = row.get(2)?;
                let updated_at_ms: i64 = row.get(3)?;
                let rule: ForwardRule = decode_record(&self.cipher, Table::Forwards, id, &payload)?;
                let host_sync_id = rule.host.and_then(|hid| host_id_to_sync.get(&hid).cloned());
                port_forwards.push(SyncPortForward {
                    sync_id,
                    updated_at_ms,
                    device_id: device_id.clone(),
                    host_sync_id,
                    name: rule.name,
                    kind: rule.kind,
                    bind_ip: rule.bind_ip,
                    bind_port: rule.bind_port,
                    destination: rule.destination,
                });
            }
        }

        // Export non-expired tombstones
        let min_tombstone_ts = now_ms.saturating_sub(TOMBSTONE_RETENTION_MS);
        let mut tombstones: Vec<SyncTombstone> = self
            .sync_tombstones()?
            .into_iter()
            .filter(|(_, _, ts)| *ts >= min_tombstone_ts)
            .map(|(entity_type, entity_id, deleted_at_ms)| SyncTombstone {
                entity_type,
                entity_id,
                deleted_at_ms,
            })
            .collect();

        hosts.sort_by(|a, b| a.sync_id.cmp(&b.sync_id));
        folder_defaults.sort_by(|a, b| a.path_key.cmp(&b.path_key));
        snippets.sort_by(|a, b| a.sync_id.cmp(&b.sync_id));
        port_forwards.sort_by(|a, b| a.sync_id.cmp(&b.sync_id));
        tombstones.sort_by(|a, b| {
            a.entity_type
                .cmp(&b.entity_type)
                .then_with(|| a.entity_id.cmp(&b.entity_id))
        });

        let app_settings = if include_settings {
            let local_settings = self.app_settings()?;
            Some(SyncedAppSettings {
                updated_at_ms: meta.settings_updated_at_ms,
                device_id,
                settings: local_settings.to_synced_settings(),
            })
        } else {
            None
        };

        Ok(SyncVaultPayload {
            hosts,
            folder_defaults,
            snippets,
            port_forwards,
            tombstones,
            app_settings,
        })
    }

    /// Atomically applies a merged `SyncVaultPayload` into the local SQLite vault.
    ///
    /// Returns `Some(updated_settings)` if portable settings were updated from the sync payload.
    pub fn apply_sync_payload(
        &mut self,
        merged: &SyncVaultPayload,
        apply_settings: bool,
        apply_secrets: bool,
    ) -> Result<Option<AppSettings>, VaultError> {
        let mut pending_secrets: Vec<(String, Zeroizing<Vec<u8>>)> = Vec::new();
        // Another connection can commit changes while WebDAV is in flight.
        // Lock out writers before reading the latest state, through the final commit.
        let tx =
            rusqlite::Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let now = now_epoch_ms();
        let latest = self.export_sync_payload(apply_settings, apply_secrets, now)?;
        let merged = merge_sync_payloads(&latest, merged, apply_secrets, now);

        // 1. Apply Snippets
        let mut existing_snippets = HashMap::<String, RecordId>::new();
        {
            let mut stmt = tx.prepare("SELECT id, sync_id FROM snippets")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, RecordId>(0)?, row.get::<_, String>(1)?))
            })?;
            for entry in rows {
                let (id, sync_id) = entry?;
                existing_snippets.insert(sync_id, id);
            }
        }
        let mut snippet_sync_to_local = HashMap::<String, RecordId>::new();
        let mut kept_snippet_ids = HashSet::<RecordId>::new();
        for s in &merged.snippets {
            let existing_id = existing_snippets.get(&s.sync_id).copied();
            let id = put_record(&tx, &self.cipher, Table::Snippets, existing_id, &s.snippet)?;
            tx.execute(
                "UPDATE snippets SET sync_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![s.sync_id, s.updated_at_ms, id],
            )?;
            snippet_sync_to_local.insert(s.sync_id.clone(), id);
            kept_snippet_ids.insert(id);
        }
        for (_, old_id) in existing_snippets {
            if !kept_snippet_ids.contains(&old_id) {
                delete_record(&tx, Table::Snippets, old_id)?;
            }
        }

        // 2. Apply Hosts (Pass 1: insert/update core row and map sync_id -> local RecordId)
        let mut existing_hosts = HashMap::<String, (RecordId, HostData)>::new();
        {
            let mut stmt = tx.prepare("SELECT id, payload, sync_id FROM hosts")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: RecordId = row.get(0)?;
                let payload: Vec<u8> = row.get(1)?;
                let sync_id: String = row.get(2)?;
                let data: HostData = decode_record(&self.cipher, Table::Hosts, id, &payload)?;
                existing_hosts.insert(sync_id, (id, data));
            }
        }

        let mut host_sync_to_local = HashMap::<String, RecordId>::new();
        let mut kept_host_ids = HashSet::<RecordId>::new();
        let mut existing_tags = list_records::<String>(&tx, &self.cipher, Table::Tags)?;
        let mut existing_folders = folders(&tx, &self.cipher)?;

        for h in &merged.hosts {
            let previous = existing_hosts.get(&h.sync_id);
            let existing_id = previous.map(|(id, _)| *id);
            let old_cred = previous.and_then(|(_, data)| data.credential.as_deref());

            // Resolve credential
            let credential = if apply_secrets
                && matches!(h.host.auth, AuthMethod::Key | AuthMethod::Password)
                && let Some(secret_b64) = &h.secret_b64
            {
                let decoded = Zeroizing::new(
                    STANDARD
                        .decode(secret_b64)
                        .map_err(|_| VaultError::Encoding)?,
                );
                if decoded.is_empty() {
                    if let Some(old) = old_cred {
                        retire_credential(&tx, old)?;
                    }
                    None
                } else {
                    let mut rand_id = [0u8; 16];
                    getrandom::fill(&mut rand_id).map_err(|_| VaultError::Random)?;
                    let new_name = format!("host-{:032x}", u128::from_le_bytes(rand_id));
                    if let Some(old) = old_cred {
                        retire_credential(&tx, old)?;
                    }
                    pending_secrets.push((new_name.clone(), decoded));
                    Some(new_name)
                }
            } else if previous.is_some_and(|(_, data)| {
                data.host
                    .keeps_credential(h.host.auth, &h.host.identity_files)
            }) {
                old_cred.map(str::to_owned)
            } else {
                if let Some(old) = old_cred {
                    retire_credential(&tx, old)?;
                }
                None
            };

            let mut core_host = h.host.clone();
            let overrides = core_host.overrides.clone().normalized();
            core_host.overrides = HostOverrides::default();
            core_host.forward_agent = h.forward_agent || core_host.forward_agent;

            let data = HostData {
                host: core_host,
                credential,
                imported_alias: previous.and_then(|(_, d)| d.imported_alias.clone()),
            };
            let id = put_record(&tx, &self.cipher, Table::Hosts, existing_id, &data)?;

            // Resolve folder path
            let mut folder_id = None;
            for seg in &h.folder_path {
                let fid =
                    find_or_create_folder(&tx, &self.cipher, &existing_folders, folder_id, seg)?;
                if !existing_folders.iter().any(|f| f.id == fid) {
                    existing_folders = folders(&tx, &self.cipher)?;
                }
                folder_id = Some(fid);
            }

            let overrides_blob = if overrides.is_empty() {
                None
            } else {
                let aad = format!("hosts:{id}:overrides");
                let json = serde_json::to_vec(&overrides).map_err(|_| VaultError::Encoding)?;
                Some(seal(&self.cipher, &aad, &json)?)
            };
            let startup_command_blob = match h
                .startup_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => None,
                Some(cmd) => {
                    let aad = format!("hosts:{id}:startup_command");
                    let json = serde_json::to_vec(cmd).map_err(|_| VaultError::Encoding)?;
                    Some(seal(&self.cipher, &aad, &json)?)
                }
            };
            let startup_snippet = h
                .startup_snippet_sync_id
                .as_deref()
                .and_then(|sid| snippet_sync_to_local.get(sid).copied());

            tx.execute(
                "UPDATE hosts
                 SET folder = ?1,
                     startup_snippet = ?2,
                     overrides = ?3,
                     last_connected_at_ms = ?4,
                     pinned = ?5,
                     forward_agent = ?6,
                     startup_command = ?7,
                     sync_id = ?8,
                     updated_at_ms = ?9
                 WHERE id = ?10",
                params![
                    folder_id,
                    startup_snippet,
                    overrides_blob,
                    h.last_connected_at_ms,
                    i64::from(h.pinned),
                    i64::from(h.forward_agent),
                    startup_command_blob,
                    h.sync_id,
                    h.updated_at_ms,
                    id
                ],
            )?;

            // Update host_tags
            tx.execute("DELETE FROM host_tags WHERE host = ?1", [id])?;
            let mut seen_tags = HashSet::new();
            for tag_name in &h.tags {
                let trimmed = tag_name.trim();
                if trimmed.is_empty() || trimmed.contains(',') {
                    continue;
                }
                let key = folded(trimmed);
                if !seen_tags.insert(key.clone()) {
                    continue;
                }
                let tag_id = match existing_tags.iter().find(|t| folded(&t.value) == key) {
                    Some(t) => t.id,
                    None => {
                        let new_tid = put_record(&tx, &self.cipher, Table::Tags, None, &trimmed)?;
                        existing_tags.push(crate::domain::host::Saved {
                            id: new_tid,
                            value: trimmed.to_owned(),
                        });
                        new_tid
                    }
                };
                tx.execute("INSERT INTO host_tags VALUES (?1, ?2)", params![id, tag_id])?;
            }

            host_sync_to_local.insert(h.sync_id.clone(), id);
            kept_host_ids.insert(id);
        }

        // Pass 2 on Hosts: write resolved jump_host_id (now that every surviving host has a local RecordId)
        for h in &merged.hosts {
            let local_id = host_sync_to_local[&h.sync_id];
            let resolved_jump = h
                .jump_host_sync_id
                .as_deref()
                .and_then(|jid| host_sync_to_local.get(jid))
                .filter(|&&target| target != local_id)
                .map(|target| target.to_string());
            tx.execute(
                "UPDATE hosts SET jump_host_id = ?1 WHERE id = ?2",
                params![resolved_jump, local_id],
            )?;
        }

        // Remove hosts not in merged set
        for (_, (old_id, old_data)) in existing_hosts {
            if !kept_host_ids.contains(&old_id) {
                if let Some(cred) = old_data.credential {
                    retire_credential(&tx, &cred)?;
                }
                delete_record(&tx, Table::Hosts, old_id)?;
            }
        }

        // 3. Apply Folder Defaults
        let mut kept_default_folders = HashSet::<RecordId>::new();
        for fd in &merged.folder_defaults {
            if fd.folder_path.is_empty() {
                continue;
            }
            let mut folder_id = None;
            for seg in &fd.folder_path {
                let fid =
                    find_or_create_folder(&tx, &self.cipher, &existing_folders, folder_id, seg)?;
                if !existing_folders.iter().any(|f| f.id == fid) {
                    existing_folders = folders(&tx, &self.cipher)?;
                }
                folder_id = Some(fid);
            }
            let Some(fid) = folder_id else {
                continue;
            };
            let mut resolved = fd.defaults.clone().normalized();
            resolved.default_jump_host_id = resolved
                .default_jump_host_id
                .as_deref()
                .and_then(|jid| host_sync_to_local.get(jid))
                .map(|id| id.to_string());
            if resolved.is_empty() {
                continue;
            }
            let aad = format!("folder_defaults:{fid}");
            let json = serde_json::to_vec(&resolved).map_err(|_| VaultError::Encoding)?;
            let sealed = seal(&self.cipher, &aad, &json)?;
            tx.execute(
                "INSERT INTO folder_defaults (folder, payload, updated_at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(folder) DO UPDATE SET payload = excluded.payload, updated_at_ms = excluded.updated_at_ms",
                params![fid, sealed, fd.updated_at_ms],
            )?;
            kept_default_folders.insert(fid);
        }
        // Delete folder_defaults not in merged set
        let mut existing_default_folders = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT folder FROM folder_defaults")?;
            let rows = stmt.query_map([], |row| row.get::<_, RecordId>(0))?;
            for entry in rows {
                existing_default_folders.push(entry?);
            }
        }
        for fid in existing_default_folders {
            if !kept_default_folders.contains(&fid) {
                tx.execute("DELETE FROM folder_defaults WHERE folder = ?1", [fid])?;
            }
        }

        // 4. Apply Port Forwards
        let mut existing_forwards = HashMap::<String, RecordId>::new();
        {
            let mut stmt = tx.prepare("SELECT id, sync_id FROM port_forwards")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, RecordId>(0)?, row.get::<_, String>(1)?))
            })?;
            for entry in rows {
                let (id, sync_id) = entry?;
                existing_forwards.insert(sync_id, id);
            }
        }
        let mut kept_forward_ids = HashSet::<RecordId>::new();
        for fwd in &merged.port_forwards {
            let local_host = match &fwd.host_sync_id {
                Some(hs) => match host_sync_to_local.get(hs).copied() {
                    Some(id) => Some(id),
                    None => continue,
                },
                None => None,
            };
            let rule = ForwardRule {
                name: fwd.name.clone(),
                host: local_host,
                kind: fwd.kind,
                bind_ip: fwd.bind_ip,
                bind_port: fwd.bind_port,
                destination: fwd.destination.clone(),
            };
            if rule.validate().is_err() {
                continue;
            }
            let existing_id = existing_forwards.get(&fwd.sync_id).copied();
            let id = put_record(&tx, &self.cipher, Table::Forwards, existing_id, &rule)?;
            tx.execute(
                "UPDATE port_forwards SET sync_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![fwd.sync_id, fwd.updated_at_ms, id],
            )?;
            kept_forward_ids.insert(id);
        }
        for (_, old_id) in existing_forwards {
            if !kept_forward_ids.contains(&old_id) {
                delete_record(&tx, Table::Forwards, old_id)?;
            }
        }

        // 5. Replace sync_tombstones with pruned merged tombstones
        tx.execute("DELETE FROM sync_tombstones", [])?;
        let min_tombstone_ts = now_epoch_ms().saturating_sub(TOMBSTONE_RETENTION_MS);
        for t in &merged.tombstones {
            if t.deleted_at_ms < min_tombstone_ts {
                continue;
            }
            tx.execute(
                "INSERT INTO sync_tombstones (entity_type, entity_id, deleted_at_ms)
                 VALUES (?1, ?2, ?3)",
                params![t.entity_type, t.entity_id, t.deleted_at_ms],
            )?;
        }

        // 6. Optional portable AppSettings merge
        let mut updated_settings = None;
        if apply_settings && let Some(remote_settings) = &merged.app_settings {
            let payload: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT payload FROM app_settings WHERE key = 'app_settings'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let mut local_settings = match payload {
                Some(bytes) => {
                    let plain = open(&self.cipher, "app_settings:app_settings", &bytes)?;
                    serde_json::from_slice::<AppSettings>(&plain)
                        .map_err(|_| VaultError::Encoding)?
                        .normalized()
                }
                None => AppSettings::default().normalized(),
            };
            let before = local_settings.clone();
            local_settings.apply_synced_settings(&remote_settings.settings);
            if local_settings != before {
                let plain =
                    serde_json::to_vec(&local_settings).map_err(|_| VaultError::Encoding)?;
                let sealed = seal(&self.cipher, "app_settings:app_settings", &plain)?;
                tx.execute(
                    "INSERT INTO app_settings (key, payload) VALUES ('app_settings', ?1)
                     ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
                    [sealed],
                )?;
                let font_plain = serde_json::to_vec(&local_settings.font_size)
                    .map_err(|_| VaultError::Encoding)?;
                let font_sealed =
                    seal(&self.cipher, "app_settings:terminal_font_size", &font_plain)?;
                tx.execute(
                    "INSERT INTO app_settings (key, payload) VALUES ('terminal_font_size', ?1)
                     ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
                    [font_sealed],
                )?;
                updated_settings = Some(local_settings);
            }
            write_sync_meta(
                &tx,
                META_SETTINGS_UPDATED_AT_MS,
                &remote_settings.updated_at_ms.to_string(),
            )?;
        }

        // Persist newly imported host secrets to keychain before committing SQLite
        let mut written_secrets: Vec<String> = Vec::new();
        for (name, value) in &pending_secrets {
            if let Err(err) = self.secrets.set(name, value) {
                for prev in written_secrets {
                    let _ = self.secrets.remove(&prev);
                }
                return Err(err.into());
            }
            written_secrets.push(name.clone());
        }

        if let Err(err) = tx.commit() {
            for name in written_secrets {
                let _ = self.secrets.remove(&name);
            }
            return Err(err.into());
        }
        self.purge_retired_credentials();
        Ok(updated_settings)
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    use crate::domain::host::HostPlacement;
    use crate::storage::{keyring::MemorySecretStore, vault::SecretChange};

    use super::*;

    #[test]
    fn applying_a_stale_response_keeps_local_creates_and_deletes() {
        let mut vault = Vault::in_memory(Arc::new(MemorySecretStore::default())).unwrap();
        let snippet = |name: &str| Snippet {
            name: name.into(),
            command: "pwd".into(),
            ..Default::default()
        };
        let old = vault.save_snippet(None, &snippet("old")).unwrap();
        let stale = vault
            .export_sync_payload(false, false, now_epoch_ms())
            .unwrap();
        vault.delete_snippet(old).unwrap();
        vault.save_snippet(None, &snippet("new")).unwrap();
        vault.apply_sync_payload(&stale, false, false).unwrap();
        let remaining = vault.snapshot().unwrap().snippets;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].value.name, "new");
    }

    #[test]
    fn two_device_lww_tombstone_merge_handles_overrides_orphan_jumps_and_secret_stripping() {
        let now_ms = 1_750_000_000_000i64;
        let secrets_a = Arc::new(MemorySecretStore::default());
        let secrets_b = Arc::new(MemorySecretStore::default());
        let mut vault_a = Vault::in_memory(secrets_a).unwrap();
        let mut vault_b = Vault::in_memory(secrets_b).unwrap();

        // Device A creates a bastion host, an app host referencing the bastion, folder defaults,
        // a snippet, and a port forward.
        let bastion_id = vault_a
            .save_host(
                None,
                Host {
                    alias: "bastion".into(),
                    address: "bastion.example.test".into(),
                    user: Some("ops".into()),
                    port: 22,
                    auth: AuthMethod::Agent,
                    ..Host::default()
                },
                &HostPlacement {
                    folder_path: vec!["Prod".into()],
                    ..HostPlacement::default()
                },
                SecretChange::Keep,
            )
            .unwrap();
        let prod_folder_id = vault_a.snapshot().unwrap().folders[0].id;
        vault_a
            .save_folder_defaults(
                prod_folder_id,
                &FolderDefaults {
                    default_username: Some("deploy".into()),
                    default_jump_host_id: Some(bastion_id.to_string()),
                    ..FolderDefaults::default()
                },
            )
            .unwrap();
        let app_id = vault_a
            .save_host(
                None,
                Host {
                    alias: "app-01".into(),
                    address: "10.0.1.10".into(),
                    user: Some("deploy".into()),
                    port: 2222,
                    auth: AuthMethod::Password,
                    forward_agent: true,
                    overrides: HostOverrides {
                        terminal_theme: Some("nord".into()),
                        accent_color: Some(0xef4444),
                        ..HostOverrides::default()
                    },
                    ..Host::default()
                },
                &HostPlacement {
                    folder_path: vec!["Prod".into()],
                    tags: vec!["web".into()],
                    jump_host_id: Some(bastion_id.to_string()),
                    startup_command: Some("tmux a".into()),
                    ..HostPlacement::default()
                },
                SecretChange::Set(Zeroizing::new(b"top-secret-password".to_vec())),
            )
            .unwrap();
        vault_a.set_host_pinned(app_id, true).unwrap();
        vault_a.mark_host_connected(app_id, now_ms - 5_000).unwrap();
        let snippet_id = vault_a
            .save_snippet(
                None,
                &Snippet {
                    name: "Disk".into(),
                    command: "df -h".into(),
                    tags: vec!["ops".into()],
                    description: "Check disk usage".into(),
                },
            )
            .unwrap();
        let _fwd_id = vault_a
            .save_forward(
                None,
                &ForwardRule {
                    name: "App HTTPS".into(),
                    host: Some(app_id),
                    kind: ForwardKind::Local,
                    bind_ip: Ipv4Addr::LOCALHOST.into(),
                    bind_port: 8443,
                    destination: Some(Destination {
                        host: "127.0.0.1".into(),
                        port: 443,
                    }),
                },
            )
            .unwrap();

        // Sync A -> B with sync_include_secrets = false
        let payload_a = vault_a.export_sync_payload(true, false, now_ms).unwrap();
        assert!(payload_a.hosts.iter().all(|h| h.secret_b64.is_none()));
        let payload_b0 = vault_b.export_sync_payload(true, false, now_ms).unwrap();
        let merged_1 = merge_sync_payloads(&payload_b0, &payload_a, false, now_ms);
        vault_b.apply_sync_payload(&merged_1, true, false).unwrap();

        let snap_b = vault_b.snapshot().unwrap();
        assert_eq!(snap_b.hosts.len(), 2);
        assert_eq!(snap_b.snippets.len(), 1);
        assert_eq!(snap_b.forwards.len(), 1);
        let b_app = snap_b
            .hosts
            .iter()
            .find(|h| h.value.host.alias == "app-01")
            .unwrap();
        assert!(b_app.value.pinned);
        assert!(b_app.value.forward_agent);
        assert_eq!(b_app.value.startup_command.as_deref(), Some("tmux a"));
        assert_eq!(
            b_app.value.host.overrides.terminal_theme.as_deref(),
            Some("nord")
        );
        assert_eq!(b_app.value.host.overrides.accent_color, Some(0xef4444));
        assert!(b_app.value.jump_host_id.is_some());
        // Secret was NOT synced because include_secrets = false
        assert!(!b_app.value.has_secret);
        assert!(vault_b.host_secret(b_app.id).unwrap().is_none());

        // Device B records a newer connection timestamp on app-01;
        // Device A deletes bastion AND snippet.
        vault_b
            .mark_host_connected(b_app.id, now_ms + 10_000)
            .unwrap();
        vault_a.delete_host(bastion_id).unwrap();
        vault_a.delete_snippet(snippet_id).unwrap();

        let payload_a2 = vault_a
            .export_sync_payload(true, false, now_ms + 20_000)
            .unwrap();
        let payload_b2 = vault_b
            .export_sync_payload(true, false, now_ms + 20_000)
            .unwrap();
        let merged_2 = merge_sync_payloads(&payload_b2, &payload_a2, false, now_ms + 20_000);
        vault_b.apply_sync_payload(&merged_2, true, false).unwrap();
        vault_a.apply_sync_payload(&merged_2, true, false).unwrap();

        let snap_b2 = vault_b.snapshot().unwrap();
        assert_eq!(snap_b2.hosts.len(), 1);
        assert!(snap_b2.snippets.is_empty());
        let b_app2 = &snap_b2.hosts[0];
        // Orphaned jump_host_id on both app-01 AND Prod folder_defaults was cleanly cleared!
        assert_eq!(b_app2.value.jump_host_id, None);
        assert_eq!(b_app2.value.last_connected_at_ms, Some(now_ms + 10_000));
        let b_prod_defaults = snap_b2.folder_defaults.values().next().unwrap();
        assert_eq!(b_prod_defaults.default_username.as_deref(), Some("deploy"));
        assert_eq!(b_prod_defaults.default_jump_host_id, None);

        // Device A's local secret on app-01 was NOT clobbered even though include_secrets = false!
        let snap_a2 = vault_a.snapshot().unwrap();
        assert_eq!(snap_a2.hosts.len(), 1);
        assert_eq!(
            vault_a
                .host_secret(snap_a2.hosts[0].id)
                .unwrap()
                .unwrap()
                .as_slice(),
            b"top-secret-password"
        );
        // Device A also received Device B's newer last_connected_at_ms via max-merge!
        assert_eq!(
            snap_a2.hosts[0].value.last_connected_at_ms,
            Some(now_ms + 10_000)
        );
    }
}
