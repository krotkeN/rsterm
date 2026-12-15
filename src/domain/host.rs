use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::domain::window::clamp_terminal_font_size;

pub type RecordId = i64;

/// Optional per-host visual overrides so production, staging, or specialized hosts
/// can use their own terminal font, size, color theme, and subtle tab/header accent badge.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostOverrides {
    pub terminal_font_family: Option<String>,
    pub terminal_font_size: Option<f32>,
    pub terminal_theme: Option<String>,
    pub accent_color: Option<u32>,
}

/// Curated accent badge presets for quickly distinguishing host environments (Prod, Staging, Dev, etc.).
pub const HOST_ACCENT_PRESETS: &[(&str, Option<u32>)] = &[
    ("None", None),
    ("Red (Prod)", Some(0xef4444)),
    ("Amber (Staging)", Some(0xf59e0b)),
    ("Green (Dev)", Some(0x10b981)),
    ("Blue (Infra)", Some(0x3b82f6)),
    ("Purple (Lab)", Some(0xa855f7)),
];

impl HostOverrides {
    pub fn normalized(mut self) -> Self {
        self.terminal_font_family = self
            .terminal_font_family
            .map(|s| s.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|s| s.trim().chars().take(96).collect::<String>())
            .filter(|s| !s.is_empty());
        self.terminal_font_size = self
            .terminal_font_size
            .filter(|size| size.is_finite() && *size > 0.0)
            .map(clamp_terminal_font_size);
        self.terminal_theme = self
            .terminal_theme
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        self.accent_color = self.accent_color.map(|hex| hex & 0x00ff_ffff);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.terminal_font_family.is_none()
            && self.terminal_font_size.is_none()
            && self.terminal_theme.is_none()
            && self.accent_color.is_none()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved<T> {
    pub id: RecordId,
    pub value: T,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum AuthMethod {
    Key,
    #[default]
    Agent,
    Password,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Host {
    pub alias: String,
    pub address: String,
    pub user: Option<String>,
    pub port: u16,
    pub auth: AuthMethod,
    pub identity_files: Vec<PathBuf>,
    pub proxy_jump: Vec<String>,
    pub forward_agent: bool,
    pub forward_agent_socket: Option<String>,
    #[serde(default)]
    pub overrides: HostOverrides,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            alias: String::new(),
            address: String::new(),
            user: None,
            port: 22,
            auth: AuthMethod::Agent,
            identity_files: Vec::new(),
            proxy_jump: Vec::new(),
            forward_agent: false,
            forward_agent_socket: None,
            overrides: HostOverrides::default(),
        }
    }
}

impl Host {
    pub fn duplicate<'a>(&self, aliases: impl IntoIterator<Item = &'a str>) -> Self {
        let aliases: std::collections::HashSet<_> = aliases
            .into_iter()
            .map(|alias| alias.trim().to_lowercase())
            .collect();
        let mut duplicate = self.clone();
        let original = self.alias.trim();
        duplicate.alias = format!("{original} (copy)");
        for number in 2.. {
            if !aliases.contains(&duplicate.alias.to_lowercase()) {
                break;
            }
            duplicate.alias = format!("{original} (copy {number})");
        }
        duplicate
    }

    pub fn ssh_command(&self, powershell: bool) -> String {
        let quote = |value: &str| {
            if !value.is_empty()
                && !value.starts_with('@')
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/@,".contains(&byte))
            {
                value.to_owned()
            } else if powershell {
                format!("'{}'", value.replace('\'', "''"))
            } else {
                format!("'{}'", value.replace('\'', "'\\''"))
            }
        };
        let mut args = vec!["ssh".to_owned()];
        if self.port != 22 {
            args.extend(["-p".to_owned(), self.port.to_string()]);
        }
        if let Some(user) = &self.user {
            args.extend(["-l".to_owned(), quote(user)]);
        }
        if self.auth == AuthMethod::Key {
            for path in &self.identity_files {
                args.extend(["-i".to_owned(), quote(&path.to_string_lossy())]);
            }
        }
        if !self.proxy_jump.is_empty() {
            args.extend(["-J".to_owned(), quote(&self.proxy_jump.join(","))]);
        }
        if self.forward_agent {
            args.push("-A".to_owned());
        }
        args.extend(["--".to_owned(), quote(&self.address)]);
        args.join(" ")
    }

    pub fn endpoint(&self) -> String {
        let address = if self.address.contains(':') && !self.address.starts_with('[') {
            format!("[{}]", self.address)
        } else {
            self.address.clone()
        };
        let address = if self.port == 22 {
            address
        } else {
            format!("{address}:{}", self.port)
        };
        match &self.user {
            Some(user) => format!("{user}@{address}"),
            None => address,
        }
    }

    pub fn keeps_credential(&self, method: AuthMethod, identity_files: &[PathBuf]) -> bool {
        match self.auth {
            AuthMethod::Agent => false,
            AuthMethod::Key => method == AuthMethod::Key && self.identity_files == identity_files,
            AuthMethod::Password => method == AuthMethod::Password,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_host_uses_a_unique_alias_and_copies_connection_settings() {
        let host = Host {
            alias: "Lab".into(),
            address: "example.com".into(),
            port: 2222,
            auth: AuthMethod::Key,
            identity_files: vec![PathBuf::from("a key")],
            ..Host::default()
        };
        let mut duplicate = host.duplicate(["LAB", "lab (copy)", " Lab (Copy 2) "]);
        assert_eq!(duplicate.alias, "Lab (copy 3)");
        duplicate.alias = host.alias.clone();
        assert_eq!(host, duplicate);
        assert_eq!(
            host.ssh_command(false),
            "ssh -p 2222 -i 'a key' -- example.com"
        );
        duplicate.identity_files = vec![PathBuf::from("key[1]")];
        assert_eq!(
            duplicate.ssh_command(false),
            "ssh -p 2222 -i 'key[1]' -- example.com"
        );
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostPlacement {
    pub folder_path: Vec<String>,
    pub tags: Vec<String>,
    pub startup_snippet: Option<RecordId>,
    pub jump_host_id: Option<String>,
    pub startup_command: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostRecord {
    pub host: Host,
    pub folder: Option<RecordId>,
    pub tags: Vec<RecordId>,
    pub startup_snippet: Option<RecordId>,
    pub has_secret: bool,
    pub last_connected_at_ms: Option<i64>,
    pub pinned: bool,
    pub jump_host_id: Option<String>,
    pub forward_agent: bool,
    pub startup_command: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Folder {
    pub name: String,
    pub parent: Option<RecordId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct KnownHostKey {
    pub address: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KnownHostStatus {
    Match,
    Unknown,
    Changed { expected: String },
}

impl KnownHostKey {
    pub fn status(&self, records: &[Saved<Self>]) -> KnownHostStatus {
        let endpoint = records.iter().filter(|entry| {
            let key = &entry.value;
            key.port == self.port
                && key
                    .address
                    .trim_end_matches('.')
                    .eq_ignore_ascii_case(self.address.trim_end_matches('.'))
        });
        if let Some(entry) = endpoint
            .clone()
            .find(|entry| entry.value.algorithm == self.algorithm)
        {
            return if entry.value.fingerprint == self.fingerprint {
                KnownHostStatus::Match
            } else {
                KnownHostStatus::Changed {
                    expected: entry.value.fingerprint.clone(),
                }
            };
        }
        match endpoint.into_iter().next() {
            Some(entry) => KnownHostStatus::Changed {
                expected: entry.value.fingerprint.clone(),
            },
            None => KnownHostStatus::Unknown,
        }
    }
}
