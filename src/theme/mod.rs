pub mod tokens;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, px, rgb};

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";

pub fn apply(mode: ThemeMode, cx: &mut App) {
    let colors = match mode {
        ThemeMode::Dark => tokens::DARK,
        ThemeMode::Light => tokens::LIGHT,
    };

    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.background = rgb(colors.bg_window).into();
        theme.sidebar = rgb(colors.bg_sidebar).into();
        theme.group_box = rgb(colors.bg_surface).into();
        theme.popover = rgb(colors.bg_elevated).into();

        theme.border = rgb(colors.border_subtle).into();
        theme.sidebar_border = theme.border;
        theme.input = theme.border;
        theme.ring = rgb(colors.border_focus).into();

        theme.foreground = rgb(colors.text_primary).into();
        theme.group_box_foreground = theme.foreground;
        theme.popover_foreground = theme.foreground;
        theme.sidebar_foreground = theme.foreground;
        theme.secondary_foreground = rgb(colors.text_secondary).into();
        theme.muted_foreground = rgb(colors.text_muted).into();

        theme.primary = rgb(colors.accent_primary).into();
        theme.primary_foreground = theme.background;
        theme.link = theme.primary;
        theme.success = rgb(colors.status_connected).into();
        theme.warning = rgb(colors.status_warning).into();
        theme.danger = rgb(colors.status_error).into();

        // GPUI Kit exposes medium and large radii and derives its small tier.
        theme.radius = tokens::RADIUS_MD;
        theme.radius_lg = tokens::RADIUS_LG;
        theme.font_family = UI_FONT.into();
        theme.mono_font_family = MONO_FONT.into();
        theme.font_size = px(12.0);
    });
}
