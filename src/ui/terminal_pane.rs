use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use rsterm::domain::host::Host;

use crate::theme::tokens::{SPACE_LG, SPACE_MD, SPACE_SM};
use crate::ui::{HAIRLINE, column, icon, icon_slot, mono, row, terminal_background};

pub(super) struct TerminalPane;

impl TerminalPane {
    pub fn element(host: Option<&Host>, focus: &FocusHandle, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let heading = host.map_or_else(|| "No active session".into(), Host::endpoint);
        column()
            .id("TerminalPane")
            .track_focus(focus)
            .flex_1()
            .h_full()
            .bg(terminal_background(cx))
            .child(
                row()
                    .id("TerminalPaneHeader")
                    .h(px(30.0))
                    .w_full()
                    .flex_shrink_0()
                    .pl(SPACE_MD)
                    .pr(SPACE_SM)
                    .gap(SPACE_SM)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(icon(IconName::Terminal, theme.primary))
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.secondary_foreground)
                            .child(heading),
                    )
                    .child(icon_slot(IconName::Columns2, theme.secondary_foreground))
                    .child(icon_slot(IconName::CodeXml, theme.secondary_foreground))
                    .child(icon_slot(IconName::Power, theme.secondary_foreground)),
            )
            .child(
                column()
                    .id("TerminalContent")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(SPACE_LG)
                    .py(SPACE_MD)
                    .children(host.map(|_| {
                        div()
                            .text_color(theme.muted_foreground)
                            .child("No SSH connection")
                    })),
            )
    }
}
