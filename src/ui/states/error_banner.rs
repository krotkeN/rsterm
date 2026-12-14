use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::app::EditHost;
use crate::theme::tokens::{RADIUS_MD, SPACE_MD};
use crate::ui::{HAIRLINE, components::ActionButton, icon, row};

pub(in crate::ui) struct ConnectionErrorBanner;

impl ConnectionErrorBanner {
    pub fn element(cx: &App) -> impl IntoElement {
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
                    .child("Permission denied (publickey) — retry with another key"),
            )
            .child(
                ActionButton::element("EditAuth", "Edit Auth", false, cx)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(EditHost), cx)),
            )
    }
}
