use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    host::RecordId,
    panes::{Direction, PaneId, PaneTree, SplitAxis, should_keep_broadcast},
    trace::HandshakeTrace,
};
use rsterm::ssh::{
    runtime::{ConnectionRequest, ConnectionState, SessionControl},
    terminal::{TerminalCommand, TerminalFrame, TerminalSize},
};

use crate::theme::tokens::SPACE_SM;
use crate::ui::{
    HAIRLINE, column, row,
    terminal_pane::{TerminalPane, TerminalPresentation, TerminalSearchBar, TerminalViewport},
};

use super::{Overlay, SessionTab, TabTarget, WorkspaceMain, ssh::Owner};

pub(in crate::ui) struct SessionPane {
    pub id: PaneId,
    pub target: TabTarget,
    pub state: ConnectionState,
    pub control: Option<SessionControl>,
    pub frame: Option<Arc<TerminalFrame>>,
    pub title: Option<String>,
    pub size: TerminalSize,
    pub focus: FocusHandle,
    pub trace: HandshakeTrace,
    pub trace_expanded: bool,
    viewport: TerminalViewport,
}

impl SessionPane {
    pub fn new(
        id: PaneId,
        target: TabTarget,
        control: SessionControl,
        size: TerminalSize,
        cx: &mut App,
    ) -> Self {
        Self {
            id,
            target,
            state: ConnectionState::Connecting,
            control: Some(control),
            frame: None,
            title: None,
            size,
            focus: cx.focus_handle(),
            trace: HandshakeTrace::default(),
            trace_expanded: false,
            viewport: TerminalViewport::default(),
        }
    }
}

impl SessionTab {
    pub fn pane(&self) -> &SessionPane {
        self.panes
            .iter()
            .find(|pane| pane.id == self.active_pane)
            .expect("tab has an active pane")
    }

    pub fn is_connected(&self) -> bool {
        self.panes
            .iter()
            .any(|pane| matches!(pane.state, ConnectionState::Connected(_)))
    }

    pub fn is_sftp_connected(&self) -> bool {
        self.panes.iter().any(|pane| {
            pane.target == self.target && matches!(pane.state, ConnectionState::Connected(_))
        })
    }

    pub fn forwarding_pane(&self) -> Option<&SessionPane> {
        let active = self.pane();
        if matches!(active.state, ConnectionState::Connected(_)) {
            Some(active)
        } else {
            self.panes
                .iter()
                .find(|pane| matches!(pane.state, ConnectionState::Connected(_)))
        }
    }

    pub fn is_open(&self) -> bool {
        self.panes.iter().any(|pane| pane.state.is_open())
    }
}

#[derive(Clone, Copy)]
struct ResizePane(PaneId);

struct ResizePreview;
impl Render for ResizePreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl WorkspaceMain {
    pub(super) fn active_focus(&self) -> FocusHandle {
        if self.hosts_page_active {
            return self.hosts_page_focus.clone();
        }
        self.active_ssh_tab().map_or_else(
            || self.terminal_focus.clone(),
            |tab| tab.pane().focus.clone(),
        )
    }

    pub(in crate::ui) fn focus_pane(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut switched_from_search = false;
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
            && tab.panes.iter().any(|view| view.id == pane)
        {
            if tab.active_pane != pane && self.search_open {
                if let Some(previous) = tab.panes.iter().find(|view| view.id == tab.active_pane)
                    && let Some(control) = previous.control.as_ref()
                {
                    control.command(TerminalCommand::SearchClear);
                }
                switched_from_search = true;
            }
            tab.active_pane = pane;
            if let Some(view) = tab.panes.iter().find(|view| view.id == pane) {
                view.focus.focus(window, cx);
            }
            cx.notify();
        }
        if switched_from_search {
            self.push_terminal_search(cx);
        }
    }

    pub(super) fn focus_neighbor(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.active_ssh_tab()
            && let Some(next) = tab.tree.neighbor(tab.active_pane, direction)
        {
            self.focus_pane(next, window, cx);
        }
    }

