use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use russh::{
    Channel,
    client::{Handle, Msg},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::JoinSet,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::domain::forward::{Destination, ForwardKind, ForwardRule};

use super::{client::SshHandler, runtime::SessionAccess};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_STREAMS: usize = 64;

#[derive(Clone, Debug)]
pub enum TunnelState {
    Starting,
    Active(SocketAddr),
    Stopped,
    Failed(String),
}

pub struct TunnelControl(CancellationToken);

impl TunnelControl {
    pub fn stop(&self) {
        self.0.cancel();
    }
}

impl Drop for TunnelControl {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Default)]
pub(super) struct ForwardRoutes(Arc<Mutex<HashMap<(String, u32), RemoteRoute>>>);

#[derive(Clone)]
pub(super) struct RemoteRoute {
    pub destination: Destination,
    pub canceled: CancellationToken,
    pub slots: Arc<Semaphore>,
}

impl ForwardRoutes {
    pub fn get(&self, address: &str, port: u32) -> Option<RemoteRoute> {
        self.0
            .lock()
            .unwrap()
            .get(&(address.to_owned(), port))
            .cloned()
    }
}

impl SessionAccess {
    pub fn start_tunnel(
        &self,
        rule: ForwardRule,
    ) -> Option<(TunnelControl, watch::Receiver<TunnelState>)> {
        let connection = self.connection()?;
        let (updates, receiver) = watch::channel(TunnelState::Starting);
        let control = CancellationToken::new();
        let stop = control.clone();
        let lifetime = connection.lifetime.clone();
        let handle = connection.handle.clone();
        let routes = connection.routes.clone();
        self.runtime.spawn(async move {
            let result = async {
                rule.validate().map_err(io::Error::other)?;
                match rule.kind {
                    ForwardKind::Local | ForwardKind::Dynamic => {
                        local_listener(handle, rule, &updates, &stop, &lifetime).await
                    }
                    ForwardKind::Remote => {
                        remote_listener(handle, routes, rule, &updates, &stop, &lifetime).await
                    }
                }
            }
            .await;
            updates.send_replace(match result {
                Ok(()) => TunnelState::Stopped,
                Err(error) => TunnelState::Failed(error.to_string()),
            });
        });
        Some((TunnelControl(control), receiver))
    }
}

async fn local_listener(
    handle: Arc<Handle<SshHandler>>,
    rule: ForwardRule,
    updates: &watch::Sender<TunnelState>,
    stop: &CancellationToken,
    lifetime: &CancellationToken,
) -> io::Result<()> {
    let listener = TcpListener::bind(SocketAddr::new(rule.bind_ip, rule.bind_port)).await?;
    if stop.is_cancelled() || lifetime.is_cancelled() {
        return Ok(());
    }
    updates.send_replace(TunnelState::Active(listener.local_addr()?));
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            _ = lifetime.cancelled() => return Ok(()),
            _ = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept(), if connections.len() < MAX_STREAMS => {
                let (stream, origin) = accepted?;
                let handle = handle.clone();
                let destination = rule.destination.clone();
                connections.spawn(async move {
                    let _ = forward_connection(&handle, stream, origin, destination).await;
                });
            }
        }
    }
}

async fn forward_connection(
    handle: &Handle<SshHandler>,
    mut stream: TcpStream,
    origin: SocketAddr,
    destination: Option<Destination>,
) -> io::Result<()> {
    let socks = destination.is_none();
    let destination = match destination {
        Some(destination) => destination,
        None => timeout(REQUEST_TIMEOUT, socks_destination(&mut stream)).await??,
    };
    let channel = timeout(
        REQUEST_TIMEOUT,
        handle.channel_open_direct_tcpip(
            destination.host,
            destination.port.into(),
            origin.ip().to_string(),
            origin.port().into(),
        ),
    )
    .await;
    let channel = match channel {
        Ok(Ok(channel)) => channel,
        _ => {
            if socks {
                stream.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            }
            return Err(io::Error::other(
                "The SSH server could not open the forward destination.",
            ));
        }
    };
    if socks {
        stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    }
    relay(stream, channel).await
}

pub(super) async fn relay(mut stream: TcpStream, channel: Channel<Msg>) -> io::Result<()> {
    copy_bidirectional(&mut stream, &mut channel.into_stream()).await?;
    Ok(())
}

