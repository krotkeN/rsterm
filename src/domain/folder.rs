//! Folder-level inheritable defaults, effective host resolution, and visual multi-hop `ProxyJump` chaining.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::domain::host::{AuthMethod, Folder, Host, HostOverrides, HostRecord, RecordId, Saved};

/// Maximum number of intermediate jump hops allowed in a visual `ProxyJump` chain.
pub const MAX_JUMP_CHAIN_DEPTH: usize = 5;

/// Optional inheritable defaults configured on a vault folder.
///
/// Child folders inherit unset fields from parent folders, and saved hosts inherit
/// unset fields from their enclosing folder chain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderDefaults {
    pub default_username: Option<String>,
    pub default_port: Option<u16>,
    pub default_auth: Option<AuthMethod>,
    pub default_jump_host_id: Option<String>,
    pub default_forward_agent: Option<bool>,
    pub default_startup_command: Option<String>,
    pub default_overrides: HostOverrides,
}

impl FolderDefaults {
    pub fn normalized(mut self) -> Self {
        self.default_username = self
            .default_username
            .map(|s| s.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.default_port = self.default_port.filter(|&port| port > 0);
        self.default_jump_host_id = self
            .default_jump_host_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.default_startup_command = self
            .default_startup_command
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.default_overrides = self.default_overrides.normalized();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.default_username.is_none()
            && self.default_port.is_none()
            && self.default_auth.is_none()
            && self.default_jump_host_id.is_none()
            && self.default_forward_agent.is_none()
            && self.default_startup_command.is_none()
            && self.default_overrides.is_empty()
    }
}

/// Records which ancestor folder supplied each inherited default value so UI editors
/// can display clear provenance hints (e.g., `Inherited from Prod: root`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InheritedSources {
    pub username: Option<(String, String)>,
    pub port: Option<(String, u16)>,
    pub auth: Option<(String, AuthMethod)>,
    pub jump_host_id: Option<(String, String)>,
    pub forward_agent: Option<(String, bool)>,
    pub startup_command: Option<(String, String)>,
    pub terminal_theme: Option<(String, String)>,
    pub terminal_font_family: Option<(String, String)>,
    pub terminal_font_size: Option<(String, f32)>,
    pub accent_color: Option<(String, u32)>,
}

/// Fully resolved host configuration after walking parent folders -> child folder -> host fields.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveHost {
    pub record_id: Option<RecordId>,
    pub host: Host,
    pub jump_host_id: Option<String>,
    pub forward_agent: bool,
    pub startup_command: Option<String>,
    pub inherited: InheritedSources,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum JumpChainError {
    #[error("Host #{0} was not found in the vault.")]
    MissingHost(RecordId),
    #[error("Jump host #{0} was not found in the vault.")]
    MissingJumpHost(String),
    #[error("ProxyJump cycle detected: {chain}")]
    Cycle { chain: String },
    #[error("ProxyJump chain exceeds the maximum depth of {max} hops.")]
    MaxDepthExceeded { max: usize },
}

/// Walks the ancestor folder chain from root -> immediate folder and merges `FolderDefaults`
/// deterministically (child overrides parent).
pub fn resolve_folder_inheritance(
    folder_id: Option<RecordId>,
    folders: &[Saved<Folder>],
    folder_defaults: &HashMap<RecordId, FolderDefaults>,
) -> (FolderDefaults, InheritedSources) {
    let mut chain = Vec::new();
    let mut current = folder_id;
    let mut seen = HashSet::new();
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Some(folder) = folders.iter().find(|entry| entry.id == id) else {
            break;
        };
        chain.push(folder);
        current = folder.value.parent;
    }
    chain.reverse();

    let mut merged = FolderDefaults::default();
    let mut sources = InheritedSources::default();
    let mut path_parts = Vec::new();
    for folder in chain {
        path_parts.push(folder.value.name.clone());
        let label = path_parts.join("/");
        let Some(raw) = folder_defaults.get(&folder.id) else {
            continue;
        };
        let defaults = raw.clone().normalized();
        if let Some(username) = defaults.default_username {
            merged.default_username = Some(username.clone());
            sources.username = Some((label.clone(), username));
        }
        if let Some(port) = defaults.default_port {
            merged.default_port = Some(port);
            sources.port = Some((label.clone(), port));
        }
        if let Some(auth) = defaults.default_auth {
            merged.default_auth = Some(auth);
            sources.auth = Some((label.clone(), auth));
        }
        if let Some(jump_id) = defaults.default_jump_host_id {
            merged.default_jump_host_id = Some(jump_id.clone());
            sources.jump_host_id = Some((label.clone(), jump_id));
        }
        if let Some(forward) = defaults.default_forward_agent {
            merged.default_forward_agent = Some(forward);
            sources.forward_agent = Some((label.clone(), forward));
        }
        if let Some(cmd) = defaults.default_startup_command {
            merged.default_startup_command = Some(cmd.clone());
            sources.startup_command = Some((label.clone(), cmd));
        }
        if let Some(theme) = defaults.default_overrides.terminal_theme {
            merged.default_overrides.terminal_theme = Some(theme.clone());
            sources.terminal_theme = Some((label.clone(), theme));
        }
        if let Some(font) = defaults.default_overrides.terminal_font_family {
            merged.default_overrides.terminal_font_family = Some(font.clone());
            sources.terminal_font_family = Some((label.clone(), font));
        }
        if let Some(size) = defaults.default_overrides.terminal_font_size {
            merged.default_overrides.terminal_font_size = Some(size);
            sources.terminal_font_size = Some((label.clone(), size));
        }
        if let Some(accent) = defaults.default_overrides.accent_color {
            merged.default_overrides.accent_color = Some(accent);
            sources.accent_color = Some((label.clone(), accent));
        }
    }

    (merged, sources)
}