    pub(super) fn split_active(
        &mut self,
        axis: SplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.overlay, Overlay::None)
            || !self.prompts.is_empty()
            || !self.split_fits(axis, cx)
        {
            return;
        }
        let Some(tab) = self.active_ssh_tab() else {
            return;
        };
        let pane = tab.pane();
        if !matches!(pane.state, ConnectionState::Connected(_)) {
            return;
        }
        let size = pane.size;
        let Some((control, events)) = pane
            .control
            .as_ref()
            .and_then(|control| control.split(size))
        else {
            return;
        };
        let target = pane.target.clone();
        if let Some((tab_id, id)) = self.add_split(axis, target, control, size, window, cx) {
            self.listen(Owner::Pane(tab_id, id), events, window, cx);
        }
    }

    pub(in crate::ui) fn connect_host_in_split(
        &mut self,
        host_id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.states_preview || !matches!(self.overlay, Overlay::None) || !self.prompts.is_empty()
        {
            return;
        }
        let Some(tab) = self.active_ssh_tab() else {
            self.connect_saved_host(host_id, window, cx);
            return;
        };
        let target = TabTarget::Saved(host_id);
        let pane = tab.pane();
        if pane.target == target && matches!(pane.state, ConnectionState::Connected(_)) {
            self.split_active(SplitAxis::Horizontal, window, cx);
            return;
        }
        if !self.split_fits(SplitAxis::Horizontal, cx) {
            return;
        }
        let Some(saved) = self.saved_host(host_id) else {
            return;
        };
        let host = saved.value.host.clone();
        let jump_host_id = saved.value.jump_host_id.clone();
        let startup_command = saved.value.startup_command.clone();
        let size = self.active_ssh_tab().expect("active split tab").pane().size;
        let (control, events) = self.ssh.start(
            ConnectionRequest {
                host,
                saved_id: Some(host_id),
                jump_host_id,
                startup_command,
                inline_secret: None,
                probe: false,
            },
            size,
        );
        if let Some((tab_id, id)) =
            self.add_split(SplitAxis::Horizontal, target, control, size, window, cx)
        {
            self.remember_host(host_id, cx);
            self.listen(Owner::Pane(tab_id, id), events, window, cx);
        }
    }

    fn split_fits(&mut self, axis: SplitAxis, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.active_ssh_tab() else {
            return false;
        };
        if let Some(bounds) = self.split_bounds.get()
            && !tab.tree.can_split(
                tab.active_pane,
                axis,
                f32::from(bounds.width),
                f32::from(bounds.height),
            )
        {
            self.terminal_feedback = Some("Not enough space to split this pane further.");
            cx.notify();
            return false;
        }
        true
    }

    fn add_split(
        &mut self,
        axis: SplitAxis,
        target: TabTarget,
        control: SessionControl,
        size: TerminalSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(usize, usize)> {
        let tab = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)?;
        let id = self.next_tab;
        self.next_tab += 1;
        let tab_id = tab.id;
        let reconnect_browser = tab.target == target
            && !tab
                .panes
                .iter()
                .any(|pane| pane.target == target && pane.state.is_open());
        if reconnect_browser {
            tab.sftp
                .update(cx, |pane, cx| pane.reattach(control.sftp(), cx));
        }
        tab.tree.split(tab.active_pane, id, axis);
        tab.panes
            .push(SessionPane::new(id, target, control, size, cx));
        self.terminal_feedback = None;
        self.focus_pane(id, window, cx);
        Some((tab_id, id))
    }

    pub(super) fn close_pane_in_tab(
        &mut self,
        tab_id: usize,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_pane_in_tab_with_confirm(tab_id, pane, false, window, cx);
    }

    pub(super) fn close_pane_in_tab_with_confirm(
        &mut self,
        tab_id: usize,
        pane: PaneId,
        confirm_last_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let is_active_tab = self.active_tab == Some(tab_id);
        let closing_active = tab.active_pane == pane;
        let surviving_active = tab.active_pane;
        if tab.panes.len() <= 1 {
            if confirm_last_tab {
                self.request_close_session(tab_id, window, cx);
            } else {
                self.close_session(tab_id, window, cx);
            }
            return;
        }
        if let Some(next) = tab.tree.remove(pane) {
            tab.panes.retain(|pane_state| pane_state.id != pane);
            tab.broadcast_input = should_keep_broadcast(tab.panes.len(), tab.broadcast_input);
            let connected = tab.is_sftp_connected();
            if !tab.is_open() {
                tab.tunnels.clear();
            }
            tab.sftp
                .update(cx, |browser, cx| browser.set_online(connected, cx));
            let focus_target = if closing_active {
                next
            } else {
                surviving_active
            };
            tab.active_pane = focus_target;
            if is_active_tab {
                self.focus_pane(focus_target, window, cx);
            }
            self.prune_prompts(window, cx);
            cx.notify();
        } else if confirm_last_tab {
            self.request_close_session(tab_id, window, cx);
        } else {
            self.close_session(tab_id, window, cx);
        }
    }

    pub(in crate::ui) fn close_pane(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab_id) = self.active_tab {
            self.close_pane_in_tab_with_confirm(tab_id, pane, true, window, cx);
        }
    }

    pub(super) fn close_active_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.active_ssh_tab().map(|tab| tab.active_pane) else {
            return;
        };
        self.close_pane(pane, window, cx);
    }

    pub(super) fn render_panes(
        &self,
        tab: &SessionTab,
        tree: &PaneTree,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        match tree {
            PaneTree::Leaf(id) => {
                let pane = tab
                    .panes
                    .iter()
                    .find(|pane| pane.id == *id)
                    .expect("layout has a pane");
                let host = self.host_for_target(&pane.target);
                let focused = tab.active_pane == *id && pane.focus.is_focused(window);
                let host_overrides = host.map(|entry| &entry.overrides);
                let palette = self
                    .settings
                    .resolved_terminal_theme(
                        host_overrides.and_then(|ov| ov.terminal_theme.as_deref()),
                    )
                    .terminal;
                let requested_font = host_overrides
                    .and_then(|ov| ov.terminal_font_family.as_deref())
                    .unwrap_or(&self.settings.terminal_font_family);
                let resolved_font = rsterm::domain::settings::resolve_font_family(
                    requested_font,
                    &self.system_fonts,
                    rsterm::domain::settings::DEFAULT_TERMINAL_FONT_FAMILY,
                );
                let effective_font_size = host_overrides
                    .and_then(|ov| ov.terminal_font_size)
                    .unwrap_or(self.settings.font_size);
                let accent_color = host_overrides.and_then(|ov| ov.accent_color);
                let cursor_visible =
                    !self.settings.cursor_blink || !focused || self.cursor_blink_on;
                let bell_flash = self.bell_pane == Some(*id);
                let scrollbar_active = self.scrollbar_active_pane == Some(*id);
                let broadcasting = tab.broadcast_input && tab.panes.len() >= 2;
                let broadcast_participating =
                    broadcasting && matches!(pane.state, ConnectionState::Connected(_));
                column()
                    .id(("SplitPane", *id))
                    .size_full()
                    .min_h_0()
                    .overflow_hidden()
                    .when(tab.panes.len() > 1, |border| {
                        border
                            .border(HAIRLINE)
                            .border_color(if broadcast_participating {
                                cx.theme().warning
                            } else if focused {
                                cx.theme().ring
                            } else {
                                cx.theme().border
                            })
                    })
                    .child(TerminalPane::element(
                        host,
                        Some(TerminalPresentation {
                            id: *id,
                            state: &pane.state,
                            frame: pane.frame.as_ref(),
                            title: pane.title.as_deref(),
                            can_close_split: tab.panes.len() > 1,
                            broadcasting,
                            broadcast_participating,
                            show_header: self.settings.workspace.show_pane_header,
                            show_split_buttons: self.settings.workspace.toolbar.show_split_buttons,
                            show_snippets_button: self
                                .settings
                                .workspace
                                .toolbar
                                .show_snippets_button
                                && self.settings.workspace.sidebar_modules.show_snippets,
                            font_family: resolved_font.into(),
                            font_size: px(effective_font_size),
                            line_height: self.settings.terminal_line_height,
                            ligatures: self.settings.terminal_ligatures,
                            palette,
                            accent_color,
                            focused,
                            cursor_visible,
                            copy_on_select: self.settings.copy_on_select,
                            right_click_paste: self.settings.right_click_paste,
                            bell_flash,
                            scrollbar_active,
                            search: (self.search_open && tab.active_pane == *id).then(|| {
                                TerminalSearchBar {
                                    input: &self.search_input,
                                    case_sensitive: self.search_case_sensitive,
                                    summary: pane
                                        .frame
                                        .as_ref()
                                        .map(|frame| frame.search.clone())
                                        .unwrap_or_default(),
                                }
                            }),
                        }),
                        &pane.focus,
                        &pane.viewport,
                        cx,
                    ))
                    .into_any_element()
            }
            PaneTree::Split {
                id,
                axis,
                fraction,
                first,
                second,
            } => {
                let branch = *id;
                let axis = *axis;
                let horizontal = axis == SplitAxis::Horizontal;
                let border = cx.theme().border;
                let focus = cx.theme().ring;
                let divider = row()
                    .id(("SplitDivider", branch))
                    .justify_center()
                    .flex_shrink_0()
                    .when_else(
                        horizontal,
                        |handle| handle.w(SPACE_SM).h_full().cursor_col_resize(),
                        |handle| handle.h(SPACE_SM).w_full().cursor_row_resize(),
                    )
                    .hover(move |style| style.bg(focus.opacity(0.35)))
                    .drag_over::<ResizePane>(move |style, _, _, _| style.bg(focus))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                            if event.click_count >= 2
                                && let Some(tab) = workspace
                                    .tabs
                                    .iter_mut()
                                    .find(|tab| Some(tab.id) == workspace.active_tab)
                            {
                                cx.stop_propagation();
                                tab.tree.resize(branch, 0.5);
                                cx.notify();
                            }
                        }),
                    )
                    .on_drag(ResizePane(branch), |_, _, _, cx| cx.new(|_| ResizePreview))
                    .child(div().bg(border).when_else(
                        horizontal,
                        |line| line.w(HAIRLINE).h_full(),
                        |line| line.h(HAIRLINE).w_full(),
                    ));
                div()
                    .id(("PaneBranch", branch))
                    .flex()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .when_else(
                        horizontal,
                        |branch| branch.flex_row(),
                        |branch| branch.flex_col(),
                    )
                    .on_drag_move(cx.listener(
                        move |workspace, event: &DragMoveEvent<ResizePane>, _, cx| {
                            if event.drag(cx).0 != branch {
                                return;
                            }
                            let bounds = event.bounds;
                            let point = event.event.position - bounds.origin;
                            let span = if horizontal {
                                bounds.size.width
                            } else {
                                bounds.size.height
                            };
                            let distance = if horizontal { point.x } else { point.y };
                            if let Some(tab) = workspace
                                .tabs
                                .iter_mut()
                                .find(|tab| Some(tab.id) == workspace.active_tab)
                            {
                                tab.tree.resize_with_span(
                                    branch,
                                    f32::from(distance),
                                    f32::from(span),
                                );
                                cx.notify();
                            }
                        },
                    ))
                    .child(
                        column()
                            .flex_shrink_0()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .when_else(
                                horizontal,
                                |first| first.w(relative(*fraction)).h_full(),
                                |first| first.h(relative(*fraction)).w_full(),
                            )
                            .child(self.render_panes(tab, first, window, cx)),
                    )
                    .child(divider)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.render_panes(tab, second, window, cx)),
                    )
                    .into_any_element()
            }
        }
    }
}
