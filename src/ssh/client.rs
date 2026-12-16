use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use russh::{
    Channel, ChannelMsg, Disconnect, MethodKind, Names,
    client::{self, AuthResult, ChannelOpenHandle, Handle},
    keys::{
        self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
        agent::{AgentSessionBinding, client::AgentClient},
    },
};
use tokio::{
    net::TcpStream,
    sync::{Semaphore, mpsc, oneshot},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    domain::{
        folder::{JumpChainError, resolve_effective_host, resolve_jump_chain},
        host::{AuthMethod, Host, KnownHostKey, KnownHostStatus, RecordId, Saved},
        quick_connect::parse_destination,
        trace::{HandshakeTrace, TraceLevel},
    },
    storage::{
        keyring::Secret,
        ssh_config::load_default_config,
        vault::{Vault, VaultError, VaultSnapshot},
    },
};

use super::{
    runtime::{
        Authentication, ConnectionInfo, ConnectionRequest, ConnectionState, CredentialChallenge,
        CredentialKind, HostKeyChallenge, SessionEvent,
    },
    terminal::TerminalSize,
    tunnels::{ForwardRoutes, relay},
};

const NETWORK_TIMEOUT: Duration = Duration::from_secs(15);
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_JUMPS: usize = 8;
const MAX_CONCURRENT_AGENT_CHANNELS: usize = 8;
#[cfg(windows)]
const WINDOWS_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";
type Events = mpsc::Sender<SessionEvent>;

#[derive(Clone)]
pub(super) struct TraceCollector(Arc<Mutex<(Instant, HandshakeTrace)>>);

