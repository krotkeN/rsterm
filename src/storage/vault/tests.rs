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
        ..HostPlacement::default()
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
        tags: vec!["ops".into()],
        description: "Show server uptime".into(),
    };
    let snippet_id = vault.save_snippet(None, &snippet).unwrap();
    let placement = HostPlacement {
        folder_path: vec!["Team".into(), "Prod".into()],
        tags: vec!["production".into()],
        startup_snippet: Some(snippet_id),
        ..HostPlacement::default()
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

#[test]
fn port_forwards_crud_and_host_delete_cascade() {
    use crate::domain::forward::{Destination, ForwardKind, ForwardRule};
    use std::net::{IpAddr, Ipv4Addr};

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    let mut vault = Vault::open(&file.0, secrets).unwrap();
    let host_id = vault
        .save_host(
            None,
            host("db-bastion"),
            &HostPlacement::default(),
            SecretChange::Keep,
        )
        .unwrap();

    let mut local = ForwardRule {
        name: "Postgres".into(),
        host: Some(host_id),
        kind: ForwardKind::Local,
        bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        bind_port: 15432,
        destination: Some(Destination {
            host: "127.0.0.1".into(),
            port: 5432,
        }),
    };
    let local_id = vault.save_forward(None, &local).unwrap();
    let socks = ForwardRule {
        name: "Global SOCKS".into(),
        host: None,
        kind: ForwardKind::Dynamic,
        bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        bind_port: 1080,
        destination: None,
    };
    let socks_id = vault.save_forward(None, &socks).unwrap();

    // Rejects invalid rule (empty name).
    assert!(vault.save_forward(None, &ForwardRule::default()).is_err());

    local.bind_port = 25432;
    vault.save_forward(Some(local_id), &local).unwrap();
    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.forwards.len(), 2);
    assert_eq!(snapshot.forwards[0].value.bind_port, 25432);

    // Deleting the host removes scoped forwards but preserves unscoped global forwards.
    vault.delete_host(host_id).unwrap();
    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.forwards.len(), 1);
    assert_eq!(snapshot.forwards[0].id, socks_id);

    vault.delete_forward(socks_id).unwrap();
    assert!(vault.snapshot().unwrap().forwards.is_empty());
}

#[test]
fn clear_host_secret_retires_credential_without_altering_host() {
    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
    let placement = HostPlacement {
        folder_path: vec!["Ops".into()],
        tags: vec!["prod".into()],
        startup_snippet: None,
        ..HostPlacement::default()
    };
    let id = vault
        .save_host(None, host("edge"), &placement, password(b"top-secret"))
        .unwrap();
    assert!(vault.snapshot().unwrap().hosts[0].value.has_secret);
    assert_eq!(
        vault.host_secret(id).unwrap().unwrap().as_slice(),
        b"top-secret"
    );

    vault.clear_host_secret(id).unwrap();
    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.hosts.len(), 1);
    assert!(!snapshot.hosts[0].value.has_secret);
    assert_eq!(snapshot.hosts[0].value.host.alias, "edge");
    assert_eq!(
        snapshot.folder_path(snapshot.hosts[0].value.folder),
        ["Ops"]
    );
    assert!(vault.host_secret(id).unwrap().is_none());
}

#[test]
fn snippets_persist_tags_and_description_across_reopen() {
    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    let snippet_id = {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        vault
            .save_snippet(
                None,
                &Snippet {
                    name: "Tail syslog".into(),
                    command: "journalctl -f -n 50".into(),
                    tags: vec!["ops".into(), "logs".into()],
                    description: "Follow recent system journal entries".into(),
                },
            )
            .unwrap()
    };
    let mut vault = Vault::open(&file.0, secrets).unwrap();
    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.snippets.len(), 1);
    assert_eq!(snapshot.snippets[0].id, snippet_id);
    assert_eq!(snapshot.snippets[0].value.tags, ["ops", "logs"]);
    assert_eq!(
        snapshot.snippets[0].value.description,
        "Follow recent system journal entries"
    );
}

