//! Width-aware responsive layout decisions for chrome toolbars, tables, and breadcrumbs.
//!
//! Pure functions live in `domain` so every collapse threshold and breadcrumb compaction
//! rule can be verified headlessly without a windowing backend.

use crate::domain::transfer::RemotePath;

/// Responsive layout for `TerminalPane`'s `PaneHeader`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaneHeaderLayout {
    pub show_search_inline: bool,
    pub show_snippets_inline: bool,
    pub show_splits_inline: bool,
    pub has_overflow: bool,
}

impl PaneHeaderLayout {
    /// Width thresholds (in logical px) at which `PaneHeader` folds secondary actions into `…`.
    pub const FULL_WIDTH: f32 = 380.0;
    pub const COMPACT_WIDTH: f32 = 290.0;

    pub fn for_width(width: f32) -> Self {
        let width = sanitize_width(width, Self::FULL_WIDTH);
        if width >= Self::FULL_WIDTH {
            Self {
                show_search_inline: true,
                show_snippets_inline: true,
                show_splits_inline: true,
                has_overflow: false,
            }
        } else if width >= Self::COMPACT_WIDTH {
            Self {
                show_search_inline: false,
                show_snippets_inline: false,
                show_splits_inline: true,
                has_overflow: true,
            }
        } else {
            Self {
                show_search_inline: false,
                show_snippets_inline: false,
                show_splits_inline: false,
                has_overflow: true,
            }
        }
    }
}

/// Responsive layout for `SftpPane`'s toolbar and file table columns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SftpToolbarLayout {
    pub show_new_folder_inline: bool,
    pub show_upload_inline: bool,
    pub show_refresh_inline: bool,
    pub show_hidden_inline: bool,
    pub has_overflow: bool,
    pub show_size_column: bool,
    pub show_perms_column: bool,
    pub show_modified_column: bool,
}

impl SftpToolbarLayout {
    pub const FULL_TOOLBAR_WIDTH: f32 = 340.0;
    pub const COMPACT_TOOLBAR_WIDTH: f32 = 270.0;
    pub const SHOW_MODIFIED_WIDTH: f32 = 380.0;
    pub const SHOW_PERMS_WIDTH: f32 = 310.0;
    pub const SHOW_SIZE_WIDTH: f32 = 220.0;

    pub fn for_width(width: f32) -> Self {
        let width = sanitize_width(width, Self::SHOW_MODIFIED_WIDTH);
        let (show_new_folder_inline, show_upload_inline, show_refresh_inline, show_hidden_inline) =
            if width >= Self::FULL_TOOLBAR_WIDTH {
                (true, true, true, true)
            } else if width >= Self::COMPACT_TOOLBAR_WIDTH {
                (false, true, true, false)
            } else {
                (false, false, false, false)
            };
        Self {
            show_new_folder_inline,
            show_upload_inline,
            show_refresh_inline,
            show_hidden_inline,
            has_overflow: !(show_new_folder_inline
                && show_upload_inline
                && show_refresh_inline
                && show_hidden_inline),
            show_size_column: width >= Self::SHOW_SIZE_WIDTH,
            show_perms_column: width >= Self::SHOW_PERMS_WIDTH,
            show_modified_column: width >= Self::SHOW_MODIFIED_WIDTH,
        }
    }

    /// Estimated pixel width reserved on the right of `SftpPaneHeader` for inline tool buttons.
    pub fn toolbar_buttons_width(self) -> f32 {
        let inline_count = usize::from(self.show_new_folder_inline)
            + usize::from(self.show_upload_inline)
            + usize::from(self.show_refresh_inline)
            + usize::from(self.show_hidden_inline)
            + usize::from(self.has_overflow);
        // Leading folder icon + header padding + 28px per tool button + 4px gaps.
        44.0 + (inline_count as f32) * 32.0
    }
}

/// Responsive layout for `HostSidebar`'s top action toolbar (`New Host` + `Import`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostSidebarToolbarLayout {
    pub show_new_host_label: bool,
    pub show_import_label: bool,
}

