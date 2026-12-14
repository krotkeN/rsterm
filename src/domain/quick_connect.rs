use std::net::Ipv6Addr;

use super::host::Host;

pub fn parse_destination(input: &str) -> Option<Host> {
    parse_destination_with_default_port(input, 22)
}

pub fn parse_destination_with_default_port(input: &str, default_port: u16) -> Option<Host> {
    let default_port = if default_port == 0 { 22 } else { default_port };
    let input = input.trim();
    let input = input
        .strip_prefix("ssh")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(input, str::trim_start);
    let (user, endpoint) = input.split_once('@')?;
    if user.is_empty()
        || user.starts_with('-')
        || user.contains([':', '/', '\\', '[', ']'])
        || input
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    let (address, port) = if let Some(ipv6) = endpoint.strip_prefix('[') {
        let (address, suffix) = ipv6.split_once(']')?;
        address.parse::<Ipv6Addr>().ok()?;
        let port = if suffix.is_empty() {
            default_port
        } else {
            parse_port(suffix.strip_prefix(':')?)?
        };
        (address, port)
    } else if endpoint.parse::<Ipv6Addr>().is_ok() {
        (endpoint, default_port)
    } else {
        let (address, port) = match endpoint.split_once(':') {
            Some((address, port)) => (address, parse_port(port)?),
            None => (endpoint, default_port),
        };
        if address.is_empty()
            || address.starts_with('-')
            || !address
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        {
            return None;
        }
        (address, port)
    };
    Some(Host {
        alias: input.to_owned(),
        address: address.to_owned(),
        user: Some(user.to_owned()),
        port,
        ..Host::default()
    })
}

fn parse_port(port: &str) -> Option<u16> {
    port.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then_some(())?;
    port.parse().ok().filter(|port| *port != 0)
}

/// Rank prefixes, contiguous matches and subsequences in that order. Smaller scores rank higher.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<(u8, usize)> {
    let query = query.trim().to_lowercase();
    let candidate = candidate.to_lowercase();
    if query.is_empty() || candidate.starts_with(&query) {
        return Some((0, 0));
    }
    if let Some(index) = candidate.find(&query) {
        return Some((1, index));
    }
    let mut characters = candidate.char_indices();
    let first = query.chars().next()?;
    let (start, _) = characters.find(|&(_, ch)| ch == first)?;
    let mut end = start;
    for wanted in query.chars().skip(1) {
        (end, _) = characters.find(|&(_, ch)| ch == wanted)?;
    }
    Some((2, end + start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ad_hoc_ssh_destinations() {
        let host = parse_destination(" ssh alice@dev.example:2200 ").unwrap();
        assert_eq!(host.user.as_deref(), Some("alice"));
        assert_eq!(host.address, "dev.example");
        assert_eq!(host.port, 2200);
        assert_eq!(parse_destination("alice@dev").unwrap().port, 22);
        let ipv6 = parse_destination("root@[2001:db8::1]:2222").unwrap();
        assert_eq!(ipv6.endpoint(), "root@[2001:db8::1]:2222");
        assert_eq!(parse_destination("root@::1").unwrap().port, 22);
    }

    #[test]
    fn rejects_invalid_ad_hoc_destinations() {
        for value in [
            "@host",
            "me@",
            "me@host:0",
            "me@host:65536",
            "me@host:",
            "me@host:+22",
            "me@host:22 x",
            "me@me@host",
            "me@[dev]",
            "ssh -v me@host",
        ] {
            assert!(parse_destination(value).is_none(), "{value}");
        }
    }

    #[test]
    fn fuzzy_matching_prefers_prefix_and_contiguous_text() {
        let prefix = fuzzy_score(" DB ", "db-east").unwrap();
        let contiguous = fuzzy_score("DB", "prod-db").unwrap();
        let subsequence = fuzzy_score("DB", "daily-backup").unwrap();
        assert!(prefix < contiguous && contiguous < subsequence);
        assert_eq!(fuzzy_score("db", "backup"), None);
        assert_eq!(fuzzy_score(" web ", "WEB"), Some((0, 0)));
        assert_eq!(fuzzy_score("", "anything"), Some((0, 0)));
        assert!(fuzzy_score("DB", "a long prefix before db") < fuzzy_score("DB", "d-b"));
    }
}