#[test]
fn window_state_persists_across_reopen_and_rejects_invalid_bounds() {
    use crate::domain::window::{Rect, WindowMode, WindowState};

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    let saved = WindowState {
        mode: WindowMode::Maximized,
        bounds: Rect {
            x: 120.0,
            y: 60.0,
            width: 1440.0,
            height: 900.0,
        },
    };
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        assert_eq!(vault.window_state().unwrap(), None);

        let tiny = WindowState {
            mode: WindowMode::Windowed,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 80.0,
            },
        };
        assert!(matches!(
            vault.save_window_state(&tiny),
            Err(VaultError::Invalid(_))
        ));

        vault
            .save_window_state(&WindowState {
                mode: WindowMode::Windowed,
                ..saved
            })
            .unwrap();
        vault.save_window_state(&saved).unwrap();
    }
    let vault = Vault::open(&file.0, secrets).unwrap();
    assert_eq!(vault.window_state().unwrap(), Some(saved));
}

#[test]
fn terminal_font_size_persists_across_reopen_and_clamps_out_of_range() {
    use crate::domain::window::{MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE};

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        assert_eq!(vault.terminal_font_size().unwrap(), None);
        assert!(matches!(
            vault.save_terminal_font_size(f32::NAN),
            Err(VaultError::Invalid(_))
        ));

        vault.save_terminal_font_size(40.0).unwrap();
        assert_eq!(
            vault.terminal_font_size().unwrap(),
            Some(MAX_TERMINAL_FONT_SIZE)
        );

        vault.save_terminal_font_size(4.0).unwrap();
        assert_eq!(
            vault.terminal_font_size().unwrap(),
            Some(MIN_TERMINAL_FONT_SIZE)
        );

        vault.save_terminal_font_size(15.0).unwrap();
    }
    let vault = Vault::open(&file.0, secrets).unwrap();
    assert_eq!(vault.terminal_font_size().unwrap(), Some(15.0));
}

#[test]
fn app_settings_migrates_legacy_font_size_and_persists_across_reopen() {
    use crate::domain::settings::{
        AppSettings, AppThemePreference, CtrlDBehavior, Osc52Mode, SftpDockSide, SidebarModules,
        SidebarSection, TerminalColorScheme, TerminalCursorStyle, ToolbarVisibility,
        WorkspaceLayoutSettings,
    };

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        // Pre-Pass-1 vault only had standalone terminal_font_size saved.
        vault.save_terminal_font_size(16.0).unwrap();
        let migrated = vault.app_settings().unwrap();
        assert_eq!(migrated.font_size, 16.0);
        assert_eq!(migrated.theme, AppThemePreference::Dark);

        let updated = AppSettings {
            theme: AppThemePreference::Light,
            terminal_color_scheme: TerminalColorScheme::RstermDark,
            font_size: 14.0,
            cursor_style: TerminalCursorStyle::Beam,
            cursor_blink: true,
            scrollback_lines: 25_000,
            copy_on_select: true,
            right_click_paste: false,
            ctrl_d_behavior: CtrlDBehavior::SendShellEof,
            keepalive_seconds: 45,
            default_ssh_port: 2222,
            sftp_show_hidden: true,
            confirm_close_active_tab: true,
            osc52_clipboard: Osc52Mode::AllowWrite,
            osc7_follow_sftp: false,
            visual_bell: false,
            audible_bell: true,
            sidebar_width: Some(312.0),
            sidebar_open: false,
            sftp_pane_size: Some(440.0),
            sftp_open: false,
            workspace: WorkspaceLayoutSettings {
                show_status_bar: false,
                show_pane_header: false,
                sftp_dock: SftpDockSide::Bottom,
                active_sidebar_view: SidebarSection::Forwards,
                toolbar: ToolbarVisibility {
                    show_split_buttons: false,
                    show_sftp_toggle: true,
                    show_snippets_button: false,
                    show_theme_toggle: false,
                    show_status_tunnels_pill: false,
                },
                sidebar_modules: SidebarModules {
                    show_keychain: false,
                    show_snippets: false,
                    show_forwards: true,
                },
            },
            ..AppSettings::default()
        };
        vault.save_app_settings(&updated).unwrap();
    }
    let vault = Vault::open(&file.0, secrets).unwrap();
    let loaded = vault.app_settings().unwrap();
    assert_eq!(loaded.theme, AppThemePreference::Light);
    assert_eq!(
        loaded.terminal_color_scheme,
        TerminalColorScheme::RstermDark
    );
    assert_eq!(loaded.font_size, 14.0);
    assert_eq!(loaded.cursor_style, TerminalCursorStyle::Beam);
    assert!(loaded.cursor_blink);
    assert_eq!(loaded.scrollback_lines, 25_000);
    assert!(loaded.copy_on_select);
    assert!(!loaded.right_click_paste);
    assert_eq!(loaded.ctrl_d_behavior, CtrlDBehavior::SendShellEof);
    assert_eq!(loaded.keepalive_seconds, 45);
    assert_eq!(loaded.default_ssh_port, 2222);
    assert!(loaded.sftp_show_hidden);
    assert!(loaded.confirm_close_active_tab);
    assert_eq!(loaded.osc52_clipboard, Osc52Mode::AllowWrite);
    assert!(!loaded.osc7_follow_sftp);
    assert!(!loaded.visual_bell);
    assert_eq!(vault.terminal_font_size().unwrap(), Some(14.0));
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
        ..HostPlacement::default()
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