impl TraceCollector {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new((
            Instant::now(),
            HandshakeTrace::default(),
        ))))
    }

    pub fn record(&self, level: TraceLevel, stage: &'static str, message: impl Into<String>) {
        if let Ok(mut guard) = self.0.lock() {
            let elapsed_ms = guard.0.elapsed().as_millis() as u64;
            guard.1.push(elapsed_ms, level, stage, message);
        }
    }

    pub fn snapshot(&self) -> HandshakeTrace {
        self.0
            .lock()
            .map(|guard| guard.1.clone())
            .unwrap_or_default()
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum SshError {
    #[error("{0}")]
    Message(&'static str),
    #[error("{operation} timed out for {endpoint}.")]
    Timeout {
        operation: &'static str,
        endpoint: String,
    },
    #[error("Could not reach {endpoint}: {error}")]
    Network {
        endpoint: String,
        error: std::io::Error,
    },
    #[error("SSH protocol error: {0}")]
    Protocol(#[from] russh::Error),
    #[error("Could not access the SSH vault: {0}")]
    Vault(#[from] VaultError),
    #[error("Rejected SSH host key for {0}.")]
    Rejected(String),
    #[error("SSH host key changed for {endpoint}. Expected {expected}, received {received}.")]
    Changed {
        endpoint: String,
        expected: String,
        received: String,
    },
    #[error("Authentication failed for {endpoint}: {reason}")]
    Authentication {
        endpoint: String,
        reason: &'static str,
    },
    #[error("Invalid jump destination: {0}")]
    InvalidJump(String),
    #[error(transparent)]
    JumpChain(#[from] JumpChainError),
}

#[derive(Clone)]
pub(super) struct VaultAccess(pub Arc<dyn Fn() -> Result<Vault, VaultError> + Send + Sync>);

impl VaultAccess {
    pub fn native(path: Option<PathBuf>) -> Self {
        Self(Arc::new(move || match &path {
            Some(path) => Vault::open_native_at(path),
            None => Vault::open_native(),
        }))
    }

    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> Result<T, SshError> {
        let open = self.0.clone();
        Ok(tokio::task::spawn_blocking(move || {
            let mut vault = open()?;
            f(&mut vault)
        })
        .await
        .map_err(|_| SshError::Message("SSH vault worker stopped."))??)
    }
}

pub(super) struct SshHandler {
    host: Host,
    events: Events,
    vault: VaultAccess,
    verified: Option<KnownHostKey>,
    routes: ForwardRoutes,
    forward_agent: bool,
    forward_agent_socket: Option<String>,
    agent_binding: Arc<Mutex<Option<AgentSessionBinding>>>,
    agent_slots: Arc<Semaphore>,
    lifetime: CancellationToken,
    trace: TraceCollector,
}

fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

impl client::Handler for SshHandler {
    type Error = SshError;

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &Names,
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let banner = String::from_utf8_lossy(session.remote_sshid())
            .trim()
            .to_owned();
        if !banner.is_empty() {
            self.trace.record(
                TraceLevel::Info,
                "banner",
                format!("Remote SSH banner: {banner}"),
            );
        }
        self.trace.record(
            TraceLevel::Info,
            "kex",
            format!(
                "Negotiated kex={}, hostkey={}, cipher={}/{}, mac={}/{}, strict-kex={}",
                names.kex.as_ref(),
                names.key.as_str(),
                names.client_cipher.as_ref(),
                names.server_cipher.as_ref(),
                names.client_mac.as_ref(),
                names.server_mac.as_ref(),
                names.strict_kex(),
            ),
        );
        Ok(())
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let summary = banner.trim();
        if !summary.is_empty() {
            let truncated: String = summary.chars().take(160).collect();
            self.trace.record(
                TraceLevel::Info,
                "banner",
                format!("Server auth banner: {truncated}"),
            );
        }
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<client::Msg>,
        reply: ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if !self.forward_agent {
            self.trace.record(
                TraceLevel::Warning,
                "agent",
                "Rejected unsolicited auth-agent@openssh.com channel (ForwardAgent disabled)",
            );
            // Dropping `reply` without calling `accept()` explicitly rejects the channel open.
            return Ok(());
        }
        let Ok(permit) = self.agent_slots.clone().try_acquire_owned() else {
            self.trace.record(
                TraceLevel::Warning,
                "agent",
                "Rejected auth-agent@openssh.com channel (concurrency cap reached)",
            );
            return Ok(());
        };
        let socket = self.forward_agent_socket.clone();
        let binding = self.agent_binding.lock().ok().and_then(|b| b.clone());
        let lifetime = self.lifetime.clone();
        let trace = self.trace.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let mut agent = match connect_local_agent(socket.as_deref()).await {
                Ok(client) => client,
                Err(reason) => {
                    trace.record(
                        TraceLevel::Warning,
                        "agent",
                        format!("Agent forward channel declined: {reason}"),
                    );
                    return;
                }
            };
            if let Some(binding) = binding.as_ref() {
                let _ = timeout(Duration::from_secs(3), agent.bind_session(binding, true)).await;
            }
            reply.accept().await;
            let mut remote = channel.into_stream();
            let mut local = agent.into_inner();
            tokio::select! {
                _ = lifetime.cancelled() => {}
                _ = tokio::io::copy_bidirectional(&mut remote, &mut local) => {}
            }
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        address: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(route) = self.routes.get(address, port) else {
            return Ok(());
        };
        let Ok(permit) = route.slots.try_acquire_owned() else {
            return Ok(());
        };
        tokio::spawn(async move {
            let _permit = permit;
            let connected = tokio::select! {
                _ = route.canceled.cancelled() => return,
                result = timeout(NETWORK_TIMEOUT, TcpStream::connect((route.destination.host.as_str(), route.destination.port))) => result,
            };
            if let Ok(Ok(stream)) = connected {
                reply.accept().await;
                tokio::select! {
                    _ = route.canceled.cancelled() => {}
                    _ = relay(stream, channel) => {}
                }
            }
        });
        Ok(())
    }

    async fn check_server_key(
        &mut self,
        incoming: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if incoming.certificate().is_some() {
            return Err(SshError::Message(
                "SSH host certificates are unsupported. Configure a plain host key on the server.",
            ));
        }
        let public = incoming.public_key();
        let key = KnownHostKey {
            address: self.host.address.trim_matches(['[', ']']).to_lowercase(),
            port: self.host.port,
            algorithm: public.algorithm().as_str().to_owned(),
            fingerprint: fingerprint(&public),
        };
        let endpoint = self.host.endpoint();
        if let Some(previous) = &self.verified {
            if previous == &key {
                return Ok(true);
            }
            let error = changed(endpoint, previous.fingerprint.clone(), &key);
            let _ = self
                .events
                .try_send(SessionEvent::State(ConnectionState::Failed(
                    error.to_string(),
                )));
            return Err(error);
        }
        let checked = key.clone();
        let status = self
            .vault
            .run(move |vault| Ok(checked.status(&vault.known_host_keys()?)))
            .await?;
        match status {
            KnownHostStatus::Match => {
                self.trace.record(
                    TraceLevel::Success,
                    "hostkey",
                    format!(
                        "Verified {} host key for {endpoint} ({})",
                        key.algorithm, key.fingerprint
                    ),
                );
            }
            KnownHostStatus::Changed { expected } => {
                self.trace.record(
                    TraceLevel::Error,
                    "hostkey",
                    format!(
                        "HOST KEY MISMATCH for {endpoint}: expected {expected}, received {}",
                        key.fingerprint
                    ),
                );
                return Err(changed(endpoint, expected, &key));
            }
            KnownHostStatus::Unknown => {
                self.trace.record(
                    TraceLevel::Warning,
                    "hostkey",
                    format!(
                        "Unknown {} host key for {endpoint} ({}) — awaiting user trust decision (TOFU)",
                        key.algorithm, key.fingerprint
                    ),
                );
                let (decision, reply) = oneshot::channel();
                emit(
                    &self.events,
                    SessionEvent::State(ConnectionState::WaitingForHostKey),
                )
                .await?;
                emit(
                    &self.events,
                    SessionEvent::HostKey(HostKeyChallenge {
                        endpoint: endpoint.clone(),
                        key: key.clone(),
                        decision,
                    }),
                )
                .await?;
                if !timeout(PROMPT_TIMEOUT, reply)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(false)
                {
                    self.trace.record(
                        TraceLevel::Error,
                        "hostkey",
                        format!("User rejected host key for {endpoint}"),
                    );
                    return Err(SshError::Rejected(endpoint));
                }
                let approved = key.clone();
                let status = self
                    .vault
                    .run(move |vault| vault.trust_unknown_host_key(&approved))
                    .await?;
                if let KnownHostStatus::Changed { expected } = status {
                    self.trace.record(
                        TraceLevel::Error,
                        "hostkey",
                        format!(
                            "HOST KEY MISMATCH while saving trust for {endpoint}: expected {expected}, received {}",
                            key.fingerprint
                        ),
                    );
                    return Err(changed(endpoint, expected, &key));
                }
                self.trace.record(
                    TraceLevel::Success,
                    "hostkey",
                    format!(
                        "Trusted and saved host key for {endpoint} ({})",
                        key.fingerprint
                    ),
                );
                emit(
                    &self.events,
                    SessionEvent::State(ConnectionState::Connecting),
                )
                .await?;
            }
        }
        self.verified = Some(key);
        Ok(true)
    }
}

fn changed(endpoint: String, expected: String, received: &KnownHostKey) -> SshError {
    SshError::Changed {
        endpoint,
        expected,
        received: received.fingerprint.clone(),
    }
}

pub(super) async fn emit(events: &Events, event: SessionEvent) -> Result<(), SshError> {
    events
        .send(event)
        .await
        .map_err(|_| SshError::Message("The SSH session window closed."))
}

pub(super) struct Connection {
    pub handle: Arc<Handle<SshHandler>>,
    jumps: Vec<Handle<SshHandler>>,
    endpoint: String,
    auth: Authentication,
    pub keepalive: Option<Duration>,
    runtime: tokio::runtime::Handle,
    pub routes: ForwardRoutes,
    pub lifetime: CancellationToken,
    pub forward_agent: bool,
    pub startup_command: Option<String>,
    pub trace: TraceCollector,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.lifetime.cancel();
        let handle = self.handle.clone();
        let jumps = std::mem::take(&mut self.jumps);
        self.runtime.spawn(async move {
            let _ = timeout(Duration::from_secs(1), async {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "").await;
                for hop in jumps.iter().rev() {
                    let _ = hop.disconnect(Disconnect::ByApplication, "", "").await;
                }
            })
            .await;
        });
    }
}

impl Connection {
    pub async fn info(&self, size: TerminalSize) -> Result<ConnectionInfo, SshError> {
        Ok(ConnectionInfo {
            latency: self.ping().await?,
            endpoint: self.endpoint.clone(),
            authentication: self.auth,
            size,
        })
    }

    pub async fn ping(&self) -> Result<Duration, SshError> {
        let start = Instant::now();
        match deadline(
            "SSH keepalive",
            &self.endpoint,
            self.handle
                .send_global_request("keepalive@openssh.com", &[], true),
        )
        .await?
        {
            Ok(_) | Err(russh::Error::RequestDenied) => Ok(start.elapsed()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn pty(
        &self,
        size: TerminalSize,
    ) -> Result<(Channel<client::Msg>, Vec<u8>), SshError> {
        deadline("PTY setup", &self.endpoint, async {
            let mut channel = self.handle.channel_open_session().await?;
            let mut initial_output = Vec::new();
            channel
                .request_pty(
                    true,
                    "xterm-256color",
                    size.cols.into(),
                    size.rows.into(),
                    size.width.into(),
                    size.height.into(),
                    &[],
                )
                .await?;
            request_result(
                &mut channel,
                &mut initial_output,
                "The SSH server rejected the PTY request.",
            )
            .await?;
            if self.forward_agent {
                self.trace.record(
                    TraceLevel::Info,
                    "agent",
                    "Requesting SSH agent forwarding (auth-agent-req@openssh.com)",
                );
                if channel.agent_forward(true).await.is_ok() {
                    match request_result_optional(&mut channel, &mut initial_output).await {
                        Ok(true) => self.trace.record(
                            TraceLevel::Success,
                            "agent",
                            "Agent forwarding enabled on session channel",
                        ),
                        Ok(false) => self.trace.record(
                            TraceLevel::Warning,
                            "agent",
                            "Server declined agent forwarding (AllowAgentForwarding may be off)",
                        ),
                        Err(err) => return Err(err),
                    }
                }
            }
            channel.request_shell(true).await?;
            request_result(
                &mut channel,
                &mut initial_output,
                "The SSH server rejected the shell request.",
            )
            .await?;
            self.trace.record(
                TraceLevel::Success,
                "pty",
                format!(
                    "Opened xterm-256color PTY ({}x{}) and shell",
                    size.cols, size.rows
                ),
            );
            Ok((channel, initial_output))
        })
        .await?
    }

    pub async fn exec_with_stdin(
        &self,
        command: &str,
        stdin: &[u8],
    ) -> Result<(u32, String, String), SshError> {
        deadline("Remote command", &self.endpoint, async {
            let mut channel = self.handle.channel_open_session().await?;
            channel.exec(true, command).await?;
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut exit_code: Option<u32> = None;
            let mut confirmed = false;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => {
                        confirmed = true;
                        break;
                    }
                    Some(ChannelMsg::Failure) => {
                        return Err(SshError::Message(
                            "The SSH server rejected the remote command request.",
                        ));
                    }
                    Some(ChannelMsg::Data { data }) => stdout.extend_from_slice(&data),
                    Some(ChannelMsg::ExtendedData { data, .. }) => stderr.extend_from_slice(&data),
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = Some(exit_status);
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
            if confirmed {
                if !stdin.is_empty() {
                    channel.data(stdin).await?;
                }
                let _ = channel.eof().await;
                while let Some(msg) = channel.wait().await {
                    match msg {
                        ChannelMsg::Data { data } => {
                            if stdout.len() + data.len() <= 256 * 1024 {
                                stdout.extend_from_slice(&data);
                            }
                        }
                        ChannelMsg::ExtendedData { data, .. } => {
                            if stderr.len() + data.len() <= 256 * 1024 {
                                stderr.extend_from_slice(&data);
                            }
                        }
                        ChannelMsg::ExitStatus { exit_status } => {
                            exit_code = Some(exit_status);
                        }
                        ChannelMsg::Close => break,
                        _ => {}
                    }
                }
            }
            Ok((
                exit_code.unwrap_or(0),
                String::from_utf8_lossy(&stdout).into_owned(),
                String::from_utf8_lossy(&stderr).into_owned(),
            ))
        })
        .await?
    }
}

async fn request_result_optional(
    channel: &mut Channel<client::Msg>,
    initial_output: &mut Vec<u8>,
) -> Result<bool, SshError> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(true),
            Some(ChannelMsg::Failure) => return Ok(false),
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                if initial_output.len() + data.len() > 2 * 1024 * 1024 {
                    return Err(SshError::Message(
                        "The SSH server sent too much data before confirming the channel request.",
                    ));
                }
                initial_output.extend_from_slice(&data);
            }
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                return Err(SshError::Message(
                    "The SSH session closed while setting up agent forwarding.",
                ));
            }
            _ => {}
        }
    }
}

