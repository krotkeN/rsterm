use std::sync::{Arc, Mutex};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, Osc52},
    vte::ansi::{CursorStyle, Processor},
};

use crate::domain::{
    settings::{AppSettings, Osc52Mode, TerminalCursorStyle},
    transfer::RemotePath,
};

pub use alacritty_terminal::{
    term::{TermMode, cell::Flags},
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

/// Returns `true` when `text` contains printable (non-control) composed text,
/// such as characters produced by `AltGr` (`Ctrl+Alt`) on Windows/Linux international layouts.
pub fn is_printable_composed_text(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// Returns `true` for named navigation, editing, and function keys that should never be
/// treated as composed printable `AltGr` text.
pub fn is_special_key_name(name: &str) -> bool {
    matches!(
        name,
        "enter"
            | "tab"
            | "escape"
            | "backspace"
            | "space"
            | "up"
            | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "insert"
            | "delete"
            | "pageup"
            | "pagedown"
            | "f1"
            | "f2"
            | "f3"
            | "f4"
            | "f5"
            | "f6"
            | "f7"
            | "f8"
            | "f9"
            | "f10"
            | "f11"
            | "f12"
    )
}

/// Returns `Some(true)` for `Shift+PageUp` and `Some(false)` for `Shift+PageDown`
/// when the terminal is on the primary screen so scrollback can be paged locally.
pub fn local_scrollback_page(key: &KeyStroke, mode: TermMode) -> Option<bool> {
    if mode.contains(TermMode::ALT_SCREEN) || !key.shift || key.ctrl || key.alt {
        return None;
    }
    match key.key.as_str() {
        "pageup" => Some(true),
        "pagedown" => Some(false),
        _ => None,
    }
}

pub fn encode_key(key: &KeyStroke, mode: TermMode) -> Vec<u8> {
    let name = key.key.as_str();
    // On Windows and Linux, AltGr is reported as Ctrl+Alt alongside a printable composed
    // character (`|`, `~`, `{`, `}`, `[`, `]`, `\`, `@`, `€`, etc.). Pass the composed UTF-8
    // directly to the PTY instead of applying Ctrl masking or an ESC Alt prefix.
    if key.ctrl
        && key.alt
        && !is_special_key_name(name)
        && let Some(text) = key.text.as_deref()
        && is_printable_composed_text(text)
    {
        return text.as_bytes().to_vec();
    }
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
    if name == "enter" {
        if key.shift && !key.ctrl && !key.alt {
            return if mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) {
                b"\x1b[13;2u".to_vec()
            } else {
                b"\x1b\r".to_vec()
            };
        }
        if key.ctrl && !key.alt && mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) {
            let m = if key.shift { 6 } else { 5 };
            return format!("\x1b[13;{m}u").into_bytes();
        }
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseButtonKind {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseEventKind {
    Press(MouseButtonKind),
    Release(MouseButtonKind),
    Drag(MouseButtonKind),
    Motion,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MouseModifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalMouseEvent {
    pub kind: MouseEventKind,
    pub row: usize,
    pub col: usize,
    pub modifiers: MouseModifiers,
}

pub fn encode_mouse(event: TerminalMouseEvent, mode: TermMode) -> Vec<u8> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return Vec::new();
    }
    let allowed = match event.kind {
        MouseEventKind::Press(_)
        | MouseEventKind::Release(_)
        | MouseEventKind::WheelUp
        | MouseEventKind::WheelDown => true,
        MouseEventKind::Drag(_) => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
        MouseEventKind::Motion => mode.contains(TermMode::MOUSE_MOTION),
    };
    if !allowed {
        return Vec::new();
    }
    let mods = (u8::from(event.modifiers.shift) << 2)
        | (u8::from(event.modifiers.alt) << 3)
        | (u8::from(event.modifiers.ctrl) << 4);
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let base = match event.kind {
        MouseEventKind::Press(MouseButtonKind::Left) => 0,
        MouseEventKind::Press(MouseButtonKind::Middle) => 1,
        MouseEventKind::Press(MouseButtonKind::Right) => 2,
        MouseEventKind::Release(btn) => {
            if sgr {
                match btn {
                    MouseButtonKind::Left => 0,
                    MouseButtonKind::Middle => 1,
                    MouseButtonKind::Right => 2,
                }
            } else {
                3
            }
        }
        MouseEventKind::Drag(MouseButtonKind::Left) => 32,
        MouseEventKind::Drag(MouseButtonKind::Middle) => 33,
        MouseEventKind::Drag(MouseButtonKind::Right) => 34,
        MouseEventKind::Motion => 35,
        MouseEventKind::WheelUp => 64,
        MouseEventKind::WheelDown => 65,
    };
    let code = base | mods;
    let col = event.col + 1;
    let row = event.row + 1;
    if sgr {
        let suffix = if matches!(event.kind, MouseEventKind::Release(_)) {
            'm'
        } else {
            'M'
        };
        format!("\x1b[<{code};{col};{row}{suffix}").into_bytes()
    } else if col <= 223 && row <= 223 {
        vec![0x1b, b'[', b'M', 32 + code, 32 + col as u8, 32 + row as u8]
    } else {
        Vec::new()
    }
}

pub fn encode_alt_scroll(lines: i32, mode: TermMode) -> Vec<u8> {
    if lines == 0
        || !mode.contains(TermMode::ALT_SCREEN)
        || !mode.contains(TermMode::ALTERNATE_SCROLL)
        || mode.intersects(TermMode::MOUSE_MODE)
    {
        return Vec::new();
    }
    let seq: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
        (true, true) => b"\x1bOA",
        (true, false) => b"\x1b[A",
        (false, true) => b"\x1bOB",
        (false, false) => b"\x1b[B",
    };
    let count = lines.unsigned_abs().min(32) as usize;
    let mut out = Vec::with_capacity(seq.len() * count);
    for _ in 0..count {
        out.extend_from_slice(seq);
    }
    out
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkSpan {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub uri: String,
}

pub fn link_at(links: &[LinkSpan], row: usize, col: usize) -> Option<&LinkSpan> {
    links
        .iter()
        .find(|link| link.row == row && col >= link.start_col && col <= link.end_col)
}

fn is_safe_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

pub fn scan_row_urls(row: usize, cells: &[(usize, char)], existing: &[LinkSpan]) -> Vec<LinkSpan> {
    let mut text = String::with_capacity(cells.len());
    let mut byte_to_col = Vec::with_capacity(cells.len());
    for &(col, ch) in cells {
        let start = text.len();
        text.push(ch);
        for _ in start..text.len() {
            byte_to_col.push(col);
        }
    }
    let mut found = Vec::new();
    let mut offset = 0;
    while offset < text.len() {
        let rest = &text[offset..];
        let next = [rest.find("https://"), rest.find("http://")]
            .into_iter()
            .flatten()
            .min();
        let Some(rel) = next else {
            break;
        };
        let start = offset + rel;
        let tail = &text[start..];
        let mut end = tail.len();
        for (idx, ch) in tail.char_indices() {
            if ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>' | '"' | '\'' | '`') {
                end = idx;
                break;
            }
        }
        let mut candidate = &tail[..end];
        loop {
            let trimmed = candidate.trim_end_matches(['.', ',', ';', ':', '!', '?']);
            let unmatched_closer =
                [('(', ')'), ('[', ']'), ('{', '}')]
                    .into_iter()
                    .any(|(open, close)| {
                        trimmed.ends_with(close)
                            && trimmed.matches(open).count() < trimmed.matches(close).count()
                    });
            let trimmed = if unmatched_closer {
                &trimmed[..trimmed.len() - 1]
            } else {
                trimmed
            };
            if trimmed.len() == candidate.len() {
                break;
            }
            candidate = trimmed;
        }
        let scheme_len = if candidate.starts_with("https://") {
            8
        } else {
            7
        };
        if candidate.len() > scheme_len && is_safe_uri(candidate) {
            let start_col = byte_to_col[start];
            let end_col = byte_to_col[start + candidate.len() - 1];
            let overlaps = existing.iter().any(|link| {
                link.row == row && start_col <= link.end_col && end_col >= link.start_col
            });
            if !overlaps {
                found.push(LinkSpan {
                    row,
                    start_col,
                    end_col,
                    uri: candidate.to_owned(),
                });
            }
        }
        offset = start + candidate.len().max(1);
    }
    found
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchHighlight {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub active: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchSummary {
    pub total: usize,
    pub active_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct GridMatch {
    line: Line,
    start_col: usize,
    end_col: usize,
}

#[derive(Clone, Copy)]
pub struct CellPosition {
    pub row: usize,
    pub col: usize,
    pub right_half: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalOptions {
    pub scrollback_lines: usize,
    pub cursor_style: TerminalCursorStyle,
    pub cursor_blink: bool,
    pub osc52_clipboard: Osc52Mode,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self::from(&AppSettings::default())
    }
}

impl From<&AppSettings> for TerminalOptions {
    fn from(settings: &AppSettings) -> Self {
        let normalized = settings.clone().normalized();
        Self {
            scrollback_lines: normalized.scrollback_lines,
            cursor_style: normalized.cursor_style,
            cursor_blink: normalized.cursor_blink,
            osc52_clipboard: normalized.osc52_clipboard,
        }
    }
}

impl TerminalOptions {
    fn to_term_config(self) -> Config {
        let shape = match self.cursor_style {
            TerminalCursorStyle::Block => CursorShape::Block,
            TerminalCursorStyle::Beam => CursorShape::Beam,
            TerminalCursorStyle::Underline => CursorShape::Underline,
        };
        let osc52 = match self.osc52_clipboard {
            Osc52Mode::Disabled => Osc52::Disabled,
            Osc52Mode::AllowWrite => Osc52::OnlyCopy,
        };
        Config {
            scrolling_history: self.scrollback_lines,
            default_cursor_style: CursorStyle {
                shape,
                blinking: self.cursor_blink,
            },
            osc52,
            ..Config::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionMode {
    Simple,
    Semantic,
    Lines,
}

impl From<SelectionMode> for SelectionType {
    fn from(mode: SelectionMode) -> Self {
        match mode {
            SelectionMode::Simple => SelectionType::Simple,
            SelectionMode::Semantic => SelectionType::Semantic,
            SelectionMode::Lines => SelectionType::Lines,
        }
    }
}

pub enum TerminalCommand {
    Key(KeyStroke),
    Raw(Vec<u8>),
    Text(String),
    Paste(String),
    Snippet {
        command: String,
        execute: bool,
    },
    Copy,
    Scroll(i32),
    ScrollTo(usize),
    PageScroll {
        up: bool,
    },
    ClearScrollback,
    Wheel {
        lines: i32,
        row: usize,
        col: usize,
        modifiers: MouseModifiers,
    },
    Mouse(TerminalMouseEvent),
    SelectStart {
        pos: CellPosition,
        mode: SelectionMode,
    },
    SelectUpdate(CellPosition),
    SelectClear,
    SearchSet(SearchQuery),
    SearchStep {
        forward: bool,
    },
    SearchClear,
    ApplyOptions(TerminalOptions),
}

impl TerminalCommand {
    /// Clones commands that represent terminal input eligible for multi-pane Broadcast Input mode.
    /// Local viewport commands (copy, scroll, selection, search, mouse) return `None`.
    pub fn clone_for_broadcast(&self) -> Option<Self> {
        match self {
            Self::Key(key) => Some(Self::Key(key.clone())),
            Self::Raw(bytes) => Some(Self::Raw(bytes.clone())),
            Self::Text(text) => Some(Self::Text(text.clone())),
            Self::Paste(text) => Some(Self::Paste(text.clone())),
            Self::Snippet { command, execute } => Some(Self::Snippet {
                command: command.clone(),
                execute: *execute,
            }),
            _ => None,
        }
    }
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
    pub mode: TermMode,
    pub display_offset: usize,
    pub history_size: usize,
    pub has_selection: bool,
    pub links: Vec<LinkSpan>,
    pub search: SearchSummary,
    pub search_highlights: Vec<SearchHighlight>,
}

/// Maximum decoded byte size accepted from an OSC 52 remote clipboard write (1 MiB).
pub const MAX_OSC52_BYTES: usize = 1024 * 1024;

/// Maximum visible characters retained for an OSC 0 / OSC 2 dynamic pane title.
const MAX_TITLE_CHARS: usize = 160;

/// Sanitizes an OSC 0 / OSC 2 terminal title: removes control characters, trims surrounding
/// whitespace, caps length cleanly, and returns `None` when empty so callers fall back to
/// `user@host`.
pub fn sanitize_terminal_title(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let truncated: String = chars.by_ref().take(MAX_TITLE_CHARS).collect();
    if chars.next().is_some() {
        Some(format!("{truncated}…"))
    } else {
        Some(truncated)
    }
}

#[derive(Clone, Default)]
struct TerminalEvents(Arc<Mutex<Vec<Event>>>);

impl EventListener for TerminalEvents {
    fn send_event(&self, event: Event) {
        // Security: never forward `Event::ClipboardLoad` (OSC 52 `?` reads).
        if matches!(
            event,
            Event::PtyWrite(_)
                | Event::TextAreaSizeRequest(_)
                | Event::ClipboardStore(_, _)
                | Event::Title(_)
                | Event::ResetTitle
                | Event::Bell
        ) {
            self.0.lock().unwrap().push(event);
        }
    }
}

#[derive(Default)]
pub(super) struct TerminalEffects {
    pub replies: Vec<String>,
    pub clipboard_store: Option<String>,
    pub title: Option<Option<String>>,
    pub bell: bool,
    pub remote_cwd: Option<RemotePath>,
}

#[derive(Default)]
struct Osc7Scanner {
    state: Osc7State,
    buffer: Vec<u8>,
    pending_cwd: Option<RemotePath>,
}

#[derive(Clone, Copy, Default)]
enum Osc7State {
    #[default]
    Ground,
    Esc,
    OscCode,
    Osc7Body,
    Osc7Esc,
}

impl Osc7Scanner {
    const MAX_LEN: usize = 4096;

    fn advance(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            match self.state {
                Osc7State::Ground => {
                    if byte == 0x1b {
                        self.state = Osc7State::Esc;
                    }
                }
                Osc7State::Esc => {
                    if byte == b']' {
                        self.state = Osc7State::OscCode;
                        self.buffer.clear();
                    } else if byte != 0x1b {
                        self.state = Osc7State::Ground;
                    }
                }
                Osc7State::OscCode => {
                    if byte == b'7' && self.buffer.is_empty() {
                        self.buffer.push(byte);
                    } else if byte == b';' && self.buffer.as_slice() == b"7" {
                        self.buffer.clear();
                        self.state = Osc7State::Osc7Body;
                    } else if byte == 0x1b {
                        self.state = Osc7State::Esc;
                    } else {
                        self.state = Osc7State::Ground;
                    }
                }
                Osc7State::Osc7Body => {
                    if byte == 0x07 {
                        self.finish();
                        self.state = Osc7State::Ground;
                    } else if byte == 0x1b {
                        self.state = Osc7State::Osc7Esc;
                    } else if self.buffer.len() < Self::MAX_LEN {
                        self.buffer.push(byte);
                    } else {
                        self.buffer.clear();
                        self.state = Osc7State::Ground;
                    }
                }
                Osc7State::Osc7Esc => {
                    if byte == b'\\' {
                        self.finish();
                    }
                    self.buffer.clear();
                    self.state = if byte == 0x1b {
                        Osc7State::Esc
                    } else {
                        Osc7State::Ground
                    };
                }
            }
        }
    }

    fn finish(&mut self) {
        if let Ok(text) = std::str::from_utf8(&self.buffer)
            && let Some(path) = parse_osc7_uri(text)
        {
            self.pending_cwd = Some(path);
        }
        self.buffer.clear();
    }

    fn take_cwd(&mut self) -> Option<RemotePath> {
        self.pending_cwd.take()
    }
}

pub fn parse_osc7_uri(uri: &str) -> Option<RemotePath> {
    let trimmed = uri.trim();
    let rest = trimmed
        .strip_prefix("file://")
        .or_else(|| trimmed.strip_prefix("FILE://"))?;
    let slash = rest.find('/')?;
    let raw_path = &rest[slash..];
    let decoded = percent_decode_utf8(raw_path)?;
    RemotePath::absolute(&decoded).ok()
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(super) struct Terminal {
    term: Term<TerminalEvents>,
    parser: Processor,
    events: TerminalEvents,
    size: TerminalSize,
    options: TerminalOptions,
    osc7: Osc7Scanner,
    search_query: SearchQuery,
    search_matches: Vec<GridMatch>,
    search_active: Option<usize>,
}

impl Terminal {
    #[cfg(test)]
    pub fn new(size: TerminalSize) -> Self {
        Self::new_with_options(size, TerminalOptions::default())
    }

    pub fn new_with_options(size: TerminalSize, options: TerminalOptions) -> Self {
        let events = TerminalEvents::default();
        Self {
            term: Term::new(options.to_term_config(), &size, events.clone()),
            parser: Processor::new(),
            events,
            size,
            options,
            osc7: Osc7Scanner::default(),
            search_query: SearchQuery::default(),
            search_matches: Vec::new(),
            search_active: None,
        }
    }

    pub fn apply_options(&mut self, options: TerminalOptions) {
        self.options = options;
        self.term.set_options(options.to_term_config());
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.osc7.advance(data);
        self.parser.advance(&mut self.term, data);
        if !self.search_query.pattern.is_empty() {
            self.recompute_search(false);
        }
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
        if !self.search_query.pattern.is_empty() {
            self.recompute_search(false);
        }
    }

    pub fn frame(&self) -> TerminalFrame {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let rows = usize::from(self.size.rows);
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

        let mut osc_links: Vec<LinkSpan> = Vec::new();
        let mut row_chars: Vec<Vec<(usize, char)>> = vec![Vec::new(); rows];
        let mut cells = Vec::new();
        for indexed in content.display_iter {
            let row = (indexed.point.line.0 + offset) as usize;
            let col = indexed.point.column.0;
            if let Some(hyperlink) = indexed.cell.hyperlink() {
                let uri = hyperlink.uri();
                if is_safe_uri(uri) {
                    if let Some(last) = osc_links.last_mut().filter(|link| {
                        link.row == row && link.end_col + 1 == col && link.uri == uri
                    }) {
                        last.end_col = col;
                    } else {
                        osc_links.push(LinkSpan {
                            row,
                            start_col: col,
                            end_col: col,
                            uri: uri.to_owned(),
                        });
                    }
                }
            }
            if row < rows
                && !indexed
                    .cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                row_chars[row].push((col, indexed.cell.c));
            }
            cells.push(TerminalCell {
                row,
                col,
                ch: indexed.cell.c,
                combining: indexed.cell.zerowidth().map(Box::from),
                foreground: indexed.cell.fg,
                background: indexed.cell.bg,
                flags: indexed.cell.flags,
                selected: content.selection.as_ref().is_some_and(|selection| {
                    selection.contains_cell(&indexed, content.cursor.point, content.cursor.shape)
                }),
            });
        }
        let mut links = osc_links;
        for (row, line_cells) in row_chars.iter().enumerate() {
            let plain = scan_row_urls(row, line_cells, &links);
            links.extend(plain);
        }

        let search_highlights = self
            .search_matches
            .iter()
            .enumerate()
            .filter_map(|(index, found)| {
                let row = found.line.0 + offset;
                (row >= 0 && row < i32::from(self.size.rows)).then_some(SearchHighlight {
                    row: row as usize,
                    start_col: found.start_col,
                    end_col: found.end_col,
                    active: self.search_active == Some(index),
                })
            })
            .collect();

        let history_size = self.term.grid().history_size();
        let display_offset = content.display_offset;
        let has_selection = content.selection.is_some();

        TerminalFrame {
            size: self.size,
            cells,
            cursor,
            colors: *content.colors,
            mode: content.mode,
            display_offset,
            history_size,
            has_selection,
            links,
            search: SearchSummary {
                total: self.search_matches.len(),
                active_index: self.search_active,
            },
            search_highlights,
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

    pub fn mode(&self) -> &TermMode {
        self.term.mode()
    }

    pub fn select_start(&mut self, pos: CellPosition, mode: SelectionMode) {
        let (point, side) = self.location(pos);
        self.term.selection = Some(Selection::new(mode.into(), point, side));
    }

    pub fn select_update(&mut self, pos: CellPosition) {
        let (point, side) = self.location(pos);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    pub fn select_clear(&mut self) {
        self.term.selection = None;
    }

    pub fn copy(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    pub fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub fn scroll_to(&mut self, offset: usize) {
        let history = self.term.grid().history_size();
        let target = offset.min(history) as i32;
        let current = self.term.grid().display_offset() as i32;
        let delta = target - current;
        if delta != 0 {
            self.term.scroll_display(Scroll::Delta(delta));
        }
    }

    pub fn scroll_page(&mut self, up: bool) {
        self.term
            .scroll_display(if up { Scroll::PageUp } else { Scroll::PageDown });
    }

    pub fn clear_scrollback(&mut self) {
        self.term.grid_mut().clear_history();
        self.term.scroll_display(Scroll::Bottom);
        self.term.selection = None;
        if !self.search_query.pattern.is_empty() {
            self.recompute_search(false);
        }
    }

    pub fn wheel(
        &mut self,
        lines: i32,
        row: usize,
        col: usize,
        modifiers: MouseModifiers,
    ) -> Vec<u8> {
        if lines == 0 {
            return Vec::new();
        }
        let mode = *self.term.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !modifiers.shift {
            let kind = if lines > 0 {
                MouseEventKind::WheelUp
            } else {
                MouseEventKind::WheelDown
            };
            let single = encode_mouse(
                TerminalMouseEvent {
                    kind,
                    row: row.min(usize::from(self.size.rows) - 1),
                    col: col.min(usize::from(self.size.cols) - 1),
                    modifiers,
                },
                mode,
            );
            let count = lines.unsigned_abs().min(16) as usize;
            let mut out = Vec::with_capacity(single.len() * count);
            for _ in 0..count {
                out.extend_from_slice(&single);
            }
            return out;
        }
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            return encode_alt_scroll(lines, mode);
        }
        self.term.scroll_display(Scroll::Delta(lines));
        Vec::new()
    }

    pub fn mouse(&mut self, mut event: TerminalMouseEvent) -> Vec<u8> {
        let mode = *self.term.mode();
        event.row = event.row.min(usize::from(self.size.rows) - 1);
        event.col = event.col.min(usize::from(self.size.cols) - 1);
        encode_mouse(event, mode)
    }

    pub fn search_set(&mut self, query: SearchQuery) {
        self.search_query = query;
        self.recompute_search(true);
    }

    pub fn search_step(&mut self, forward: bool) {
        let total = self.search_matches.len();
        if total == 0 {
            self.search_active = None;
            return;
        }
        let next = match self.search_active {
            Some(index) if forward => (index + 1) % total,
            Some(index) => (index + total - 1) % total,
            None if forward => 0,
            None => total - 1,
        };
        self.search_active = Some(next);
        self.scroll_to_active_match();
    }

    pub fn search_clear(&mut self) {
        self.search_query.pattern.clear();
        self.search_matches.clear();
        self.search_active = None;
    }

    fn recompute_search(&mut self, jump: bool) {
        self.search_matches.clear();
        let pattern = &self.search_query.pattern;
        if pattern.is_empty() {
            self.search_active = None;
            return;
        }
        let needle = if self.search_query.case_sensitive {
            pattern.clone()
        } else {
            pattern.to_lowercase()
        };
        let grid = self.term.grid();
        let cols = grid.columns();
        for line_num in grid.topmost_line().0..=grid.bottommost_line().0 {
            let line = Line(line_num);
            let row = &grid[line];
            let mut text = String::with_capacity(cols);
            let mut char_cols: Vec<usize> = Vec::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if self.search_query.case_sensitive {
                    text.push(cell.c);
                    char_cols.push(col);
                } else {
                    for lower in cell.c.to_lowercase() {
                        text.push(lower);
                        char_cols.push(col);
                    }
                }
            }
            let mut byte_to_char = Vec::with_capacity(text.len());
            for (ci, ch) in text.chars().enumerate() {
                for _ in 0..ch.len_utf8() {
                    byte_to_char.push(ci);
                }
            }
            let mut start = 0;
            while start + needle.len() <= text.len() {
                let Some(rel) = text[start..].find(&needle) else {
                    break;
                };
                let match_start = start + rel;
                let match_end = match_start + needle.len();
                let start_col = char_cols[byte_to_char[match_start]];
                let end_col = char_cols[byte_to_char[match_end - 1]];
                self.search_matches.push(GridMatch {
                    line,
                    start_col,
                    end_col,
                });
                start = match_end;
            }
        }
        if self.search_matches.is_empty() {
            self.search_active = None;
        } else if jump {
            self.search_active = Some(self.search_matches.len() - 1);
            self.scroll_to_active_match();
        } else if let Some(active) = self.search_active {
            self.search_active = Some(active.min(self.search_matches.len() - 1));
        } else {
            self.search_active = Some(self.search_matches.len() - 1);
        }
    }

    fn scroll_to_active_match(&mut self) {
        if let Some(found) = self
            .search_active
            .and_then(|index| self.search_matches.get(index))
            .copied()
        {
            self.term
                .scroll_to_point(Point::new(found.line, Column(found.start_col)));
        }
    }

    pub fn input(&mut self, command: TerminalCommand) -> Result<Vec<u8>, &'static str> {
        let mode = *self.term.mode();
        if let TerminalCommand::Key(key) = &command
            && let Some(up) = local_scrollback_page(key, mode)
        {
            self.scroll_page(up);
            return Ok(Vec::new());
        }
        let bytes = match command {
            TerminalCommand::Key(key) => encode_key(&key, mode),
            TerminalCommand::Raw(bytes) => bytes,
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

    pub fn drain_effects(&mut self) -> TerminalEffects {
        let size = WindowSize {
            num_lines: self.size.rows,
            num_cols: self.size.cols,
            cell_width: self.size.width / self.size.cols,
            cell_height: self.size.height / self.size.rows,
        };
        let mut effects = TerminalEffects {
            remote_cwd: self.osc7.take_cwd(),
            ..TerminalEffects::default()
        };
        let allow_osc52 = self.options.osc52_clipboard == Osc52Mode::AllowWrite;
        for event in self.events.0.lock().unwrap().drain(..) {
            match event {
                Event::PtyWrite(text) => effects.replies.push(text),
                Event::TextAreaSizeRequest(format) => effects.replies.push(format(size)),
                Event::ClipboardStore(_, text) if allow_osc52 && text.len() <= MAX_OSC52_BYTES => {
                    effects.clipboard_store = Some(text);
                }
                Event::Title(raw) => {
                    effects.title = Some(sanitize_terminal_title(&raw));
                }
                Event::ResetTitle => {
                    effects.title = Some(None);
                }
                Event::Bell => effects.bell = true,
                _ => {}
            }
        }
        effects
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
        term.select_start(
            CellPosition {
                row: 0,
                col: 0,
                right_half: false,
            },
            SelectionMode::Simple,
        );
        term.select_update(CellPosition {
            row: 0,
            col: 4,
            right_half: true,
        });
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

    #[test]
    fn encodes_sgr_and_x10_mouse_reporting_and_shift_bypass() {
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Press(MouseButtonKind::Left),
                    row: 5,
                    col: 10,
                    modifiers: MouseModifiers::default(),
                },
                sgr,
            ),
            b"\x1b[<0;11;6M"
        );
        assert_eq!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Release(MouseButtonKind::Left),
                    row: 5,
                    col: 10,
                    modifiers: MouseModifiers::default(),
                },
                sgr,
            ),
            b"\x1b[<0;11;6m"
        );
        assert_eq!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Drag(MouseButtonKind::Left),
                    row: 7,
                    col: 14,
                    modifiers: MouseModifiers::default(),
                },
                sgr,
            ),
            b"\x1b[<32;15;8M"
        );
        // Plain motion requires MOUSE_MOTION, not just MOUSE_DRAG.
        assert!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Motion,
                    row: 1,
                    col: 3,
                    modifiers: MouseModifiers::default(),
                },
                sgr,
            )
            .is_empty()
        );
        assert_eq!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Motion,
                    row: 1,
                    col: 3,
                    modifiers: MouseModifiers::default(),
                },
                sgr | TermMode::MOUSE_MOTION,
            ),
            b"\x1b[<35;4;2M"
        );
        // X10 fallback when SGR_MOUSE is unset.
        assert_eq!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Press(MouseButtonKind::Left),
                    row: 0,
                    col: 0,
                    modifiers: MouseModifiers::default(),
                },
                TermMode::MOUSE_REPORT_CLICK,
            ),
            vec![0x1b, b'[', b'M', 32, 33, 33]
        );
        assert_eq!(
            encode_mouse(
                TerminalMouseEvent {
                    kind: MouseEventKind::Release(MouseButtonKind::Left),
                    row: 0,
                    col: 0,
                    modifiers: MouseModifiers::default(),
                },
                TermMode::MOUSE_REPORT_CLICK,
            ),
            vec![0x1b, b'[', b'M', 35, 33, 33]
        );

        // Shift bypasses remote mouse wheel reporting and scrolls locally instead.
        let mut term = Terminal::new(TerminalSize::measured(160.0, 72.0, 8.0, 18.0));
        term.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(
            term.wheel(1, 2, 3, MouseModifiers::default()),
            b"\x1b[<64;4;3M"
        );
        assert!(
            term.wheel(
                1,
                2,
                3,
                MouseModifiers {
                    shift: true,
                    ..MouseModifiers::default()
                }
            )
            .is_empty()
        );
    }

    #[test]
    fn encodes_alternate_screen_scroll_in_normal_and_app_cursor_modes() {
        let alt = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        assert_eq!(encode_alt_scroll(2, alt), b"\x1b[A\x1b[A");
        assert_eq!(encode_alt_scroll(-2, alt), b"\x1b[B\x1b[B");
        assert_eq!(
            encode_alt_scroll(2, alt | TermMode::APP_CURSOR),
            b"\x1bOA\x1bOA"
        );
        assert_eq!(encode_alt_scroll(-1, alt | TermMode::APP_CURSOR), b"\x1bOB");
        assert!(encode_alt_scroll(1, TermMode::ALT_SCREEN).is_empty());

        let mut term = Terminal::new(TerminalSize::default());
        term.feed(b"\x1b[?1049h\x1b[?1007h\x1b[?1h");
        assert_eq!(
            term.wheel(2, 0, 0, MouseModifiers::default()),
            b"\x1bOA\x1bOA"
        );
    }

    #[test]
    fn detects_osc8_hyperlinks_and_plain_urls_with_hit_testing() {
        let mut term = Terminal::new(TerminalSize::default());
        term.feed(
            b"\x1b]8;;https://docs.rs/gpui\x07GPUI Docs\x1b]8;;\x07\r\n\
              See (https://example.com/a_(b)).\r\n\
              \x1b]8;;javascript:alert(1)\x07unsafe\x1b]8;;\x07",
        );
        let frame = term.frame();
        let osc = link_at(&frame.links, 0, 2).expect("OSC 8 link on row 0");
        assert_eq!(osc.uri, "https://docs.rs/gpui");
        assert_eq!((osc.start_col, osc.end_col), (0, 8));
        assert!(link_at(&frame.links, 0, 9).is_none());

        let plain = link_at(&frame.links, 1, 10).expect("plain URL on row 1");
        assert_eq!(plain.uri, "https://example.com/a_(b)");
        assert_eq!((plain.start_col, plain.end_col), (5, 29));
        assert!(link_at(&frame.links, 1, 4).is_none());
        assert!(link_at(&frame.links, 1, 30).is_none());

        // Unsafe URI schemes are ignored.
        assert!(link_at(&frame.links, 2, 0).is_none());
    }

    #[test]
    fn scrollback_search_orders_matches_wraps_and_scrolls_viewport() {
        let mut term = Terminal::new(TerminalSize::measured(160.0, 54.0, 8.0, 18.0)); // 20x3
        for idx in 0..10 {
            let line = match idx {
                1 => "first alpha hit\r\n".to_owned(),
                5 => "middle ALPHA hit\r\n".to_owned(),
                9 => "final alpha hit".to_owned(),
                _ => format!("filler line {idx}\r\n"),
            };
            term.feed(line.as_bytes());
        }

        term.search_set(SearchQuery {
            pattern: "alpha".into(),
            case_sensitive: false,
        });
        let frame = term.frame();
        assert_eq!(
            frame.search,
            SearchSummary {
                total: 3,
                active_index: Some(2),
            }
        );
        assert!(frame.search_highlights.iter().any(|h| h.active));

        // Step forward wraps from newest (2) to oldest in scrollback (0) and scrolls viewport up.
        term.search_step(true);
        let frame = term.frame();
        assert_eq!(frame.search.active_index, Some(0));
        assert!(term.term.grid().display_offset() > 0);
        assert!(frame.search_highlights.iter().any(|h| h.active));

        // Step backward wraps back to newest (2).
        term.search_step(false);
        assert_eq!(term.frame().search.active_index, Some(2));

        // Case-sensitive search narrows to the single uppercase match.
        term.search_set(SearchQuery {
            pattern: "ALPHA".into(),
            case_sensitive: true,
        });
        assert_eq!(
            term.frame().search,
            SearchSummary {
                total: 1,
                active_index: Some(0),
            }
        );

        term.search_clear();
        let frame = term.frame();
        assert_eq!(frame.search, SearchSummary::default());
        assert!(frame.search_highlights.is_empty());
    }

    #[test]
    fn parses_osc7_paths_and_gates_osc52_clipboard_writes() {
        assert_eq!(
            parse_osc7_uri("file://prod-01/var/log/my%20app").map(|p| p.as_bytes().to_vec()),
            Some(b"/var/log/my app".to_vec())
        );
        assert!(parse_osc7_uri("https://example.com/nope").is_none());

        // Disabled OSC 52 by default must drop clipboard writes while still capturing OSC 7 + bell.
        let mut term = Terminal::new(TerminalSize::measured(160.0, 54.0, 8.0, 18.0));
        term.feed(b"\x1b]52;c;aGVsbG8=\x07\x1b]7;file://box/srv/app\x1b\\\x07");
        let effects = term.drain_effects();
        assert_eq!(effects.clipboard_store, None);
        assert!(effects.bell);
        assert_eq!(
            effects.remote_cwd.as_ref().map(RemotePath::as_bytes),
            Some(b"/srv/app".as_slice())
        );

        // Enabling OSC 52 live via apply_options allows clipboard writes.
        term.apply_options(TerminalOptions {
            osc52_clipboard: Osc52Mode::AllowWrite,
            ..TerminalOptions::default()
        });
        term.feed(b"\x1b]52;c;aGVsbG8=\x07");
        let effects = term.drain_effects();
        assert_eq!(effects.clipboard_store.as_deref(), Some("hello"));
    }

    #[test]
    fn decscusr_overrides_cursor_shape_and_falls_back_to_app_settings_default() {
        let mut term = Terminal::new_with_options(
            TerminalSize::measured(160.0, 54.0, 8.0, 18.0),
            TerminalOptions {
                cursor_style: TerminalCursorStyle::Underline,
                ..TerminalOptions::default()
            },
        );
        assert_eq!(
            term.frame().cursor.as_ref().map(|c| c.shape),
            Some(CursorShape::Underline)
        );

        // Remote DECSCUSR beam (\x1b[5 q) overrides default
        term.feed(b"\x1b[5 q");
        assert_eq!(
            term.frame().cursor.as_ref().map(|c| c.shape),
            Some(CursorShape::Beam)
        );

        // Remote DECSCUSR block (\x1b[2 q) overrides to block
        term.feed(b"\x1b[2 q");
        assert_eq!(
            term.frame().cursor.as_ref().map(|c| c.shape),
            Some(CursorShape::Block)
        );

        // DECSCUSR 0 (\x1b[0 q) restores the configured AppSettings default
        term.feed(b"\x1b[0 q");
        assert_eq!(
            term.frame().cursor.as_ref().map(|c| c.shape),
            Some(CursorShape::Underline)
        );
    }

    #[test]
    fn wide_glyphs_and_sgr_text_attributes_populate_cell_flags() {
        use crate::domain::terminal_render::cell_span_cols;

        let mut term = Terminal::new(TerminalSize::measured(160.0, 54.0, 8.0, 18.0));
        // Wide CJK char followed by styled attributes: dim, inverse, strikeout, double underline, undercurl
        term.feed(
            "漢\x1b[2mD\x1b[0m\x1b[7mI\x1b[0m\x1b[9mS\x1b[0m\x1b[4:2mU\x1b[0m\x1b[4:3mC\x1b[0m"
                .as_bytes(),
        );
        let frame = term.frame();
        let row0: Vec<&TerminalCell> = frame.cells.iter().filter(|c| c.row == 0).collect();

        assert_eq!(row0[0].ch, '漢');
        assert!(row0[0].flags.contains(Flags::WIDE_CHAR));
        assert_eq!(cell_span_cols(row0[0].col, 20, true, false), 2);
        assert!(row0[1].flags.contains(Flags::WIDE_CHAR_SPACER));
        assert_eq!(cell_span_cols(row0[1].col, 20, false, true), 0);

        assert_eq!(row0[2].ch, 'D');
        assert!(row0[2].flags.contains(Flags::DIM));
        assert_eq!(row0[3].ch, 'I');
        assert!(row0[3].flags.contains(Flags::INVERSE));
        assert_eq!(row0[4].ch, 'S');
        assert!(row0[4].flags.contains(Flags::STRIKEOUT));
        assert_eq!(row0[5].ch, 'U');
        assert!(row0[5].flags.contains(Flags::DOUBLE_UNDERLINE));
        assert_eq!(row0[6].ch, 'C');
        assert!(row0[6].flags.contains(Flags::UNDERCURL));
    }

    #[test]
    fn altgr_composed_characters_pass_through_while_real_ctrl_alt_chords_remain_escaped() {
        let mode = TermMode::empty();
        for (raw_key, composed) in [
            ("<", "|"),
            ("+", "~"),
            ("7", "{"),
            ("0", "}"),
            ("8", "["),
            ("9", "]"),
            ("ß", "\\"),
            ("q", "@"),
            ("e", "€"),
        ] {
            let key = KeyStroke {
                key: raw_key.into(),
                text: Some(composed.into()),
                ctrl: true,
                alt: true,
                shift: false,
            };
            assert_eq!(
                encode_key(&key, mode),
                composed.as_bytes(),
                "AltGr+{raw_key} should emit {composed:?}"
            );
        }

        // Real Ctrl+Alt+C (no printable text or control char) still emits ESC + ETX
        let ctrl_alt_c = KeyStroke {
            key: "c".into(),
            text: Some("\x03".into()),
            ctrl: true,
            alt: true,
            shift: false,
        };
        assert_eq!(encode_key(&ctrl_alt_c, mode), vec![0x1b, 0x03]);

        // Real Alt+b and Ctrl+Alt+Backspace still emit escape sequences
        let alt_b = KeyStroke {
            key: "b".into(),
            text: Some("b".into()),
            ctrl: false,
            alt: true,
            shift: false,
        };
        assert_eq!(encode_key(&alt_b, mode), b"\x1bb");

        let ctrl_alt_bs = KeyStroke {
            key: "backspace".into(),
            text: Some("\x08".into()),
            ctrl: true,
            alt: true,
            shift: false,
        };
        assert_eq!(encode_key(&ctrl_alt_bs, mode), vec![0x1b, 0x08]);
    }

    #[test]
    fn encodes_shell_editing_chords_and_shift_enter() {
        let normal = TermMode::empty();
        let app_cursor = TermMode::APP_CURSOR;
        let kitty = TermMode::DISAMBIGUATE_ESC_CODES;

        let chord = |name: &str, ctrl: bool, alt: bool, shift: bool| KeyStroke {
            key: name.into(),
            text: None,
            ctrl,
            alt,
            shift,
        };

        assert_eq!(
            encode_key(&chord("backspace", true, false, false), normal),
            b"\x08"
        );
        assert_eq!(
            encode_key(&chord("backspace", false, true, false), normal),
            b"\x1b\x7f"
        );
        assert_eq!(
            encode_key(&chord("left", true, false, false), normal),
            b"\x1b[1;5D"
        );
        assert_eq!(
            encode_key(&chord("right", true, false, false), normal),
            b"\x1b[1;5C"
        );
        assert_eq!(
            encode_key(&chord("left", false, true, false), normal),
            b"\x1b[1;3D"
        );
        assert_eq!(
            encode_key(&chord("right", false, true, false), normal),
            b"\x1b[1;3C"
        );
        assert_eq!(
            encode_key(&chord("home", false, false, false), normal),
            b"\x1b[H"
        );
        assert_eq!(
            encode_key(&chord("end", false, false, false), normal),
            b"\x1b[F"
        );
        assert_eq!(
            encode_key(&chord("home", false, false, false), app_cursor),
            b"\x1bOH"
        );
        assert_eq!(
            encode_key(&chord("end", false, false, false), app_cursor),
            b"\x1bOF"
        );
        assert_eq!(
            encode_key(&chord("insert", false, false, false), normal),
            b"\x1b[2~"
        );
        assert_eq!(
            encode_key(&chord("enter", false, false, true), normal),
            b"\x1b\r"
        );
        assert_eq!(
            encode_key(&chord("enter", false, false, true), kitty),
            b"\x1b[13;2u"
        );
    }

    #[test]
    fn semantic_word_line_selection_and_single_click_clear() {
        // 20 cols × 5 rows so all 3 lines + the 2-row wrapped line remain visible
        let mut term = Terminal::new(TerminalSize::measured(160.0, 90.0, 8.0, 18.0));
        term.feed(b"cp /var/log/a.log\r\n");
        term.feed(b"ssh 192.168.1.42\r\n");
        term.feed(b"ls --max-depth\r\n");
        term.feed(b"0123456789abcdefghijWRAP!!");

        // Double-click inside path selects the entire path token
        term.select_start(
            CellPosition {
                row: 0,
                col: 6,
                right_half: false,
            },
            SelectionMode::Semantic,
        );
        assert_eq!(term.copy().as_deref(), Some("/var/log/a.log"));
        assert!(term.frame().has_selection);

        // Double-click inside IPv4 address selects the full IP
        term.select_start(
            CellPosition {
                row: 1,
                col: 8,
                right_half: false,
            },
            SelectionMode::Semantic,
        );
        assert_eq!(term.copy().as_deref(), Some("192.168.1.42"));

        // Double-click inside CLI flag selects the full flag
        term.select_start(
            CellPosition {
                row: 2,
                col: 7,
                right_half: false,
            },
            SelectionMode::Semantic,
        );
        assert_eq!(term.copy().as_deref(), Some("--max-depth"));

        // Triple-click on a wrapped line selects both wrapped rows as one logical line
        term.select_start(
            CellPosition {
                row: 3,
                col: 2,
                right_half: false,
            },
            SelectionMode::Lines,
        );
        // After the 26-char wrapped line scrolled row 0 off, the wrapped line occupies rows 2..=3
        let wrapped = term.copy().unwrap_or_default();
        assert!(
            wrapped.contains("0123456789abcdefghijWRAP!!"),
            "expected full wrapped line, got {wrapped:?}"
        );

        // Single-click (Simple without drag) clears visible selection
        term.select_start(
            CellPosition {
                row: 0,
                col: 0,
                right_half: false,
            },
            SelectionMode::Simple,
        );
        assert_eq!(term.copy(), None);
        assert!(!term.frame().has_selection);
    }

    #[test]
    fn shift_page_scrolls_locally_pins_on_output_snaps_on_input_and_respects_scrollback_limit() {
        let mut term = Terminal::new_with_options(
            TerminalSize::measured(160.0, 72.0, 8.0, 18.0), // 20×4
            TerminalOptions {
                scrollback_lines: 25,
                ..TerminalOptions::default()
            },
        );
        for i in 0..40 {
            term.feed(format!("line-{i:02}\r\n").as_bytes());
        }
        let frame = term.frame();
        assert_eq!(frame.history_size, 25);
        assert_eq!(frame.display_offset, 0);

        // Shift+PgUp scrolls locally without emitting PTY bytes
        let shift_pgup = KeyStroke {
            key: "pageup".into(),
            text: None,
            ctrl: false,
            alt: false,
            shift: true,
        };
        let shift_pgdn = KeyStroke {
            key: "pagedown".into(),
            text: None,
            ctrl: false,
            alt: false,
            shift: true,
        };
        assert!(
            term.input(TerminalCommand::Key(shift_pgup.clone()))
                .unwrap()
                .is_empty()
        );
        let scrolled_offset = term.frame().display_offset;
        assert!(scrolled_offset > 0);

        // Live output while scrolled up keeps the viewport pinned (advances display_offset)
        term.feed(b"live-1\r\nlive-2\r\n");
        assert!(term.frame().display_offset >= scrolled_offset);

        // Shift+PgDn scrolls back toward bottom
        assert!(
            term.input(TerminalCommand::Key(shift_pgdn))
                .unwrap()
                .is_empty()
        );
        assert!(term.frame().display_offset < scrolled_offset + 2);

        // Scroll up again, then keyboard input snaps viewport to bottom
        term.scroll(10);
        assert!(term.frame().display_offset > 0);
        let bytes = term.input(TerminalCommand::Key(stroke("a"))).unwrap();
        assert_eq!(bytes, b"a");
        assert_eq!(term.frame().display_offset, 0);

        // Clear scrollback empties history cleanly
        term.clear_scrollback();
        assert_eq!(term.frame().history_size, 0);
        assert_eq!(term.frame().display_offset, 0);

        // In ALT_SCREEN, Shift+PgUp forwards escape sequence to remote app instead of local scroll
        term.feed(b"\x1b[?1049h");
        assert_eq!(
            term.input(TerminalCommand::Key(shift_pgup)).unwrap(),
            b"\x1b[5;2~"
        );
    }

    #[test]
    fn osc52_decodes_base64_enforces_size_cap_and_never_allows_reads() {
        let mut term = Terminal::new_with_options(
            TerminalSize::measured(160.0, 54.0, 8.0, 18.0),
            TerminalOptions {
                osc52_clipboard: Osc52Mode::AllowWrite,
                ..TerminalOptions::default()
            },
        );

        // UTF-8 payload ("café") encoded as base64: "Y2Fmw6k="
        term.feed(b"\x1b]52;c;Y2Fmw6k=\x07");
        let effects = term.drain_effects();
        assert_eq!(effects.clipboard_store.as_deref(), Some("café"));
        assert!(effects.replies.is_empty());

        // Remote clipboard read probes (`?`) MUST NEVER elicit a PTY reply
        term.feed(b"\x1b]52;c;?\x07\x1b]52;p;?\x1b\\");
        let effects = term.drain_effects();
        assert_eq!(effects.clipboard_store, None);
        assert!(effects.replies.is_empty());

        // Oversized (> 1 MiB) decoded payload must be rejected safely
        // 3 bytes ("AAA") -> 4 base64 chars ("QUFB"); repeat to exceed MAX_OSC52_BYTES
        let blocks = (MAX_OSC52_BYTES / 3) + 2;
        let mut huge = Vec::with_capacity(blocks * 4 + 16);
        huge.extend_from_slice(b"\x1b]52;c;");
        for _ in 0..blocks {
            huge.extend_from_slice(b"QUFB");
        }
        huge.push(0x07);
        term.feed(&huge);
        let effects = term.drain_effects();
        assert_eq!(effects.clipboard_store, None);
    }

    #[test]
    fn osc7_validates_percent_decoding_posix_paths_and_terminators() {
        // Empty hostname (`file:///...`), UTF-8 percent-decoding, and POSIX dot normalization
        assert_eq!(
            parse_osc7_uri("file:///home/user/caf%C3%A9/./logs/..").map(|p| p.as_bytes().to_vec()),
            Some("/home/user/café".as_bytes().to_vec())
        );
        // Rejects non-file schemes, missing path, malformed percent escapes, invalid UTF-8, NUL
        assert!(parse_osc7_uri("http://box/tmp").is_none());
        assert!(parse_osc7_uri("file://box-only").is_none());
        assert!(parse_osc7_uri("file://box/bad%2").is_none());
        assert!(parse_osc7_uri("file://box/bad%ZZ").is_none());
        assert!(parse_osc7_uri("file://box/bad%FF").is_none());
        assert!(parse_osc7_uri("file://box/bad%00nul").is_none());

        // OSC 7 terminated with BEL should report CWD without firing a spurious visual bell
        let mut term = Terminal::new(TerminalSize::measured(160.0, 54.0, 8.0, 18.0));
        term.feed(b"\x1b]7;file://web-01/var/www/my%20site\x07");
        let effects = term.drain_effects();
        assert_eq!(
            effects.remote_cwd.as_ref().map(RemotePath::as_bytes),
            Some(b"/var/www/my site".as_slice())
        );
        assert!(!effects.bell);
    }

    #[test]
    fn osc0_and_osc2_titles_sanitize_and_fall_back_when_empty_or_reset() {
        assert_eq!(sanitize_terminal_title("   "), None);
        assert_eq!(
            sanitize_terminal_title("  vim\x07\x1b main.rs  ").as_deref(),
            Some("vim main.rs")
        );
        let long = "x".repeat(200);
        let capped = sanitize_terminal_title(&long).unwrap();
        assert!(capped.ends_with('…'));
        assert!(capped.chars().count() == MAX_TITLE_CHARS + 1);

        let mut term = Terminal::new(TerminalSize::measured(160.0, 54.0, 8.0, 18.0));
        // OSC 0 sets icon+window title
        term.feed(b"\x1b]0;nvim Cargo.toml\x07");
        let effects = term.drain_effects();
        assert_eq!(effects.title, Some(Some("nvim Cargo.toml".to_owned())));
        assert!(!effects.bell);

        // OSC 2 with ST terminator updates title
        term.feed(b"\x1b]2;deploy@prod: /srv/app\x1b\\");
        let effects = term.drain_effects();
        assert_eq!(
            effects.title,
            Some(Some("deploy@prod: /srv/app".to_owned()))
        );

        // Empty OSC 2 resets to None (UI falls back to user@host)
        term.feed(b"\x1b]2;\x07");
        let effects = term.drain_effects();
        assert_eq!(effects.title, Some(None));
    }
}
