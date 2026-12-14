use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, ThemeMode, input::InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{
    AddHost, CloseOverlay, CloseSession, EditHost, ShowHostKeyPreview, ToggleHostSidebar,
    ToggleQuickConnect, ToggleSftpPane, ToggleTheme, WORKSPACE_CONTEXT,
};
use crate::theme::{
    self,
    tokens::{RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS},
};
use crate::ui::{
    BODY_LINE, HAIRLINE, column,
    components::{TabItem, TabItemState},
    dot,
    host_editor_drawer::HostEditorDrawer,
    host_sidebar::HostSidebar,
    icon, icon_button, icon_slot, mono,
    preview::{Host, INITIAL_TABS, PROXMOX},
    quick_connect::QuickConnectPalette,
    row,
    sftp_pane::SftpPane,
    states::{HostKeyVerifyDialog, StatesReference},
    terminal_pane::TerminalPane,
};

enum Overlay {
    None,
    QuickConnect,
    HostEditor(Entity<HostEditorDrawer>),
    HostKey(Entity<HostEditorDrawer>),
}

pub struct WorkspaceMain {
    sidebar_open: bool,
    sftp_open: bool,
    states_preview: bool,
    overlay: Overlay,
    tabs: Vec<Host>,
    active_host: Option<Host>,
    terminal_focus: FocusHandle,
    overlay_focus: FocusHandle,
    host_filter: Entity<InputState>,
    command_input: Entity<InputState>,
}

impl WorkspaceMain {
    pub fn new(states_preview: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let terminal_focus = cx.focus_handle();
        let initial_focus = terminal_focus.clone();
        window.on_next_frame(move |window, cx| initial_focus.focus(window, cx));
        Self {
            sidebar_open: true,
            sftp_open: true,
            states_preview,
            overlay: Overlay::None,
            tabs: INITIAL_TABS.to_vec(),
            active_host: Some(PROXMOX),
            terminal_focus,
            overlay_focus: cx.focus_handle(),
            host_filter: cx
                .new(|cx| InputState::new(window, cx).placeholder("Filter hosts or tags...")),
            command_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("ssh user@host or search...")),
        }
    }

    pub(super) fn select_host(&mut self, host: Host, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.contains(&host) {
            self.tabs.push(host);
        }
        self.active_host = Some(host);
        self.overlay = Overlay::None;
        self.terminal_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn open_editor(
        &mut self,
        host: Option<Host>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Overlay::HostEditor(cx.new(|cx| HostEditorDrawer::new(host, window, cx)));
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::QuickConnect) {
            self.close_overlay(window, cx);
            return;
        }
        self.overlay = Overlay::QuickConnect;
        self.command_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::HostKey(editor) => {
                self.overlay = Overlay::HostEditor(editor);
                self.overlay_focus.focus(window, cx);
            }
            _ => self.terminal_focus.focus(window, cx),
        }
        cx.notify();
    }

    fn close_session(&mut self, host: Host, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| *tab == host) else {
            return;
        };
        self.tabs.remove(index);
        if self.active_host == Some(host) {
            self.active_host = self.tabs.get(index).or_else(|| self.tabs.last()).copied();
        }
        self.terminal_focus.focus(window, cx);
        cx.notify();
    }

    fn title_tab_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let quick_key = if cfg!(target_os = "macos") {
            "Cmd+K"
        } else {
            "Ctrl+K"
        };
        row()
            .id("TitleTabBar")
            .h(px(36.0))
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .child(
                icon_button(
                    "SidebarToggle",
                    IconName::PanelLeft,
                    theme.secondary_foreground,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .child(
                row()
                    .id("SessionTabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .children(self.tabs.iter().copied().map(|host| {
                        let state = if Some(host) == self.active_host {
                            TabItemState::Active
                        } else if host.latency.is_some() {
                            TabItemState::Inactive
                        } else {
                            TabItemState::Disconnected
                        };
                        TabItem::element(host.alias, state, cx)
                            .min_w(px(100.0))
                            .flex_shrink_1()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_host(host, window, cx)
                            }))
                            .child(TabItem::close_icon(cx).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_session(host, window, cx);
                                },
                            )))
                    }))
                    .child(
                        icon_button("NewTab", IconName::Plus, theme.secondary_foreground, cx)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                            ),
                    ),
            )
            .child(
                row()
                    .h_full()
                    .flex_shrink_0()
                    .gap(SPACE_XS)
                    .pr(SPACE_SM)
                    .child(
                        row()
                            .id("QuickConnect")
                            .gap(SPACE_SM)
                            .h(px(26.0))
                            .px(SPACE_SM)
                            .rounded(RADIUS_SM)
                            .bg(theme.popover)
                            .text_color(theme.secondary_foreground)
                            .cursor_pointer()
                            .child(icon(IconName::Search, theme.secondary_foreground))
                            .child(div().whitespace_nowrap().child("Quick Connect"))
                            .child(mono(cx).whitespace_nowrap().child(quick_key))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                            ),
                    )
                    .child(icon_slot(IconName::Columns2, theme.secondary_foreground))
                    .child(
                        icon_button(
                            "SftpDrawerToggle",
                            IconName::Folder,
                            if self.sftp_open {
                                theme.primary
                            } else {
                                theme.secondary_foreground
                            },
                            cx,
                        )
                        .when(self.sftp_open, |button| button.bg(theme.popover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sftp_open = !this.sftp_open;
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(
                            "Settings",
                            IconName::Settings,
                            theme.secondary_foreground,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_editor(this.active_host, window, cx)
                        })),
                    ),
            )
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        if !self.sidebar_open && matches!(self.overlay, Overlay::None) {
            self.terminal_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn status_bar(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let connected = self.active_host.is_some_and(|host| host.latency.is_some());
        row()
            .id("StatusBar")
            .h(px(24.0))
            .px(SPACE_MD)
            .gap(SPACE_MD)
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .text_color(theme.secondary_foreground)
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(dot(if connected {
                        theme.success
                    } else {
                        theme.muted_foreground
                    }))
                    .child(if connected {
                        "Connected • ed25519 (agent)"
                    } else {
                        "Disconnected"
                    }),
            )
            .when(self.active_host == Some(PROXMOX), |bar| {
                bar.child(
                    row()
                        .gap(SPACE_XS)
                        .child(icon(IconName::Link2, theme.success))
                        .child("2 Tunnels Active"),
                )
            })
            .child(div().flex_1())
            .children(self.active_host.map(|host| {
                mono(cx).whitespace_nowrap().child(format!(
                    "UTF-8 • 142×44 • {}",
                    if host == PROXMOX {
                        "11ms"
                    } else {
                        host.latency.unwrap_or("—")
                    }
                ))
            }))
    }

    fn workspace(&self, cx: &Context<Self>) -> impl IntoElement {
        column()
            .size_full()
            .child(self.title_tab_bar(cx))
            .child(
                row()
                    .id("BodyRow")
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .when(self.sidebar_open, |body| {
                        body.child(HostSidebar::element(
                            self.active_host,
                            &self.host_filter,
                            cx,
                        ))
                    })
                    .child(
                        row()
                            .id("WorkspaceSplit")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .items_start()
                            .child(TerminalPane::element(
                                self.active_host,
                                &self.terminal_focus,
                                cx,
                            ))
                            .when(self.sftp_open, |split| {
                                split.child(SftpPane::element(self.active_host, cx))
                            }),
                    ),
            )
            .child(self.status_bar(cx))
    }

    fn overlay_layer(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let layer = div()
            .absolute()
            .inset_0()
            .id("WorkspaceOverlay")
            .track_focus(&self.overlay_focus)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("OverlayBackdrop")
                    .occlude()
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseOverlay), cx)),
            );
        match &self.overlay {
            Overlay::None => None,
            Overlay::QuickConnect => Some(
                layer
                    .flex()
                    .justify_center()
                    .items_start()
                    .px(SPACE_LG)
                    .pt(SPACE_LG * 4.0)
                    .pb(SPACE_LG)
                    .child(QuickConnectPalette::element(&self.command_input, cx)),
            ),
            Overlay::HostEditor(editor) => Some(
                layer.flex().justify_end().child(
                    div()
                        .w(px(420.0))
                        .max_w_full()
                        .h_full()
                        .child(editor.clone()),
                ),
            ),
            Overlay::HostKey(editor) => Some(
                layer
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(px(420.0))
                            .max_w_full()
                            .child(editor.clone()),
                    )
                    .child(
                        row()
                            .absolute()
                            .inset_0()
                            .justify_center()
                            .px(SPACE_LG)
                            .child(
                                div()
                                    .w(px(800.0))
                                    .max_w_full()
                                    .child(HostKeyVerifyDialog::element(cx)),
                            ),
                    ),
            ),
        }
    }
}

