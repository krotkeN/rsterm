use rsterm::{
    domain::{
        terminal_render::{Rgb8, cell_quads},
        theme::TerminalPalette,
    },
    ssh::terminal::{Color, CursorShape, Flags, NamedColor, TermMode, TerminalFrame},
};
use std::slice;

use crate::guard;

/// A row-major terminal cell. Colors are 0xRRGGBBAA, with zero selecting
/// the frontend's default foreground or background brush.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct RstermCell {
    pub codepoint: u32,
    pub fg_rgba: u32,
    pub bg_rgba: u32,
    pub flags: u16,
    pub _pad: u16,
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct RstermGridHeader {
    pub generation: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor_col: u16,
    pub cursor_row: u16,
    pub cursor_shape: u8,
    pub cursor_visible: u8,
    pub display_offset: u32,
    pub total_lines: u32,
    pub mouse_mode: u8,
    pub alt_screen: u8,
    pub _pad: u16,
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct RstermCellQuad {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub alpha: f32,
}

/// Returns pixel-space quads for one box-drawing or block character. A result
/// above capacity reports the required capacity and leaves the buffer untouched.
///
/// # Safety
/// A non-null output must address capacity aligned, writable quads.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rsterm_terminal_cell_geometry(
    codepoint: u32,
    pixel_width: u16,
    pixel_height: u16,
    output: *mut RstermCellQuad,
    capacity: usize,
) -> i32 {
    guard(-1, || {
        let Some(ch) = char::from_u32(codepoint) else {
            return Ok(0);
        };
        let width = f32::from(pixel_width.clamp(1, 1024));
        let height = f32::from(pixel_height.clamp(1, 1024));
        let Some(quads) = cell_quads(ch, width, height) else {
            return Ok(0);
        };
        let count = quads.len();
        if count == 0 || count > capacity {
            return Ok(count as i32);
        }
        if output.is_null() {
            return Err("The cell geometry buffer is null.".into());
        }
        for (target, quad) in unsafe { slice::from_raw_parts_mut(output, count) }
            .iter_mut()
            .zip(quads)
        {
            *target = RstermCellQuad {
                x: quad.x,
                y: quad.y,
                width: quad.width,
                height: quad.height,
                alpha: quad.alpha,
            };
        }
        Ok(count as i32)
    })
}

const BOLD: u16 = 1 << 0;
const ITALIC: u16 = 1 << 1;
const UNDERLINE: u16 = 1 << 2;
const STRIKE: u16 = 1 << 3;
const INVERSE: u16 = 1 << 4;
const DIM: u16 = 1 << 5;
const WIDE: u16 = 1 << 6;
const SPACER: u16 = 1 << 7;
const LINK: u16 = 1 << 8;
const SELECTED: u16 = 1 << 9;
const MATCH: u16 = 1 << 10;
const ACTIVE_MATCH: u16 = 1 << 11;
const HIDDEN: u16 = 1 << 12;

impl RstermGridHeader {
    pub(crate) fn for_frame(frame: &TerminalFrame, generation: u64) -> Self {
        let mut header = Self {
            generation,
            cols: frame.size.cols,
            rows: frame.size.rows,
            display_offset: frame.display_offset as u32,
            total_lines: frame.history_size.saturating_add(frame.size.rows.into()) as u32,
            mouse_mode: u8::from(frame.mode.intersects(TermMode::MOUSE_MODE)),
            alt_screen: u8::from(frame.mode.contains(TermMode::ALT_SCREEN)),
            ..Self::default()
        };
        if let Some(cursor) = &frame.cursor {
            header.cursor_visible = 1;
            header.cursor_col = cursor.col as u16;
            header.cursor_row = cursor.row as u16;
            header.cursor_shape = match cursor.shape {
                CursorShape::Beam => 1,
                CursorShape::Underline => 2,
                CursorShape::HollowBlock => 3,
                _ => 0,
            };
        }
        header
    }

    pub(crate) fn cell_count(self) -> usize {
        usize::from(self.cols) * usize::from(self.rows)
    }
}

