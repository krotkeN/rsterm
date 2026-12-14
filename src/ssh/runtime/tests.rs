use std::{path::PathBuf, sync::Arc, time::Duration};

use russh::{
    Channel, ChannelId, MethodKind, MethodSet, Pty,
    keys::{PrivateKey, ssh_key::private::Ed25519Keypair},
    server::{self, Auth, ChannelOpenHandle, Session},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use zeroize::Zeroizing;

use crate::{
    domain::host::{AuthMethod, Host, HostPlacement},
    storage::{
        keyring::MemorySecretStore,
        vault::{SecretChange, Vault},
    },
};

use super::*;

struct Fixture {
    sizes: mpsc::Sender<(u32, u32)>,
    relay_port: Option<u16>,
}

impl server::Handler for Fixture {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if (user, password) == ("fixture", "fixture-password") {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    #[allow(clippy::too_many_arguments)]
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<server::Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(relay_port) = self.relay_port else {
            return Ok(());
        };
        if host == "127.0.0.1" && port == u32::from(relay_port) {
            let mut socket = TcpStream::connect(("127.0.0.1", relay_port)).await?;
            reply.accept().await;
            tokio::spawn(async move {
                let _ =
                    tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut socket).await;
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(term, "xterm-256color");
        self.sizes.send((cols, rows)).await.unwrap();
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, b"\x1b[38;2;12;34;56mready\r\n".to_vec())?;
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _: ChannelId,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.sizes.send((cols, rows)).await.unwrap();
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.relay_port.is_some() {
            return Ok(());
        }
        if data == [4] {
            session.eof(channel)?;
            session.close(channel)?;
        } else {
            session.data(channel, data.to_vec())?;
        }
        Ok(())
    }
}

struct TestFile(PathBuf);

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn event(events: &mut SessionEvents) -> SessionEvent {
    timeout(Duration::from_secs(8), events.messages.recv())
        .await
        .expect("timed out waiting for an SSH event")
        .expect("SSH event channel closed")
}

fn test_client(runtime: &SshRuntime) -> (SshClient, TestFile) {
    let mut random = [0; 16];
    getrandom::fill(&mut random).unwrap();
    let file = TestFile(std::env::temp_dir().join(format!(
        "rsterm-ssh-test-{:032x}.db",
        u128::from_le_bytes(random)
    )));
    let path = file.0.clone();
    let secrets = Arc::new(MemorySecretStore::default());
    (
        SshClient {
            handle: runtime.runtime.handle().clone(),
            vault: VaultAccess(Arc::new(move || Vault::open(&path, secrets.clone()))),
            keepalive: None,
        },
        file,
    )
}

fn server_config(seed: u8) -> Arc<server::Config> {
    Arc::new(server::Config {
        methods: MethodSet::from([MethodKind::Password].as_slice()),
        auth_rejection_time: Duration::ZERO,
        keys: vec![PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))],
        ..Default::default()
    })
}

