pub mod metrics;
pub mod tokens;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, px, rgb};
use rsterm::domain::{
    settings::{
        AppSettings, DEFAULT_TERMINAL_FONT_FAMILY, DEFAULT_UI_FONT_FAMILY, resolve_font_family,
    },
    theme::{ThemeAppearance, ThemeDefinition},
};

pub const UI_FONT: &str = DEFAULT_UI_FONT_FAMILY;
pub const MONO_FONT: &str = DEFAULT_TERMINAL_FONT_FAMILY;

pub fn apply_settings(settings: &AppSettings, installed_fonts: &[String], cx: &mut App) {
    let resolved = settings.resolved_ui_theme();
    let ui_font = resolve_font_family(&settings.ui_font_family, installed_fonts, UI_FONT);
    let mono_font = resolve_font_family(&settings.terminal_font_family, installed_fonts, MONO_FONT);
    apply_definition(&resolved, &ui_font, &mono_font, settings.ui_font_size, cx);
}

pub fn apply_definition(
    definition: &ThemeDefinition,
    ui_font: &str,
    mono_font: &str,
    ui_font_size: f32,
    cx: &mut App,
) {
    let mode = match definition.appearance {
        ThemeAppearance::Dark => ThemeMode::Dark,
        ThemeAppearance::Light => ThemeMode::Light,
    };
    let colors = definition.chrome;
    let ui_font = ui_font.to_owned();
    let mono_font = mono_font.to_owned();

    Theme::change(mode, None, cx);
    let tab_fg = if is_dark_rgb(colors.bg_terminal) {
        if is_dark_rgb(colors.text_primary) {
            tokens::DARK.text_primary
        } else {
            colors.text_primary
        }
    } else if is_dark_rgb(colors.text_primary) {
        colors.text_primary
    } else {
        tokens::LIGHT.text_primary
    };
    Theme::update(cx, |theme| {
        theme.background = rgb(colors.bg_window).into();
        theme.sidebar = rgb(colors.bg_sidebar).into();
        theme.group_box = rgb(colors.bg_surface).into();
        theme.popover = rgb(colors.bg_elevated).into();
        theme.tab_active = rgb(colors.bg_terminal).into();
        theme.tab_active_foreground = rgb(tab_fg).into();

        theme.border = rgb(colors.border_subtle).into();
        theme.window_border = theme.border;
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
        theme.font_family = ui_font.into();
        theme.mono_font_family = mono_font.into();
        theme.font_size = px(ui_font_size);
    });
}

fn is_dark_rgb(hex: u32) -> bool {
    let r = ((hex >> 16) & 0xff) as f32;
    let g = ((hex >> 8) & 0xff) as f32;
    let b = (hex & 0xff) as f32;
    (0.2126 * r + 0.7152 * g + 0.0722 * b) < 128.0
}