impl Render for WorkspaceMain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("WorkspaceMain")
            .key_context(WORKSPACE_CONTEXT)
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .line_height(BODY_LINE)
            .on_action(cx.listener(|this, _: &ToggleHostSidebar, window, cx| {
                this.toggle_sidebar(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSftpPane, _, cx| {
                this.sftp_open = !this.sftp_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleQuickConnect, window, cx| {
                this.toggle_palette(window, cx)
            }))
            .on_action(cx.listener(|_, _: &ToggleTheme, _, cx| {
                let mode = if cx.theme().mode == ThemeMode::Dark {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                theme::apply(mode, cx);
            }))
            .on_action(cx.listener(|this, _: &EditHost, window, cx| {
                this.open_editor(this.active_host, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddHost, window, cx| {
                this.open_editor(None, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &CloseOverlay, window, cx| this.close_overlay(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| {
                if matches!(this.overlay, Overlay::None) {
                    if let Some(host) = this.active_host {
                        this.close_session(host, window, cx);
                    }
                } else {
                    this.close_overlay(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowHostKeyPreview, window, cx| {
                if let Overlay::HostEditor(editor) = &this.overlay {
                    this.overlay = Overlay::HostKey(editor.clone());
                    this.overlay_focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .when_else(
                self.states_preview,
                |view| view.child(StatesReference::element(&self.terminal_focus, cx)),
                |view| view.child(self.workspace(cx)),
            )
            .children(self.overlay_layer(cx))
    }
}
