use std::{collections::HashMap, sync::Arc};

use rsterm::storage::keyring::{Secret, SecretStore, SecretStoreError};
use serde_json::Value;
use zeroize::Zeroizing;

use super::*;

#[derive(Default)]
struct TestSecrets(Mutex<HashMap<String, Secret>>);

impl SecretStore for TestSecrets {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
        self.0
            .lock()
            .unwrap()
            .insert(name.to_owned(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}

fn take(bytes: RstermBytes) -> String {
    if bytes.ptr.is_null() {
        return String::new();
    }
    unsafe {
        let value = str::from_utf8(slice::from_raw_parts(bytes.ptr, bytes.len))
            .unwrap()
            .to_owned();
        rsterm_bytes_free(bytes);
        value
    }
}

#[test]
fn dashboard_returns_only_display_data_and_round_trips_pins() {
    let vault = Vault::in_memory(Arc::new(TestSecrets::default())).unwrap();
    let handle: *mut RstermVaultHandle = Box::into_raw(Box::new(Mutex::new(VaultState {
        vault,
        allow_demo_seed: true,
        path: None,
    })))
    .cast();
    unsafe {
        assert_eq!(rsterm_vault_get_theme_mode(handle), 0);
        assert!(rsterm_vault_seed_demo_hosts(handle));
        assert!(!rsterm_vault_seed_demo_hosts(handle));
        let list =
            || serde_json::from_str::<Value>(&take(rsterm_vault_list_hosts_json(handle))).unwrap();
        let data = list();
        assert!(!data["canSeedDemoHosts"].as_bool().unwrap());
        assert_eq!(data["folders"].as_array().unwrap().len(), 3);
        let hosts = data["hosts"].as_array().unwrap();
        assert_eq!(hosts.len(), 12);
        let node = hosts
            .iter()
            .find(|host| host["alias"] == "Container node")
            .unwrap();
        assert_eq!(node["jumpHostLabel"], "Edge relay");
        assert_eq!(node["authBadge"], "SSH key");
        assert!(!node["tags"].as_array().unwrap().is_empty());
        assert!(node.get("identityFiles").is_none());
        assert!(node.get("hasSecret").is_none());
        let id = node["id"].as_str().unwrap();
        assert!(rsterm_vault_toggle_pin(handle, id.as_ptr(), id.len(), true));
        let data = list();
        let pinned = data["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|host| host["id"] == id)
            .unwrap();
        assert_eq!(pinned["pinned"], true);
        assert!(pinned["pinnedAtMs"].as_i64().unwrap() > 0);
        assert!(rsterm_vault_toggle_pin(
            handle,
            id.as_ptr(),
            id.len(),
            false
        ));
        let data = list();
        assert!(
            data["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|host| host["id"] == id)
                .unwrap()["pinnedAtMs"]
                .is_null()
        );
        rsterm_vault_close(handle);
    }
}

#[test]
fn errors_are_thread_local_and_cleared_on_success() {
    let invalid = &[0xff];
    assert!(unsafe { rsterm_vault_open(invalid.as_ptr(), invalid.len()) }.is_null());
    assert!(take(rsterm_last_error()).contains("utf-8"));
    std::thread::spawn(|| {
        assert!(take(rsterm_last_error()).is_empty());
        let bytes = unsafe { rsterm_vault_list_hosts_json(ptr::null_mut()) };
        assert!(bytes.ptr.is_null());
        assert_eq!(take(rsterm_last_error()), "The vault handle is null.");
    })
    .join()
    .unwrap();
    assert!(take(rsterm_last_error()).contains("utf-8"));
    unsafe { rsterm_vault_close(ptr::null_mut()) };
    assert!(take(rsterm_last_error()).is_empty());
}

#[test]
fn vault_crud_folder_inheritance_snippets_forwards_and_settings_round_trip() {
    use crate::vault_crud::*;

    let vault = Vault::in_memory(Arc::new(TestSecrets::default())).unwrap();
    let handle: *mut RstermVaultHandle = Box::into_raw(Box::new(Mutex::new(VaultState {
        vault,
        allow_demo_seed: true,
        path: None,
    })))
    .cast();

    unsafe {
        // 1. Create bastion and target hosts with a folder + tags + password secret (never leaked).
        let bastion_req = serde_json::json!({
            "alias": "Bastion",
            "address": "bastion.lan",
            "user": "ops",
            "port": 22,
            "auth": "password",
            "folderPath": ["Prod"],
            "tags": ["edge"],
            "secretAction": "set",
            "secretValue": "super-secret-password"
        })
        .to_string();
        let bastion_res: Value = serde_json::from_str(&take(rsterm_vault_save_host_json(
            handle,
            bastion_req.as_ptr(),
            bastion_req.len(),
        )))
        .unwrap();
        let bastion_id = bastion_res["id"].as_str().unwrap().to_owned();

        let host_detail_json = take(rsterm_vault_get_host_json(
            handle,
            bastion_id.as_ptr(),
            bastion_id.len(),
        ));
        assert!(!host_detail_json.contains("super-secret-password"));
        let host_detail: Value = serde_json::from_str(&host_detail_json).unwrap();
        assert_eq!(host_detail["hasSecret"], true);
        assert_eq!(host_detail["alias"], "Bastion");

        // 2. Folder defaults + effective host inheritance + cycle guard.
        let folders: Value =
            serde_json::from_str(&take(rsterm_vault_list_folder_defaults_json(handle))).unwrap();
        let prod_id = folders[0]["folderId"].as_i64().unwrap();
        let defaults_json = serde_json::json!({
            "defaultUsername": "deploy",
            "defaultPort": 2222,
            "defaultAuth": "key",
            "defaultJumpHostId": bastion_id,
            "defaultStartupCommand": "tmux new -A -s ops"
        })
        .to_string();
        assert!(rsterm_vault_save_folder_defaults_json(
            handle,
            prod_id,
            defaults_json.as_ptr(),
            defaults_json.len(),
        ));

        let resolve_req = serde_json::json!({
            "hostId": bastion_id,
            "folderPath": ["Prod"],
            "candidateJumpHostId": bastion_id
        })
        .to_string();
        let resolved: Value =
            serde_json::from_str(&take(rsterm_vault_resolve_effective_host_json(
                handle,
                resolve_req.as_ptr(),
                resolve_req.len(),
            )))
            .unwrap();
        assert!(resolved["jumpCycleError"].as_str().is_some());
        assert!(
            resolved["disallowedJumpHostIds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == bastion_id.as_str())
        );
        assert!(
            resolved["hints"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["field"] == "username" && h["value"] == "deploy")
        );

        // 3. Duplicate & delete host.
        let dup_res: Value = serde_json::from_str(&take(rsterm_vault_duplicate_host(
            handle,
            bastion_id.as_ptr(),
            bastion_id.len(),
        )))
        .unwrap();
        let dup_id = dup_res["id"].as_str().unwrap().to_owned();
        assert_ne!(dup_id, bastion_id);
        assert!(rsterm_vault_delete_host(
            handle,
            dup_id.as_ptr(),
            dup_id.len()
        ));

        // 4. Snippets + parameterized variable parsing & rendering.
        let snippet_req = serde_json::json!({
            "name": "Restart service",
            "command": "sudo systemctl restart {{service:nginx}} && journalctl -u {{service}} -n {{lines:50}}",
            "tags": ["ops"],
            "description": "Restart and tail logs"
        })
        .to_string();
        let snippet_res: Value = serde_json::from_str(&take(rsterm_vault_save_snippet_json(
            handle,
            snippet_req.as_ptr(),
            snippet_req.len(),
        )))
        .unwrap();
        let snippet_id = snippet_res["id"].as_i64().unwrap();
        let tpl = "systemctl restart {{service:nginx}} -n {{lines}}";
        let vars: Value = serde_json::from_str(&take(rsterm_snippet_parse_variables_json(
            tpl.as_ptr(),
            tpl.len(),
        )))
        .unwrap();
        assert_eq!(vars.as_array().unwrap().len(), 2);
        assert_eq!(vars[0]["name"], "service");
        assert_eq!(vars[0]["default"], "nginx");
        let render_req = serde_json::json!({
            "template": tpl,
            "values": { "service": "caddy", "lines": "25" }
        })
        .to_string();
        let rendered: Value = serde_json::from_str(&take(rsterm_snippet_render_template_json(
            render_req.as_ptr(),
            render_req.len(),
        )))
        .unwrap();
        assert_eq!(rendered["rendered"], "systemctl restart caddy -n 25");
        assert!(rsterm_vault_delete_snippet(handle, snippet_id));

        // 5. Port forwards & known hosts.
        let fwd_req = serde_json::json!({
            "name": "Postgres tunnel",
            "hostId": bastion_id,
            "kind": "local",
            "bindIp": "127.0.0.1",
            "bindPort": 15432,
            "destinationHost": "127.0.0.1",
            "destinationPort": 5432
        })
        .to_string();
        let fwd_res: Value = serde_json::from_str(&take(rsterm_vault_save_forward_json(
            handle,
            fwd_req.as_ptr(),
            fwd_req.len(),
        )))
        .unwrap();
        let fwd_id = fwd_res["id"].as_i64().unwrap();
        let forwards: Value =
            serde_json::from_str(&take(rsterm_vault_list_forwards_json(handle))).unwrap();
        assert_eq!(forwards.as_array().unwrap().len(), 1);
        assert!(rsterm_vault_delete_forward(handle, fwd_id));

        let kh_req = serde_json::json!({
            "address": "bastion.lan",
            "port": 22,
            "algorithm": "ssh-ed25519",
            "fingerprint": "SHA256:testfingerprint123"
        })
        .to_string();
        let kh_res: Value = serde_json::from_str(&take(rsterm_vault_save_known_host_json(
            handle,
            kh_req.as_ptr(),
            kh_req.len(),
        )))
        .unwrap();
        let kh_id = kh_res["id"].as_i64().unwrap();
        assert!(rsterm_vault_delete_known_host(handle, kh_id));

        // 6. Settings round-trip + secret-free export/import.
        let bundle: Value =
            serde_json::from_str(&take(rsterm_vault_get_settings_json(handle))).unwrap();
        assert!(bundle["availableThemes"].as_array().unwrap().len() >= 8);
        let mut settings = bundle["settings"].clone();
        settings["font_size"] = serde_json::json!(16.0);
        settings["theme"] = serde_json::json!("light");
        settings["ui_theme_id"] = serde_json::json!("rsterm-light");
        let settings_str = settings.to_string();
        assert!(rsterm_vault_save_settings_json(
            handle,
            settings_str.as_ptr(),
            settings_str.len(),
        ));
        let exported = take(rsterm_vault_export_settings_json(handle));
        assert!(exported.contains("\"schema_version\": 1"));
        assert!(!exported.contains("super-secret-password"));
        assert!(rsterm_vault_import_settings_json(
            handle,
            exported.as_ptr(),
            exported.len(),
        ));
        assert_eq!(rsterm_vault_get_theme_mode(handle), 1);

        rsterm_vault_close(handle);
    }
}

#[test]
fn sftp_and_tunnel_ffi_guards_and_edit_temp_retention() {
    use crate::sftp::*;
    use crate::tunnels::*;
    use rsterm::{
        domain::transfer::RemotePath,
        sftp::edit_watch::{ContentFingerprint, EditWatchSession, MAX_LOCAL_EDIT_BYTES},
    };

    unsafe {
        // Null handles return safe fallback values and populate thread-local errors without panicking.
        assert!(rsterm_sftp_open_from_session(ptr::null_mut()).is_null());
        assert!(!take(rsterm_last_error()).is_empty());
        assert!(
            rsterm_sftp_list_dir_json(ptr::null_mut(), ptr::null(), 0)
                .ptr
                .is_null()
        );
        assert!(!rsterm_sftp_cancel_transfer(ptr::null_mut(), 99));
        assert!(!rsterm_sftp_stop_edit(ptr::null_mut(), 99));
        rsterm_sftp_close(ptr::null_mut());

        let invalid_rule = br#"{"name":"bad","kind":"dynamic","bindIp":"0.0.0.0","bindPort":1080}"#;
        assert!(
            rsterm_session_start_forward_json(
                ptr::null_mut(),
                invalid_rule.as_ptr(),
                invalid_rule.len()
            )
            .ptr
            .is_null()
        );
        assert!(take(rsterm_last_error()).contains("loopback"));
        assert!(!rsterm_session_stop_forward(ptr::null_mut(), 1));
        assert!(
            rsterm_session_list_active_forwards_json(ptr::null_mut())
                .ptr
                .is_null()
        );
    }

    // Verify Edit-on-Save temp retention on failed upload across Drop.
    let unique =
        std::env::temp_dir().join(format!("rsterm-ffi-edit-retain-{}", std::process::id()));
    let retained_path;
    {
        let mut session = EditWatchSession::with_root(unique.clone(), MAX_LOCAL_EDIT_BYTES, |_| {});
        let remote = RemotePath::absolute("/srv/app/config.toml").unwrap();
        let (id, parent, local) = session
            .prepare_scratch_path(&remote, b"config.toml")
            .unwrap();
        retained_path = local.clone();
        std::fs::write(&local, b"mode = \"prod\"\n").unwrap();
        let initial = ContentFingerprint::from_file(&local, MAX_LOCAL_EDIT_BYTES).unwrap();
        session
            .register_watched_file(
                id,
                remote,
                "config.toml".into(),
                parent,
                local.clone(),
                initial,
            )
            .unwrap();
        std::fs::write(&local, b"mode = \"updated\"\n").unwrap();
        let pending = session.check_file_changed(id).unwrap().unwrap();
        assert_eq!(pending.display_name, "config.toml");
        session.mark_upload_failed(id, "Simulated transport drop".into());
    }
    assert!(retained_path.exists());
    assert_eq!(
        std::fs::read_to_string(&retained_path).unwrap(),
        "mode = \"updated\"\n"
    );
    let _ = std::fs::remove_dir_all(&unique);
}

#[test]
fn sync_ffi_opt_out_pairing_tombstone_settings_preservation_and_leave_chain() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use crate::sync::*;
    use crate::vault_crud::*;

    // Minimal loopback mock WebDAV server on a dedicated background thread.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let request_count = Arc::new(AtomicUsize::new(0));
    let blobs = Arc::new(Mutex::new(HashMap::<String, (Vec<u8>, String)>::new()));
    let etag_seq = Arc::new(AtomicUsize::new(0));

    let stop_srv = stop.clone();
    let count_srv = request_count.clone();
    let blobs_srv = blobs.clone();
    let etag_srv = etag_seq.clone();
    let server_thread = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break None,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    }
                }
            };
            let Some(header_end) = header_end else {
                continue;
            };
            count_srv.fetch_add(1, Ordering::Relaxed);
            let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
            let mut lines = header_str.lines();
            let req_line = lines.next().unwrap_or("");
            let mut parts = req_line.split_whitespace();
            let method = parts.next().unwrap_or("").to_owned();
            let path = parts.next().unwrap_or("").to_owned();
            let mut headers = HashMap::<String, String>::new();
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                }
            }
            let content_len: usize = headers
                .get("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let body = buf[header_end..buf.len().min(header_end + content_len)].to_vec();

            let (status, resp_headers, resp_body) = if method == "PROPFIND" {
                (
                    "HTTP/1.1 207 Multi-Status",
                    vec![("Content-Type", "application/xml".to_owned())],
                    b"<d:multistatus xmlns:d=\"DAV:\"/>".to_vec(),
                )
            } else if method == "GET" {
                let guard = blobs_srv.lock().unwrap();
                if let Some((data, etag)) = guard.get(&path).cloned() {
                    ("HTTP/1.1 200 OK", vec![("ETag", etag)], data)
                } else {
                    ("HTTP/1.1 404 Not Found", Vec::new(), Vec::new())
                }
            } else if method == "PUT" {
                let mut guard = blobs_srv.lock().unwrap();
                let existing = guard.get(&path).map(|(_, e)| e.clone());
                let if_match = headers.get("if-match").cloned();
                let if_none_match = headers.get("if-none-match").cloned();
                let ok = match (&if_match, &if_none_match, &existing) {
                    (Some(exp), _, Some(act)) => exp == act,
                    (Some(_), _, None) => false,
                    (None, Some(s), Some(_)) if s == "*" => false,
                    (None, Some(s), None) if s == "*" => true,
                    _ => true,
                };
                if !ok {
                    ("HTTP/1.1 412 Precondition Failed", Vec::new(), Vec::new())
                } else {
                    let n = etag_srv.fetch_add(1, Ordering::Relaxed) + 1;
                    let etag = format!("\"v{n}\"");
                    guard.insert(path, (body, etag.clone()));
                    ("HTTP/1.1 201 Created", vec![("ETag", etag)], Vec::new())
                }
            } else {
                ("HTTP/1.1 405 Method Not Allowed", Vec::new(), Vec::new())
            };

            let mut resp = format!(
                "{status}\r\nContent-Length: {}\r\nConnection: close\r\n",
                resp_body.len()
            );
            for (k, v) in resp_headers {
                resp.push_str(&format!("{k}: {v}\r\n"));
            }
            resp.push_str("\r\n");
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&resp_body);
        }
    });

    let dav_url = format!("http://{addr}/remote.php/dav/files/alice/rsterm");

    let vault_a = Vault::in_memory(Arc::new(TestSecrets::default())).unwrap();
    let handle_a: *mut RstermVaultHandle = Box::into_raw(Box::new(Mutex::new(VaultState {
        vault: vault_a,
        allow_demo_seed: false,
        path: None,
    })))
    .cast();
    let vault_b = Vault::in_memory(Arc::new(TestSecrets::default())).unwrap();
    let handle_b: *mut RstermVaultHandle = Box::into_raw(Box::new(Mutex::new(VaultState {
        vault: vault_b,
        allow_demo_seed: false,
        path: None,
    })))
    .cast();

    unsafe {
        // 1. Default opted-out state makes zero network calls and rejects reveal key.
        let status_a0: Value =
            serde_json::from_str(&take(rsterm_sync_get_status_json(handle_a))).unwrap();
        assert_eq!(status_a0["enabled"], false);
        assert_eq!(status_a0["state"], "disabled");
        assert!(rsterm_sync_reveal_key_json(handle_a).ptr.is_null());
        assert_eq!(request_count.load(Ordering::Relaxed), 0);

        // 2. Device A creates two hosts and generates a 24-word Sync Key.
        let h1_req = serde_json::json!({
            "alias": "prod-web",
            "address": "10.0.0.10",
            "user": "deploy",
            "port": 22,
            "auth": "agent",
            "folderPath": ["Prod"],
            "tags": ["web"]
        })
        .to_string();
        let h1_id = serde_json::from_str::<Value>(&take(rsterm_vault_save_host_json(
            handle_a,
            h1_req.as_ptr(),
            h1_req.len(),
        )))
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let h2_req = serde_json::json!({
            "alias": "temp-box",
            "address": "10.0.0.20",
            "user": "ops",
            "port": 22,
            "auth": "agent"
        })
        .to_string();
        let h2_id = serde_json::from_str::<Value>(&take(rsterm_vault_save_host_json(
            handle_a,
            h2_req.as_ptr(),
            h2_req.len(),
        )))
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let gen_key: Value = serde_json::from_str(&take(rsterm_sync_generate_key_json())).unwrap();
        assert_eq!(gen_key["words"].as_array().unwrap().len(), 24);
        let phrase = gen_key["phrase"].as_str().unwrap().to_owned();

        // 3. Test connection without persisting.
        let test_req = serde_json::json!({
            "webdavUrl": dav_url,
            "username": "alice",
            "appPassword": "app-secret-password"
        })
        .to_string();
        let test_res: Value = serde_json::from_str(&take(rsterm_sync_test_connection_json(
            handle_a,
            test_req.as_ptr(),
            test_req.len(),
        )))
        .unwrap();
        assert_eq!(test_res["lanHttpWarning"], true);

        // 4. Device A sets up sync chain.
        let setup_req = serde_json::json!({
            "webdavUrl": dav_url,
            "username": "alice",
            "appPassword": "app-secret-password",
            "recoveryPhrase": phrase,
            "includeSettings": true,
            "includeSecrets": false,
            "autoSync": true
        })
        .to_string();
        let setup_res: Value = serde_json::from_str(&take(rsterm_sync_setup_chain_json(
            handle_a,
            setup_req.as_ptr(),
            setup_req.len(),
        )))
        .unwrap();
        assert_eq!(setup_res["status"]["enabled"], true);
        assert_eq!(setup_res["status"]["lanHttpWarning"], true);
        assert_eq!(setup_res["hostsCount"], 2);
        // Normal status must NEVER contain the WebDAV password or recovery phrase.
        let status_json = take(rsterm_sync_get_status_json(handle_a));
        assert!(!status_json.contains("app-secret-password"));
        assert!(!status_json.contains(&phrase));

        // Saving regular AppSettings via rsterm_vault_save_settings_json preserves sync config!
        let bundle: Value =
            serde_json::from_str(&take(rsterm_vault_get_settings_json(handle_a))).unwrap();
        let mut settings_without_sync = bundle["settings"].clone();
        settings_without_sync
            .as_object_mut()
            .unwrap()
            .remove("sync_enabled");
        settings_without_sync
            .as_object_mut()
            .unwrap()
            .remove("webdav_url");
        settings_without_sync["font_size"] = serde_json::json!(15.0);
        let settings_str = settings_without_sync.to_string();
        assert!(rsterm_vault_save_settings_json(
            handle_a,
            settings_str.as_ptr(),
            settings_str.len(),
        ));
        let status_after_save: Value =
            serde_json::from_str(&take(rsterm_sync_get_status_json(handle_a))).unwrap();
        assert_eq!(status_after_save["enabled"], true);

        // Explicit reveal returns the exact 24-word recovery phrase.
        let revealed: Value =
            serde_json::from_str(&take(rsterm_sync_reveal_key_json(handle_a))).unwrap();
        assert_eq!(revealed["phrase"], phrase);

        // 5. Device A creates pairing code; Device B joins via pairing code + PIN.
        let pairing: Value =
            serde_json::from_str(&take(rsterm_sync_create_pairing_code_json(handle_a))).unwrap();
        let code = pairing["pairingCode"].as_str().unwrap();
        let pin = pairing["pin"].as_str().unwrap();
        assert!(code.starts_with("rsterm-sync-v1:"));
        assert_eq!(pin.len(), 6);

        let join_req = serde_json::json!({
            "pairingCode": code,
            "pin": pin,
            "includeSettings": true,
            "includeSecrets": false,
            "autoSync": true
        })
        .to_string();
        let join_res: Value = serde_json::from_str(&take(rsterm_sync_join_pairing_json(
            handle_b,
            join_req.as_ptr(),
            join_req.len(),
        )))
        .unwrap();
        assert_eq!(join_res["status"]["enabled"], true);
        assert_eq!(join_res["hostsCount"], 2);
        let b_hosts: Value =
            serde_json::from_str(&take(rsterm_vault_list_hosts_json(handle_b))).unwrap();
        assert_eq!(b_hosts["hosts"].as_array().unwrap().len(), 2);

        // 6. Device A deletes temp-box -> sync -> Device B sync -> tombstone removes temp-box!
        assert!(rsterm_vault_delete_host(
            handle_a,
            h2_id.as_ptr(),
            h2_id.len()
        ));
        let sync_a: Value = serde_json::from_str(&take(rsterm_sync_now_json(handle_a))).unwrap();
        assert_eq!(sync_a["hostsCount"], 1);
        let sync_b: Value = serde_json::from_str(&take(rsterm_sync_now_json(handle_b))).unwrap();
        assert_eq!(sync_b["hostsCount"], 1);
        let b_hosts2: Value =
            serde_json::from_str(&take(rsterm_vault_list_hosts_json(handle_b))).unwrap();
        assert_eq!(b_hosts2["hosts"].as_array().unwrap().len(), 1);
        assert_eq!(b_hosts2["hosts"][0]["alias"], "prod-web");
        let _ = h1_id;

        // 7. Device B leaves sync chain -> local host stays intact, sync disabled.
        assert!(rsterm_sync_leave_chain(handle_b));
        let status_b_left: Value =
            serde_json::from_str(&take(rsterm_sync_get_status_json(handle_b))).unwrap();
        assert_eq!(status_b_left["enabled"], false);
        let b_hosts_after_leave: Value =
            serde_json::from_str(&take(rsterm_vault_list_hosts_json(handle_b))).unwrap();
        assert_eq!(b_hosts_after_leave["hosts"].as_array().unwrap().len(), 1);

        rsterm_vault_close(handle_a);
        rsterm_vault_close(handle_b);
    }

    stop.store(true, Ordering::Relaxed);
    let _ = server_thread.join();
}
