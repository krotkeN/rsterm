pub type PaneId = usize;

pub const MIN_PANE_WIDTH: f32 = 220.0;
pub const MIN_PANE_HEIGHT: f32 = 120.0;
pub const DIVIDER_THICKNESS: f32 = 8.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug)]
pub enum PaneTree {
    Leaf(PaneId),
    Split {
        id: PaneId,
        axis: SplitAxis,
        fraction: f32,
        first: Box<PaneTree>,
        second: Box<PaneTree>,
    },
}

impl PaneTree {
    pub fn first(&self) -> PaneId {
        match self {
            Self::Leaf(id) => *id,
            Self::Split { first, .. } => first.first(),
        }
    }

    pub fn split(&mut self, current: PaneId, new: PaneId, axis: SplitAxis) -> bool {
        let (inserted, same_axis) = self.split_inner(current, new, axis);
        if inserted && same_axis {
            self.rebalance_same_axis(axis);
        }
        inserted
    }

    fn split_inner(&mut self, current: PaneId, new: PaneId, axis: SplitAxis) -> (bool, bool) {
        match self {
            Self::Leaf(id) if *id == current => {
                *self = Self::Split {
                    id: new,
                    axis,
                    fraction: 0.5,
                    first: Box::new(Self::Leaf(current)),
                    second: Box::new(Self::Leaf(new)),
                };
                (true, true)
            }
            Self::Leaf(_) => (false, false),
            Self::Split {
                axis: node_axis,
                first,
                second,
                ..
            } => {
                let (inserted, child_same_axis) = first.split_inner(current, new, axis);
                if inserted {
                    if child_same_axis {
                        if *node_axis == axis {
                            return (true, true);
                        }
                        first.rebalance_same_axis(axis);
                    }
                    return (true, false);
                }
                let (inserted, child_same_axis) = second.split_inner(current, new, axis);
                if inserted {
                    if child_same_axis {
                        if *node_axis == axis {
                            return (true, true);
                        }
                        second.rebalance_same_axis(axis);
                    }
                    return (true, false);
                }
                (false, false)
            }
        }
    }

    fn rebalance_same_axis(&mut self, axis: SplitAxis) -> usize {
        match self {
            Self::Split {
                axis: node_axis,
                fraction,
                first,
                second,
                ..
            } if *node_axis == axis => {
                let left = first.rebalance_same_axis(axis);
                let right = second.rebalance_same_axis(axis);
                *fraction = left as f32 / (left + right) as f32;
                left + right
            }
            _ => 1,
        }
    }

    pub fn min_extent(&self, axis: SplitAxis) -> f32 {
        match self {
            Self::Leaf(_) => match axis {
                SplitAxis::Horizontal => MIN_PANE_WIDTH,
                SplitAxis::Vertical => MIN_PANE_HEIGHT,
            },
            Self::Split {
                axis: node_axis,
                first,
                second,
                ..
            } => {
                if *node_axis == axis {
                    first.min_extent(axis) + second.min_extent(axis) + DIVIDER_THICKNESS
                } else {
                    first.min_extent(axis).max(second.min_extent(axis))
                }
            }
        }
    }