#[test]
fn host_overrides_migrate_from_v3_and_persist_across_reopen() {
    use crate::domain::host::HostOverrides;

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());

    // Simulate a pre-Migration #4 (schema v3) database containing an existing saved host
    // without the `overrides` column, then reopen via `Vault::open` to exercise Migration #4.
    let existing_id = {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let id = vault
            .save_host(
                None,
                host("legacy-prod"),
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        vault
            .connection
            .execute_batch(
                "DROP TABLE sync_meta;
                 DROP TABLE sync_tombstones;
                 ALTER TABLE port_forwards DROP COLUMN updated_at_ms;
                 ALTER TABLE port_forwards DROP COLUMN sync_id;
                 ALTER TABLE snippets DROP COLUMN updated_at_ms;
                 ALTER TABLE snippets DROP COLUMN sync_id;
                 ALTER TABLE hosts DROP COLUMN updated_at_ms;
                 ALTER TABLE hosts DROP COLUMN sync_id;
                 DROP TABLE folder_defaults;
                 ALTER TABLE hosts DROP COLUMN startup_command;
                 ALTER TABLE hosts DROP COLUMN forward_agent;
                 ALTER TABLE hosts DROP COLUMN jump_host_id;
                 ALTER TABLE hosts DROP COLUMN pinned;
                 ALTER TABLE hosts DROP COLUMN last_connected_at_ms;
                 ALTER TABLE hosts DROP COLUMN overrides;
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        id
    };

    // Reopening applies Migration #4 cleanly and preserves the pre-existing host with empty overrides.
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let snapshot = vault.snapshot().unwrap();
        assert_eq!(snapshot.hosts.len(), 1);
        assert_eq!(snapshot.hosts[0].id, existing_id);
        assert!(snapshot.hosts[0].value.host.overrides.is_empty());

        // Save per-host overrides (theme, font, size, accent badge).
        let mut updated = snapshot.hosts[0].value.host.clone();
        updated.overrides = HostOverrides {
            terminal_font_family: Some("Fira Code".into()),
            terminal_font_size: Some(15.0),
            terminal_theme: Some("tokyo-night".into()),
            accent_color: Some(0xef4444),
        };
        vault
            .save_host(
                Some(existing_id),
                updated,
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
    }

    // Reopen and verify encrypted overrides round-trip exactly, then clear them back to empty.
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let snapshot = vault.snapshot().unwrap();
        let loaded = &snapshot.hosts[0].value.host;
        assert_eq!(
            loaded.overrides,
            HostOverrides {
                terminal_font_family: Some("Fira Code".into()),
                terminal_font_size: Some(15.0),
                terminal_theme: Some("tokyo-night".into()),
                accent_color: Some(0xef4444),
            }
        );

        // Verify raw SQLite column is encrypted (does not contain plaintext theme/font).
        let raw_blob: Vec<u8> = vault
            .connection
            .query_row(
                "SELECT overrides FROM hosts WHERE id = ?1",
                [existing_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!String::from_utf8_lossy(&raw_blob).contains("tokyo-night"));
        assert!(!String::from_utf8_lossy(&raw_blob).contains("Fira Code"));

        let mut cleared = loaded.clone();
        cleared.overrides = HostOverrides::default();
        vault
            .save_host(
                Some(existing_id),
                cleared,
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        let cleared_blob: Option<Vec<u8>> = vault
            .connection
            .query_row(
                "SELECT overrides FROM hosts WHERE id = ?1",
                [existing_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(cleared_blob.is_none());
    }
}

#[test]
fn migrates_hosts_table_for_last_connected_and_pinned_and_persists_last_view() {
    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());

    // Simulate a pre-Pass-11 schema v4 database without `last_connected_at_ms` or `pinned`.
    let existing_id = {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let id = vault
            .save_host(
                None,
                host("legacy-dashboard-host"),
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        vault
            .connection
            .execute_batch(
                "DROP TABLE sync_meta;
                 DROP TABLE sync_tombstones;
                 ALTER TABLE port_forwards DROP COLUMN updated_at_ms;
                 ALTER TABLE port_forwards DROP COLUMN sync_id;
                 ALTER TABLE snippets DROP COLUMN updated_at_ms;
                 ALTER TABLE snippets DROP COLUMN sync_id;
                 ALTER TABLE hosts DROP COLUMN updated_at_ms;
                 ALTER TABLE hosts DROP COLUMN sync_id;
                 DROP TABLE folder_defaults;
                 ALTER TABLE hosts DROP COLUMN startup_command;
                 ALTER TABLE hosts DROP COLUMN forward_agent;
                 ALTER TABLE hosts DROP COLUMN jump_host_id;
                 ALTER TABLE hosts DROP COLUMN pinned;
                 ALTER TABLE hosts DROP COLUMN last_connected_at_ms;
                 PRAGMA user_version = 4;",
            )
            .unwrap();
        id
    };

    // Reopening applies Migration #5 cleanly, defaulting existing hosts to unpinned and never connected.
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let snapshot = vault.snapshot().unwrap();
        assert_eq!(snapshot.hosts.len(), 1);
        assert_eq!(snapshot.hosts[0].id, existing_id);
        assert_eq!(snapshot.hosts[0].value.last_connected_at_ms, None);
        assert!(!snapshot.hosts[0].value.pinned);

        vault
            .mark_host_connected(existing_id, 1_760_000_123_456)
            .unwrap();
        vault.set_host_pinned(existing_id, true).unwrap();
        vault.save_last_active_view_hosts_page(false).unwrap();
    }

    // Reopen and verify all three persisted cleanly across restart.
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let snapshot = vault.snapshot().unwrap();
        assert_eq!(
            snapshot.hosts[0].value.last_connected_at_ms,
            Some(1_760_000_123_456)
        );
        assert!(snapshot.hosts[0].value.pinned);
        assert_eq!(snapshot.recent, [existing_id]);
        assert_eq!(vault.last_active_view_hosts_page().unwrap(), Some(false));

        vault.set_host_pinned(existing_id, false).unwrap();
        let updated = vault.snapshot().unwrap();
        assert!(!updated.hosts[0].value.pinned);
    }
}

#[test]
fn migrates_v5_to_v6_preserving_hosts_overrides_pins_and_encrypts_folder_defaults_and_startup_cmd()
{
    use crate::domain::{folder::FolderDefaults, host::HostOverrides};

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());

    let (folder_id, bastion_id, app_id) = {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let mut bastion = host("bastion-v5");
        bastion.overrides.accent_color = Some(0x3b82f6);
        let bastion_id = vault
            .save_host(None, bastion, &HostPlacement::default(), SecretChange::Keep)
            .unwrap();
        vault.set_host_pinned(bastion_id, true).unwrap();
        let app_id = vault
            .save_host(
                None,
                host("app-v5"),
                &HostPlacement {
                    folder_path: vec!["Prod".into()],
                    ..HostPlacement::default()
                },
                SecretChange::Keep,
            )
            .unwrap();
        let folder_id = vault.snapshot().unwrap().folders[0].id;
        vault
            .connection
            .execute_batch(
                "DROP TABLE sync_meta;
                 DROP TABLE sync_tombstones;
                 ALTER TABLE port_forwards DROP COLUMN updated_at_ms;
                 ALTER TABLE port_forwards DROP COLUMN sync_id;
                 ALTER TABLE snippets DROP COLUMN updated_at_ms;
                 ALTER TABLE snippets DROP COLUMN sync_id;
                 ALTER TABLE hosts DROP COLUMN updated_at_ms;
                 ALTER TABLE hosts DROP COLUMN sync_id;
                 DROP TABLE folder_defaults;
                 ALTER TABLE hosts DROP COLUMN startup_command;
                 ALTER TABLE hosts DROP COLUMN forward_agent;
                 ALTER TABLE hosts DROP COLUMN jump_host_id;
                 PRAGMA user_version = 5;",
            )
            .unwrap();
        (folder_id, bastion_id, app_id)
    };

    // Reopen runs Migration #6 cleanly without losing overrides or pins.
    {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let snapshot = vault.snapshot().unwrap();
        let bastion = snapshot.hosts.iter().find(|h| h.id == bastion_id).unwrap();
        assert!(bastion.value.pinned);
        assert_eq!(bastion.value.host.overrides.accent_color, Some(0x3b82f6));
        assert_eq!(bastion.value.jump_host_id, None);
        assert_eq!(bastion.value.startup_command, None);

        // Save folder defaults and host jump/agent/startup_command.
        vault
            .save_folder_defaults(
                folder_id,
                &FolderDefaults {
                    default_username: Some("prod-ops".into()),
                    default_port: Some(2222),
                    default_auth: Some(AuthMethod::Agent),
                    default_jump_host_id: Some(bastion_id.to_string()),
                    default_forward_agent: Some(true),
                    default_startup_command: Some("tmux new-session -A -s prod".into()),
                    default_overrides: HostOverrides {
                        accent_color: Some(0xef4444),
                        ..HostOverrides::default()
                    },
                },
            )
            .unwrap();

        let mut app = snapshot
            .hosts
            .iter()
            .find(|h| h.id == app_id)
            .unwrap()
            .value
            .host
            .clone();
        app.forward_agent = true;
        vault
            .save_host(
                Some(app_id),
                app,
                &HostPlacement {
                    folder_path: vec!["Prod".into()],
                    jump_host_id: Some(bastion_id.to_string()),
                    startup_command: Some("cd /srv/app && exec bash".into()),
                    ..HostPlacement::default()
                },
                SecretChange::Keep,
            )
            .unwrap();
    }

    // Verify encrypted blobs on disk contain no plaintext secrets/commands and round-trip cleanly.
    let raw_db = std::fs::read(&file.0).unwrap();
    for plaintext in ["prod-ops", "tmux new-session -A -s prod", "cd /srv/app"] {
        assert!(
            !raw_db
                .windows(plaintext.len())
                .any(|w| w == plaintext.as_bytes()),
            "expected encrypted storage for {plaintext:?}"
        );
    }

    let mut reopened = Vault::open(&file.0, secrets).unwrap();
    let snapshot = reopened.snapshot().unwrap();
    let defaults = snapshot.folder_defaults.get(&folder_id).unwrap();
    assert_eq!(defaults.default_username.as_deref(), Some("prod-ops"));
    assert_eq!(defaults.default_port, Some(2222));
    let app = snapshot.hosts.iter().find(|h| h.id == app_id).unwrap();
    assert_eq!(app.value.jump_host_id, Some(bastion_id.to_string()));
    assert!(app.value.forward_agent);
    assert_eq!(
        app.value.startup_command.as_deref(),
        Some("cd /srv/app && exec bash")
    );
    let chain = snapshot.jump_chain(app_id).unwrap();
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].record_id, Some(bastion_id));
    assert_eq!(chain[1].record_id, Some(app_id));
}