impl HostSidebarToolbarLayout {
    pub const FULL_LABELS_WIDTH: f32 = 248.0;
    pub const PRIMARY_LABEL_WIDTH: f32 = 200.0;

    pub fn for_width(width: f32) -> Self {
        let width = sanitize_width(width, Self::FULL_LABELS_WIDTH);
        Self {
            show_new_host_label: width >= Self::PRIMARY_LABEL_WIDTH,
            show_import_label: width >= Self::FULL_LABELS_WIDTH,
        }
    }
}

/// Responsive layout for `TitleTabBar`'s right-hand Quick Connect pill.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TitleBarLayout {
    pub show_quick_connect_shortcut: bool,
    pub show_quick_connect_label: bool,
}

impl TitleBarLayout {
    pub const SHOW_SHORTCUT_WIDTH: f32 = 1120.0;
    pub const SHOW_LABEL_WIDTH: f32 = 980.0;

    pub fn for_width(width: f32) -> Self {
        let width = sanitize_width(width, Self::SHOW_SHORTCUT_WIDTH);
        Self {
            show_quick_connect_shortcut: width >= Self::SHOW_SHORTCUT_WIDTH,
            show_quick_connect_label: width >= Self::SHOW_LABEL_WIDTH,
        }
    }
}

/// Responsive layout for `StatusBar`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StatusBarLayout {
    pub show_auth_method: bool,
    pub show_encoding_prefix: bool,
    pub show_tunnels_label: bool,
}

impl StatusBarLayout {
    pub const FULL_WIDTH: f32 = 880.0;
    pub const MEDIUM_WIDTH: f32 = 740.0;
    pub const COMPACT_WIDTH: f32 = 620.0;

    pub fn for_width(width: f32) -> Self {
        let width = sanitize_width(width, Self::FULL_WIDTH);
        Self {
            show_encoding_prefix: width >= Self::FULL_WIDTH,
            show_auth_method: width >= Self::MEDIUM_WIDTH,
            show_tunnels_label: width >= Self::COMPACT_WIDTH,
        }
    }
}

/// A single rendered entry in the compacted SFTP breadcrumb strip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BreadcrumbSegment {
    Path {
        label: String,
        path: RemotePath,
        is_current: bool,
    },
    Ellipsis {
        hidden: Vec<(String, RemotePath)>,
    },
}

/// Compacts SFTP breadcrumb segments to fit `available_width`, collapsing intermediate
/// directories into a single `…` ellipsis entry while keeping root `/` and the
/// current (and parent, when room allows) directory readable.
pub fn compact_breadcrumbs(
    crumbs: &[(String, RemotePath)],
    available_width: f32,
) -> Vec<BreadcrumbSegment> {
    if crumbs.is_empty() {
        return Vec::new();
    }
    let last_idx = crumbs.len() - 1;
    let all_segments = || {
        crumbs
            .iter()
            .enumerate()
            .map(|(idx, (label, path))| BreadcrumbSegment::Path {
                label: label.clone(),
                path: path.clone(),
                is_current: idx == last_idx,
            })
            .collect()
    };

    if crumbs.len() <= 2 {
        return all_segments();
    }

    let available = sanitize_width(available_width, 240.0);
    let total_width = estimate_chain_width(crumbs);
    if total_width <= available {
        return all_segments();
    }

    // Reserve root `/` + `…` + at least the current segment, and include trailing ancestor
    // segments from right to left while they still fit within `available`.
    const ELLIPSIS_WIDTH: f32 = 28.0;
    const SEPARATOR_WIDTH: f32 = 10.0;
    let root_width = estimate_segment_width(&crumbs[0].0);
    let mut used = root_width + ELLIPSIS_WIDTH + SEPARATOR_WIDTH;

    let mut kept_tail = Vec::new();
    // Always include the current directory (last segment).
    let (cur_label, cur_path) = &crumbs[last_idx];
    used += estimate_segment_width(cur_label);
    kept_tail.push((last_idx, cur_label.clone(), cur_path.clone()));

    // Walk backwards from parent toward index 1, keeping as many trailing segments as fit.
    for idx in (1..last_idx).rev() {
        let seg_width = estimate_segment_width(&crumbs[idx].0) + SEPARATOR_WIDTH;
        if used + seg_width <= available {
            used += seg_width;
            kept_tail.push((idx, crumbs[idx].0.clone(), crumbs[idx].1.clone()));
        } else {
            break;
        }
    }
    kept_tail.reverse();

    let first_kept = kept_tail[0].0;
    if first_kept <= 1 {
        // Every segment ended up fitting after accounting for root + tail.
        return all_segments();
    }

    let hidden = crumbs[1..first_kept].to_vec();
    let mut result = Vec::with_capacity(2 + kept_tail.len());
    result.push(BreadcrumbSegment::Path {
        label: crumbs[0].0.clone(),
        path: crumbs[0].1.clone(),
        is_current: false,
    });
    result.push(BreadcrumbSegment::Ellipsis { hidden });
    for (idx, label, path) in kept_tail {
        result.push(BreadcrumbSegment::Path {
            label,
            path,
            is_current: idx == last_idx,
        });
    }
    result
}

