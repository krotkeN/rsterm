use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use russh::keys::{
    HashAlg, PrivateKey, PublicKey,
    ssh_key::{
        LineEnding,
        private::Ed25519Keypair,
        rand_core::{TryCryptoRng, TryRng},
    },
};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::{
    domain::{
        host::{Host, RecordId},
        trace::sanitize_trace_message,
    },
    storage::keyring::Secret,
};

use super::{
    client::{self, TraceCollector, VaultAccess},
    runtime::{ConnectionRequest, SessionEvent},
};

pub const COPY_ID_ADDED_MARKER: &str = "RSTERM_KEY_ADDED";
pub const COPY_ID_ALREADY_PRESENT_MARKER: &str = "RSTERM_KEY_ALREADY_PRESENT";

/// POSIX-safe, idempotent remote `ssh-copy-id` command.
///
/// The public key line is NEVER interpolated into the shell command string; it is streamed
/// over stdin (`cat`), preventing any shell-injection vector from key comments or metacharacters.
pub const COPY_ID_REMOTE_COMMAND: &str = concat!(
    "umask 077 && ",
    "mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && ",
    "touch \"$HOME/.ssh/authorized_keys\" && chmod 600 \"$HOME/.ssh/authorized_keys\" && ",
    "key=\"$(cat)\" && ",
    "body=\"$(printf '%s\\n' \"$key\" | awk '{print $1 \" \" $2}')\" && ",
    "if [ -n \"$body\" ] && grep -Fq -- \"$body\" \"$HOME/.ssh/authorized_keys\"; then ",
    "printf 'RSTERM_KEY_ALREADY_PRESENT\\n'; ",
    "else ",
    "printf '%s\\n' \"$key\" >> \"$HOME/.ssh/authorized_keys\" && ",
    "printf 'RSTERM_KEY_ADDED\\n'; ",
    "fi"
);

#[derive(Debug, thiserror::Error)]
pub enum KeygenError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("Key file already exists at {0}. Enable overwrite to replace it.")]
    AlreadyExists(String),
    #[error("The operating system could not supply secure randomness.")]
    Random,
    #[error("Could not generate or parse SSH key: {0}")]
    Crypto(String),
    #[error("Could not write key file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Could not set restricted file permissions on private key: {0}")]
    Permissions(String),
    #[error("{0}")]
    Deploy(String),
}

struct OsRandom;

impl TryRng for OsRandom {
    type Error = getrandom::Error;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut buf = [0u8; 4];
        getrandom::fill(&mut buf)?;
        Ok(u32::from_le_bytes(buf))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut buf = [0u8; 8];
        getrandom::fill(&mut buf)?;
        Ok(u64::from_le_bytes(buf))
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        getrandom::fill(dest)
    }
}

impl TryCryptoRng for OsRandom {}

