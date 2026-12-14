use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::app::{AddHost, ImportSshConfig};
use crate::theme::tokens::{RADIUS_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{column, components::ActionButton, icon, row};

pub(in crate::ui) struct EmptyVaultState;

impl EmptyVaultState {
    pub fn element(importing: bool, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        super::card(cx)
            .id("EmptyVaultState")
            .child(
                row()
                    .gap(SPACE_MD)
                    .child(
                        row()
                            .size(px(40.0))
                            .flex_shrink_0()
                            .justify_center()
                            .rounded(RADIUS_LG)
                            .bg(theme.popover)
                            .child(icon(IconName::Server, theme.secondary_foreground)),
                    )
                    .child(
                        column()
                            .gap(SPACE_XS)
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("No hosts configured"),
                            )
                            .child(
                                div()
                                    .text_color(theme.secondary_foreground)
                                    .child("Add a host or import your existing SSH configuration."),
                            ),
                    ),
            )
            .child(
                row()
                    .justify_end()
                    .flex_wrap()
                    .gap(SPACE_SM)
                    .child(
                        ActionButton::element(
                            "Import",
                            if importing {
                                "Importing…"
                            } else {
                                "Import ~/.ssh/config"
                            },
                            false,
                            cx,
                        )
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(ImportSshConfig), cx)
                        }),
                    )
                    .child(
                        ActionButton::element("AddHost", "Add Host", true, cx).on_click(
                            |_, window, cx| window.dispatch_action(Box::new(AddHost), cx),
                        ),
                    ),
            )
    }
}
