use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::host::Host;
use rsterm::ssh::{
    runtime::ConnectionState,
    terminal::{
        CellPosition, Color, CursorShape, Flags, KeyStroke, LinkSpan, MouseButtonKind,
        MouseEventKind, MouseModifiers, NamedColor, Rgb, SearchSummary, TermMode, TerminalCell,
        TerminalCommand, TerminalFrame, TerminalMouseEvent, TerminalSize, link_at,
    },
};

use crate::app::{
    CloseTerminalSearch, SearchNext, SearchPrev, SplitHorizontal, SplitVertical, TERMINAL_CONTEXT,
    TERMINAL_SEARCH_CONTEXT, TerminalBackTab, TerminalCopy, TerminalEof, TerminalInterrupt,
    TerminalPaste, TerminalTab,
};
use crate::theme::tokens::{RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column, icon, icon_button, icon_slot, mono, row, terminal_background,
    terminal_text,
};

#[derive(Clone, Copy)]
struct CanvasLayout {
    origin: Point<Pixels>,
    width: Pixels,
    height: Pixels,
    size: TerminalSize,
}

type MouseCellKey = (usize, usize, Option<MouseButtonKind>);

#[derive(Clone, Default)]
pub(super) struct TerminalViewport {
    layout: Rc<Cell<Option<CanvasLayout>>>,
    reported: Rc<Cell<Option<(usize, TerminalSize)>>>,
    scroll_remainder: Rc<Cell<f32>>,
    hovered_link: Rc<RefCell<Option<LinkSpan>>>,
    last_mouse_cell: Rc<Cell<Option<MouseCellKey>>>,
}

impl TerminalViewport {
    fn locate(&self, position: Point<Pixels>) -> Option<CellPosition> {
        let layout = self.layout.get()?;
        let col = f32::from(position.x - layout.origin.x) / f32::from(layout.width);
        let row = f32::from(position.y - layout.origin.y) / f32::from(layout.height);
        if col < 0.0 || row < 0.0 {
            return None;
        }
        Some(CellPosition {
            row: (row as usize).min(usize::from(layout.size.rows) - 1),
            col: (col as usize).min(usize::from(layout.size.cols) - 1),
            right_half: col.fract() > 0.5,
        })
    }

    fn scroll(&self, delta: ScrollDelta) -> i32 {
        match delta {
            ScrollDelta::Lines(lines) => (lines.y * 3.0).round() as i32,
            ScrollDelta::Pixels(pixels) => {
                let height = self
                    .layout
                    .get()
                    .map_or(18.0, |layout| f32::from(layout.height));
                let lines = self.scroll_remainder.get() + f32::from(pixels.y) / height;
                self.scroll_remainder.set(lines.fract());
                lines.trunc() as i32
            }
        }
    }

    fn set_hovered_link(&self, link: Option<LinkSpan>) -> bool {
        let mut current = self.hovered_link.borrow_mut();
        if *current == link {
            return false;
        }
        *current = link;
        true
    }
}

pub(super) struct TerminalSearchBar<'a> {
    pub input: &'a Entity<InputState>,
    pub case_sensitive: bool,
    pub summary: SearchSummary,
}

pub(super) struct TerminalPresentation<'a> {
    pub id: usize,
    pub state: &'a ConnectionState,
    pub frame: Option<&'a Arc<TerminalFrame>>,
    pub can_close_split: bool,
    pub font_size: Pixels,
    pub search: Option<TerminalSearchBar<'a>>,
}

fn mouse_modifiers(modifiers: Modifiers) -> MouseModifiers {
    MouseModifiers {
        shift: modifiers.shift,
        alt: modifiers.alt,
        ctrl: modifiers.control,
    }
}

fn mouse_button_kind(button: MouseButton) -> Option<MouseButtonKind> {
    match button {
        MouseButton::Left => Some(MouseButtonKind::Left),
        MouseButton::Middle => Some(MouseButtonKind::Middle),
        MouseButton::Right => Some(MouseButtonKind::Right),
        _ => None,
    }
}

fn link_modifier_held(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.platform
    } else {
        modifiers.control
    }
}

