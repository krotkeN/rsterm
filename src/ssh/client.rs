use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use russh::{
    Channel, ChannelMsg, Disconnect, MethodKind,
    client::{self, AuthResult, ChannelOpenHandle, Handle},
    keys::{
        self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
        agent::client::AgentClient,
    },
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    domain::{
        host::{AuthMethod, Host, KnownHostKey, KnownHostStatus, RecordId, Saved},
        quick_connect::parse_destination,
    },
    storage::{
        keyring::Secret,
        ssh_config::load_default_config,
        vault::{Vault, VaultError},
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
type Events = mpsc::Sender<SessionEvent>;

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
}

fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

impl client::Handler for SshHandler {
    type Error = SshError;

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
            KnownHostStatus::Match => {}
            KnownHostStatus::Changed { expected } => return Err(changed(endpoint, expected, &key)),
            KnownHostStatus::Unknown => {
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
                    return Err(SshError::Rejected(endpoint));
                }
                let approved = key.clone();
                let status = self
                    .vault
                    .run(move |vault| vault.trust_unknown_host_key(&approved))
                    .await?;
                if let KnownHostStatus::Changed { expected } = status {
                    return Err(changed(endpoint, expected, &key));
                }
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
            channel.request_shell(true).await?;
            request_result(
                &mut channel,
                &mut initial_output,
                "The SSH server rejected the shell request.",
            )
            .await?;
            Ok((channel, initial_output))
        })
        .await?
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
) -> Result<Connection, SshError> {
    let username = local_username();
    let mut jumps = Vec::new();
    if !request.host.proxy_jump.is_empty() {
        let saved = vault.run(|vault| Ok(vault.snapshot()?.hosts)).await?;
        let ssh_config = tokio::task::spawn_blocking(load_default_config)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        let mut planned = Vec::new();
        add_jumps(
            &request.host,
            &saved,
            &ssh_config,
            &mut HashSet::new(),
            &mut planned,
        )?;
        for (mut hop, id) in planned {
            let credential_host = hop.clone();
            set_username(&mut hop, &username)?;
            let mut handle = handshake(
                &hop,
                jumps.last(),
                vault.clone(),
                events.clone(),
                keepalive,
                ForwardRoutes::default(),
            )
            .await?;
            let secret = saved_secret(&vault, id, credential_host).await?;
            authenticate(&mut handle, &hop, secret, &events).await?;
            jumps.push(handle);
        }
    }
    let credential_host = request.host.clone();
    set_username(&mut request.host, &username)?;
    let routes = ForwardRoutes::default();
    let mut handle = handshake(
        &request.host,
        jumps.last(),
        vault.clone(),
        events.clone(),
        keepalive,
        routes.clone(),
    )
    .await?;
    let secret = match request.inline_secret {
        Some(secret) => Some(secret),
        None => saved_secret(&vault, request.saved_id, credential_host).await?,
    };
    let auth = authenticate(&mut handle, &request.host, secret, &events).await?;
    Ok(Connection {
        handle: Arc::new(handle),
        jumps,
        endpoint: request.host.endpoint(),
        auth,
        keepalive,
        runtime: tokio::runtime::Handle::current(),
        routes,
        lifetime: CancellationToken::new(),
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

async fn handshake(
    host: &Host,
    jump: Option<&Handle<SshHandler>>,
    vault: VaultAccess,
    events: Events,
    keepalive: Option<Duration>,
    routes: ForwardRoutes,
) -> Result<Handle<SshHandler>, SshError> {
    let endpoint = host.endpoint();
    let handler = SshHandler {
        host: host.clone(),
        events,
        vault,
        verified: None,
        routes,
    };
    let config = Arc::new(client::Config {
        keepalive_interval: keepalive,
        nodelay: true,
        ..Default::default()
    });
    let handshake_limit = NETWORK_TIMEOUT + PROMPT_TIMEOUT;
    if let Some(jump) = jump {
        let tunnel = deadline(
            "ProxyJump",
            &endpoint,
            jump.channel_open_direct_tcpip(&host.address, host.port.into(), "127.0.0.1", 0),
        )
        .await??;
        return timeout(
            handshake_limit,
            client::connect_stream(config, tunnel.into_stream(), handler),
        )
        .await
        .map_err(|_| timeout_error("SSH handshake", &endpoint))?;
    }
    let stream = deadline(
        "TCP connection",
        &endpoint,
        TcpStream::connect((host.address.as_str(), host.port)),
    )
    .await?
    .map_err(|error| SshError::Network {
        endpoint: endpoint.clone(),
        error,
    })?;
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
    .map_err(|_| timeout_error("SSH handshake", &endpoint))?
}

async fn authenticate(
    handle: &mut Handle<SshHandler>,
    host: &Host,
    mut saved: Option<Secret>,
    events: &Events,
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
        return Ok(Authentication::None);
    }
    let mut key_problem = None;
    for method in auth_order() {
        match method {
            Authentication::Agent if permits(&outcome, MethodKind::PublicKey) => {
                if let Some(result) = try_agent(handle, user, &endpoint).await? {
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
                            let Some(entered) =
                                prompt(events, &endpoint, CredentialKind::Passphrase).await?
                            else {
                                key_problem = Some("private key passphrase was skipped");
                                continue;
                            };
                            match read_key(path, Some(entered)).await {
                                Ok(key) => key,
                                Err(_) => {
                                    key_problem = Some("private key could not be decrypted");
                                    continue;
                                }
                            }
                        }
                        Err(KeyRead::Unavailable) => {
                            if !host.identity_files.is_empty() {
                                key_problem = Some("configured private key could not be read");
                            }
                            continue;
                        }
                    };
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
                    if outcome.success() || !permits(&outcome, MethodKind::PublicKey) {
                        break;
                    }
                }
            }
            Authentication::Password if permits(&outcome, MethodKind::Password) => {
                if host.auth == AuthMethod::Password
                    && let Some(password) = saved.take()
                {
                    let password = secret_text(password)?;
                    outcome = deadline(
                        "password authentication",
                        &endpoint,
                        handle.authenticate_password(user, password.as_str()),
                    )
                    .await??;
                    if outcome.success() {
                        return Ok(method);
                    }
                }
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
                    return Err(SshError::Authentication {
                        endpoint,
                        reason: "permission denied (password)",
                    });
                }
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

fn auth_order() -> [Authentication; 3] {
    [
        Authentication::Agent,
        Authentication::Key,
        Authentication::Password,
    ]
}

fn permits(result: &AuthResult, method: MethodKind) -> bool {
    matches!(result, AuthResult::Failure { remaining_methods, .. } if remaining_methods.contains(&method))
}

async fn try_agent(
    handle: &mut Handle<SshHandler>,
    user: &str,
    endpoint: &str,
) -> Result<Option<AuthResult>, SshError> {
    #[cfg(unix)]
    let connected = timeout(Duration::from_secs(3), AgentClient::connect_env()).await;
    #[cfg(windows)]
    let connected = timeout(
        Duration::from_secs(3),
        AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent"),
    )
    .await;
    let Ok(Ok(mut agent)) = connected else {
        return Ok(None);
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
        return Ok(None);
    };
    let mut last = None;
    for identity in identities {
        let key = identity.public_key().into_owned();
        let hash = rsa_hash(handle, key.algorithm().is_rsa(), endpoint).await?;
        let attempt = deadline(
            "SSH agent authentication",
            endpoint,
            handle.authenticate_publickey_with(user, key, hash, &mut agent),
        )
        .await?;
        if let Ok(result) = attempt {
            if result.success() || !permits(&result, MethodKind::PublicKey) {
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
