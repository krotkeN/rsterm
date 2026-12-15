use crate::ui::components::ControlStyle as _;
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
use rsterm::domain::{
    host::Host,
    responsive::PaneHeaderLayout,
    terminal_render::{
        Rgb8, ScrollAccumulator, cell_quads, cell_span_cols, dim_rgb, resolve_cell_colors,
        scrollbar_geometry, scrollbar_offset_for_thumb_top,
    },
    theme::TerminalPalette,
};
use rsterm::ssh::{
    runtime::ConnectionState,
    terminal::{
        CellPosition, Color, CursorShape, Flags, KeyStroke, LinkSpan, MouseButtonKind,
        MouseEventKind, MouseModifiers, NamedColor, Rgb, SearchSummary, SelectionMode, TermMode,
        TerminalCell, TerminalCommand, TerminalFrame, TerminalMouseEvent, TerminalSize,
        is_printable_composed_text, is_special_key_name, link_at,
    },
};

use crate::app::{
    CloseTerminalSearch, SearchNext, SearchPrev, SplitHorizontal, SplitVertical, TERMINAL_CONTEXT,
    TERMINAL_SEARCH_CONTEXT, TerminalBackTab, TerminalCopy, TerminalCtrlD, TerminalEof,
    TerminalInterrupt, TerminalPaste, TerminalTab, ToggleBroadcastInput, ToggleTerminalSearch,
};
use crate::theme::metrics::{
    CONTROL_MD_HEIGHT, CONTROL_SM_HEIGHT, FOCUS_RING_WIDTH, PANE_HEADER_HEIGHT,
};
use crate::theme::tokens::{RADIUS_MD, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column, disabled_icon_button, icon, icon_button, mono, row,
    terminal_background_for, v_separator,
    workspace_main::{PaneOverflowMenuState, management::SidebarView},
};

#[derive(Clone, Copy)]
struct CanvasLayout {
    origin: Point<Pixels>,
    width: Pixels,
    height: Pixels,
    size: TerminalSize,
}

type MouseCellKey = (usize, usize, Option<MouseButtonKind>);

#[derive(Clone, Copy)]
struct ScrollbarDrag {
    grab_offset_y: f32,
    track_top: f32,
    track_height: f32,
    thumb_height: f32,
    history_size: usize,
}

#[derive(Clone, Default)]
pub(super) struct TerminalViewport {
    layout: Rc<Cell<Option<CanvasLayout>>>,
    reported: Rc<Cell<Option<(usize, TerminalSize)>>>,
    scroll_accumulator: Rc<Cell<ScrollAccumulator>>,
    hovered_link: Rc<RefCell<Option<LinkSpan>>>,
    hovered_content: Rc<Cell<bool>>,
    last_mouse_cell: Rc<Cell<Option<MouseCellKey>>>,
    selecting: Rc<Cell<bool>>,
    selection_copy_pending: Rc<Cell<bool>>,
    scrollbar_drag: Rc<Cell<Option<ScrollbarDrag>>>,
    pane_width: Rc<Cell<f32>>,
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

    /// Clamps `position` inside the terminal grid for drag-selection and reports a non-zero
    /// vertical scroll delta (`> 0` above top edge, `< 0` below bottom edge) when dragging
    /// past the viewport boundary.
    fn locate_clamped(&self, position: Point<Pixels>) -> Option<(CellPosition, i32)> {
        let layout = self.layout.get()?;
        let cols = usize::from(layout.size.cols);
        let rows = usize::from(layout.size.rows);
        if cols == 0 || rows == 0 {
            return None;
        }
        let raw_col = f32::from(position.x - layout.origin.x) / f32::from(layout.width);
        let raw_row = f32::from(position.y - layout.origin.y) / f32::from(layout.height);
        let edge_scroll = if raw_row < 0.0 {
            (-raw_row).ceil().clamp(1.0, 4.0) as i32
        } else if raw_row >= rows as f32 {
            -((raw_row - rows as f32 + 1.0).ceil().clamp(1.0, 4.0) as i32)
        } else {
            0
        };
        let col = if raw_col <= 0.0 {
            0
        } else {
            (raw_col as usize).min(cols - 1)
        };
        let row = if raw_row <= 0.0 {
            0
        } else {
            (raw_row as usize).min(rows - 1)
        };
        let right_half = if raw_col <= 0.0 {
            false
        } else if raw_col >= cols as f32 {
            true
        } else {
            raw_col.fract() > 0.5
        };
        Some((
            CellPosition {
                row,
                col,
                right_half,
            },
            edge_scroll,
        ))
    }