async fn request_result(
    channel: &mut Channel<client::Msg>,
    initial_output: &mut Vec<u8>,
    refusal: &'static str,
) -> Result<(), SshError> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                if initial_output.len() + data.len() > 2 * 1024 * 1024 {
                    return Err(SshError::Message(
                        "The SSH server sent too much data before confirming the shell request.",
                    ));
                }
                initial_output.extend_from_slice(&data);
            }
            Some(ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close) | None => {
                return Err(SshError::Message(refusal));
            }
            _ => {}
        }
    }
}

pub(super) async fn connect(
    mut request: ConnectionRequest,
    vault: VaultAccess,
    keepalive: Option<Duration>,
    events: Events,
    trace: TraceCollector,
) -> Result<Connection, SshError> {
    let username = local_username();
    let lifetime = CancellationToken::new();

    // Load vault snapshot when connecting a saved host or resolving jump chains.
    let need_snapshot = request.saved_id.is_some()
        || request.jump_host_id.is_some()
        || !request.host.proxy_jump.is_empty();
    let snapshot: Option<VaultSnapshot> = if need_snapshot {
        Some(vault.run(|v| v.snapshot()).await?)
    } else {
        None
    };

    // Resolve folder defaults for saved non-probe connections so folder inheritance applies automatically.
    let mut effective_jump_host_id = request.jump_host_id.clone();
    let mut startup_command = request
        .startup_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if !request.probe
        && let (Some(saved_id), Some(snap)) = (request.saved_id, snapshot.as_ref())
        && let Some(saved) = snap.hosts.iter().find(|entry| entry.id == saved_id)
    {
        let effective = resolve_effective_host(saved, &snap.folders, &snap.folder_defaults);
        request.host = effective.host;
        if effective_jump_host_id.is_none() {
            effective_jump_host_id = effective.jump_host_id;
        }
        if startup_command.is_none() {
            startup_command = effective.startup_command;
        }
        if startup_command.is_none()
            && let Some(snippet_id) = saved.value.startup_snippet
            && let Some(snippet) = snap.snippets.iter().find(|s| s.id == snippet_id)
        {
            let trimmed = snippet.value.command.trim();
            if !trimmed.is_empty() {
                startup_command = Some(trimmed.to_owned());
            }
        }
    }

    // Build ordered jump hops: prefer visual saved `jump_host_id` chain (strict cycle + depth checks),
    // falling back to text `proxy_jump` specs when configured.
    let mut planned: Vec<(Host, Option<RecordId>)> = Vec::new();
    if let (Some(jump_id_str), Some(snap)) = (effective_jump_host_id.as_deref(), snapshot.as_ref())
    {
        if !request.probe
            && let Some(saved_id) = request.saved_id
        {
            let chain =
                resolve_jump_chain(saved_id, &snap.hosts, &snap.folders, &snap.folder_defaults)?;
            for hop in chain
                .into_iter()
                .take_while(|h| h.record_id != Some(saved_id))
            {
                planned.push((hop.host, hop.record_id));
            }
        } else {
            let jump_id = jump_id_str
                .trim()
                .parse::<RecordId>()
                .map_err(|_| JumpChainError::MissingJumpHost(jump_id_str.to_owned()))?;
            let chain =
                resolve_jump_chain(jump_id, &snap.hosts, &snap.folders, &snap.folder_defaults)?;
            if chain.len() > crate::domain::folder::MAX_JUMP_CHAIN_DEPTH {
                return Err(JumpChainError::MaxDepthExceeded {
                    max: crate::domain::folder::MAX_JUMP_CHAIN_DEPTH,
                }
                .into());
            }
            for hop in chain {
                if request.saved_id.is_some() && hop.record_id == request.saved_id {
                    return Err(JumpChainError::Cycle {
                        chain: format!("{} -> {}", request.host.alias, hop.host.alias),
                    }
                    .into());
                }
                planned.push((hop.host, hop.record_id));
            }
        }
    } else if !request.host.proxy_jump.is_empty() {
        let saved_hosts = snapshot
            .as_ref()
            .map(|snap| snap.hosts.as_slice())
            .unwrap_or(&[]);
        let ssh_config = tokio::task::spawn_blocking(load_default_config)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        add_jumps(
            &request.host,
            saved_hosts,
            &ssh_config,
            &mut HashSet::new(),
            &mut planned,
        )?;
    }

    if planned.is_empty() {
        trace.record(
            TraceLevel::Info,
            "chain",
            format!("Direct SSH connection to {}", request.host.endpoint()),
        );
    } else {
        let mut hops_desc: Vec<String> = planned.iter().map(|(h, _)| h.endpoint()).collect();
        hops_desc.push(request.host.endpoint());
        trace.record(
            TraceLevel::Info,
            "chain",
            format!(
                "Resolved {}-hop ProxyJump chain: {}",
                planned.len(),
                hops_desc.join(" -> ")
            ),
        );
    }

    let mut jumps = Vec::new();
    for (hop_idx, (mut hop, id)) in planned.into_iter().enumerate() {
        let credential_host = hop.clone();
        set_username(&mut hop, &username)?;
        trace.record(
            TraceLevel::Info,
            "chain",
            format!("Establishing jump hop #{}: {}", hop_idx + 1, hop.endpoint()),
        );
        let mut handle = handshake(
            &hop,
            jumps.last(),
            vault.clone(),
            events.clone(),
            keepalive,
            ForwardRoutes::default(),
            false,
            lifetime.clone(),
            trace.clone(),
        )
        .await?;
        let secret = saved_secret(&vault, id, credential_host).await?;
        authenticate(&mut handle, &hop, secret, &events, &trace).await?;
        trace.record(
            TraceLevel::Success,
            "chain",
            format!("Jump hop #{} ready ({})", hop_idx + 1, hop.endpoint()),
        );
        jumps.push(handle);
    }

    let credential_host = request.host.clone();
    set_username(&mut request.host, &username)?;
    let routes = ForwardRoutes::default();
    let forward_agent = request.host.forward_agent;
    let mut handle = handshake(
        &request.host,
        jumps.last(),
        vault.clone(),
        events.clone(),
        keepalive,
        routes.clone(),
        forward_agent,
        lifetime.clone(),
        trace.clone(),
    )
    .await?;
    let secret = match request.inline_secret {
        Some(secret) => Some(secret),
        None => saved_secret(&vault, request.saved_id, credential_host).await?,
    };
    let auth = authenticate(&mut handle, &request.host, secret, &events, &trace).await?;
    Ok(Connection {
        handle: Arc::new(handle),
        jumps,
        endpoint: request.host.endpoint(),
        auth,
        keepalive,
        runtime: tokio::runtime::Handle::current(),
        routes,
        lifetime,
        forward_agent,
        startup_command,
        trace,
    })
}