async fn remote_listener(
    handle: Arc<Handle<SshHandler>>,
    routes: ForwardRoutes,
    rule: ForwardRule,
    updates: &watch::Sender<TunnelState>,
    stop: &CancellationToken,
    lifetime: &CancellationToken,
) -> io::Result<()> {
    let address = rule.bind_ip.to_string();
    let port = u32::from(rule.bind_port);
    let requested = timeout(REQUEST_TIMEOUT, handle.tcpip_forward(address.clone(), port)).await;
    let allocated = match requested {
        Ok(Ok(port)) => port,
        Ok(Err(_)) if lifetime.is_cancelled() => return Ok(()),
        Ok(Err(error)) => return Err(io::Error::other(error)),
        Err(error) => {
            // The request may still succeed server-side. Closing the connection clears an
            // unknown listener, including automatically allocated ports whose reply was lost.
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "")
                .await;
            return Err(error.into());
        }
    };
    let port = if allocated == 0 { port } else { allocated };
    let socket = SocketAddr::new(rule.bind_ip, u16::try_from(port).map_err(io::Error::other)?);
    let key = (address.clone(), port);
    let route = RemoteRoute {
        destination: rule
            .destination
            .ok_or_else(|| io::Error::other("Missing remote forward destination."))?,
        canceled: lifetime.child_token(),
        slots: Arc::new(Semaphore::new(MAX_STREAMS)),
    };
    {
        let mut routes = routes.0.lock().unwrap();
        if routes.contains_key(&key) {
            return Err(io::Error::other(
                "A remote forward already uses this address.",
            ));
        }
        routes.insert(key.clone(), route.clone());
    }
    updates.send_replace(TunnelState::Active(socket));
    tokio::select! {
        _ = stop.cancelled() => {}
        _ = lifetime.cancelled() => {}
    }
    route.canceled.cancel();
    routes.0.lock().unwrap().remove(&key);
    if !lifetime.is_cancelled() {
        match timeout(REQUEST_TIMEOUT, handle.cancel_tcpip_forward(address, port)).await {
            Ok(Ok(())) => {}
            _ => {
                // A server refusing cancellation may keep the listener. Closing its SSH
                // connection is the only way to guarantee the requested teardown.
                let _ = handle
                    .disconnect(russh::Disconnect::ByApplication, "", "")
                    .await;
                return Err(io::Error::other(
                    "The server did not confirm cancellation of the remote forward.",
                ));
            }
        }
    }
    Ok(())
}

async fn socks_destination(stream: &mut TcpStream) -> io::Result<Destination> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    let mut methods = vec![0; usize::from(greeting[1])];
    stream.read_exact(&mut methods).await?;
    if greeting[0] != 5 || !methods.contains(&0) {
        stream.write_all(&[5, 255]).await?;
        return Err(io::Error::other(
            "SOCKS5 requires the no-authentication method.",
        ));
    }
    stream.write_all(&[5, 0]).await?;

    let mut request = [0; 4];
    stream.read_exact(&mut request).await?;
    if request[..3] != [5, 1, 0] {
        stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(io::Error::other("Only SOCKS5 TCP CONNECT is supported."));
    }
    let host = match request[3] {
        1 => {
            let mut address = [0; 4];
            stream.read_exact(&mut address).await?;
            Ipv4Addr::from(address).to_string()
        }
        3 => {
            let length = usize::from(stream.read_u8().await?);
            let mut address = vec![0; length];
            stream.read_exact(&mut address).await?;
            String::from_utf8(address).map_err(io::Error::other)?
        }
        4 => {
            let mut address = [0; 16];
            stream.read_exact(&mut address).await?;
            Ipv6Addr::from(address).to_string()
        }
        _ => {
            stream.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Err(io::Error::other("Unknown SOCKS5 address type."));
        }
    };
    let destination = Destination {
        host,
        port: stream.read_u16().await?,
    };
    if !destination.valid() {
        return Err(io::Error::other("Invalid SOCKS5 destination."));
    }
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn negotiates_socks5_and_preserves_a_dns_destination() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            socks_destination(&mut stream).await.unwrap()
        });
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(&[5, 1, 0]).await.unwrap();
        let mut response = [0; 2];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(response, [5, 0]);
        stream
            .write_all(b"\x05\x01\x00\x03\x09localhost\x1f\x90")
            .await
            .unwrap();
        assert_eq!(
            server.await.unwrap(),
            Destination {
                host: "localhost".into(),
                port: 8080
            }
        );
    }
}