/// Resolves a folder's `RecordId` from a slash-delimited folder path (e.g., `"Prod/EU"`).
pub fn find_folder_by_path(path: &[String], folders: &[Saved<Folder>]) -> Option<RecordId> {
    let mut parent = None;
    for segment in path {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let found = folders.iter().find(|entry| {
            entry.value.parent == parent && entry.value.name.eq_ignore_ascii_case(trimmed)
        })?;
        parent = Some(found.id);
    }
    parent
}

/// Resolves the effective runtime configuration for a saved host by walking
/// parent folders -> child folder -> host fields so any unset host field inherits cleanly.
pub fn resolve_effective_host(
    saved: &Saved<HostRecord>,
    folders: &[Saved<Folder>],
    folder_defaults: &HashMap<RecordId, FolderDefaults>,
) -> EffectiveHost {
    let record = &saved.value;
    let (inherited_defaults, inherited_sources) =
        resolve_folder_inheritance(record.folder, folders, folder_defaults);

    let mut host = record.host.clone();
    if host.user.as_deref().is_none_or(|u| u.trim().is_empty())
        && let Some(user) = inherited_defaults.default_username.clone()
    {
        host.user = Some(user);
    }
    if host.port == 22
        && let Some(port) = inherited_defaults.default_port
    {
        host.port = port;
    }
    if host.auth == AuthMethod::Agent
        && host.identity_files.is_empty()
        && let Some(auth) = inherited_defaults.default_auth
    {
        host.auth = auth;
    }

    let forward_agent = record.forward_agent
        || host.forward_agent
        || inherited_defaults.default_forward_agent.unwrap_or(false);
    host.forward_agent = forward_agent;

    let jump_host_id = record
        .jump_host_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .or_else(|| inherited_defaults.default_jump_host_id.clone());

    let startup_command = record
        .startup_command
        .as_deref()
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty())
        .map(str::to_owned)
        .or_else(|| inherited_defaults.default_startup_command.clone());

    let host_overrides = host.overrides.clone().normalized();
    host.overrides = HostOverrides {
        terminal_font_family: host_overrides
            .terminal_font_family
            .or(inherited_defaults.default_overrides.terminal_font_family),
        terminal_font_size: host_overrides
            .terminal_font_size
            .or(inherited_defaults.default_overrides.terminal_font_size),
        terminal_theme: host_overrides
            .terminal_theme
            .or(inherited_defaults.default_overrides.terminal_theme),
        accent_color: host_overrides
            .accent_color
            .or(inherited_defaults.default_overrides.accent_color),
    }
    .normalized();

    EffectiveHost {
        record_id: Some(saved.id),
        host,
        jump_host_id,
        forward_agent,
        startup_command,
        inherited: inherited_sources,
    }
}