pub(super) struct TerminalPane;

impl TerminalPane {
    pub fn element(
        host: Option<&Host>,
        terminal: Option<TerminalPresentation<'_>>,
        focus: &FocusHandle,
        viewport: &TerminalViewport,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let state = terminal.as_ref().map(|view| view.state);
        let heading = match state {
            Some(ConnectionState::Connected(info)) => {
                format!("{} • SSH-2 • {}ms", info.endpoint, info.latency.as_millis())
            }
            _ => host.map_or_else(|| "No active session".into(), Host::endpoint),
        };
        let open = state.is_some_and(ConnectionState::is_open);
        let can_reconnect = state.is_some_and(|state| !state.is_open());
        let waiting = state.filter(|state| !matches!(state, ConnectionState::Connected(_)));
        let mode = terminal
            .as_ref()
            .and_then(|view| view.frame)
            .map_or(TermMode::empty(), |frame| frame.mode);
        let mouse_reporting = mode.intersects(TermMode::MOUSE_MODE);
        let hovered_link = viewport.hovered_link.borrow().clone();
        let is_link_hovered = hovered_link.is_some();
        let canvas = terminal
            .as_ref()
            .map(|view| Self::canvas(view, viewport.clone(), hovered_link, cx));
        let frame_for_click = terminal.as_ref().and_then(|view| view.frame.cloned());
        let frame_for_hover = frame_for_click.clone();
        let search_bar = terminal
            .as_ref()
            .and_then(|view| view.search.as_ref())
            .map(|search| Self::search_bar(search, cx));
        let down = viewport.clone();
        let down_mid = viewport.clone();
        let down_right = viewport.clone();
        let up_left = viewport.clone();
        let up_mid = viewport.clone();
        let up_right = viewport.clone();
        let drag = viewport.clone();
        let scroll = viewport.clone();
        let mod_viewport = viewport.clone();
        let select_focus = focus.clone();
        let pane_focus = focus.clone();
        let keyboard_focus = focus.clone();
        let id = terminal.as_ref().map(|view| view.id);
        let can_close_split = terminal.as_ref().is_some_and(|view| view.can_close_split);
        let pane_key = id.unwrap_or(usize::MAX);

        column()
            .id(("TerminalPane", pane_key))
            .when(terminal.is_some(), |pane| {
                pane.key_context(TERMINAL_CONTEXT)
            })
            .track_focus(focus)
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(terminal_background(cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, _, window, cx| {
                    if let Some(id) = id {
                        workspace.focus_pane(id, window, cx);
                    } else {
                        pane_focus.focus(window, cx);
                    }
                }),
            )
            .on_action(cx.listener(move |workspace, _: &TerminalEof, _, cx| {
                workspace.terminal_input_for(id, TerminalCommand::Text("\x04".into()), cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(move |workspace, _: &TerminalInterrupt, _, cx| {
                workspace.terminal_input_for(id, TerminalCommand::Text("\x03".into()), cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(move |workspace, _: &TerminalTab, _, cx| {
                workspace.terminal_input_for(id, TerminalCommand::Key(KeyStroke::tab(false)), cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(move |workspace, _: &TerminalBackTab, _, cx| {
                workspace.terminal_input_for(id, TerminalCommand::Key(KeyStroke::tab(true)), cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(move |workspace, _: &TerminalCopy, _, cx| {
                workspace.terminal_input_for(id, TerminalCommand::Copy, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(move |workspace, _: &TerminalPaste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    workspace.terminal_input_for(id, TerminalCommand::Paste(text), cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(
                cx.listener(move |workspace, event: &KeyDownEvent, window, cx| {
                    let key = &event.keystroke;
                    if key.modifiers.platform || !keyboard_focus.is_focused(window) {
                        return;
                    }
                    let text_input = event.prefer_character_input
                        && key.key_char.is_some()
                        && !matches!(
                            key.key.as_str(),
                            "tab" | "enter" | "escape" | "backspace" | "space"
                        );
                    let stroke = KeyStroke {
                        key: key.key.clone(),
                        text: key
                            .key_char
                            .clone()
                            .filter(|_| !key.modifiers.alt || text_input),
                        ctrl: key.modifiers.control && !text_input,
                        alt: key.modifiers.alt && !text_input,
                        shift: key.modifiers.shift,
                    };
                    workspace.terminal_input_for(id, TerminalCommand::Key(stroke), cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                row()
                    .id(("TerminalPaneHeader", pane_key))
                    .h(px(30.0))
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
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
                            .child(heading),
                    )
                    .child(
                        icon_button(
                            ("SplitHorizontal", pane_key),
                            IconName::Columns2,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("Split Pane Horizontally").build(window, cx)
                        })
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(SplitHorizontal), cx)
                        }),
                    )
                    .child(
                        icon_button(
                            ("SplitVertical", pane_key),
                            IconName::Rows2,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("Split Pane Vertically").build(window, cx)
                        })
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(SplitVertical), cx)
                        }),
                    )
                    .when_else(
                        open,
                        |header| {
                            header.child(
                                icon_button(
                                    ("DisconnectSsh", pane_key),
                                    IconName::Power,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Disconnect Pane").build(window, cx)
                                })
                                .on_click(cx.listener(
                                    |workspace, _, window, cx| {
                                        workspace.disconnect_active(window, cx)
                                    },
                                )),
                            )
                        },
                        |header| {
                            if can_reconnect && let Some(pane_id) = id {
                                header.child(
                                    icon_button(
                                        ("ReconnectPane", pane_key),
                                        IconName::RefreshCw,
                                        theme.primary,
                                        cx,
                                    )
                                    .tooltip(|window, cx| {
                                        Tooltip::new(if cfg!(target_os = "macos") {
                                            "Reconnect Pane (Cmd+R)"
                                        } else {
                                            "Reconnect Pane (Ctrl+Shift+R)"
                                        })
                                        .build(window, cx)
                                    })
                                    .on_click(cx.listener(
                                        move |workspace, _, window, cx| {
                                            cx.stop_propagation();
                                            workspace.reconnect_pane(pane_id, window, cx);
                                        },
                                    )),
                                )
                            } else {
                                header.child(icon_slot(IconName::Power, theme.secondary_foreground))
                            }
                        },
                    )
                    .when(can_close_split, |header| {
                        header.when_some(id, |header, pane_id| {
                            header.child(
                                icon_button(
                                    ("CloseSplitPane", pane_key),
                                    IconName::X,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Close Split Pane").build(window, cx)
                                })
                                .on_click(cx.listener(
                                    move |workspace, _, window, cx| {
                                        cx.stop_propagation();
                                        workspace.close_pane(pane_id, window, cx);
                                    },
                                )),
                            )
                        })
                    }),
            )
            .child(
                column()
                    .id(("TerminalContent", pane_key))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .px(SPACE_LG)
                    .py(SPACE_MD)
                    .when(is_link_hovered, |el| el.cursor_pointer())
                    .on_modifiers_changed(cx.listener(
                        move |_, event: &ModifiersChangedEvent, _, cx| {
                            if !link_modifier_held(event.modifiers)
                                && mod_viewport.set_hovered_link(None)
                            {
                                cx.notify();
                            }
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                            if let Some(id) = id {
                                workspace.focus_pane(id, window, cx);
                            } else {
                                select_focus.focus(window, cx);
                            }
                            if let Some(point) = down.locate(event.position) {
                                if link_modifier_held(event.modifiers)
                                    && let Some(link) = frame_for_click.as_ref().and_then(|frame| {
                                        link_at(&frame.links, point.row, point.col)
                                    })
                                {
                                    cx.open_url(&link.uri);
                                    cx.stop_propagation();
                                    return;
                                }
                                if mouse_reporting && !event.modifiers.shift {
                                    down.last_mouse_cell.set(Some((
                                        point.row,
                                        point.col,
                                        Some(MouseButtonKind::Left),
                                    )));
                                    workspace.terminal_input_for(
                                        id,
                                        TerminalCommand::Mouse(TerminalMouseEvent {
                                            kind: MouseEventKind::Press(MouseButtonKind::Left),
                                            row: point.row,
                                            col: point.col,
                                            modifiers: mouse_modifiers(event.modifiers),
                                        }),
                                        cx,
                                    );
                                } else {
                                    workspace.terminal_input_for(
                                        id,
                                        TerminalCommand::SelectStart(point),
                                        cx,
                                    );
                                }
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                            if let Some(id) = id {
                                workspace.focus_pane(id, window, cx);
                            }
                            if mouse_reporting
                                && !event.modifiers.shift
                                && let Some(point) = down_mid.locate(event.position)
                            {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::Mouse(TerminalMouseEvent {
                                        kind: MouseEventKind::Press(MouseButtonKind::Middle),
                                        row: point.row,
                                        col: point.col,
                                        modifiers: mouse_modifiers(event.modifiers),
                                    }),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                            if let Some(id) = id {
                                workspace.focus_pane(id, window, cx);
                            }
                            if mouse_reporting
                                && !event.modifiers.shift
                                && let Some(point) = down_right.locate(event.position)
                            {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::Mouse(TerminalMouseEvent {
                                        kind: MouseEventKind::Press(MouseButtonKind::Right),
                                        row: point.row,
                                        col: point.col,
                                        modifiers: mouse_modifiers(event.modifiers),
                                    }),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |workspace, event: &MouseUpEvent, _, cx| {
                            up_left.last_mouse_cell.set(None);
                            if mouse_reporting
                                && !event.modifiers.shift
                                && let Some(point) = up_left.locate(event.position)
                            {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::Mouse(TerminalMouseEvent {
                                        kind: MouseEventKind::Release(MouseButtonKind::Left),
                                        row: point.row,
                                        col: point.col,
                                        modifiers: mouse_modifiers(event.modifiers),
                                    }),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |workspace, event: &MouseUpEvent, _, cx| {
                            up_mid.last_mouse_cell.set(None);
                            if mouse_reporting
                                && !event.modifiers.shift
                                && let Some(point) = up_mid.locate(event.position)
                            {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::Mouse(TerminalMouseEvent {
                                        kind: MouseEventKind::Release(MouseButtonKind::Middle),
                                        row: point.row,
                                        col: point.col,
                                        modifiers: mouse_modifiers(event.modifiers),
                                    }),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |workspace, event: &MouseUpEvent, _, cx| {
                            up_right.last_mouse_cell.set(None);
                            if mouse_reporting
                                && !event.modifiers.shift
                                && let Some(point) = up_right.locate(event.position)
                            {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::Mouse(TerminalMouseEvent {
                                        kind: MouseEventKind::Release(MouseButtonKind::Right),
                                        row: point.row,
                                        col: point.col,
                                        modifiers: mouse_modifiers(event.modifiers),
                                    }),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(move |workspace, event: &MouseMoveEvent, _, cx| {
                            let point = drag.locate(event.position);
                            let next_link = if link_modifier_held(event.modifiers) {
                                point.and_then(|pt| {
                                    frame_for_hover
                                        .as_ref()
                                        .and_then(|frame| link_at(&frame.links, pt.row, pt.col))
                                        .cloned()
                                })
                            } else {
                                None
                            };
                            if drag.set_hovered_link(next_link) {
                                cx.notify();
                            }
                            let Some(point) = point else {
                                return;
                            };
                            if mouse_reporting && !event.modifiers.shift {
                                let button = event.pressed_button.and_then(mouse_button_kind);
                                let kind = match button {
                                    Some(btn)
                                        if mode.intersects(
                                            TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
                                        ) =>
                                    {
                                        Some(MouseEventKind::Drag(btn))
                                    }
                                    None if mode.contains(TermMode::MOUSE_MOTION) => {
                                        Some(MouseEventKind::Motion)
                                    }
                                    _ => None,
                                };
                                if let Some(kind) = kind {
                                    let cell_key = Some((point.row, point.col, button));
                                    if drag.last_mouse_cell.replace(cell_key) != cell_key {
                                        workspace.terminal_input_for(
                                            id,
                                            TerminalCommand::Mouse(TerminalMouseEvent {
                                                kind,
                                                row: point.row,
                                                col: point.col,
                                                modifiers: mouse_modifiers(event.modifiers),
                                            }),
                                            cx,
                                        );
                                    }
                                }
                            } else if event.dragging()
                                && event.pressed_button == Some(MouseButton::Left)
                            {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::SelectUpdate(point),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_scroll(cx.listener(move |workspace, event: &ScrollEvent, _, cx| {
                        let lines = scroll.scroll(event.delta);
                        if lines != 0 {
                            let (row, col) = scroll
                                .locate(event.position)
                                .map_or((0, 0), |pt| (pt.row, pt.col));
                            if workspace.terminal_input_for(
                                id,
                                TerminalCommand::Wheel {
                                    lines,
                                    row,
                                    col,
                                    modifiers: mouse_modifiers(event.modifiers),
                                },
                                cx,
                            ) {
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .children(
                        waiting
                            .filter(|_| terminal.as_ref().is_none_or(|view| view.frame.is_none()))
                            .map(|state| {
                                div()
                                    .text_color(theme.secondary_foreground)
                                    .child(state.label())
                            }),
                    )
                    .children(canvas)
                    .children(search_bar),
            )
    }

    fn search_bar(search: &TerminalSearchBar<'_>, cx: &Context<WorkspaceMain>) -> Stateful<Div> {
        let theme = cx.theme();
        let has_query = !search.input.read(cx).value().is_empty();
        let counter = if !has_query {
            String::new()
        } else if search.summary.total == 0 {
            "0/0".to_owned()
        } else {
            let current = search.summary.active_index.map_or(0, |index| index + 1);
            format!("{current}/{}", search.summary.total)
        };
        let case_sensitive = search.case_sensitive;
        row()
            .id("TerminalSearchBar")
            .key_context(TERMINAL_SEARCH_CONTEXT)
            .absolute()
            .top(SPACE_SM)
            .right(SPACE_SM)
            .occlude()
            .h(px(34.0))
            .px(SPACE_SM)
            .gap(SPACE_XS)
            .rounded(RADIUS_MD)
            .bg(theme.group_box)
            .border(HAIRLINE)
            .border_color(theme.ring)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|workspace, _: &SearchNext, _, cx| {
                workspace.step_terminal_search(true, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|workspace, _: &SearchPrev, _, cx| {
                workspace.step_terminal_search(false, cx);
                cx.stop_propagation();
            }))
            .on_action(
                cx.listener(|workspace, _: &CloseTerminalSearch, window, cx| {
                    workspace.close_terminal_search(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(icon(IconName::Search, theme.secondary_foreground))
            .child(
                div().w(px(164.0)).min_w_0().child(
                    Input::new(search.input)
                        .appearance(false)
                        .focus_bordered(false)
                        .text_size(theme.font_size)
                        .p_0(),
                ),
            )
            .when(has_query, |bar| {
                bar.child(
                    mono(cx)
                        .px(SPACE_XS)
                        .whitespace_nowrap()
                        .text_color(if search.summary.total == 0 {
                            theme.danger
                        } else {
                            theme.secondary_foreground
                        })
                        .child(counter),
                )
            })
            .child(
                row()
                    .id("TerminalSearchCase")
                    .h(px(24.0))
                    .px(SPACE_XS)
                    .justify_center()
                    .rounded(RADIUS_SM)
                    .cursor_pointer()
                    .border(HAIRLINE)
                    .when_else(
                        case_sensitive,
                        |el| {
                            el.bg(theme.popover)
                                .border_color(theme.ring)
                                .text_color(theme.primary)
                        },
                        |el| {
                            el.border_color(theme.border)
                                .text_color(theme.secondary_foreground)
                        },
                    )
                    .tooltip(|window, cx| Tooltip::new("Match Case").build(window, cx))
                    .child("Aa")
                    .on_click(cx.listener(|workspace, _, _, cx| {
                        workspace.toggle_terminal_search_case(cx);
                    })),
            )
            .child(
                icon_button(
                    "TerminalSearchPrev",
                    IconName::ChevronUp,
                    theme.secondary_foreground,
                    cx,
                )
                .tooltip(|window, cx| {
                    Tooltip::new("Previous Match (Shift+Enter)").build(window, cx)
                })
                .on_click(cx.listener(|workspace, _, _, cx| {
                    workspace.step_terminal_search(false, cx);
                })),
            )
            .child(
                icon_button(
                    "TerminalSearchNext",
                    IconName::ChevronDown,
                    theme.secondary_foreground,
                    cx,
                )
                .tooltip(|window, cx| Tooltip::new("Next Match (Enter)").build(window, cx))
                .on_click(cx.listener(|workspace, _, _, cx| {
                    workspace.step_terminal_search(true, cx);
                })),
            )
            .child(
                icon_button(
                    "TerminalSearchClose",
                    IconName::X,
                    theme.secondary_foreground,
                    cx,
                )
                .tooltip(|window, cx| Tooltip::new("Close Search (Esc)").build(window, cx))
                .on_click(cx.listener(|workspace, _, window, cx| {
                    workspace.close_terminal_search(window, cx);
                })),
            )
    }

    fn canvas(
        terminal: &TerminalPresentation<'_>,
        viewport: TerminalViewport,
        hovered_link: Option<LinkSpan>,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let id = terminal.id;
        let frame = terminal.frame.cloned();
        let weak = cx.entity().downgrade();
        let font = font(cx.theme().mono_font_family.clone());
        let font_size = terminal.font_size;
        let colors = CanvasColors {
            background: terminal_background(cx),
            foreground: terminal_text(),
            accent: cx.theme().primary,
            selection: cx.theme().primary.opacity(0.35),
            match_inactive: cx.theme().warning.opacity(0.28),
            match_active: cx.theme().warning.opacity(0.70),
        };
        canvas(
            {
                let font = font.clone();
                move |bounds, window, cx| {
                    let text = cx.text_system();
                    let font_id = text.resolve_font(&font);
                    let width = text
                        .advance(font_id, font_size, 'M')
                        .map_or(font_size, |advance| advance.width)
                        .max(HAIRLINE);
                    let height = (text.ascent(font_id, font_size)
                        + text.descent(font_id, font_size))
                    .ceil()
                    .max((font_size * 1.25).ceil());
                    let size = TerminalSize::measured(
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        width.into(),
                        height.into(),
                    );
                    let layout = CanvasLayout {
                        origin: bounds.origin,
                        width,
                        height,
                        size,
                    };
                    viewport.layout.set(Some(layout));
                    if viewport.reported.replace(Some((id, size))) != Some((id, size)) {
                        window.defer(cx, move |_, cx| {
                            let _ = weak.update(cx, |workspace, cx| {
                                workspace.resize_terminal(id, size, cx)
                            });
                        });
                    }
                    layout
                }
            },
            move |_, layout, window, cx| {
                if let Some(frame) = frame {
                    paint_frame(
                        &frame,
                        layout,
                        &font,
                        font_size,
                        colors,
                        hovered_link.as_ref(),
                        window,
                        cx,
                    );
                }
            },
        )
        .flex_1()
        .w_full()
        .min_h_0()
    }
}

#[derive(Clone, Copy)]
struct CanvasColors {
    background: Hsla,
    foreground: Hsla,
    accent: Hsla,
    selection: Hsla,
    match_inactive: Hsla,
    match_active: Hsla,
}

impl CanvasColors {
    fn get(self, frame: &TerminalFrame, color: Color) -> Hsla {
        let index = match color {
            Color::Spec(rgb) => return from_rgb(rgb),
            Color::Indexed(index) => usize::from(index),
            Color::Named(color) => color as usize,
        };
        if let Some(value) = frame.colors[index] {
            return from_rgb(value);
        }
        match color {
            Color::Named(NamedColor::Foreground | NamedColor::BrightForeground) => self.foreground,
            Color::Named(NamedColor::DimForeground) => self.foreground.opacity(0.68),
            Color::Named(NamedColor::Background) => self.background,
            Color::Named(NamedColor::Cursor) => self.accent,
            _ if index >= NamedColor::DimBlack as usize => {
                indexed_color(index - NamedColor::DimBlack as usize).opacity(0.68)
            }
            _ => indexed_color(index),
        }
    }

    fn cell(self, frame: &TerminalFrame, cell: &TerminalCell) -> (Hsla, Hsla) {
        let mut fg = self.get(frame, cell.foreground);
        let mut bg = self.get(frame, cell.background);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::DIM) {
            fg = fg.opacity(0.68);
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        (fg, bg)
    }
}

fn from_rgb(value: Rgb) -> Hsla {
    let Rgb { r, g, b } = value;
    rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
}

fn indexed_color(index: usize) -> Hsla {
    // The xterm 16-color defaults, followed by its 6×6×6 cube and grayscale ramp.
    const BASIC: [u32; 16] = [
        0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5, 0x7f7f7f,
        0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
    ];
    if let Some(value) = BASIC.get(index) {
        return rgb(*value).into();
    }
    if index < 232 {
        let cube = index - 16;
        let step = |component: usize| {
            if component == 0 {
                0
            } else {
                (55 + component * 40) as u8
            }
        };
        return from_rgb(Rgb {
            r: step(cube / 36),
            g: step(cube / 6 % 6),
            b: step(cube % 6),
        });
    }
    let gray = (8 + (index.min(255) - 232) * 10) as u8;
    from_rgb(Rgb {
        r: gray,
        g: gray,
        b: gray,
    })
}

struct TextBatch {
    start: usize,
    text: String,
    color: Hsla,
    flags: Flags,
}

impl TextBatch {
    fn paint(
        self,
        row: usize,
        layout: CanvasLayout,
        font: &Font,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut font = font.clone();
        if self.flags.contains(Flags::BOLD) {
            font.weight = FontWeight::BOLD;
        }
        if self.flags.contains(Flags::ITALIC) {
            font.style = FontStyle::Italic;
        }
        let underline = self
            .flags
            .intersects(Flags::ALL_UNDERLINES)
            .then_some(UnderlineStyle {
                thickness: HAIRLINE,
                color: None,
                wavy: self.flags.contains(Flags::UNDERCURL),
            });
        let strike = self
            .flags
            .contains(Flags::STRIKEOUT)
            .then_some(StrikethroughStyle {
                thickness: HAIRLINE,
                color: None,
            });
        let run = TextRun {
            len: self.text.len(),
            font,
            color: self.color,
            underline,
            strikethrough: strike,
            background_color: None,
        };
        let line = window
            .text_system()
            .shape_line(self.text.into(), font_size, &[run], None);
        let _ = line.paint(
            cell_origin(layout, row, self.start),
            layout.height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }
}

fn cell_origin(layout: CanvasLayout, row: usize, col: usize) -> Point<Pixels> {
    layout.origin + point(layout.width * col as f32, layout.height * row as f32)
}

#[allow(clippy::too_many_arguments)]
fn paint_frame(
    frame: &TerminalFrame,
    layout: CanvasLayout,
    font: &Font,
    font_size: Pixels,
    colors: CanvasColors,
    hovered_link: Option<&LinkSpan>,
    window: &mut Window,
    cx: &mut App,
) {
    let caret = frame.cursor.as_ref();
    let cursor_color = colors.get(frame, Color::Named(NamedColor::Cursor));
    let cols = usize::from(layout.size.cols);
    let rows = usize::from(layout.size.rows);
    for line in frame.cells.chunk_by(|a, b| a.row == b.row).take(rows) {
        let row = line[0].row;
        let line = &line[..line.len().min(cols)];
        let block = caret
            .filter(|cursor| cursor.row == row && cursor.shape == CursorShape::Block)
            .map(|cursor| cursor.col);
        let background = |cell: &TerminalCell| {
            let (_, base) = colors.cell(frame, cell);
            if block == Some(cell.col) {
                cursor_color
            } else {
                base
            }
        };
        let selection = |cell: &TerminalCell| cell.selected && block != Some(cell.col);
        for span in
            line.chunk_by(|a, b| background(a) == background(b) && selection(a) == selection(b))
        {
            let bg = background(&span[0]);
            let bounds = Bounds::new(
                cell_origin(layout, row, span[0].col),
                size(layout.width * span.len() as f32, layout.height),
            );
            if bg != colors.background {
                window.paint_quad(fill(bounds, bg));
            }
            if selection(&span[0]) {
                window.paint_quad(fill(bounds, colors.selection));
            }
        }
        for highlight in frame
            .search_highlights
            .iter()
            .filter(|highlight| highlight.row == row && highlight.start_col < cols)
        {
            let end_col = highlight.end_col.min(cols - 1);
            let span_cols = end_col.saturating_sub(highlight.start_col) + 1;
            let bounds = Bounds::new(
                cell_origin(layout, row, highlight.start_col),
                size(layout.width * span_cols as f32, layout.height),
            );
            let tint = if highlight.active {
                colors.match_active
            } else {
                colors.match_inactive
            };
            window.paint_quad(fill(bounds, tint));
        }
        let mut pending: Option<TextBatch> = None;
        for cell in line {
            let (mut color, _) = colors.cell(frame, cell);
            if block == Some(cell.col) {
                color = colors.background;
            }
            let flags = cell.flags
                & (Flags::BOLD | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            let shape = cell.ch.is_ascii()
                && cell.combining.is_none()
                && !cell.flags.contains(Flags::WIDE_CHAR);
            let can_join = pending.as_ref().is_some_and(|batch| {
                shape
                    && batch.start + batch.text.len() == cell.col
                    && batch.color == color
                    && batch.flags == flags
            });
            if !can_join && let Some(batch) = pending.take() {
                batch.paint(row, layout, font, font_size, window, cx);
            }
            if cell.flags.intersects(
                Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN,
            ) {
                continue;
            }
            if cell.ch == ' ' && flags.is_empty() && cell.combining.is_none() {
                if can_join && let Some(batch) = &mut pending {
                    batch.text.push(' ');
                }
                continue;
            }
            let batch = pending.get_or_insert_with(|| TextBatch {
                start: cell.col,
                text: String::new(),
                color,
                flags,
            });
            batch.text.push(cell.ch);
            if let Some(extra) = &cell.combining {
                batch.text.extend(extra.iter());
            }
            if !shape && let Some(batch) = pending.take() {
                batch.paint(row, layout, font, font_size, window, cx);
            }
        }
        if let Some(batch) = pending {
            batch.paint(row, layout, font, font_size, window, cx);
        }
    }
    if let Some(link) = hovered_link.filter(|link| link.row < rows && link.start_col < cols) {
        let end_col = link.end_col.min(cols - 1);
        let span_cols = end_col.saturating_sub(link.start_col) + 1;
        let origin = cell_origin(layout, link.row, link.start_col);
        let underline = Bounds::new(
            origin + point(px(0.0), layout.height - HAIRLINE),
            size(layout.width * span_cols as f32, HAIRLINE),
        );
        window.paint_quad(fill(underline, colors.accent));
    }
    if let Some(cursor) = caret.filter(|cursor| cursor.col < cols && cursor.row < rows) {
        let origin = cell_origin(layout, cursor.row, cursor.col);
        let beam = Bounds::new(origin, size(HAIRLINE, layout.height));
        let underline = Bounds::new(
            origin + point(px(0.0), layout.height - HAIRLINE),
            size(layout.width, HAIRLINE),
        );
        match cursor.shape {
            CursorShape::Beam => window.paint_quad(fill(beam, cursor_color)),
            CursorShape::Underline => window.paint_quad(fill(underline, cursor_color)),
            CursorShape::HollowBlock => {
                let top = Bounds::new(origin, underline.size);
                let right =
                    Bounds::new(origin + point(layout.width - HAIRLINE, px(0.0)), beam.size);
                for edge in [beam, top, underline, right] {
                    window.paint_quad(fill(edge, cursor_color));
                }
            }
            _ => {}
        }
    }
}
