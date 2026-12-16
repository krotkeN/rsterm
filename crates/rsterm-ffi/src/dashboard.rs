use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

use rsterm::{
    domain::{
        folder::resolve_effective_host,
        host::{AuthMethod, Host, RecordId},
        hosts_dashboard::folder_path_names,
    },
    storage::vault::{DashboardSeedHost, Vault, VaultError},
};
use serde::Serialize;

use crate::{FfiResult, RstermBytes, VaultState};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Dashboard {
    hosts: Vec<HostDisplay>,
    folders: Vec<FolderDisplay>,
    can_seed_demo_hosts: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostDisplay {
    id: String,
    alias: String,
    address: String,
    user: Option<String>,
    port: u16,
    endpoint: String,
    folder_id: Option<RecordId>,
    folder_path: Vec<String>,
    tags: Vec<String>,
    auth_badge: &'static str,
    auth_method: &'static str,
    jump_host_label: Option<String>,
    ssh_command: String,
    forward_agent: bool,
    accent_color: Option<u32>,
    pinned: bool,
    pinned_at_ms: Option<i64>,
    last_connected_at_ms: Option<i64>,
    recent_rank: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderDisplay {
    id: RecordId,
    name: String,
    parent_id: Option<RecordId>,
    path: Vec<String>,
}

pub(super) fn list(state: &mut VaultState) -> FfiResult<RstermBytes> {
    let (snapshot, pin_times) = state.vault.snapshot_with_pin_times()?;
    let aliases: HashMap<_, _> = snapshot
        .hosts
        .iter()
        .map(|entry| (entry.id, entry.value.host.alias.as_str()))
        .collect();
    let ranks: HashMap<_, _> = snapshot
        .recent
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();
    let data = Dashboard {
        can_seed_demo_hosts: state.allow_demo_seed && snapshot.hosts.is_empty(),
        hosts: snapshot
            .hosts
            .iter()
            .map(|entry| {
                let record = &entry.value;
                let effective =
                    resolve_effective_host(entry, &snapshot.folders, &snapshot.folder_defaults);
                let host = effective.host;
                let jump_host_label = effective
                    .jump_host_id
                    .and_then(|id| {
                        id.parse()
                            .ok()
                            .and_then(|id| aliases.get(&id).copied())
                            .map(str::to_owned)
                    })
                    .or_else(|| {
                        host.proxy_jump
                            .last()
                            .filter(|jump| !jump.eq_ignore_ascii_case("none"))
                            .cloned()
                    });
                let address = if host.address.contains(':') && !host.address.starts_with('[') {
                    format!("[{}]", host.address)
                } else {
                    host.address.clone()
                };
                let endpoint = match host.user.as_deref() {
                    Some(user) => format!("{user}@{address}:{}", host.port),
                    None => format!("{address}:{}", host.port),
                };
                let ssh_command = host.ssh_command(cfg!(windows));
                let forward_agent = effective.forward_agent || host.forward_agent;
                let accent_color = host.overrides.accent_color;
                let auth_method = match host.auth {
                    AuthMethod::Agent => "agent",
                    AuthMethod::Key => "key",
                    AuthMethod::Password => "password",
                };
                HostDisplay {
                    id: entry.id.to_string(),
                    alias: host.alias,
                    address: host.address,
                    user: host.user,
                    port: host.port,
                    endpoint,
                    folder_id: record.folder,
                    folder_path: folder_path_names(record.folder, &snapshot.folders),
                    tags: snapshot
                        .tag_names(&record.tags)
                        .map(str::to_owned)
                        .collect(),
                    auth_badge: match host.auth {
                        AuthMethod::Agent => "SSH agent",
                        AuthMethod::Key => "SSH key",
                        AuthMethod::Password => "Password",
                    },
                    auth_method,
                    jump_host_label,
                    ssh_command,
                    forward_agent,
                    accent_color,
                    pinned: record.pinned,
                    pinned_at_ms: pin_times.get(&entry.id).copied(),
                    last_connected_at_ms: record.last_connected_at_ms,
                    recent_rank: ranks.get(&entry.id).copied(),
                }
            })
            .collect(),
        folders: snapshot
            .folders
            .iter()
            .map(|entry| FolderDisplay {
                id: entry.id,
                name: entry.value.name.clone(),
                parent_id: entry.value.parent,
                path: folder_path_names(Some(entry.id), &snapshot.folders),
            })
            .collect(),
    };
    Ok(RstermBytes::from_vec(serde_json::to_vec(&data)?))
}

pub(super) fn seed(vault: &mut Vault) -> Result<(), VaultError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let core = "Core network";
    let home = "Homelab";
    let edge = Some("Edge relay");
    let key = AuthMethod::Key;
    let agent = AuthMethod::Agent;
    let fixtures: &[(_, _, _, _, _, _, &[&str], _, _, _)] = &[
        (
            "Edge relay",
            "edge-01.lan",
            "ops",
            22,
            key,
            core,
            &["edge", "infra"],
            None,
            true,
            None,
        ),
        (
            "Storage NAS",
            "nas-01.lan",
            "alex",
            22,
            agent,
            home,
            &["storage"],
            None,
            true,
            None,
        ),
        (
            "Lab hypervisor",
            "pve-01.lan",
            "root",
            22,
            key,
            home,
            &["compute"],
            None,
            false,
            Some(now - 300_000),
        ),
        (
            "Container node",
            "docker-01.lan",
            "ops",
            22,
            key,
            core,
            &["compute", "infra"],
            edge,
            false,
            None,
        ),
        (
            "Home router",
            "router.lan",
            "admin",
            22,
            key,
            home,
            &["network"],
            None,
            false,
            None,
        ),
        (
            "Build runner",
            "runner-01.lan",
            "ci",
            22,
            key,
            core,
            &["compute"],
            edge,
            false,
            None,
        ),
        (
            "Metrics gateway",
            "metrics.lan",
            "ops",
            22,
            agent,
            core,
            &["infra"],
            None,
            false,
            None,
        ),
        (
            "Media server",
            "media.lan",
            "alex",
            22,
            key,
            home,
            &["media"],
            None,
            false,
            None,
        ),
        (
            "Backup target",
            "vaultbox.lan",
            "backup",
            2222,
            key,
            home,
            &["storage"],
            None,
            false,
            None,
        ),
        (
            "Home automation",
            "home-assist.lan",
            "ha",
            22,
            agent,
            home,
            &["automation"],
            None,
            false,
            None,
        ),
        (
            "Staging API",
            "api.stg.lan",
            "deploy",
            22,
            key,
            "Staging",
            &["api"],
            edge,
            false,
            None,
        ),
        (
            "DNS resolver",
            "dns-01.lan",
            "ops",
            22,
            key,
            core,
            &["network", "infra"],
            None,
            false,
            None,
        ),
    ];
    let seeds: Vec<_> = fixtures
        .iter()
        .map(
            |&(
                alias,
                address,
                user,
                port,
                auth,
                folder,
                tags,
                jump_alias,
                pinned,
                last_connected_at_ms,
            )| DashboardSeedHost {
                host: Host {
                    alias: alias.to_owned(),
                    address: address.to_owned(),
                    user: Some(user.to_owned()),
                    port,
                    auth,
                    ..Host::default()
                },
                folder,
                tags,
                jump_alias,
                pinned,
                last_connected_at_ms,
            },
        )
        .collect();
    vault.seed_empty_dashboard(&seeds)
}