fn sanitize_width(width: f32, fallback: f32) -> f32 {
    if width.is_finite() && width > 0.0 {
        width
    } else {
        fallback
    }
}

fn estimate_segment_width(label: &str) -> f32 {
    let chars = label.chars().count() as f32;
    (chars * 7.5 + 14.0).clamp(22.0, 144.0)
}

fn estimate_chain_width(crumbs: &[(String, RemotePath)]) -> f32 {
    let mut total = 0.0;
    for (idx, (label, _)) in crumbs.iter().enumerate() {
        if idx > 1 {
            total += 10.0;
        }
        total += estimate_segment_width(label);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_header_folds_secondary_actions_progressively_as_width_shrinks() {
        let wide = PaneHeaderLayout::for_width(480.0);
        assert!(wide.show_search_inline);
        assert!(wide.show_snippets_inline);
        assert!(wide.show_splits_inline);
        assert!(!wide.has_overflow);

        let medium = PaneHeaderLayout::for_width(330.0);
        assert!(!medium.show_search_inline);
        assert!(!medium.show_snippets_inline);
        assert!(medium.show_splits_inline);
        assert!(medium.has_overflow);

        let narrow = PaneHeaderLayout::for_width(230.0);
        assert!(!narrow.show_search_inline);
        assert!(!narrow.show_snippets_inline);
        assert!(!narrow.show_splits_inline);
        assert!(narrow.has_overflow);

        // Non-finite or unmeasured (0) width falls back safely to full layout.
        assert_eq!(PaneHeaderLayout::for_width(0.0), wide);
        assert_eq!(PaneHeaderLayout::for_width(f32::NAN), wide);
    }

    #[test]
    fn sftp_toolbar_and_columns_collapse_progressively_when_narrow() {
        let wide = SftpToolbarLayout::for_width(420.0);
        assert!(!wide.has_overflow);
        assert!(wide.show_new_folder_inline);
        assert!(wide.show_upload_inline);
        assert!(wide.show_refresh_inline);
        assert!(wide.show_hidden_inline);
        assert!(wide.show_size_column);
        assert!(wide.show_perms_column);
        assert!(wide.show_modified_column);

        let medium = SftpToolbarLayout::for_width(300.0);
        assert!(medium.has_overflow);
        assert!(!medium.show_new_folder_inline);
        assert!(medium.show_upload_inline);
        assert!(medium.show_refresh_inline);
        assert!(!medium.show_hidden_inline);
        assert!(medium.show_size_column);
        assert!(!medium.show_perms_column);
        assert!(!medium.show_modified_column);

        let narrow = SftpToolbarLayout::for_width(240.0);
        assert!(narrow.has_overflow);
        assert!(!narrow.show_new_folder_inline);
        assert!(!narrow.show_upload_inline);
        assert!(!narrow.show_refresh_inline);
        assert!(!narrow.show_hidden_inline);
        assert!(narrow.show_size_column);
        assert!(!narrow.show_perms_column);
        assert!(!narrow.show_modified_column);
    }

    #[test]
    fn sidebar_titlebar_and_status_bar_collapse_thresholds_hold() {
        let wide_sb = HostSidebarToolbarLayout::for_width(260.0);
        assert!(wide_sb.show_new_host_label && wide_sb.show_import_label);

        let mid_sb = HostSidebarToolbarLayout::for_width(220.0);
        assert!(mid_sb.show_new_host_label && !mid_sb.show_import_label);

        let narrow_sb = HostSidebarToolbarLayout::for_width(180.0);
        assert!(!narrow_sb.show_new_host_label && !narrow_sb.show_import_label);

        let narrow_title = TitleBarLayout::for_width(960.0);
        assert!(!narrow_title.show_quick_connect_label);
        assert!(!narrow_title.show_quick_connect_shortcut);

        let mid_title = TitleBarLayout::for_width(1024.0);
        assert!(mid_title.show_quick_connect_label);
        assert!(!mid_title.show_quick_connect_shortcut);

        let narrow_status = StatusBarLayout::for_width(600.0);
        assert!(!narrow_status.show_auth_method);
        assert!(!narrow_status.show_encoding_prefix);
        assert!(!narrow_status.show_tunnels_label);
    }

    #[test]
    fn breadcrumbs_collapse_middle_segments_into_ellipsis_and_keep_root_and_current() {
        let path = RemotePath::absolute("/var/lib/containers/storage/overlay/deploy-prod")
            .expect("valid remote path");
        let crumbs = path.breadcrumbs();
        assert_eq!(crumbs.len(), 7);

        // Wide pane keeps every segment verbatim.
        let wide = compact_breadcrumbs(&crumbs, 900.0);
        assert_eq!(wide.len(), 7);
        assert!(
            wide.iter()
                .all(|seg| matches!(seg, BreadcrumbSegment::Path { .. }))
        );

        // Narrow pane collapses intermediate segments into a single Ellipsis while keeping
        // root `/` and the current directory (`deploy-prod`) readable.
        let narrow = compact_breadcrumbs(&crumbs, 170.0);
        assert!(narrow.len() >= 3);
        assert!(matches!(
            &narrow[0],
            BreadcrumbSegment::Path { label, is_current: false, .. } if label == "/"
        ));
        assert!(matches!(
            &narrow[1],
            BreadcrumbSegment::Ellipsis { hidden } if !hidden.is_empty()
        ));
        assert!(matches!(
            narrow.last(),
            Some(BreadcrumbSegment::Path { label, is_current: true, .. }) if label == "deploy-prod"
        ));

        // Moderate pane keeps parent + current directory alongside root + ellipsis.
        let moderate = compact_breadcrumbs(&crumbs, 250.0);
        assert!(matches!(
            &moderate[1],
            BreadcrumbSegment::Ellipsis { hidden } if !hidden.is_empty()
        ));
        let trailing: Vec<&str> = moderate[2..]
            .iter()
            .filter_map(|seg| match seg {
                BreadcrumbSegment::Path { label, .. } => Some(label.as_str()),
                BreadcrumbSegment::Ellipsis { .. } => None,
            })
            .collect();
        assert!(trailing.ends_with(&["overlay", "deploy-prod"]));

        // Short paths (`/home`) never collapse even when narrow.
        let short = RemotePath::absolute("/home")
            .expect("valid short path")
            .breadcrumbs();
        let compacted_short = compact_breadcrumbs(&short, 60.0);
        assert_eq!(compacted_short.len(), 2);
        assert!(
            compacted_short
                .iter()
                .all(|seg| matches!(seg, BreadcrumbSegment::Path { .. }))
        );
    }
}
