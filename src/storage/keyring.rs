use keyring::v1::{Entry, Error};
use zeroize::Zeroizing;

pub type Secret = Zeroizing<Vec<u8>>;

#[derive(Debug, thiserror::Error)]
#[error("The credential store is unavailable. Unlock it and try again.")]
pub struct SecretStoreError;

pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretStoreError>;
    fn set(&self, name: &str, secret: &[u8]) -> Result<(), SecretStoreError>;
    fn remove(&self, name: &str) -> Result<(), SecretStoreError>;
}

pub struct NativeSecretStore(&'static str);

impl Default for NativeSecretStore {
    fn default() -> Self {
        Self("rsterm.vault")
    }
}

impl NativeSecretStore {
    pub(super) fn alternate_vault() -> Self {
        Self("rsterm.vault.override")
    }

    fn entry(&self, name: &str) -> Result<Entry, SecretStoreError> {
        Entry::new(self.0, name).map_err(|_| SecretStoreError)
    }
}

impl SecretStore for NativeSecretStore {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretStoreError> {
        match self.entry(name)?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(Error::NoEntry) => Ok(None),
            Err(_) => Err(SecretStoreError),
        }
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
        self.entry(name)?
            .set_secret(secret)
            .map_err(|_| SecretStoreError)
    }

    fn remove(&self, name: &str) -> Result<(), SecretStoreError> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(_) => Err(SecretStoreError),
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub struct MemorySecretStore(std::sync::Mutex<std::collections::HashMap<String, Secret>>);

#[cfg(test)]
impl SecretStore for MemorySecretStore {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretStoreError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| SecretStoreError)?
            .get(name)
            .cloned())
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
        self.0
            .lock()
            .map_err(|_| SecretStoreError)?
            .insert(name.to_owned(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), SecretStoreError> {
        self.0.lock().map_err(|_| SecretStoreError)?.remove(name);
        Ok(())
    }
}
