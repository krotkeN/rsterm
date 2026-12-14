use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::app::EditFailedAuth;
use crate::theme::tokens::{RADIUS_MD, SPACE_MD};
use crate::ui::{HAIRLINE, components::ActionButton, icon, row};

pub(in crate::ui) struct ConnectionErrorBanner;

impl ConnectionErrorBanner {
    pub fn element(cx: &App) -> impl IntoElement {
        Self::for_error("Permission denied (publickey) — retry with another key", cx)
    }

    pub fn for_error(message: impl Into<SharedString>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        row()
            .id("ConnectionErrorBanner")
            .p(SPACE_MD)
            .gap(SPACE_MD)
            .flex_shrink_0()
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(theme.danger)
            .bg(theme.group_box)
            .child(icon(IconName::X, theme.danger))
            .child(
                div()
                    .flex_1()
                    .text_color(theme.danger)
                    .min_w_0()
                    .child(message.into()),
            )
            .child(
                ActionButton::element("EditAuth", "Edit Auth", false, cx)
                    .flex_shrink_0()
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(EditFailedAuth), cx)),
            )
    }
}
