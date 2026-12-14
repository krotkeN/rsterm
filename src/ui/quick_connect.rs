use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::CloseOverlay;
use crate::theme::tokens::{RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column, dot, icon, mono,
    preview::{PROXMOX, RECENT_HOSTS},
    row, separator, tag,
};

pub(super) struct QuickConnectPalette;

impl QuickConnectPalette {
    pub fn element(input: &Entity<InputState>, cx: &Context<WorkspaceMain>) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("QuickConnectPalette")
            .w(px(560.0))
            .max_w_full()
            .max_h_full()
            .occlude()
            .bg(theme.group_box)
            .rounded(RADIUS_LG)
            .border(HAIRLINE)
            .border_color(theme.ring)
            .overflow_hidden()
            .child(
                row()
                    .id("CommandInput")
                    .h(px(48.0))
                    .flex_shrink_0()
                    .gap(SPACE_SM)
                    .px(SPACE_LG)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(icon(IconName::Search, theme.primary))
                    .child(
                        mono(cx).flex_1().min_w_0().child(
                            Input::new(input)
                                .appearance(false)
                                .focus_bordered(false)
                                .text_size(px(13.0))
                                .p_0(),
                        ),
                    )
                    .child(
                        Self::key("Esc", cx)
                            .id("ClosePalette")
                            .cursor_pointer()
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(CloseOverlay), cx)
                            }),
                    ),
            )
            .child(
                column()
                    .id("PaletteResults")
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(SPACE_SM)
                    .gap(SPACE_SM)
                    .child(
                        column()
                            .gap(SPACE_XS)
                            .flex_shrink_0()
                            .child(Self::group("RECENT HOSTS", "3", cx))
                            .children(RECENT_HOSTS.into_iter().map(|host| {
                                let active = host == PROXMOX;
                                let hover = theme.popover;
                                Self::result(
                                    IconName::Terminal,
                                    host.alias,
                                    format!("{}:22", host.endpoint()),
                                    active,
                                    cx,
                                )
                                .id((ElementId::from("RecentHost"), host.alias))
                                .child(tag(host.tag, cx).h(px(20.0)).px(SPACE_SM))
                                .child(dot(theme.success))
                                .child(
                                    mono(cx)
                                        .text_color(theme.secondary_foreground)
                                        .child(host.latency.unwrap_or("—")),
                                )
                                .hover(move |style| style.bg(hover))
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, _, window, cx| this.select_host(host, window, cx),
                                ))
                            })),
                    )
                    .child(separator(cx))
                    .child(
                        column()
                            .gap(SPACE_XS)
                            .flex_shrink_0()
                            .child(Self::group("SAVED SNIPPETS", "2", cx))
                            .children(
                                [("System logs", "journalctl -xe"), ("Disk usage", "df -h")].map(
                                    |(name, command)| {
                                        Self::result(IconName::CodeXml, name, command, false, cx)
                                            .id((ElementId::from("SavedSnippet"), name))
                                            .child(
                                                div()
                                                    .text_color(theme.muted_foreground)
                                                    .child("snippet"),
                                            )
                                    },
                                ),
                            ),
                    ),
            )
            .child(
                row()
                    .id("KeyboardHints")
                    .h(px(36.0))
                    .flex_shrink_0()
                    .gap(SPACE_MD)
                    .px(SPACE_MD)
                    .bg(theme.sidebar)
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .children(
                        [
                            ("Enter", "Connect / run"),
                            ("Tab", "Complete"),
                            ("Esc", "Close"),
                        ]
                        .map(|(key, label)| {
                            row()
                                .gap(SPACE_XS)
                                .text_color(theme.secondary_foreground)
                                .child(Self::key(key, cx))
                                .child(label)
                        }),
                    ),
            )
    }

    fn group(label: &'static str, count: &'static str, cx: &App) -> Div {
        row()
            .px(SPACE_SM)
            .justify_between()
            .child(
                div()
                    .text_color(cx.theme().secondary_foreground)
                    .child(label),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(count))
    }

    fn result(
        glyph: IconName,
        label: &'static str,
        detail: impl Into<SharedString>,
        active: bool,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let host = matches!(glyph, IconName::Terminal);
        row()
            .h(px(44.0))
            .flex_shrink_0()
            .min_w_0()
            .px(SPACE_SM)
            .gap(SPACE_SM)
            .rounded(RADIUS_SM)
            .when(active, |row| row.bg(theme.popover))
            .child(icon(
                glyph,
                if active {
                    theme.primary
                } else {
                    theme.secondary_foreground
                },
            ))
            .child(
                column()
                    .flex_1()
                    .gap(SPACE_XS)
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when(host, |title| {
                                title.font_family(theme.mono_font_family.clone())
                            })
                            .child(label),
                    )
                    .child(
                        mono(cx)
                            .truncate()
                            .text_color(theme.secondary_foreground)
                            .child(detail.into()),
                    ),
            )
    }

    fn key(label: &'static str, cx: &App) -> Div {
        mono(cx)
            .px(SPACE_XS)
            .h(px(20.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .rounded(RADIUS_SM)
            .bg(cx.theme().popover)
            .border(HAIRLINE)
            .border_color(cx.theme().border)
            .text_color(cx.theme().secondary_foreground)
            .child(label)
    }
}
