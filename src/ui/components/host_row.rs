use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_SM, SPACE_SM, SPACE_XS};
use crate::ui::{HAIRLINE, column, dot, mono, preview::Host, row, tag};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum HostRowState {
    Default,
    Hover,
    Selected,
}

pub(in crate::ui) struct HostRow;

impl HostRow {
    pub fn element(host: Host, state: HostRowState, in_sidebar: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let selected = state == HostRowState::Selected;
        let background = theme.popover;
        row()
            .id((ElementId::from("HostRow"), host.alias))
            .h(px(52.0))
            .w_full()
            .flex_shrink_0()
            .gap(SPACE_SM)
            .p(SPACE_SM)
            .rounded(RADIUS_SM)
            .when(state != HostRowState::Default, |row| row.bg(background))
            .when(selected && !in_sidebar, |row| {
                row.border(HAIRLINE).border_color(theme.ring)
            })
            .when(in_sidebar, |row| {
                row.cursor_pointer()
                    .hover(move |style| style.bg(background))
            })
            .child(dot(if in_sidebar && host.latency.is_some() {
                theme.success
            } else {
                theme.muted_foreground
            }))
            .child(
                column()
                    .flex_1()
                    .gap(SPACE_XS)
                    .child(
                        mono(cx)
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if selected {
                                theme.primary
                            } else {
                                theme.foreground
                            })
                            .child(host.alias),
                    )
                    .child(
                        mono(cx)
                            .truncate()
                            .text_color(theme.secondary_foreground)
                            .child(host.endpoint()),
                    ),
            )
            .child(tag(host.tag, cx))
    }
}
