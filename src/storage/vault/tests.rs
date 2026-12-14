use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use super::*;
use crate::storage::keyring::MemorySecretStore;

struct TestDatabase(PathBuf);

impl TestDatabase {
    fn new() -> Self {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        Self(std::env::temp_dir().join(format!(
            "rsterm-test-{:032x}.sqlite3",
            u128::from_le_bytes(id)
        )))
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn host(alias: &str) -> Host {
    Host {
        alias: alias.to_owned(),
        address: "private.example.test".to_owned(),
        user: Some("example-operator".to_owned()),
        port: 2222,
        auth: AuthMethod::Password,
        ..Host::default()
    }
}

fn password(value: &[u8]) -> SecretChange {
    SecretChange::Set(Zeroizing::new(value.to_vec()))
}

#[test]
fn aead_round_trip_randomizes_nonces_and_rejects_tampering() {
    let cipher = XChaCha20Poly1305::new_from_slice(&[0x01; 32]).unwrap();
    let wrong = XChaCha20Poly1305::new_from_slice(&[0x02; 32]).unwrap();
    let message = b"secret vault contents";
    let encrypted = seal(&cipher, "hosts:8", message).unwrap();
    assert_ne!(encrypted, seal(&cipher, "hosts:8", message).unwrap());
    assert_eq!(
        open(&cipher, "hosts:8", &encrypted).unwrap().as_slice(),
        message
    );
    assert!(matches!(
        open(&wrong, "hosts:8", &encrypted),
        Err(VaultError::Authentication)
    ));
    assert!(matches!(
        open(&cipher, "hosts:9", &encrypted),
        Err(VaultError::Authentication)
    ));
    let mut tampered = encrypted;
    tampered[NONCE_SIZE] ^= 1;
    assert!(matches!(
        open(&cipher, "hosts:8", &tampered),
        Err(VaultError::Authentication)
    ));
    assert!(matches!(
        open(&cipher, "hosts:8", b"truncated"),
        Err(VaultError::Authentication)
    ));
}

#[test]
fn vault_reopens_and_authenticates_the_master_key() {
    let database = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    let mut vault = Vault::open(&database.0, secrets.clone()).unwrap();
    let placement = HostPlacement {
        folder_path: vec!["Private projects".into(), "Operations".into()],
        tags: vec!["Production".into(), "production".into(), "Linux".into()],
        startup_snippet: None,
    };
    let id = vault
        .save_host(
            None,
            host("private-host-alias"),
            &placement,
            password(b"synthetic password"),
        )
        .unwrap();
    vault.mark_host_used(id).unwrap();
    drop(vault);

    let file = std::fs::read(&database.0).unwrap();
    for plaintext in [
        "private-host-alias",
        "private.example.test",
        "example-operator",
        "Private projects",
        "Production",
        "synthetic password",
    ] {
        assert!(
            !file
                .windows(plaintext.len())
                .any(|window| window == plaintext.as_bytes())
        );
    }
    let mut reopened = Vault::open(&database.0, secrets.clone()).unwrap();
    let snapshot = reopened.snapshot().unwrap();
    assert_eq!(snapshot.hosts[0].value.host, host("private-host-alias"));
    assert_eq!(
        snapshot.folder_path(snapshot.hosts[0].value.folder),
        placement.folder_path
    );
    assert_eq!(snapshot.hosts[0].value.tags.len(), 2);
    assert_eq!(snapshot.recent, [id]);
    assert_eq!(
        reopened.host_secret(id).unwrap().unwrap().as_slice(),
        b"synthetic password"
    );
    drop(reopened);

    let version = Connection::open(&database.0)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let absent = Arc::new(MemorySecretStore::default());
    assert!(matches!(
        Vault::open(&database.0, absent.clone()),
        Err(VaultError::MissingKey)
    ));
    assert!(absent.get(MASTER_KEY).unwrap().is_none());
    let wrong = Arc::new(MemorySecretStore::default());
    wrong.set(MASTER_KEY, &[0x42; 32]).unwrap();
    assert!(matches!(
        Vault::open(&database.0, wrong),
        Err(VaultError::Authentication)
    ));
}

#[test]
fn rejects_future_schema_versions() {
    let database = TestDatabase::new();
    let connection = Connection::open(&database.0).unwrap();
    connection
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(connection);
    let secrets = Arc::new(MemorySecretStore::default());
    assert!(matches!(
        Vault::open(&database.0, secrets.clone()),
        Err(VaultError::NewerSchema)
    ));
    assert!(secrets.get(MASTER_KEY).unwrap().is_none());
}

#[test]
fn hosts_folders_tags_snippets_and_known_keys_support_crud() {
    let secrets = Arc::new(MemorySecretStore::default());
    let mut vault = Vault::in_memory(secrets.clone()).unwrap();
    let root = vault
        .save_folder(
            None,
            &Folder {
                name: "Team".into(),
                parent: None,
            },
        )
        .unwrap();
    let child = vault
        .save_folder(
            None,
            &Folder {
                name: "Prod".into(),
                parent: Some(root),
            },
        )
        .unwrap();
    assert!(matches!(
        vault.save_folder(
            Some(root),
            &Folder {
                name: "Team".into(),
                parent: Some(child)
            }
        ),
        Err(VaultError::FolderCycle),
    ));
    let tag = vault.save_tag(None, "production").unwrap();
    let mut snippet = Snippet {
        name: "System status".into(),
        command: "uptime".into(),
    };
    let snippet_id = vault.save_snippet(None, &snippet).unwrap();
    let placement = HostPlacement {
        folder_path: vec!["Team".into(), "Prod".into()],
        tags: vec!["production".into()],
        startup_snippet: Some(snippet_id),
    };
    let id = vault
        .save_host(None, host("alpha"), &placement, password(b"original"))
        .unwrap();
    let previous: HostData =
        read_record(&vault.connection, &vault.cipher, Table::Hosts, id).unwrap();
    let previous_credential = previous.credential.unwrap();

    let mut updated_host = host("alpha-renamed");
    updated_host.address = "new.example.test".into();
    vault
        .save_host(
            Some(id),
            updated_host.clone(),
            &placement,
            password(b"replacement"),
        )
        .unwrap();
    assert_eq!(
        vault.host_secret(id).unwrap().unwrap().as_slice(),
        b"replacement"
    );
    assert!(secrets.get(&previous_credential).unwrap().is_none());
    assert!(matches!(
        vault.save_host(None, host("Alpha-Renamed"), &placement, SecretChange::Keep),
        Err(VaultError::DuplicateAlias)
    ));
    vault
        .save_folder(
            Some(child),
            &Folder {
                name: "Servers".into(),
                parent: Some(root),
            },
        )
        .unwrap();
    vault.save_tag(Some(tag), "servers").unwrap();
    snippet.command = "uname -s".into();
    vault.save_snippet(Some(snippet_id), &snippet).unwrap();

    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.hosts[0].value.host, updated_host);
    assert_eq!(snapshot.hosts[0].value.tags, [tag]);
    assert_eq!(snapshot.tag_names(&[tag]).collect::<Vec<_>>(), ["servers"]);
    assert_eq!(
        snapshot.folder_path(snapshot.hosts[0].value.folder),
        ["Team", "Servers"]
    );
    assert_eq!(snapshot.snippets[0].value, snippet);

    let mut key = KnownHostKey {
        address: "new.example.test".into(),
        port: 2222,
        algorithm: "ssh-ed25519".into(),
        fingerprint: "SHA256:fixture".into(),
    };
    let key_id = vault.save_known_host_key(None, &key).unwrap();
    assert!(matches!(
        vault.save_known_host_key(None, &key),
        Err(VaultError::DuplicateHostKey)
    ));
    key.fingerprint = "SHA256:replacement".into();
    vault.save_known_host_key(Some(key_id), &key).unwrap();
    assert_eq!(
        vault.known_host_keys().unwrap(),
        [Saved {
            id: key_id,
            value: key
        }]
    );
    vault.delete_known_host_key(key_id).unwrap();
    assert!(vault.known_host_keys().unwrap().is_empty());

    vault.delete_snippet(snippet_id).unwrap();
    vault.delete_tag(tag).unwrap();
    vault.delete_folder(root).unwrap();
    let snapshot = vault.snapshot().unwrap();
    assert!(snapshot.folders.is_empty());
    assert!(snapshot.tags.is_empty());
    assert!(snapshot.snippets.is_empty());
    let saved = &snapshot.hosts[0].value;
    assert_eq!(saved.folder, None);
    assert!(saved.tags.is_empty());
    assert_eq!(saved.startup_snippet, None);
    let record: HostData = read_record(&vault.connection, &vault.cipher, Table::Hosts, id).unwrap();
    vault.delete_host(id).unwrap();
    assert!(secrets.get(&record.credential.unwrap()).unwrap().is_none());
    assert!(vault.snapshot().unwrap().hosts.is_empty());
}

#[derive(Default)]
struct FailingStore {
    memory: MemorySecretStore,
    fail_write: AtomicBool,
    fail_remove: AtomicBool,
}

impl SecretStore for FailingStore {
    fn get(&self, name: &str) -> std::result::Result<Option<Secret>, SecretStoreError> {
        self.memory.get(name)
    }

