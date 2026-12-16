use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use zeroize::Zeroizing;

use crate::domain::{
    folder::{
        EffectiveHost, FolderDefaults, JumpChainError, resolve_effective_host, resolve_jump_chain,
    },
    forward::ForwardRule,
    host::{
        AuthMethod, Folder, Host, HostOverrides, HostPlacement, HostRecord, KnownHostKey,
        KnownHostStatus, RecordId, Saved,
    },
    settings::AppSettings,
    snippet::Snippet,
    window::{WindowState, clamp_terminal_font_size},
};

use super::keyring::{NativeSecretStore, Secret, SecretStore, SecretStoreError};

const MASTER_KEY: &str = "master-key-v1";
const SYNC_KEY_SECRET: &str = "sync-key-v1";
const SYNC_WEBDAV_PASSWORD_SECRET: &str = "sync-webdav-password-v1";
const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;
const NONCE_SIZE: usize = 24;
const CHECK_VALUE: &[u8] = b"rsterm vault v1";

pub const ENTITY_TYPE_HOST: &str = "host";
pub const ENTITY_TYPE_FOLDER_DEFAULT: &str = "folder_default";
pub const ENTITY_TYPE_SNIPPET: &str = "snippet";
pub const ENTITY_TYPE_PORT_FORWARD: &str = "port_forward";

const META_DEVICE_ID: &str = "device_id";
const META_REMOTE_ETAG: &str = "remote_etag";
const META_LAST_SYNCED_AT_MS: &str = "last_synced_at_ms";
pub(super) const META_SETTINGS_UPDATED_AT_MS: &str = "settings_updated_at_ms";

const INITIAL_SCHEMA: &str = "
    CREATE TABLE vault_check (id INTEGER PRIMARY KEY CHECK (id = 1), payload BLOB NOT NULL);
    CREATE TABLE folders (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        parent INTEGER REFERENCES folders(id) ON DELETE CASCADE,
        payload BLOB NOT NULL
    );
    CREATE TABLE tags (id INTEGER PRIMARY KEY AUTOINCREMENT, payload BLOB NOT NULL);
    CREATE TABLE snippets (id INTEGER PRIMARY KEY AUTOINCREMENT, payload BLOB NOT NULL);
    CREATE TABLE known_host_keys (id INTEGER PRIMARY KEY AUTOINCREMENT, payload BLOB NOT NULL);
    CREATE TABLE hosts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        folder INTEGER REFERENCES folders(id) ON DELETE SET NULL,
        startup_snippet INTEGER REFERENCES snippets(id) ON DELETE SET NULL,
        last_used INTEGER,
        payload BLOB NOT NULL
    );
    CREATE TABLE host_tags (
        host INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY (host, tag)
    );
    CREATE TABLE retired_credentials (name TEXT PRIMARY KEY);
";
const MIGRATIONS: &[&str] = &[
    INITIAL_SCHEMA,
    "CREATE TABLE port_forwards (id INTEGER PRIMARY KEY AUTOINCREMENT, payload BLOB NOT NULL);",
    "CREATE TABLE app_settings (key TEXT PRIMARY KEY, payload BLOB NOT NULL);",
    "ALTER TABLE hosts ADD COLUMN overrides BLOB;",
    "ALTER TABLE hosts ADD COLUMN last_connected_at_ms INTEGER;
     ALTER TABLE hosts ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
    "CREATE TABLE folder_defaults (
         folder INTEGER PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
         payload BLOB NOT NULL
     );
     ALTER TABLE hosts ADD COLUMN jump_host_id TEXT;
     ALTER TABLE hosts ADD COLUMN forward_agent INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE hosts ADD COLUMN startup_command BLOB;",
    "ALTER TABLE hosts ADD COLUMN sync_id TEXT;
     ALTER TABLE hosts ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE folder_defaults ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE snippets ADD COLUMN sync_id TEXT;
     ALTER TABLE snippets ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE port_forwards ADD COLUMN sync_id TEXT;
     ALTER TABLE port_forwards ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE sync_tombstones (
         entity_type TEXT NOT NULL,
         entity_id TEXT NOT NULL,
         deleted_at_ms INTEGER NOT NULL,
         PRIMARY KEY (entity_type, entity_id)
     );
     CREATE TABLE sync_meta (
         key TEXT PRIMARY KEY,
         value TEXT NOT NULL
     );",
];

// Optional local metadata. Older clients can still open the vault, and any
// client that rewrites the pin state invalidates its previously recorded time.
const PIN_TIMES_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS host_pin_times (
        host INTEGER PRIMARY KEY REFERENCES hosts(id) ON DELETE CASCADE,
        pinned_at_ms INTEGER NOT NULL
    );
    CREATE TRIGGER IF NOT EXISTS invalidate_host_pin_time
    AFTER UPDATE OF pinned ON hosts
    BEGIN
        DELETE FROM host_pin_times WHERE host = NEW.id;
    END;";

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("The application data directory is unavailable.")]
    AppDataUnavailable,
    #[error("The vault directory could not be created.")]
    CreateDirectory(#[source] std::io::Error),
    #[error("The vault database could not complete the operation.")]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Keyring(#[from] SecretStoreError),
    #[error("The vault master key is missing from the credential store.")]
    MissingKey,
    #[error("The vault could not authenticate its encrypted data.")]
    Authentication,
    #[error("The vault record format is invalid.")]
    Encoding,
    #[error("The operating system could not supply secure randomness.")]
    Random,
    #[error("This vault was created by a newer version of rsterm.")]
    NewerSchema,
    #[error("The selected record no longer exists.")]
    NotFound,
    #[error("A host with this alias already exists.")]
    DuplicateAlias,
    #[error("A key entry for this host and algorithm already exists.")]
    DuplicateHostKey,
    #[error("A folder cannot contain itself.")]
    FolderCycle,
    #[error("{0}")]
    Invalid(&'static str),
}

type Result<T> = std::result::Result<T, VaultError>;

#[derive(Default)]
pub struct VaultSnapshot {
    pub hosts: Vec<Saved<HostRecord>>,
    pub folders: Vec<Saved<Folder>>,
    pub folder_defaults: HashMap<RecordId, FolderDefaults>,
    pub tags: Vec<Saved<String>>,
    pub snippets: Vec<Saved<Snippet>>,
    pub known_keys: Vec<Saved<KnownHostKey>>,
    pub forwards: Vec<Saved<ForwardRule>>,
    pub recent: Vec<RecordId>,
}

impl VaultSnapshot {
    pub fn folder_path(&self, mut folder: Option<RecordId>) -> Vec<String> {
        let mut path = Vec::new();
        while let Some(entry) = folder.and_then(|id| self.folders.iter().find(|f| f.id == id)) {
            path.push(entry.value.name.clone());
            folder = entry.value.parent;
        }
        path.reverse();
        path
    }

    pub fn tag_names<'a>(&'a self, ids: &'a [RecordId]) -> impl Iterator<Item = &'a str> + Clone {
        self.tags
            .iter()
            .filter(|tag| ids.contains(&tag.id))
            .map(|tag| tag.value.as_str())
    }

    pub fn effective_host(&self, id: RecordId) -> Option<EffectiveHost> {
        let saved = self.hosts.iter().find(|entry| entry.id == id)?;
        Some(resolve_effective_host(
            saved,
            &self.folders,
            &self.folder_defaults,
        ))
    }

    pub fn jump_chain(
        &self,
        id: RecordId,
    ) -> std::result::Result<Vec<EffectiveHost>, JumpChainError> {
        resolve_jump_chain(id, &self.hosts, &self.folders, &self.folder_defaults)
    }
}

pub enum SecretChange {
    Keep,
    Set(Secret),
    Remove,
}

pub struct DashboardSeedHost<'a> {
    pub host: Host,
    pub folder: &'a str,
    pub tags: &'a [&'a str],
    pub jump_alias: Option<&'a str>,
    pub pinned: bool,
    pub last_connected_at_ms: Option<i64>,
}

