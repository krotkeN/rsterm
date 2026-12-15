//! Width-aware responsive layout decisions for chrome toolbars, tables, and breadcrumbs.
//!
//! Pure functions live in `domain` so every collapse threshold and breadcrumb compaction
//! rule can be verified headlessly without a windowing backend.

use crate::domain::{
    settings::{
        DEFAULT_BOTTOM_PANE_RATIO, DEFAULT_SIDE_PANE_RATIO, MAX_DEFAULT_BOTTOM_PANE_HEIGHT,
        MAX_DEFAULT_SIDE_PANE_WIDTH, MAX_SIDE_PANE_RATIO, MIN_BOTTOM_PANE_HEIGHT, MIN_PANE_WIDTH,
        SftpDockSide, clamp_bottom_pane_height, clamp_side_pane_width,
    },
    transfer::RemotePath,
};

/// Minimum width (in logical px) for each card in the Hosts Page grid view.
pub const HOSTS_GRID_MIN_CARD_WIDTH: f32 = 260.0;
/// Uniform gap (in logical px) between cards in the Hosts Page grid view.
pub const HOSTS_GRID_GAP: f32 = 12.0;

/// Computes the responsive column count (`>= 1`) for the Hosts Page card grid so every
/// card retains at least `min_card_width` logical pixels with `gap` pixels between columns.
pub fn hosts_grid_columns(available_width: f32, min_card_width: f32, gap: f32) -> usize {
    if !available_width.is_finite() || available_width <= 0.0 {
        return 1;
    }
    let min_card = if min_card_width.is_finite() && min_card_width > 0.0 {
        min_card_width
    } else {
        HOSTS_GRID_MIN_CARD_WIDTH
    };
    let gap = if gap.is_finite() && gap >= 0.0 {
        gap
    } else {
        0.0
    };
    let count = ((available_width + gap) / (min_card + gap)).floor() as isize;
    count.max(1) as usize
}

/// Resolved pixel dimensions for the top-level workspace panes (`HostSidebar`, center `TerminalPane`,
/// and `SftpPane`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkspacePaneSizes {
    pub sidebar_width: f32,
    pub center_width: f32,
    pub sftp_size: f32,
    pub center_height: f32,
}

