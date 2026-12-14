use std::sync::{Arc, Mutex};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, TermMode},
    vte::ansi::Processor,
};

pub use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
    pub width: u16,
    pub height: u16,
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self::measured(640.0, 432.0, 8.0, 18.0)
    }
}

impl TerminalSize {
    pub fn measured(width: f32, height: f32, cell_width: f32, cell_height: f32) -> Self {
        fn axis(pixels: f32, cell: f32, min: u16, max: u16) -> u16 {
            if !pixels.is_finite() || !cell.is_finite() || cell <= 0.0 {
                return min;
            }
            ((pixels / cell).floor() as u16).clamp(min, max)
        }
        let cols = axis(width, cell_width, 2, 512);
        let rows = axis(height, cell_height, 1, 256);
        Self {
            cols,
            rows,
            width: (cols as f32 * cell_width).round() as u16,
            height: (rows as f32 * cell_height).round() as u16,
        }
    }
}

impl Dimensions for TerminalSize {
    fn total_lines(&self) -> usize {
        self.rows.into()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.cols.into()
    }
}

#[derive(Clone, Debug)]
pub struct KeyStroke {
    pub key: String,
    pub text: Option<String>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyStroke {
    pub fn tab(shift: bool) -> Self {
        Self {
            key: "tab".into(),
            text: None,
            ctrl: false,
            alt: false,
            shift,
        }
    }
}

pub fn encode_key(key: &KeyStroke, mode: TermMode) -> Vec<u8> {
    let name = key.key.as_str();
    let modifier = 1 + u8::from(key.shift) + 2 * u8::from(key.alt) + 4 * u8::from(key.ctrl);
    let cursor = match name {
        "up" => Some('A'),
        "down" => Some('B'),
        "right" => Some('C'),
        "left" => Some('D'),
        "home" => Some('H'),
        "end" => Some('F'),
        _ => None,
    };
    if let Some(code) = cursor {
        return escape_key(code, modifier, mode.contains(TermMode::APP_CURSOR));
    }
    let function = match name {
        "f1" => Some('P'),
        "f2" => Some('Q'),
        "f3" => Some('R'),
        "f4" => Some('S'),
        _ => None,
    };
    if let Some(code) = function {
        return escape_key(code, modifier, true);
    }
    let number = match name {
        "insert" => 2,
        "delete" => 3,
        "pageup" => 5,
        "pagedown" => 6,
        "f5" => 15,
        "f6" => 17,
        "f7" => 18,
        "f8" => 19,
        "f9" => 20,
        "f10" => 21,
        "f11" => 23,
        "f12" => 24,
        _ => 0,
    };
    if number != 0 {
        return if modifier == 1 {
            format!("\x1b[{number}~")
        } else {
            format!("\x1b[{number};{modifier}~")
        }
        .into_bytes();
    }
    if name == "tab" && key.shift {
        return b"\x1b[Z".to_vec();
    }
    let control = if key.ctrl {
        match name.as_bytes() {
            [byte @ (b'a'..=b'z' | b'A'..=b'Z')] => Some(*byte & 0x1f),
            [b'@' | b'2'] | b"space" => Some(0),
            [b'['] => Some(27),
            [b'\\'] => Some(28),
            [b']'] => Some(29),
            [b'^'] => Some(30),
            [b'_' | b'/'] => Some(31),
            [b'?'] => Some(127),
            _ => None,
        }
    } else {
        None
    };
    let special = match name {
        "enter" => Some(b'\r'),
        "tab" => Some(b'\t'),
        "escape" => Some(27),
        "backspace" if key.ctrl => Some(8),
        "backspace" => Some(127),
        _ => None,
    };
    let mut bytes = if let Some(byte) = control.or(special) {
        vec![byte]
    } else if let Some(text) = &key.text {
        text.as_bytes().to_vec()
    } else if name == "space" {
        vec![b' ']
    } else if name.chars().count() == 1 && !key.ctrl {
        if key.shift {
            name.to_uppercase().into_bytes()
        } else {
            name.as_bytes().to_vec()
        }
    } else {
        Vec::new()
    };
    if key.alt && !bytes.is_empty() {
        bytes.insert(0, 27);
    }
    bytes
}

fn escape_key(code: char, modifier: u8, application: bool) -> Vec<u8> {
    if modifier > 1 {
        format!("\x1b[1;{modifier}{code}")
    } else if application {
        format!("\x1bO{code}")
    } else {
        format!("\x1b[{code}")
    }
    .into_bytes()
}

pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Embedded ESC characters must not be able to terminate the paste envelope.
        let text = text.replace(['\x1b', '\u{009b}'], "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

pub fn encode_snippet(
    command: &str,
    execute: bool,
    mode: TermMode,
) -> Result<Vec<u8>, &'static str> {
    let command = crate::domain::snippet::command_text(command);
    if !execute && command.contains('\n') && !mode.contains(TermMode::BRACKETED_PASTE) {
        return Err("The shell must enable bracketed paste to insert a multi-line snippet safely.");
    }
    let mut bytes = encode_paste(&command, mode);
    if execute {
        bytes.push(b'\r');
    }
    Ok(bytes)
}

#[derive(Clone, Copy)]
pub struct CellPosition {
    pub row: usize,
    pub col: usize,
    pub right_half: bool,
}

pub enum TerminalCommand {
    Key(KeyStroke),
    Text(String),
    Paste(String),
    Snippet { command: String, execute: bool },
    Copy,
    Scroll(i32),
    SelectStart(CellPosition),
    SelectUpdate(CellPosition),
}

pub struct TerminalCell {
    pub row: usize,
    pub col: usize,
    pub ch: char,
    pub combining: Option<Box<[char]>>,
    pub foreground: Color,
    pub background: Color,
    pub flags: Flags,
    pub selected: bool,
}

pub struct TerminalCursor {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
}

pub struct TerminalFrame {
    pub size: TerminalSize,
    pub cells: Vec<TerminalCell>,
    pub cursor: Option<TerminalCursor>,
    pub colors: alacritty_terminal::term::color::Colors,
}

#[derive(Clone, Default)]
struct TerminalEvents(Arc<Mutex<Vec<Event>>>);

impl EventListener for TerminalEvents {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::PtyWrite(_) | Event::TextAreaSizeRequest(_)) {
            self.0.lock().unwrap().push(event);
        }
    }
}