    fn scroll(&self, delta: ScrollDelta) -> i32 {
        let mut acc = self.scroll_accumulator.get();
        let lines = match delta {
            ScrollDelta::Lines(lines) => acc.push_lines(lines.y * 3.0),
            ScrollDelta::Pixels(pixels) => {
                let height = self
                    .layout
                    .get()
                    .map_or(18.0, |layout| f32::from(layout.height));
                acc.push_pixels(f32::from(pixels.y), height)
            }
        };
        self.scroll_accumulator.set(acc);
        lines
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
    pub title: Option<&'a str>,
    pub can_close_split: bool,
    pub broadcasting: bool,
    pub broadcast_participating: bool,
    pub show_header: bool,
    pub show_split_buttons: bool,
    pub show_snippets_button: bool,
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub line_height: f32,
    pub ligatures: bool,
    pub palette: TerminalPalette,
    pub accent_color: Option<u32>,
    pub focused: bool,
    pub cursor_visible: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub bell_flash: bool,
    pub scrollbar_active: bool,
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
        let dynamic_title = terminal
            .as_ref()
            .and_then(|view| view.title)
            .filter(|title| !title.is_empty());
        let heading = match (dynamic_title, state) {
            (Some(title), Some(ConnectionState::Connected(info))) => {
                format!("{title} — {}", info.endpoint)
            }
            (None, Some(ConnectionState::Connected(info))) => info.endpoint.clone(),
            (Some(title), _) => title.to_owned(),
            (None, _) => host.map_or_else(|| "No active session".into(), Host::endpoint),
        };
        let open = state.is_some_and(ConnectionState::is_open);
        let connected = matches!(state, Some(ConnectionState::Connected(_)));
        let can_reconnect = state.is_some_and(|state| !state.is_open());
        let canvas_bg: Hsla = terminal.as_ref().map_or_else(
            || terminal_background_for(cx.theme().mode == gpui_kit::component::ThemeMode::Dark),
            |view| rgb(view.palette.background).into(),
        );
        let accent_badge = terminal.as_ref().and_then(|view| view.accent_color);
        let copy_on_select = terminal.as_ref().is_some_and(|view| view.copy_on_select);
        let right_click_paste = terminal.as_ref().is_some_and(|view| view.right_click_paste);
        let bell_flash = terminal.as_ref().is_some_and(|view| view.bell_flash);
        let scrollbar_active = terminal.as_ref().is_some_and(|view| view.scrollbar_active);
        let waiting = state.filter(|state| !matches!(state, ConnectionState::Connected(_)));
        let mode = terminal
            .as_ref()
            .and_then(|view| view.frame)
            .map_or(TermMode::empty(), |frame| frame.mode);
        let has_selection = terminal
            .as_ref()
            .and_then(|view| view.frame)
            .is_some_and(|frame| frame.has_selection);
        let history_size = terminal
            .as_ref()
            .and_then(|view| view.frame)
            .map_or(0, |frame| frame.history_size);
        let display_offset = terminal
            .as_ref()
            .and_then(|view| view.frame)
            .map_or(0, |frame| frame.display_offset);
        let screen_rows = terminal
            .as_ref()
            .and_then(|view| view.frame)
            .map_or(0, |frame| usize::from(frame.size.rows));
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
        let hover_vp = viewport.clone();
        let mod_viewport = viewport.clone();
        let scrollbar = terminal.as_ref().and_then(|view| {
            Self::overlay_scrollbar(
                view.id,
                viewport,
                screen_rows,
                history_size,
                display_offset,
                scrollbar_active,
                cx,
            )
        });
        let select_focus = focus.clone();
        let pane_focus = focus.clone();
        let keyboard_focus = focus.clone();
        let id = terminal.as_ref().map(|view| view.id);
        let can_close_split = terminal.as_ref().is_some_and(|view| view.can_close_split);
        let broadcasting = terminal.as_ref().is_some_and(|view| view.broadcasting);
        let broadcast_participating = terminal
            .as_ref()
            .is_some_and(|view| view.broadcast_participating);
        // Always show PaneHeader when multiple split panes exist so each pane retains its title & close button;
        // honor the user's compact/minimal `show_header` toggle when only 1 pane is open.
        let show_header = can_close_split || terminal.as_ref().is_none_or(|view| view.show_header);
        let show_split_buttons = terminal.as_ref().is_none_or(|view| view.show_split_buttons);
        let show_snippets_button = terminal
            .as_ref()
            .is_none_or(|view| view.show_snippets_button);
        let pane_key = id.unwrap_or(usize::MAX);
        let header_layout = PaneHeaderLayout::for_width(viewport.pane_width.get());
        let has_folded_actions = header_layout.has_overflow
            && ((open && !header_layout.show_search_inline)
                || (connected && show_snippets_button && !header_layout.show_snippets_inline)
                || (show_split_buttons && !header_layout.show_splits_inline));
        let pane_width_cell = viewport.pane_width.clone();
        let workspace_weak = cx.entity().downgrade();

        column()
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(first) = bounds.first() {
                    let measured = f32::from(first.size.width);
                    let prev = pane_width_cell.get();
                    if measured > 0.0 && (measured - prev).abs() >= 2.0 {
                        pane_width_cell.set(measured);
                        let workspace_weak = workspace_weak.clone();
                        window.on_next_frame(move |_, cx| {
                            let _ = workspace_weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            })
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
            .bg(canvas_bg)
            .when(bell_flash, |pane| {
                pane.border(px(2.0)).border_color(theme.ring)
            })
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
            .on_action(
                cx.listener(move |workspace, _: &TerminalCtrlD, window, cx| {
                    workspace.handle_terminal_ctrl_d(id, window, cx);
                    cx.stop_propagation();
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
                    // On Windows/Linux, AltGr produces Ctrl+Alt alongside a printable composed
                    // character (`|`, `~`, `{`, `}`, `[`, `]`, `\`, `@`, `€`). Pass it through
                    // verbatim even when `prefer_character_input` is false on a custom canvas.
                    let alt_gr_composed = key.modifiers.control
                        && key.modifiers.alt
                        && !is_special_key_name(key.key.as_str())
                        && key
                            .key_char
                            .as_deref()
                            .is_some_and(is_printable_composed_text);
                    let text_input = alt_gr_composed
                        || (event.prefer_character_input
                            && key.key_char.is_some()
                            && !is_special_key_name(key.key.as_str()));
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
            .when(show_header, |pane| {
                pane.child(
                    row()
                        .id(("TerminalPaneHeader", pane_key))
                        .h(PANE_HEADER_HEIGHT)
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .flex_shrink_0()
                        .px(SPACE_MD)
                        .gap(SPACE_XS)
                        .border_b(HAIRLINE)
                        .border_color(if bell_flash {
                            theme.ring
                        } else if broadcast_participating {
                            theme.warning
                        } else {
                            theme.border
                        })
                        .bg(if bell_flash {
                            theme.ring.opacity(0.12)
                        } else if broadcast_participating {
                            theme.warning.opacity(0.10)
                        } else {
                            theme.group_box
                        })
                        .when_some(accent_badge, |header, hex| {
                            header.child(
                                div()
                                    .w(px(3.0))
                                    .h(px(14.0))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(rgb(hex)),
                            )
                        })
                        .child(icon(IconName::Terminal, theme.primary))
                        .child(
                            mono(cx)
                                .flex_1()
                                .min_w_0()
                                .pl(SPACE_XS)
                                .truncate()
                                .text_color(theme.secondary_foreground)
                                .child(heading),
                        )
                        .when(can_close_split, |header| {
                            let shortcut = if cfg!(target_os = "macos") {
                                "Cmd+Shift+B"
                            } else {
                                "Ctrl+Shift+B"
                            };
                            let label = if broadcasting {
                                format!("Stop Broadcasting Input ({shortcut})")
                            } else {
                                format!("Broadcast Input to All Panes ({shortcut})")
                            };
                            header.child(
                                icon_button(
                                    ("TerminalHeaderBroadcast", pane_key),
                                    IconName::Radio,
                                    if broadcasting {
                                        theme.warning
                                    } else {
                                        theme.secondary_foreground
                                    },
                                    cx,
                                )
                                .when(broadcasting, |button| {
                                    button
                                        .bg(theme.warning.opacity(0.18))
                                        .border_color(theme.warning)
                                })
                                .tooltip(move |window, cx| {
                                    Tooltip::new(label.clone()).build(window, cx)
                                })
                                .on_click(cx.listener(
                                    |_, _, window, cx| {
                                        cx.stop_propagation();
                                        window.dispatch_action(Box::new(ToggleBroadcastInput), cx);
                                    },
                                )),
                            )
                        })
                        .when(open && header_layout.show_search_inline, |header| {
                            header.child(
                                icon_button(
                                    ("TerminalHeaderSearch", pane_key),
                                    IconName::Search,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new(if cfg!(target_os = "macos") {
                                        "Search Scrollback (Cmd+F)"
                                    } else {
                                        "Search Scrollback (Ctrl+Shift+F)"
                                    })
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(
                                    move |workspace, _, window, cx| {
                                        cx.stop_propagation();
                                        if let Some(pane_id) = id {
                                            workspace.focus_pane(pane_id, window, cx);
                                        }
                                        window.dispatch_action(Box::new(ToggleTerminalSearch), cx);
                                    },
                                )),
                            )
                        })
                        .when(
                            connected && show_snippets_button && header_layout.show_snippets_inline,
                            |header| {
                                header.child(
                                    icon_button(
                                        ("TerminalHeaderSnippets", pane_key),
                                        IconName::CodeXml,
                                        theme.secondary_foreground,
                                        cx,
                                    )
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Snippets — run or insert saved commands")
                                            .build(window, cx)
                                    })
                                    .on_click(cx.listener(
                                        |workspace, _, window, cx| {
                                            cx.stop_propagation();
                                            workspace.open_sidebar_view(
                                                SidebarView::Snippets,
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                                )
                            },
                        )
                        .when(
                            open && show_split_buttons
                                && header_layout.show_splits_inline
                                && (header_layout.show_search_inline
                                    || header_layout.show_snippets_inline),
                            |header| header.child(v_separator(cx)),
                        )
                        .when(
                            show_split_buttons && header_layout.show_splits_inline,
                            |header| {
                                header
                                    .child(if connected {
                                        icon_button(
                                            ("SplitHorizontal", pane_key),
                                            IconName::Columns2,
                                            theme.secondary_foreground,
                                            cx,
                                        )
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Split Pane Horizontally")
                                                .build(window, cx)
                                        })
                                        .on_click(
                                            cx.listener(move |workspace, _, window, cx| {
                                                cx.stop_propagation();
                                                if let Some(pane_id) = id {
                                                    workspace.focus_pane(pane_id, window, cx);
                                                }
                                                window
                                                    .dispatch_action(Box::new(SplitHorizontal), cx);
                                            }),
                                        )
                                    } else {
                                        disabled_icon_button(
                                            ("SplitHorizontal", pane_key),
                                            IconName::Columns2,
                                            cx,
                                        )
                                        .tooltip(
                                            |window, cx| {
                                                Tooltip::new("Connect to a host to split pane")
                                                    .build(window, cx)
                                            },
                                        )
                                    })
                                    .child(if connected {
                                        icon_button(
                                            ("SplitVertical", pane_key),
                                            IconName::Rows2,
                                            theme.secondary_foreground,
                                            cx,
                                        )
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Split Pane Vertically").build(window, cx)
                                        })
                                        .on_click(
                                            cx.listener(move |workspace, _, window, cx| {
                                                cx.stop_propagation();
                                                if let Some(pane_id) = id {
                                                    workspace.focus_pane(pane_id, window, cx);
                                                }
                                                window.dispatch_action(Box::new(SplitVertical), cx);
                                            }),
                                        )
                                    } else {
                                        disabled_icon_button(
                                            ("SplitVertical", pane_key),
                                            IconName::Rows2,
                                            cx,
                                        )
                                        .tooltip(
                                            |window, cx| {
                                                Tooltip::new("Connect to a host to split pane")
                                                    .build(window, cx)
                                            },
                                        )
                                    })
                            },
                        )
                        .when(has_folded_actions, |header| {
                            header.child(
                                icon_button(
                                    ("TerminalHeaderOverflow", pane_key),
                                    IconName::Ellipsis,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("More Pane Actions").build(window, cx)
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(
                                    move |workspace, event: &ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        workspace.open_pane_overflow_menu(
                                            PaneOverflowMenuState {
                                                pane_id: id,
                                                position: event.position(),
                                                open,
                                                connected,
                                                show_search: open
                                                    && !header_layout.show_search_inline,
                                                show_snippets: connected
                                                    && show_snippets_button
                                                    && !header_layout.show_snippets_inline,
                                                show_splits: show_split_buttons
                                                    && !header_layout.show_splits_inline,
                                            },
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                        })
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
                                        move |workspace, _, window, cx| {
                                            cx.stop_propagation();
                                            if let Some(pane_id) = id {
                                                workspace.disconnect_pane(pane_id, window, cx);
                                            } else {
                                                workspace.disconnect_active(window, cx);
                                            }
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
                                        .on_click(
                                            cx.listener(move |workspace, _, window, cx| {
                                                cx.stop_propagation();
                                                workspace.reconnect_pane(pane_id, window, cx);
                                            }),
                                        ),
                                    )
                                } else {
                                    header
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
            })
            .child(
                column()
                    .id(("TerminalContent", pane_key))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .p(SPACE_MD)
                    .when(is_link_hovered, |el| el.cursor_pointer())
                    .on_hover(cx.listener(move |_, hovered: &bool, _, cx| {
                        if hover_vp.hovered_content.replace(*hovered) != *hovered {
                            cx.notify();
                        }
                    }))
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
                                    let sel_mode = match event.click_count {
                                        0 | 1 => SelectionMode::Simple,
                                        2 => SelectionMode::Semantic,
                                        _ => SelectionMode::Lines,
                                    };
                                    down.selecting.set(true);
                                    down.selection_copy_pending.set(event.click_count >= 2);
                                    workspace.terminal_input_for(
                                        id,
                                        TerminalCommand::SelectStart {
                                            pos: point,
                                            mode: sel_mode,
                                        },
                                        cx,
                                    );
                                }
                            } else {
                                down.selecting.set(false);
                                down.selection_copy_pending.set(false);
                                workspace.terminal_input_for(id, TerminalCommand::SelectClear, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                            if let Some(id) = id {
                                workspace.focus_pane(id, window, cx);
                            }
                            if mouse_reporting && !event.modifiers.shift {
                                if let Some(point) = down_mid.locate(event.position) {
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
                            } else if let Some(text) =
                                cx.read_from_clipboard().and_then(|item| item.text())
                            {
                                workspace.terminal_input_for(id, TerminalCommand::Paste(text), cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                            if let Some(id) = id {
                                workspace.focus_pane(id, window, cx);
                            }
                            if mouse_reporting && !event.modifiers.shift {
                                if let Some(point) = down_right.locate(event.position) {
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
                            } else if right_click_paste {
                                if let Some(text) =
                                    cx.read_from_clipboard().and_then(|item| item.text())
                                {
                                    workspace.terminal_input_for(
                                        id,
                                        TerminalCommand::Paste(text),
                                        cx,
                                    );
                                }
                            } else if let Some(pane_id) = id {
                                workspace.open_terminal_context_menu(
                                    crate::ui::workspace_main::TerminalContextMenuState {
                                        pane_id,
                                        position: event.position,
                                        has_selection,
                                        connected,
                                        can_clear_scrollback: history_size > 0 || connected,
                                    },
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |workspace, event: &MouseUpEvent, _, cx| {
                            up_left.last_mouse_cell.set(None);
                            workspace.stop_drag_autoscroll();
                            if up_left.scrollbar_drag.take().is_some() {
                                cx.notify();
                                return;
                            }
                            let was_selecting = up_left.selecting.replace(false);
                            if mouse_reporting
                                && !event.modifiers.shift
                                && !was_selecting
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
                            } else if up_left.selection_copy_pending.replace(false)
                                && copy_on_select
                            {
                                workspace.terminal_input_for(id, TerminalCommand::Copy, cx);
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
                            if let Some(sb) = drag.scrollbar_drag.get() {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    let thumb_top = f32::from(event.position.y)
                                        - sb.track_top
                                        - sb.grab_offset_y;
                                    let offset = scrollbar_offset_for_thumb_top(
                                        thumb_top,
                                        sb.track_height,
                                        sb.thumb_height,
                                        sb.history_size,
                                    );
                                    workspace.terminal_input_for(
                                        id,
                                        TerminalCommand::ScrollTo(offset),
                                        cx,
                                    );
                                } else {
                                    drag.scrollbar_drag.set(None);
                                    cx.notify();
                                }
                                return;
                            }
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
                            if drag.selecting.get()
                                && event.dragging()
                                && event.pressed_button == Some(MouseButton::Left)
                            {
                                if let Some((clamped, edge_scroll)) =
                                    drag.locate_clamped(event.position)
                                {
                                    drag.selection_copy_pending.set(true);
                                    if edge_scroll != 0 {
                                        workspace.terminal_input_for(
                                            id,
                                            TerminalCommand::Scroll(edge_scroll),
                                            cx,
                                        );
                                        workspace.start_drag_autoscroll(
                                            id,
                                            edge_scroll,
                                            clamped,
                                            cx,
                                        );
                                    } else {
                                        workspace.stop_drag_autoscroll();
                                    }
                                    workspace.terminal_input_for(
                                        id,
                                        TerminalCommand::SelectUpdate(clamped),
                                        cx,
                                    );
                                }
                                return;
                            }
                            if drag.selecting.get()
                                && event.pressed_button != Some(MouseButton::Left)
                            {
                                drag.selecting.set(false);
                                workspace.stop_drag_autoscroll();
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
                                if let Some(pane_id) = id {
                                    workspace.flash_scrollbar(pane_id, cx);
                                }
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
                    .children(scrollbar)
                    .children(search_bar),
            )
    }

    fn overlay_scrollbar(
        pane_id: usize,
        viewport: &TerminalViewport,
        screen_rows: usize,
        history_size: usize,
        display_offset: usize,
        scrollbar_active: bool,
        cx: &Context<WorkspaceMain>,
    ) -> Option<Stateful<Div>> {
        let layout = viewport.layout.get()?;
        let track_top = f32::from(layout.origin.y);
        let track_height = f32::from(layout.height) * f32::from(layout.size.rows);
        let geom = scrollbar_geometry(track_height, screen_rows, history_size, display_offset)?;
        let dragging = viewport.scrollbar_drag.get().is_some();
        let visible =
            dragging || scrollbar_active || viewport.hovered_content.get() || display_offset > 0;
        let theme = cx.theme();
        let thumb_color = if dragging {
            theme.secondary_foreground.opacity(0.9)
        } else if visible {
            theme.muted_foreground.opacity(0.6)
        } else {
            theme.muted_foreground.opacity(0.0)
        };
        let drag_vp = viewport.clone();
        Some(
            div()
                .id(("TerminalScrollbar", pane_id))
                .absolute()
                .top(SPACE_MD)
                .right(px(2.0))
                .w(px(10.0))
                .h(px(track_height))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        workspace.focus_pane(pane_id, window, cx);
                        let local_y = f32::from(event.position.y) - track_top;
                        let hit_thumb = local_y >= geom.thumb_top
                            && local_y <= geom.thumb_top + geom.thumb_height;
                        let grab_offset_y = if hit_thumb {
                            local_y - geom.thumb_top
                        } else {
                            let target_top = (local_y - geom.thumb_height / 2.0)
                                .clamp(0.0, (track_height - geom.thumb_height).max(0.0));
                            let offset = scrollbar_offset_for_thumb_top(
                                target_top,
                                track_height,
                                geom.thumb_height,
                                history_size,
                            );
                            workspace.terminal_input_for(
                                Some(pane_id),
                                TerminalCommand::ScrollTo(offset),
                                cx,
                            );
                            geom.thumb_height / 2.0
                        };
                        drag_vp.scrollbar_drag.set(Some(ScrollbarDrag {
                            grab_offset_y,
                            track_top,
                            track_height,
                            thumb_height: geom.thumb_height,
                            history_size,
                        }));
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(2.0))
                        .top(px(geom.thumb_top))
                        .w(px(6.0))
                        .h(px(geom.thumb_height))
                        .rounded_full()
                        .bg(thumb_color),
                ),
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
            .h(CONTROL_MD_HEIGHT)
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
                        .control_sm()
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
                    .control_sm()
                    .min_w(CONTROL_SM_HEIGHT)
                    .flex_shrink_0()
                    .justify_center()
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
                    .focus_visible({
                        let focus = theme.ring;
                        move |s| s.border(FOCUS_RING_WIDTH).border_color(focus)
                    })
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
        let font = terminal_font(terminal.font_family.clone(), terminal.ligatures);
        let font_size = terminal.font_size;
        let line_height_mult = terminal.line_height;
        let palette = terminal.palette;
        let focused = terminal.focused;
        let cursor_visible = terminal.cursor_visible;
        let selection_base: Hsla = rgb(palette.selection).into();
        let colors = CanvasColors {
            background: rgb(palette.background).into(),
            foreground: rgb(palette.foreground).into(),
            cursor: rgb(palette.cursor).into(),
            background_rgb: Rgb8::from_hex(palette.background),
            foreground_rgb: Rgb8::from_hex(palette.foreground),
            cursor_rgb: Rgb8::from_hex(palette.cursor),
            accent: rgb(palette.cursor).into(),
            selection: selection_base.opacity(0.35),
            match_inactive: cx.theme().warning.opacity(0.28),
            match_active: cx.theme().warning.opacity(0.70),
            palette,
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
                        .round()
                        .max(HAIRLINE);
                    let natural =
                        (text.ascent(font_id, font_size) + text.descent(font_id, font_size)).ceil();
                    let height = (font_size * line_height_mult).ceil().max(natural);
                    let size = TerminalSize::measured(
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        width.into(),
                        height.into(),
                    );
                    let layout = CanvasLayout {
                        origin: point(bounds.origin.x.round(), bounds.origin.y.round()),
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
                        focused,
                        cursor_visible,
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

fn terminal_font(family: SharedString, ligatures: bool) -> Font {
    let mut base = font(family);
    base.features = if ligatures {
        FontFeatures::default()
    } else {
        FontFeatures::disable_ligatures()
    };
    let fallbacks: Vec<String> = {
        #[cfg(target_os = "windows")]
        {
            vec![
                "JetBrains Mono".into(),
                "Cascadia Mono".into(),
                "Segoe UI Emoji".into(),
                "Segoe UI Symbol".into(),
                "Yu Gothic UI".into(),
                "Microsoft YaHei UI".into(),
            ]
        }
        #[cfg(target_os = "macos")]
        {
            vec![
                "JetBrains Mono".into(),
                "Menlo".into(),
                "Apple Color Emoji".into(),
                "Apple Symbols".into(),
                "PingFang SC".into(),
                "Hiragino Sans".into(),
            ]
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            vec![
                "JetBrains Mono".into(),
                "DejaVu Sans Mono".into(),
                "Noto Color Emoji".into(),
                "Noto Sans Symbols 2".into(),
                "Noto Sans CJK SC".into(),
            ]
        }
    };
    base.fallbacks = Some(FontFallbacks::from_fonts(fallbacks));
    base
}

#[derive(Clone, Copy)]
struct CanvasColors {
    background: Hsla,
    foreground: Hsla,
    cursor: Hsla,
    background_rgb: Rgb8,
    foreground_rgb: Rgb8,
    cursor_rgb: Rgb8,
    accent: Hsla,
    selection: Hsla,
    match_inactive: Hsla,
    match_active: Hsla,
    palette: TerminalPalette,
}

impl CanvasColors {
    fn resolve_rgb(self, frame: &TerminalFrame, color: Color) -> Rgb8 {
        let index = match color {
            Color::Spec(Rgb { r, g, b }) => return Rgb8::new(r, g, b),
            Color::Indexed(index) => usize::from(index),
            Color::Named(color) => color as usize,
        };
        if let Some(Rgb { r, g, b }) = frame.colors[index] {
            return Rgb8::new(r, g, b);
        }
        match color {
            Color::Named(NamedColor::Foreground | NamedColor::BrightForeground) => {
                self.foreground_rgb
            }
            Color::Named(NamedColor::DimForeground) => {
                dim_rgb(self.foreground_rgb, self.background_rgb)
            }
            Color::Named(NamedColor::Background) => self.background_rgb,
            Color::Named(NamedColor::Cursor) => self.cursor_rgb,
            _ if index >= NamedColor::DimBlack as usize => dim_rgb(
                self.palette
                    .resolve_indexed_rgb(index - NamedColor::DimBlack as usize),
                self.background_rgb,
            ),
            _ => self.palette.resolve_indexed_rgb(index),
        }
    }

    fn get(self, frame: &TerminalFrame, color: Color) -> Hsla {
        match color {
            Color::Named(NamedColor::Foreground | NamedColor::BrightForeground)
                if frame.colors[NamedColor::Foreground as usize].is_none() =>
            {
                self.foreground
            }
            Color::Named(NamedColor::Background)
                if frame.colors[NamedColor::Background as usize].is_none() =>
            {
                self.background
            }
            Color::Named(NamedColor::Cursor)
                if frame.colors[NamedColor::Cursor as usize].is_none() =>
            {
                self.cursor
            }
            _ => hsla_from_rgb8(self.resolve_rgb(frame, color)),
        }
    }

    fn cell(self, frame: &TerminalFrame, cell: &TerminalCell) -> (Hsla, Hsla) {
        let raw_fg = self.resolve_rgb(frame, cell.foreground);
        let raw_bg = self.resolve_rgb(frame, cell.background);
        let (fg, bg) = resolve_cell_colors(
            raw_fg,
            raw_bg,
            cell.flags.contains(Flags::INVERSE),
            cell.flags.contains(Flags::DIM),
            cell.flags.contains(Flags::HIDDEN),
        );
        (hsla_from_rgb8(fg), hsla_from_rgb8(bg))
    }
}

fn hsla_from_rgb8(value: Rgb8) -> Hsla {
    rgb(value.to_hex()).into()
}

struct TextBatch {
    start: usize,
    cols: usize,
    ascii_monospaced: bool,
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
        // Handle single underline and wavy undercurl via GPUI's native text decoration,
        // and draw double/dotted/dashed underlines as crisp pixel-snapped quads below.
        let custom_underline = self.flags.intersects(
            Flags::DOUBLE_UNDERLINE | Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE,
        );
        let underline = (!custom_underline
            && self.flags.intersects(Flags::UNDERLINE | Flags::UNDERCURL))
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
        let force_width = self.ascii_monospaced.then_some(layout.width);
        let line =
            window
                .text_system()
                .shape_line(self.text.into(), font_size, &[run], force_width);
        let origin = cell_origin(layout, row, self.start);
        let span_width = layout.width * self.cols as f32;
        if self.ascii_monospaced {
            let _ = line.paint(origin, layout.height, TextAlign::Left, None, window, cx);
        } else {
            let clip = Bounds::new(origin, size(span_width, layout.height));
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                let _ = line.paint(origin, layout.height, TextAlign::Left, None, window, cx);
            });
        }
        if custom_underline {
            paint_custom_underline(
                origin,
                span_width,
                layout.height,
                self.flags,
                self.color,
                window,
            );
        }
    }
}

fn paint_custom_underline(
    origin: Point<Pixels>,
    span_width: Pixels,
    cell_height: Pixels,
    flags: Flags,
    color: Hsla,
    window: &mut Window,
) {
    let bottom = (f32::from(cell_height) - 1.0).max(0.0);
    if flags.contains(Flags::DOUBLE_UNDERLINE) {
        let upper = (bottom - 2.0).max(0.0);
        for y in [upper, bottom] {
            let bounds = Bounds::new(origin + point(px(0.0), px(y)), size(span_width, HAIRLINE));
            window.paint_quad(fill(bounds, color));
        }
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        let total = f32::from(span_width).round().max(1.0);
        let mut x = 0.0;
        while x < total {
            let w = (total - x).min(1.0);
            let bounds = Bounds::new(origin + point(px(x), px(bottom)), size(px(w), HAIRLINE));
            window.paint_quad(fill(bounds, color));
            x += 2.0;
        }
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        let total = f32::from(span_width).round().max(1.0);
        let mut x = 0.0;
        while x < total {
            let w = (total - x).min(3.0);
            let bounds = Bounds::new(origin + point(px(x), px(bottom)), size(px(w), HAIRLINE));
            window.paint_quad(fill(bounds, color));
            x += 5.0;
        }
    }
}

fn paint_geometric_decorations(
    origin: Point<Pixels>,
    span_width: Pixels,
    cell_height: Pixels,
    flags: Flags,
    color: Hsla,
    window: &mut Window,
) {
    if flags.intersects(Flags::DOUBLE_UNDERLINE | Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE)
    {
        paint_custom_underline(origin, span_width, cell_height, flags, color, window);
    } else if flags.intersects(Flags::UNDERLINE | Flags::UNDERCURL) {
        let y = (f32::from(cell_height) - 1.0).max(0.0);
        let bounds = Bounds::new(origin + point(px(0.0), px(y)), size(span_width, HAIRLINE));
        window.paint_quad(fill(bounds, color));
    }
    if flags.contains(Flags::STRIKEOUT) {
        let y = (f32::from(cell_height) / 2.0).floor();
        let bounds = Bounds::new(origin + point(px(0.0), px(y)), size(span_width, HAIRLINE));
        window.paint_quad(fill(bounds, color));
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
    focused: bool,
    cursor_visible: bool,
    hovered_link: Option<&LinkSpan>,
    window: &mut Window,
    cx: &mut App,
) {
    // Unfocused panes always render a crisp 1px hollow outline box (non-blinking);
    // focused panes honor DECSCUSR / AppSettings cursor shape and cursor blink state.
    let active_cursor = frame
        .cursor
        .as_ref()
        .filter(|_| !focused || cursor_visible)
        .map(|cursor| {
            let shape = if focused {
                cursor.shape
            } else {
                CursorShape::HollowBlock
            };
            (cursor.row, cursor.col, shape)
        });
    let cursor_color = colors.get(frame, Color::Named(NamedColor::Cursor));
    let cols = usize::from(layout.size.cols);
    let rows = usize::from(layout.size.rows);
    let mut cursor_span_cols = 1usize;

    for line in frame.cells.chunk_by(|a, b| a.row == b.row).take(rows) {
        let row = line[0].row;
        let line = &line[..line.len().min(cols)];
        if let Some((_, ccol, _)) = active_cursor.filter(|(crow, _, _)| *crow == row)
            && let Some(cell) = line.iter().find(|cell| cell.col == ccol)
        {
            cursor_span_cols =
                cell_span_cols(cell.col, cols, cell.flags.contains(Flags::WIDE_CHAR), false).max(1);
        }
        let block_range = active_cursor
            .filter(|(crow, _, shape)| *crow == row && *shape == CursorShape::Block)
            .map(|(_, ccol, _)| ccol..ccol + cursor_span_cols);
        let in_block = |col: usize| {
            block_range
                .as_ref()
                .is_some_and(|range| range.contains(&col))
        };
        let background = |cell: &TerminalCell| {
            let (_, base) = colors.cell(frame, cell);
            if in_block(cell.col) {
                cursor_color
            } else {
                base
            }
        };
        let selection = |cell: &TerminalCell| cell.selected && !in_block(cell.col);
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
            let is_spacer = cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let span_cols = cell_span_cols(
                cell.col,
                cols,
                cell.flags.contains(Flags::WIDE_CHAR),
                is_spacer,
            );
            let (mut color, _) = colors.cell(frame, cell);
            if in_block(cell.col) {
                color = colors.background;
            }
            let flags = cell.flags
                & (Flags::BOLD | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT);

            if span_cols == 0 || cell.flags.contains(Flags::HIDDEN) {
                if let Some(batch) = pending.take() {
                    batch.paint(row, layout, font, font_size, window, cx);
                }
                continue;
            }

            if cell.combining.is_none()
                && let Some(quads) = cell_quads(
                    cell.ch,
                    f32::from(layout.width) * span_cols as f32,
                    layout.height.into(),
                )
            {
                if let Some(batch) = pending.take() {
                    batch.paint(row, layout, font, font_size, window, cx);
                }
                let origin = cell_origin(layout, row, cell.col);
                for q in quads {
                    let bounds = Bounds::new(
                        origin + point(px(q.x), px(q.y)),
                        size(px(q.width), px(q.height)),
                    );
                    let quad_color = if q.alpha < 1.0 {
                        color.opacity(q.alpha)
                    } else {
                        color
                    };
                    window.paint_quad(fill(bounds, quad_color));
                }
                if flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                    paint_geometric_decorations(
                        origin,
                        layout.width * span_cols as f32,
                        layout.height,
                        flags,
                        color,
                        window,
                    );
                }
                continue;
            }

            let ascii_monospaced = cell.ch.is_ascii() && cell.combining.is_none() && span_cols == 1;
            let can_join = pending.as_ref().is_some_and(|batch| {
                ascii_monospaced
                    && batch.ascii_monospaced
                    && batch.start + batch.cols == cell.col
                    && batch.color == color
                    && batch.flags == flags
            });
            if !can_join && let Some(batch) = pending.take() {
                batch.paint(row, layout, font, font_size, window, cx);
            }
            if cell.ch == ' ' && flags.is_empty() && cell.combining.is_none() {
                if can_join && let Some(batch) = &mut pending {
                    batch.text.push(' ');
                    batch.cols += 1;
                }
                continue;
            }
            let batch = pending.get_or_insert_with(|| TextBatch {
                start: cell.col,
                cols: 0,
                ascii_monospaced,
                text: String::new(),
                color,
                flags,
            });
            batch.text.push(cell.ch);
            batch.cols += span_cols;
            if let Some(extra) = &cell.combining {
                batch.text.extend(extra.iter());
            }
            if !ascii_monospaced && let Some(batch) = pending.take() {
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
    if let Some((crow, ccol, shape)) =
        active_cursor.filter(|(crow, ccol, _)| *ccol < cols && *crow < rows)
    {
        let origin = cell_origin(layout, crow, ccol);
        let cursor_width = layout.width * cursor_span_cols as f32;
        let beam_width = px(2.0).min(layout.width);
        let underline_height = px(2.0).min(layout.height);
        match shape {
            CursorShape::Beam => {
                let beam = Bounds::new(origin, size(beam_width, layout.height));
                window.paint_quad(fill(beam, cursor_color));
            }
            CursorShape::Underline => {
                let underline = Bounds::new(
                    origin + point(px(0.0), layout.height - underline_height),
                    size(cursor_width, underline_height),
                );
                window.paint_quad(fill(underline, cursor_color));
            }
            CursorShape::HollowBlock => {
                let left = Bounds::new(origin, size(HAIRLINE, layout.height));
                let top = Bounds::new(origin, size(cursor_width, HAIRLINE));
                let bottom = Bounds::new(
                    origin + point(px(0.0), layout.height - HAIRLINE),
                    size(cursor_width, HAIRLINE),
                );
                let right = Bounds::new(
                    origin + point(cursor_width - HAIRLINE, px(0.0)),
                    size(HAIRLINE, layout.height),
                );
                for edge in [left, top, bottom, right] {
                    window.paint_quad(fill(edge, cursor_color));
                }
            }
            _ => {}
        }
    }
}
