use std::net::IpAddr;

use rsterm::{
    domain::forward::{Destination, ForwardKind, ForwardRule},
    ssh::tunnels::{TunnelControl, TunnelState},
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::{
    FfiResult, RstermBytes, guard,
    session::{RstermSessionHandle, with_session},
    utf8,
};

pub(crate) struct ActiveTunnel {
    pub id: u64,
    pub name: String,
    pub kind: ForwardKind,
    pub bind_ip: String,
    pub bind_port: u16,
    pub destination_host: Option<String>,
    pub destination_port: Option<u16>,
    pub _control: TunnelControl,
    pub state: watch::Receiver<TunnelState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartForwardRequest {
    name: String,
    kind: String,
    bind_ip: String,
    bind_port: u16,
    destination_host: Option<String>,
    destination_port: Option<u16>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActiveForwardDto {
    pub id: u64,
    pub name: String,
    pub kind: &'static str,
    pub bind_ip: String,
    pub bind_port: u16,
    pub bound_address: Option<String>,
    pub destination_host: Option<String>,
    pub destination_port: Option<u16>,
    pub state: &'static str,
    pub error: Option<String>,
}

impl ActiveTunnel {
    pub(crate) fn to_dto(&self) -> ActiveForwardDto {
        let current = self.state.borrow().clone();
        let (state, bound_address, error) = match current {
            TunnelState::Starting => ("starting", None, None),
            TunnelState::Active(addr) => ("active", Some(addr.to_string()), None),
            TunnelState::Stopped => ("stopped", None, None),
            TunnelState::Failed(msg) => ("failed", None, Some(msg)),
        };
        ActiveForwardDto {
            id: self.id,
            name: self.name.clone(),
            kind: match self.kind {
                ForwardKind::Local => "local",
                ForwardKind::Remote => "remote",
                ForwardKind::Dynamic => "dynamic",
            },
            bind_ip: self.bind_ip.clone(),
            bind_port: self.bind_port,
            bound_address,
            destination_host: self.destination_host.clone(),
            destination_port: self.destination_port,
            state,
            error,
        }
    }
}

fn parse_kind(raw: &str) -> FfiResult<ForwardKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" | "-l" => Ok(ForwardKind::Local),
        "remote" | "-r" => Ok(ForwardKind::Remote),
        "dynamic" | "socks5" | "-d" => Ok(ForwardKind::Dynamic),
        _ => Err("Unsupported port-forwarding kind.".into()),
    }
}

/// Starts a Local (-L), Remote (-R), or SOCKS5 (-D) port forward on an active SSH session.
///
/// # Safety
/// The session handle must remain live. rule_json_ptr must address rule_json_len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_start_forward_json(
    session_handle: *mut RstermSessionHandle,
    rule_json_ptr: *const u8,
    rule_json_len: usize,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || {
        let raw = unsafe { utf8(rule_json_ptr, rule_json_len) }?;
        let req: StartForwardRequest = serde_json::from_str(&raw)?;
        let kind = parse_kind(&req.kind)?;
        let bind_ip: IpAddr = req
            .bind_ip
            .trim()
            .parse()
            .map_err(|_| "Enter a valid IPv4 or IPv6 bind address.")?;
        let destination = if kind == ForwardKind::Dynamic {
            None
        } else {
            Some(Destination {
                host: req
                    .destination_host
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned(),
                port: req.destination_port.unwrap_or(0),
            })
        };
        let rule = ForwardRule {
            name: req.name.trim().to_owned(),
            host: None,
            kind,
            bind_ip,
            bind_port: req.bind_port,
            destination: destination.clone(),
        };
        rule.validate().map_err(|msg| msg.to_owned())?;

        unsafe {
            with_session(session_handle, |session| {
                if session.is_local() {
                    return Err("Port forwarding is only available for SSH sessions.".into());
                }
                let Some((control, state)) = session.access().start_tunnel(rule.clone()) else {
                    return Err(
                        "Wait for the SSH session to connect before starting tunnels.".into(),
                    );
                };
                let id = session.next_tunnel_id();
                let tunnel = ActiveTunnel {
                    id,
                    name: rule.name,
                    kind,
                    bind_ip: rule.bind_ip.to_string(),
                    bind_port: rule.bind_port,
                    destination_host: destination.as_ref().map(|d| d.host.clone()),
                    destination_port: destination.as_ref().map(|d| d.port),
                    _control: control,
                    state,
                };
                let dto = tunnel.to_dto();
                session.insert_tunnel(tunnel);
                Ok(RstermBytes::from_vec(serde_json::to_vec(&dto)?))
            })
        }
    })
}

/// Stops a running port forward on an SSH session.
///
/// # Safety
/// The session handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_stop_forward(
    session_handle: *mut RstermSessionHandle,
    forward_id: u64,
) -> bool {
    guard(false, || unsafe {
        with_session(session_handle, |session| {
            if session.remove_tunnel(forward_id) {
                Ok(true)
            } else {
                Err("The selected port forward is no longer running.".into())
            }
        })
    })
}

/// Lists all active and recently failed port forwards on an SSH session.
///
/// # Safety
/// The session handle must remain live throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_session_list_active_forwards_json(
    session_handle: *mut RstermSessionHandle,
) -> RstermBytes {
    guard(RstermBytes::EMPTY, || unsafe {
        with_session(session_handle, |session| {
            let list = session.list_tunnels();
            Ok(RstermBytes::from_vec(serde_json::to_vec(&list)?))
        })
    })
}
