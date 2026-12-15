use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
};

use ssh2_config::{ForwardAgent, ParseRule, SshConfig, SshParserError};

use crate::domain::host::{AuthMethod, Host};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("The home directory could not be located.")]
    HomeUnavailable,
    #[error("No ~/.ssh/config file was found.")]
    Missing,
    #[error("The SSH configuration could not be read.")]
    Read(#[source] io::Error),
    #[error("The SSH configuration contains a directive or value that could not be parsed.")]
    Parse,
}

pub fn load_default_config() -> Result<Vec<Host>, ImportError> {
    let home = dirs::home_dir().ok_or(ImportError::HomeUnavailable)?;
    let file = File::open(home.join(".ssh").join("config")).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            ImportError::Missing
        } else {
            ImportError::Read(error)
        }
    })?;
    parse_config(&mut BufReader::new(file), &home)
}

pub fn parse_config(reader: &mut impl BufRead, home: &Path) -> Result<Vec<Host>, ImportError> {
    let rules = ParseRule::ALLOW_UNKNOWN_FIELDS;
    let config = SshConfig::default()
        .home_dir(home)
        .parse(reader, rules)
        .map_err(|error| match error {
            SshParserError::Io(error) => ImportError::Read(error),
            _ => ImportError::Parse,
        })?;
    let mut seen = HashSet::new();
    let mut hosts = Vec::new();
    for rule in config
        .get_hosts()
        .iter()
        .filter(|rule| rule.criteria.is_none())
    {
        for clause in &rule.pattern {
            let alias = &clause.pattern;
            let folded = alias.to_lowercase();
            if clause.negated
                || alias.contains(['*', '?'])
                || seen.contains(&folded)
                || !config
                    .intersecting_hosts(alias)
                    .any(|applicable| std::ptr::eq(rule, applicable))
            {
                continue;
            }
            seen.insert(folded);

            // query() applies wildcard defaults in file order. Without a Match hook it skips
            // runtime-dependent predicates such as exec, localnetwork and sessiontype.
            let params = config.query(alias);
            let identity_files = params
                .identity_file
                .unwrap_or_default()
                .into_iter()
                .filter(|path| !path.as_os_str().eq_ignore_ascii_case("none"))
                .collect::<Vec<_>>();
            let proxy_jump = params
                .proxy_jump
                .unwrap_or_default()
                .into_iter()
                .filter(|jump| !jump.eq_ignore_ascii_case("none"))
                .collect();
            let forward_agent = matches!(
                params.forward_agent,
                Some(ForwardAgent::Yes | ForwardAgent::Socket(_))
            );
            let forward_agent_socket = match params.forward_agent {
                Some(ForwardAgent::Socket(socket)) => Some(socket),
                _ => None,
            };
            hosts.push(Host {
                alias: alias.clone(),
                address: params
                    .host_name
                    .as_deref()
                    .map_or_else(|| alias.clone(), |name| expand_host_name(name, alias)),
                user: params.user,
                port: params.port.unwrap_or(22),
                auth: if identity_files.is_empty() {
                    AuthMethod::Agent
                } else {
                    AuthMethod::Key
                },
                identity_files,
                proxy_jump,
                forward_agent,
                forward_agent_socket,
                overrides: Default::default(),
            });
        }
    }
    Ok(hosts)
}

