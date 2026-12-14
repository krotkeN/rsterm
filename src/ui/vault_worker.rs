use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use rsterm::storage::vault::Vault;
use tokio::sync::oneshot;

type Job = Box<dyn FnOnce(&mut Option<Vault>, Option<&Path>) + Send>;

#[derive(Clone, Default)]
pub(super) struct VaultWorker(Option<mpsc::SyncSender<Job>>);

impl VaultWorker {
    pub fn start(vault_path: Option<PathBuf>) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(32);
        let worker = thread::Builder::new()
            .name("rsterm-vault".into())
            .spawn(move || {
                let mut vault = None;
                while let Ok(job) = receiver.recv() {
                    job(&mut vault, vault_path.as_deref());
                }
            });
        Self(worker.ok().map(|_| sender))
    }

    pub fn request<T, F>(&self, operation: F) -> impl Future<Output = Result<T, String>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&mut Vault) -> Result<T, String> + Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        let job: Job = Box::new(move |vault, path| {
            let response = (|| {
                if vault.is_none() {
                    let opened = match path {
                        Some(path) => Vault::open_native_at(path),
                        None => Vault::open_native(),
                    };
                    *vault = Some(opened.map_err(|error| error.to_string())?);
                }
                operation(vault.as_mut().expect("vault opened above"))
            })();
            let _ = reply.send(response);
        });
        let queued = match self.0.as_ref().map(|worker| worker.try_send(job)) {
            Some(Ok(())) => Ok(()),
            Some(Err(mpsc::TrySendError::Full(_))) => Err("The vault is busy. Try again."),
            _ => Err("The vault worker is unavailable. Restart rsterm and try again."),
        };
        async move {
            queued.map_err(str::to_owned)?;
            result
                .await
                .map_err(|_| "The vault worker stopped unexpectedly.".to_owned())?
        }
    }
}
