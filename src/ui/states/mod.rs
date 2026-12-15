mod empty_vault;
mod error_banner;
mod host_key_dialog;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use rsterm::domain::host::{AuthMethod, Folder, Host, HostRecord, Saved};
use rsterm::storage::vault::VaultSnapshot;

use crate::theme::tokens::{RADIUS_LG, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column,
    components::{HostRow, HostRowState, TabItem, TabItemState},
    row,
};

pub(super) use self::{
    empty_vault::EmptyVaultState, error_banner::ConnectionErrorBanner,
    host_key_dialog::HostKeyVerifyDialog,
};

pub(super) struct StatesReference;

impl StatesReference {
    pub fn vault() -> VaultSnapshot {
        VaultSnapshot {
            hosts: vec![Saved {
                id: 1,
                value: HostRecord {
                    host: preview_host(),
                    folder: Some(1),
                    tags: vec![1, 2],
                    startup_snippet: None,
                    has_secret: false,
                    last_connected_at_ms: None,
                    pinned: false,
                    jump_host_id: None,
                    forward_agent: false,
                    startup_command: None,
                },
            }],
            folders: vec![Saved {
                id: 1,
                value: Folder {
                    name: "Homelab".into(),
                    parent: None,
                },
            }],
            tags: vec![
                Saved {
                    id: 1,
                    value: "pve".into(),
                },
                Saved {
                    id: 2,
                    value: "homelab".into(),
                },
            ],
            recent: vec![1],
            ..VaultSnapshot::default()
        }
    }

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
                    .child(EmptyVaultState::element(false, cx))
                    .child(HostKeyVerifyDialog::element(cx))
                    .child(ConnectionErrorBanner::element(cx))
                    .child(Self::variants(cx)),
            )
    }

    fn variants(cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let host = preview_host();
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
                                    .child(HostRow::element(
                                        0,
                                        &host,
                                        Some("pve"),
                                        state,
                                        false,
                                        cx,
                                    ))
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
                            .into_iter()
                            .enumerate()
                            .map(|(index, (label, state))| {
                                column()
                                    .id((ElementId::from("TabItemVariant"), label))
                                    .flex_1()
                                    .gap(SPACE_XS)
                                    .child(
                                        div().text_color(theme.secondary_foreground).child(label),
                                    )
                                    .child(
                                        TabItem::element(
                                            index,
                                            host.alias.clone(),
                                            state,
                                            state != TabItemState::Disconnected,
                                            false,
                                            None,
                                            cx,
                                        )
                                        .child(TabItem::close_icon(index, cx)),
                                    )
                            }),
                        ),
                    ),
            )
    }
}

fn preview_host() -> Host {
    Host {
        alias: "proxmox-home".into(),
        address: "192.168.1.10".into(),
        user: Some("root".into()),
        auth: AuthMethod::Key,
        identity_files: vec!["id_ed25519_homelab".into()],
        ..Host::default()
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
