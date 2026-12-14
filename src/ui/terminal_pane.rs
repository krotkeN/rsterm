use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::host::Host;
use rsterm::ssh::{
    runtime::ConnectionState,
    terminal::{
        CellPosition, Color, CursorShape, Flags, KeyStroke, NamedColor, Rgb, TerminalCell,
        TerminalCommand, TerminalFrame, TerminalSize,
    },
};

use crate::app::{
    SplitHorizontal, SplitVertical, TERMINAL_CONTEXT, TerminalBackTab, TerminalCopy, TerminalEof,
    TerminalInterrupt, TerminalPaste, TerminalTab,
};
use crate::theme::tokens::{SPACE_LG, SPACE_MD, SPACE_SM};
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

#[derive(Clone, Default)]
pub(super) struct TerminalViewport {
    layout: Rc<Cell<Option<CanvasLayout>>>,
    reported: Rc<Cell<Option<(usize, TerminalSize)>>>,
    scroll_remainder: Rc<Cell<f32>>,
}

impl TerminalViewport {
    fn locate(&self, position: Point<Pixels>) -> Option<CellPosition> {
        let layout = self.layout.get()?;
        let col = f32::from(position.x - layout.origin.x) / f32::from(layout.width);
        let row = f32::from(position.y - layout.origin.y) / f32::from(layout.height);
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
}

pub(super) struct TerminalPresentation<'a> {
    pub id: usize,
    pub state: &'a ConnectionState,
    pub frame: Option<&'a Arc<TerminalFrame>>,
    pub can_close_split: bool,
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
        let waiting = state.filter(|state| !matches!(state, ConnectionState::Connected(_)));
        let canvas = terminal
            .as_ref()
            .map(|view| Self::canvas(view, viewport.clone(), cx));
        let down = viewport.clone();
        let drag = viewport.clone();
        let scroll = viewport.clone();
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
                            header.child(icon_slot(IconName::Power, theme.secondary_foreground))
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
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .px(SPACE_LG)
                    .py(SPACE_MD)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                            if let Some(id) = id {
                                workspace.focus_pane(id, window, cx);
                            } else {
                                select_focus.focus(window, cx);
                            }
                            if let Some(point) = down.locate(event.position) {
                                workspace.terminal_input_for(
                                    id,
                                    TerminalCommand::SelectStart(point),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(move |workspace, event: &MouseMoveEvent, _, cx| {
                            if event.dragging()
                                && let Some(point) = drag.locate(event.position)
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
                        if lines != 0
                            && workspace.terminal_input_for(id, TerminalCommand::Scroll(lines), cx)
                        {
                            cx.stop_propagation();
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
                    .children(canvas),
            )
    }

    fn canvas(
        terminal: &TerminalPresentation<'_>,
        viewport: TerminalViewport,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let id = terminal.id;
        let frame = terminal.frame.cloned();
        let weak = cx.entity().downgrade();
        let font = font(cx.theme().mono_font_family.clone());
        let font_size = cx.theme().font_size;
        let colors = CanvasColors {
            background: terminal_background(cx),
            foreground: terminal_text(),
            accent: cx.theme().primary,
            selection: cx.theme().primary.opacity(0.35),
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
                    .max(px(18.0));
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
                    paint_frame(&frame, layout, &font, font_size, colors, window, cx);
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

fn paint_frame(
    frame: &TerminalFrame,
    layout: CanvasLayout,
    font: &Font,
    font_size: Pixels,
    colors: CanvasColors,
    window: &mut Window,
    cx: &mut App,
) {
    let caret = frame.cursor.as_ref();
    let cursor_color = colors.get(frame, Color::Named(NamedColor::Cursor));
    let cols = usize::from(layout.size.cols);
    for line in frame
        .cells
        .chunk_by(|a, b| a.row == b.row)
        .take(usize::from(layout.size.rows))
    {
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
    if let Some(cursor) =
        caret.filter(|cursor| cursor.col < cols && cursor.row < usize::from(layout.size.rows))
    {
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