    pub fn can_split(&self, current: PaneId, axis: SplitAxis, width: f32, height: f32) -> bool {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return false;
        }
        let mut candidate = self.clone();
        if !candidate.split(current, usize::MAX, axis) {
            return false;
        }
        candidate.all_leaves_fit(width, height)
    }

    fn all_leaves_fit(&self, width: f32, height: f32) -> bool {
        match self {
            Self::Leaf(_) => width + 0.5 >= MIN_PANE_WIDTH && height + 0.5 >= MIN_PANE_HEIGHT,
            Self::Split {
                axis: SplitAxis::Horizontal,
                fraction,
                first,
                second,
                ..
            } => {
                let first_w = width * fraction;
                let second_w = (width - first_w - DIVIDER_THICKNESS).max(0.0);
                first.all_leaves_fit(first_w, height) && second.all_leaves_fit(second_w, height)
            }
            Self::Split {
                axis: SplitAxis::Vertical,
                fraction,
                first,
                second,
                ..
            } => {
                let first_h = height * fraction;
                let second_h = (height - first_h - DIVIDER_THICKNESS).max(0.0);
                first.all_leaves_fit(width, first_h) && second.all_leaves_fit(width, second_h)
            }
        }
    }

    pub fn remove(&mut self, pane: PaneId) -> Option<PaneId> {
        let Self::Split { first, second, .. } = self else {
            return None;
        };
        if matches!(**first, Self::Leaf(id) if id == pane) {
            *self = std::mem::replace(&mut **second, Self::Leaf(pane));
            return Some(self.first());
        }
        if matches!(**second, Self::Leaf(id) if id == pane) {
            *self = std::mem::replace(&mut **first, Self::Leaf(pane));
            return Some(self.first());
        }
        first.remove(pane).or_else(|| second.remove(pane))
    }

    pub fn resize_with_span(&mut self, branch: PaneId, distance: f32, span: f32) -> bool {
        let Self::Split {
            id,
            axis,
            fraction: value,
            first,
            second,
        } = self
        else {
            return false;
        };
        if *id == branch {
            if distance.is_finite() && span.is_finite() && span > 0.0 {
                let first_min = first.min_extent(*axis);
                let second_min = second.min_extent(*axis);
                let min_fraction = first_min / span;
                let max_fraction = (span - DIVIDER_THICKNESS - second_min) / span;
                if min_fraction <= max_fraction {
                    *value = (distance / span).clamp(min_fraction, max_fraction);
                } else {
                    *value = (first_min / (first_min + second_min)).clamp(0.15, 0.85);
                }
            }
            true
        } else {
            first.resize_with_span(branch, distance, span)
                || second.resize_with_span(branch, distance, span)
        }
    }

    pub fn resize(&mut self, branch: PaneId, fraction: f32) -> bool {
        let Self::Split {
            id,
            fraction: value,
            first,
            second,
            ..
        } = self
        else {
            return false;
        };
        if *id == branch {
            if fraction.is_finite() {
                *value = fraction.clamp(0.15, 0.85);
            }
            true
        } else {
            first.resize(branch, fraction) || second.resize(branch, fraction)
        }
    }

    pub fn neighbor(&self, current: PaneId, direction: Direction) -> Option<PaneId> {
        let mut panes = Vec::new();
        self.rectangles([0.0, 0.0, 1.0, 1.0], &mut panes);
        let source = panes.iter().find(|(pane, _)| *pane == current)?.1;
        let (axis, sign) = match direction {
            Direction::Left => (0, -1.0),
            Direction::Right => (0, 1.0),
            Direction::Up => (1, -1.0),
            Direction::Down => (1, 1.0),
        };
        let cross = 1 - axis;
        let center = |rect: [f32; 4], i: usize| (rect[i] + rect[i + 2]) * 0.5;
        panes
            .into_iter()
            .filter_map(|(id, rect)| {
                let distance = if sign > 0.0 {
                    rect[axis] - source[axis + 2]
                } else {
                    source[axis] - rect[axis + 2]
                };
                let overlap =
                    rect[cross + 2].min(source[cross + 2]) - rect[cross].max(source[cross]);
                if distance < -f32::EPSILON || overlap <= 0.0 {
                    return None;
                }
                let offset = (center(rect, cross) - center(source, cross)).abs();
                Some((id, distance, offset))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
            .map(|(id, _, _)| id)
    }

    fn rectangles(&self, rect: [f32; 4], output: &mut Vec<(PaneId, [f32; 4])>) {
        match self {
            Self::Leaf(id) => output.push((*id, rect)),
            Self::Split {
                axis,
                fraction,
                first,
                second,
                ..
            } => {
                let axis = usize::from(*axis == SplitAxis::Vertical);
                let divider = rect[axis] + (rect[axis + 2] - rect[axis]) * fraction;
                let mut a = rect;
                let mut b = rect;
                a[axis + 2] = divider;
                b[axis] = divider;
                first.rectangles(a, output);
                second.rectangles(b, output);
            }
        }
    }
}

/// Resolves which pane IDs should receive a broadcastable input event.
///
/// When `broadcast` is enabled and the tab has at least 2 panes, returns every connected pane ID
/// in order (cleanly skipping disconnected panes). Otherwise returns only `active_pane` if it is
/// connected.
pub fn resolve_broadcast_targets(
    panes: &[(PaneId, bool)],
    active_pane: PaneId,
    broadcast: bool,
) -> Vec<PaneId> {
    if broadcast && panes.len() >= 2 {
        panes
            .iter()
            .filter_map(|&(id, connected)| connected.then_some(id))
            .collect()
    } else {
        panes
            .iter()
            .find(|&&(id, connected)| id == active_pane && connected)
            .map(|&(id, _)| vec![id])
            .unwrap_or_default()
    }
}

/// Broadcast mode requires at least 2 panes in the tab; closing down to 1 pane disables it.
pub fn should_keep_broadcast(pane_count: usize, broadcast: bool) -> bool {
    broadcast && pane_count >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_resizes_navigates_and_collapses_only_the_closed_branch() {
        let mut tree = PaneTree::Leaf(1);
        assert!(tree.split(1, 2, SplitAxis::Horizontal));
        assert!(tree.split(2, 3, SplitAxis::Vertical));
        assert!(tree.resize(2, 1.5));
        assert!(matches!(tree, PaneTree::Split { fraction: 0.85, .. }));
        assert_eq!(tree.neighbor(2, Direction::Down), Some(3));
        assert_eq!(tree.neighbor(3, Direction::Left), Some(1));
        assert_eq!(tree.neighbor(1, Direction::Up), None);
        assert_eq!(tree.remove(2), Some(3));
        assert_eq!(tree.neighbor(1, Direction::Right), Some(3));
        assert_eq!(tree.remove(1), Some(3));
        assert_eq!(tree.remove(3), None);
        assert!(matches!(tree, PaneTree::Leaf(3)));
    }

    #[test]
    fn nested_splits_clamp_bounds_ignore_non_finite_and_navigate_all_directions() {
        let mut tree = PaneTree::Leaf(10);
        assert!(tree.split(10, 20, SplitAxis::Horizontal));
        assert!(tree.split(10, 30, SplitAxis::Vertical));
        assert!(tree.split(20, 40, SplitAxis::Vertical));
        assert!(!tree.split(999, 50, SplitAxis::Horizontal));

        assert!(tree.resize(20, 0.01));
        assert!(matches!(tree, PaneTree::Split { fraction, .. } if (fraction - 0.15).abs() < 1e-6));
        assert!(tree.resize(20, f32::NAN));
        assert!(matches!(tree, PaneTree::Split { fraction, .. } if (fraction - 0.15).abs() < 1e-6));
        assert!(tree.resize(20, 0.5));

        assert_eq!(tree.neighbor(10, Direction::Right), Some(20));
        assert_eq!(tree.neighbor(10, Direction::Down), Some(30));
        assert_eq!(tree.neighbor(30, Direction::Up), Some(10));
        assert_eq!(tree.neighbor(40, Direction::Left), Some(30));
        assert_eq!(tree.neighbor(40, Direction::Up), Some(20));
        assert_eq!(tree.neighbor(20, Direction::Right), None);
        assert_eq!(tree.neighbor(30, Direction::Down), None);

        // Removing pane 30 collapses only the left vertical split, keeping 10, 20, 40.
        assert_eq!(tree.remove(30), Some(10));
        assert_eq!(tree.neighbor(10, Direction::Down), None);
        assert_eq!(tree.neighbor(40, Direction::Left), Some(10));
    }

    #[test]
    fn same_axis_splits_rebalance_evenly_and_enforce_minimum_pane_dimensions() {
        let mut tree = PaneTree::Leaf(1);
        assert!(tree.can_split(1, SplitAxis::Horizontal, 700.0, 400.0));
        assert!(tree.split(1, 2, SplitAxis::Horizontal));
        assert!(tree.can_split(2, SplitAxis::Horizontal, 700.0, 400.0));
        assert!(tree.split(2, 3, SplitAxis::Horizontal));

        // Three horizontal panes in one group distribute evenly: 1/3, 1/3, 1/3.
        let mut rects = Vec::new();
        tree.rectangles([0.0, 0.0, 1.0, 1.0], &mut rects);
        assert_eq!(rects.len(), 3);
        for (_, rect) in &rects {
            let width = rect[2] - rect[0];
            assert!(
                (width - (1.0 / 3.0)).abs() < 1e-5,
                "unexpected width {width}"
            );
        }

        // A 4th horizontal split on 700px (or 920px after 8px dividers) would drop below MIN_PANE_WIDTH (220px).
        assert!(!tree.can_split(3, SplitAxis::Horizontal, 700.0, 400.0));
        assert!(!tree.can_split(3, SplitAxis::Horizontal, 920.0, 400.0));
        // On 940px, all 4 leaves remain >= 220px even accounting for 8px dividers.
        assert!(tree.can_split(3, SplitAxis::Horizontal, 940.0, 400.0));

        // Vertical min-height guard (MIN_PANE_HEIGHT = 120px).
        let mut vtree = PaneTree::Leaf(1);
        assert!(vtree.can_split(1, SplitAxis::Vertical, 500.0, 260.0));
        assert!(vtree.split(1, 2, SplitAxis::Vertical));
        assert!(!vtree.can_split(2, SplitAxis::Vertical, 500.0, 260.0));

        // Divider drag clamping enforces MIN_PANE_WIDTH on both sides.
        let mut dragged = PaneTree::Leaf(1);
        assert!(dragged.split(1, 2, SplitAxis::Horizontal));
        assert!(dragged.resize_with_span(2, 10.0, 800.0));
        assert!(matches!(
            dragged,
            PaneTree::Split { fraction, .. } if (fraction - (MIN_PANE_WIDTH / 800.0)).abs() < 1e-5
        ));
        assert!(dragged.resize_with_span(2, 790.0, 800.0));
        let expected_max = (800.0 - DIVIDER_THICKNESS - MIN_PANE_WIDTH) / 800.0;
        assert!(matches!(
            dragged,
            PaneTree::Split { fraction, .. } if (fraction - expected_max).abs() < 1e-5
        ));
    }

    #[test]
    fn broadcast_targets_route_to_connected_panes_and_disable_on_single_pane() {
        let panes = [(1, true), (2, false), (3, true)];
        assert_eq!(resolve_broadcast_targets(&panes, 1, false), vec![1]);
        assert_eq!(
            resolve_broadcast_targets(&panes, 2, false),
            Vec::<PaneId>::new()
        );
        assert_eq!(resolve_broadcast_targets(&panes, 1, true), vec![1, 3]);
        // Even if the focused pane is disconnected, broadcast still routes to connected siblings.
        assert_eq!(resolve_broadcast_targets(&panes, 2, true), vec![1, 3]);

        // Single-pane tabs never broadcast.
        assert_eq!(resolve_broadcast_targets(&[(1, true)], 1, true), vec![1]);
        assert!(should_keep_broadcast(2, true));
        assert!(should_keep_broadcast(3, true));
        assert!(!should_keep_broadcast(1, true));
        assert!(!should_keep_broadcast(0, true));
        assert!(!should_keep_broadcast(2, false));
    }
}