async fn saved_secret(
    vault: &VaultAccess,
    id: Option<RecordId>,
    host: Host,
) -> Result<Option<Secret>, SshError> {
    match id {
        Some(id) => {
            vault
                .run(move |vault| vault.host_secret_for_connection(id, &host))
                .await
        }
        None => Ok(None),
    }
}

fn local_username() -> Option<String> {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" })
        .ok()
        .filter(|name| !name.is_empty())
}

fn set_username(host: &mut Host, username: &Option<String>) -> Result<(), SshError> {
    if host.user.is_none() {
        host.user.clone_from(username);
    }
    host.address = host.address.trim_matches(['[', ']']).to_owned();
    if host.user.is_none() {
        return Err(SshError::Message("Enter an SSH username for this host."));
    }
    Ok(())
}

fn add_jumps(
    host: &Host,
    saved: &[Saved<crate::domain::host::HostRecord>],
    config: &[Host],
    visiting: &mut HashSet<String>,
    result: &mut Vec<(Host, Option<RecordId>)>,
) -> Result<(), SshError> {
    for spec in &host.proxy_jump {
        let spec = spec.trim().strip_prefix("ssh://").unwrap_or(spec.trim());
        if spec.eq_ignore_ascii_case("none") {
            continue;
        }
        let identity = spec.trim().to_ascii_lowercase();
        if visiting.len() >= MAX_JUMPS
            || result.len() >= MAX_JUMPS
            || !visiting.insert(identity.clone())
        {
            return Err(SshError::Message(
                "ProxyJump contains a cycle or too many hops.",
            ));
        }
        let explicit_user = spec.contains('@');
        let input = if explicit_user {
            spec.to_owned()
        } else {
            format!("proxy@{spec}")
        };
        let parsed =
            parse_destination(&input).ok_or_else(|| SshError::InvalidJump(spec.to_owned()))?;
        let explicit_port = if let Some((_, suffix)) = spec.rsplit_once(']') {
            suffix.starts_with(':')
        } else {
            spec.split('@')
                .next_back()
                .is_some_and(|target| target.matches(':').count() == 1)
        };
        let saved_hop = saved
            .iter()
            .find(|entry| entry.value.host.alias.eq_ignore_ascii_case(&parsed.address));
        let inherited = saved_hop.map(|entry| &entry.value.host).or_else(|| {
            config
                .iter()
                .find(|entry| entry.alias.eq_ignore_ascii_case(&parsed.address))
        });
        let mut hop = inherited.cloned().unwrap_or_else(|| Host {
            alias: parsed.address.clone(),
            address: parsed.address.clone(),
            ..Host::default()
        });
        if explicit_user {
            hop.user = parsed.user;
        }
        if explicit_port {
            hop.port = parsed.port;
        }
        let saved_id = saved_hop
            .filter(|entry| entry.value.host.user == hop.user && entry.value.host.port == hop.port)
            .map(|entry| entry.id);
        add_jumps(&hop, saved, config, visiting, result)?;
        if result.len() >= MAX_JUMPS {
            return Err(SshError::Message("ProxyJump contains too many hops."));
        }
        result.push((hop, saved_id));
        visiting.remove(&identity);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handshake(
    host: &Host,
    jump: Option<&Handle<SshHandler>>,
    vault: VaultAccess,
    events: Events,
    keepalive: Option<Duration>,
    routes: ForwardRoutes,
    forward_agent: bool,
    lifetime: CancellationToken,
    trace: TraceCollector,
) -> Result<Handle<SshHandler>, SshError> {
    let endpoint = host.endpoint();
    let agent_binding = Arc::new(Mutex::new(None));
    let handler = SshHandler {
        host: host.clone(),
        events,
        vault,
        verified: None,
        routes,
        forward_agent,
        forward_agent_socket: host.forward_agent_socket.clone(),
        agent_binding: agent_binding.clone(),
        agent_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_AGENT_CHANNELS)),
        lifetime,
        trace: trace.clone(),
    };
    let config = Arc::new(client::Config {
        keepalive_interval: keepalive,
        nodelay: true,
        ..Default::default()
    });
    let handshake_limit = NETWORK_TIMEOUT + PROMPT_TIMEOUT;
    let handle = if let Some(jump) = jump {
        let start = Instant::now();
        trace.record(
            TraceLevel::Info,
            "tcp",
            format!(
                "Opening direct-tcpip tunnel to {}:{} via jump host",
                host.address, host.port
            ),
        );
        let tunnel = deadline(
            "ProxyJump",
            &endpoint,
            jump.channel_open_direct_tcpip(&host.address, host.port.into(), "127.0.0.1", 0),
        )
        .await??;
        trace.record(
            TraceLevel::Success,
            "tcp",
            format!(
                "direct-tcpip tunnel open to {}:{} ({}ms)",
                host.address,
                host.port,
                start.elapsed().as_millis()
            ),
        );
        timeout(
            handshake_limit,
            client::connect_stream(config, tunnel.into_stream(), handler),
        )
        .await
        .map_err(|_| timeout_error("SSH handshake", &endpoint))??
    } else {
        let start = Instant::now();
        trace.record(
            TraceLevel::Info,
            "tcp",
            format!("Dialing TCP {}:{}", host.address, host.port),
        );
        let stream = deadline(
            "TCP connection",
            &endpoint,
            TcpStream::connect((host.address.as_str(), host.port)),
        )
        .await?
        .map_err(|error| {
            trace.record(
                TraceLevel::Error,
                "tcp",
                format!("TCP dial failed for {endpoint}: {error}"),
            );
            SshError::Network {
                endpoint: endpoint.clone(),
                error,
            }
        })?;
        trace.record(
            TraceLevel::Success,
            "tcp",
            format!(
                "TCP connected to {}:{} ({}ms)",
                host.address,
                host.port,
                start.elapsed().as_millis()
            ),
        );
        stream
            .set_nodelay(true)
            .map_err(|error| SshError::Network {
                endpoint: endpoint.clone(),
                error,
            })?;
        timeout(
            handshake_limit,
            client::connect_stream(config, stream, handler),
        )
        .await
        .map_err(|_| timeout_error("SSH handshake", &endpoint))??
    };
    if let (Some(binding), Ok(mut slot)) = (handle.agent_session_binding(), agent_binding.lock()) {
        *slot = Some(binding.clone());
    }
    Ok(handle)
}