/// Resolves the ordered multi-hop `ProxyJump` chain `[bastion1, ..., target]` for a saved host,
/// enforcing strict cycle detection and `MAX_JUMP_CHAIN_DEPTH`.
pub fn resolve_jump_chain(
    host_id: RecordId,
    all_hosts: &[Saved<HostRecord>],
    folders: &[Saved<Folder>],
    folder_defaults: &HashMap<RecordId, FolderDefaults>,
) -> Result<Vec<EffectiveHost>, JumpChainError> {
    let mut visited = HashSet::new();
    let mut visited_aliases = Vec::new();
    let mut reverse_chain = Vec::new();
    let mut current_id = host_id;

    loop {
        let Some(saved) = all_hosts.iter().find(|entry| entry.id == current_id) else {
            return if reverse_chain.is_empty() {
                Err(JumpChainError::MissingHost(current_id))
            } else {
                Err(JumpChainError::MissingJumpHost(current_id.to_string()))
            };
        };
        let alias = saved.value.host.alias.clone();
        if !visited.insert(current_id) {
            visited_aliases.push(alias);
            visited_aliases.reverse();
            return Err(JumpChainError::Cycle {
                chain: visited_aliases.join(" -> "),
            });
        }
        visited_aliases.push(alias);

        let effective = resolve_effective_host(saved, folders, folder_defaults);
        let next_jump = effective.jump_host_id.clone();
        reverse_chain.push(effective);

        match next_jump {
            None => break,
            Some(jump_id_str) => {
                // `reverse_chain` currently contains the target + `k` intermediate hops;
                // adding another hop means `reverse_chain.len()` intermediate hops total.
                if reverse_chain.len() > MAX_JUMP_CHAIN_DEPTH {
                    return Err(JumpChainError::MaxDepthExceeded {
                        max: MAX_JUMP_CHAIN_DEPTH,
                    });
                }
                let Ok(jump_id) = jump_id_str.trim().parse::<RecordId>() else {
                    return Err(JumpChainError::MissingJumpHost(jump_id_str));
                };
                current_id = jump_id;
            }
        }
    }

    reverse_chain.reverse();
    Ok(reverse_chain)
}