fn expand_host_name(name: &str, alias: &str) -> String {
    let mut output = String::new();
    let mut characters = name.chars();
    while let Some(character) = characters.next() {
        if character == '%' {
            match characters.next() {
                Some('h') => output.push_str(alias),
                Some('%') => output.push('%'),
                Some(other) => {
                    output.push('%');
                    output.push(other);
                }
                None => output.push('%'),
            }
        } else {
            output.push(character);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use crate::domain::host::HostPlacement;
    use crate::storage::{
        keyring::MemorySecretStore,
        vault::{ImportReport, SecretChange, Vault},
    };

    use super::*;

    #[test]
    fn imports_concrete_aliases_and_resolves_wildcards() {
        let home = PathBuf::from("test-home");
        let text = br#"
            Host web prod-1 !excluded
                HostName %h.example.test
                Port 2200
                IdentityFile "~/.ssh/a key"
                ProxyJump ops@bastion:2222,second
                ForwardAgent yes
            Host prod-* only-? !excluded
                User deploy
            Host *
                User default-user
                Port 22
                UnknownDirective ignored
        "#;
        let hosts = parse_config(&mut text.as_slice(), &home).unwrap();
        assert_eq!(hosts.len(), 2);
        let web = &hosts[0];
        assert_eq!(web.alias, "web");
        assert_eq!(web.address, "web.example.test");
        assert_eq!(web.user.as_deref(), Some("default-user"));
        assert_eq!(web.port, 2200);
        assert_eq!(web.identity_files, [home.join(".ssh").join("a key")]);
        assert_eq!(web.auth, AuthMethod::Key);
        assert_eq!(web.proxy_jump, ["ops@bastion:2222", "second"]);
        assert!(web.forward_agent);
        assert_eq!(hosts[1].user.as_deref(), Some("deploy"));
    }

    #[test]
    fn skips_runtime_match_blocks_without_leaking_defaults() {
        let text = b"Host before\nHostName example.test\nMatch exec \"never-run\"\n Port 1000\n User wrong\nMatch originalhost before\n User matched\nHost after\nForwardAgent $SSH_AUTH_SOCK\nProxyJump none\n";
        let hosts = parse_config(&mut text.as_slice(), Path::new("test-home")).unwrap();
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].user.as_deref(), Some("matched"));
        assert_eq!(hosts[0].port, 22);
        assert_eq!(hosts[1].user, None);
        assert_eq!(
            hosts[1].forward_agent_socket.as_deref(),
            Some("$SSH_AUTH_SOCK")
        );
        assert!(hosts[1].proxy_jump.is_empty());
    }

    #[test]
    fn reimport_skips_existing_aliases_and_keeps_user_edits() {
        let first = b"Host web WEB\nHostName old.test\n";
        let duplicate = b"Host WeB\nHostName overwritten.test\nHost new\n";
        let parse = |text: &[u8]| parse_config(&mut &*text, Path::new("test-home")).unwrap();
        let mut vault = Vault::in_memory(Arc::new(MemorySecretStore::default())).unwrap();
        assert_eq!(
            vault.import_hosts(parse(first)).unwrap(),
            ImportReport {
                added: 1,
                skipped: 0
            }
        );
        let record = vault.snapshot().unwrap().hosts.pop().unwrap();
        let mut edited = record.value.host;
        edited.alias = "web-renamed".into();
        edited.address = "edited.test".into();
        vault
            .save_host(
                Some(record.id),
                edited,
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        assert_eq!(
            vault.import_hosts(parse(duplicate)).unwrap(),
            ImportReport {
                added: 1,
                skipped: 1
            }
        );
        assert_eq!(
            vault.import_hosts(parse(duplicate)).unwrap(),
            ImportReport {
                added: 0,
                skipped: 2
            }
        );
        let saved = vault.snapshot().unwrap();
        assert_eq!(saved.hosts.len(), 2);
        assert_eq!(saved.hosts[1].value.host.alias, "web-renamed");
        assert_eq!(saved.hosts[1].value.host.address, "edited.test");
    }

    #[test]
    fn ignores_aliases_from_inactive_conditional_includes() {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let filename = std::env::temp_dir().join(format!(
            "rsterm-include-{:032x}",
            u128::from_le_bytes(random)
        ));
        std::fs::write(
            &filename,
            "Host included-only\n    HostName conditional.invalid\n",
        )
        .unwrap();
        let path = filename.to_string_lossy().replace('\\', "/");
        let config = format!("Host parent\n    Include \"{path}\"\nHost normal\n");
        let result = parse_config(&mut config.as_bytes(), Path::new("test-home"));
        std::fs::remove_file(filename).unwrap();
        let hosts = result.unwrap();
        let aliases = hosts
            .iter()
            .map(|host| host.alias.as_str())
            .collect::<Vec<_>>();
        assert_eq!(aliases, ["parent", "normal"]);
    }

    #[test]
    fn import_links_matching_proxy_jump_aliases_and_preserves_forward_agent() {
        let text = br#"
            Host bastion
                HostName bastion.example.test
                User jumpuser
            Host internal-app
                HostName 10.20.30.40
                User appuser
                ProxyJump bastion
                ForwardAgent yes
        "#;
        let parsed = parse_config(&mut text.as_slice(), Path::new("test-home")).unwrap();
        let mut vault = Vault::in_memory(Arc::new(MemorySecretStore::default())).unwrap();
        let report = vault.import_hosts(parsed).unwrap();
        assert_eq!(
            report,
            ImportReport {
                added: 2,
                skipped: 0
            }
        );
        let snapshot = vault.snapshot().unwrap();
        let bastion = snapshot
            .hosts
            .iter()
            .find(|h| h.value.host.alias == "bastion")
            .unwrap();
        let app = snapshot
            .hosts
            .iter()
            .find(|h| h.value.host.alias == "internal-app")
            .unwrap();
        assert_eq!(app.value.jump_host_id, Some(bastion.id.to_string()));
        assert!(app.value.forward_agent);
        assert!(app.value.host.forward_agent);
        let chain = snapshot.jump_chain(app.id).unwrap();
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].host.alias, "bastion");
        assert_eq!(chain[1].host.alias, "internal-app");
    }
}
