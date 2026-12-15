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
