//! Figma Theme and Metrics variables from `WorkspaceMain` (5:2).

use gpui_kit::{Pixels, px};

pub struct Colors {
    pub bg_window: u32,
    pub bg_sidebar: u32,
    pub bg_surface: u32,
    pub bg_elevated: u32,
    pub bg_terminal: u32,
    pub border_subtle: u32,
    pub border_focus: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent_primary: u32,
    pub status_connected: u32,
    pub status_warning: u32,
    pub status_error: u32,
}

pub const DARK: Colors = Colors {
    bg_window: 0x0e1014,
    bg_sidebar: 0x13161c,
    bg_surface: 0x171b22,
    bg_elevated: 0x1f242e,
    bg_terminal: 0x0b0d11,
    border_subtle: 0x242a35,
    border_focus: 0x5e9bff,
    text_primary: 0xe6eaf2,
    text_secondary: 0x8e98a8,
    text_muted: 0x5b6475,
    accent_primary: 0x5e9bff,
    status_connected: 0x34d399,
    status_warning: 0xfbbf24,
    status_error: 0xf87171,
};

pub const LIGHT: Colors = Colors {
    bg_window: 0xf6f7f9,
    bg_sidebar: 0xeceef2,
    bg_surface: 0xffffff,
    bg_elevated: 0xf1f3f7,
    bg_terminal: 0x0e1014,
    border_subtle: 0xdde1e9,
    border_focus: 0x2563eb,
    text_primary: 0x111827,
    text_secondary: 0x4b5563,
    text_muted: 0x9ca3af,
    accent_primary: 0x2563eb,
    status_connected: 0x34d399,
    status_warning: 0xfbbf24,
    status_error: 0xf87171,
};

pub const SPACE_XS: Pixels = px(4.0);
pub const SPACE_SM: Pixels = px(8.0);
pub const SPACE_MD: Pixels = px(12.0);
pub const SPACE_LG: Pixels = px(16.0);
pub const RADIUS_SM: Pixels = px(4.0);
pub const RADIUS_MD: Pixels = px(6.0);
pub const RADIUS_LG: Pixels = px(8.0);
