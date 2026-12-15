//! Headless filtering, sorting, recent/pinned partitioning, and relative-time formatting
//! for the full-canvas Hosts / Vault dashboard page.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::domain::{
    host::{Folder, HostRecord, RecordId, Saved},
    settings::HostsPageSort,
};

/// Active folder filter pill selection on the Hosts dashboard.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FolderFilter {
    #[default]
    All,
    Folder(RecordId),
    Ungrouped,
}

/// Resolves the slash-joined folder path for a host's optional folder id.
pub fn folder_path_names(folder: Option<RecordId>, folders: &[Saved<Folder>]) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = folder;
    let mut visited = HashSet::new();
    while let Some(id) = current {
        if !visited.insert(id) {
            break;
        }
        let Some(entry) = folders.iter().find(|f| f.id == id) else {
            break;
        };
        path.push(entry.value.name.clone());
        current = entry.value.parent;
    }
    path.reverse();
    path
}

/// Returns whether `folder` equals `target` or is a descendant of `target`.
pub fn folder_is_or_descendant(
    mut folder: Option<RecordId>,
    target: RecordId,
    folders: &[Saved<Folder>],
) -> bool {
    let mut visited = HashSet::new();
    while let Some(id) = folder {
        if id == target {
            return true;
        }
        if !visited.insert(id) {
            break;
        }
        folder = folders
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.value.parent);
    }
    false
}

/// Returns whether a saved host matches the free-text dashboard query across
/// alias (label), hostname/address, user, endpoint, folder path, and tags.
pub fn host_matches_query(
    saved: &Saved<HostRecord>,
    folders: &[Saved<Folder>],
    tags: &[Saved<String>],
    query: &str,
) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let record = &saved.value;
    let host = &record.host;
    if host.alias.to_lowercase().contains(&query)
        || host.address.to_lowercase().contains(&query)
        || host.endpoint().to_lowercase().contains(&query)
        || host
            .user
            .as_deref()
            .is_some_and(|user| user.to_lowercase().contains(&query))
    {
        return true;
    }
    let folder_path = folder_path_names(record.folder, folders);
    if folder_path
        .iter()
        .any(|segment| segment.to_lowercase().contains(&query))
        || folder_path.join(" / ").to_lowercase().contains(&query)
    {
        return true;
    }
    tags.iter()
        .filter(|tag| record.tags.contains(&tag.id))
        .any(|tag| tag.value.to_lowercase().contains(&query))
}

/// Filter and sort criteria for querying hosts on the Vault dashboard.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostsQuery<'a> {
    pub text: &'a str,
    pub folder: FolderFilter,
    pub tag: Option<RecordId>,
    pub sort: HostsPageSort,
}

/// Filters and sorts hosts for the dashboard view.
pub fn filter_and_sort_hosts<'a>(
    hosts: &'a [Saved<HostRecord>],
    folders: &[Saved<Folder>],
    tags: &[Saved<String>],
    recent_ids: &[RecordId],
    query: HostsQuery<'_>,
) -> Vec<&'a Saved<HostRecord>> {
    let recent_rank: HashMap<RecordId, usize> = recent_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index))
        .collect();

    let mut filtered: Vec<&Saved<HostRecord>> = hosts
        .iter()
        .filter(|saved| {
            let folder_ok = match query.folder {
                FolderFilter::All => true,
                FolderFilter::Ungrouped => saved.value.folder.is_none(),
                FolderFilter::Folder(target) => {
                    folder_is_or_descendant(saved.value.folder, target, folders)
                }
            };
            let tag_ok = query
                .tag
                .is_none_or(|tag_id| saved.value.tags.contains(&tag_id));
            folder_ok && tag_ok && host_matches_query(saved, folders, tags, query.text)
        })
        .collect();

    filtered.sort_by(|a, b| compare_hosts(a, b, folders, &recent_rank, query.sort));
    filtered
}

