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
            session.exit_status_request(channel, 0)?;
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
    loop {
        let next = timeout(Duration::from_secs(8), events.messages.recv())
            .await
            .expect("timed out waiting for an SSH event")
            .expect("SSH event channel closed");
        if !matches!(next, SessionEvent::Trace(_)) {
            return next;
        }
    }
}

async fn raw_event(events: &mut SessionEvents) -> SessionEvent {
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
            keepalive_seconds: Arc::new(AtomicU64::new(0)),
            terminal_options: Arc::new(Mutex::new(TerminalOptions::default())),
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
                    jump_host_id: None,
                    startup_command: None,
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
            SessionEvent::State(ConnectionState::Exited)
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
                jump_host_id: None,
                startup_command: None,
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

#[test]
fn split_pane_opens_independent_pty_and_survives_closing_first_pane() {
    let runtime = SshRuntime::new(None).unwrap();
    let (client, _file) = test_client(&runtime);
    runtime.runtime.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sizes, mut size_rx) = mpsc::channel(8);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let handler = Fixture {
                sizes,
                relay_port: None,
            };
            let _ = server::run_stream(server_config(31), stream, handler)
                .await
                .unwrap()
                .await;
        });

        let (control1, mut events1) = client.start(
            ConnectionRequest {
                host: Host {
                    alias: "split-fixture".into(),
                    address: "127.0.0.1".into(),
                    user: Some("fixture".into()),
                    port,
                    auth: AuthMethod::Password,
                    ..Host::default()
                },
                saved_id: None,
                jump_host_id: None,
                startup_command: None,
                inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                probe: false,
            },
            TerminalSize::default(),
        );
        loop {
            match event(&mut events1).await {
                SessionEvent::HostKey(challenge) => challenge.decision.send(true).unwrap(),
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }
        assert_eq!(
            timeout(Duration::from_secs(5), size_rx.recv())
                .await
                .unwrap(),
            Some((80, 24))
        );

        let split_size = TerminalSize::measured(480.0, 270.0, 8.0, 18.0);
        let (control2, mut events2) = control1.split(split_size).expect("split active session");
        loop {
            match event(&mut events2).await {
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }
        assert_eq!(
            timeout(Duration::from_secs(5), size_rx.recv())
                .await
                .unwrap(),
            Some((60, 15))
        );

        control2.resize(TerminalSize::measured(560.0, 360.0, 8.0, 18.0));
        assert_eq!(
            timeout(Duration::from_secs(5), size_rx.recv())
                .await
                .unwrap(),
            Some((70, 20))
        );

        assert!(control2.command(TerminalCommand::Text("pane-two".into())));
        timeout(Duration::from_secs(5), async {
            loop {
                events2.frames.changed().await.unwrap();
                let sample = events2.frames.borrow_and_update();
                if let Some(frame) = sample.as_ref() {
                    let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
                    if text.contains("pane-two") {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();

        // Pane 1 must not receive bytes typed into pane 2.
        if let Some(frame1) = events1.frames.borrow().as_ref() {
            let text1: String = frame1.cells.iter().map(|cell| cell.ch).collect();
            assert!(!text1.contains("pane-two"));
        }

        // Closing pane 1 must keep the shared SSH connection and pane 2 alive.
        drop(control1);
        assert!(control2.command(TerminalCommand::Text("still-alive".into())));
        timeout(Duration::from_secs(5), async {
            loop {
                events2.frames.changed().await.unwrap();
                let sample = events2.frames.borrow_and_update();
                if let Some(frame) = sample.as_ref() {
                    let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
                    if text.contains("still-alive") {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();

        assert!(control2.command(TerminalCommand::Text("\x04".into())));
        assert!(matches!(
            event(&mut events2).await,
            SessionEvent::State(ConnectionState::Exited)
        ));
        drop(control2);
        let _ = timeout(Duration::from_secs(5), server).await;
    });
}

#[test]
fn loopback_executes_startup_command_and_captures_redacted_handshake_trace() {
    let runtime = SshRuntime::new(None).unwrap();
    let (client, _file) = test_client(&runtime);
    runtime.runtime.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sizes, _size_rx) = mpsc::channel(4);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let handler = Fixture {
                sizes,
                relay_port: None,
            };
            let _ = server::run_stream(server_config(61), stream, handler)
                .await
                .unwrap()
                .await;
        });

        let (control, mut events) = client.start(
            ConnectionRequest {
                host: Host {
                    alias: "startup-trace-test".into(),
                    address: "127.0.0.1".into(),
                    user: Some("fixture".into()),
                    port,
                    auth: AuthMethod::Password,
                    ..Host::default()
                },
                saved_id: None,
                jump_host_id: None,
                startup_command: Some("echo pass12-startup-ok".into()),
                inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                probe: false,
            },
            TerminalSize::default(),
        );

        let mut latest_trace = None;
        loop {
            match raw_event(&mut events).await {
                SessionEvent::HostKey(challenge) => challenge.decision.send(true).unwrap(),
                SessionEvent::Trace(trace) => latest_trace = Some(trace),
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }

        // Verify the startup command was written to the PTY channel and echoed back into the terminal frame.
        timeout(Duration::from_secs(5), async {
            loop {
                events.frames.changed().await.unwrap();
                let sample = events.frames.borrow_and_update();
                if let Some(frame) = sample.as_ref() {
                    let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
                    if text.contains("pass12-startup-ok") {
                        break;
                    }
                }
            }
        })
        .await
        .expect("startup command should execute once PTY shell opens");

        // Drain the post-startup trace update if present.
        if let Ok(Some(SessionEvent::Trace(trace))) =
            timeout(Duration::from_millis(200), events.messages.recv()).await
        {
            latest_trace = Some(trace);
        }

        let trace = latest_trace.expect("expected handshake trace events");
        let log = trace.format_log();
        assert!(log.contains("[tcp    ]"), "trace missing tcp stage:\n{log}");
        assert!(log.contains("[kex    ]"), "trace missing kex stage:\n{log}");
        assert!(
            log.contains("[hostkey]"),
            "trace missing hostkey stage:\n{log}"
        );
        assert!(
            log.contains("[auth   ]"),
            "trace missing auth stage:\n{log}"
        );
        assert!(log.contains("[pty    ]"), "trace missing pty stage:\n{log}");
        assert!(
            !log.contains("fixture-password"),
            "password must NEVER appear in trace:\n{log}"
        );

        assert!(control.command(TerminalCommand::Text("\x04".into())));
        let _ = event(&mut events).await;
        drop(control);
        let _ = timeout(Duration::from_secs(5), server).await;
    });
}

#[test]
fn local_and_socks5_tunnels_forward_traffic_and_tear_down_cleanly() {
    use crate::{
        domain::forward::{Destination, ForwardKind, ForwardRule},
        ssh::tunnels::TunnelState,
    };
    use std::net::{IpAddr, Ipv4Addr};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let runtime = SshRuntime::new(None).unwrap();
    let (client, _file) = test_client(&runtime);
    runtime.runtime.block_on(async {
        let echo_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let echo_port = echo_listener.local_addr().unwrap().port();
        let echo_server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = echo_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = socket.read(&mut buf).await
                        && n > 0
                    {
                        let _ = socket.write_all(&buf[..n]).await;
                    }
                });
            }
        });

        let ssh_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let ssh_port = ssh_listener.local_addr().unwrap().port();
        let (sizes, _size_rx) = mpsc::channel(4);
        let ssh_server = tokio::spawn(async move {
            let (stream, _) = ssh_listener.accept().await.unwrap();
            let handler = Fixture {
                sizes,
                relay_port: Some(echo_port),
            };
            let _ = server::run_stream(server_config(41), stream, handler)
                .await
                .unwrap()
                .await;
        });

        let (control, mut events) = client.start(
            ConnectionRequest {
                host: Host {
                    alias: "tunnel-fixture".into(),
                    address: "127.0.0.1".into(),
                    user: Some("fixture".into()),
                    port: ssh_port,
                    auth: AuthMethod::Password,
                    ..Host::default()
                },
                saved_id: None,
                jump_host_id: None,
                startup_command: None,
                inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                probe: false,
            },
            TerminalSize::default(),
        );
        loop {
            match event(&mut events).await {
                SessionEvent::HostKey(challenge) => challenge.decision.send(true).unwrap(),
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }

        // Local (-L) forward lifecycle.
        let local_rule = ForwardRule {
            name: "echo-local".into(),
            host: None,
            kind: ForwardKind::Local,
            bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            bind_port: 0,
            destination: Some(Destination {
                host: "127.0.0.1".into(),
                port: echo_port,
            }),
        };
        let (local_ctrl, mut local_rx) = control.access().start_tunnel(local_rule).unwrap();
        let local_addr = timeout(Duration::from_secs(5), async {
            loop {
                if let TunnelState::Active(addr) = *local_rx.borrow_and_update() {
                    return addr;
                }
                local_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(local_addr.ip().is_loopback());

        let mut stream = TcpStream::connect(local_addr).await.unwrap();
        stream.write_all(b"hello-local").await.unwrap();
        let mut reply = [0u8; 11];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"hello-local");
        drop(stream);

        local_ctrl.stop();
        timeout(Duration::from_secs(5), async {
            loop {
                if matches!(*local_rx.borrow_and_update(), TunnelState::Stopped) {
                    return;
                }
                local_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();

        // Dynamic SOCKS5 (-D) forward lifecycle + teardown on SSH disconnect.
        let socks_rule = ForwardRule {
            name: "socks-local".into(),
            host: None,
            kind: ForwardKind::Dynamic,
            bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            bind_port: 0,
            destination: None,
        };
        let (_socks_ctrl, mut socks_rx) = control.access().start_tunnel(socks_rule).unwrap();
        let socks_addr = timeout(Duration::from_secs(5), async {
            loop {
                if let TunnelState::Active(addr) = *socks_rx.borrow_and_update() {
                    return addr;
                }
                socks_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        let mut socks = TcpStream::connect(socks_addr).await.unwrap();
        socks.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        socks.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        let mut connect_req = vec![5, 1, 0, 1, 127, 0, 0, 1];
        connect_req.extend_from_slice(&echo_port.to_be_bytes());
        socks.write_all(&connect_req).await.unwrap();
        let mut connect_resp = [0u8; 10];
        socks.read_exact(&mut connect_resp).await.unwrap();
        assert_eq!(connect_resp[..2], [5, 0]);
        socks.write_all(b"hello-socks").await.unwrap();
        let mut socks_reply = [0u8; 11];
        socks.read_exact(&mut socks_reply).await.unwrap();
        assert_eq!(&socks_reply, b"hello-socks");
        drop(socks);

        // Dropping the SSH session must cleanly tear down the active tunnel.
        drop(control);
        timeout(Duration::from_secs(5), async {
            loop {
                if matches!(*socks_rx.borrow_and_update(), TunnelState::Stopped) {
                    return;
                }
                socks_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();

        echo_server.abort();
        let _ = timeout(Duration::from_secs(5), ssh_server).await;
    });
}

#[test]
fn clean_exit_distinguishes_pane_and_tab_close_from_unexpected_transport_drop() {
    use crate::domain::panes::{PaneTree, SplitAxis};

    let runtime = SshRuntime::new(None).unwrap();
    let (client, _file) = test_client(&runtime);
    runtime.runtime.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sizes, _size_rx) = mpsc::channel(8);
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let handler = Fixture {
                    sizes: sizes.clone(),
                    relay_port: None,
                };
                let _ = server::run_stream(server_config(51), stream, handler)
                    .await
                    .unwrap()
                    .await;
            }
        });

        let start = || {
            client.start(
                ConnectionRequest {
                    host: Host {
                        alias: "exit-fixture".into(),
                        address: "127.0.0.1".into(),
                        user: Some("fixture".into()),
                        port,
                        auth: AuthMethod::Password,
                        ..Host::default()
                    },
                    saved_id: None,
                    jump_host_id: None,
                    startup_command: None,
                    inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                    probe: false,
                },
                TerminalSize::default(),
            )
        };

        // 1. Multi-pane tab: clean exit on pane 2 closes only pane 2; clean exit on last pane closes the tab.
        let (control1, mut events1) = start();
        loop {
            match event(&mut events1).await {
                SessionEvent::HostKey(challenge) => challenge.decision.send(true).unwrap(),
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }
        let (control2, mut events2) = control1.split(TerminalSize::default()).unwrap();
        loop {
            match event(&mut events2).await {
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }
        let mut tree = PaneTree::Leaf(1);
        assert!(tree.split(1, 2, SplitAxis::Horizontal));

        assert!(control2.command(TerminalCommand::Text("\x04".into())));
        assert!(matches!(
            event(&mut events2).await,
            SessionEvent::State(ConnectionState::Exited)
        ));
        drop(control2);
        // Removing pane 2 leaves pane 1 alive in the tab.
        assert_eq!(tree.remove(2), Some(1));
        assert!(control1.command(TerminalCommand::Text("pane1-ok".into())));
        timeout(Duration::from_secs(5), async {
            loop {
                events1.frames.changed().await.unwrap();
                let sample = events1.frames.borrow_and_update();
                if let Some(frame) = sample.as_ref() {
                    let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
                    if text.contains("pane1-ok") {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();

        // Clean exit on the last pane signals Exited and removes the final leaf (closing the tab).
        assert!(control1.command(TerminalCommand::Text("\x04".into())));
        assert!(matches!(
            event(&mut events1).await,
            SessionEvent::State(ConnectionState::Exited)
        ));
        assert_eq!(tree.remove(1), None);
        drop(control1);

        // 2. Unexpected transport drop (TCP connection severed mid-session) must emit Failed, NOT Exited.
        let proxy_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_port = proxy_listener.local_addr().unwrap().port();
        let proxy = tokio::spawn(async move {
            let (mut client_side, _) = proxy_listener.accept().await.unwrap();
            let mut server_side = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client_side, &mut server_side).await;
        });
        let (_control_drop, mut events_drop) = client.start(
            ConnectionRequest {
                host: Host {
                    alias: "drop-fixture".into(),
                    address: "127.0.0.1".into(),
                    user: Some("fixture".into()),
                    port: proxy_port,
                    auth: AuthMethod::Password,
                    ..Host::default()
                },
                saved_id: None,
                jump_host_id: None,
                startup_command: None,
                inline_secret: Some(Zeroizing::new(b"fixture-password".to_vec())),
                probe: false,
            },
            TerminalSize::default(),
        );
        loop {
            match event(&mut events_drop).await {
                SessionEvent::HostKey(challenge) => challenge.decision.send(true).unwrap(),
                SessionEvent::State(ConnectionState::Connected(_)) => break,
                SessionEvent::State(ConnectionState::Failed(msg)) => panic!("{msg}"),
                _ => {}
            }
        }
        proxy.abort();
        let final_state = event(&mut events_drop).await;
        assert!(
            matches!(final_state, SessionEvent::State(ConnectionState::Failed(_))),
            "expected Failed on unexpected transport drop"
        );
        let _ = timeout(Duration::from_secs(5), server).await;
    });
}