async fn authenticate(
    handle: &mut Handle<SshHandler>,
    host: &Host,
    mut saved: Option<Secret>,
    events: &Events,
    trace: &TraceCollector,
) -> Result<Authentication, SshError> {
    emit(events, SessionEvent::State(ConnectionState::Authenticating)).await?;
    let user = host
        .user
        .as_deref()
        .ok_or(SshError::Message("Enter an SSH username."))?;
    let endpoint = host.endpoint();
    let mut outcome = deadline(
        "SSH authentication",
        &endpoint,
        handle.authenticate_none(user),
    )
    .await??;
    if outcome.success() {
        trace.record(
            TraceLevel::Success,
            "auth",
            format!("Authenticated as '{user}' with method none"),
        );
        return Ok(Authentication::None);
    }
    trace.record(
        TraceLevel::Info,
        "auth",
        format!(
            "User '{user}' — server advertised auth methods: {}",
            describe_remaining_methods(&outcome)
        ),
    );
    let mut key_problem = None;
    for method in auth_order_for(host.auth) {
        match method {
            Authentication::Agent if permits(&outcome, MethodKind::PublicKey) => {
                if let Some(result) = try_agent(
                    handle,
                    user,
                    &endpoint,
                    host.forward_agent_socket.as_deref(),
                    trace,
                )
                .await?
                {
                    outcome = result;
                }
            }
            Authentication::Key if permits(&outcome, MethodKind::PublicKey) => {
                let paths = identity_paths(host);
                for path in paths {
                    let passphrase = (host.auth == AuthMethod::Key)
                        .then(|| saved.clone())
                        .flatten();
                    let key = match read_key(path.clone(), passphrase).await {
                        Ok(key) => key,
                        Err(KeyRead::Encrypted) => {
                            trace.record(
                                TraceLevel::Info,
                                "auth",
                                format!(
                                    "Key {} is encrypted — requesting passphrase",
                                    path.display()
                                ),
                            );
                            let Some(entered) =
                                prompt(events, &endpoint, CredentialKind::Passphrase).await?
                            else {
                                key_problem = Some("private key passphrase was skipped");
                                trace.record(
                                    TraceLevel::Warning,
                                    "auth",
                                    format!("Skipped encrypted key {}", path.display()),
                                );
                                continue;
                            };
                            match read_key(path.clone(), Some(entered)).await {
                                Ok(key) => key,
                                Err(_) => {
                                    key_problem = Some("private key could not be decrypted");
                                    trace.record(
                                        TraceLevel::Warning,
                                        "auth",
                                        format!("Could not decrypt key {}", path.display()),
                                    );
                                    continue;
                                }
                            }
                        }
                        Err(KeyRead::Unavailable) => {
                            if !host.identity_files.is_empty() {
                                key_problem = Some("configured private key could not be read");
                                trace.record(
                                    TraceLevel::Warning,
                                    "auth",
                                    format!("Private key file unavailable: {}", path.display()),
                                );
                            }
                            continue;
                        }
                    };
                    let fp = fingerprint(key.public_key());
                    let alg = key.algorithm().as_str().to_owned();
                    let hash = rsa_hash(handle, key.algorithm().is_rsa(), &endpoint).await?;
                    outcome = deadline(
                        "private key authentication",
                        &endpoint,
                        handle.authenticate_publickey(
                            user,
                            PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                        ),
                    )
                    .await??;
                    if outcome.success() {
                        trace.record(
                            TraceLevel::Success,
                            "auth",
                            format!("Accepted key file {} ({alg} {fp})", path.display()),
                        );
                        break;
                    }
                    trace.record(
                        TraceLevel::Info,
                        "auth",
                        format!(
                            "Rejected key file {} ({alg} {fp}); remaining: {}",
                            path.display(),
                            describe_remaining_methods(&outcome)
                        ),
                    );
                    if !permits(&outcome, MethodKind::PublicKey) {
                        break;
                    }
                }
            }
            Authentication::Password if permits(&outcome, MethodKind::Password) => {
                if host.auth == AuthMethod::Password
                    && let Some(password) = saved.take()
                {
                    trace.record(
                        TraceLevel::Info,
                        "auth",
                        "Attempting saved keychain password authentication",
                    );
                    let password = secret_text(password)?;
                    outcome = deadline(
                        "password authentication",
                        &endpoint,
                        handle.authenticate_password(user, password.as_str()),
                    )
                    .await??;
                    if outcome.success() {
                        trace.record(
                            TraceLevel::Success,
                            "auth",
                            "Accepted saved password authentication",
                        );
                        return Ok(method);
                    }
                    trace.record(
                        TraceLevel::Warning,
                        "auth",
                        format!(
                            "Saved password rejected; remaining: {}",
                            describe_remaining_methods(&outcome)
                        ),
                    );
                }
                trace.record(
                    TraceLevel::Info,
                    "auth",
                    "Prompting user for interactive password authentication",
                );
                let entered = prompt(events, &endpoint, CredentialKind::Password).await?;
                let password = secret_text(entered.ok_or(SshError::Authentication {
                    endpoint: endpoint.clone(),
                    reason: "password prompt was canceled",
                })?)?;
                outcome = deadline(
                    "password authentication",
                    &endpoint,
                    handle.authenticate_password(user, password.as_str()),
                )
                .await??;
                if !outcome.success() {
                    trace.record(
                        TraceLevel::Error,
                        "auth",
                        "Password authentication rejected by server",
                    );
                    return Err(SshError::Authentication {
                        endpoint,
                        reason: "permission denied (password)",
                    });
                }
                trace.record(
                    TraceLevel::Success,
                    "auth",
                    "Accepted interactive password authentication",
                );
            }
            _ => {}
        }
        if outcome.success() {
            return Ok(method);
        }
    }
    Err(SshError::Authentication {
        endpoint,
        reason: key_problem
            .unwrap_or("permission denied; the server accepted no available authentication method"),
    })
}

