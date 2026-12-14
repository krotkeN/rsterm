//! Pure, headless terminal rendering helpers:
//! - Curated Dark & Light ANSI 16 color palettes + xterm 256-color resolution
//! - Cell color attribute math (`INVERSE`, `DIM`, `HIDDEN`)
//! - Wide-character span calculation (`WIDE_CHAR` / `WIDE_CHAR_SPACER`)
//! - Pixel-snapped geometry for Unicode Box Drawing (`U+2500..=U+257F`),
//!   Block Elements (`U+2580..=U+259F`), and Shade characters (`░▒▓`)

/// 8-bit sRGB color triplet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb8 {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as u8,
            g: ((hex >> 8) & 0xff) as u8,
            b: (hex & 0xff) as u8,
        }
    }

    pub const fn to_hex(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Relative WCAG 2.1 luminance in `[0.0, 1.0]`.
    pub fn relative_luminance(self) -> f32 {
        fn channel(v: u8) -> f32 {
            let s = f32::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

/// Curated Dark-mode ANSI 16 palette tuned for `#0b0d11` (`bg/terminal`).
///
/// Prioritizes legibility for standard blue (`34m`), bright black / comments (`90m`),
/// green (`32m`), and cyan (`36m`) while harmonizing with the app's semantic tokens.
pub const ANSI_DARK: [u32; 16] = [
    0x1c212b, // 0: Black
    0xf87171, // 1: Red
    0x34d399, // 2: Green
    0xfbbf24, // 3: Yellow
    0x60a5fa, // 4: Blue
    0xc084fc, // 5: Magenta
    0x22d3ee, // 6: Cyan
    0xd8dee9, // 7: White
    0x758299, // 8: Bright Black (comments / muted — WCAG AA >= 4.5:1 on #0b0d11)
    0xfca5a5, // 9: Bright Red
    0x6ee7b7, // 10: Bright Green
    0xfde047, // 11: Bright Yellow
    0x93c5fd, // 12: Bright Blue
    0xd8b4fe, // 13: Bright Magenta
    0x67e8f9, // 14: Bright Cyan
    0xf8fafc, // 15: Bright White
];

/// Curated Light-mode ANSI 16 palette tuned for `#ffffff` (`bg/surface`).
pub const ANSI_LIGHT: [u32; 16] = [
    0x111827, // 0: Black
    0xdc2626, // 1: Red
    0x15803d, // 2: Green
    0xb45309, // 3: Yellow
    0x1d4ed8, // 4: Blue
    0x9333ea, // 5: Magenta
    0x0e7490, // 6: Cyan
    0x4b5563, // 7: White
    0x64748b, // 8: Bright Black (comments / muted)
    0xef4444, // 9: Bright Red
    0x16a34a, // 10: Bright Green
    0xc2410c, // 11: Bright Yellow
    0x2563eb, // 12: Bright Blue
    0xa855f7, // 13: Bright Magenta
    0x0891b2, // 14: Bright Cyan
    0x1f2937, // 15: Bright White
];

/// Foreground weight used when blending `DIM` text toward its background.
pub const DIM_FG_WEIGHT: f32 = 0.62;

/// Resolve an xterm-256 color index into sRGB using the curated Dark or Light ANSI 16 base.
pub fn resolve_indexed_rgb(index: usize, dark: bool) -> Rgb8 {
    let table = if dark { &ANSI_DARK } else { &ANSI_LIGHT };
    if let Some(&hex) = table.get(index) {
        return Rgb8::from_hex(hex);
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
        return Rgb8::new(step(cube / 36), step((cube / 6) % 6), step(cube % 6));
    }
    let gray = (8 + (index.min(255) - 232) * 10) as u8;
    Rgb8::new(gray, gray, gray)
}

/// Linearly blend `fg` toward `bg` with `fg_weight` in `[0.0, 1.0]`.
pub fn blend_rgb(fg: Rgb8, bg: Rgb8, fg_weight: f32) -> Rgb8 {
    let w = fg_weight.clamp(0.0, 1.0);
    let inv = 1.0 - w;
    let mix = |a: u8, b: u8| {
        (f32::from(a) * w + f32::from(b) * inv)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb8::new(mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b))
}

/// Attenuate a foreground color for `DIM` rendering against `bg`.
pub fn dim_rgb(fg: Rgb8, bg: Rgb8) -> Rgb8 {
    blend_rgb(fg, bg, DIM_FG_WEIGHT)
}

/// Apply `INVERSE`, `DIM`, and `HIDDEN` cell attributes in terminal-standard order.
pub fn resolve_cell_colors(
    mut fg: Rgb8,
    mut bg: Rgb8,
    inverse: bool,
    dim: bool,
    hidden: bool,
) -> (Rgb8, Rgb8) {
    if inverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    if dim {
        fg = dim_rgb(fg, bg);
    }
    if hidden {
        fg = bg;
    }
    (fg, bg)
}

/// Compute the number of grid columns spanned by a terminal cell.
///
/// Returns `0` for `WIDE_CHAR_SPACER` / `LEADING_WIDE_CHAR_SPACER` (or out-of-bounds),
/// `2` for a `WIDE_CHAR` with room for a second column, and `1` otherwise.
pub fn cell_span_cols(col: usize, total_cols: usize, is_wide: bool, is_spacer: bool) -> usize {
    if is_spacer || col >= total_cols {
        0
    } else if is_wide && col + 1 < total_cols {
        2
    } else {
        1
    }
}

/// A pixel-snapped rectangle inside a single terminal cell (`[0, cell_w] × [0, cell_h]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellQuad {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub alpha: f32,
}

impl CellQuad {
    fn solid(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::tinted(x, y, width, height, 1.0)
    }

    fn tinted(x: f32, y: f32, width: f32, height: f32, alpha: f32) -> Self {
        Self {
            x: x.round(),
            y: y.round(),
            width: width.round(),
            height: height.round(),
            alpha,
        }
    }
}

/// Returns `true` if `ch` is handled by the pixel-snapped geometric cell renderer
/// (Unicode Box Drawing `U+2500..=U+257F` or Block Elements / Shades `U+2580..=U+259F`).
pub fn is_geometric_cell_char(ch: char) -> bool {
    matches!(ch, '\u{2500}'..='\u{259F}')
}

/// Generate pixel-snapped quads for Unicode Box Drawing (`U+2500..=U+257F`),
/// Block Elements (`U+2580..=U+259F`), and Shade characters (`░▒▓`).
///
/// Returns `None` for non-geometric characters so they proceed through normal text shaping.
pub fn cell_quads(ch: char, cell_w: f32, cell_h: f32) -> Option<Vec<CellQuad>> {
    if !is_geometric_cell_char(ch) {
        return None;
    }
    let w = cell_w.round().max(1.0);
    let h = cell_h.round().max(1.0);
    if ('\u{2580}'..='\u{259F}').contains(&ch) {
        return Some(block_element_quads(ch, w, h));
    }
    Some(box_drawing_quads(ch, w, h))
}

fn push_rect(out: &mut Vec<CellQuad>, x0: f32, y0: f32, x1: f32, y1: f32) {
    let x0 = x0.round();
    let y0 = y0.round();
    let x1 = x1.round();
    let y1 = y1.round();
    if x1 > x0 && y1 > y0 {
        out.push(CellQuad::solid(x0, y0, x1 - x0, y1 - y0));
    }
}

fn block_element_quads(ch: char, w: f32, h: f32) -> Vec<CellQuad> {
    let mut out = Vec::with_capacity(4);
    let half_w = (w / 2.0).round();
    let half_h = (h / 2.0).round();
    let eighth_h = |n: u32| (h * n as f32 / 8.0).round().max(1.0).min(h);
    let eighth_w = |n: u32| (w * n as f32 / 8.0).round().max(1.0).min(w);

    match ch {
        '\u{2580}' => push_rect(&mut out, 0.0, 0.0, w, half_h), // ▀ Upper half
        '\u{2581}'..='\u{2587}' => {
            let bh = eighth_h(ch as u32 - 0x2580);
            push_rect(&mut out, 0.0, h - bh, w, h);
        }
        '\u{2588}' => push_rect(&mut out, 0.0, 0.0, w, h), // █ Full block
        '\u{2589}'..='\u{258F}' => {
            let bw = eighth_w(0x2590 - ch as u32);
            push_rect(&mut out, 0.0, 0.0, bw, h);
        }
        '\u{2590}' => push_rect(&mut out, half_w, 0.0, w, h), // ▐ Right half
        '\u{2591}' => out.push(CellQuad::tinted(0.0, 0.0, w, h, 0.25)), // ░ Light shade
        '\u{2592}' => out.push(CellQuad::tinted(0.0, 0.0, w, h, 0.50)), // ▒ Medium shade
        '\u{2593}' => out.push(CellQuad::tinted(0.0, 0.0, w, h, 0.75)), // ▓ Dark shade
        '\u{2594}' => {
            let bh = eighth_h(1);
            push_rect(&mut out, 0.0, 0.0, w, bh); // ▔ Upper one-eighth
        }
        '\u{2595}' => {
            let bw = eighth_w(1);
            push_rect(&mut out, w - bw, 0.0, w, h); // ▕ Right one-eighth
        }
        '\u{2596}'..='\u{259F}' => {
            // Bitmask: 0b0001 = TL, 0b0010 = TR, 0b0100 = BL, 0b1000 = BR
            let mask: u8 = match ch {
                '\u{2596}' => 0b0100, // ▖
                '\u{2597}' => 0b1000, // ▗
                '\u{2598}' => 0b0001, // ▘
                '\u{2599}' => 0b1101, // ▙
                '\u{259A}' => 0b1001, // ▚
                '\u{259B}' => 0b0111, // ▛
                '\u{259C}' => 0b1011, // ▜
                '\u{259D}' => 0b0010, // ▝
                '\u{259E}' => 0b0110, // ▞
                '\u{259F}' => 0b1110, // ▟
                _ => 0,
            };
            if mask & 0b0001 != 0 {
                push_rect(&mut out, 0.0, 0.0, half_w, half_h);
            }
            if mask & 0b0010 != 0 {
                push_rect(&mut out, half_w, 0.0, w, half_h);
            }
            if mask & 0b0100 != 0 {
                push_rect(&mut out, 0.0, half_h, half_w, h);
            }
            if mask & 0b1000 != 0 {
                push_rect(&mut out, half_w, half_h, w, h);
            }
        }
        _ => {}
    }
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

#[derive(Clone, Copy)]
struct BoxMetrics {
    w: f32,
    h: f32,
    light: f32,
    heavy: f32,
    cx: f32,
    cy: f32,
    hcx: f32,
    hcy: f32,
    dx0: f32,
    dx1: f32,
    dy0: f32,
    dy1: f32,
}

impl BoxMetrics {
    fn new(w: f32, h: f32) -> Self {
        let light = (w / 8.0).round().clamp(1.0, 2.0);
        let heavy = (light * 2.0).min((w / 2.0).floor().max(1.0));
        let cx = ((w - light) / 2.0).floor().max(0.0);
        let cy = ((h - light) / 2.0).floor().max(0.0);
        let hcx = (cx - ((heavy - light) / 2.0).floor()).clamp(0.0, (w - heavy).max(0.0));
        let hcy = (cy - ((heavy - light) / 2.0).floor()).clamp(0.0, (h - heavy).max(0.0));
        let gap = light.max(1.0);
        let double_span = 2.0 * light + gap;
        let dx0 = ((w - double_span) / 2.0).floor().max(0.0);
        let dx1 = (dx0 + light + gap).min((w - light).max(0.0));
        let dy0 = ((h - double_span) / 2.0).floor().max(0.0);
        let dy1 = (dy0 + light + gap).min((h - light).max(0.0));
        Self {
            w,
            h,
            light,
            heavy,
            cx,
            cy,
            hcx,
            hcy,
            dx0,
            dx1,
            dy0,
            dy1,
        }
    }

    fn v_span(self, weight: Weight) -> (f32, f32) {
        match weight {
            Weight::Heavy => (self.hcx, self.hcx + self.heavy),
            Weight::Double => (self.dx0, self.dx1 + self.light),
            _ => (self.cx, self.cx + self.light),
        }
    }

    fn h_span(self, weight: Weight) -> (f32, f32) {
        match weight {
            Weight::Heavy => (self.hcy, self.hcy + self.heavy),
            Weight::Double => (self.dy0, self.dy1 + self.light),
            _ => (self.cy, self.cy + self.light),
        }
    }
}

fn box_drawing_quads(ch: char, w: f32, h: f32) -> Vec<CellQuad> {
    let m = BoxMetrics::new(w, h);
    match ch {
        // Dashed lines: horizontal (2, 3, 4 dashes) and vertical (2, 3, 4 dashes)
        '\u{2504}' => dashed_h(m, 3, false),
        '\u{2505}' => dashed_h(m, 3, true),
        '\u{2506}' => dashed_v(m, 3, false),
        '\u{2507}' => dashed_v(m, 3, true),
        '\u{2508}' => dashed_h(m, 4, false),
        '\u{2509}' => dashed_h(m, 4, true),
        '\u{250A}' => dashed_v(m, 4, false),
        '\u{250B}' => dashed_v(m, 4, true),
        '\u{254C}' => dashed_h(m, 2, false),
        '\u{254D}' => dashed_h(m, 2, true),
        '\u{254E}' => dashed_v(m, 2, false),
        '\u{254F}' => dashed_v(m, 2, true),

        // Rounded corners: ╭ ╮ ╯ ╰
        '\u{256D}' => rounded_corner(m, false, true, false, true),
        '\u{256E}' => rounded_corner(m, true, false, false, true),
        '\u{256F}' => rounded_corner(m, true, false, true, false),
        '\u{2570}' => rounded_corner(m, false, true, true, false),

        // Diagonals: ╱ ╲ ╳
        '\u{2571}' => diagonal(m, true, false),
        '\u{2572}' => diagonal(m, false, true),
        '\u{2573}' => diagonal(m, true, true),

        _ => {
            if let Some((left, right, up, down)) = arm_weights(ch) {
                arms_quads(m, left, right, up, down)
            } else {
                Vec::new()
            }
        }
    }
}

fn dashed_h(m: BoxMetrics, count: usize, heavy: bool) -> Vec<CellQuad> {
    let mut out = Vec::with_capacity(count);
    let (y0, y1) = if heavy {
        (m.hcy, m.hcy + m.heavy)
    } else {
        (m.cy, m.cy + m.light)
    };
    let step = m.w / count as f32;
    let dash = (step * 0.6).round().max(1.0);
    for i in 0..count {
        let x0 = (i as f32 * step).floor();
        let x1 = (x0 + dash).min(m.w);
        push_rect(&mut out, x0, y0, x1, y1);
    }
    out
}

fn dashed_v(m: BoxMetrics, count: usize, heavy: bool) -> Vec<CellQuad> {
    let mut out = Vec::with_capacity(count);
    let (x0, x1) = if heavy {
        (m.hcx, m.hcx + m.heavy)
    } else {
        (m.cx, m.cx + m.light)
    };
    let step = m.h / count as f32;
    let dash = (step * 0.6).round().max(1.0);
    for i in 0..count {
        let y0 = (i as f32 * step).floor();
        let y1 = (y0 + dash).min(m.h);
        push_rect(&mut out, x0, y0, x1, y1);
    }
    out
}

fn rounded_corner(m: BoxMetrics, left: bool, right: bool, up: bool, down: bool) -> Vec<CellQuad> {
    let mut out = Vec::with_capacity(3);
    let t = m.light;
    let r = t.min((m.w / 3.0).floor()).min((m.h / 3.0).floor()).max(1.0);
    // Horizontal arm pulled back by `r` from the outer corner, vertical arm pulled back by `r`,
    // joined by a crisp bevel pixel block at the inner corner so edges align seamlessly with ─ and │.
    if right {
        push_rect(&mut out, m.cx + r, m.cy, m.w, m.cy + t);
    }
    if left {
        push_rect(&mut out, 0.0, m.cy, m.cx + t - r, m.cy + t);
    }
    if down {
        push_rect(&mut out, m.cx, m.cy + r, m.cx + t, m.h);
    }
    if up {
        push_rect(&mut out, m.cx, 0.0, m.cx + t, m.cy + t - r);
    }
    // Single-pixel bevel connecting the retracted arms when `r > 0`
    let bx = if right {
        m.cx + (r - t).max(0.0)
    } else {
        m.cx + t - r.max(t)
    };
    let by = if down {
        m.cy + (r - t).max(0.0)
    } else {
        m.cy + t - r.max(t)
    };
    push_rect(&mut out, bx, by, bx + t, by + t);
    out
}

fn diagonal(m: BoxMetrics, forward: bool, backward: bool) -> Vec<CellQuad> {
    let steps = (m.h as usize).max(1);
    let mut out = Vec::with_capacity(steps * (usize::from(forward) + usize::from(backward)));
    let thickness = m.light.max(1.0);
    for row in 0..steps {
        let y0 = row as f32;
        let y1 = (y0 + 1.0).min(m.h);
        let t0 = row as f32 / m.h;
        let t1 = (row + 1) as f32 / m.h;
        if forward {
            // Bottom-left (0, h) -> Top-right (w, 0)
            let x0 = ((1.0 - t1) * m.w)
                .floor()
                .clamp(0.0, (m.w - thickness).max(0.0));
            let x1 = ((1.0 - t0) * m.w).ceil().max(x0 + thickness).min(m.w);
            push_rect(&mut out, x0, y0, x1, y1);
        }
        if backward {
            // Top-left (0, 0) -> Bottom-right (w, h)
            let x0 = (t0 * m.w).floor().clamp(0.0, (m.w - thickness).max(0.0));
            let x1 = (t1 * m.w).ceil().max(x0 + thickness).min(m.w);
            push_rect(&mut out, x0, y0, x1, y1);
        }
    }
    out
}

fn arms_quads(
    m: BoxMetrics,
    left: Weight,
    right: Weight,
    up: Weight,
    down: Weight,
) -> Vec<CellQuad> {
    let mut out = Vec::with_capacity(8);
    let max_v = match (up, down) {
        (Weight::Double, _) | (_, Weight::Double) => Weight::Double,
        (Weight::Heavy, _) | (_, Weight::Heavy) => Weight::Heavy,
        (Weight::Light, _) | (_, Weight::Light) => Weight::Light,
        _ => Weight::None,
    };
    let max_h = match (left, right) {
        (Weight::Double, _) | (_, Weight::Double) => Weight::Double,
        (Weight::Heavy, _) | (_, Weight::Heavy) => Weight::Heavy,
        (Weight::Light, _) | (_, Weight::Light) => Weight::Light,
        _ => Weight::None,
    };

    let (vx0, vx1) = if max_v == Weight::None {
        (m.cx, m.cx + m.light)
    } else {
        m.v_span(max_v)
    };
    let (hy0, hy1) = if max_h == Weight::None {
        (m.cy, m.cy + m.light)
    } else {
        m.h_span(max_h)
    };

    // Horizontal arms
    match left {
        Weight::None => {}
        Weight::Light => {
            let end_x = if max_v == Weight::Double && right == Weight::None {
                m.dx0 + m.light
            } else {
                vx1
            };
            push_rect(&mut out, 0.0, m.cy, end_x, m.cy + m.light);
        }
        Weight::Heavy => {
            push_rect(&mut out, 0.0, m.hcy, vx1, m.hcy + m.heavy);
        }
        Weight::Double => {
            let top_end = if up == Weight::Double {
                m.dx0 + m.light
            } else if up == Weight::None
                && (right == Weight::Double || (right == Weight::None && down == Weight::Double))
            {
                m.dx1 + m.light
            } else {
                vx1
            };
            let bot_end = if down == Weight::Double {
                m.dx0 + m.light
            } else if down == Weight::None
                && (right == Weight::Double || (right == Weight::None && up == Weight::Double))
            {
                m.dx1 + m.light
            } else {
                vx1
            };
            push_rect(&mut out, 0.0, m.dy0, top_end, m.dy0 + m.light);
            push_rect(&mut out, 0.0, m.dy1, bot_end, m.dy1 + m.light);
        }
    }

    match right {
        Weight::None => {}
        Weight::Light => {
            let start_x = if max_v == Weight::Double && left == Weight::None {
                m.dx1
            } else {
                vx0
            };
            push_rect(&mut out, start_x, m.cy, m.w, m.cy + m.light);
        }
        Weight::Heavy => {
            push_rect(&mut out, vx0, m.hcy, m.w, m.hcy + m.heavy);
        }
        Weight::Double => {
            let top_start = if up == Weight::Double {
                m.dx1
            } else if up == Weight::None
                && (left == Weight::Double || (left == Weight::None && down == Weight::Double))
            {
                m.dx0
            } else {
                vx0
            };
            let bot_start = if down == Weight::Double {
                m.dx1
            } else if down == Weight::None
                && (left == Weight::Double || (left == Weight::None && up == Weight::Double))
            {
                m.dx0
            } else {
                vx0
            };
            push_rect(&mut out, top_start, m.dy0, m.w, m.dy0 + m.light);
            push_rect(&mut out, bot_start, m.dy1, m.w, m.dy1 + m.light);
        }
    }

    // Vertical arms
    match up {
        Weight::None => {}
        Weight::Light => {
            let end_y = if max_h == Weight::Double && down == Weight::None {
                m.dy0 + m.light
            } else {
                hy1
            };
            push_rect(&mut out, m.cx, 0.0, m.cx + m.light, end_y);
        }
        Weight::Heavy => {
            push_rect(&mut out, m.hcx, 0.0, m.hcx + m.heavy, hy1);
        }
        Weight::Double => {
            let left_end = if left == Weight::Double {
                m.dy0 + m.light
            } else if left == Weight::None
                && (down == Weight::Double || (down == Weight::None && right == Weight::Double))
            {
                m.dy1 + m.light
            } else {
                hy1
            };
            let right_end = if right == Weight::Double {
                m.dy0 + m.light
            } else if right == Weight::None
                && (down == Weight::Double || (down == Weight::None && left == Weight::Double))
            {
                m.dy1 + m.light
            } else {
                hy1
            };
            push_rect(&mut out, m.dx0, 0.0, m.dx0 + m.light, left_end);
            push_rect(&mut out, m.dx1, 0.0, m.dx1 + m.light, right_end);
        }
    }

    match down {
        Weight::None => {}
        Weight::Light => {
            let start_y = if max_h == Weight::Double && up == Weight::None {
                m.dy1
            } else {
                hy0
            };
            push_rect(&mut out, m.cx, start_y, m.cx + m.light, m.h);
        }
        Weight::Heavy => {
            push_rect(&mut out, m.hcx, hy0, m.hcx + m.heavy, m.h);
        }
        Weight::Double => {
            let left_start = if left == Weight::Double {
                m.dy1
            } else if left == Weight::None
                && (up == Weight::Double || (up == Weight::None && right == Weight::Double))
            {
                m.dy0
            } else {
                hy0
            };
            let right_start = if right == Weight::Double {
                m.dy1
            } else if right == Weight::None
                && (up == Weight::Double || (up == Weight::None && left == Weight::Double))
            {
                m.dy0
            } else {
                hy0
            };
            push_rect(&mut out, m.dx0, left_start, m.dx0 + m.light, m.h);
            push_rect(&mut out, m.dx1, right_start, m.dx1 + m.light, m.h);
        }
    }

    out
}

/// Maps standard Unicode Box Drawing characters to `(left, right, up, down)` arm weights.
fn arm_weights(ch: char) -> Option<(Weight, Weight, Weight, Weight)> {
    use Weight::{Double as D, Heavy as H, Light as L, None as N};
    let arms = match ch {
        // Straight light / heavy lines
        '\u{2500}' => (L, L, N, N), // ─
        '\u{2501}' => (H, H, N, N), // ━
        '\u{2502}' => (N, N, L, L), // │
        '\u{2503}' => (N, N, H, H), // ┃

        // Corners (light / heavy)
        '\u{250C}' => (N, L, N, L), // ┌
        '\u{250D}' => (N, H, N, L), // ┍
        '\u{250E}' => (N, L, N, H), // ┎
        '\u{250F}' => (N, H, N, H), // ┏
        '\u{2510}' => (L, N, N, L), // ┐
        '\u{2511}' => (H, N, N, L), // ┑
        '\u{2512}' => (L, N, N, H), // ┒
        '\u{2513}' => (H, N, N, H), // ┓
        '\u{2514}' => (N, L, L, N), // └
        '\u{2515}' => (N, H, L, N), // ┕
        '\u{2516}' => (N, L, H, N), // ┖
        '\u{2517}' => (N, H, H, N), // ┗
        '\u{2518}' => (L, N, L, N), // ┘
        '\u{2519}' => (H, N, L, N), // ┙
        '\u{251A}' => (L, N, H, N), // ┚
        '\u{251B}' => (H, N, H, N), // ┛

        // T-junctions right (├ .. ┣)
        '\u{251C}' => (N, L, L, L),
        '\u{251D}' => (N, H, L, L),
        '\u{251E}' => (N, L, H, L),
        '\u{251F}' => (N, L, L, H),
        '\u{2520}' => (N, L, H, H),
        '\u{2521}' => (N, H, H, L),
        '\u{2522}' => (N, H, L, H),
        '\u{2523}' => (N, H, H, H),

        // T-junctions left (┤ .. ┫)
        '\u{2524}' => (L, N, L, L),
        '\u{2525}' => (H, N, L, L),
        '\u{2526}' => (L, N, H, L),
        '\u{2527}' => (L, N, L, H),
        '\u{2528}' => (L, N, H, H),
        '\u{2529}' => (H, N, H, L),
        '\u{252A}' => (H, N, L, H),
        '\u{252B}' => (H, N, H, H),

        // T-junctions down (┬ .. ┳)
        '\u{252C}' => (L, L, N, L),
        '\u{252D}' => (H, L, N, L),
        '\u{252E}' => (L, H, N, L),
        '\u{252F}' => (H, H, N, L),
        '\u{2530}' => (L, L, N, H),
        '\u{2531}' => (H, L, N, H),
        '\u{2532}' => (L, H, N, H),
        '\u{2533}' => (H, H, N, H),

        // T-junctions up (┴ .. ┻)
        '\u{2534}' => (L, L, L, N),
        '\u{2535}' => (H, L, L, N),
        '\u{2536}' => (L, H, L, N),
        '\u{2537}' => (H, H, L, N),
        '\u{2538}' => (L, L, H, N),
        '\u{2539}' => (H, L, H, N),
        '\u{253A}' => (L, H, H, N),
        '\u{253B}' => (H, H, H, N),

        // Crosses (┼ .. ╋)
        '\u{253C}' => (L, L, L, L),
        '\u{253D}' => (H, L, L, L),
        '\u{253E}' => (L, H, L, L),
        '\u{253F}' => (H, H, L, L),
        '\u{2540}' => (L, L, H, L),
        '\u{2541}' => (L, L, L, H),
        '\u{2542}' => (L, L, H, H),
        '\u{2543}' => (H, L, H, L),
        '\u{2544}' => (L, H, H, L),
        '\u{2545}' => (H, L, L, H),
        '\u{2546}' => (L, H, L, H),
        '\u{2547}' => (H, H, H, L),
        '\u{2548}' => (H, H, L, H),
        '\u{2549}' => (H, L, H, H),
        '\u{254A}' => (L, H, H, H),
        '\u{254B}' => (H, H, H, H),

        // Double and mixed single/double lines
        '\u{2550}' => (D, D, N, N), // ═
        '\u{2551}' => (N, N, D, D), // ║
        '\u{2552}' => (N, D, N, L), // ╒
        '\u{2553}' => (N, L, N, D), // ╓
        '\u{2554}' => (N, D, N, D), // ╔
        '\u{2555}' => (D, N, N, L), // ╕
        '\u{2556}' => (L, N, N, D), // ╖
        '\u{2557}' => (D, N, N, D), // ╗
        '\u{2558}' => (N, D, L, N), // ╘
        '\u{2559}' => (N, L, D, N), // ╙
        '\u{255A}' => (N, D, D, N), // ╚
        '\u{255B}' => (D, N, L, N), // ╛
        '\u{255C}' => (L, N, D, N), // ╜
        '\u{255D}' => (D, N, D, N), // ╝
        '\u{255E}' => (N, D, L, L), // ╞
        '\u{255F}' => (N, L, D, D), // ╟
        '\u{2560}' => (N, D, D, D), // ╠
        '\u{2561}' => (D, N, L, L), // ╡
        '\u{2562}' => (L, N, D, D), // ╢
        '\u{2563}' => (D, N, D, D), // ╣
        '\u{2564}' => (D, D, N, L), // ╤
        '\u{2565}' => (L, L, N, D), // ╥
        '\u{2566}' => (D, D, N, D), // ╦
        '\u{2567}' => (D, D, L, N), // ╧
        '\u{2568}' => (L, L, D, N), // ╨
        '\u{2569}' => (D, D, D, N), // ╩
        '\u{256A}' => (D, D, L, L), // ╪
        '\u{256B}' => (L, L, D, D), // ╫
        '\u{256C}' => (D, D, D, D), // ╬

        // Half segments & weight transitions (╴ .. ╿)
        '\u{2574}' => (L, N, N, N), // ╴
        '\u{2575}' => (N, N, L, N), // ╵
        '\u{2576}' => (N, L, N, N), // ╶
        '\u{2577}' => (N, N, N, L), // ╷
        '\u{2578}' => (H, N, N, N), // ╸
        '\u{2579}' => (N, N, H, N), // ╹
        '\u{257A}' => (N, H, N, N), // ╺
        '\u{257B}' => (N, N, N, H), // ╻
        '\u{257C}' => (L, H, N, N), // ╼
        '\u{257D}' => (N, N, L, H), // ╽
        '\u{257E}' => (H, L, N, N), // ╾
        '\u{257F}' => (N, N, H, L), // ╿
        _ => return Option::None,
    };
    Some(arms)
}

/// Overlay scrollbar thumb geometry inside a vertical track of height `track_height`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarGeometry {
    pub thumb_top: f32,
    pub thumb_height: f32,
}

const MIN_SCROLLBAR_THUMB_HEIGHT: f32 = 24.0;

/// Computes overlay scrollbar thumb geometry, returning `None` when there is no scrollback history
/// or the track is too short.
///
/// `display_offset` is `0` at the bottom (live output) and `history_size` at the top.
pub fn scrollbar_geometry(
    track_height: f32,
    screen_rows: usize,
    history_size: usize,
    display_offset: usize,
) -> Option<ScrollbarGeometry> {
    if history_size == 0 || screen_rows == 0 || !track_height.is_finite() || track_height < 8.0 {
        return None;
    }
    let total_rows = screen_rows.saturating_add(history_size);
    let thumb_height = (track_height * screen_rows as f32 / total_rows as f32)
        .clamp(MIN_SCROLLBAR_THUMB_HEIGHT.min(track_height), track_height)
        .round();
    let scrollable = (track_height - thumb_height).max(0.0);
    let clamped_offset = display_offset.min(history_size);
    let fraction_from_top = 1.0 - (clamped_offset as f32 / history_size as f32);
    let thumb_top = (scrollable * fraction_from_top)
        .clamp(0.0, scrollable)
        .round();
    Some(ScrollbarGeometry {
        thumb_top,
        thumb_height,
    })
}

/// Converts a dragged thumb top position back into a terminal `display_offset` (`0..=history_size`).
pub fn scrollbar_offset_for_thumb_top(
    thumb_top: f32,
    track_height: f32,
    thumb_height: f32,
    history_size: usize,
) -> usize {
    if history_size == 0 || !thumb_top.is_finite() || !track_height.is_finite() {
        return 0;
    }
    let scrollable = (track_height - thumb_height).max(0.0);
    if scrollable <= f32::EPSILON {
        return 0;
    }
    let fraction_from_top = (thumb_top / scrollable).clamp(0.0, 1.0);
    ((1.0 - fraction_from_top) * history_size as f32)
        .round()
        .clamp(0.0, history_size as f32) as usize
}

/// Accumulates fractional wheel and trackpad scroll deltas cleanly across events,
/// resetting remainder immediately when scroll direction reverses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollAccumulator {
    remainder: f32,
}

impl ScrollAccumulator {
    /// Accumulate a fractional line delta (e.g. mouse wheel ticks or precision touchpad lines).
    pub fn push_lines(&mut self, delta_lines: f32) -> i32 {
        if !delta_lines.is_finite() || delta_lines == 0.0 {
            return 0;
        }
        if (self.remainder > 0.0 && delta_lines < 0.0)
            || (self.remainder < 0.0 && delta_lines > 0.0)
        {
            self.remainder = 0.0;
        }
        let total = self.remainder + delta_lines;
        let whole = total.trunc() as i32;
        self.remainder = total - whole as f32;
        whole
    }

    /// Accumulate a pixel delta given the current terminal cell height.
    pub fn push_pixels(&mut self, delta_pixels: f32, line_height: f32) -> i32 {
        if !line_height.is_finite() || line_height <= 0.0 {
            return 0;
        }
        self.push_lines(delta_pixels / line_height)
    }

    pub fn reset(&mut self) {
        self.remainder = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_ansi16_palettes_have_legible_contrast() {
        let dark_bg = Rgb8::from_hex(0x0b0d11);
        let light_bg = Rgb8::from_hex(0xffffff);

        // Key historically hard-to-read colors: blue (4), bright black/comments (8), green (2), cyan (6)
        for index in [2usize, 4, 6, 8] {
            let dark_fg = resolve_indexed_rgb(index, true);
            assert!(
                dark_fg.contrast_ratio(dark_bg) >= 4.5,
                "dark ANSI {index} (#{:06x}) contrast {:.2} < 4.5",
                dark_fg.to_hex(),
                dark_fg.contrast_ratio(dark_bg)
            );

            let light_fg = resolve_indexed_rgb(index, false);
            assert!(
                light_fg.contrast_ratio(light_bg) >= 4.5,
                "light ANSI {index} (#{:06x}) contrast {:.2} < 4.5",
                light_fg.to_hex(),
                light_fg.contrast_ratio(light_bg)
            );
        }

        // Verify xterm 256-color cube and grayscale endpoints
        assert_eq!(resolve_indexed_rgb(16, true), Rgb8::new(0, 0, 0));
        assert_eq!(resolve_indexed_rgb(196, true), Rgb8::new(255, 0, 0));
        assert_eq!(resolve_indexed_rgb(231, false), Rgb8::new(255, 255, 255));
        assert_eq!(resolve_indexed_rgb(232, true), Rgb8::new(8, 8, 8));
        assert_eq!(resolve_indexed_rgb(255, true), Rgb8::new(238, 238, 238));
    }

    #[test]
    fn dim_inverse_and_hidden_color_math() {
        let fg = Rgb8::from_hex(0xe6eaf2);
        let bg = Rgb8::from_hex(0x0b0d11);

        // Plain cell stays unchanged
        assert_eq!(resolve_cell_colors(fg, bg, false, false, false), (fg, bg));

        // INVERSE swaps fg and bg
        assert_eq!(resolve_cell_colors(fg, bg, true, false, false), (bg, fg));

        // DIM moves fg toward bg while remaining readable
        let (dim_fg, dim_bg) = resolve_cell_colors(fg, bg, false, true, false);
        assert_eq!(dim_bg, bg);
        assert!(dim_fg.r < fg.r && dim_fg.r > bg.r);
        assert!(dim_fg.contrast_ratio(bg) >= 4.5);

        // INVERSE + DIM swaps first, then dims the new foreground toward the new background
        let (inv_dim_fg, inv_dim_bg) = resolve_cell_colors(fg, bg, true, true, false);
        assert_eq!(inv_dim_bg, fg);
        assert!(inv_dim_fg.r > bg.r && inv_dim_fg.r < fg.r);

        // HIDDEN matches the resolved background
        let (hid_fg, hid_bg) = resolve_cell_colors(fg, bg, false, false, true);
        assert_eq!(hid_fg, hid_bg);
        let (inv_hid_fg, inv_hid_bg) = resolve_cell_colors(fg, bg, true, false, true);
        assert_eq!(inv_hid_fg, fg);
        assert_eq!(inv_hid_bg, fg);
    }

    #[test]
    fn wide_cell_span_calculation_handles_normal_wide_spacer_and_edge() {
        assert_eq!(cell_span_cols(0, 80, false, false), 1);
        assert_eq!(cell_span_cols(10, 80, true, false), 2);
        assert_eq!(cell_span_cols(11, 80, false, true), 0);
        // Rightmost column clamps wide char to 1 column instead of overflowing grid
        assert_eq!(cell_span_cols(79, 80, true, false), 1);
        // Out-of-bounds cell yields 0
        assert_eq!(cell_span_cols(80, 80, false, false), 0);
    }

    #[test]
    fn box_drawing_and_block_elements_cover_full_range_and_snap_to_pixels() {
        assert!(cell_quads('A', 8.4, 17.6).is_none());
        assert!(cell_quads('漢', 8.4, 17.6).is_none());

        for code in 0x2500u32..=0x259Fu32 {
            let ch = char::from_u32(code).expect("valid Unicode scalar");
            let quads = cell_quads(ch, 8.4, 17.6).expect("geometric char handled");
            assert!(!quads.is_empty(), "missing quads for U+{code:04X} ({ch})");
            for q in quads {
                assert_eq!(q.x, q.x.round(), "un-snapped x for U+{code:04X}");
                assert_eq!(q.y, q.y.round(), "un-snapped y for U+{code:04X}");
                assert_eq!(q.width, q.width.round(), "un-snapped w for U+{code:04X}");
                assert_eq!(q.height, q.height.round(), "un-snapped h for U+{code:04X}");
                assert!(q.x >= 0.0 && q.y >= 0.0);
                assert!(q.width >= 1.0 && q.height >= 1.0);
                assert!(q.x + q.width <= 8.0, "overflow x for U+{code:04X}: {q:?}");
                assert!(q.y + q.height <= 18.0, "overflow y for U+{code:04X}: {q:?}");
                assert!(q.alpha > 0.0 && q.alpha <= 1.0);
            }
        }

        // Seamless edge-to-edge verification for ─, │, █, and shades ░▒▓
        let horiz = cell_quads('─', 8.0, 18.0).unwrap();
        assert_eq!(horiz.iter().map(|q| q.x).fold(f32::INFINITY, f32::min), 0.0);
        assert_eq!(horiz.iter().map(|q| q.x + q.width).fold(0.0, f32::max), 8.0);

        let vert = cell_quads('│', 8.0, 18.0).unwrap();
        assert_eq!(vert.iter().map(|q| q.y).fold(f32::INFINITY, f32::min), 0.0);
        assert_eq!(
            vert.iter().map(|q| q.y + q.height).fold(0.0, f32::max),
            18.0
        );

        let full = cell_quads('█', 8.0, 18.0).unwrap();
        assert_eq!(full, vec![CellQuad::solid(0.0, 0.0, 8.0, 18.0)]);

        let light_shade = cell_quads('░', 8.0, 18.0).unwrap();
        let med_shade = cell_quads('▒', 8.0, 18.0).unwrap();
        let dark_shade = cell_quads('▓', 8.0, 18.0).unwrap();
        assert!(light_shade[0].alpha < med_shade[0].alpha);
        assert!(med_shade[0].alpha < dark_shade[0].alpha);
    }

    #[test]
    fn scrollbar_geometry_and_thumb_drag_round_trip() {
        assert!(scrollbar_geometry(400.0, 24, 0, 0).is_none());

        // At bottom (display_offset == 0): thumb rests at bottom of track
        let bottom = scrollbar_geometry(400.0, 24, 176, 0).unwrap();
        assert_eq!(bottom.thumb_height, 48.0);
        assert_eq!(bottom.thumb_top, 352.0);
        assert_eq!(
            scrollbar_offset_for_thumb_top(bottom.thumb_top, 400.0, bottom.thumb_height, 176),
            0
        );

        // At top (display_offset == history_size): thumb rests at top of track
        let top = scrollbar_geometry(400.0, 24, 176, 176).unwrap();
        assert_eq!(top.thumb_top, 0.0);
        assert_eq!(
            scrollbar_offset_for_thumb_top(top.thumb_top, 400.0, top.thumb_height, 176),
            176
        );

        // Huge history enforces minimum usable thumb height
        let huge = scrollbar_geometry(400.0, 24, 50_000, 25_000).unwrap();
        assert_eq!(huge.thumb_height, MIN_SCROLLBAR_THUMB_HEIGHT);
        let round_trip =
            scrollbar_offset_for_thumb_top(huge.thumb_top, 400.0, huge.thumb_height, 50_000);
        assert!((round_trip as i64 - 25_000).abs() <= 200);
    }

    #[test]
    fn scroll_accumulator_smoothly_accumulates_fractions_and_resets_on_reversal() {
        let mut acc = ScrollAccumulator::default();
        assert_eq!(acc.push_pixels(6.0, 18.0), 0);
        assert_eq!(acc.push_pixels(6.0, 18.0), 0);
        assert_eq!(acc.push_pixels(6.0, 18.0), 1);

        // Fractional line ticks accumulate smoothly without jumping
        assert_eq!(acc.push_lines(0.4), 0);
        assert_eq!(acc.push_lines(0.4), 0);
        assert_eq!(acc.push_lines(0.4), 1);

        // Reversing direction clears stale remainder immediately
        assert_eq!(acc.push_lines(-0.6), 0);
        assert_eq!(acc.push_lines(-0.5), -1);
    }
}