/// Resolves symmetrical first-launch defaults (`None`) or clamped custom user-dragged pane sizes
/// from the live workspace bounds.
///
/// - **3-pane horizontal (`HostSidebar` | `TerminalPane` | `SftpPane` right):** When unset (`None`),
///   both side panes use the identical `(workspace_width * 0.20).round().clamp(220, 300)` width
///   (capped so the center terminal retains at least 50% of the workspace width and
///   `>= MIN_PANE_WIDTH`), leaving `TerminalPane` dominant at ~60%–70% in the middle.
/// - **Bottom-docked SFTP:** When unset (`None`), `HostSidebar` uses `default_side_width` while
///   `TerminalPane` / `SftpPane` split height ~70% / 30% (`(workspace_height * 0.30).round().clamp(180, 320)`).
#[allow(clippy::too_many_arguments)]
pub fn resolve_workspace_panes(
    workspace_width: f32,
    workspace_height: f32,
    sidebar_open: bool,
    sftp_open: bool,
    sftp_dock: SftpDockSide,
    saved_sidebar_width: Option<f32>,
    saved_sftp_size: Option<f32>,
    divider_width: f32,
) -> WorkspacePaneSizes {
    let width = sanitize_width(workspace_width, 1440.0);
    let height = sanitize_width(workspace_height, 830.0);
    let divider = if divider_width.is_finite() && divider_width >= 0.0 {
        divider_width
    } else {
        0.0
    };
    let sftp_right = sftp_open && sftp_dock == SftpDockSide::Right;
    let sftp_bottom = sftp_open && sftp_dock == SftpDockSide::Bottom;
    let h_dividers = (usize::from(sidebar_open) + usize::from(sftp_right)) as f32 * divider;
    let max_default_for_center = ((width - h_dividers) * 0.25).floor().max(MIN_PANE_WIDTH);
    let default_side_width = (width * DEFAULT_SIDE_PANE_RATIO)
        .round()
        .clamp(MIN_PANE_WIDTH, MAX_DEFAULT_SIDE_PANE_WIDTH)
        .min(max_default_for_center);

    let (sidebar_width, right_width) = match (sidebar_open, sftp_right) {
        (true, true) => match (saved_sidebar_width, saved_sftp_size) {
            (None, None) => {
                let side = clamp_side_pane_width(
                    default_side_width,
                    Some(width),
                    Some(default_side_width),
                    h_dividers,
                );
                (side, side)
            }
            (Some(sw), None) => {
                let left = clamp_side_pane_width(sw, Some(width), Some(MIN_PANE_WIDTH), h_dividers);
                let right =
                    clamp_side_pane_width(default_side_width, Some(width), Some(left), h_dividers);
                (left, right)
            }
            (None, Some(rw)) => {
                let right =
                    clamp_side_pane_width(rw, Some(width), Some(MIN_PANE_WIDTH), h_dividers);
                let left =
                    clamp_side_pane_width(default_side_width, Some(width), Some(right), h_dividers);
                (left, right)
            }
            (Some(sw), Some(rw)) => {
                let ratio_max = (width * MAX_SIDE_PANE_RATIO).floor().max(MIN_PANE_WIDTH);
                let mut left = sw.round().clamp(MIN_PANE_WIDTH, ratio_max);
                let mut right = rw.round().clamp(MIN_PANE_WIDTH, ratio_max);
                let available_sides = (width - h_dividers - MIN_PANE_WIDTH)
                    .floor()
                    .max(2.0 * MIN_PANE_WIDTH);
                if left + right > available_sides {
                    let excess = left + right - available_sides;
                    let left_slack = (left - MIN_PANE_WIDTH).max(0.0);
                    let right_slack = (right - MIN_PANE_WIDTH).max(0.0);
                    let total_slack = left_slack + right_slack;
                    if total_slack > 0.0 {
                        let trim_left = (excess * (left_slack / total_slack)).round();
                        let trim_right = excess - trim_left;
                        left = (left - trim_left).max(MIN_PANE_WIDTH);
                        right = (right - trim_right).max(MIN_PANE_WIDTH);
                    }
                }
                (left, right)
            }
        },
        (true, false) => {
            let left = clamp_side_pane_width(
                saved_sidebar_width.unwrap_or(default_side_width),
                Some(width),
                None,
                h_dividers,
            );
            (left, 0.0)
        }
        (false, true) => {
            let right = clamp_side_pane_width(
                saved_sftp_size.unwrap_or(default_side_width),
                Some(width),
                None,
                h_dividers,
            );
            (0.0, right)
        }
        (false, false) => (0.0, 0.0),
    };

    let center_width = (width - h_dividers - sidebar_width - right_width).max(0.0);
    let (sftp_size, center_height) = if sftp_bottom {
        let default_bottom = (height * DEFAULT_BOTTOM_PANE_RATIO)
            .round()
            .clamp(MIN_BOTTOM_PANE_HEIGHT, MAX_DEFAULT_BOTTOM_PANE_HEIGHT);
        let bottom_h = clamp_bottom_pane_height(
            saved_sftp_size.unwrap_or(default_bottom),
            Some(height),
            divider,
        );
        (bottom_h, (height - divider - bottom_h).max(0.0))
    } else {
        (right_width, height)
    };

    WorkspacePaneSizes {
        sidebar_width,
        center_width,
        sftp_size,
        center_height,
    }
}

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
    pub show_action_labels: bool,
    pub show_shortcut_hint: bool,
}

impl HostSidebarToolbarLayout {
    const ACTION_LABELS_WIDTH: f32 = 236.0;
    const SHORTCUT_WIDTH: f32 = 240.0;

