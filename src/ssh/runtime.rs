use std::{io, path::PathBuf, sync::Arc, time::Duration};

use tokio::{
    runtime::{Handle, Runtime},
    sync::{mpsc, oneshot, watch},
};

use crate::{
    domain::host::{Host, KnownHostKey, RecordId},
    storage::keyring::Secret,
};

use super::{
    client::{self, VaultAccess},
    session,
    sftp::SftpAccess,
    terminal::{TerminalCommand, TerminalFrame, TerminalSize},
};

pub struct SshRuntime {
    runtime: Runtime,
    keepalive: Option<Duration>,
}

impl SshRuntime {
    pub fn new(keepalive: Option<Duration>) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_name("rsterm-ssh")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime,
            keepalive: keepalive.filter(|duration| !duration.is_zero()),
        })
    }

    pub fn client(&self, vault_path: Option<PathBuf>) -> SshClient {
        SshClient {
            handle: self.runtime.handle().clone(),
            vault: VaultAccess::native(vault_path),
            keepalive: self.keepalive,
        }
    }
}

#[derive(Clone)]
pub struct SshClient {
    handle: Handle,
    vault: VaultAccess,
    keepalive: Option<Duration>,
}

pub struct ConnectionRequest {
    pub host: Host,
    pub saved_id: Option<RecordId>,
    pub inline_secret: Option<Secret>,
    pub probe: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Authentication {
    None,
    Agent,
    Key,
    Password,
}

impl Authentication {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No authentication",
            Self::Agent => "SSH agent",
            Self::Key => "Private key",
            Self::Password => "Password",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConnectionInfo {
    pub endpoint: String,
    pub authentication: Authentication,
    pub latency: Duration,
    pub size: TerminalSize,
}

#[derive(Clone, Debug)]
pub enum ConnectionState {
    Connecting,
    WaitingForHostKey,
    Authenticating,
    Connected(ConnectionInfo),
    Disconnected,
    Failed(String),
}

impl ConnectionState {
    pub fn is_open(&self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::WaitingForHostKey | Self::Authenticating | Self::Connected(_)
        )
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Connecting => "Connecting…",
            Self::WaitingForHostKey => "Waiting for host key verification",
            Self::Authenticating => "Authenticating…",
            Self::Connected(_) => "Connected",
            Self::Disconnected => "Disconnected",
            Self::Failed(_) => "Connection failed",
        }
    }
}

pub struct HostKeyChallenge {
    pub endpoint: String,
    pub key: KnownHostKey,
    pub decision: oneshot::Sender<bool>,
}

#[derive(Clone, Copy)]
pub enum CredentialKind {
    Passphrase,
    Password,
}

impl CredentialKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passphrase => "Key passphrase",
            Self::Password => "Password",
        }
    }
}

pub struct CredentialChallenge {
    pub endpoint: String,
    pub kind: CredentialKind,
    pub decision: oneshot::Sender<Option<Secret>>,
}

pub enum SessionEvent {
    State(ConnectionState),
    HostKey(HostKeyChallenge),
    Credential(CredentialChallenge),
    Clipboard(String),
    Latency(Duration),
}

pub struct SessionEvents {
    pub messages: mpsc::Receiver<SessionEvent>,
    pub frames: watch::Receiver<Option<Arc<TerminalFrame>>>,
}

pub struct SessionControl {
    commands: mpsc::Sender<TerminalCommand>,
    resize: watch::Sender<TerminalSize>,
    cancel: Option<oneshot::Sender<()>>,
    sftp: SftpAccess,
}

impl SessionControl {
    pub fn sftp(&self) -> SftpAccess {
        self.sftp.clone()
    }

    pub fn command(&self, command: TerminalCommand) -> bool {
        self.commands.try_send(command).is_ok()
    }
    pub fn resize(&self, size: TerminalSize) {
        self.resize.send_if_modified(|current| {
            if *current == size {
                return false;
            }
            *current = size;
            true
        });
    }
}

impl Drop for SessionControl {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

impl SshClient {
    pub fn start(
        &self,
        request: ConnectionRequest,
        initial_size: TerminalSize,
    ) -> (SessionControl, SessionEvents) {
        let (events, messages) = mpsc::channel(24);
        let (frames, frame_receiver) = watch::channel(None);
        let (commands, command_receiver) = mpsc::channel(128);
        let (resize, sizes) = watch::channel(initial_size);
        let (cancel, mut canceled) = oneshot::channel();
        let (sftp_connection, connection_receiver) = watch::channel(None);
        let vault = self.vault.clone();
        let keepalive = self.keepalive;
        self.handle.spawn(async move {
            let probe = request.probe;
            let _ = events.send(SessionEvent::State(ConnectionState::Connecting)).await;
            let opened = tokio::select! {
                result = client::connect(request, vault, keepalive, events.clone()) => Some(result),
                _ = &mut canceled => None,
            };
            let state = match opened {
                Some(Ok(connection)) => {
                    if !probe {
                        sftp_connection.send_replace(Some(Arc::downgrade(&connection.handle)));
                    }
                    let run = async {
                        if probe {
                            tokio::select! {
                                result = connection.info(initial_size) => {
                                    let info = result?;
                                    client::emit(&events, SessionEvent::State(ConnectionState::Connected(info))).await
                                }
                                _ = &mut canceled => Ok(()),
                            }
                        } else {
                            session::run(&connection, &events, frames, command_receiver, sizes, &mut canceled).await
                        }
                    };
                    let result = run.await;
                    sftp_connection.send_replace(None);
                    connection.close().await;
                    match result {
                        Ok(()) if probe => return,
                        Ok(()) => ConnectionState::Disconnected,
                        Err(error) => ConnectionState::Failed(error.to_string()),
                    }
                }
                Some(Err(error)) => ConnectionState::Failed(error.to_string()),
                None => ConnectionState::Disconnected,
            };
            let _ = events.send(SessionEvent::State(state)).await;
        });
        (
            SessionControl {
                commands,
                resize,
                cancel: Some(cancel),
                sftp: SftpAccess::new(self.handle.clone(), connection_receiver),
            },
            SessionEvents {
                messages,
                frames: frame_receiver,
            },
        )
    }
}

#[cfg(test)]
mod tests;