#[cfg(test)]
fn auth_order() -> [Authentication; 3] {
    auth_order_for(AuthMethod::Agent)
}

fn auth_order_for(preferred: AuthMethod) -> [Authentication; 3] {
    match preferred {
        AuthMethod::Agent => [
            Authentication::Agent,
            Authentication::Key,
            Authentication::Password,
        ],
        AuthMethod::Key => [
            Authentication::Key,
            Authentication::Agent,
            Authentication::Password,
        ],
        AuthMethod::Password => [
            Authentication::Password,
            Authentication::Agent,
            Authentication::Key,
        ],
    }
}

fn describe_remaining_methods(result: &AuthResult) -> String {
    match result {
        AuthResult::Success => "none (authenticated)".to_owned(),
        AuthResult::Failure {
            remaining_methods,
            partial_success,
        } => {
            let mut names = Vec::new();
            for (kind, label) in [
                (MethodKind::PublicKey, "publickey"),
                (MethodKind::Password, "password"),
                (MethodKind::KeyboardInteractive, "keyboard-interactive"),
                (MethodKind::HostBased, "hostbased"),
                (MethodKind::None, "none"),
            ] {
                if remaining_methods.contains(&kind) {
                    names.push(label);
                }
            }
            if names.is_empty() {
                "none".to_owned()
            } else if *partial_success {
                format!("{} (partial success)", names.join(", "))
            } else {
                names.join(", ")
            }
        }
    }
}

