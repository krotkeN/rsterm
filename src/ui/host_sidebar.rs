use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
};
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{HostRow, HostRowState},
    icon, icon_button,
    preview::{HOMELAB, Host, PRODUCTION},
    row,
};

pub(super) struct HostSidebar;

impl HostSidebar {
    pub fn element(
        selected: Option<Host>,
        filter: &Entity<InputState>,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("HostSidebar")
            .w(px(240.0))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r(HAIRLINE)
            .border_color(theme.border)
            .child(
                column()
                    .pt(SPACE_MD)
                    .pb(SPACE_SM)
                    .px(SPACE_SM)
                    .gap(SPACE_SM)
                    .child(
                        row()
                            .h(px(16.0))
                            .justify_between()
                            .child(div().text_color(theme.secondary_foreground).child("HOSTS"))
                            .child(
                                icon_button(
                                    "AddHost",
                                    IconName::Plus,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .size(px(16.0))
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.open_editor(None, window, cx),
                                )),
                            ),
                    )
                    .child(
                        row()
                            .id("HostFilter")
                            .h(px(30.0))
                            .px(SPACE_SM)
                            .gap(SPACE_SM)
                            .bg(theme.background)
                            .rounded(RADIUS_SM)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .child(icon(IconName::Search, theme.secondary_foreground))
                            .child(
                                Input::new(filter)
                                    .appearance(false)
                                    .focus_bordered(false)
                                    .text_size(theme.font_size)
                                    .p_0(),
                            ),
                    ),
            )
            .child(
                column()
                    .id("HostTree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(SPACE_SM)
                    .px(SPACE_SM)
                    .child(Self::group("Homelab", HOMELAB, selected, cx))
                    .child(Self::group("Production", PRODUCTION, selected, cx)),
            )
            .child(
                row()
                    .id("BottomNavStrip")
                    .h(px(36.0))
                    .flex_shrink_0()
                    .px(SPACE_XS)
                    .gap(SPACE_XS)
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .child(
                        row()
                            .flex_1()
                            .justify_center()
                            .gap(SPACE_XS)
                            .h(px(28.0))
                            .rounded(RADIUS_SM)
                            .bg(theme.popover)
                            .text_color(theme.primary)
                            .child(icon(IconName::Server, theme.primary))
                            .child("Hosts"),
                    )
                    .children(
                        [
                            IconName::KeyRound,
                            IconName::CodeXml,
                            IconName::ArrowRightLeft,
                        ]
                        .map(|glyph| {
                            row()
                                .flex_1()
                                .h(px(28.0))
                                .justify_center()
                                .child(icon(glyph, theme.secondary_foreground))
                        }),
                    ),
            )
    }

    fn group(
        name: &'static str,
        hosts: &'static [Host],
        selected: Option<Host>,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id((ElementId::from("HostGroup"), name))
            .flex_shrink_0()
            .child(
                row()
                    .h(px(28.0))
                    .gap(SPACE_XS)
                    .px(SPACE_XS)
                    .child(icon(IconName::ChevronDown, theme.secondary_foreground))
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.secondary_foreground)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(hosts.len().to_string()),
                    ),
            )
            .children(hosts.iter().map(|&host| {
                let state = if selected == Some(host) {
                    HostRowState::Selected
                } else {
                    HostRowState::Default
                };
                HostRow::element(host, state, true, cx)
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.select_host(host, window, cx);
                        if event.click_count() == 2 {
                            this.open_editor(Some(host), window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            this.open_editor(Some(host), window, cx);
                        }),
                    )
            }))
    }
}
