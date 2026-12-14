mod empty_vault;
mod error_banner;
mod host_key_dialog;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_LG, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column,
    components::{HostRow, HostRowState, TabItem, TabItemState},
    preview::PROXMOX,
    row,
};

pub(super) use self::{
    empty_vault::EmptyVaultState, error_banner::ConnectionErrorBanner,
    host_key_dialog::HostKeyVerifyDialog,
};

pub(super) struct StatesReference;

impl StatesReference {
    pub fn element(focus: &FocusHandle, cx: &App) -> impl IntoElement {
        column()
            .id("StatesReference")
            .track_focus(focus)
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .child(
                column()
                    .w(px(800.0))
                    .max_w_full()
                    .flex_shrink_0()
                    .gap(SPACE_LG)
                    .child(EmptyVaultState::element(cx))
                    .child(HostKeyVerifyDialog::element(cx))
                    .child(ConnectionErrorBanner::element(cx))
                    .child(Self::variants(cx)),
            )
    }

    fn variants(cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        card(cx)
            .id("ComponentVariantsStrip")
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Component variants"),
            )
            .child(
                div()
                    .text_color(theme.secondary_foreground)
                    .child("Native component sets · State property"),
            )
            .child(
                column()
                    .gap(SPACE_SM)
                    .child(
                        div()
                            .text_color(theme.secondary_foreground)
                            .child("HostRow"),
                    )
                    .child(
                        row().gap(SPACE_MD).children(
                            [
                                ("Default", HostRowState::Default),
                                ("Hover", HostRowState::Hover),
                                ("Selected", HostRowState::Selected),
                            ]
                            .map(|(label, state)| {
                                column()
                                    .id((ElementId::from("HostRowVariant"), label))
                                    .flex_1()
                                    .gap(SPACE_XS)
                                    .child(
                                        div().text_color(theme.secondary_foreground).child(label),
                                    )
                                    .child(HostRow::element(PROXMOX, state, false, cx))
                            }),
                        ),
                    ),
            )
            .child(
                column()
                    .gap(SPACE_SM)
                    .child(
                        div()
                            .text_color(theme.secondary_foreground)
                            .child("TabItem"),
                    )
                    .child(
                        row().gap(SPACE_MD).children(
                            [
                                ("Inactive", TabItemState::Inactive),
                                ("Active", TabItemState::Active),
                                ("Disconnected", TabItemState::Disconnected),
                            ]
                            .map(|(label, state)| {
                                column()
                                    .id((ElementId::from("TabItemVariant"), label))
                                    .flex_1()
                                    .gap(SPACE_XS)
                                    .child(
                                        div().text_color(theme.secondary_foreground).child(label),
                                    )
                                    .child(
                                        TabItem::element(PROXMOX.alias, state, cx)
                                            .child(TabItem::close_icon(cx)),
                                    )
                            }),
                        ),
                    ),
            )
    }
}

fn card(cx: &App) -> Div {
    column()
        .w_full()
        .flex_shrink_0()
        .p(SPACE_LG)
        .gap(SPACE_MD)
        .rounded(RADIUS_LG)
        .bg(cx.theme().group_box)
        .border(HAIRLINE)
        .border_color(cx.theme().border)
}