fn compare_hosts(
    a: &Saved<HostRecord>,
    b: &Saved<HostRecord>,
    folders: &[Saved<Folder>],
    recent_rank: &HashMap<RecordId, usize>,
    sort: HostsPageSort,
) -> Ordering {
    let by_name = || {
        a.value
            .host
            .alias
            .to_lowercase()
            .cmp(&b.value.host.alias.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    };
    match sort {
        HostsPageSort::Name => by_name(),
        HostsPageSort::Recent => {
            // Descending `last_connected_at_ms` first, then `recent_ids` rank, then alphabetical.
            match (a.value.last_connected_at_ms, b.value.last_connected_at_ms) {
                (Some(at_a), Some(at_b)) => at_b.cmp(&at_a),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => match (recent_rank.get(&a.id), recent_rank.get(&b.id)) {
                    (Some(rank_a), Some(rank_b)) => rank_a.cmp(rank_b),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                },
            }
            .then_with(by_name)
        }
        HostsPageSort::Folder => {
            let path_a = folder_path_names(a.value.folder, folders)
                .join("/")
                .to_lowercase();
            let path_b = folder_path_names(b.value.folder, folders)
                .join("/")
                .to_lowercase();
            match (path_a.is_empty(), path_b.is_empty()) {
                (false, true) => Ordering::Less,
                (true, false) => Ordering::Greater,
                _ => path_a.cmp(&path_b),
            }
            .then_with(by_name)
        }
    }
}

/// Returns pinned hosts (alphabetical) followed by up to `max_recent` non-pinned
/// recently connected/used hosts (most recent first).
pub fn pinned_and_recent_hosts<'a>(
    hosts: &'a [Saved<HostRecord>],
    recent_ids: &[RecordId],
    max_recent: usize,
) -> Vec<&'a Saved<HostRecord>> {
    let mut pinned: Vec<&Saved<HostRecord>> =
        hosts.iter().filter(|entry| entry.value.pinned).collect();
    pinned.sort_by(|a, b| {
        a.value
            .host
            .alias
            .to_lowercase()
            .cmp(&b.value.host.alias.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });

    let recent_rank: HashMap<RecordId, usize> = recent_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index))
        .collect();

    let mut recent: Vec<&Saved<HostRecord>> = hosts
        .iter()
        .filter(|entry| {
            !entry.value.pinned
                && (entry.value.last_connected_at_ms.is_some()
                    || recent_rank.contains_key(&entry.id))
        })
        .collect();
    recent.sort_by(|a, b| compare_hosts(a, b, &[], &recent_rank, HostsPageSort::Recent));
    recent.truncate(max_recent);

    pinned.extend(recent);
    pinned
}

