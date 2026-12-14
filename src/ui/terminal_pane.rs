use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::tokens::{DARK, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column, icon, icon_slot, mono,
    preview::{Host, PROXMOX},
    row, terminal_background, terminal_text,
};

enum Line {
    Primary,
    Secondary,
    Prompt,
}

use Line::{Primary, Prompt, Secondary};

const TRANSCRIPT: &[(Line, &str)] = &[
    (
        Secondary,
        "Last login: Sun Dec 13 22:41:08 2026 from 192.168.1.42",
    ),
    (
        Secondary,
        "Linux proxmox-home 6.17.13-2-pve #1 SMP PREEMPT_DYNAMIC x86_64",
    ),
    (Primary, ""),
    (Prompt, "root@proxmox-home:~# pveversion && uptime"),
    (
        Primary,
        "pve-manager/9.2.10 (running kernel: 6.17.13-2-pve)",
    ),
    (
        Primary,
        " 22:43:18 up 12 days,  4:18,  1 user,  load average: 0.21, 0.18, 0.16",
    ),
    (Primary, ""),
    (Prompt, "root@proxmox-home:~# systemctl --failed"),
    (Secondary, "  UNIT  LOAD  ACTIVE  SUB  DESCRIPTION"),
    (Primary, "0 loaded units listed."),
    (Primary, ""),
    (Prompt, "root@proxmox-home:~# zpool status tank"),
    (Primary, "  pool: tank"),
    (Prompt, " state: ONLINE"),
    (
        Primary,
        "  scan: scrub repaired 0B in 00:47:21 with 0 errors",
    ),
    (Primary, "config:"),
    (Primary, ""),
    (
        Secondary,
        "        NAME          STATE     READ WRITE CKSUM",
    ),
    (Primary, "        tank          ONLINE       0     0     0"),
    (Primary, "          mirror-0    ONLINE       0     0     0"),
    (Primary, "            sda       ONLINE       0     0     0"),
    (Primary, "            sdb       ONLINE       0     0     0"),
    (Primary, "          mirror-1    ONLINE       0     0     0"),
    (Primary, "            sdc       ONLINE       0     0     0"),
    (Primary, "            sdd       ONLINE       0     0     0"),
    (Primary, ""),
    (Prompt, "errors: No known data errors"),
    (Primary, ""),
    (
        Prompt,
        "root@proxmox-home:~# journalctl -u pveproxy -n 6 --no-pager",
    ),
    (
        Primary,
        "Dec 13 22:32:01 proxmox-home pveproxy[1842]: worker started",
    ),
    (
        Primary,
        "Dec 13 22:33:08 proxmox-home pveproxy[1842]: worker exit",
    ),
    (
        Primary,
        "Dec 13 22:33:08 proxmox-home pveproxy[1901]: worker started",
    ),
    (
        Primary,
        "Dec 13 22:37:14 proxmox-home pveproxy[1901]: auth OK",
    ),
    (
        Primary,
        "Dec 13 22:41:02 proxmox-home pveproxy[1901]: worker started",
    ),
    (
        Primary,
        "Dec 13 22:42:56 proxmox-home pveproxy[1901]: worker exit",
    ),
    (Primary, ""),
];

// Width of the longest mock transcript line at the reference font size.
const TRANSCRIPT_WIDTH: Pixels = px(500.0);

pub(super) struct TerminalPane;

impl TerminalPane {
    pub fn element(host: Option<Host>, focus: &FocusHandle, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let heading = host.map(|host| {
            format!(
                "{}@{} (~) • SSH-2 • {}",
                host.user,
                host.alias,
                host.latency.unwrap_or("offline")
            )
        });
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
                            .child(heading.unwrap_or_else(|| "No active session".into())),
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
                    .overflow_scroll()
                    .px(SPACE_LG)
                    .py(SPACE_MD)
                    .font_family(theme.mono_font_family.clone())
                    .line_height(px(18.0))
                    .text_color(terminal_text())
                    .when(host == Some(PROXMOX), |body| {
                        body.children(TRANSCRIPT.iter().map(|(role, line)| {
                            let color = match role {
                                Primary => terminal_text(),
                                Secondary => rgb(DARK.text_secondary).into(),
                                Prompt => theme.success,
                            };
                            div()
                                .h(px(18.0))
                                .flex_shrink_0()
                                .w_full()
                                .min_w(TRANSCRIPT_WIDTH)
                                .whitespace_nowrap()
                                .text_color(color)
                                .child(*line)
                        }))
                    })
                    .children(host.map(|host| {
                        row()
                            .h(px(18.0))
                            .flex_shrink_0()
                            .gap(SPACE_XS)
                            .child(div().truncate().text_color(theme.success).child(format!(
                                "{}@{}:~{}",
                                host.user,
                                host.alias,
                                if host.user == "root" { "#" } else { "$" }
                            )))
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(14.0))
                                    .flex_shrink_0()
                                    .bg(terminal_text()),
                            )
                    })),
            )
    }
}