#[test]
fn migrates_v6_to_v7_preserving_all_data_and_initializing_sync_metadata_and_tombstones() {
    use std::net::Ipv4Addr;

    use crate::domain::{
        folder::FolderDefaults,
        forward::{Destination, ForwardKind, ForwardRule},
        snippet::Snippet,
    };

    let file = TestDatabase::new();
    let secrets = Arc::new(MemorySecretStore::default());

    let (folder_id, host_id, snippet_id, forward_id) = {
        let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
        let host_id = vault
            .save_host(
                None,
                host("legacy-v6-host"),
                &HostPlacement {
                    folder_path: vec!["Ops".into()],
                    ..HostPlacement::default()
                },
                SecretChange::Keep,
            )
            .unwrap();
        let folder_id = vault.snapshot().unwrap().folders[0].id;
        vault
            .save_folder_defaults(
                folder_id,
                &FolderDefaults {
                    default_username: Some("ops".into()),
                    ..FolderDefaults::default()
                },
            )
            .unwrap();
        let snippet_id = vault
            .save_snippet(
                None,
                &Snippet {
                    name: "Uptime".into(),
                    command: "uptime".into(),
                    ..Snippet::default()
                },
            )
            .unwrap();
        let forward_id = vault
            .save_forward(
                None,
                &ForwardRule {
                    name: "Admin".into(),
                    host: Some(host_id),
                    kind: ForwardKind::Local,
                    bind_ip: Ipv4Addr::LOCALHOST.into(),
                    bind_port: 8080,
                    destination: Some(Destination {
                        host: "127.0.0.1".into(),
                        port: 80,
                    }),
                },
            )
            .unwrap();

        // Downgrade DB back to exact schema v6
        vault
            .connection
            .execute_batch(
                "DROP TABLE sync_meta;
                 DROP TABLE sync_tombstones;
                 ALTER TABLE folder_defaults DROP COLUMN updated_at_ms;
                 ALTER TABLE port_forwards DROP COLUMN updated_at_ms;
                 ALTER TABLE port_forwards DROP COLUMN sync_id;
                 ALTER TABLE snippets DROP COLUMN updated_at_ms;
                 ALTER TABLE snippets DROP COLUMN sync_id;
                 ALTER TABLE hosts DROP COLUMN updated_at_ms;
                 ALTER TABLE hosts DROP COLUMN sync_id;
                 PRAGMA user_version = 6;",
            )
            .unwrap();
        (folder_id, host_id, snippet_id, forward_id)
    };

    // Reopening runs Migration #7, backfilling sync_id + updated_at_ms + device_id cleanly
    let mut vault = Vault::open(&file.0, secrets.clone()).unwrap();
    let version: i64 = vault
        .connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 7);

    let snapshot = vault.snapshot().unwrap();
    assert_eq!(snapshot.hosts.len(), 1);
    assert_eq!(snapshot.hosts[0].id, host_id);
    assert_eq!(snapshot.snippets.len(), 1);
    assert_eq!(snapshot.forwards.len(), 1);
    assert_eq!(
        snapshot
            .folder_defaults
            .get(&folder_id)
            .unwrap()
            .default_username
            .as_deref(),
        Some("ops")
    );

    let meta = vault.sync_metadata().unwrap();
    assert_eq!(meta.device_id.len(), 36);
    assert_eq!(meta.remote_etag, None);
    assert_eq!(meta.last_synced_at_ms, None);

    // Verify updated_at_ms backfilled > 0 on all 4 syncable tables
    for query in [
        "SELECT updated_at_ms FROM hosts",
        "SELECT updated_at_ms FROM folder_defaults",
        "SELECT updated_at_ms FROM snippets",
        "SELECT updated_at_ms FROM port_forwards",
    ] {
        let ts: i64 = vault
            .connection
            .query_row(query, [], |row| row.get(0))
            .unwrap();
        assert!(ts > 0, "{query} should have backfilled updated_at_ms > 0");
    }

    // Deleting entities records tombstones atomically
    vault.delete_snippet(snippet_id).unwrap();
    vault.delete_forward(forward_id).unwrap();
    vault
        .save_folder_defaults(folder_id, &FolderDefaults::default())
        .unwrap();
    vault.delete_host(host_id).unwrap();

    let tombstones = vault.sync_tombstones().unwrap();
    assert_eq!(tombstones.len(), 4);
    let types: HashSet<&str> = tombstones.iter().map(|(t, _, _)| t.as_str()).collect();
    assert!(types.contains(ENTITY_TYPE_HOST));
    assert!(types.contains(ENTITY_TYPE_FOLDER_DEFAULT));
    assert!(types.contains(ENTITY_TYPE_SNIPPET));
    assert!(types.contains(ENTITY_TYPE_PORT_FORWARD));

    // Re-saving folder defaults clears its matching tombstone
    vault
        .save_folder_defaults(
            folder_id,
            &FolderDefaults {
                default_username: Some("recreated".into()),
                ..FolderDefaults::default()
            },
        )
        .unwrap();
    let tombstones_after = vault.sync_tombstones().unwrap();
    assert!(
        !tombstones_after
            .iter()
            .any(|(t, _, _)| t == ENTITY_TYPE_FOLDER_DEFAULT)
    );
}