fn permits(result: &AuthResult, method: MethodKind) -> bool {
    matches!(result, AuthResult::Failure { remaining_methods, .. } if remaining_methods.contains(&method))
}

async fn connect_local_agent(
    custom_socket: Option<&str>,
) -> Result<AgentClient<Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>>, String> {
    #[cfg(unix)]
    {
        if let Some(path) = custom_socket
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.starts_with('$'))
        {
            let client = timeout(Duration::from_secs(3), AgentClient::connect_uds(path))
                .await
                .map_err(|_| format!("timed out connecting to SSH agent at {path}"))?
                .map_err(|err| format!("SSH agent at {path} unavailable: {err}"))?;
            return Ok(client.dynamic());
        }
        let client = timeout(Duration::from_secs(3), AgentClient::connect_env())
            .await
            .map_err(|_| "timed out connecting to $SSH_AUTH_SOCK".to_owned())?
            .map_err(|err| format!("$SSH_AUTH_SOCK unavailable: {err}"))?;
        Ok(client.dynamic())
    }
    #[cfg(windows)]
    {
        let pipe = custom_socket
            .map(str::trim)
            .filter(|p| p.starts_with(r"\\.\pipe\"))
            .unwrap_or(WINDOWS_AGENT_PIPE);
        let client = timeout(
            Duration::from_secs(3),
            AgentClient::connect_named_pipe(pipe),
        )
        .await
        .map_err(|_| format!("timed out connecting to Windows SSH agent pipe {pipe}"))?
        .map_err(|err| format!("Windows SSH agent pipe {pipe} unavailable: {err}"))?;
        Ok(client.dynamic())
    }
}

async fn try_agent(
    handle: &mut Handle<SshHandler>,
    user: &str,
    endpoint: &str,
    custom_socket: Option<&str>,
    trace: &TraceCollector,
) -> Result<Option<AuthResult>, SshError> {
    let mut agent = match connect_local_agent(custom_socket).await {
        Ok(agent) => {
            trace.record(TraceLevel::Info, "agent", "Connected to local OS SSH agent");
            agent
        }
        Err(reason) => {
            trace.record(TraceLevel::Info, "agent", reason);
            return Ok(None);
        }
    };
    if let Some(binding) = handle.agent_session_binding() {
        let _ = deadline(
            "SSH agent session binding",
            endpoint,
            agent.bind_session(binding, false),
        )
        .await?;
    }
    let Ok(Ok(identities)) = timeout(Duration::from_secs(3), agent.request_identities()).await
    else {
        trace.record(
            TraceLevel::Warning,
            "agent",
            "Could not list identities from local SSH agent",
        );
        return Ok(None);
    };
    trace.record(
        TraceLevel::Info,
        "agent",
        format!(
            "OS SSH agent offered {} {}",
            identities.len(),
            if identities.len() == 1 {
                "identity"
            } else {
                "identities"
            }
        ),
    );
    let mut last = None;
    for identity in identities {
        let comment = identity.comment().trim().to_owned();
        let key = identity.public_key().into_owned();
        let fp = fingerprint(&key);
        let alg = key.algorithm().as_str().to_owned();
        let label = if comment.is_empty() {
            format!("{alg} {fp}")
        } else {
            format!("{alg} {fp} ({comment})")
        };
        let hash = rsa_hash(handle, key.algorithm().is_rsa(), endpoint).await?;
        let attempt = deadline(
            "SSH agent authentication",
            endpoint,
            handle.authenticate_publickey_with(user, key, hash, &mut agent),
        )
        .await?;
        if let Ok(result) = attempt {
            if result.success() {
                trace.record(
                    TraceLevel::Success,
                    "auth",
                    format!("Accepted SSH agent identity {label}"),
                );
                return Ok(Some(result));
            }
            trace.record(
                TraceLevel::Info,
                "auth",
                format!(
                    "Rejected SSH agent identity {label}; remaining: {}",
                    describe_remaining_methods(&result)
                ),
            );
            if !permits(&result, MethodKind::PublicKey) {
                return Ok(Some(result));
            }
            last = Some(result);
        }
    }
    Ok(last)
}

async fn rsa_hash(
    handle: &Handle<SshHandler>,
    rsa: bool,
    endpoint: &str,
) -> Result<Option<HashAlg>, SshError> {
    if !rsa {
        return Ok(None);
    }
    Ok(deadline(
        "RSA signature negotiation",
        endpoint,
        handle.best_supported_rsa_hash(),
    )
    .await??
    .flatten()
    .or(Some(HashAlg::Sha256)))
}

fn identity_paths(host: &Host) -> Vec<PathBuf> {
    if !host.identity_files.is_empty() {
        return host.identity_files.clone();
    }
    if host.auth == AuthMethod::Password {
        return Vec::new();
    }
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .map(|name| home.join(".ssh").join(name))
        .to_vec()
}

enum KeyRead {
    Encrypted,
    Unavailable,
}

async fn read_key(path: PathBuf, secret: Option<Secret>) -> Result<PrivateKey, KeyRead> {
    tokio::task::spawn_blocking(move || {
        let path = expand_home(&path);
        let key = Zeroizing::new(std::fs::read_to_string(path).map_err(|_| KeyRead::Unavailable)?);
        let passphrase = secret
            .as_deref()
            .map(|bytes| std::str::from_utf8(bytes))
            .transpose()
            .map_err(|_| KeyRead::Encrypted)?;
        keys::decode_secret_key(&key, passphrase).map_err(|error| match error {
            keys::Error::KeyIsEncrypted => KeyRead::Encrypted,
            _ if passphrase.is_some()
                && keys::decode_secret_key(&key, None)
                    .err()
                    .is_some_and(|error| matches!(error, keys::Error::KeyIsEncrypted)) =>
            {
                KeyRead::Encrypted
            }
            _ => KeyRead::Unavailable,
        })
    })
    .await
    .map_err(|_| KeyRead::Unavailable)?
}

fn expand_home(path: &Path) -> PathBuf {
    path.strip_prefix("~")
        .ok()
        .and_then(|suffix| dirs::home_dir().map(|home| home.join(suffix)))
        .unwrap_or_else(|| path.to_owned())
}

fn secret_text(secret: Secret) -> Result<Zeroizing<String>, SshError> {
    let text = std::str::from_utf8(&secret)
        .map_err(|_| SshError::Message("The SSH credential is not valid UTF-8."))?;
    Ok(Zeroizing::new(text.to_owned()))
}

async fn prompt(
    events: &Events,
    endpoint: &str,
    kind: CredentialKind,
) -> Result<Option<Secret>, SshError> {
    let (decision, reply) = oneshot::channel();
    emit(
        events,
        SessionEvent::Credential(CredentialChallenge {
            endpoint: endpoint.into(),
            kind,
            decision,
        }),
    )
    .await?;
    Ok(timeout(PROMPT_TIMEOUT, reply)
        .await
        .ok()
        .and_then(Result::ok)
        .flatten())
}

async fn deadline<T>(
    operation: &'static str,
    endpoint: &str,
    f: impl Future<Output = T>,
) -> Result<T, SshError> {
    timeout(NETWORK_TIMEOUT, f)
        .await
        .map_err(|_| timeout_error(operation, endpoint))
}

fn timeout_error(operation: &'static str, endpoint: &str) -> SshError {
    SshError::Timeout {
        operation,
        endpoint: endpoint.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::MethodSet;

    #[test]
    fn formats_sha256_fingerprint_and_classifies_known_hosts() {
        let public = PublicKey::from_openssh(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f",
        )
        .unwrap();
        let mut key = KnownHostKey {
            address: "server.test".into(),
            port: 2222,
            algorithm: "ssh-ed25519".into(),
            fingerprint: fingerprint(&public),
        };
        assert_eq!(
            key.fingerprint,
            "SHA256:ZkAslGjFiUHdGf/WUL8rQvkib4PTvQatUV0OUQSncCA"
        );
        assert_eq!(key.status(&[]), KnownHostStatus::Unknown);
        let saved = [Saved {
            id: 1,
            value: key.clone(),
        }];
        key.address = "SERVER.TEST.".into();
        assert_eq!(key.status(&saved), KnownHostStatus::Match);
        key.fingerprint = "SHA256:different".into();
        assert_eq!(
            key.status(&saved),
            KnownHostStatus::Changed {
                expected: saved[0].value.fingerprint.clone()
            }
        );
        key.port = 22;
        assert_eq!(key.status(&saved), KnownHostStatus::Unknown);
    }
    #[test]
    fn auth_cascade_prefers_agent_then_file_then_password() {
        assert_eq!(
            auth_order(),
            [
                Authentication::Agent,
                Authentication::Key,
                Authentication::Password
            ]
        );
        let password_only = AuthResult::Failure {
            remaining_methods: MethodSet::from([MethodKind::Password].as_slice()),
            partial_success: false,
        };
        assert!(!permits(&password_only, MethodKind::PublicKey));
        assert!(permits(&password_only, MethodKind::Password));
    }
}