/// Returns `true` if setting `host_id`'s jump host to `candidate_jump_id` would create a cycle
/// or exceed `MAX_JUMP_CHAIN_DEPTH`.
pub fn would_create_jump_cycle(
    host_id: Option<RecordId>,
    candidate_jump_id: RecordId,
    all_hosts: &[Saved<HostRecord>],
    folders: &[Saved<Folder>],
    folder_defaults: &HashMap<RecordId, FolderDefaults>,
) -> bool {
    if host_id == Some(candidate_jump_id) {
        return true;
    }
    let mut visited = HashSet::new();
    if let Some(self_id) = host_id {
        visited.insert(self_id);
    }
    let mut current = Some(candidate_jump_id);
    let mut depth = 0usize;
    while let Some(id) = current {
        depth += 1;
        if depth > MAX_JUMP_CHAIN_DEPTH {
            return true;
        }
        if !visited.insert(id) {
            return true;
        }
        let Some(saved) = all_hosts.iter().find(|entry| entry.id == id) else {
            return true;
        };
        let effective = resolve_effective_host(saved, folders, folder_defaults);
        current = effective
            .jump_host_id
            .and_then(|raw| raw.trim().parse::<RecordId>().ok());
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_host(
        id: RecordId,
        alias: &str,
        folder: Option<RecordId>,
        jump_host_id: Option<&str>,
    ) -> Saved<HostRecord> {
        Saved {
            id,
            value: HostRecord {
                host: Host {
                    alias: alias.to_owned(),
                    address: format!("{alias}.internal"),
                    ..Host::default()
                },
                folder,
                tags: Vec::new(),
                startup_snippet: None,
                has_secret: false,
                last_connected_at_ms: None,
                pinned: false,
                jump_host_id: jump_host_id.map(str::to_owned),
                forward_agent: false,
                startup_command: None,
            },
        }
    }

    #[test]
    fn multi_level_folder_inheritance_merges_parent_child_and_host_overrides() {
        let folders = vec![
            Saved {
                id: 1,
                value: Folder {
                    name: "Prod".into(),
                    parent: None,
                },
            },
            Saved {
                id: 2,
                value: Folder {
                    name: "EU".into(),
                    parent: Some(1),
                },
            },
        ];
        let mut defaults = HashMap::new();
        defaults.insert(
            1,
            FolderDefaults {
                default_username: Some("root".into()),
                default_port: Some(2222),
                default_auth: Some(AuthMethod::Key),
                default_jump_host_id: Some("10".into()),
                default_forward_agent: Some(true),
                default_startup_command: Some("tmux new-session -A -s prod".into()),
                default_overrides: HostOverrides {
                    terminal_theme: Some("tokyo-night".into()),
                    accent_color: Some(0xef4444),
                    ..HostOverrides::default()
                },
            },
        );
        defaults.insert(
            2,
            FolderDefaults {
                default_username: Some("eu-ops".into()),
                default_overrides: HostOverrides {
                    terminal_font_family: Some("JetBrains Mono".into()),
                    ..HostOverrides::default()
                },
                ..FolderDefaults::default()
            },
        );

        let mut host = make_host(20, "app-eu-1", Some(2), None);
        host.value.host.overrides.terminal_font_size = Some(15.0);

        let effective = resolve_effective_host(&host, &folders, &defaults);
        assert_eq!(effective.host.user.as_deref(), Some("eu-ops"));
        assert_eq!(effective.host.port, 2222);
        assert_eq!(effective.host.auth, AuthMethod::Key);
        assert_eq!(effective.jump_host_id.as_deref(), Some("10"));
        assert!(effective.forward_agent);
        assert!(effective.host.forward_agent);
        assert_eq!(
            effective.startup_command.as_deref(),
            Some("tmux new-session -A -s prod")
        );
        assert_eq!(
            effective.host.overrides.terminal_theme.as_deref(),
            Some("tokyo-night")
        );
        assert_eq!(
            effective.host.overrides.terminal_font_family.as_deref(),
            Some("JetBrains Mono")
        );
        assert_eq!(effective.host.overrides.terminal_font_size, Some(15.0));
        assert_eq!(effective.host.overrides.accent_color, Some(0xef4444));
        assert_eq!(
            effective.inherited.username,
            Some(("Prod/EU".into(), "eu-ops".into()))
        );
        assert_eq!(effective.inherited.port, Some(("Prod".into(), 2222)));

        // Host-level fields override folder defaults cleanly.
        host.value.host.user = Some("custom".into());
        host.value.host.port = 2200;
        host.value.jump_host_id = Some("99".into());
        host.value.startup_command = Some("htop".into());
        let overridden = resolve_effective_host(&host, &folders, &defaults);
        assert_eq!(overridden.host.user.as_deref(), Some("custom"));
        assert_eq!(overridden.host.port, 2200);
        assert_eq!(overridden.jump_host_id.as_deref(), Some("99"));
        assert_eq!(overridden.startup_command.as_deref(), Some("htop"));
    }

    #[test]
    fn jump_chain_orders_hops_and_rejects_cycles_and_excessive_depth() {
        let hosts = vec![
            make_host(1, "bastion-1", None, None),
            make_host(2, "bastion-2", None, Some("1")),
            make_host(3, "db-target", None, Some("2")),
        ];
        let chain = resolve_jump_chain(3, &hosts, &[], &HashMap::new()).expect("valid 2-hop chain");
        let aliases: Vec<&str> = chain.iter().map(|h| h.host.alias.as_str()).collect();
        assert_eq!(aliases, vec!["bastion-1", "bastion-2", "db-target"]);
        assert!(would_create_jump_cycle(
            Some(1),
            3,
            &hosts,
            &[],
            &HashMap::new()
        ));
        assert!(!would_create_jump_cycle(
            Some(3),
            1,
            &hosts,
            &[],
            &HashMap::new()
        ));

        // Direct cycle A -> B -> A
        let cyclic = vec![
            make_host(1, "alpha", None, Some("2")),
            make_host(2, "beta", None, Some("1")),
        ];
        assert!(matches!(
            resolve_jump_chain(1, &cyclic, &[], &HashMap::new()),
            Err(JumpChainError::Cycle { .. })
        ));

        // Indirect 3-node cycle A -> B -> C -> A
        let tri_cyclic = vec![
            make_host(1, "a", None, Some("2")),
            make_host(2, "b", None, Some("3")),
            make_host(3, "c", None, Some("1")),
        ];
        assert!(matches!(
            resolve_jump_chain(1, &tri_cyclic, &[], &HashMap::new()),
            Err(JumpChainError::Cycle { .. })
        ));

        // Max depth guard: 6 intermediate hops exceeds MAX_JUMP_CHAIN_DEPTH (5).
        let deep = vec![
            make_host(1, "h1", None, None),
            make_host(2, "h2", None, Some("1")),
            make_host(3, "h3", None, Some("2")),
            make_host(4, "h4", None, Some("3")),
            make_host(5, "h5", None, Some("4")),
            make_host(6, "h6", None, Some("5")),
            make_host(7, "target", None, Some("6")),
        ];
        assert_eq!(
            resolve_jump_chain(7, &deep, &[], &HashMap::new()),
            Err(JumpChainError::MaxDepthExceeded {
                max: MAX_JUMP_CHAIN_DEPTH
            })
        );
        // 5 intermediate hops (h1..h5 -> h6) is allowed.
        let max_valid = resolve_jump_chain(6, &deep, &[], &HashMap::new()).unwrap();
        assert_eq!(max_valid.len(), 6);
    }
}
