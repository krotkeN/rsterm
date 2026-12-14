use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub type RecordId = i64;

#[derive(Clone, Debug, Eq, PartialEq)]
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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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
        }
    }
}

impl Host {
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

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostPlacement {
    pub folder_path: Vec<String>,
    pub tags: Vec<String>,
    pub startup_snippet: Option<RecordId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostRecord {
    pub host: Host,
    pub folder: Option<RecordId>,
    pub tags: Vec<RecordId>,
    pub startup_snippet: Option<RecordId>,
    pub has_secret: bool,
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
