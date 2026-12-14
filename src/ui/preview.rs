#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Host {
    pub alias: &'static str,
    pub user: &'static str,
    pub address: &'static str,
    pub folder: &'static str,
    pub tag: &'static str,
    pub latency: Option<&'static str>,
}

impl Host {
    pub fn endpoint(self) -> String {
        format!("{}@{}", self.user, self.address)
    }
}

pub(super) const PROXMOX: Host = Host {
    alias: "proxmox-home",
    user: "root",
    address: "192.168.1.10",
    folder: "Homelab",
    tag: "pve",
    latency: Some("12ms"),
};

pub(super) const HOMELAB: &[Host] = &[
    PROXMOX,
    Host {
        alias: "opencloud-vm",
        user: "admin",
        address: "192.168.1.110",
        folder: "Homelab",
        tag: "vm",
        latency: None,
    },
    Host {
        alias: "pihole",
        user: "pi",
        address: "192.168.1.53",
        folder: "Homelab",
        tag: "dns",
        latency: Some("14ms"),
    },
];

const PROD_EU: Host = Host {
    alias: "prod-eu-1",
    user: "deploy",
    address: "203.0.113.12",
    folder: "Production",
    tag: "prod",
    latency: Some("38ms"),
};

pub(super) const PRODUCTION: &[Host] = &[
    PROD_EU,
    Host {
        alias: "db-replica",
        user: "ops",
        address: "203.0.113.24",
        folder: "Production",
        tag: "db",
        latency: None,
    },
];

const BASTION: Host = Host {
    alias: "bastion-01",
    user: "ops",
    address: "203.0.113.8",
    folder: "Production",
    tag: "ssh",
    latency: Some("24ms"),
};

pub(super) const INITIAL_TABS: [Host; 3] = [PROD_EU, PROXMOX, BASTION];
pub(super) const RECENT_HOSTS: [Host; 3] = [PROXMOX, PROD_EU, BASTION];