pub struct Vault {
    pub(super) connection: Connection,
    pub(super) cipher: XChaCha20Poly1305,
    pub(super) secrets: Arc<dyn SecretStore>,
}

impl Vault {
    pub fn open_native() -> Result<Self> {
        let directory = dirs::data_local_dir().ok_or(VaultError::AppDataUnavailable)?;
        Self::open(
            &directory.join("rsterm").join("vault.sqlite3"),
            Arc::new(NativeSecretStore::default()),
        )
    }

    /// Alternate vaults use a separate credential namespace from the app-data vault.
    pub fn open_native_at(path: &Path) -> Result<Self> {
        Self::open(path, Arc::new(NativeSecretStore::alternate_vault()))
    }

    pub fn open(path: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(VaultError::CreateDirectory)?;
        }
        Self::initialize(Connection::open(path)?, secrets)
    }

    pub fn in_memory(secrets: Arc<dyn SecretStore>) -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?, secrets)
    }

    fn initialize(mut connection: Connection, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if !(0..=SCHEMA_VERSION).contains(&version) {
            return Err(VaultError::NewerSchema);
        }

        let key = match secrets.get(MASTER_KEY)? {
            Some(key) => key,
            None if version == 0 => {
                let mut key = Zeroizing::new(vec![0; 32]);
                getrandom::fill(&mut key).map_err(|_| VaultError::Random)?;
                secrets.set(MASTER_KEY, &key)?;
                key
            }
            None => return Err(VaultError::MissingKey),
        };
        let cipher =
            XChaCha20Poly1305::new_from_slice(&key).map_err(|_| VaultError::Authentication)?;

        if version != 0 {
            let check: Vec<u8> =
                tx.query_row("SELECT payload FROM vault_check WHERE id = 1", [], |row| {
                    row.get(0)
                })?;
            if open(&cipher, "vault_check:1", &check)?.as_slice() != CHECK_VALUE {
                return Err(VaultError::Authentication);
            }
        }
        for (index, migration) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            tx.execute_batch(migration)?;
            tx.pragma_update(None, "user_version", index as i64 + 1)?;
        }
        tx.execute_batch(PIN_TIMES_SCHEMA)?;
        if version == 0 {
            let check = seal(&cipher, "vault_check:1", CHECK_VALUE)?;
            tx.execute("INSERT INTO vault_check VALUES (1, ?1)", [check])?;
        }
        backfill_sync_columns_and_meta(&tx)?;
        tx.commit()?;
        let vault = Self {
            connection,
            cipher,
            secrets,
        };
        vault.purge_retired_credentials();
        Ok(vault)
    }

    pub fn device_id(&self) -> Result<String> {
        self.connection
            .query_row(
                "SELECT value FROM sync_meta WHERE key = ?1",
                [META_DEVICE_ID],
                |row| row.get(0),
            )
            .map_err(VaultError::Database)
    }

    pub fn sync_metadata(&self) -> Result<SyncMetadata> {
        let device_id = self.device_id()?;
        let remote_etag = read_sync_meta(&self.connection, META_REMOTE_ETAG)?;
        let last_synced_at_ms = read_sync_meta(&self.connection, META_LAST_SYNCED_AT_MS)?
            .and_then(|v| v.parse::<i64>().ok());
        let settings_updated_at_ms = read_sync_meta(&self.connection, META_SETTINGS_UPDATED_AT_MS)?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(SyncMetadata {
            device_id,
            remote_etag,
            last_synced_at_ms,
            settings_updated_at_ms,
        })
    }

    pub fn save_sync_metadata(
        &mut self,
        remote_etag: Option<&str>,
        last_synced_at_ms: Option<i64>,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        match remote_etag {
            Some(etag) if !etag.trim().is_empty() => {
                write_sync_meta(&tx, META_REMOTE_ETAG, etag.trim())?;
            }
            _ => {
                delete_sync_meta(&tx, META_REMOTE_ETAG)?;
            }
        }
        match last_synced_at_ms {
            Some(ts) => {
                write_sync_meta(&tx, META_LAST_SYNCED_AT_MS, &ts.to_string())?;
            }
            None => {
                delete_sync_meta(&tx, META_LAST_SYNCED_AT_MS)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_sync_metadata(&mut self) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        delete_sync_meta(&tx, META_REMOTE_ETAG)?;
        delete_sync_meta(&tx, META_LAST_SYNCED_AT_MS)?;
        tx.commit()?;
        Ok(())
    }

    fn sync_key_secret_name(&self) -> Result<String> {
        Ok(format!("{SYNC_KEY_SECRET}:{}", self.device_id()?))
    }

    fn sync_webdav_password_secret_name(&self) -> Result<String> {
        Ok(format!(
            "{SYNC_WEBDAV_PASSWORD_SECRET}:{}",
            self.device_id()?
        ))
    }

    pub fn save_sync_credentials(&self, entropy: &[u8; 32], webdav_password: &str) -> Result<()> {
        let key_name = self.sync_key_secret_name()?;
        let pass_name = self.sync_webdav_password_secret_name()?;
        self.secrets.set(&key_name, entropy)?;
        if let Err(err) = self.secrets.set(&pass_name, webdav_password.as_bytes()) {
            let _ = self.secrets.remove(&key_name);
            return Err(err.into());
        }
        Ok(())
    }

    pub fn load_sync_entropy(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
        let key_name = self.sync_key_secret_name()?;
        let Some(secret) = self.secrets.get(&key_name)? else {
            return Ok(None);
        };
        let bytes: [u8; 32] = secret
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::Encoding)?;
        Ok(Some(Zeroizing::new(bytes)))
    }

    pub fn load_sync_webdav_password(&self) -> Result<Option<Zeroizing<String>>> {
        let pass_name = self.sync_webdav_password_secret_name()?;
        let Some(secret) = self.secrets.get(&pass_name)? else {
            return Ok(None);
        };
        let password = String::from_utf8(secret.to_vec()).map_err(|_| VaultError::Encoding)?;
        Ok(Some(Zeroizing::new(password)))
    }

    pub fn clear_sync_credentials(&self) -> Result<()> {
        let key_name = self.sync_key_secret_name()?;
        let pass_name = self.sync_webdav_password_secret_name()?;
        self.secrets.remove(&key_name)?;
        self.secrets.remove(&pass_name)?;
        Ok(())
    }

    pub fn sync_tombstones(&self) -> Result<Vec<(String, String, i64)>> {
        let mut stmt = self.connection.prepare(
            "SELECT entity_type, entity_id, deleted_at_ms FROM sync_tombstones ORDER BY entity_type, entity_id",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        let mut out = Vec::new();
        for entry in rows {
            out.push(entry?);
        }
        Ok(out)
    }

    pub fn snapshot(&mut self) -> Result<VaultSnapshot> {
        self.snapshot_with_pin_times().map(|(snapshot, _)| snapshot)
    }

    /// Reads host metadata and known pin times from one SQLite snapshot.
    /// Pins created before the timestamp migration have no recorded time.
    pub fn snapshot_with_pin_times(&mut self) -> Result<(VaultSnapshot, HashMap<RecordId, i64>)> {
        let tx = self.connection.transaction()?;
        let tags = list_records(&tx, &self.cipher, Table::Tags)?;
        let mut links = HashMap::<RecordId, Vec<RecordId>>::new();
        let mut statement = tx.prepare("SELECT host, tag FROM host_tags ORDER BY tag")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for entry in rows {
            let (host, tag) = entry?;
            links.entry(host).or_default().push(tag);
        }
        let mut recent = Vec::new();
        let mut hosts = Vec::new();
        let mut pin_times = HashMap::new();
        let mut statement = tx.prepare(
            "SELECT id, payload, folder, startup_snippet, last_used, overrides, last_connected_at_ms, pinned, jump_host_id, forward_agent, startup_command, pinned_at_ms
             FROM hosts LEFT JOIN host_pin_times ON host_pin_times.host = hosts.id ORDER BY last_used DESC, id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let mut data: HostData =
                decode_record(&self.cipher, Table::Hosts, id, &row.get::<_, Vec<u8>>(1)?)?;
            if let Some(blob) = row.get::<_, Option<Vec<u8>>>(5)? {
                let aad = format!("hosts:{id}:overrides");
                let plain = open(&self.cipher, &aad, &blob)?;
                let overrides: HostOverrides =
                    serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
                data.host.overrides = overrides.normalized();
            } else {
                data.host.overrides = data.host.overrides.normalized();
            }
            let forward_agent = row.get::<_, i64>(9)? != 0 || data.host.forward_agent;
            data.host.forward_agent = forward_agent;
            let startup_command = if let Some(blob) = row.get::<_, Option<Vec<u8>>>(10)? {
                let aad = format!("hosts:{id}:startup_command");
                let plain = open(&self.cipher, &aad, &blob)?;
                let cmd: String =
                    serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
                let trimmed = cmd.trim().to_owned();
                (!trimmed.is_empty()).then_some(trimmed)
            } else {
                None
            };
            if row.get::<_, Option<i64>>(4)?.is_some() {
                recent.push(id);
            }
            if let Some(pinned_at) = row.get(11)? {
                pin_times.insert(id, pinned_at);
            }
            hosts.push(Saved {
                id,
                value: HostRecord {
                    host: data.host,
                    folder: row.get(2)?,
                    tags: links.remove(&id).unwrap_or_default(),
                    startup_snippet: row.get(3)?,
                    has_secret: data.credential.is_some(),
                    last_connected_at_ms: row.get(6)?,
                    pinned: row.get::<_, i64>(7)? != 0,
                    jump_host_id: row.get(8)?,
                    forward_agent,
                    startup_command,
                },
            });
        }
        hosts.sort_by_cached_key(|host| host.value.host.alias.to_lowercase());
        let folder_defaults = load_folder_defaults(&tx, &self.cipher)?;
        let snapshot = VaultSnapshot {
            hosts,
            folders: folders(&tx, &self.cipher)?,
            folder_defaults,
            tags,
            snippets: list_records(&tx, &self.cipher, Table::Snippets)?,
            known_keys: list_records(&tx, &self.cipher, Table::KnownKeys)?,
            forwards: list_records(&tx, &self.cipher, Table::Forwards)?,
            recent,
        };
        Ok((snapshot, pin_times))
    }

    pub fn save_host(
        &mut self,
        id: Option<RecordId>,
        host: Host,
        placement: &HostPlacement,
        secret: SecretChange,
    ) -> Result<RecordId> {
        validate_host(&host)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known_hosts = list_records::<HostData>(&tx, &self.cipher, Table::Hosts)?;
        if known_hosts.iter().any(|entry| {
            Some(entry.id) != id && folded(&entry.value.host.alias) == folded(&host.alias)
        }) {
            return Err(VaultError::DuplicateAlias);
        }
        let previous = id
            .map(|id| {
                known_hosts
                    .into_iter()
                    .find(|entry| entry.id == id)
                    .map(|entry| entry.value)
                    .ok_or(VaultError::NotFound)
            })
            .transpose()?;
        let mut folder = None;
        let existing_folders = folders(&tx, &self.cipher)?;
        for name in &placement.folder_path {
            folder = Some(find_or_create_folder(
                &tx,
                &self.cipher,
                &existing_folders,
                folder,
                name,
            )?);
        }
        let existing_tags = list_records::<String>(&tx, &self.cipher, Table::Tags)?;
        let mut tags = HashSet::new();
        let mut seen_labels = HashSet::new();
        for name in &placement.tags {
            validate_tag(name)?;
            if seen_labels.insert(folded(name)) {
                let id = match existing_tags
                    .iter()
                    .find(|tag| folded(&tag.value) == folded(name))
                {
                    Some(tag) => tag.id,
                    None => put_record(&tx, &self.cipher, Table::Tags, None, &name.trim())?,
                };
                tags.insert(id);
            }
        }

        let old_credential = previous
            .as_ref()
            .and_then(|entry| entry.credential.as_deref());
        let pending = match (&secret, host.auth) {
            (SecretChange::Set(value), AuthMethod::Key | AuthMethod::Password)
                if !value.is_empty() =>
            {
                let mut id = [0; 16];
                getrandom::fill(&mut id).map_err(|_| VaultError::Random)?;
                Some((format!("host-{:032x}", u128::from_le_bytes(id)), value))
            }
            (SecretChange::Set(_), _) => {
                return Err(VaultError::Invalid(
                    "Choose SSH Key or Password and supply a credential.",
                ));
            }
            _ => None,
        };
        let credential = if let Some((name, _)) = &pending {
            Some(name.clone())
        } else if matches!(secret, SecretChange::Keep)
            && previous
                .as_ref()
                .is_some_and(|entry| entry.host.keeps_credential(host.auth, &host.identity_files))
        {
            old_credential.map(str::to_owned)
        } else {
            None
        };
        if let Some(name) = old_credential.filter(|name| Some(*name) != credential.as_deref()) {
            retire_credential(&tx, name)?;
        }

        let overrides = host.overrides.clone().normalized();
        let forward_agent = host.forward_agent;
        let jump_host_id = placement
            .jump_host_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let (Some(self_id), Some(jump)) = (id, jump_host_id.as_deref())
            && jump == self_id.to_string()
        {
            return Err(VaultError::Invalid(
                "A host cannot use itself as a jump host.",
            ));
        }
        let startup_command = placement
            .startup_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut host = host;
        host.overrides = HostOverrides::default();
        let data = HostData {
            host,
            credential,
            imported_alias: previous.and_then(|entry| entry.imported_alias),
        };
        let id = put_record(&tx, &self.cipher, Table::Hosts, id, &data)?;
        let now_ms = now_epoch_ms();
        let sync_id = ensure_row_sync_id(&tx, Table::Hosts, id)?;
        clear_tombstone(&tx, ENTITY_TYPE_HOST, &sync_id)?;
        let overrides_blob = if overrides.is_empty() {
            None
        } else {
            let aad = format!("hosts:{id}:overrides");
            let json = serde_json::to_vec(&overrides).map_err(|_| VaultError::Encoding)?;
            Some(seal(&self.cipher, &aad, &json)?)
        };
        let startup_command_blob = match startup_command {
            None => None,
            Some(cmd) => {
                let aad = format!("hosts:{id}:startup_command");
                let json = serde_json::to_vec(&cmd).map_err(|_| VaultError::Encoding)?;
                Some(seal(&self.cipher, &aad, &json)?)
            }
        };
        tx.execute(
            "UPDATE hosts
             SET folder = ?1,
                 startup_snippet = ?2,
                 overrides = ?3,
                 jump_host_id = ?4,
                 forward_agent = ?5,
                 startup_command = ?6,
                 updated_at_ms = ?7
             WHERE id = ?8",
            params![
                folder,
                placement.startup_snippet,
                overrides_blob,
                jump_host_id,
                i64::from(forward_agent),
                startup_command_blob,
                now_ms,
                id
            ],
        )?;
        tx.execute("DELETE FROM host_tags WHERE host = ?1", [id])?;
        for tag in tags {
            tx.execute("INSERT INTO host_tags VALUES (?1, ?2)", params![id, tag])?;
        }

        if let Some((name, value)) = &pending
            && let Err(error) = self.secrets.set(name, value)
        {
            let _ = self.secrets.remove(name);
            return Err(error.into());
        }
        if let Err(error) = tx.commit() {
            if let Some((name, _)) = pending {
                let _ = self.secrets.remove(&name);
            }
            return Err(error.into());
        }
        self.purge_retired_credentials();
        Ok(id)
    }

    pub fn host_secret(&self, id: RecordId) -> Result<Option<Secret>> {
        let data: HostData = read_record(&self.connection, &self.cipher, Table::Hosts, id)?;
        self.read_credential(data.credential)
    }

    /// Fetch only the credential reference that belongs to the requested SSH destination.
    pub fn host_secret_for_connection(&self, id: RecordId, host: &Host) -> Result<Option<Secret>> {
        let data: HostData = read_record(&self.connection, &self.cipher, Table::Hosts, id)?;
        let saved = data.host;
        if saved.address == host.address
            && saved.port == host.port
            && saved.user == host.user
            && saved.proxy_jump == host.proxy_jump
            && saved.keeps_credential(host.auth, &host.identity_files)
        {
            self.read_credential(data.credential)
        } else {
            Ok(None)
        }
    }

    fn read_credential(&self, credential: Option<String>) -> Result<Option<Secret>> {
        match credential {
            Some(name) => Ok(self.secrets.get(&name)?),
            None => Ok(None),
        }
    }

    pub fn clear_host_secret(&mut self, id: RecordId) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut data: HostData = read_record(&tx, &self.cipher, Table::Hosts, id)?;
        if let Some(name) = data.credential.take() {
            retire_credential(&tx, &name)?;
            put_record(&tx, &self.cipher, Table::Hosts, Some(id), &data)?;
            tx.execute(
                "UPDATE hosts SET updated_at_ms = ?1 WHERE id = ?2",
                params![now_epoch_ms(), id],
            )?;
            tx.commit()?;
            self.purge_retired_credentials();
        }
        Ok(())
    }

    pub fn delete_host(&mut self, id: RecordId) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let data: HostData = read_record(&tx, &self.cipher, Table::Hosts, id)?;
        let host_sync_id = ensure_row_sync_id(&tx, Table::Hosts, id)?;
        let now_ms = now_epoch_ms();
        if let Some(name) = data.credential {
            retire_credential(&tx, &name)?;
        }
        for rule in list_records::<ForwardRule>(&tx, &self.cipher, Table::Forwards)? {
            if rule.value.host == Some(id) {
                let fwd_sync_id = ensure_row_sync_id(&tx, Table::Forwards, rule.id)?;
                record_tombstone(&tx, ENTITY_TYPE_PORT_FORWARD, &fwd_sync_id, now_ms)?;
                delete_record(&tx, Table::Forwards, rule.id)?;
            }
        }
        record_tombstone(&tx, ENTITY_TYPE_HOST, &host_sync_id, now_ms)?;
        delete_record(&tx, Table::Hosts, id)?;
        tx.commit()?;
        self.purge_retired_credentials();
        Ok(())
    }

    pub(super) fn purge_retired_credentials(&self) {
        // The metadata change has already committed. Leave inaccessible entries queued for retry.
        let _ = (|| -> Result<()> {
            let mut query = self
                .connection
                .prepare("SELECT name FROM retired_credentials")?;
            let names = query
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for name in names {
                if self.secrets.remove(&name).is_ok() {
                    self.connection
                        .execute("DELETE FROM retired_credentials WHERE name = ?1", [name])?;
                }
            }
            Ok(())
        })();
    }

    pub fn mark_host_used(&self, id: RecordId) -> Result<()> {
        let changed = self.connection.execute(
            "UPDATE hosts SET last_used = (SELECT COALESCE(MAX(last_used), 0) + 1 FROM hosts) WHERE id = ?1",
            [id],
        )?;
        require_changed(changed)
    }

    pub fn mark_host_connected(&self, id: RecordId, connected_at_ms: i64) -> Result<()> {
        let changed = self.connection.execute(
            "UPDATE hosts
             SET last_connected_at_ms = ?1,
                 last_used = (SELECT COALESCE(MAX(last_used), 0) + 1 FROM hosts)
             WHERE id = ?2",
            params![connected_at_ms, id],
        )?;
        require_changed(changed)
    }

    pub fn set_host_pinned(&self, id: RecordId, pinned: bool) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let now = now_epoch_ms();
        let changed = tx.execute(
            "UPDATE hosts SET pinned = ?1, updated_at_ms = ?2 WHERE id = ?3 AND pinned != ?1",
            params![pinned, now, id],
        )?;
        if changed != 0 {
            if pinned {
                tx.execute(
                    "INSERT INTO host_pin_times VALUES (?1, ?2)",
                    params![id, now],
                )?;
            }
        } else {
            tx.query_row("SELECT 1 FROM hosts WHERE id = ?1", [id], |_| Ok(()))
                .optional()?
                .ok_or(VaultError::NotFound)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Inserts credential-free demo data atomically into an empty vault.
    pub fn seed_empty_dashboard(&mut self, hosts: &[DashboardSeedHost<'_>]) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM hosts)", [], |row| row.get(0))? {
            return Err(VaultError::Invalid(
                "The demo vault already contains hosts.",
            ));
        }

        let mut existing_folders = folders(&tx, &self.cipher)?;
        let mut tags_by_name: HashMap<_, _> =
            list_records::<String>(&tx, &self.cipher, Table::Tags)?
                .into_iter()
                .map(|tag| (folded(&tag.value), tag.id))
                .collect();
        let mut ids = HashMap::new();
        for seed in hosts {
            validate_host(&seed.host)?;
            let folder =
                find_or_create_folder(&tx, &self.cipher, &existing_folders, None, seed.folder)?;
            if !existing_folders.iter().any(|entry| entry.id == folder) {
                existing_folders.push(Saved {
                    id: folder,
                    value: Folder {
                        name: seed.folder.to_owned(),
                        parent: None,
                    },
                });
            }
            let data = HostData {
                host: seed.host.clone(),
                credential: None,
                imported_alias: None,
            };
            let id = put_record(&tx, &self.cipher, Table::Hosts, None, &data)?;
            if ids.insert(seed.host.alias.as_str(), id).is_some() {
                return Err(VaultError::DuplicateAlias);
            }
            ensure_row_sync_id(&tx, Table::Hosts, id)?;
            tx.execute(
                "UPDATE hosts SET folder = ?1, pinned = ?2, last_connected_at_ms = ?3,
                 last_used = ?3, updated_at_ms = ?4 WHERE id = ?5",
                params![
                    folder,
                    seed.pinned,
                    seed.last_connected_at_ms,
                    now_epoch_ms(),
                    id
                ],
            )?;
            if seed.pinned {
                tx.execute(
                    "INSERT INTO host_pin_times VALUES (?1, ?2)",
                    params![id, now_epoch_ms()],
                )?;
            }
            for name in seed.tags {
                validate_tag(name)?;
                let tag = match tags_by_name.entry(folded(name)) {
                    std::collections::hash_map::Entry::Occupied(tag) => *tag.get(),
                    std::collections::hash_map::Entry::Vacant(tag) => {
                        *tag.insert(put_record(&tx, &self.cipher, Table::Tags, None, name)?)
                    }
                };
                tx.execute(
                    "INSERT OR IGNORE INTO host_tags VALUES (?1, ?2)",
                    params![id, tag],
                )?;
            }
        }
        for seed in hosts {
            if let Some(alias) = seed.jump_alias {
                let jump = ids.get(alias).ok_or(VaultError::NotFound)?;
                tx.execute(
                    "UPDATE hosts SET jump_host_id = ?1 WHERE id = ?2",
                    params![jump.to_string(), ids[seed.host.alias.as_str()]],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn import_hosts(&mut self, hosts: Vec<Host>) -> Result<ImportReport> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_records = list_records::<HostData>(&tx, &self.cipher, Table::Hosts)?;
        let mut alias_to_id = HashMap::<String, RecordId>::new();
        let mut aliases = HashSet::<String>::new();
        for record in existing_records {
            let primary = folded(&record.value.host.alias);
            alias_to_id.insert(primary.clone(), record.id);
            aliases.insert(primary);
            if let Some(imported) = record.value.imported_alias {
                alias_to_id.entry(imported.clone()).or_insert(record.id);
                aliases.insert(imported);
            }
        }
        let mut report = ImportReport::default();
        let mut imported_jumps: Vec<(RecordId, String)> = Vec::new();
        for host in hosts {
            validate_host(&host)?;
            let alias = folded(&host.alias);
            if aliases.insert(alias.clone()) {
                let forward_agent = host.forward_agent;
                let single_jump = (host.proxy_jump.len() == 1)
                    .then(|| host.proxy_jump[0].trim().to_owned())
                    .filter(|spec| {
                        !spec.is_empty()
                            && !spec.contains('@')
                            && !spec.contains(':')
                            && !spec.eq_ignore_ascii_case("none")
                    });
                let data = HostData {
                    host,
                    credential: None,
                    imported_alias: Some(alias.clone()),
                };
                let new_id = put_record(&tx, &self.cipher, Table::Hosts, None, &data)?;
                let now_ms = now_epoch_ms();
                let sync_id = ensure_row_sync_id(&tx, Table::Hosts, new_id)?;
                clear_tombstone(&tx, ENTITY_TYPE_HOST, &sync_id)?;
                tx.execute(
                    "UPDATE hosts SET forward_agent = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![i64::from(forward_agent), now_ms, new_id],
                )?;
                alias_to_id.insert(alias, new_id);
                if let Some(jump_alias) = single_jump {
                    imported_jumps.push((new_id, jump_alias));
                }
                report.added += 1;
            } else {
                report.skipped += 1;
            }
        }
        for (host_id, jump_alias) in imported_jumps {
            if let Some(&target_id) = alias_to_id.get(&folded(&jump_alias))
                && target_id != host_id
            {
                tx.execute(
                    "UPDATE hosts SET jump_host_id = ?1 WHERE id = ?2",
                    params![target_id.to_string(), host_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(report)
    }

    pub fn save_folder_defaults(
        &mut self,
        folder_id: RecordId,
        defaults: &FolderDefaults,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: Option<RecordId> = tx
            .query_row("SELECT id FROM folders WHERE id = ?1", [folder_id], |row| {
                row.get(0)
            })
            .optional()?;
        if exists.is_none() {
            return Err(VaultError::NotFound);
        }
        let clean = defaults.clone().normalized();
        let all_folders = folders(&tx, &self.cipher)?;
        let path_key = canonical_folder_path_key(&folder_path_for_id(&all_folders, folder_id));
        let now_ms = now_epoch_ms();
        if clean.is_empty() {
            let deleted =
                tx.execute("DELETE FROM folder_defaults WHERE folder = ?1", [folder_id])?;
            if deleted > 0 && !path_key.is_empty() {
                record_tombstone(&tx, ENTITY_TYPE_FOLDER_DEFAULT, &path_key, now_ms)?;
            }
        } else {
            let aad = format!("folder_defaults:{folder_id}");
            let json = serde_json::to_vec(&clean).map_err(|_| VaultError::Encoding)?;
            let sealed = seal(&self.cipher, &aad, &json)?;
            tx.execute(
                "INSERT INTO folder_defaults (folder, payload, updated_at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(folder) DO UPDATE SET payload = excluded.payload, updated_at_ms = excluded.updated_at_ms",
                params![folder_id, sealed, now_ms],
            )?;
            if !path_key.is_empty() {
                clear_tombstone(&tx, ENTITY_TYPE_FOLDER_DEFAULT, &path_key)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn save_folder(&mut self, id: Option<RecordId>, folder: &Folder) -> Result<RecordId> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let all = folders(&tx, &self.cipher)?;
        let mut ancestor = folder.parent;
        while let Some(parent) = ancestor {
            if Some(parent) == id {
                return Err(VaultError::FolderCycle);
            }
            ancestor = all
                .iter()
                .find(|entry| entry.id == parent)
                .ok_or(VaultError::NotFound)?
                .value
                .parent;
        }
        if all.iter().any(|entry| {
            Some(entry.id) != id
                && entry.value.parent == folder.parent
                && folded(&entry.value.name) == folded(&folder.name)
        }) {
            return Err(VaultError::Invalid(
                "A folder with this name already exists here.",
            ));
        }
        let id = put_folder(&tx, &self.cipher, id, folder.parent, &folder.name)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn delete_folder(&mut self, id: RecordId) -> Result<()> {
        // Descendant folders are removed with their parent. Their hosts are retained ungrouped.
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let all_folders = folders(&tx, &self.cipher)?;
        let now_ms = now_epoch_ms();
        let subtree = collect_folder_subtree(&all_folders, id);
        for fid in &subtree {
            let has_defaults: Option<RecordId> = tx
                .query_row(
                    "SELECT folder FROM folder_defaults WHERE folder = ?1",
                    [fid],
                    |row| row.get(0),
                )
                .optional()?;
            if has_defaults.is_some() {
                let path_key = canonical_folder_path_key(&folder_path_for_id(&all_folders, *fid));
                if !path_key.is_empty() {
                    record_tombstone(&tx, ENTITY_TYPE_FOLDER_DEFAULT, &path_key, now_ms)?;
                }
            }
            tx.execute(
                "UPDATE hosts SET updated_at_ms = ?1 WHERE folder = ?2",
                params![now_ms, fid],
            )?;
        }
        delete_record(&tx, Table::Folders, id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn save_tag(&mut self, id: Option<RecordId>, name: &str) -> Result<RecordId> {
        let name = name.trim();
        validate_tag(name)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if list_records::<String>(&tx, &self.cipher, Table::Tags)?
            .iter()
            .any(|tag| Some(tag.id) != id && folded(&tag.value) == folded(name))
        {
            return Err(VaultError::Invalid("A tag with this name already exists."));
        }
        let id = put_record(&tx, &self.cipher, Table::Tags, id, &name)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn delete_tag(&self, id: RecordId) -> Result<()> {
        delete_record(&self.connection, Table::Tags, id)
    }

    pub fn save_snippet(&mut self, id: Option<RecordId>, snippet: &Snippet) -> Result<RecordId> {
        if snippet.name.trim().is_empty() || snippet.command.trim().is_empty() {
            return Err(VaultError::Invalid("A snippet needs a name and a command."));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = put_record(&tx, &self.cipher, Table::Snippets, id, snippet)?;
        let sync_id = ensure_row_sync_id(&tx, Table::Snippets, id)?;
        clear_tombstone(&tx, ENTITY_TYPE_SNIPPET, &sync_id)?;
        tx.execute(
            "UPDATE snippets SET updated_at_ms = ?1 WHERE id = ?2",
            params![now_epoch_ms(), id],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn delete_snippet(&mut self, id: RecordId) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sync_id = read_row_sync_id(&tx, Table::Snippets, id)?;
        if let Some(sync_id) = sync_id {
            record_tombstone(&tx, ENTITY_TYPE_SNIPPET, &sync_id, now_epoch_ms())?;
        }
        delete_record(&tx, Table::Snippets, id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn save_forward(&mut self, id: Option<RecordId>, rule: &ForwardRule) -> Result<RecordId> {
        rule.validate().map_err(VaultError::Invalid)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(host) = rule.host {
            read_record::<HostData>(&tx, &self.cipher, Table::Hosts, host)?;
        }
        let id = put_record(&tx, &self.cipher, Table::Forwards, id, rule)?;
        let sync_id = ensure_row_sync_id(&tx, Table::Forwards, id)?;
        clear_tombstone(&tx, ENTITY_TYPE_PORT_FORWARD, &sync_id)?;
        tx.execute(
            "UPDATE port_forwards SET updated_at_ms = ?1 WHERE id = ?2",
            params![now_epoch_ms(), id],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn delete_forward(&mut self, id: RecordId) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sync_id = read_row_sync_id(&tx, Table::Forwards, id)?;
        if let Some(sync_id) = sync_id {
            record_tombstone(&tx, ENTITY_TYPE_PORT_FORWARD, &sync_id, now_epoch_ms())?;
        }
        delete_record(&tx, Table::Forwards, id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn known_host_keys(&self) -> Result<Vec<Saved<KnownHostKey>>> {
        list_records(&self.connection, &self.cipher, Table::KnownKeys)
    }

    /// Recheck the trust decision under the writer lock before adding an unknown key.
    pub fn trust_unknown_host_key(&mut self, key: &KnownHostKey) -> Result<KnownHostStatus> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let status = key.status(&list_records(&tx, &self.cipher, Table::KnownKeys)?);
        if status == KnownHostStatus::Unknown {
            put_record(&tx, &self.cipher, Table::KnownKeys, None, key)?;
            tx.commit()?;
            return Ok(KnownHostStatus::Match);
        }
        Ok(status)
    }

    pub fn save_known_host_key(
        &mut self,
        id: Option<RecordId>,
        key: &KnownHostKey,
    ) -> Result<RecordId> {
        if key.address.trim().is_empty()
            || key.port == 0
            || key.algorithm.trim().is_empty()
            || key.fingerprint.trim().is_empty()
        {
            return Err(VaultError::Invalid(
                "A known host key needs an address, port, algorithm and fingerprint.",
            ));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if list_records::<KnownHostKey>(&tx, &self.cipher, Table::KnownKeys)?
            .iter()
            .any(|entry| {
                Some(entry.id) != id
                    && folded(&entry.value.address) == folded(&key.address)
                    && entry.value.port == key.port
                    && entry.value.algorithm == key.algorithm
            })
        {
            return Err(VaultError::DuplicateHostKey);
        }
        let id = put_record(&tx, &self.cipher, Table::KnownKeys, id, key)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn delete_known_host_key(&self, id: RecordId) -> Result<()> {
        delete_record(&self.connection, Table::KnownKeys, id)
    }

    pub fn window_state(&self) -> Result<Option<WindowState>> {
        let payload: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM app_settings WHERE key = 'window_state'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        payload
            .map(|bytes| {
                let plain = open(&self.cipher, "app_settings:window_state", &bytes)?;
                serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)
            })
            .transpose()
    }

    pub fn save_window_state(&mut self, state: &WindowState) -> Result<()> {
        if !state.is_valid() {
            return Err(VaultError::Invalid("Window bounds are invalid."));
        }
        let plain = serde_json::to_vec(state).map_err(|_| VaultError::Encoding)?;
        let payload = seal(&self.cipher, "app_settings:window_state", &plain)?;
        self.connection.execute(
            "INSERT INTO app_settings (key, payload) VALUES ('window_state', ?1)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
            [payload],
        )?;
        Ok(())
    }

    pub fn terminal_font_size(&self) -> Result<Option<f32>> {
        let payload: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM app_settings WHERE key = 'terminal_font_size'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        payload
            .map(|bytes| {
                let plain = open(&self.cipher, "app_settings:terminal_font_size", &bytes)?;
                let value: f32 =
                    serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
                Ok(clamp_terminal_font_size(value))
            })
            .transpose()
    }

    pub fn save_terminal_font_size(&mut self, size: f32) -> Result<()> {
        if !size.is_finite() {
            return Err(VaultError::Invalid("Terminal font size is invalid."));
        }
        let clamped = clamp_terminal_font_size(size);
        let plain = serde_json::to_vec(&clamped).map_err(|_| VaultError::Encoding)?;
        let payload = seal(&self.cipher, "app_settings:terminal_font_size", &plain)?;
        self.connection.execute(
            "INSERT INTO app_settings (key, payload) VALUES ('terminal_font_size', ?1)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
            [payload],
        )?;
        Ok(())
    }

    pub fn app_settings(&self) -> Result<AppSettings> {
        let payload: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM app_settings WHERE key = 'app_settings'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(bytes) = payload {
            let plain = open(&self.cipher, "app_settings:app_settings", &bytes)?;
            let parsed: AppSettings =
                serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
            return Ok(parsed.normalized());
        }
        // Clean migration from pre-Pass-1 standalone `terminal_font_size` key.
        let mut defaults = AppSettings::default();
        if let Some(size) = self.terminal_font_size()? {
            defaults.font_size = size;
        }
        Ok(defaults.normalized())
    }

    pub fn save_app_settings(&mut self, settings: &AppSettings) -> Result<()> {
        let normalized = settings.clone().normalized();
        let previous = self.app_settings().ok();
        let portable_changed = previous
            .is_none_or(|prev| prev.to_synced_settings() != normalized.to_synced_settings());
        let plain = serde_json::to_vec(&normalized).map_err(|_| VaultError::Encoding)?;
        let payload = seal(&self.cipher, "app_settings:app_settings", &plain)?;
        self.connection.execute(
            "INSERT INTO app_settings (key, payload) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
            [payload],
        )?;
        if portable_changed {
            self.connection.execute(
                "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![META_SETTINGS_UPDATED_AT_MS, now_epoch_ms().to_string()],
            )?;
        }
        // Keep legacy key synchronized for backwards-compatible readers.
        self.save_terminal_font_size(normalized.font_size)?;
        Ok(())
    }

    pub fn last_active_view_hosts_page(&self) -> Result<Option<bool>> {
        let payload: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM app_settings WHERE key = 'last_view_hosts_page'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        payload
            .map(|bytes| {
                let plain = open(&self.cipher, "app_settings:last_view_hosts_page", &bytes)?;
                serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)
            })
            .transpose()
    }

    pub fn save_last_active_view_hosts_page(&mut self, hosts_page: bool) -> Result<()> {
        let plain = serde_json::to_vec(&hosts_page).map_err(|_| VaultError::Encoding)?;
        let payload = seal(&self.cipher, "app_settings:last_view_hosts_page", &plain)?;
        self.connection.execute(
            "INSERT INTO app_settings (key, payload) VALUES ('last_view_hosts_page', ?1)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
            [payload],
        )?;
        Ok(())
    }

    fn key_passphrase_secret_name(&self, key_id: &str) -> Result<String> {
        Ok(format!("key-passphrase-v1:{}:{key_id}", self.device_id()?))
    }

    pub fn registered_keys(&self) -> Result<Vec<RegisteredKey>> {
        let payload: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM app_settings WHERE key = 'registered_keys'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match payload {
            Some(bytes) => {
                let plain = open(&self.cipher, "app_settings:registered_keys", &bytes)?;
                serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)
            }
            None => Ok(Vec::new()),
        }
    }

    pub fn register_key(
        &mut self,
        mut entry: RegisteredKey,
        passphrase: Option<&[u8]>,
    ) -> Result<RegisteredKey> {
        let mut keys = self.registered_keys()?;
        if entry.id.trim().is_empty() {
            entry.id = random_uuid_v4()?;
        }
        let target_norm = entry.private_key_path.to_lowercase();
        let replaced: Vec<RegisteredKey> = keys
            .iter()
            .filter(|k| k.private_key_path.to_lowercase() == target_norm)
            .cloned()
            .collect();
        keys.retain(|k| k.private_key_path.to_lowercase() != target_norm);

        let secret_name = self.key_passphrase_secret_name(&entry.id)?;
        if let Some(secret) = passphrase.filter(|s| !s.is_empty()) {
            self.secrets.set(&secret_name, secret)?;
            entry.has_passphrase = true;
        } else {
            let _ = self.secrets.remove(&secret_name);
            entry.has_passphrase = false;
        }

        keys.push(entry.clone());
        keys.sort_by_key(|a| a.name.to_lowercase());
        let plain = serde_json::to_vec(&keys).map_err(|_| VaultError::Encoding)?;
        let sealed = seal(&self.cipher, "app_settings:registered_keys", &plain)?;
        if let Err(err) = self.connection.execute(
            "INSERT INTO app_settings (key, payload) VALUES ('registered_keys', ?1)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload",
            [sealed],
        ) {
            if entry.has_passphrase {
                let _ = self.secrets.remove(&secret_name);
            }
            return Err(err.into());
        }
        for old in replaced {
            if old.id != entry.id
                && old.has_passphrase
                && let Ok(old_name) = self.key_passphrase_secret_name(&old.id)
            {
                let _ = self.secrets.remove(&old_name);
            }
        }
        Ok(entry)
    }

    pub fn load_registered_key_passphrase(&self, private_key_path: &str) -> Result<Option<Secret>> {
        let target_norm = private_key_path.to_lowercase();
        let Some(entry) = self
            .registered_keys()?
            .into_iter()
            .find(|k| k.private_key_path.to_lowercase() == target_norm && k.has_passphrase)
        else {
            return Ok(None);
        };
        let secret_name = self.key_passphrase_secret_name(&entry.id)?;
        Ok(self.secrets.get(&secret_name)?)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RegisteredKey {
    pub id: String,
    pub name: String,
    pub private_key_path: String,
    pub public_key_path: String,
    pub comment: String,
    pub fingerprint: String,
    pub has_passphrase: bool,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncMetadata {
    pub device_id: String,
    pub remote_etag: Option<String>,
    pub last_synced_at_ms: Option<i64>,
    pub settings_updated_at_ms: i64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub skipped: usize,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct HostData {
    pub(super) host: Host,
    pub(super) credential: Option<String>,
    #[serde(default)]
    pub(super) imported_alias: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Table {
    Folders,
    Tags,
    Snippets,
    Hosts,
    KnownKeys,
    Forwards,
}

impl Table {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Folders => "folders",
            Self::Tags => "tags",
            Self::Snippets => "snippets",
            Self::Hosts => "hosts",
            Self::KnownKeys => "known_host_keys",
            Self::Forwards => "port_forwards",
        }
    }

    pub(super) fn aad(self, id: RecordId) -> String {
        format!("{}:{id}", self.name())
    }
}

pub(super) fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .clamp(1, i64::MAX as u128) as i64
}

pub(super) fn random_uuid_v4() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| VaultError::Random)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    ))
}

pub(super) fn canonical_folder_path_key(path: &[String]) -> String {
    path.iter()
        .map(|segment| segment.trim().to_lowercase())
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn folder_path_for_id(folders: &[Saved<Folder>], mut id: RecordId) -> Vec<String> {
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    while seen.insert(id) {
        let Some(entry) = folders.iter().find(|f| f.id == id) else {
            break;
        };
        path.push(entry.value.name.clone());
        match entry.value.parent {
            Some(parent) => id = parent,
            None => break,
        }
    }
    path.reverse();
    path
}

fn collect_folder_subtree(folders: &[Saved<Folder>], root: RecordId) -> Vec<RecordId> {
    let mut out = vec![root];
    let mut index = 0;
    while index < out.len() {
        let current = out[index];
        index += 1;
        for folder in folders {
            if folder.value.parent == Some(current) && !out.contains(&folder.id) {
                out.push(folder.id);
            }
        }
    }
    out
}

fn backfill_sync_columns_and_meta(tx: &Transaction<'_>) -> Result<()> {
    let now_ms = now_epoch_ms();
    for table in [Table::Hosts, Table::Snippets, Table::Forwards] {
        let name = table.name();
        let mut stmt = tx.prepare(&format!(
            "SELECT id FROM {name} WHERE sync_id IS NULL OR sync_id = ''"
        ))?;
        let missing: Vec<RecordId> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for id in missing {
            let uuid = random_uuid_v4()?;
            tx.execute(
                &format!("UPDATE {name} SET sync_id = ?1 WHERE id = ?2"),
                params![uuid, id],
            )?;
        }
        tx.execute(
            &format!("UPDATE {name} SET updated_at_ms = ?1 WHERE updated_at_ms = 0"),
            [now_ms],
        )?;
    }
    tx.execute(
        "UPDATE folder_defaults SET updated_at_ms = ?1 WHERE updated_at_ms = 0",
        [now_ms],
    )?;
    if read_sync_meta(tx, META_DEVICE_ID)?.is_none() {
        let device_id = random_uuid_v4()?;
        write_sync_meta(tx, META_DEVICE_ID, &device_id)?;
    }
    Ok(())
}

pub(super) fn read_row_sync_id(
    connection: &Connection,
    table: Table,
    id: RecordId,
) -> Result<Option<String>> {
    connection
        .query_row(
            &format!("SELECT sync_id FROM {} WHERE id = ?1", table.name()),
            [id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .map(Ok)
        .unwrap_or(Ok(None))
}

pub(super) fn ensure_row_sync_id(
    tx: &Transaction<'_>,
    table: Table,
    id: RecordId,
) -> Result<String> {
    if let Some(existing) = read_row_sync_id(tx, table, id)?
        && !existing.trim().is_empty()
    {
        return Ok(existing);
    }
    let uuid = random_uuid_v4()?;
    tx.execute(
        &format!("UPDATE {} SET sync_id = ?1 WHERE id = ?2", table.name()),
        params![uuid, id],
    )?;
    Ok(uuid)
}

pub(super) fn record_tombstone(
    tx: &Transaction<'_>,
    entity_type: &str,
    entity_id: &str,
    deleted_at_ms: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_tombstones (entity_type, entity_id, deleted_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(entity_type, entity_id)
         DO UPDATE SET deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
        params![entity_type, entity_id, deleted_at_ms],
    )?;
    Ok(())
}

pub(super) fn clear_tombstone(
    tx: &Transaction<'_>,
    entity_type: &str,
    entity_id: &str,
) -> Result<()> {
    tx.execute(
        "DELETE FROM sync_tombstones WHERE entity_type = ?1 AND entity_id = ?2",
        params![entity_type, entity_id],
    )?;
    Ok(())
}

fn read_sync_meta(connection: &Connection, key: &str) -> Result<Option<String>> {
    connection
        .query_row("SELECT value FROM sync_meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(VaultError::Database)
}

pub(super) fn write_sync_meta(tx: &Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn delete_sync_meta(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.execute("DELETE FROM sync_meta WHERE key = ?1", [key])?;
    Ok(())
}

fn load_folder_defaults(
    connection: &Connection,
    cipher: &XChaCha20Poly1305,
) -> Result<HashMap<RecordId, FolderDefaults>> {
    let mut statement =
        connection.prepare("SELECT folder, payload FROM folder_defaults ORDER BY folder")?;
    let mut rows = statement.query([])?;
    let mut map = HashMap::new();
    while let Some(row) = rows.next()? {
        let folder_id: RecordId = row.get(0)?;
        let bytes: Vec<u8> = row.get(1)?;
        let aad = format!("folder_defaults:{folder_id}");
        let plain = open(cipher, &aad, &bytes)?;
        let defaults: FolderDefaults =
            serde_json::from_slice(&plain).map_err(|_| VaultError::Encoding)?;
        let clean = defaults.normalized();
        if !clean.is_empty() {
            map.insert(folder_id, clean);
        }
    }
    Ok(map)
}

pub(super) fn folders(
    connection: &Connection,
    cipher: &XChaCha20Poly1305,
) -> Result<Vec<Saved<Folder>>> {
    let mut statement =
        connection.prepare("SELECT id, parent, payload FROM folders ORDER BY id")?;
    let mut rows = statement.query([])?;
    let mut folders = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        folders.push(Saved {
            id,
            value: Folder {
                parent: row.get(1)?,
                name: decode_record(cipher, Table::Folders, id, &row.get::<_, Vec<u8>>(2)?)?,
            },
        });
    }
    folders.sort_by_cached_key(|folder| folder.value.name.to_lowercase());
    Ok(folders)
}

pub(super) fn find_or_create_folder(
    connection: &Transaction<'_>,
    cipher: &XChaCha20Poly1305,
    existing: &[Saved<Folder>],
    parent: Option<RecordId>,
    name: &str,
) -> Result<RecordId> {
    match existing
        .iter()
        .find(|entry| entry.value.parent == parent && folded(&entry.value.name) == folded(name))
    {
        Some(entry) => Ok(entry.id),
        None => put_folder(connection, cipher, None, parent, name),
    }
}

fn put_folder(
    tx: &Transaction<'_>,
    cipher: &XChaCha20Poly1305,
    id: Option<RecordId>,
    parent: Option<RecordId>,
    name: &str,
) -> Result<RecordId> {
    let name = name.trim();
    if name.is_empty() || name.contains('/') {
        return Err(VaultError::Invalid(
            "Use a nonempty folder name without slashes.",
        ));
    }
    let id = put_record(tx, cipher, Table::Folders, id, &name)?;
    tx.execute(
        "UPDATE folders SET parent = ?1 WHERE id = ?2",
        params![parent, id],
    )?;
    Ok(id)
}

pub(super) fn retire_credential(tx: &Transaction<'_>, name: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO retired_credentials VALUES (?1)",
        [name],
    )?;
    Ok(())
}

fn validate_host(host: &Host) -> Result<()> {
    if host.alias.trim().is_empty() || host.address.trim().is_empty() {
        return Err(VaultError::Invalid(
            "Enter an alias and a hostname or IP address.",
        ));
    }
    if host.port == 0 {
        return Err(VaultError::Invalid("Enter a port between 1 and 65535."));
    }
    Ok(())
}

fn validate_tag(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.contains(',') {
        return Err(VaultError::Invalid(
            "Use a nonempty tag name without commas.",
        ));
    }
    Ok(())
}

pub(super) fn folded(value: &str) -> String {
    value.trim().to_lowercase()
}

fn require_changed(changed: usize) -> Result<()> {
    if changed == 0 {
        return Err(VaultError::NotFound);
    }
    Ok(())
}

pub(super) fn put_record<T: Serialize>(
    tx: &Transaction<'_>,
    cipher: &XChaCha20Poly1305,
    table: Table,
    id: Option<RecordId>,
    value: &T,
) -> Result<RecordId> {
    let name = table.name();
    let id = match id {
        Some(id) => id,
        None => {
            tx.execute(&format!("INSERT INTO {name} (payload) VALUES (X'')"), [])?;
            tx.last_insert_rowid()
        }
    };
    let bytes = Zeroizing::new(serde_json::to_vec(value).map_err(|_| VaultError::Encoding)?);
    let sealed = seal(cipher, &table.aad(id), &bytes)?;
    require_changed(tx.execute(
        &format!("UPDATE {name} SET payload = ?1 WHERE id = ?2"),
        params![sealed, id],
    )?)?;
    Ok(id)
}

fn read_record<T: DeserializeOwned>(
    connection: &Connection,
    cipher: &XChaCha20Poly1305,
    table: Table,
    id: RecordId,
) -> Result<T> {
    let bytes: Vec<u8> = connection
        .query_row(
            &format!("SELECT payload FROM {} WHERE id = ?1", table.name()),
            [id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(VaultError::NotFound)?;
    decode_record(cipher, table, id, &bytes)
}

pub(super) fn list_records<T: DeserializeOwned>(
    connection: &Connection,
    cipher: &XChaCha20Poly1305,
    table: Table,
) -> Result<Vec<Saved<T>>> {
    let mut statement = connection.prepare(&format!(
        "SELECT id, payload FROM {} ORDER BY id",
        table.name()
    ))?;
    let mut rows = statement.query([])?;
    let mut records = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        records.push(Saved {
            id,
            value: decode_record(cipher, table, id, &row.get::<_, Vec<u8>>(1)?)?,
        });
    }
    Ok(records)
}

pub(super) fn delete_record(connection: &Connection, table: Table, id: RecordId) -> Result<()> {
    require_changed(
        connection.execute(&format!("DELETE FROM {} WHERE id = ?1", table.name()), [id])?,
    )
}

pub(super) fn decode_record<T: DeserializeOwned>(
    cipher: &XChaCha20Poly1305,
    table: Table,
    id: RecordId,
    bytes: &[u8],
) -> Result<T> {
    let plaintext = open(cipher, &table.aad(id), bytes)?;
    serde_json::from_slice(&plaintext).map_err(|_| VaultError::Encoding)
}

pub(super) fn seal(cipher: &XChaCha20Poly1305, aad: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_SIZE];
    getrandom::fill(&mut nonce).map_err(|_| VaultError::Random)?;
    let ciphertext = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| VaultError::Authentication)?;
    let mut output = Vec::with_capacity(nonce.len() + ciphertext.len());
    output.extend_from_slice(&nonce);
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

pub(super) fn open(cipher: &XChaCha20Poly1305, aad: &str, bytes: &[u8]) -> Result<Secret> {
    let (nonce, ciphertext) = bytes
        .split_first_chunk::<NONCE_SIZE>()
        .ok_or(VaultError::Authentication)?;
    cipher
        .decrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: ciphertext,
                aad: aad.as_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Authentication)
}

#[cfg(test)]
mod tests;
