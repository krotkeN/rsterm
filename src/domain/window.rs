use serde::{Deserialize, Serialize};

pub const DEFAULT_WINDOW_WIDTH: f32 = 1440.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 900.0;
pub const MIN_WINDOW_WIDTH: f32 = 960.0;
pub const MIN_WINDOW_HEIGHT: f32 = 640.0;

pub const DEFAULT_TERMINAL_FONT_SIZE: f32 = 12.0;
pub const MIN_TERMINAL_FONT_SIZE: f32 = 9.0;
pub const MAX_TERMINAL_FONT_SIZE: f32 = 24.0;
pub const TERMINAL_FONT_ZOOM_STEP: f32 = 1.0;

pub fn clamp_terminal_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return DEFAULT_TERMINAL_FONT_SIZE;
    }
    size.clamp(MIN_TERMINAL_FONT_SIZE, MAX_TERMINAL_FONT_SIZE)
        .round()
}

const MIN_VISIBLE_OVERLAP_X: f32 = 100.0;
const MIN_VISIBLE_OVERLAP_Y: f32 = 60.0;
const MAX_REASONABLE_EXTENT: f32 = 16384.0;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum WindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn is_finite(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn overlap(self, other: Rect) -> (f32, f32) {
        let width = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let height = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        (width, height)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct WindowState {
    pub mode: WindowMode,
    pub bounds: Rect,
}

impl WindowState {
    pub fn is_valid(self) -> bool {
        self.bounds.is_finite()
            && self.bounds.width >= 320.0
            && self.bounds.height >= 240.0
            && self.bounds.width <= MAX_REASONABLE_EXTENT
            && self.bounds.height <= MAX_REASONABLE_EXTENT
    }
}

pub fn default_window_bounds(primary_visible: Option<Rect>) -> Rect {
    let Some(display) =
        primary_visible.filter(|rect| rect.is_finite() && rect.width > 0.0 && rect.height > 0.0)
    else {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
        };
    };
    let width = DEFAULT_WINDOW_WIDTH.min(display.width * 0.90).round();
    let height = DEFAULT_WINDOW_HEIGHT.min(display.height * 0.90).round();
    let x = display.x + ((display.width - width) * 0.5).max(0.0).round();
    let y = display.y + ((display.height - height) * 0.5).max(0.0).round();
    Rect {
        x,
        y,
        width,
        height,
    }
}

pub fn resolve_window_state(
    saved: Option<WindowState>,
    displays: &[Rect],
    primary_visible: Option<Rect>,
) -> WindowState {
    let fallback_display = primary_visible.or_else(|| displays.first().copied());
    if let Some(state) = saved.filter(|state| state.is_valid()) {
        let best_display = displays
            .iter()
            .copied()
            .filter(|display| display.is_finite() && display.width > 0.0 && display.height > 0.0)
            .filter_map(|display| {
                let (ow, oh) = state.bounds.overlap(display);
                (ow >= MIN_VISIBLE_OVERLAP_X && oh >= MIN_VISIBLE_OVERLAP_Y)
                    .then_some((display, ow * oh))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(display, _)| display);

        if let Some(display) = best_display {
            let min_w = MIN_WINDOW_WIDTH.min(display.width);
            let min_h = MIN_WINDOW_HEIGHT.min(display.height);
            if state.bounds.width >= min_w && state.bounds.height >= min_h {
                return state;
            }
        }
    }
    WindowState {
        mode: WindowMode::Windowed,
        bounds: default_window_bounds(fallback_display),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bounds_center_and_clamp_to_90_percent_on_smaller_or_hidpi_displays() {
        let full_hd = Rect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1040.0,
        };
        assert_eq!(
            default_window_bounds(Some(full_hd)),
            Rect {
                x: 240.0,
                y: 70.0,
                width: 1440.0,
                height: 900.0,
            }
        );

        let laptop = Rect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 720.0,
        };
        let bounds = default_window_bounds(Some(laptop));
        assert_eq!(bounds.width, 1152.0);
        assert_eq!(bounds.height, 648.0);
        assert_eq!(bounds.x, 64.0);
        assert_eq!(bounds.y, 36.0);

        let hidpi_offset = Rect {
            x: 100.0,
            y: 40.0,
            width: 1706.0,
            height: 920.0,
        };
        let bounds = default_window_bounds(Some(hidpi_offset));
        assert_eq!(bounds.width, 1440.0);
        assert_eq!(bounds.height, 828.0);
        assert_eq!(bounds.x, 233.0);
        assert_eq!(bounds.y, 86.0);
    }

    #[test]
    fn resolve_keeps_valid_on_screen_state_and_falls_back_when_monitor_disconnects_or_tiny() {
        let primary = Rect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1040.0,
        };
        let secondary = Rect {
            x: 1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let on_secondary = WindowState {
            mode: WindowMode::Maximized,
            bounds: Rect {
                x: 2100.0,
                y: 80.0,
                width: 1200.0,
                height: 800.0,
            },
        };
        assert_eq!(
            resolve_window_state(Some(on_secondary), &[primary, secondary], Some(primary)),
            on_secondary
        );

        // Secondary monitor unplugged -> falls back to centered default on primary.
        let fallback = resolve_window_state(Some(on_secondary), &[primary], Some(primary));
        assert_eq!(fallback.mode, WindowMode::Windowed);
        assert_eq!(fallback.bounds, default_window_bounds(Some(primary)));

        // Tiny / invalid saved bounds -> falls back cleanly.
        let tiny = WindowState {
            mode: WindowMode::Windowed,
            bounds: Rect {
                x: 50.0,
                y: 50.0,
                width: 400.0,
                height: 300.0,
            },
        };
        assert_eq!(
            resolve_window_state(Some(tiny), &[primary], Some(primary)),
            fallback
        );

        let nan = WindowState {
            mode: WindowMode::Windowed,
            bounds: Rect {
                x: f32::NAN,
                y: 0.0,
                width: 1200.0,
                height: 800.0,
            },
        };
        assert_eq!(
            resolve_window_state(Some(nan), &[primary], Some(primary)),
            fallback
        );
    }

    #[test]
    fn clamps_terminal_font_size_to_safe_bounds() {
        assert_eq!(clamp_terminal_font_size(5.0), MIN_TERMINAL_FONT_SIZE);
        assert_eq!(clamp_terminal_font_size(40.0), MAX_TERMINAL_FONT_SIZE);
        assert_eq!(clamp_terminal_font_size(14.4), 14.0);
        assert_eq!(
            clamp_terminal_font_size(f32::NAN),
            DEFAULT_TERMINAL_FONT_SIZE
        );
        assert_eq!(
            clamp_terminal_font_size(f32::INFINITY),
            DEFAULT_TERMINAL_FONT_SIZE
        );
    }
}
