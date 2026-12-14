use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    host::Host,
    panes::{Direction, PaneId, PaneTree, SplitAxis},
};
use rsterm::ssh::{
    runtime::{ConnectionState, SessionControl},
    terminal::{TerminalCommand, TerminalFrame, TerminalSize},
};

use crate::theme::tokens::SPACE_SM;
use crate::ui::{
    HAIRLINE, column, row,
    terminal_pane::{TerminalPane, TerminalPresentation, TerminalSearchBar, TerminalViewport},
};

use super::{Overlay, SessionTab, WorkspaceMain, ssh::Owner};

pub(super) struct SessionPane {
    pub id: PaneId,
    pub state: ConnectionState,
    pub control: Option<SessionControl>,
    pub frame: Option<Arc<TerminalFrame>>,
    pub size: TerminalSize,
    pub focus: FocusHandle,
    viewport: TerminalViewport,
}

impl SessionPane {
    pub fn new(id: PaneId, control: SessionControl, size: TerminalSize, cx: &mut App) -> Self {
        Self {
            id,
            state: ConnectionState::Connecting,
            control: Some(control),
            frame: None,
            size,
            focus: cx.focus_handle(),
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
        if !matches!(self.overlay, Overlay::None) || !self.prompts.is_empty() {
            return;
        }
        let split_bounds = self.split_bounds.get();
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
        else {
            return;
        };
        let pane = tab.pane();
        if !matches!(pane.state, ConnectionState::Connected(_)) {
            return;
        }
        if let Some(bounds) = split_bounds
            && !tab.tree.can_split(
                tab.active_pane,
                axis,
                f32::from(bounds.width),
                f32::from(bounds.height),
            )
        {
            self.terminal_feedback = Some("Not enough space to split this pane further.");
            cx.notify();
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
        let id = self.next_tab;
        self.next_tab += 1;
        let tab_id = tab.id;
        tab.tree.split(tab.active_pane, id, axis);
        tab.panes.push(SessionPane::new(id, control, size, cx));
        self.terminal_feedback = None;
        self.focus_pane(id, window, cx);
        self.listen(Owner::Pane(tab_id, id), events, window, cx);
    }

    pub(super) fn close_pane_in_tab(
        &mut self,
        tab_id: usize,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let is_active_tab = self.active_tab == Some(tab_id);
        let closing_active = tab.active_pane == pane;
        let surviving_active = tab.active_pane;
        if let Some(next) = tab.tree.remove(pane) {
            tab.panes.retain(|pane_state| pane_state.id != pane);
            let connected = tab.is_connected();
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
            self.close_pane_in_tab(tab_id, pane, window, cx);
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
        host: Option<&Host>,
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
                let focused = tab.active_pane == *id && pane.focus.is_focused(window);
                column()
                    .id(("SplitPane", *id))
                    .size_full()
                    .min_h_0()
                    .overflow_hidden()
                    .when(tab.panes.len() > 1, |border| {
                        border.border(HAIRLINE).border_color(if focused {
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
                            can_close_split: tab.panes.len() > 1,
                            font_size: px(self.terminal_font_size),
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
                    .hover(move |style| style.bg(border))
                    .drag_over::<ResizePane>(move |style, _, _, _| style.bg(focus))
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
                            .child(self.render_panes(host, tab, first, window, cx)),
                    )
                    .child(divider)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.render_panes(host, tab, second, window, cx)),
                    )
                    .into_any_element()
            }
        }
    }
}
