use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{
    runtime::{Handle, Runtime},
    sync::{mpsc, oneshot, watch},
};

use crate::{
    domain::{
        host::{Host, KnownHostKey, RecordId},
        trace::HandshakeTrace,
        transfer::RemotePath,
    },
    storage::keyring::Secret,
};

use super::{
    client::{self, Connection, SshError, VaultAccess},
    local_pty::{self, LocalShellRequest},
    session,
    sftp::SftpAccess,
    terminal::{TerminalCommand, TerminalFrame, TerminalOptions, TerminalSize},
};

pub struct SshRuntime {
    runtime: Runtime,
    keepalive_seconds: Arc<AtomicU64>,
    terminal_options: Arc<Mutex<TerminalOptions>>,
}

impl SshRuntime {
    pub fn new(keepalive: Option<Duration>) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_name("rsterm-ssh")
            .enable_all()
            .build()?;
        let seconds = keepalive
            .filter(|duration| !duration.is_zero())
            .map_or(0, |duration| duration.as_secs().max(1));
        Ok(Self {
            runtime,
            keepalive_seconds: Arc::new(AtomicU64::new(seconds)),
            terminal_options: Arc::new(Mutex::new(TerminalOptions::default())),
        })
    }

    pub fn client(&self, vault_path: Option<PathBuf>) -> SshClient {
        SshClient {
            handle: self.runtime.handle().clone(),
            vault: VaultAccess::native(vault_path),
            keepalive_seconds: self.keepalive_seconds.clone(),
            terminal_options: self.terminal_options.clone(),
        }
    }

    /// Creates a client with settings independent of other vaults on this runtime.
    pub fn client_with_settings(
        &self,
        vault_path: Option<PathBuf>,
        keepalive_seconds: u64,
        options: TerminalOptions,
    ) -> SshClient {
        SshClient {
            handle: self.runtime.handle().clone(),
            vault: VaultAccess::native(vault_path),
            keepalive_seconds: Arc::new(AtomicU64::new(keepalive_seconds)),
            terminal_options: Arc::new(Mutex::new(options)),
        }
    }
}

#[derive(Clone)]
pub struct SshClient {
    handle: Handle,
    vault: VaultAccess,
    keepalive_seconds: Arc<AtomicU64>,
    terminal_options: Arc<Mutex<TerminalOptions>>,
}

impl SshClient {
    pub fn set_keepalive_seconds(&self, seconds: u64) {
        self.keepalive_seconds.store(seconds, Ordering::Relaxed);
    }

    pub fn set_terminal_options(&self, options: TerminalOptions) {
        *self.terminal_options.lock().unwrap() = options;
    }

    pub fn tokio_handle(&self) -> Handle {
        self.handle.clone()
    }

    fn current_keepalive(&self) -> Option<Duration> {
        let seconds = self.keepalive_seconds.load(Ordering::Relaxed);
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    fn current_terminal_options(&self) -> TerminalOptions {
        *self.terminal_options.lock().unwrap()
    }
}

pub struct ConnectionRequest {
    pub host: Host,
    pub saved_id: Option<RecordId>,
    pub jump_host_id: Option<String>,
    pub startup_command: Option<String>,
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
    Exited,
    ExitedWithCode(u32),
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
            Self::Exited | Self::ExitedWithCode(_) => "Session ended",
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
    Trace(HandshakeTrace),
    HostKey(HostKeyChallenge),
    Credential(CredentialChallenge),
    Clipboard(String),
    Title(Option<String>),
    Latency(Duration),
    Bell,
    RemoteCwd(RemotePath),
    InputWarning(&'static str),
}

pub struct SessionEvents {
    pub messages: mpsc::Receiver<SessionEvent>,
    pub frames: watch::Receiver<Option<Arc<TerminalFrame>>>,
}

pub struct SessionControl {
    commands: mpsc::Sender<TerminalCommand>,
    resize: watch::Sender<TerminalSize>,
    cancel: Option<oneshot::Sender<()>>,
    access: SessionAccess,
}

impl SessionControl {
    pub fn sftp(&self) -> SftpAccess {
        SftpAccess::new(self.access.runtime.clone(), self.access.live.clone())
    }

    pub fn access(&self) -> SessionAccess {
        self.access.clone()
    }

