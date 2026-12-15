use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::metrics::CHROME_BAR_HEIGHT;
use crate::theme::tokens::{SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{HAIRLINE, dot, icon, icon_button, mono, row};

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
        icon_button(
            ("CloseTab", id),
            IconName::X,
            theme.secondary_foreground,
            cx,
        )
        .tooltip(|window, cx| Tooltip::new("Close Tab").build(window, cx))
    }

    pub fn hosts_tab(active: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let hover_bg = theme.popover;
        let icon_color = if active {
            theme.primary
        } else {
            theme.secondary_foreground
        };
        let text_color = if active {
            theme.tab_active_foreground
        } else {
            theme.foreground
        };
        row()
            .id("HostsPageTab")
            .h(CHROME_BAR_HEIGHT)
            .flex_shrink_0()
            .gap(SPACE_SM)
            .px(SPACE_MD)
            .cursor_pointer()
            .when_else(
                active,
                |tab| {
                    tab.bg(theme.tab_active)
                        .border_t(px(2.0))
                        .border_color(theme.ring)
                },
                |tab| tab.bg(theme.sidebar).hover(move |style| style.bg(hover_bg)),
            )
            .child(icon(IconName::Server, icon_color))
            .child(
                div()
                    .whitespace_nowrap()
                    .text_color(text_color)
                    .when(active, |label| label.font_weight(FontWeight::MEDIUM))
                    .child("Hosts"),
            )
    }
}