pub(super) struct Terminal {
    term: Term<TerminalEvents>,
    parser: Processor,
    events: TerminalEvents,
    size: TerminalSize,
}

impl Terminal {
    pub fn new(size: TerminalSize) -> Self {
        let events = TerminalEvents::default();
        Self {
            term: Term::new(Config::default(), &size, events.clone()),
            parser: Processor::new(),
            events,
            size,
        }
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.parser.advance(&mut self.term, data);
    }

    pub fn flush_sync_timeout(&mut self) -> bool {
        let expired = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= std::time::Instant::now());
        if expired {
            self.parser.stop_sync(&mut self.term);
        }
        expired
    }

    pub fn resize(&mut self, size: TerminalSize) {
        self.size = size;
        self.term.resize(size);
    }

    pub fn frame(&self) -> TerminalFrame {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = (content.cursor.shape != CursorShape::Hidden)
            .then(|| {
                let row = content.cursor.point.line.0 + offset;
                (row >= 0 && row < i32::from(self.size.rows)).then_some(TerminalCursor {
                    row: row as usize,
                    col: content.cursor.point.column.0,
                    shape: content.cursor.shape,
                })
            })
            .flatten();
        let cells = content
            .display_iter
            .map(|indexed| TerminalCell {
                row: (indexed.point.line.0 + offset) as usize,
                col: indexed.point.column.0,
                ch: indexed.cell.c,
                combining: indexed.cell.zerowidth().map(Box::from),
                foreground: indexed.cell.fg,
                background: indexed.cell.bg,
                flags: indexed.cell.flags,
                selected: content.selection.as_ref().is_some_and(|selection| {
                    selection.contains_cell(&indexed, content.cursor.point, content.cursor.shape)
                }),
            })
            .collect();
        TerminalFrame {
            size: self.size,
            cells,
            cursor,
            colors: *content.colors,
        }
    }

    fn location(&self, pos: CellPosition) -> (Point, Side) {
        let row = pos.row.min(usize::from(self.size.rows) - 1) as i32;
        let col = pos.col.min(usize::from(self.size.cols) - 1);
        let point = Point::new(
            Line(row - self.term.grid().display_offset() as i32),
            Column(col),
        );
        (
            point,
            if pos.right_half {
                Side::Right
            } else {
                Side::Left
            },
        )
    }

    pub fn select(&mut self, pos: CellPosition, start: bool) {
        let (point, side) = self.location(pos);
        if start {
            self.term.selection = Some(Selection::new(SelectionType::Simple, point, side));
        } else if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    pub fn copy(&self) -> Option<String> {
        self.term.selection_to_string()
    }
    pub fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub fn input(&mut self, command: TerminalCommand) -> Result<Vec<u8>, &'static str> {
        let mode = *self.term.mode();
        let bytes = match command {
            TerminalCommand::Key(key) => encode_key(&key, mode),
            TerminalCommand::Text(text) => text.into_bytes(),
            TerminalCommand::Paste(text) => encode_paste(&text, mode),
            TerminalCommand::Snippet { command, execute } => {
                encode_snippet(&command, execute, mode)?
            }
            _ => Vec::new(),
        };
        if !bytes.is_empty() {
            self.term.selection = None;
            self.term.scroll_display(Scroll::Bottom);
        }
        Ok(bytes)
    }

    pub fn replies(&self) -> Vec<String> {
        let size = WindowSize {
            num_lines: self.size.rows,
            num_cols: self.size.cols,
            cell_width: self.size.width / self.size.cols,
            cell_height: self.size.height / self.size.rows,
        };
        self.events
            .0
            .lock()
            .unwrap()
            .drain(..)
            .filter_map(|event| match event {
                Event::PtyWrite(text) => Some(text),
                Event::TextAreaSizeRequest(format) => Some(format(size)),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stroke(name: &str) -> KeyStroke {
        KeyStroke {
            key: name.into(),
            text: None,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    #[test]
    fn encodes_control_alt_and_utf8() {
        for (letter, code) in [("a", 1), ("c", 3), ("d", 4), ("l", 12), ("z", 26)] {
            let mut key = stroke(letter);
            key.ctrl = true;
            assert_eq!(encode_key(&key, TermMode::empty()), [code]);
            key.alt = true;
            assert_eq!(encode_key(&key, TermMode::empty()), [27, code]);
        }
        let mut key = stroke("é");
        key.text = Some("é".into());
        assert_eq!(encode_key(&key, TermMode::empty()), "é".as_bytes());
        assert_eq!(encode_key(&stroke("backspace"), TermMode::empty()), [127]);
    }

    #[test]
    fn encodes_terminal_navigation_and_interrupt() {
        let mode = TermMode::empty();
        assert_eq!(encode_key(&KeyStroke::tab(false), mode), b"\t");
        assert_eq!(encode_key(&KeyStroke::tab(true), mode), b"\x1b[Z");
        assert_eq!(encode_key(&stroke("escape"), mode), b"\x1b");
        assert_eq!(encode_key(&stroke("enter"), mode), b"\r");
        assert_eq!(encode_key(&stroke("space"), mode), b" ");
        let mut interrupt = stroke("c");
        interrupt.ctrl = true;
        assert_eq!(encode_key(&interrupt, mode), [3]);
    }

    #[test]
    fn terminal_input_captures_tab_esc_navigation_and_snippet_injection() {
        let mut term = Terminal::new(TerminalSize::default());
        assert_eq!(
            term.input(TerminalCommand::Key(KeyStroke::tab(false)))
                .unwrap(),
            b"\t"
        );
        assert_eq!(
            term.input(TerminalCommand::Key(KeyStroke::tab(true)))
                .unwrap(),
            b"\x1b[Z"
        );
        assert_eq!(
            term.input(TerminalCommand::Key(stroke("escape"))).unwrap(),
            b"\x1b"
        );
        assert_eq!(
            term.input(TerminalCommand::Key(stroke("space"))).unwrap(),
            b" "
        );
        assert_eq!(
            term.input(TerminalCommand::Key(stroke("enter"))).unwrap(),
            b"\r"
        );
        assert_eq!(
            term.input(TerminalCommand::Key(stroke("backspace")))
                .unwrap(),
            [127]
        );
        assert_eq!(
            term.input(TerminalCommand::Key(stroke("down"))).unwrap(),
            b"\x1b[B"
        );
        let mut sigint = stroke("c");
        sigint.ctrl = true;
        assert_eq!(term.input(TerminalCommand::Key(sigint)).unwrap(), [3]);

        // Multi-line paste-only snippet requires bracketed paste mode.
        assert!(
            term.input(TerminalCommand::Snippet {
                command: "echo a\necho b".into(),
                execute: false,
            })
            .is_err()
        );
        // Enable bracketed paste via DEC private mode 2004.
        term.feed(b"\x1b[?2004h");
        assert_eq!(
            term.input(TerminalCommand::Snippet {
                command: "echo a\necho b\n".into(),
                execute: false,
            })
            .unwrap(),
            b"\x1b[200~echo a\necho b\x1b[201~"
        );
        assert_eq!(
            term.input(TerminalCommand::Snippet {
                command: "echo a\necho b\n".into(),
                execute: true,
            })
            .unwrap(),
            b"\x1b[200~echo a\necho b\x1b[201~\r"
        );
    }

    #[test]
    fn snippets_trim_trailing_returns_and_execute_outside_the_paste_envelope() {
        assert_eq!(
            encode_snippet("echo hello\r\n\n", false, TermMode::empty()).unwrap(),
            b"echo hello"
        );
        assert!(encode_snippet("one\ntwo", false, TermMode::empty()).is_err());
        assert_eq!(
            encode_snippet("one\r\ntwo\n", true, TermMode::BRACKETED_PASTE).unwrap(),
            b"\x1b[200~one\ntwo\x1b[201~\r",
        );
        assert_eq!(
            encode_snippet("one\ntwo\n", true, TermMode::empty()).unwrap(),
            b"one\rtwo\r"
        );
    }

    #[test]
    fn encodes_arrows_function_keys_and_bracketed_paste() {
        assert_eq!(encode_key(&stroke("up"), TermMode::empty()), b"\x1b[A");
        assert_eq!(encode_key(&stroke("up"), TermMode::APP_CURSOR), b"\x1bOA");
        let mut key = stroke("left");
        key.ctrl = true;
        assert_eq!(encode_key(&key, TermMode::APP_CURSOR), b"\x1b[1;5D");
        assert_eq!(encode_key(&stroke("f1"), TermMode::empty()), b"\x1bOP");
        assert_eq!(encode_key(&stroke("f12"), TermMode::empty()), b"\x1b[24~");
        assert_eq!(
            encode_paste("first\nsecond", TermMode::empty()),
            b"first\rsecond"
        );
        assert_eq!(
            encode_paste("first\n\x1bsecond", TermMode::BRACKETED_PASTE),
            b"\x1b[200~first\nsecond\x1b[201~"
        );
    }

    #[test]
    fn floors_dimensions_and_clamps_malformed_or_oversized_layouts() {
        let size = TerminalSize::measured(805.0, 385.0, 8.0, 18.0);
        assert_eq!(
            (size.cols, size.rows, size.width, size.height),
            (100, 21, 800, 378)
        );
        let size = TerminalSize::measured(0.0, f32::NAN, 8.0, 18.0);
        assert_eq!((size.cols, size.rows), (2, 1));
        let size = TerminalSize::measured(1e8, 1e8, 8.0, 18.0);
        assert_eq!((size.cols, size.rows), (512, 256));
    }

    #[test]
    fn selects_and_copies_text_from_scrollback() {
        let mut term = Terminal::new(TerminalSize::measured(80.0, 36.0, 8.0, 18.0));
        term.feed(b"first\r\nsecond\r\nthird");
        term.scroll(1);
        term.select(
            CellPosition {
                row: 0,
                col: 0,
                right_half: false,
            },
            true,
        );
        term.select(
            CellPosition {
                row: 0,
                col: 4,
                right_half: true,
            },
            false,
        );
        assert_eq!(term.copy().as_deref(), Some("first"));
    }

    #[test]
    fn parses_truecolor_and_preserves_wide_and_combining_cells() {
        let mut term = Terminal::new(TerminalSize::default());
        term.feed("\x1b[1;38;2;12;34;56m界e\u{301}".as_bytes());
        let frame = term.frame();
        assert_eq!(
            frame.cells[0].foreground,
            Color::Spec(Rgb {
                r: 12,
                g: 34,
                b: 56
            })
        );
        assert!(
            frame.cells[0]
                .flags
                .contains(Flags::BOLD | Flags::WIDE_CHAR)
        );
        assert!(frame.cells[1].flags.contains(Flags::WIDE_CHAR_SPACER));
        assert_eq!(
            frame.cells[2].combining.as_deref(),
            Some(['\u{301}'].as_slice())
        );
    }
}
