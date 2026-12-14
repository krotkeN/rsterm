use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::metrics::{CHROME_BAR_HEIGHT, FOCUS_RING_WIDTH, ICON_BUTTON_SIZE};
use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{HAIRLINE, dot, icon, mono, row};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum TabItemState {
    Inactive,
    Active,
    Disconnected,
}

pub(in crate::ui) struct TabItem;

impl TabItem {
    pub fn element(
        id: usize,
        alias: impl Into<SharedString>,
        state: TabItemState,
        connected: bool,
        bell: bool,
        accent_color: Option<u32>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let color = match state {
            TabItemState::Inactive => theme.foreground,
            TabItemState::Active => theme.tab_active_foreground,
            TabItemState::Disconnected => theme.muted_foreground,
        };
        let top_accent: Hsla = accent_color
            .map(|hex| rgb(hex).into())
            .unwrap_or(theme.ring);
        row()
            .id(("TabItem", id))
            .h(CHROME_BAR_HEIGHT)
            .min_w(px(120.0))
            .max_w(px(220.0))
            .flex_shrink_0()
            .overflow_hidden()
            .gap(SPACE_SM)
            .pl(SPACE_MD)
            .pr(SPACE_XS)
            .when(state == TabItemState::Active, |row| {
                row.bg(theme.tab_active)
                    .border_t(if accent_color.is_some() {
                        px(2.0)
                    } else {
                        HAIRLINE
                    })
                    .border_color(top_accent)
            })
            .when(state != TabItemState::Active, |row| {
                row.bg(theme.sidebar)
                    .border_r(HAIRLINE)
                    .border_color(theme.border)
            })
            .when_some(accent_color, |row, hex| {
                row.child(
                    div()
                        .w(px(3.0))
                        .h(px(14.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(rgb(hex)),
                )
            })
            .child(dot(if bell && state != TabItemState::Active {
                theme.ring
            } else if connected {
                theme.success
            } else if state == TabItemState::Disconnected {
                theme.danger
            } else {
                theme.muted_foreground
            }))
            .child(
                mono(cx)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(alias.into()),
            )
    }

    pub fn close_icon(id: usize, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.popover;
        let active = theme.popover.opacity(0.75);
        let focus = theme.ring;
        row()
            .id(("CloseTab", id))
            .size(ICON_BUTTON_SIZE)
            .justify_center()
            .rounded(RADIUS_SM)
            .border(HAIRLINE)
            .border_color(Hsla::transparent_black())
            .flex_shrink_0()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(active))
            .focus_visible(move |style| style.border(FOCUS_RING_WIDTH).border_color(focus))
            .tooltip(|window, cx| Tooltip::new("Close Tab").build(window, cx))
            .child(icon(IconName::X, theme.secondary_foreground))
    }
}