    pub fn split(&self, size: TerminalSize) -> Option<(SessionControl, SessionEvents)> {
        let connection = self.access.connection()?;
        let options = *self.access.terminal_options.lock().unwrap();
        let (control, events, pane) = open_pane(self.access.clone(), size, options);
        self.access.runtime.spawn(async move {
            pane.run(&connection).await;
        });
        Some((control, events))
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

#[derive(Clone)]
pub struct SessionAccess {
    pub(super) runtime: Handle,
    live: watch::Receiver<Option<Weak<Connection>>>,
    terminal_options: Arc<Mutex<TerminalOptions>>,
}

impl SessionAccess {
    pub(super) fn connection(&self) -> Option<Arc<Connection>> {
        self.live.borrow().as_ref().and_then(Weak::upgrade)
    }
}

struct PendingPane {
    events: mpsc::Sender<SessionEvent>,
    frames: watch::Sender<Option<Arc<TerminalFrame>>>,
    commands: mpsc::Receiver<TerminalCommand>,
    sizes: watch::Receiver<TerminalSize>,
    options: TerminalOptions,
    canceled: oneshot::Receiver<()>,
}

impl PendingPane {
    async fn run(self, connection: &Connection) {
        let Self {
            events,
            frames,
            commands,
            sizes,
            options,
            mut canceled,
        } = self;
        let result = session::run(
            connection,
            &events,
            frames,
            commands,
            sizes,
            options,
            &mut canceled,
        )
        .await;
        finish(&events, result).await;
    }
}

async fn finish(
    events: &mpsc::Sender<SessionEvent>,
    result: Result<session::ExitReason, SshError>,
) {
    let state = match result {
        Ok(session::ExitReason::Clean) => ConnectionState::Exited,
        Ok(session::ExitReason::Canceled) => ConnectionState::Disconnected,
        Err(error) => ConnectionState::Failed(error.to_string()),
    };
    let _ = events.send(SessionEvent::State(state)).await;
}

fn open_pane(
    access: SessionAccess,
    size: TerminalSize,
    options: TerminalOptions,
) -> (SessionControl, SessionEvents, PendingPane) {
    let (events, messages) = mpsc::channel(24);
    let (frames, frame_receiver) = watch::channel(None);
    let (commands, command_receiver) = mpsc::channel(128);
    let (resize, sizes) = watch::channel(size);
    let (cancel, canceled) = oneshot::channel();
    (
        SessionControl {
            commands,
            resize,
            cancel: Some(cancel),
            access,
        },
        SessionEvents {
            messages,
            frames: frame_receiver,
        },
        PendingPane {
            events,
            frames,
            commands: command_receiver,
            sizes,
            options,
            canceled,
        },
    )
}

impl SshClient {
    pub fn start(
        &self,
        request: ConnectionRequest,
        initial_size: TerminalSize,
    ) -> (SessionControl, SessionEvents) {
        self.start_connection(request, initial_size, false)
    }

    /// Keep the authenticated transport alive without allocating a PTY or starting a shell.
    pub fn start_sftp(
        &self,
        request: ConnectionRequest,
        initial_size: TerminalSize,
    ) -> (SessionControl, SessionEvents) {
        self.start_connection(request, initial_size, true)
    }

    fn start_connection(
        &self,
        request: ConnectionRequest,
        initial_size: TerminalSize,
        sftp_only: bool,
    ) -> (SessionControl, SessionEvents) {
        let (live, receiver) = watch::channel(None);
        let access = SessionAccess {
            runtime: self.handle.clone(),
            live: receiver,
            terminal_options: self.terminal_options.clone(),
        };
        let options = self.current_terminal_options();
        let (control, events, mut pane) = open_pane(access, initial_size, options);
        let vault = self.vault.clone();
        let keepalive = self.current_keepalive();
        self.handle.spawn(async move {
            let probe = request.probe;
            let trace = client::TraceCollector::new();
            let _ = pane
                .events
                .send(SessionEvent::State(ConnectionState::Connecting))
                .await;
            let opened = tokio::select! {
                result = client::connect(request, vault, keepalive, pane.events.clone(), trace.clone()) => Some(result),
                _ = &mut pane.canceled => None,
            };
            match opened {
                Some(Ok(connection)) if probe => {
                    let result = tokio::select! {
                        result = connection.info(initial_size) => result.map(Some),
                        _ = &mut pane.canceled => Ok(None),
                    };
                    let _ = pane
                        .events
                        .send(SessionEvent::Trace(connection.trace.snapshot()))
                        .await;
                    match result {
                        Ok(Some(info)) => {
                            let _ = pane
                                .events
                                .send(SessionEvent::State(ConnectionState::Connected(info)))
                                .await;
                        }
                        Ok(None) => {}
                        Err(error) => finish(&pane.events, Err(error)).await,
                    }
                }
                Some(Ok(connection)) => {
                    let connection = Arc::new(connection);
                    live.send_replace(Some(Arc::downgrade(&connection)));
                    if sftp_only {
                        let result = tokio::select! {
                            result = async {
                                let info = connection.info(initial_size).await?;
                                let _ = pane.events.send(SessionEvent::State(ConnectionState::Connected(info))).await;
                                while !connection.handle.is_closed() {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                }
                                Ok(session::ExitReason::Clean)
                            } => result,
                            _ = &mut pane.canceled => Ok(session::ExitReason::Canceled),
                        };
                        finish(&pane.events, result).await;
                    } else {
                        pane.run(&connection).await;
                    }
                }
                Some(Err(error)) => {
                    trace.record(
                        crate::domain::trace::TraceLevel::Error,
                        "error",
                        error.to_string(),
                    );
                    let _ = pane
                        .events
                        .send(SessionEvent::Trace(trace.snapshot()))
                        .await;
                    finish(&pane.events, Err(error)).await;
                }
                None => finish(&pane.events, Ok(session::ExitReason::Canceled)).await,
            }
        });
        (control, events)
    }

    /// Spawns a local interactive shell via `portable-pty` feeding into the identical
    /// `alacritty_terminal` frame, resize, scrollback, search, and OSC pipeline as SSH.
    pub fn start_local(
        &self,
        request: LocalShellRequest,
        initial_size: TerminalSize,
    ) -> (SessionControl, SessionEvents) {
        let (_live, receiver) = watch::channel(None);
        let access = SessionAccess {
            runtime: self.handle.clone(),
            live: receiver,
            terminal_options: self.terminal_options.clone(),
        };
        let options = self.current_terminal_options();
        let (control, events, pane) = open_pane(access, initial_size, options);
        self.handle.spawn(async move {
            let PendingPane {
                events,
                frames,
                commands,
                sizes,
                options,
                canceled,
            } = pane;
            local_pty::run(request, &events, frames, commands, sizes, options, canceled).await;
        });
        (control, events)
    }
}

#[cfg(test)]
mod tests;