    fn set(&self, name: &str, secret: &[u8]) -> std::result::Result<(), SecretStoreError> {
        if self.fail_write.load(Ordering::Relaxed) {
            return Err(SecretStoreError);
        }
        self.memory.set(name, secret)
    }

    fn remove(&self, name: &str) -> std::result::Result<(), SecretStoreError> {
        if self.fail_remove.load(Ordering::Relaxed) {
            return Err(SecretStoreError);
        }
        self.memory.remove(name)
    }
}

#[test]
fn failed_credential_save_rolls_back_host_folder_and_tag_changes() {
    let secrets = Arc::new(FailingStore::default());
    let mut vault = Vault::in_memory(secrets.clone()).unwrap();
    let placement = HostPlacement::default();
    let id = vault
        .save_host(
            None,
            host("original"),
            &placement,
            password(b"previous password"),
        )
        .unwrap();
    secrets.fail_write.store(true, Ordering::Relaxed);
    let placement = HostPlacement {
        folder_path: vec!["New folder".into()],
        tags: vec!["new tag".into()],
        startup_snippet: None,
    };
    assert!(matches!(
        vault.save_host(
            Some(id),
            host("failed rename"),
            &placement,
            password(b"new password")
        ),
        Err(VaultError::Keyring(_))
    ));
    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.hosts[0].value.host.alias, "original");
    assert!(snapshot.folders.is_empty());
    assert!(snapshot.tags.is_empty());
    assert_eq!(
        vault.host_secret(id).unwrap().unwrap().as_slice(),
        b"previous password"
    );
}

