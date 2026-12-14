use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_SM, SPACE_SM, SPACE_XS};
use crate::ui::{HAIRLINE, column, dot, mono, row, tag};
use rsterm::domain::host::{Host, RecordId};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum HostRowState {
    Default,
    Hover,
    Selected,
}

pub(in crate::ui) struct HostRow;

impl HostRow {
    pub fn element(
        id: RecordId,
        host: &Host,
        label: Option<&str>,
        state: HostRowState,
        in_sidebar: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let selected = state == HostRowState::Selected;
        let background = theme.popover;
        let endpoint = host.endpoint();
        let description = format!(
            "{}\n{endpoint}\nDouble-click to connect • Right-click for actions",
            host.alias
        );
        row()
            .id(("HostRow", id as usize))
            .h(px(52.0))
            .w_full()
            .min_w_0()
            .overflow_hidden()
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
                    .tooltip(move |window, cx| {
                        Tooltip::new(description.clone())
                            .max_w(rems(24.0))
                            .build(window, cx)
                    })
            })
            .child(dot(theme.muted_foreground))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(SPACE_XS)
                    .child(
                        mono(cx)
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if selected {
                                theme.primary
                            } else {
                                theme.foreground
                            })
                            .child(host.alias.clone()),
                    )
                    .child(
                        mono(cx)
                            .min_w_0()
                            .truncate()
                            .text_color(theme.secondary_foreground)
                            .child(endpoint),
                    ),
            )
            .children(label.map(|label| {
                tag(SharedString::from(label.to_owned()), cx)
                    .max_w(px(68.0))
                    .overflow_hidden()
            }))
    }
}