pub(crate) fn pack(frame: &TerminalFrame, palette: &TerminalPalette, output: &mut [RstermCell]) {
    let columns = usize::from(frame.size.cols);
    output.fill(RstermCell::default());
    for cell in &frame.cells {
        if cell.col >= columns {
            continue;
        }
        if let Some(target) = output.get_mut(cell.row * columns + cell.col) {
            let attributes = [
                (Flags::BOLD, BOLD),
                (Flags::ITALIC, ITALIC),
                (Flags::ALL_UNDERLINES, UNDERLINE),
                (Flags::STRIKEOUT, STRIKE),
                (Flags::INVERSE, INVERSE),
                (Flags::DIM, DIM),
                (Flags::WIDE_CHAR, WIDE),
                (
                    Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER,
                    SPACER,
                ),
                (Flags::HIDDEN, HIDDEN),
            ];
            let flags = attributes.iter().fold(0, |packed, (attr, flag)| {
                if cell.flags.intersects(*attr) {
                    packed | flag
                } else {
                    packed
                }
            });
            *target = RstermCell {
                codepoint: cell.ch.into(),
                fg_rgba: rgba(frame, palette, cell.foreground),
                bg_rgba: rgba(frame, palette, cell.background),
                flags: flags | if cell.selected { SELECTED } else { 0 },
                _pad: 0,
            };
        }
    }
    let mut mark = |row: usize, first: usize, last: usize, flag: u16| {
        let first = first.min(columns);
        let end = last.saturating_add(1).min(columns);
        if let Some(cells) = output.get_mut((row * columns + first)..(row * columns + end)) {
            for cell in cells {
                cell.flags |= flag;
            }
        }
    };
    for link in &frame.links {
        mark(link.row, link.start_col, link.end_col, LINK);
    }
    for highlight in &frame.search_highlights {
        let flag = if highlight.active {
            ACTIVE_MATCH
        } else {
            MATCH
        };
        mark(highlight.row, highlight.start_col, highlight.end_col, flag);
    }
}

fn rgba(frame: &TerminalFrame, palette: &TerminalPalette, color: Color) -> u32 {
    let index = match color {
        Color::Spec(rgb) => return u32::from_be_bytes([rgb.r, rgb.g, rgb.b, 255]),
        Color::Indexed(index) => usize::from(index),
        Color::Named(name) => name as usize,
    };
    if let Some(rgb) = frame.colors[index] {
        return u32::from_be_bytes([rgb.r, rgb.g, rgb.b, 255]);
    }
    let rgb = match color {
        Color::Named(
            NamedColor::Foreground
            | NamedColor::Background
            | NamedColor::BrightForeground
            | NamedColor::DimForeground,
        ) => return 0,
        Color::Named(NamedColor::Cursor) => Rgb8::from_hex(palette.cursor),
        _ if index >= NamedColor::DimBlack as usize => {
            palette.resolve_indexed_rgb(index - NamedColor::DimBlack as usize)
        }
        _ => palette.resolve_indexed_rgb(index),
    };
    u32::from_be_bytes([rgb.r, rgb.g, rgb.b, 255])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsterm::{
        domain::theme::resolve_theme,
        ssh::terminal::{
            LinkSpan, Rgb, SearchHighlight, TerminalCell, TerminalCursor, TerminalSize,
        },
    };

    #[test]
    fn packed_layout_and_cell_decorations_match_the_abi() {
        assert_eq!(std::mem::size_of::<RstermCell>(), 16);
        assert_eq!(std::mem::align_of::<RstermCell>(), 4);
        assert_eq!(std::mem::size_of::<RstermGridHeader>(), 32);
        assert_eq!(std::mem::align_of::<RstermGridHeader>(), 8);
        let frame = TerminalFrame {
            size: TerminalSize {
                cols: 2,
                rows: 1,
                width: 16,
                height: 20,
            },
            cells: vec![TerminalCell {
                row: 0,
                col: 0,
                ch: '界',
                combining: None,
                foreground: Color::Spec(Rgb {
                    r: 0x10,
                    g: 0x20,
                    b: 0x30,
                }),
                background: Color::Named(NamedColor::Background),
                flags: Flags::BOLD | Flags::WIDE_CHAR | Flags::INVERSE,
                selected: true,
            }],
            cursor: Some(TerminalCursor {
                row: 0,
                col: 1,
                shape: CursorShape::Beam,
            }),
            colors: Default::default(),
            mode: TermMode::ALT_SCREEN | TermMode::SGR_MOUSE | TermMode::MOUSE_REPORT_CLICK,
            display_offset: 1,
            history_size: 4,
            has_selection: true,
            links: vec![LinkSpan {
                row: 0,
                start_col: 0,
                end_col: 1,
                uri: "https://example.test/".into(),
            }],
            search: Default::default(),
            search_highlights: vec![SearchHighlight {
                row: 0,
                start_col: 0,
                end_col: 0,
                active: true,
            }],
        };
        let header = RstermGridHeader::for_frame(&frame, 7);
        assert_eq!(
            (header.generation, header.cursor_col, header.cursor_shape),
            (7, 1, 1)
        );
        assert_eq!(
            (
                header.cell_count(),
                header.total_lines,
                header.alt_screen,
                header.mouse_mode
            ),
            (2, 5, 1, 1)
        );
        let mut cells = [RstermCell::default(); 2];
        pack(
            &frame,
            &resolve_theme("rsterm-dark", &[]).terminal,
            &mut cells,
        );
        assert_eq!(cells[0].codepoint, u32::from('界'));
        assert_eq!((cells[0].fg_rgba, cells[0].bg_rgba), (0x102030ff, 0));
        assert_eq!(
            cells[0].flags,
            BOLD | WIDE | INVERSE | SELECTED | LINK | ACTIVE_MATCH
        );
        assert_eq!(cells[1].flags, LINK);
    }
}
