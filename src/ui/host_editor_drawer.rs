use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{CloseOverlay, ShowHostKeyPreview};
use crate::theme::tokens::{RADIUS_LG, RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column, components::ActionButton, icon, icon_button, mono, preview::Host, row,
    separator, tag,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthMethod {
    Key,
    Agent,
    Password,
}

pub(super) struct HostEditorDrawer {
    host: Option<Host>,
    alias: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
    password: Entity<InputState>,
    auth: AuthMethod,
    advanced: bool,
    forward_agent: bool,
}

impl HostEditorDrawer {
    pub fn new(host: Option<Host>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            host,
            alias: cx.new(|cx| {
                InputState::new(window, cx).default_value(host.map_or("", |host| host.alias))
            }),
            address: cx.new(|cx| {
                InputState::new(window, cx).default_value(host.map_or("", |host| host.address))
            }),
            port: cx.new(|cx| InputState::new(window, cx).default_value("22")),
            password: cx.new(|cx| InputState::new(window, cx).masked(true)),
            auth: AuthMethod::Key,
            advanced: true,
            forward_agent: false,
        }
    }

    fn control(cx: &App) -> Div {
        row()
            .h(px(30.0))
            .gap(SPACE_XS)
            .px(SPACE_SM)
            .rounded(RADIUS_SM)
            .bg(cx.theme().background)
            .border(HAIRLINE)
            .border_color(cx.theme().border)
    }

    fn field(label: &'static str, field: impl IntoElement, cx: &App) -> Div {
        column()
            .gap(SPACE_XS)
            .child(
                div()
                    .text_color(cx.theme().secondary_foreground)
                    .child(label),
            )
            .child(field)
    }

    fn input(label: &'static str, input: &Entity<InputState>, cx: &App) -> Div {
        Self::field(
            label,
            Self::control(cx).child(
                mono(cx).flex_1().min_w_0().child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(cx.theme().font_size)
                        .p_0(),
                ),
            ),
            cx,
        )
    }

    fn choice(label: &'static str, value: &str, monospaced: bool, cx: &App) -> Div {
        Self::field(
            label,
            Self::control(cx)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(monospaced, |label| {
                            label.font_family(cx.theme().mono_font_family.clone())
                        })
                        .when(value == "None", |label| {
                            label.text_color(cx.theme().muted_foreground)
                        })
                        .child(SharedString::from(value.to_owned())),
                )
                .child(icon(IconName::ChevronDown, cx.theme().secondary_foreground)),
            cx,
        )
    }

    fn general(&self, cx: &App) -> impl IntoElement {
        column()
            .id("General")
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(section_title("General"))
            .child(Self::input("Alias", &self.alias, cx))
            .child(
                row()
                    .gap(SPACE_SM)
                    .child(Self::input("Hostname/IP", &self.address, cx).flex_1())
                    .child(
                        Self::input("Port", &self.port, cx)
                            .w(px(80.0))
                            .flex_shrink_0(),
                    ),
            )
            .child(Self::choice(
                "Folder",
                self.host.map_or("None", |host| host.folder),
                false,
                cx,
            ))
            .child(Self::field(
                "Tags",
                Self::control(cx)
                    .children(
                        self.host
                            .map(|host| tag(host.tag, cx).h(px(20.0)).px(SPACE_SM)),
                    )
                    .when(
                        self.host.is_some_and(|host| host.folder == "Homelab"),
                        |row| row.child(tag("homelab", cx).h(px(20.0)).px(SPACE_SM)),
                    )
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("+ Add tag"),
                    ),
                cx,
            ))
    }

    fn authentication(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("Authentication")
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(section_title("Authentication"))
            .child(
                row()
                    .id("AuthMethod")
                    .h(px(34.0))
                    .gap(SPACE_XS)
                    .p(SPACE_XS)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.background)
                    .children(
                        [
                            ("SSH Key", AuthMethod::Key),
                            ("Agent", AuthMethod::Agent),
                            ("Password", AuthMethod::Password),
                        ]
                        .map(|(label, method)| {
                            row()
                                .id((ElementId::from("AuthSegment"), label))
                                .flex_1()
                                .h_full()
                                .justify_center()
                                .rounded(RADIUS_SM)
                                .cursor_pointer()
                                .text_color(theme.secondary_foreground)
                                .when(self.auth == method, |segment| {
                                    segment
                                        .bg(theme.popover)
                                        .border(HAIRLINE)
                                        .border_color(theme.ring)
                                        .text_color(theme.primary)
                                })
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.auth = method;
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(match self.auth {
                AuthMethod::Key => column()
                    .gap(SPACE_SM)
                    .child(Self::choice(
                        "Key",
                        if self.host.is_some_and(|host| host.folder == "Homelab") {
                            "id_ed25519_homelab"
                        } else {
                            "None"
                        },
                        true,
                        cx,
                    ))
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child("Private key stays on this device."),
                    ),
                AuthMethod::Agent => div()
                    .text_color(theme.muted_foreground)
                    .child("Use a key from the local SSH agent."),
                AuthMethod::Password => Self::input("Password", &self.password, cx),
            })
    }

    fn advanced(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("Advanced")
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(
                row()
                    .id("ToggleAdvanced")
                    .gap(SPACE_SM)
                    .cursor_pointer()
                    .child(icon(
                        if self.advanced {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        },
                        theme.secondary_foreground,
                    ))
                    .child(section_title("Advanced").flex_1())
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(if self.advanced {
                                "Expanded"
                            } else {
                                "Collapsed"
                            }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .when(self.advanced, |section| {
                section
                    .child(Self::choice("Jump Host / ProxyJump", "None", false, cx))
                    .child(Self::choice("Startup Snippet", "None", false, cx))
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(
                                column()
                                    .flex_1()
                                    .gap(SPACE_XS)
                                    .child("Forward Agent")
                                    .child(
                                        div()
                                            .text_color(theme.muted_foreground)
                                            .child("Expose local SSH agent to the remote host."),
                                    ),
                            )
                            .child(
                                row()
                                    .id("ForwardAgent")
                                    .w(px(32.0))
                                    .h(px(20.0))
                                    .px(SPACE_XS)
                                    .rounded(RADIUS_LG)
                                    .border(HAIRLINE)
                                    .border_color(theme.border)
                                    .cursor_pointer()
                                    .bg(if self.forward_agent {
                                        theme.primary
                                    } else {
                                        theme.popover
                                    })
                                    .when(self.forward_agent, |toggle| toggle.justify_end())
                                    .child(div().size(px(12.0)).rounded_full().bg(
                                        if self.forward_agent {
                                            theme.primary_foreground
                                        } else {
                                            theme.secondary_foreground
                                        },
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.forward_agent = !this.forward_agent;
                                        cx.notify();
                                    })),
                            ),
                    )
            })
    }
}

impl Render for HostEditorDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let title = self
            .host
            .map(|host| format!("Edit Host — {}", host.alias))
            .unwrap_or_else(|| "Add Host".into());
        column()
            .id("HostEditorDrawer")
            .size_full()
            .occlude()
            .bg(theme.group_box)
            .border(HAIRLINE)
            .border_color(theme.border)
            .child(
                row()
                    .id("DrawerHeader")
                    .h(px(44.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .flex_shrink_0()
                    .bg(theme.sidebar)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(section_title(title).flex_1().truncate())
                    .child(
                        icon_button(
                            "CloseHostEditor",
                            IconName::X,
                            theme.secondary_foreground,
                            cx,
                        )
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseOverlay), cx)
                        }),
                    ),
            )
            .child(
                column()
                    .id("FormContent")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(SPACE_LG)
                    .gap(SPACE_LG)
                    .child(self.general(cx))
                    .child(separator(cx))
                    .child(self.authentication(cx))
                    .child(separator(cx))
                    .child(self.advanced(cx)),
            )
            .child(
                row()
                    .id("StickyFooter")
                    .h(px(56.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .flex_shrink_0()
                    .bg(theme.sidebar)
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .child(
                        ActionButton::element("TestConnection", "Test Connection", false, cx)
                            .flex_1()
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowHostKeyPreview), cx)
                            }),
                    )
                    .child(
                        ActionButton::element("SaveHost", "Save Host", true, cx)
                            .flex_1()
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(CloseOverlay), cx)
                            }),
                    ),
            )
    }
}

fn section_title(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}