/// Formats a UTC epoch-millisecond timestamp as a concise relative string
/// (`"Just now"`, `"5m ago"`, `"2h ago"`, `"3d ago"`, `"4w ago"`).
pub fn format_relative_time(last_connected_at_ms: Option<i64>, now_ms: i64) -> Option<String> {
    let timestamp = last_connected_at_ms?;
    let delta_secs = now_ms.saturating_sub(timestamp).max(0) / 1_000;
    let label = if delta_secs < 60 {
        "Just now".to_owned()
    } else if delta_secs < 3_600 {
        format!("{}m ago", delta_secs / 60)
    } else if delta_secs < 86_400 {
        format!("{}h ago", delta_secs / 3_600)
    } else if delta_secs < 86_400 * 30 {
        format!("{}d ago", delta_secs / 86_400)
    } else if delta_secs < 86_400 * 365 {
        format!("{}mo ago", delta_secs / (86_400 * 30))
    } else {
        format!("{}y ago", delta_secs / (86_400 * 365))
    };
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::host::{AuthMethod, Host};

    #[allow(clippy::too_many_arguments)]
    fn make_host(
        id: RecordId,
        alias: &str,
        address: &str,
        user: Option<&str>,
        folder: Option<RecordId>,
        tags: Vec<RecordId>,
        last_connected_at_ms: Option<i64>,
        pinned: bool,
    ) -> Saved<HostRecord> {
        Saved {
            id,
            value: HostRecord {
                host: Host {
                    alias: alias.to_owned(),
                    address: address.to_owned(),
                    user: user.map(str::to_owned),
                    port: 22,
                    auth: AuthMethod::Agent,
                    ..Host::default()
                },
                folder,
                tags,
                startup_snippet: None,
                has_secret: false,
                last_connected_at_ms,
                pinned,
                jump_host_id: None,
                forward_agent: false,
                startup_command: None,
            },
        }
    }

    #[test]
    fn search_matches_alias_hostname_user_folder_and_tags() {
        let folders = vec![
            Saved {
                id: 1,
                value: Folder {
                    name: "Production".into(),
                    parent: None,
                },
            },
            Saved {
                id: 2,
                value: Folder {
                    name: "EU-West".into(),
                    parent: Some(1),
                },
            },
        ];
        let tags = vec![
            Saved {
                id: 10,
                value: "k8s".into(),
            },
            Saved {
                id: 11,
                value: "db".into(),
            },
        ];
        let hosts = vec![
            make_host(
                1,
                "api-edge",
                "10.0.1.5",
                Some("deploy"),
                Some(2),
                vec![10],
                Some(1_700_000_200_000),
                false,
            ),
            make_host(
                2,
                "pg-primary",
                "db.internal",
                Some("postgres"),
                None,
                vec![11],
                Some(1_700_000_500_000),
                true,
            ),
        ];

        assert_eq!(
            filter_and_sort_hosts(
                &hosts,
                &folders,
                &tags,
                &[],
                HostsQuery {
                    text: "deploy",
                    ..HostsQuery::default()
                },
            )
            .len(),
            1
        );
        assert_eq!(
            filter_and_sort_hosts(
                &hosts,
                &folders,
                &tags,
                &[],
                HostsQuery {
                    text: "eu-west",
                    ..HostsQuery::default()
                },
            )[0]
            .id,
            1
        );
        assert_eq!(
            filter_and_sort_hosts(
                &hosts,
                &folders,
                &tags,
                &[],
                HostsQuery {
                    text: "k8s",
                    ..HostsQuery::default()
                },
            )[0]
            .id,
            1
        );
        // Folder filter includes nested subfolders.
        let prod_only = filter_and_sort_hosts(
            &hosts,
            &folders,
            &tags,
            &[],
            HostsQuery {
                folder: FolderFilter::Folder(1),
                ..HostsQuery::default()
            },
        );
        assert_eq!(prod_only.len(), 1);
        assert_eq!(prod_only[0].id, 1);

        let ungrouped = filter_and_sort_hosts(
            &hosts,
            &folders,
            &tags,
            &[],
            HostsQuery {
                folder: FolderFilter::Ungrouped,
                ..HostsQuery::default()
            },
        );
        assert_eq!(ungrouped.len(), 1);
        assert_eq!(ungrouped[0].id, 2);
    }

    #[test]
    fn sorting_and_pinned_recent_ordering_are_deterministic() {
        let folders = vec![
            Saved {
                id: 1,
                value: Folder {
                    name: "Alpha".into(),
                    parent: None,
                },
            },
            Saved {
                id: 2,
                value: Folder {
                    name: "Beta".into(),
                    parent: None,
                },
            },
        ];
        let hosts = vec![
            make_host(
                1,
                "zebra",
                "z.test",
                None,
                Some(1),
                vec![],
                Some(1000),
                false,
            ),
            make_host(2, "alpha", "a.test", None, Some(2), vec![], None, true),
            make_host(3, "mango", "m.test", None, None, vec![], Some(5000), false),
            make_host(4, "delta", "d.test", None, None, vec![], Some(3000), false),
        ];

        // Name sort
        let by_name: Vec<RecordId> = filter_and_sort_hosts(
            &hosts,
            &folders,
            &[],
            &[],
            HostsQuery {
                sort: HostsPageSort::Name,
                ..HostsQuery::default()
            },
        )
        .into_iter()
        .map(|h| h.id)
        .collect();
        assert_eq!(by_name, vec![2, 4, 3, 1]);

        // Recent sort: highest last_connected_at_ms first, then unconnected alphabetically
        let by_recent: Vec<RecordId> = filter_and_sort_hosts(
            &hosts,
            &folders,
            &[],
            &[],
            HostsQuery {
                sort: HostsPageSort::Recent,
                ..HostsQuery::default()
            },
        )
        .into_iter()
        .map(|h| h.id)
        .collect();
        assert_eq!(by_recent, vec![3, 4, 1, 2]);

        // Folder sort: Alpha (1), Beta (2), then Ungrouped alphabetically (4, 3)
        let by_folder: Vec<RecordId> = filter_and_sort_hosts(
            &hosts,
            &folders,
            &[],
            &[],
            HostsQuery {
                sort: HostsPageSort::Folder,
                ..HostsQuery::default()
            },
        )
        .into_iter()
        .map(|h| h.id)
        .collect();
        assert_eq!(by_folder, vec![1, 2, 4, 3]);

        // Pinned & Recent: pinned first (2), then most recent non-pinned capped at 2 (3, 4)
        let featured: Vec<RecordId> = pinned_and_recent_hosts(&hosts, &[], 2)
            .into_iter()
            .map(|h| h.id)
            .collect();
        assert_eq!(featured, vec![2, 3, 4]);
    }

    #[test]
    fn relative_time_formats_human_readable_buckets() {
        let now = 1_800_000_000_000_i64;
        assert_eq!(format_relative_time(None, now), None);
        assert_eq!(
            format_relative_time(Some(now - 20_000), now).as_deref(),
            Some("Just now")
        );
        assert_eq!(
            format_relative_time(Some(now - 5 * 60_000), now).as_deref(),
            Some("5m ago")
        );
        assert_eq!(
            format_relative_time(Some(now - 3 * 3_600_000), now).as_deref(),
            Some("3h ago")
        );
        assert_eq!(
            format_relative_time(Some(now - 4 * 86_400_000), now).as_deref(),
            Some("4d ago")
        );
    }
}
