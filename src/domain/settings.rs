use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::domain::{
    theme::{
        DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID, MAX_CUSTOM_THEMES, ThemeAppearance,
        ThemeDefinition, resolve_terminal_theme, resolve_theme,
    },
    window::{DEFAULT_TERMINAL_FONT_SIZE, clamp_terminal_font_size},
};

pub const APP_SETTINGS_VERSION: u32 = 1;
pub const EXPORTED_SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const MAX_EXPORTED_SETTINGS_BYTES: usize = 256 * 1024;
pub const DEFAULT_UI_FONT_FAMILY: &str = "Inter";
pub const DEFAULT_TERMINAL_FONT_FAMILY: &str = "JetBrains Mono";
pub const DEFAULT_UI_FONT_SIZE: f32 = 12.0;
pub const MIN_UI_FONT_SIZE: f32 = 11.0;
pub const MAX_UI_FONT_SIZE: f32 = 15.0;
pub const DEFAULT_TERMINAL_LINE_HEIGHT: f32 = 1.25;
pub const MIN_TERMINAL_LINE_HEIGHT: f32 = 1.0;
pub const MAX_TERMINAL_LINE_HEIGHT: f32 = 1.6;
pub const MIN_SCROLLBACK_LINES: usize = 1_000;
pub const MAX_SCROLLBACK_LINES: usize = 100_000;
pub const DEFAULT_SCROLLBACK_LINES: usize = 10_000;
pub const DEFAULT_KEEPALIVE_SECONDS: u64 = 30;
pub const MAX_KEEPALIVE_SECONDS: u64 = 3_600;
pub const DEFAULT_SSH_PORT: u16 = 22;
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 240.0;
pub const MIN_SIDEBAR_WIDTH: f32 = 180.0;
pub const MAX_SIDEBAR_WIDTH: f32 = 420.0;
pub const DEFAULT_SFTP_PANE_SIZE: f32 = 380.0;
pub const DEFAULT_SFTP_BOTTOM_HEIGHT: f32 = 280.0;
pub const MIN_SFTP_PANE_SIZE: f32 = 240.0;
pub const MAX_SFTP_PANE_SIZE: f32 = 960.0;
pub const MIN_TERMINAL_PANE_MAIN_SIZE: f32 = 240.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppThemePreference {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalColorScheme {
    #[default]
    FollowAppTheme,
    RstermDark,
    RstermLight,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalCursorStyle {
    #[default]
    Block,
    Beam,
    Underline,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CtrlDBehavior {
    #[default]
    SplitPaneHorizontal,
    SendShellEof,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CtrlDAction {
    SplitPaneHorizontal,
    SendShellEof,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Osc52Mode {
    #[default]
    Disabled,
    AllowWrite,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SftpDockSide {
    #[default]
    Right,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSection {
    #[default]
    Hosts,
    Keychain,
    Snippets,
    Forwards,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolbarVisibility {
    pub show_quick_connect: bool,
    pub show_split_buttons: bool,
    pub show_sftp_toggle: bool,
    pub show_snippets_button: bool,
    pub show_theme_toggle: bool,
    pub show_status_tunnels_pill: bool,
}

impl Default for ToolbarVisibility {
    fn default() -> Self {
        Self {
            show_quick_connect: true,
            show_split_buttons: true,
            show_sftp_toggle: true,
            show_snippets_button: true,
            show_theme_toggle: true,
            show_status_tunnels_pill: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarModules {
    pub show_keychain: bool,
    pub show_snippets: bool,
    pub show_forwards: bool,
}

impl Default for SidebarModules {
    fn default() -> Self {
        Self {
            show_keychain: true,
            show_snippets: true,
            show_forwards: true,
        }
    }
}

impl SidebarModules {
    pub fn allows(&self, section: SidebarSection) -> bool {
        match section {
            SidebarSection::Hosts => true,
            SidebarSection::Keychain => self.show_keychain,
            SidebarSection::Snippets => self.show_snippets,
            SidebarSection::Forwards => self.show_forwards,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceLayoutSettings {
    pub show_status_bar: bool,
    pub show_pane_header: bool,
    pub sftp_dock: SftpDockSide,
    pub active_sidebar_view: SidebarSection,
    pub toolbar: ToolbarVisibility,
    pub sidebar_modules: SidebarModules,
}

impl Default for WorkspaceLayoutSettings {
    fn default() -> Self {
        Self {
            show_status_bar: true,
            show_pane_header: true,
            sftp_dock: SftpDockSide::Right,
            active_sidebar_view: SidebarSection::Hosts,
            toolbar: ToolbarVisibility::default(),
            sidebar_modules: SidebarModules::default(),
        }
    }
}

impl WorkspaceLayoutSettings {
    pub fn normalized(mut self) -> Self {
        if !self.sidebar_modules.allows(self.active_sidebar_view) {
            self.active_sidebar_view = SidebarSection::Hosts;
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub version: u32,
    // Appearance & Themes
    pub theme: AppThemePreference,
    pub terminal_color_scheme: TerminalColorScheme,
    #[serde(default)]
    pub ui_theme_id: String,
    #[serde(default)]
    pub terminal_theme_id: Option<String>,
    #[serde(default)]
    pub custom_themes: Vec<ThemeDefinition>,
    pub ui_font_family: String,
    pub ui_font_size: f32,
    // Terminal
    pub terminal_font_family: String,
    pub font_size: f32,
    pub terminal_line_height: f32,
    pub terminal_ligatures: bool,
    pub cursor_style: TerminalCursorStyle,
    pub cursor_blink: bool,
    pub scrollback_lines: usize,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    // Keyboard
    pub ctrl_d_behavior: CtrlDBehavior,
    // SSH & SFTP
    pub keepalive_seconds: u64,
    pub default_ssh_port: u16,
    pub sftp_show_hidden: bool,
    pub confirm_close_active_tab: bool,
    // Integrations
    pub osc52_clipboard: Osc52Mode,
    pub osc7_follow_sftp: bool,
    pub visual_bell: bool,
    pub audible_bell: bool,
    // Layout & Modular Workspace
    pub sidebar_width: f32,
    pub sidebar_open: bool,
    pub sftp_pane_size: f32,
    pub sftp_open: bool,
    pub workspace: WorkspaceLayoutSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: APP_SETTINGS_VERSION,
            theme: AppThemePreference::Dark,
            terminal_color_scheme: TerminalColorScheme::FollowAppTheme,
            ui_theme_id: String::new(),
            terminal_theme_id: None,
            custom_themes: Vec::new(),
            ui_font_family: DEFAULT_UI_FONT_FAMILY.into(),
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            terminal_font_family: DEFAULT_TERMINAL_FONT_FAMILY.into(),
            font_size: DEFAULT_TERMINAL_FONT_SIZE,
            terminal_line_height: DEFAULT_TERMINAL_LINE_HEIGHT,
            terminal_ligatures: true,
            cursor_style: TerminalCursorStyle::Block,
            cursor_blink: false,
            scrollback_lines: DEFAULT_SCROLLBACK_LINES,
            copy_on_select: false,
            right_click_paste: true,
            ctrl_d_behavior: CtrlDBehavior::SplitPaneHorizontal,
            keepalive_seconds: DEFAULT_KEEPALIVE_SECONDS,
            default_ssh_port: DEFAULT_SSH_PORT,
            sftp_show_hidden: false,
            confirm_close_active_tab: false,
            osc52_clipboard: Osc52Mode::Disabled,
            osc7_follow_sftp: true,
            visual_bell: true,
            audible_bell: false,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_open: true,
            sftp_pane_size: DEFAULT_SFTP_PANE_SIZE,
            sftp_open: true,
            workspace: WorkspaceLayoutSettings::default(),
        }
    }
}

impl AppSettings {
    pub fn normalized(mut self) -> Self {
        self.version = APP_SETTINGS_VERSION;
        self.custom_themes = self
            .custom_themes
            .into_iter()
            .filter_map(ThemeDefinition::sanitized)
            .take(MAX_CUSTOM_THEMES)
            .collect();
        if self.ui_theme_id.trim().is_empty() {
            self.ui_theme_id = match self.theme {
                AppThemePreference::Dark => DEFAULT_DARK_THEME_ID.into(),
                AppThemePreference::Light => DEFAULT_LIGHT_THEME_ID.into(),
            };
        } else {
            let resolved = resolve_theme(&self.ui_theme_id, &self.custom_themes);
            self.ui_theme_id = resolved.id;
            self.theme = match resolved.appearance {
                ThemeAppearance::Dark => AppThemePreference::Dark,
                ThemeAppearance::Light => AppThemePreference::Light,
            };
        }
        if self.terminal_theme_id.is_none() {
            self.terminal_theme_id = match self.terminal_color_scheme {
                TerminalColorScheme::FollowAppTheme => None,
                TerminalColorScheme::RstermDark => Some(DEFAULT_DARK_THEME_ID.into()),
                TerminalColorScheme::RstermLight => Some(DEFAULT_LIGHT_THEME_ID.into()),
            };
        } else if let Some(id) = self.terminal_theme_id.as_deref() {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                self.terminal_theme_id = None;
                self.terminal_color_scheme = TerminalColorScheme::FollowAppTheme;
            } else {
                let resolved = resolve_theme(trimmed, &self.custom_themes);
                self.terminal_color_scheme = match resolved.id.as_str() {
                    DEFAULT_DARK_THEME_ID => TerminalColorScheme::RstermDark,
                    DEFAULT_LIGHT_THEME_ID => TerminalColorScheme::RstermLight,
                    _ => TerminalColorScheme::FollowAppTheme,
                };
                self.terminal_theme_id = Some(resolved.id);
            }
        }
        self.ui_font_family = sanitize_font_name(&self.ui_font_family, DEFAULT_UI_FONT_FAMILY);
        self.ui_font_size = clamp_ui_font_size(self.ui_font_size);
        self.terminal_font_family =
            sanitize_font_name(&self.terminal_font_family, DEFAULT_TERMINAL_FONT_FAMILY);
        self.font_size = clamp_terminal_font_size(self.font_size);
        self.terminal_line_height = clamp_terminal_line_height(self.terminal_line_height);
        self.scrollback_lines = clamp_scrollback_lines(self.scrollback_lines);
        self.keepalive_seconds = clamp_keepalive_seconds(self.keepalive_seconds);
        self.default_ssh_port = clamp_default_ssh_port(self.default_ssh_port);
        self.sidebar_width = clamp_sidebar_width(self.sidebar_width);
        self.sftp_pane_size = clamp_sftp_pane_size(self.sftp_pane_size, None);
        self.workspace = self.workspace.normalized();
        self
    }

    pub fn resolved_ui_theme(&self) -> ThemeDefinition {
        let id = if self.ui_theme_id.trim().is_empty() {
            match self.theme {
                AppThemePreference::Dark => DEFAULT_DARK_THEME_ID,
                AppThemePreference::Light => DEFAULT_LIGHT_THEME_ID,
            }
        } else {
            self.ui_theme_id.as_str()
        };
        resolve_theme(id, &self.custom_themes)
    }

    pub fn resolved_terminal_theme(&self, host_override: Option<&str>) -> ThemeDefinition {
        let ui_id = self.resolved_ui_theme().id;
        resolve_terminal_theme(
            &ui_id,
            self.terminal_theme_id.as_deref(),
            host_override,
            &self.custom_themes,
        )
    }

    pub fn upsert_custom_theme(&mut self, theme: ThemeDefinition) -> bool {
        let Some(clean) = theme.sanitized() else {
            return false;
        };
        if let Some(existing) = self
            .custom_themes
            .iter_mut()
            .find(|entry| entry.id == clean.id)
        {
            *existing = clean;
            return true;
        }
        if self.custom_themes.len() >= MAX_CUSTOM_THEMES {
            return false;
        }
        self.custom_themes.push(clean);
        true
    }

    pub fn remove_custom_theme(&mut self, id: &str) -> bool {
        let before = self.custom_themes.len();
        self.custom_themes
            .retain(|entry| !entry.id.eq_ignore_ascii_case(id));
        let removed = self.custom_themes.len() != before;
        if removed {
            if self.ui_theme_id.eq_ignore_ascii_case(id) {
                self.ui_theme_id = DEFAULT_DARK_THEME_ID.into();
            }
            if self
                .terminal_theme_id
                .as_deref()
                .is_some_and(|tid| tid.eq_ignore_ascii_case(id))
            {
                self.terminal_theme_id = None;
            }
        }
        removed
    }

    pub fn keepalive_duration(&self) -> Option<Duration> {
        let seconds = clamp_keepalive_seconds(self.keepalive_seconds);
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    pub fn ctrl_d_action(&self, is_macos: bool) -> CtrlDAction {
        route_ctrl_d(self.ctrl_d_behavior, is_macos)
    }

    pub fn terminal_uses_dark_palette(&self, app_is_dark: bool) -> bool {
        match self.terminal_color_scheme {
            TerminalColorScheme::FollowAppTheme => app_is_dark,
            TerminalColorScheme::RstermDark => true,
            TerminalColorScheme::RstermLight => false,
        }
    }
}

pub fn clamp_ui_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return DEFAULT_UI_FONT_SIZE;
    }
    (size * 2.0)
        .round()
        .clamp(MIN_UI_FONT_SIZE * 2.0, MAX_UI_FONT_SIZE * 2.0)
        / 2.0
}

pub fn clamp_terminal_line_height(multiplier: f32) -> f32 {
    if !multiplier.is_finite() {
        return DEFAULT_TERMINAL_LINE_HEIGHT;
    }
    (multiplier * 20.0).round().clamp(
        MIN_TERMINAL_LINE_HEIGHT * 20.0,
        MAX_TERMINAL_LINE_HEIGHT * 20.0,
    ) / 20.0
}

fn sanitize_font_name(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.chars().take(96).collect()
    }
}

/// Resolves a requested font family against installed system fonts + bundled defaults.
///
/// If the requested font is not installed on the current OS (e.g., settings exported on Windows
/// and imported on Linux), returns `bundled_default` cleanly without mutating the saved setting.
pub fn resolve_font_family(requested: &str, installed: &[String], bundled_default: &str) -> String {
    let trimmed = requested.trim();
    if trimmed.is_empty() {
        return bundled_default.to_owned();
    }
    if trimmed.eq_ignore_ascii_case(DEFAULT_UI_FONT_FAMILY) {
        return DEFAULT_UI_FONT_FAMILY.to_owned();
    }
    if trimmed.eq_ignore_ascii_case(DEFAULT_TERMINAL_FONT_FAMILY) {
        return DEFAULT_TERMINAL_FONT_FAMILY.to_owned();
    }
    if let Some(exact) = installed
        .iter()
        .find(|name| name.eq_ignore_ascii_case(trimmed))
    {
        return exact.clone();
    }
    bundled_default.to_owned()
}

pub fn clamp_scrollback_lines(lines: usize) -> usize {
    lines.clamp(MIN_SCROLLBACK_LINES, MAX_SCROLLBACK_LINES)
}

pub fn clamp_keepalive_seconds(seconds: u64) -> u64 {
    seconds.min(MAX_KEEPALIVE_SECONDS)
}

pub fn clamp_default_ssh_port(port: u16) -> u16 {
    if port == 0 { DEFAULT_SSH_PORT } else { port }
}

pub fn clamp_sidebar_width(width: f32) -> f32 {
    if !width.is_finite() {
        return DEFAULT_SIDEBAR_WIDTH;
    }
    width.round().clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
}

/// Clamps the SFTP pane size (`>= 240px`) and, when the parent container size is known,
/// ensures the terminal area keeps at least `MIN_TERMINAL_PANE_MAIN_SIZE` (`240px`).
pub fn clamp_sftp_pane_size(size: f32, container_size: Option<f32>) -> f32 {
    if !size.is_finite() {
        return DEFAULT_SFTP_PANE_SIZE;
    }
    let max_size = container_size
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|total| (total - MIN_TERMINAL_PANE_MAIN_SIZE).max(MIN_SFTP_PANE_SIZE))
        .unwrap_or(MAX_SFTP_PANE_SIZE)
        .min(MAX_SFTP_PANE_SIZE);
    size.round().clamp(MIN_SFTP_PANE_SIZE, max_size)
}

/// Route raw `Ctrl+D` inside a focused terminal.
///
/// On macOS, `Cmd+D` splits panes and `Ctrl+D` always sends shell EOF (`\x04`).
/// On Windows/Linux, `Ctrl+D` follows the user's `CtrlDBehavior` preference.
pub fn route_ctrl_d(behavior: CtrlDBehavior, is_macos: bool) -> CtrlDAction {
    if is_macos {
        return CtrlDAction::SendShellEof;
    }
    match behavior {
        CtrlDBehavior::SplitPaneHorizontal => CtrlDAction::SplitPaneHorizontal,
        CtrlDBehavior::SendShellEof => CtrlDAction::SendShellEof,
    }
}

/// Versioned, human-readable settings backup envelope containing ONLY non-secret preferences,
/// layout dimensions, and modular UI toggles. Never includes vault keys, passwords,
/// passphrases, private keys, or `known_hosts`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportedSettings {
    pub schema_version: u32,
    pub settings: AppSettings,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SettingsImportError {
    #[error("Settings file exceeds the 256 KiB safety limit.")]
    TooLarge,
    #[error("Invalid settings JSON: {0}")]
    MalformedJson(String),
    #[error(
        "Unsupported settings schema version {0} (supported: 1..={EXPORTED_SETTINGS_SCHEMA_VERSION})."
    )]
    UnsupportedSchema(u32),
}

pub fn export_settings_json(settings: &AppSettings) -> Result<String, serde_json::Error> {
    let envelope = ExportedSettings {
        schema_version: EXPORTED_SETTINGS_SCHEMA_VERSION,
        settings: settings.clone().normalized(),
    };
    serde_json::to_string_pretty(&envelope)
}

pub fn import_settings_json(raw: &str) -> Result<AppSettings, SettingsImportError> {
    if raw.len() > MAX_EXPORTED_SETTINGS_BYTES {
        return Err(SettingsImportError::TooLarge);
    }
    let envelope: ExportedSettings = serde_json::from_str(raw)
        .map_err(|err| SettingsImportError::MalformedJson(err.to_string()))?;
    if envelope.schema_version == 0 || envelope.schema_version > EXPORTED_SETTINGS_SCHEMA_VERSION {
        return Err(SettingsImportError::UnsupportedSchema(
            envelope.schema_version,
        ));
    }
    Ok(envelope.settings.normalized())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::window::{MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE};

    #[test]
    fn defaults_and_clamping_keep_settings_within_safe_bounds() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.version, APP_SETTINGS_VERSION);
        assert_eq!(defaults.theme, AppThemePreference::Dark);
        assert_eq!(
            defaults.terminal_color_scheme,
            TerminalColorScheme::FollowAppTheme
        );
        assert_eq!(defaults.font_size, DEFAULT_TERMINAL_FONT_SIZE);
        assert_eq!(defaults.cursor_style, TerminalCursorStyle::Block);
        assert!(!defaults.cursor_blink);
        assert_eq!(defaults.scrollback_lines, DEFAULT_SCROLLBACK_LINES);
        assert!(!defaults.copy_on_select);
        assert!(defaults.right_click_paste);
        assert_eq!(defaults.ctrl_d_behavior, CtrlDBehavior::SplitPaneHorizontal);
        assert_eq!(defaults.keepalive_seconds, DEFAULT_KEEPALIVE_SECONDS);
        assert_eq!(defaults.default_ssh_port, DEFAULT_SSH_PORT);
        assert!(!defaults.sftp_show_hidden);
        assert!(!defaults.confirm_close_active_tab);
        assert_eq!(defaults.osc52_clipboard, Osc52Mode::Disabled);
        assert!(defaults.osc7_follow_sftp);
        assert!(defaults.visual_bell);
        assert!(!defaults.audible_bell);

        let extreme = AppSettings {
            version: 99,
            font_size: 4.0,
            scrollback_lines: 10,
            keepalive_seconds: 99_999,
            default_ssh_port: 0,
            ..AppSettings::default()
        }
        .normalized();
        assert_eq!(extreme.version, APP_SETTINGS_VERSION);
        assert_eq!(extreme.font_size, MIN_TERMINAL_FONT_SIZE);
        assert_eq!(extreme.scrollback_lines, MIN_SCROLLBACK_LINES);
        assert_eq!(extreme.keepalive_seconds, MAX_KEEPALIVE_SECONDS);
        assert_eq!(extreme.default_ssh_port, DEFAULT_SSH_PORT);

        let upper = AppSettings {
            font_size: 64.0,
            scrollback_lines: 5_000_000,
            keepalive_seconds: 0,
            default_ssh_port: 2222,
            ..AppSettings::default()
        }
        .normalized();
        assert_eq!(upper.font_size, MAX_TERMINAL_FONT_SIZE);
        assert_eq!(upper.scrollback_lines, MAX_SCROLLBACK_LINES);
        assert_eq!(upper.keepalive_duration(), None);
        assert_eq!(upper.default_ssh_port, 2222);
    }

    #[test]
    fn serde_fills_missing_fields_with_defaults_and_round_trips() {
        let partial = r#"{"theme":"light","font_size":15.0,"osc52_clipboard":"allow_write"}"#;
        let parsed = serde_json::from_str::<AppSettings>(partial)
            .expect("partial JSON should deserialize with defaults")
            .normalized();
        assert_eq!(parsed.theme, AppThemePreference::Light);
        assert_eq!(parsed.font_size, 15.0);
        assert_eq!(parsed.osc52_clipboard, Osc52Mode::AllowWrite);
        assert_eq!(parsed.scrollback_lines, DEFAULT_SCROLLBACK_LINES);
        assert_eq!(parsed.keepalive_seconds, DEFAULT_KEEPALIVE_SECONDS);
        assert!(!parsed.audible_bell);

        let json = serde_json::to_string(&parsed).expect("serialize settings");
        let reparsed: AppSettings = serde_json::from_str(&json).expect("reparse settings");
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn ctrl_d_routing_respects_setting_on_windows_linux_and_always_sends_eof_on_macos() {
        assert_eq!(
            route_ctrl_d(CtrlDBehavior::SplitPaneHorizontal, false),
            CtrlDAction::SplitPaneHorizontal
        );
        assert_eq!(
            route_ctrl_d(CtrlDBehavior::SendShellEof, false),
            CtrlDAction::SendShellEof
        );
        assert_eq!(
            route_ctrl_d(CtrlDBehavior::SplitPaneHorizontal, true),
            CtrlDAction::SendShellEof
        );
        assert_eq!(
            route_ctrl_d(CtrlDBehavior::SendShellEof, true),
            CtrlDAction::SendShellEof
        );
    }

    #[test]
    fn sidebar_and_sftp_layout_clamp_math_protects_minimum_dimensions() {
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(40.0), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(900.0), MAX_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(275.4), 275.0);

        assert_eq!(
            clamp_sftp_pane_size(f32::INFINITY, None),
            DEFAULT_SFTP_PANE_SIZE
        );
        assert_eq!(
            clamp_sftp_pane_size(100.0, Some(1000.0)),
            MIN_SFTP_PANE_SIZE
        );
        // Inside an 800px workspace, terminal keeps >= 240px so SFTP caps at 560px.
        assert_eq!(clamp_sftp_pane_size(700.0, Some(800.0)), 560.0);
        // Inside a tiny 400px workspace, SFTP still respects its minimum safely.
        assert_eq!(clamp_sftp_pane_size(500.0, Some(400.0)), MIN_SFTP_PANE_SIZE);
        // Unbounded container still caps at MAX_SFTP_PANE_SIZE.
        assert_eq!(clamp_sftp_pane_size(2000.0, None), MAX_SFTP_PANE_SIZE);
    }

    #[test]
    fn modular_workspace_defaults_and_hidden_module_fallback() {
        let defaults = AppSettings::default();
        assert!(defaults.workspace.show_status_bar);
        assert!(defaults.workspace.show_pane_header);
        assert_eq!(defaults.workspace.sftp_dock, SftpDockSide::Right);
        assert_eq!(
            defaults.workspace.active_sidebar_view,
            SidebarSection::Hosts
        );
        assert!(defaults.workspace.toolbar.show_quick_connect);
        assert!(defaults.workspace.toolbar.show_split_buttons);
        assert!(defaults.workspace.toolbar.show_sftp_toggle);
        assert!(defaults.workspace.toolbar.show_snippets_button);
        assert!(defaults.workspace.toolbar.show_theme_toggle);
        assert!(defaults.workspace.toolbar.show_status_tunnels_pill);
        assert!(defaults.workspace.sidebar_modules.show_keychain);
        assert!(defaults.workspace.sidebar_modules.show_snippets);
        assert!(defaults.workspace.sidebar_modules.show_forwards);

        // Hiding the currently active sidebar module falls back cleanly to Hosts
        let mut custom = defaults;
        custom.workspace.active_sidebar_view = SidebarSection::Keychain;
        custom.workspace.sidebar_modules.show_keychain = false;
        let normalized = custom.normalized();
        assert_eq!(
            normalized.workspace.active_sidebar_view,
            SidebarSection::Hosts
        );
    }

    #[test]
    fn settings_export_import_round_trip_validates_schema_and_excludes_secrets() {
        let custom = AppSettings {
            theme: AppThemePreference::Light,
            font_size: 15.0,
            audible_bell: true,
            sidebar_width: 310.0,
            sftp_pane_size: 300.0,
            workspace: WorkspaceLayoutSettings {
                show_status_bar: false,
                show_pane_header: false,
                sftp_dock: SftpDockSide::Bottom,
                active_sidebar_view: SidebarSection::Snippets,
                toolbar: ToolbarVisibility {
                    show_quick_connect: false,
                    show_theme_toggle: false,
                    ..ToolbarVisibility::default()
                },
                sidebar_modules: SidebarModules {
                    show_keychain: false,
                    ..SidebarModules::default()
                },
            },
            ..AppSettings::default()
        };

        let json = export_settings_json(&custom).expect("export pretty JSON");
        assert!(json.contains("\"schema_version\": 1"));

        // Verify zero secret fields exist anywhere in exported JSON
        let lower = json.to_lowercase();
        for forbidden in [
            "password",
            "passphrase",
            "private_key",
            "master_key",
            "known_hosts",
            "vault_key",
            "fingerprint",
            "secret",
        ] {
            assert!(
                !lower.contains(forbidden),
                "exported settings JSON must never contain {forbidden:?}"
            );
        }

        let imported = import_settings_json(&json).expect("import exported JSON");
        assert_eq!(imported, custom.normalized());

        // Out-of-bounds values inside an imported file are clamped safely
        let clamped_json = r#"{"schema_version":1,"settings":{"font_size":99.0,"scrollback_lines":5,"default_ssh_port":0,"sidebar_width":50.0}}"#;
        let clamped = import_settings_json(clamped_json).expect("import clamps invalid numbers");
        assert_eq!(clamped.font_size, MAX_TERMINAL_FONT_SIZE);
        assert_eq!(clamped.scrollback_lines, MIN_SCROLLBACK_LINES);
        assert_eq!(clamped.default_ssh_port, DEFAULT_SSH_PORT);
        assert_eq!(clamped.sidebar_width, MIN_SIDEBAR_WIDTH);

        // Reject schema_version 0, future schema versions, malformed JSON, unknown outer keys, and >256 KiB
        assert_eq!(
            import_settings_json(r#"{"schema_version":0,"settings":{}}"#),
            Err(SettingsImportError::UnsupportedSchema(0))
        );
        assert_eq!(
            import_settings_json(r#"{"schema_version":99,"settings":{}}"#),
            Err(SettingsImportError::UnsupportedSchema(99))
        );
        assert!(matches!(
            import_settings_json("{not json"),
            Err(SettingsImportError::MalformedJson(_))
        ));
        assert!(matches!(
            import_settings_json(r#"{"schema_version":1,"settings":{},"extra_secret":"nope"}"#),
            Err(SettingsImportError::MalformedJson(_))
        ));
        let oversized = " ".repeat(MAX_EXPORTED_SETTINGS_BYTES + 1);
        assert_eq!(
            import_settings_json(&oversized),
            Err(SettingsImportError::TooLarge)
        );
    }

    #[test]
    fn missing_font_falls_back_gracefully_without_mutating_saved_setting() {
        let installed = vec![
            "Cascadia Code".to_owned(),
            "Segoe UI".to_owned(),
            "Ubuntu Mono".to_owned(),
        ];

        // Exact & case-insensitive matches resolve to the installed canonical family name.
        assert_eq!(
            resolve_font_family("cascadia code", &installed, DEFAULT_TERMINAL_FONT_FAMILY),
            "Cascadia Code"
        );
        // Bundled fonts are always available even if absent from OS font enumeration.
        assert_eq!(
            resolve_font_family("JetBrains Mono", &[], DEFAULT_TERMINAL_FONT_FAMILY),
            DEFAULT_TERMINAL_FONT_FAMILY
        );
        assert_eq!(
            resolve_font_family("inter", &[], DEFAULT_UI_FONT_FAMILY),
            DEFAULT_UI_FONT_FAMILY
        );
        // Missing OS font (e.g. macOS SF Mono imported on Windows/Linux) falls back cleanly.
        assert_eq!(
            resolve_font_family("SF Mono", &installed, DEFAULT_TERMINAL_FONT_FAMILY),
            DEFAULT_TERMINAL_FONT_FAMILY
        );
        assert_eq!(
            resolve_font_family("   ", &installed, DEFAULT_UI_FONT_FAMILY),
            DEFAULT_UI_FONT_FAMILY
        );

        // Normalizing AppSettings preserves the user's requested cross-OS font name untouched.
        let settings = AppSettings {
            ui_font_family: "SF Pro Text".to_owned(),
            terminal_font_family: "SF Mono".to_owned(),
            ui_font_size: 25.0,
            terminal_line_height: 0.4,
            ..AppSettings::default()
        }
        .normalized();
        assert_eq!(settings.ui_font_family, "SF Pro Text");
        assert_eq!(settings.terminal_font_family, "SF Mono");
        assert_eq!(settings.ui_font_size, MAX_UI_FONT_SIZE);
        assert_eq!(settings.terminal_line_height, MIN_TERMINAL_LINE_HEIGHT);
    }

    #[test]
    fn export_import_preserves_custom_themes_and_font_choices_with_theme_resolution() {
        use crate::domain::theme::{ThemeAppearance, builtin_themes};

        let mut custom_theme = builtin_themes()[0].clone();
        custom_theme.id = "solar-ops".into();
        custom_theme.name = "Solar Ops".into();
        custom_theme.appearance = ThemeAppearance::Dark;
        custom_theme.terminal.background = 0x091018;

        let mut settings = AppSettings {
            ui_theme_id: "catppuccin-latte".into(),
            terminal_theme_id: Some("solar-ops".into()),
            ui_font_family: "Segoe UI".into(),
            ui_font_size: 13.5,
            terminal_font_family: "Cascadia Mono".into(),
            terminal_line_height: 1.35,
            terminal_ligatures: false,
            ..AppSettings::default()
        };
        settings.upsert_custom_theme(custom_theme.clone());
        let normalized = settings.normalized();

        // UI follows Catppuccin Latte (Light) while Terminal uses custom Solar Ops,
        // and a per-host override takes highest precedence.
        assert_eq!(normalized.resolved_ui_theme().id, "catppuccin-latte");
        assert_eq!(normalized.theme, AppThemePreference::Light);
        assert_eq!(normalized.resolved_terminal_theme(None).id, "solar-ops");
        assert_eq!(normalized.resolved_terminal_theme(Some("nord")).id, "nord");

        let json = export_settings_json(&normalized).expect("export with custom themes");
        let lower = json.to_lowercase();
        for forbidden in [
            "password",
            "passphrase",
            "private_key",
            "master_key",
            "known_hosts",
            "secret",
        ] {
            assert!(!lower.contains(forbidden), "unexpected {forbidden:?}");
        }

        let imported = import_settings_json(&json).expect("import settings with custom themes");
        assert_eq!(imported, normalized);
        assert_eq!(imported.custom_themes.len(), 1);
        assert_eq!(imported.custom_themes[0], custom_theme);
        assert_eq!(imported.ui_font_family, "Segoe UI");
        assert_eq!(imported.ui_font_size, 13.5);
        assert_eq!(imported.terminal_font_family, "Cascadia Mono");
        assert_eq!(imported.terminal_line_height, 1.35);
        assert!(!imported.terminal_ligatures);
    }
}