#[test]
fn retired_credentials_are_retried_after_reopen() {
    let database = TestDatabase::new();
    let secrets = Arc::new(FailingStore::default());
    let mut vault = Vault::open(&database.0, secrets.clone()).unwrap();
    let id = vault
        .save_host(
            None,
            host("delete"),
            &HostPlacement::default(),
            password(b"credential"),
        )
        .unwrap();
    let record: HostData = read_record(&vault.connection, &vault.cipher, Table::Hosts, id).unwrap();
    let name = record.credential.unwrap();
    secrets.fail_remove.store(true, Ordering::Relaxed);
    vault.delete_host(id).unwrap();
    assert!(secrets.get(&name).unwrap().is_some());
    drop(vault);

    secrets.fail_remove.store(false, Ordering::Relaxed);
    let mut reopened = Vault::open(&database.0, secrets.clone()).unwrap();
    assert!(reopened.snapshot().unwrap().hosts.is_empty());
    assert!(secrets.get(&name).unwrap().is_none());
}

#[test]
fn replacing_a_key_file_retires_its_old_passphrase() {
    let secrets = Arc::new(MemorySecretStore::default());
    let mut vault = Vault::in_memory(secrets.clone()).unwrap();
    let mut host = host("key-host");
    host.auth = AuthMethod::Key;
    host.identity_files = vec!["original-key".into()];
    let placement = HostPlacement::default();
    let id = vault
        .save_host(
            None,
            host.clone(),
            &placement,
            password(b"previous passphrase"),
        )
        .unwrap();
    let previous: HostData =
        read_record(&vault.connection, &vault.cipher, Table::Hosts, id).unwrap();
    vault
        .save_host(Some(id), host.clone(), &placement, SecretChange::Keep)
        .unwrap();
    assert!(vault.host_secret(id).unwrap().is_some());
    host.identity_files = vec!["different-key".into()];
    vault
        .save_host(Some(id), host, &placement, SecretChange::Keep)
        .unwrap();
    assert!(vault.host_secret(id).unwrap().is_none());
    assert!(
        secrets
            .get(&previous.credential.unwrap())
            .unwrap()
            .is_none()
    );
}