    pub fn for_width(width: f32) -> Self {
        let width = sanitize_width(width, Self::SHORTCUT_WIDTH);
        Self {
            show_action_labels: width >= Self::ACTION_LABELS_WIDTH,
            show_shortcut_hint: width >= Self::SHORTCUT_WIDTH,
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
    fn sidebar_and_status_bar_collapse_thresholds_hold() {
        let wide_sb = HostSidebarToolbarLayout::for_width(240.0);
        assert!(wide_sb.show_action_labels && wide_sb.show_shortcut_hint);

        let mid_sb = HostSidebarToolbarLayout::for_width(236.0);
        assert!(mid_sb.show_action_labels && !mid_sb.show_shortcut_hint);

        let narrow_sb = HostSidebarToolbarLayout::for_width(220.0);
        assert!(!narrow_sb.show_action_labels && !narrow_sb.show_shortcut_hint);

        let narrow_status = StatusBarLayout::for_width(600.0);
        assert!(!narrow_status.show_auth_method);
        assert!(!narrow_status.show_encoding_prefix);
        assert!(!narrow_status.show_tunnels_label);
    }

    #[test]
    fn symmetrical_sidebars_and_dominant_terminal_hold_at_960_1280_1440_and_1920() {
        use crate::domain::settings::PANE_RESIZE_HANDLE_WIDTH;

        for (window_width, expected_side, expected_center) in [
            (960.0_f32, 220.0_f32, 510.0_f32),
            (1280.0, 256.0, 758.0),
            (1440.0, 288.0, 854.0),
            (1920.0, 300.0, 1310.0),
        ] {
            let layout = resolve_workspace_panes(
                window_width,
                830.0,
                true,
                true,
                SftpDockSide::Right,
                None,
                None,
                PANE_RESIZE_HANDLE_WIDTH,
            );
            assert_eq!(
                layout.sidebar_width, expected_side,
                "left sidebar width at {window_width}px"
            );
            assert_eq!(
                layout.sftp_size, expected_side,
                "right SFTP width at {window_width}px"
            );
            assert_eq!(
                layout.sidebar_width, layout.sftp_size,
                "left and right panes must match identically at {window_width}px"
            );
            assert_eq!(
                layout.center_width, expected_center,
                "center terminal width at {window_width}px"
            );
            assert!(
                layout.center_width > layout.sidebar_width + layout.sftp_size,
                "center ({}) must be dominant (> left + right = {}) at {window_width}px",
                layout.center_width,
                layout.sidebar_width + layout.sftp_size
            );
            assert!(layout.sidebar_width >= MIN_PANE_WIDTH);
            assert!(layout.center_width >= MIN_PANE_WIDTH);
            assert!(layout.sftp_size >= MIN_PANE_WIDTH);
            assert_eq!(
                layout.sidebar_width
                    + layout.center_width
                    + layout.sftp_size
                    + 2.0 * PANE_RESIZE_HANDLE_WIDTH,
                window_width
            );
        }
    }

    #[test]
    fn bottom_dock_splits_height_seventy_thirty_while_sidebar_uses_default_side_width() {
        use crate::domain::settings::PANE_RESIZE_HANDLE_WIDTH;

        for (window_width, body_height, expected_sidebar, expected_sftp_h) in [
            (960.0_f32, 570.0_f32, 220.0_f32, 180.0_f32),
            (1280.0, 730.0, 256.0, 219.0),
            (1440.0, 830.0, 288.0, 249.0),
            (1920.0, 1200.0, 300.0, 320.0),
        ] {
            let layout = resolve_workspace_panes(
                window_width,
                body_height,
                true,
                true,
                SftpDockSide::Bottom,
                None,
                None,
                PANE_RESIZE_HANDLE_WIDTH,
            );
            assert_eq!(layout.sidebar_width, expected_sidebar);
            assert_eq!(layout.sftp_size, expected_sftp_h);
            assert!(layout.center_height > layout.sftp_size * 2.0);
            assert!(layout.center_height >= MIN_PANE_WIDTH);
            assert!(layout.sftp_size >= MIN_BOTTOM_PANE_HEIGHT);
            assert_eq!(
                layout.center_height + layout.sftp_size + PANE_RESIZE_HANDLE_WIDTH,
                body_height
            );
        }
    }

    #[test]
    fn symmetrical_resize_recalculates_on_window_resize_when_unset_and_respects_custom_sizes() {
        use crate::domain::settings::PANE_RESIZE_HANDLE_WIDTH;

        // Unset (None) defaults track window width smoothly.
        let wide = resolve_workspace_panes(
            1440.0,
            830.0,
            true,
            true,
            SftpDockSide::Right,
            None,
            None,
            PANE_RESIZE_HANDLE_WIDTH,
        );
        let narrow = resolve_workspace_panes(
            960.0,
            570.0,
            true,
            true,
            SftpDockSide::Right,
            None,
            None,
            PANE_RESIZE_HANDLE_WIDTH,
        );
        assert!(wide.sidebar_width > narrow.sidebar_width);
        assert_eq!(wide.sidebar_width, wide.sftp_size);
        assert_eq!(narrow.sidebar_width, narrow.sftp_size);

        // Identical custom drags on left vs right produce mirror-identical layouts.
        let custom_left = resolve_workspace_panes(
            1440.0,
            830.0,
            true,
            true,
            SftpDockSide::Right,
            Some(600.0),
            None,
            PANE_RESIZE_HANDLE_WIDTH,
        );
        let custom_right = resolve_workspace_panes(
            1440.0,
            830.0,
            true,
            true,
            SftpDockSide::Right,
            None,
            Some(600.0),
            PANE_RESIZE_HANDLE_WIDTH,
        );
        assert_eq!(custom_left.sidebar_width, custom_right.sftp_size);
        assert_eq!(custom_left.sftp_size, custom_right.sidebar_width);
        assert_eq!(custom_left.center_width, custom_right.center_width);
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

    #[test]
    fn hosts_grid_columns_scales_responsively_and_never_drops_below_one() {
        assert_eq!(
            hosts_grid_columns(0.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            1
        );
        assert_eq!(
            hosts_grid_columns(f32::NAN, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            1
        );
        assert_eq!(
            hosts_grid_columns(259.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            1
        );
        assert_eq!(
            hosts_grid_columns(531.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            1
        );
        // 260 * 2 + 12 = 532 -> 2 columns
        assert_eq!(
            hosts_grid_columns(532.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            2
        );
        // 260 * 3 + 24 = 804 -> 3 columns
        assert_eq!(
            hosts_grid_columns(804.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            3
        );
        // 260 * 4 + 36 = 1076 -> 4 columns
        assert_eq!(
            hosts_grid_columns(1076.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            4
        );
        // 260 * 5 + 48 = 1348 -> 5 columns
        assert_eq!(
            hosts_grid_columns(1348.0, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP),
            5
        );
    }
}
