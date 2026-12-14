use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM};
use crate::ui::{HAIRLINE, dot, icon, mono, row, terminal_background, terminal_text};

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
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let color = match state {
            TabItemState::Inactive => theme.foreground,
            TabItemState::Active => terminal_text(),
            TabItemState::Disconnected => theme.muted_foreground,
        };
        row()
            .id(("TabItem", id))
            .h(px(36.0))
            .min_w(px(120.0))
            .max_w(px(220.0))
            .flex_shrink_0()
            .overflow_hidden()
            .gap(SPACE_SM)
            .px(SPACE_MD)
            .when(state == TabItemState::Active, |row| {
                row.bg(terminal_background(cx))
                    .border_t(HAIRLINE)
                    .border_color(theme.ring)
            })
            .when(state != TabItemState::Active, |row| {
                row.bg(theme.sidebar)
                    .border_r(HAIRLINE)
                    .border_color(theme.border)
            })
            .child(dot(if connected {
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
        let hover = cx.theme().popover;
        row()
            .id(("CloseTab", id))
            .rounded(RADIUS_SM)
            .flex_shrink_0()
            .hover(move |style| style.bg(hover))
            .child(icon(IconName::X, cx.theme().secondary_foreground))
    }
}
