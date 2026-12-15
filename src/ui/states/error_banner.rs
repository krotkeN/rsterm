use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::trace::{HandshakeTrace, TraceLevel};

use crate::app::{EditFailedAuth, ReconnectActivePane};
use crate::theme::metrics::CONTROL_SM_FONT_SIZE;
use crate::theme::tokens::{RADIUS_MD, RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{ActionButton, ButtonSize, ButtonVariant},
    icon, mono, row,
};

pub(in crate::ui) struct ConnectionErrorBanner;

impl ConnectionErrorBanner {
    pub fn element(cx: &App) -> impl IntoElement {
        let mut sample = HandshakeTrace::default();
        sample.push(0, TraceLevel::Info, "tcp", "Dialing TCP 10.0.1.5:22");
        sample.push(
            14,
            TraceLevel::Info,
            "kex",
            "Negotiated kex=curve25519-sha256, cipher=aes256-gcm@openssh.com",
        );
        sample.push(
            31,
            TraceLevel::Error,
            "auth",
            "Permission denied (publickey)",
        );
        Self::render_static(
            "Permission denied (publickey) — retry with another key",
            &sample,
            false,
            cx,
        )
    }

    pub fn for_error(
        message: impl Into<SharedString>,
        trace: &HandshakeTrace,
        expanded: bool,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let has_trace = !trace.is_empty();
        let trace_text = trace.format_log();
        let copy_payload = trace_text.clone();
        column()
            .id("ConnectionErrorBanner")
            .p(SPACE_MD)
            .gap(SPACE_SM)
            .flex_shrink_0()
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(theme.danger)
            .bg(theme.group_box)
            .child(
                row()
                    .gap(SPACE_MD)
                    .child(icon(IconName::X, theme.danger))
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.danger)
                            .min_w_0()
                            .child(message.into()),
                    )
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .flex_shrink_0()
                            .when(has_trace, |actions| {
                                actions
                                    .child(
                                        ActionButton::styled(
                                            "ToggleConnectionTrace",
                                            if expanded {
                                                "Hide Trace"
                                            } else {
                                                "Show Connection Trace"
                                            },
                                            Some(if expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::Terminal
                                            }),
                                            ButtonVariant::Secondary,
                                            ButtonSize::Compact,
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.toggle_active_pane_trace(cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        ActionButton::styled(
                                            "CopyConnectionTrace",
                                            "Copy Trace",
                                            Some(IconName::Copy),
                                            ButtonVariant::Secondary,
                                            ButtonSize::Compact,
                                            cx,
                                        )
                                        .tooltip(|window, cx| {
                                            Tooltip::new(
                                                "Copy redacted handshake diagnostics to clipboard",
                                            )
                                            .build(window, cx)
                                        })
                                        .on_click(
                                            move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_payload.clone(),
                                                ));
                                            },
                                        ),
                                    )
                            })
                            .child(
                                ActionButton::with_icon(
                                    "ReconnectBanner",
                                    "Reconnect",
                                    IconName::RefreshCw,
                                    true,
                                    cx,
                                )
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(ReconnectActivePane), cx)
                                }),
                            )
                            .child(
                                ActionButton::element("EditAuth", "Edit Auth", false, cx).on_click(
                                    |_, window, cx| {
                                        window.dispatch_action(Box::new(EditFailedAuth), cx)
                                    },
                                ),
                            ),
                    ),
            )
            .when(expanded && has_trace, |banner| {
                banner.child(render_trace_panel(trace, cx))
            })
    }

    fn render_static(
        message: impl Into<SharedString>,
        trace: &HandshakeTrace,
        expanded: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        column()
            .id("ConnectionErrorBanner")
            .p(SPACE_MD)
            .gap(SPACE_SM)
            .flex_shrink_0()
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(theme.danger)
            .bg(theme.group_box)
            .child(
                row()
                    .gap(SPACE_MD)
                    .child(icon(IconName::X, theme.danger))
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.danger)
                            .min_w_0()
                            .child(message.into()),
                    )
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .flex_shrink_0()
                            .child(ActionButton::styled(
                                "ToggleConnectionTracePreview",
                                "Show Connection Trace",
                                Some(IconName::Terminal),
                                ButtonVariant::Secondary,
                                ButtonSize::Compact,
                                cx,
                            ))
                            .child(ActionButton::with_icon(
                                "ReconnectBanner",
                                "Reconnect",
                                IconName::RefreshCw,
                                true,
                                cx,
                            ))
                            .child(ActionButton::element("EditAuth", "Edit Auth", false, cx)),
                    ),
            )
            .when(expanded && !trace.is_empty(), |banner| {
                banner.child(render_trace_panel(trace, cx))
            })
    }
}

fn render_trace_panel(trace: &HandshakeTrace, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    column()
        .id("ConnectionTraceLog")
        .w_full()
        .max_h(px(220.0))
        .overflow_y_scroll()
        .p(SPACE_SM)
        .gap(px(2.0))
        .rounded(RADIUS_SM)
        .bg(theme.background)
        .border(HAIRLINE)
        .border_color(theme.border)
        .children(trace.entries.iter().map(|entry| {
            let secs = entry.elapsed_ms as f64 / 1000.0;
            let color = match entry.level {
                TraceLevel::Info => theme.secondary_foreground,
                TraceLevel::Success => theme.success,
                TraceLevel::Warning => theme.warning,
                TraceLevel::Error => theme.danger,
            };
            row()
                .w_full()
                .min_w_0()
                .gap(SPACE_XS)
                .items_start()
                .child(
                    mono(cx)
                        .flex_shrink_0()
                        .text_size(CONTROL_SM_FONT_SIZE)
                        .text_color(theme.muted_foreground)
                        .child(format!("[+{secs:6.3}s]")),
                )
                .child(
                    mono(cx)
                        .flex_shrink_0()
                        .text_size(CONTROL_SM_FONT_SIZE)
                        .text_color(theme.primary)
                        .child(format!("[{}]", entry.stage)),
                )
                .child(
                    mono(cx)
                        .flex_1()
                        .min_w_0()
                        .text_size(CONTROL_SM_FONT_SIZE)
                        .text_color(color)
                        .child(entry.message.clone()),
                )
        }))
}