#[derive(Clone, Debug)]
pub struct GenerateKeyRequest {
    pub name: String,
    pub directory: Option<PathBuf>,
    pub comment: String,
    pub passphrase: Option<Zeroizing<String>>,
    pub overwrite: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeneratedKeyPair {
    pub name: String,
    pub private_key_path: PathBuf,
    pub public_key_path: PathBuf,
    pub public_key: String,
    pub comment: String,
    pub fingerprint: String,
    pub encrypted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicKeyInfo {
    pub public_key: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
    pub public_key_path: Option<PathBuf>,
}

pub fn default_ssh_dir() -> Result<PathBuf, KeygenError> {
    let home = dirs::home_dir().ok_or_else(|| {
        KeygenError::InvalidInput("Could not locate the user home directory.".into())
    })?;
    Ok(home.join(".ssh"))
}

pub fn sanitize_key_name(raw: &str) -> Result<String, KeygenError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(KeygenError::InvalidInput(
            "Enter a file name for the SSH key (e.g. id_ed25519_work).".into(),
        ));
    }
    if trimmed.len() > 128 {
        return Err(KeygenError::InvalidInput(
            "Key file name must be 128 characters or fewer.".into(),
        ));
    }
    if trimmed.ends_with(".pub") {
        return Err(KeygenError::InvalidInput(
            "Omit the .pub extension; both private and .pub files are created automatically."
                .into(),
        ));
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.chars().any(|ch| ch.is_control())
    {
        return Err(KeygenError::InvalidInput(
            "Key name must be a plain filename without path separators.".into(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn sanitize_comment(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(128)
        .collect();
    if cleaned.is_empty() {
        "rsterm".to_owned()
    } else {
        cleaned
    }
}

pub fn public_path_for(private_path: &Path) -> PathBuf {
    let mut os = private_path.as_os_str().to_os_string();
    os.push(".pub");
    PathBuf::from(os)
}

/// Generates an OpenSSH-format `ed25519` keypair in pure Rust (with optional OpenSSH bcrypt
/// passphrase encryption) and writes `<dir>/<name>` + `<dir>/<name>.pub` with strict permissions.
pub fn generate_ed25519_key(request: GenerateKeyRequest) -> Result<GeneratedKeyPair, KeygenError> {
    let name = sanitize_key_name(&request.name)?;
    let comment = sanitize_comment(&request.comment);
    let dir = match request.directory {
        Some(path) if !path.as_os_str().is_empty() => path,
        _ => default_ssh_dir()?,
    };

    ensure_ssh_directory(&dir)?;

    let private_path = dir.join(&name);
    let public_path = public_path_for(&private_path);

    if !request.overwrite {
        if private_path.exists() {
            return Err(KeygenError::AlreadyExists(
                private_path.display().to_string(),
            ));
        }
        if public_path.exists() {
            return Err(KeygenError::AlreadyExists(
                public_path.display().to_string(),
            ));
        }
    }

    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed).map_err(|_| KeygenError::Random)?;
    let keypair = Ed25519Keypair::from_seed(&seed);
    let mut private_key = PrivateKey::from(keypair);
    private_key.set_comment(comment.clone());

    let passphrase = request.passphrase.as_deref().filter(|p| !p.is_empty());
    let encrypted = passphrase.is_some();
    if let Some(secret) = passphrase {
        private_key = private_key
            .encrypt(&mut OsRandom, secret.as_bytes())
            .map_err(|err| KeygenError::Crypto(err.to_string()))?;
    }

    let private_pem = private_key
        .to_openssh(LineEnding::LF)
        .map_err(|err| KeygenError::Crypto(err.to_string()))?;
    let public_key = private_key
        .public_key()
        .to_openssh()
        .map_err(|err| KeygenError::Crypto(err.to_string()))?;
    let fingerprint = private_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();

    write_private_key_file(&private_path, private_pem.as_bytes(), request.overwrite)?;
    let mut pub_line = public_key.clone();
    if !pub_line.ends_with('\n') {
        pub_line.push('\n');
    }
    write_public_key_file(&public_path, pub_line.as_bytes(), request.overwrite)?;

    Ok(GeneratedKeyPair {
        name,
        private_key_path: private_path,
        public_key_path: public_path,
        public_key,
        comment,
        fingerprint,
        encrypted,
    })
}

/// Reads and validates an OpenSSH public key line either from `<path>.pub` or directly from
/// an OpenSSH private key file (including passphrase-encrypted private keys).
pub fn read_public_key(key_path: &Path) -> Result<PublicKeyInfo, KeygenError> {
    let (candidate_pub, is_explicit_pub) = if key_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pub"))
    {
        (key_path.to_path_buf(), true)
    } else {
        (public_path_for(key_path), false)
    };

    if candidate_pub.is_file() {
        let raw = fs::read_to_string(&candidate_pub)?;
        let line = raw
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .ok_or_else(|| {
                KeygenError::Crypto(format!(
                    "Public key file {} is empty.",
                    candidate_pub.display()
                ))
            })?;
        let parsed = PublicKey::from_openssh(line)
            .map_err(|err| KeygenError::Crypto(format!("Invalid OpenSSH public key: {err}")))?;
        let canonical = parsed
            .to_openssh()
            .map_err(|err| KeygenError::Crypto(err.to_string()))?;
        return Ok(PublicKeyInfo {
            public_key: canonical,
            algorithm: parsed.algorithm().as_str().to_owned(),
            fingerprint: parsed.fingerprint(HashAlg::Sha256).to_string(),
            comment: parsed.comment().to_string(),
            public_key_path: Some(candidate_pub),
        });
    }

    if is_explicit_pub {
        return Err(KeygenError::InvalidInput(format!(
            "Public key file not found: {}",
            key_path.display()
        )));
    }

    // Fall back to reading the unencrypted public-key section from the OpenSSH private key.
    let private_key = PrivateKey::read_openssh_file(key_path).map_err(|err| {
        KeygenError::Crypto(format!(
            "Could not extract public key from {}: {err}",
            key_path.display()
        ))
    })?;
    let pub_key = private_key.public_key();
    let canonical = pub_key
        .to_openssh()
        .map_err(|err| KeygenError::Crypto(err.to_string()))?;
    Ok(PublicKeyInfo {
        public_key: canonical,
        algorithm: pub_key.algorithm().as_str().to_owned(),
        fingerprint: pub_key.fingerprint(HashAlg::Sha256).to_string(),
        comment: pub_key.comment().to_string(),
        public_key_path: None,
    })
}

fn ensure_ssh_directory(dir: &Path) -> Result<(), KeygenError> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn write_private_key_file(
    path: &Path,
    contents: &[u8],
    overwrite: bool,
) -> Result<(), KeygenError> {
    let mut options = OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.flush()?;
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|err| KeygenError::Permissions(err.to_string()))?;
    }
    #[cfg(windows)]
    {
        restrict_windows_private_key_acl(path)?;
    }
    Ok(())
}

fn write_public_key_file(path: &Path, contents: &[u8], overwrite: bool) -> Result<(), KeygenError> {
    let mut options = OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.flush()?;
    Ok(())
}

#[cfg(windows)]
fn restrict_windows_private_key_acl(path: &Path) -> Result<(), KeygenError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let username = std::env::var("USERNAME")
        .ok()
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .ok_or_else(|| {
            KeygenError::Permissions("USERNAME environment variable is unset.".into())
        })?;
    let grant = format!("{username}:(F)");
    let output = std::process::Command::new("icacls")
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(grant)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| KeygenError::Permissions(err.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KeygenError::Permissions(format!(
            "icacls failed: {}",
            stderr.trim()
        )));
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeployKeyOutcome {
    Added,
    AlreadyPresent,
    HostKeyPrompt {
        endpoint: String,
        algorithm: String,
        fingerprint: String,
    },
    CredentialPrompt {
        endpoint: String,
        prompt: &'static str,
    },
}

pub struct DeployKeyParams {
    pub host: Host,
    pub saved_id: Option<RecordId>,
    pub jump_host_id: Option<String>,
    pub public_key_line: String,
    pub vault_path: Option<PathBuf>,
    pub keepalive_seconds: u64,
    pub trust_unknown_host_key: bool,
    pub inline_secret: Option<Secret>,
}

/// Deploys an OpenSSH public key line to a target host via `rsterm`'s existing `russh` engine
/// (honoring folder defaults, `ProxyJump`, `known_hosts` TOFU, and password/key/agent auth).
pub async fn deploy_public_key_to_host(
    params: DeployKeyParams,
) -> Result<DeployKeyOutcome, KeygenError> {
    deploy_public_key_with_vault(
        params.host,
        params.saved_id,
        params.jump_host_id,
        &params.public_key_line,
        VaultAccess::native(params.vault_path),
        params.keepalive_seconds,
        params.trust_unknown_host_key,
        params.inline_secret,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn deploy_public_key_with_vault(
    host: Host,
    saved_id: Option<RecordId>,
    jump_host_id: Option<String>,
    public_key_line: &str,
    vault: VaultAccess,
    keepalive_seconds: u64,
    trust_unknown_host_key: bool,
    inline_secret: Option<Secret>,
) -> Result<DeployKeyOutcome, KeygenError> {
    let parsed_pub = PublicKey::from_openssh(public_key_line.trim())
        .map_err(|err| KeygenError::InvalidInput(format!("Invalid OpenSSH public key: {err}")))?;
    let canonical_pub = parsed_pub
        .to_openssh()
        .map_err(|err| KeygenError::Crypto(err.to_string()))?;

    let (events_tx, mut events_rx) = mpsc::channel::<SessionEvent>(24);
    let trace = TraceCollector::new();
    let keepalive = (keepalive_seconds > 0).then(|| Duration::from_secs(keepalive_seconds));

    let prompt_outcome = Arc::new(std::sync::Mutex::new(None::<DeployKeyOutcome>));
    let prompt_slot = prompt_outcome.clone();
    let mut remaining_secret = inline_secret.clone();

    let pump = tokio::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            match event {
                SessionEvent::HostKey(challenge) => {
                    if trust_unknown_host_key {
                        let _ = challenge.decision.send(true);
                    } else {
                        if let Ok(mut guard) = prompt_slot.lock()
                            && guard.is_none()
                        {
                            *guard = Some(DeployKeyOutcome::HostKeyPrompt {
                                endpoint: challenge.endpoint,
                                algorithm: challenge.key.algorithm,
                                fingerprint: challenge.key.fingerprint,
                            });
                        }
                        let _ = challenge.decision.send(false);
                    }
                }
                SessionEvent::Credential(challenge) => {
                    if let Some(secret) = remaining_secret.take() {
                        let _ = challenge.decision.send(Some(secret));
                    } else {
                        if let Ok(mut guard) = prompt_slot.lock()
                            && guard.is_none()
                        {
                            *guard = Some(DeployKeyOutcome::CredentialPrompt {
                                endpoint: challenge.endpoint,
                                prompt: challenge.kind.label(),
                            });
                        }
                        let _ = challenge.decision.send(None);
                    }
                }
                _ => {}
            }
        }
    });

    let request = ConnectionRequest {
        host,
        saved_id,
        jump_host_id,
        startup_command: None,
        inline_secret,
        probe: false,
    };

    let connect_result = client::connect(request, vault, keepalive, events_tx, trace).await;
    pump.abort();

    if let Ok(mut guard) = prompt_outcome.lock()
        && let Some(outcome) = guard.take()
    {
        return Ok(outcome);
    }

    let connection = connect_result
        .map_err(|err| KeygenError::Deploy(sanitize_trace_message(&err.to_string())))?;

    let mut stdin_payload = canonical_pub;
    stdin_payload.push('\n');
    let (exit_code, stdout, stderr) = connection
        .exec_with_stdin(COPY_ID_REMOTE_COMMAND, stdin_payload.as_bytes())
        .await
        .map_err(|err| KeygenError::Deploy(sanitize_trace_message(&err.to_string())))?;

    if stdout.contains(COPY_ID_ALREADY_PRESENT_MARKER) {
        return Ok(DeployKeyOutcome::AlreadyPresent);
    }
    if stdout.contains(COPY_ID_ADDED_MARKER) {
        return Ok(DeployKeyOutcome::Added);
    }
    if exit_code != 0 {
        let detail = stderr.trim();
        return Err(KeygenError::Deploy(if detail.is_empty() {
            format!("Remote authorized_keys update failed with exit code {exit_code}.")
        } else {
            format!("Remote authorized_keys update failed (exit {exit_code}): {detail}")
        }));
    }
    Err(KeygenError::Deploy(
        "Remote host did not confirm whether the key was installed.".into(),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use russh::{
        Channel, ChannelId, MethodSet,
        keys::{PrivateKey, PublicKey, ssh_key::private::Ed25519Keypair},
        server::{self, Auth, Msg, Server as _, Session},
    };
    use tokio::net::TcpListener;

    use crate::{
        domain::host::{AuthMethod, Host},
        storage::{keyring::MemorySecretStore, vault::Vault},
    };

    use super::*;

    #[test]
    fn ed25519_keygen_unencrypted_and_encrypted_round_trip_permissions_and_overwrite_guard() {
        let dir = std::env::temp_dir().join(format!(
            "rsterm-keygen-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        // 1. Unencrypted ed25519 key
        let plain = generate_ed25519_key(GenerateKeyRequest {
            name: "id_ed25519_plain".into(),
            directory: Some(dir.clone()),
            comment: "ops@rsterm-test".into(),
            passphrase: None,
            overwrite: false,
        })
        .expect("generate unencrypted ed25519 key");

        assert!(!plain.encrypted);
        assert!(plain.private_key_path.is_file());
        assert!(plain.public_key_path.is_file());
        assert!(plain.public_key.starts_with("ssh-ed25519 "));
        assert!(plain.public_key.ends_with(" ops@rsterm-test"));
        assert!(plain.fingerprint.starts_with("SHA256:"));

        let parsed_priv = PrivateKey::read_openssh_file(&plain.private_key_path).unwrap();
        assert!(!parsed_priv.is_encrypted());
        let parsed_pub = PublicKey::from_openssh(&plain.public_key).unwrap();
        assert_eq!(parsed_priv.public_key().key_data(), parsed_pub.key_data());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&plain.private_key_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Silent overwrite refused by default
        let dup_err = generate_ed25519_key(GenerateKeyRequest {
            name: "id_ed25519_plain".into(),
            directory: Some(dir.clone()),
            comment: "ops@rsterm-test".into(),
            passphrase: None,
            overwrite: false,
        })
        .unwrap_err();
        assert!(matches!(dup_err, KeygenError::AlreadyExists(_)));

        // 2. Passphrase-encrypted ed25519 key (OpenSSH bcrypt KDF)
        let enc = generate_ed25519_key(GenerateKeyRequest {
            name: "id_ed25519_enc".into(),
            directory: Some(dir.clone()),
            comment: "secure@rsterm-test".into(),
            passphrase: Some(Zeroizing::new("correct-horse-battery-staple".into())),
            overwrite: false,
        })
        .expect("generate encrypted ed25519 key");

        assert!(enc.encrypted);
        let enc_priv = PrivateKey::read_openssh_file(&enc.private_key_path).unwrap();
        assert!(enc_priv.is_encrypted());
        assert!(enc_priv.decrypt("wrong-passphrase").is_err());
        let decrypted = enc_priv.decrypt("correct-horse-battery-staple").unwrap();
        assert!(!decrypted.is_encrypted());

        // Reading public key succeeds even if .pub file is removed (extracts from encrypted OpenSSH header)
        fs::remove_file(&enc.public_key_path).unwrap();
        let extracted = read_public_key(&enc.private_key_path).unwrap();
        assert_eq!(extracted.public_key, enc.public_key);
        assert_eq!(extracted.fingerprint, enc.fingerprint);

        let _ = fs::remove_dir_all(&dir);
    }

    struct CopyIdServer {
        authorized_keys: Arc<Mutex<Vec<String>>>,
        password: String,
    }

    struct CopyIdHandler {
        authorized_keys: Arc<Mutex<Vec<String>>>,
        password: String,
        channels: HashMap<ChannelId, Vec<u8>>,
        is_copy_id: HashMap<ChannelId, bool>,
    }

    impl server::Server for CopyIdServer {
        type Handler = CopyIdHandler;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self::Handler {
            CopyIdHandler {
                authorized_keys: self.authorized_keys.clone(),
                password: self.password.clone(),
                channels: HashMap::new(),
                is_copy_id: HashMap::new(),
            }
        }
    }

    impl server::Handler for CopyIdHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            password: &str,
        ) -> Result<Auth, Self::Error> {
            if password == self.password {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::Reject {
                    proceed_with_methods: Some(MethodSet::from(&[russh::MethodKind::Password][..])),
                    partial_success: false,
                })
            }
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: russh::server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            self.channels.insert(channel.id(), Vec::new());
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let cmd = String::from_utf8_lossy(data);
            assert!(cmd.contains("authorized_keys"));
            self.is_copy_id.insert(channel, true);
            session.channel_success(channel)?;
            Ok(())
        }

        async fn data(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Some(buf) = self.channels.get_mut(&channel) {
                buf.extend_from_slice(data);
            }
            Ok(())
        }

        async fn channel_eof(
            &mut self,
            channel: ChannelId,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if self.is_copy_id.remove(&channel).unwrap_or(false) {
                let raw = self.channels.remove(&channel).unwrap_or_default();
                let line = String::from_utf8_lossy(&raw).trim().to_owned();
                let body: String = line
                    .split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut keys = self.authorized_keys.lock().unwrap();
                let already = keys.iter().any(|existing| existing.contains(&body));
                let marker = if already {
                    format!("{COPY_ID_ALREADY_PRESENT_MARKER}\n")
                } else {
                    keys.push(line);
                    format!("{COPY_ID_ADDED_MARKER}\n")
                };
                session.data(channel, marker.into_bytes())?;
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn loopback_ssh_copy_id_deploys_key_and_is_idempotent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let authorized_keys = Arc::new(Mutex::new(Vec::<String>::new()));

        let config = Arc::new(server::Config {
            keys: vec![PrivateKey::from(Ed25519Keypair::from_seed(&[7u8; 32]))],
            ..Default::default()
        });
        let mut srv = CopyIdServer {
            authorized_keys: authorized_keys.clone(),
            password: "loopback-password".into(),
        };
        let server_task = tokio::spawn(async move {
            let _ = srv.run_on_socket(config, &listener).await;
        });

        let dir = std::env::temp_dir().join(format!(
            "rsterm-copyid-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let generated = generate_ed25519_key(GenerateKeyRequest {
            name: "id_ed25519_deploy".into(),
            directory: Some(dir.clone()),
            comment: "deploy@rsterm".into(),
            passphrase: None,
            overwrite: false,
        })
        .unwrap();

        let db_path = dir.join("vault.sqlite3");
        let secrets = Arc::new(MemorySecretStore::default());
        let _ = Vault::open(&db_path, secrets.clone()).unwrap();
        let vault_access = VaultAccess(Arc::new({
            let db_path = db_path.clone();
            let secrets = secrets.clone();
            move || Vault::open(&db_path, secrets.clone())
        }));

        let host = Host {
            alias: "loopback-deploy".into(),
            address: "127.0.0.1".into(),
            user: Some("ops".into()),
            port,
            auth: AuthMethod::Password,
            ..Host::default()
        };

        // First attempt without trusting unknown host key must prompt TOFU!
        let prompt = deploy_public_key_with_vault(
            host.clone(),
            None,
            None,
            &generated.public_key,
            vault_access.clone(),
            0,
            false,
            Some(Zeroizing::new(b"loopback-password".to_vec())),
        )
        .await
        .unwrap();
        assert!(matches!(prompt, DeployKeyOutcome::HostKeyPrompt { .. }));

        // Second attempt with trust_unknown_host_key=true adds the key
        let added = deploy_public_key_with_vault(
            host.clone(),
            None,
            None,
            &generated.public_key,
            vault_access.clone(),
            0,
            true,
            Some(Zeroizing::new(b"loopback-password".to_vec())),
        )
        .await
        .unwrap();
        assert_eq!(added, DeployKeyOutcome::Added);
        assert_eq!(authorized_keys.lock().unwrap().len(), 1);

        // Third attempt (host key is now trusted in known_hosts) is idempotent: AlreadyPresent, still 1 line!
        let second = deploy_public_key_with_vault(
            host,
            None,
            None,
            &generated.public_key,
            vault_access,
            0,
            false,
            Some(Zeroizing::new(b"loopback-password".to_vec())),
        )
        .await
        .unwrap();
        assert_eq!(second, DeployKeyOutcome::AlreadyPresent);
        assert_eq!(authorized_keys.lock().unwrap().len(), 1);

        server_task.abort();
        let _ = fs::remove_dir_all(&dir);
    }
}