#[test]
fn loopback_pauses_for_trust_then_authenticates_resizes_and_detects_a_changed_key() {
    let runtime = SshRuntime::new(None).unwrap();
    let (client, _file) = test_client(&runtime);
    runtime.runtime.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (size_tx, mut size_rx) = mpsc::channel(4);
        let fixture = tokio::spawn(async move {
            for seed in [11, 12] {
                let (stream, _) = listener.accept().await.unwrap();
                let handler = Fixture {
                    sizes: size_tx.clone(),
                    relay_port: None,
                };
                let session = server::run_stream(server_config(seed), stream, handler)
                    .await
                    .unwrap();
                let _ = session.await;
            }
        });
        let start = || {
            client.start(
                ConnectionRequest {
                    host: Host {
                        alias: "test".into(),
                        address: "127.0.0.1".into(),
                        user: Some("fixture".into()),
                        port,
                        auth: AuthMethod::Password,
                        ..Host::default()
                    },
                    saved_id: None,
                    inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                    probe: false,
                },
                TerminalSize::default(),
            )
        };

        let (control, mut events) = start();
        assert!(matches!(
            event(&mut events).await,
            SessionEvent::State(ConnectionState::Connecting)
        ));
        assert!(matches!(
            event(&mut events).await,
            SessionEvent::State(ConnectionState::WaitingForHostKey)
        ));
        let SessionEvent::HostKey(challenge) = event(&mut events).await else {
            panic!("missing trust prompt");
        };
        assert!(challenge.key.fingerprint.starts_with("SHA256:"));
        assert!(
            timeout(Duration::from_millis(50), events.messages.recv())
                .await
                .is_err()
        );
        challenge.decision.send(true).unwrap();
        assert!(matches!(
            event(&mut events).await,
            SessionEvent::State(ConnectionState::Connecting)
        ));
        assert!(matches!(
            event(&mut events).await,
            SessionEvent::State(ConnectionState::Authenticating)
        ));
        let SessionEvent::State(ConnectionState::Connected(info)) = event(&mut events).await else {
            panic!("missing connected state");
        };
        assert_eq!(info.authentication, Authentication::Password);
        assert!(matches!(
            control.sftp().open().await,
            Err(crate::ssh::sftp::SftpError::Unavailable)
        ));
        assert_eq!(
            timeout(Duration::from_secs(5), size_rx.recv())
                .await
                .unwrap(),
            Some((80, 24))
        );

        control.resize(TerminalSize::measured(800.0, 540.0, 8.0, 18.0));
        assert_eq!(
            timeout(Duration::from_secs(5), size_rx.recv())
                .await
                .unwrap(),
            Some((100, 30))
        );
        assert!(control.command(TerminalCommand::Text("echoed".into())));
        timeout(Duration::from_secs(5), async {
            loop {
                events.frames.changed().await.unwrap();
                let sample = events.frames.borrow_and_update();
                if let Some(frame) = sample.as_ref() {
                    let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
                    if text.contains("echoed") {
                        assert!(text.contains("ready"));
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();

        assert!(control.command(TerminalCommand::Text("\x04".into())));
        assert!(matches!(
            event(&mut events).await,
            SessionEvent::State(ConnectionState::Disconnected)
        ));
        let (_control, mut events) = start();
        assert!(matches!(
            event(&mut events).await,
            SessionEvent::State(ConnectionState::Connecting)
        ));
        let SessionEvent::State(ConnectionState::Failed(message)) = event(&mut events).await else {
            panic!("changed key was not rejected");
        };
        assert!(message.contains("host key changed"), "{message}");
        timeout(Duration::from_secs(5), fixture)
            .await
            .unwrap()
            .unwrap();
    });
}

#[test]
fn probe_authenticates_through_a_jump_and_verifies_both_server_keys() {
    let runtime = SshRuntime::new(None).unwrap();
    let (client, _file) = test_client(&runtime);
    runtime.runtime.block_on(async {
        let jump = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let target = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let jump_port = jump.local_addr().unwrap().port();
        let target_port = target.local_addr().unwrap().port();
        let (sizes, mut size_rx) = mpsc::channel(1);
        let fixtures = [jump, target]
            .into_iter()
            .zip([(21, Some(target_port)), (22, None)]);
        let servers: Vec<_> = fixtures
            .map(|(listener, (seed, relay_port))| {
                let handler = Fixture {
                    sizes: sizes.clone(),
                    relay_port,
                };
                tokio::spawn(async move {
                    let (stream, _) = listener.accept().await.unwrap();
                    let _ = server::run_stream(server_config(seed), stream, handler)
                        .await
                        .unwrap()
                        .await;
                })
            })
            .collect();
        drop(sizes);

        let host = Host {
            alias: "test-bastion".into(),
            address: "127.0.0.1".into(),
            user: Some("fixture".into()),
            port: jump_port,
            auth: AuthMethod::Password,
            ..Host::default()
        };
        (client.vault.0)()
            .unwrap()
            .save_host(None, host, &HostPlacement::default(), SecretChange::Keep)
            .unwrap();
        let (_control, mut events) = client.start(
            ConnectionRequest {
                host: Host {
                    alias: "test-target".into(),
                    address: "127.0.0.1".into(),
                    user: Some("fixture".into()),
                    port: target_port,
                    auth: AuthMethod::Password,
                    proxy_jump: vec!["test-bastion".into()],
                    ..Host::default()
                },
                saved_id: None,
                inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                probe: true,
            },
            TerminalSize::default(),
        );
        let mut verified = Vec::new();
        loop {
            match event(&mut events).await {
                SessionEvent::HostKey(challenge) => {
                    verified.push(challenge.key.port);
                    challenge.decision.send(true).unwrap();
                }
                SessionEvent::Credential(challenge) => {
                    assert_eq!(challenge.endpoint, format!("fixture@127.0.0.1:{jump_port}"));
                    challenge
                        .decision
                        .send(Some(Zeroizing::new(b"fixture-password".to_vec())))
                        .unwrap();
                }
                SessionEvent::State(ConnectionState::Connected(info)) => {
                    assert_eq!(info.authentication, Authentication::Password);
                    break;
                }
                SessionEvent::State(ConnectionState::Failed(message)) => panic!("{message}"),
                _ => {}
            }
        }
        assert_eq!(verified, [jump_port, target_port]);
        for server in servers {
            timeout(Duration::from_secs(5), server)
                .await
                .unwrap()
                .unwrap();
        }
        assert_eq!(size_rx.recv().await, None);
    });
}
