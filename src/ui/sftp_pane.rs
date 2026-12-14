use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column,
    components::FileRow,
    icon, icon_slot, mono,
    preview::{Host, PROXMOX},
    row,
};

const FILES: &[FileRow] = &[
    FileRow {
        name: "multi-user.target.wants",
        size: "—",
        perms: "0755",
        modified: "Dec 10",
    },
    FileRow {
        name: "timers.target.wants",
        size: "—",
        perms: "0755",
        modified: "Nov 28",
    },
    FileRow {
        name: "pve-cluster.service",
        size: "1.2K",
        perms: "0644",
        modified: "Dec 12",
    },
    FileRow {
        name: "pveproxy.service",
        size: "856B",
        perms: "0644",
        modified: "Dec 12",
    },
    FileRow {
        name: "opencloud.service",
        size: "1.4K",
        perms: "0644",
        modified: "Dec 13",
    },
    FileRow {
        name: "backup.timer",
        size: "318B",
        perms: "0644",
        modified: "Dec 11",
    },
    FileRow {
        name: "zfs-import.service",
        size: "642B",
        perms: "0644",
        modified: "Nov 28",
    },
    FileRow {
        name: "sshd.service",
        size: "1.0K",
        perms: "0644",
        modified: "Dec 10",
    },
];

pub(super) struct SftpPane;

impl SftpPane {
    pub fn element(host: Option<Host>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let has_preview = host == Some(PROXMOX);
        column()
            .id("SftpPane")
            .w(px(380.0) + HAIRLINE)
            .max_w(relative(0.58))
            .h_full()
            .flex_shrink_0()
            .border_l(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                row()
                    .id("SftpPaneHeader")
                    .h(px(30.0))
                    .w_full()
                    .flex_shrink_0()
                    .px(SPACE_SM)
                    .gap(SPACE_XS)
                    .bg(theme.sidebar)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(icon(IconName::Folder, theme.primary))
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(if has_preview {
                                "/etc/systemd/system"
                            } else {
                                "/"
                            }),
                    )
                    .child(icon_slot(IconName::Upload, theme.secondary_foreground))
                    .child(icon_slot(IconName::RefreshCw, theme.secondary_foreground))
                    .child(icon_slot(IconName::Eye, theme.secondary_foreground)),
            )
            .child(FileRow::header(cx))
            .child(
                column()
                    .id("FileTable")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(has_preview, |table| {
                        table.children(
                            FILES
                                .iter()
                                .map(|file| file.element(file.name == "opencloud.service", cx)),
                        )
                    })
                    .child(
                        div()
                            .px(SPACE_SM)
                            .py(SPACE_XS)
                            .text_color(theme.muted_foreground)
                            .child(if has_preview {
                                "8 items · 2 directories"
                            } else {
                                "0 items"
                            }),
                    ),
            )
            .when(has_preview, |pane| pane.child(Self::transfer(cx)))
    }

    fn transfer(cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("TransferBar")
            .px(SPACE_MD)
            .py(SPACE_SM)
            .gap(SPACE_SM)
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .child(
                row()
                    .gap(SPACE_SM)
                    .child(icon(IconName::Upload, theme.primary))
                    .child(div().flex_1().child("1 active upload"))
                    .child(
                        mono(cx)
                            .text_color(theme.secondary_foreground)
                            .child("2.4 MB/s"),
                    ),
            )
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("opencloud.service"),
                    )
                    .child(mono(cx).text_color(theme.primary).child("64%")),
            )
            .child(
                div()
                    .h(SPACE_XS)
                    .w_full()
                    .rounded(RADIUS_SM)
                    .bg(theme.popover)
                    .child(
                        div()
                            .w(relative(0.64))
                            .h_full()
                            .rounded(RADIUS_SM)
                            .bg(theme.primary),
                    ),
            )
    }
}
