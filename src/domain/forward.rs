use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};

use super::host::RecordId;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum ForwardKind {
    #[default]
    Local,
    Remote,
    Dynamic,
}

impl ForwardKind {
    pub const ALL: [Self; 3] = [Self::Local, Self::Remote, Self::Dynamic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local (-L)",
            Self::Remote => "Remote (-R)",
            Self::Dynamic => "SOCKS5 (-D)",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Destination {
    pub host: String,
    pub port: u16,
}

impl Destination {
    pub fn valid(&self) -> bool {
        self.port != 0
            && !self.host.is_empty()
            && self.host.len() <= 253
            && (self.host.parse::<IpAddr>().is_ok()
                || self
                    .host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte)))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ForwardRule {
    pub name: String,
    pub host: Option<RecordId>,
    pub kind: ForwardKind,
    pub bind_ip: IpAddr,
    pub bind_port: u16,
    pub destination: Option<Destination>,
}

impl Default for ForwardRule {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: None,
            kind: ForwardKind::Local,
            bind_ip: Ipv4Addr::LOCALHOST.into(),
            bind_port: 0,
            destination: None,
        }
    }
}

impl ForwardRule {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.name.trim().is_empty() {
            return Err("Enter a name for the forward.");
        }
        match self.kind {
            ForwardKind::Dynamic if !self.bind_ip.is_loopback() => {
                Err("Bind an unauthenticated SOCKS5 listener to a loopback address.")
            }
            ForwardKind::Dynamic if self.destination.is_some() => {
                Err("SOCKS5 clients supply their own destination.")
            }
            ForwardKind::Dynamic => Ok(()),
            _ if self.destination.as_ref().is_some_and(Destination::valid) => Ok(()),
            _ => Err("Enter a destination hostname or IP address and a port from 1 to 65535."),
        }
    }

    pub fn applies_to(&self, session_host: Option<RecordId>) -> bool {
        self.host.is_none() || self.host == session_host
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_kind_destination_and_binding_scope() {
        let mut rule = ForwardRule {
            name: "test".into(),
            host: Some(3),
            ..Default::default()
        };
        assert_eq!(rule.bind_ip, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(rule.applies_to(Some(3)));
        assert!(!rule.applies_to(None));
        assert!(rule.validate().is_err());
        rule.destination = Some(Destination {
            host: "::1".into(),
            port: 80,
        });
        assert!(rule.validate().is_ok());
        rule.kind = ForwardKind::Remote;
        assert!(rule.validate().is_ok());
        rule.destination.as_mut().unwrap().host = "example.com/path".into();
        assert!(rule.validate().is_err());
        rule.kind = ForwardKind::Dynamic;
        assert!(rule.validate().is_err());
        rule.destination = None;
        assert!(rule.validate().is_ok());
        rule.bind_ip = Ipv4Addr::UNSPECIFIED.into();
        assert!(rule.validate().is_err());
    }

    #[test]
    fn defaults_to_loopback_and_rejects_empty_names_or_zero_destination_ports() {
        let mut rule = ForwardRule::default();
        assert_eq!(rule.bind_ip, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(rule.kind, ForwardKind::Local);
        assert!(rule.validate().is_err());

        rule.name = "   ".into();
        rule.destination = Some(Destination {
            host: "db.internal".into(),
            port: 5432,
        });
        assert!(rule.validate().is_err());

        rule.name = "db".into();
        rule.destination = Some(Destination {
            host: "db.internal".into(),
            port: 0,
        });
        assert!(rule.validate().is_err());

        rule.kind = ForwardKind::Dynamic;
        rule.destination = None;
        rule.bind_ip = std::net::Ipv6Addr::LOCALHOST.into();
        assert!(rule.validate().is_ok());
    }
}
