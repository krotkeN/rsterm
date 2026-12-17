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
/// Minimum width (in logical px) shared identically by `HostSidebar`, center `TerminalPane`,
/// and right-docked `SftpPane`.
pub const MIN_PANE_WIDTH: f32 = 220.0;
/// Maximum default width (in logical px) for unset (`None`) side panes so the center terminal
/// remains dominant on large displays.
pub const MAX_DEFAULT_SIDE_PANE_WIDTH: f32 = 300.0;
/// Default share of workspace width assigned to each unset (`None`) side pane (`20%`).
pub const DEFAULT_SIDE_PANE_RATIO: f32 = 0.20;
/// Minimum height (in logical px) for bottom-docked `SftpPane`.
pub const MIN_BOTTOM_PANE_HEIGHT: f32 = 180.0;
/// Maximum default height (in logical px) for unset (`None`) bottom-docked `SftpPane`.
pub const MAX_DEFAULT_BOTTOM_PANE_HEIGHT: f32 = 320.0;
/// Default share of workspace height assigned to an unset (`None`) bottom-docked `SftpPane` (`30%`).
pub const DEFAULT_BOTTOM_PANE_RATIO: f32 = 0.30;
/// Maximum fraction of workspace width any single side pane (`HostSidebar` or `SftpPane`) may take.
pub const MAX_SIDE_PANE_RATIO: f32 = 0.45;
/// Absolute safety upper bound when normalizing a persisted custom pane size without viewport bounds.
pub const MAX_SAVED_PANE_SIZE: f32 = 2_400.0;
/// Hit-target width/height (in logical px) shared identically by horizontal and vertical pane resize handles.
pub const PANE_RESIZE_HANDLE_WIDTH: f32 = 5.0;
pub const MIN_SIDEBAR_WIDTH: f32 = MIN_PANE_WIDTH;
pub const MIN_SFTP_PANE_SIZE: f32 = MIN_PANE_WIDTH;
pub const MIN_TERMINAL_PANE_MAIN_SIZE: f32 = MIN_PANE_WIDTH;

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
pub enum SftpDoubleClickAction {
    #[default]
    Download,
    EditLocally,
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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupView {
    #[default]
    HostsPage,
    Workspace,
    RestoreLast,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostNavigationMode {
    HostsTabOnly,
    SidebarOnly,
    #[default]
    Both,
}

impl HostNavigationMode {
    pub fn shows_hosts_tab(self) -> bool {
        matches!(self, Self::HostsTabOnly | Self::Both)
    }

    pub fn sidebar_default_open(self) -> bool {
        matches!(self, Self::SidebarOnly | Self::Both)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostsPageLayout {
    #[default]
    Grid,
    List,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostsPageSort {
    #[default]
    Name,
    Recent,
    Folder,
}

impl HostsPageSort {
    pub const ALL: [Self; 3] = [Self::Name, Self::Recent, Self::Folder];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Recent => "Recent",
            Self::Folder => "Folder",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolbarVisibility {
    pub show_split_buttons: bool,
    pub show_sftp_toggle: bool,
    pub show_snippets_button: bool,
    pub show_theme_toggle: bool,
    pub show_status_tunnels_pill: bool,
}

impl Default for ToolbarVisibility {
    fn default() -> Self {
        Self {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxDecorations {
    #[default]
    Automatic,
    System,
    Integrated,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub version: u32,
    // Appearance & Themes
    pub theme: AppThemePreference,
    // These are local desktop preferences. None preserves the platform's initial choice.
    pub follow_system_theme: Option<bool>,
    pub linux_decorations: LinuxDecorations,
    pub linux_use_desktop_font: bool,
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
    pub local_shell_override: String,
    // Keyboard
    pub ctrl_d_behavior: CtrlDBehavior,
    // SSH & SFTP
    pub keepalive_seconds: u64,
    pub default_ssh_port: u16,
    pub sftp_show_hidden: bool,
    pub sftp_double_click_action: SftpDoubleClickAction,
    pub sftp_editor_command: String,
    pub confirm_close_active_tab: bool,
    // Integrations
    pub osc52_clipboard: Osc52Mode,
    pub osc7_follow_sftp: bool,
    pub visual_bell: bool,
    pub audible_bell: bool,
    // Startup & Navigation
    pub startup_view: StartupView,
    pub host_navigation_mode: HostNavigationMode,
    pub hosts_page_layout: HostsPageLayout,
    pub hosts_page_sort: HostsPageSort,
    // Layout & Modular Workspace
    /// Custom user-dragged `HostSidebar` width (`None` uses the symmetrical equal-pane default).
    pub sidebar_width: Option<f32>,
    pub sidebar_open: bool,
    /// Custom user-dragged `SftpPane` width/height (`None` uses the symmetrical equal-pane default).
    pub sftp_pane_size: Option<f32>,
    pub sftp_open: bool,
    pub workspace: WorkspaceLayoutSettings,
    // Opt-in Zero-Knowledge Vault Sync (disabled by default; secrets live in OS keychain)
    pub sync_enabled: bool,
    pub webdav_url: String,
    pub webdav_username: String,
    pub sync_include_settings: bool,
    pub sync_include_secrets: bool,
    pub sync_auto: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: APP_SETTINGS_VERSION,
            theme: AppThemePreference::Dark,
            follow_system_theme: None,
            linux_decorations: LinuxDecorations::Automatic,
            linux_use_desktop_font: true,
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
            local_shell_override: String::new(),
            ctrl_d_behavior: CtrlDBehavior::SplitPaneHorizontal,
            keepalive_seconds: DEFAULT_KEEPALIVE_SECONDS,
            default_ssh_port: DEFAULT_SSH_PORT,
            sftp_show_hidden: false,
            sftp_double_click_action: SftpDoubleClickAction::Download,
            sftp_editor_command: String::new(),
            confirm_close_active_tab: false,
            osc52_clipboard: Osc52Mode::Disabled,
            osc7_follow_sftp: true,
            visual_bell: true,
            audible_bell: false,
            startup_view: StartupView::HostsPage,
            host_navigation_mode: HostNavigationMode::Both,
            hosts_page_layout: HostsPageLayout::Grid,
            hosts_page_sort: HostsPageSort::Name,
            sidebar_width: None,
            sidebar_open: true,
            sftp_pane_size: None,
            sftp_open: true,
            workspace: WorkspaceLayoutSettings::default(),
            sync_enabled: false,
            webdav_url: String::new(),
            webdav_username: String::new(),
            sync_include_settings: true,
            sync_include_secrets: false,
            sync_auto: true,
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
        self.sftp_editor_command = self
            .sftp_editor_command
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect();
        self.local_shell_override = self
            .local_shell_override
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect();
        self.sidebar_width = self
            .sidebar_width
            .and_then(|size| sanitize_saved_pane_size(size, MIN_PANE_WIDTH));
        let min_sftp = match self.workspace.sftp_dock {
            SftpDockSide::Right => MIN_PANE_WIDTH,
            SftpDockSide::Bottom => MIN_BOTTOM_PANE_HEIGHT,
        };
        self.sftp_pane_size = self
            .sftp_pane_size
            .and_then(|size| sanitize_saved_pane_size(size, min_sftp));
        self.workspace = self.workspace.normalized();
        self.webdav_url = self
            .webdav_url
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(512)
            .collect();
        self.webdav_username = self
            .webdav_username
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect();
        if self.webdav_url.is_empty() {
            self.sync_enabled = false;
        }
        self
    }

    /// Returns a portable copy of settings suitable for zero-knowledge multi-device sync,
    /// strictly excluding machine-local fields (`sftp_editor_command`, custom pane sizes)
    /// and all sync transport configuration.
    pub fn to_synced_settings(&self) -> Self {
        let mut copy = self.clone().normalized();
        copy.follow_system_theme = None;
        copy.linux_decorations = LinuxDecorations::Automatic;
        copy.linux_use_desktop_font = true;
        copy.sftp_editor_command.clear();
        copy.local_shell_override.clear();
        copy.sidebar_width = None;
        copy.sftp_pane_size = None;
        copy.clear_sync_config();
        copy
    }

    /// Applies portable synced settings from another device while preserving this device's
    /// local editor command, local shell override, custom pane sizes, and sync transport configuration.
    pub fn apply_synced_settings(&mut self, remote: &Self) {
        let follow_system_theme = self.follow_system_theme;
        let linux_decorations = self.linux_decorations;
        let linux_use_desktop_font = self.linux_use_desktop_font;
        let local_editor = self.sftp_editor_command.clone();
        let local_shell = self.local_shell_override.clone();
        let local_sidebar_width = self.sidebar_width;
        let local_sftp_pane_size = self.sftp_pane_size;
        let local_sync_enabled = self.sync_enabled;
        let local_webdav_url = self.webdav_url.clone();
        let local_webdav_username = self.webdav_username.clone();
        let local_sync_include_settings = self.sync_include_settings;
        let local_sync_include_secrets = self.sync_include_secrets;
        let local_sync_auto = self.sync_auto;

        *self = remote.clone().normalized();
        self.follow_system_theme = follow_system_theme;
        self.linux_decorations = linux_decorations;
        self.linux_use_desktop_font = linux_use_desktop_font;
        self.sftp_editor_command = local_editor;
        self.local_shell_override = local_shell;
        self.sidebar_width = local_sidebar_width;
        self.sftp_pane_size = local_sftp_pane_size;
        self.sync_enabled = local_sync_enabled;
        self.webdav_url = local_webdav_url;
        self.webdav_username = local_webdav_username;
        self.sync_include_settings = local_sync_include_settings;
        self.sync_include_secrets = local_sync_include_secrets;
        self.sync_auto = local_sync_auto;
        *self = self.clone().normalized();
    }

    /// Resets all sync transport fields back to the opt-out default.
    pub fn clear_sync_config(&mut self) {
        self.sync_enabled = false;
        self.webdav_url.clear();
        self.webdav_username.clear();
        self.sync_include_settings = true;
        self.sync_include_secrets = false;
        self.sync_auto = true;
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

    /// Resolves whether a fresh launch should open directly onto the full-canvas Hosts Page.
    pub fn starts_on_hosts_page(&self, last_was_hosts_page: Option<bool>) -> bool {
        if !self.host_navigation_mode.shows_hosts_tab() {
            return false;
        }
        match self.startup_view {
            StartupView::HostsPage => true,
            StartupView::Workspace => false,
            StartupView::RestoreLast => last_was_hosts_page.unwrap_or(true),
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

fn sanitize_saved_pane_size(size: f32, min_size: f32) -> Option<f32> {
    if !size.is_finite() {
        return None;
    }
    Some(size.round().clamp(min_size, MAX_SAVED_PANE_SIZE))
}

/// Symmetrical width clamp shared identically by `HostSidebar` and right-docked `SftpPane`.
///
/// Enforces `MIN_PANE_WIDTH` (`220px`) up to `MAX_SIDE_PANE_RATIO` (`45%`) of `workspace_width`,
/// while also guaranteeing the center pane retains at least `MIN_PANE_WIDTH` when `other_side_width`
/// is present.
pub fn clamp_side_pane_width(
    width: f32,
    workspace_width: Option<f32>,
    other_side_width: Option<f32>,
    divider_total: f32,
) -> f32 {
    if !width.is_finite() {
        return MIN_PANE_WIDTH;
    }
    let max_width = workspace_width
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|total| {
            let ratio_max = (total * MAX_SIDE_PANE_RATIO).floor().max(MIN_PANE_WIDTH);
            let space_max =
                (total - divider_total - other_side_width.unwrap_or(0.0) - MIN_PANE_WIDTH)
                    .floor()
                    .max(MIN_PANE_WIDTH);
            ratio_max.min(space_max).max(MIN_PANE_WIDTH)
        })
        .unwrap_or(MAX_SAVED_PANE_SIZE);
    width.round().clamp(MIN_PANE_WIDTH, max_width)
}

/// Vertical height clamp for bottom-docked `SftpPane`, protecting `MIN_BOTTOM_PANE_HEIGHT` (`180px`)
/// for SFTP and `MIN_PANE_WIDTH` (`220px`) for the terminal pane.
pub fn clamp_bottom_pane_height(
    height: f32,
    workspace_height: Option<f32>,
    divider_height: f32,
) -> f32 {
    if !height.is_finite() {
        return MIN_BOTTOM_PANE_HEIGHT;
    }
    let max_height = workspace_height
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|total| {
            (total - divider_height - MIN_PANE_WIDTH)
                .floor()
                .max(MIN_BOTTOM_PANE_HEIGHT)
        })
        .unwrap_or(MAX_SAVED_PANE_SIZE);
    height.round().clamp(MIN_BOTTOM_PANE_HEIGHT, max_height)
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

const EXPORT_EXCLUDED_SYNC_KEYS: &[&str] = &[
    "sync_enabled",
    "webdav_url",
    "webdav_username",
    "sync_include_settings",
    "sync_include_secrets",
    "sync_auto",
];

pub fn export_settings_json(settings: &AppSettings) -> Result<String, serde_json::Error> {
    let mut sanitized = settings.clone().normalized();
    sanitized.clear_sync_config();
    let envelope = ExportedSettings {
        schema_version: EXPORTED_SETTINGS_SCHEMA_VERSION,
        settings: sanitized,
    };
    let mut value = serde_json::to_value(&envelope)?;
    if let Some(map) = value
        .get_mut("settings")
        .and_then(serde_json::Value::as_object_mut)
    {
        for key in EXPORT_EXCLUDED_SYNC_KEYS {
            map.remove(*key);
        }
    }
    serde_json::to_string_pretty(&value)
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
    let mut imported = envelope.settings.normalized();
    imported.clear_sync_config();
    Ok(imported)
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
    fn sidebar_and_sftp_layout_clamp_math_is_symmetrical_and_protects_minimum_dimensions() {
        // HostSidebar and SftpPane share identical clamp bounds at every workspace width.
        for workspace_width in [960.0_f32, 1280.0, 1440.0, 1920.0] {
            let expected_max = (workspace_width * MAX_SIDE_PANE_RATIO).floor();
            assert_eq!(
                clamp_side_pane_width(40.0, Some(workspace_width), None, PANE_RESIZE_HANDLE_WIDTH),
                MIN_PANE_WIDTH
            );
            assert_eq!(
                clamp_side_pane_width(
                    2_000.0,
                    Some(workspace_width),
                    None,
                    PANE_RESIZE_HANDLE_WIDTH
                ),
                expected_max
            );
        }

        // Non-finite inputs safely fall back to their pane minimums.
        assert_eq!(
            clamp_side_pane_width(f32::NAN, Some(1440.0), None, 5.0),
            MIN_PANE_WIDTH
        );
        assert_eq!(
            clamp_bottom_pane_height(f32::INFINITY, Some(800.0), 5.0),
            MIN_BOTTOM_PANE_HEIGHT
        );

        // When both horizontal side panes are open at 960px (10px dividers) and one pane is 432px,
        // the opposite pane caps so the center terminal still retains >= 220px.
        assert_eq!(
            clamp_side_pane_width(500.0, Some(960.0), Some(432.0), 10.0),
            960.0 - 10.0 - 432.0 - MIN_PANE_WIDTH
        );

        // Bottom dock protects >= 180px for SFTP and >= 220px for the terminal pane.
        assert_eq!(
            clamp_bottom_pane_height(100.0, Some(800.0), 5.0),
            MIN_BOTTOM_PANE_HEIGHT
        );
        assert_eq!(
            clamp_bottom_pane_height(700.0, Some(800.0), 5.0),
            800.0 - 5.0 - MIN_PANE_WIDTH
        );
        assert_eq!(
            clamp_bottom_pane_height(500.0, Some(300.0), 5.0),
            MIN_BOTTOM_PANE_HEIGHT
        );
    }

    #[test]
    fn backwards_compatible_pane_size_deserialization_and_reset_defaults() {
        // Fresh defaults use None (symmetrical equal-size mode).
        let defaults = AppSettings::default();
        assert_eq!(defaults.sidebar_width, None);
        assert_eq!(defaults.sftp_pane_size, None);

        // Existing saved JSON with numeric widths deserializes to Some(...) and clamps safely.
        let legacy_json = r#"{"sidebar_width":310.0,"sftp_pane_size":380.0}"#;
        let parsed = serde_json::from_str::<AppSettings>(legacy_json)
            .expect("legacy numeric pane sizes deserialize")
            .normalized();
        assert_eq!(parsed.sidebar_width, Some(310.0));
        assert_eq!(parsed.sftp_pane_size, Some(380.0));

        // Legacy JSON with sub-minimum width (e.g. old 180px) clamps cleanly up to MIN_PANE_WIDTH.
        let small_legacy = r#"{"sidebar_width":180.0,"sftp_pane_size":null}"#;
        let parsed_small = serde_json::from_str::<AppSettings>(small_legacy)
            .expect("small legacy width deserializes")
            .normalized();
        assert_eq!(parsed_small.sidebar_width, Some(MIN_PANE_WIDTH));
        assert_eq!(parsed_small.sftp_pane_size, None);

        // Missing pane size keys default cleanly to None (symmetrical equal-size mode).
        let empty = serde_json::from_str::<AppSettings>("{}")
            .expect("empty JSON deserializes")
            .normalized();
        assert_eq!(empty.sidebar_width, None);
        assert_eq!(empty.sftp_pane_size, None);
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
            sidebar_width: Some(310.0),
            sftp_pane_size: Some(300.0),
            workspace: WorkspaceLayoutSettings {
                show_status_bar: false,
                show_pane_header: false,
                sftp_dock: SftpDockSide::Bottom,
                active_sidebar_view: SidebarSection::Snippets,
                toolbar: ToolbarVisibility {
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
        assert_eq!(clamped.sidebar_width, Some(MIN_PANE_WIDTH));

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

    #[test]
    fn startup_view_and_host_navigation_mode_round_trip_and_resolve_launch_view() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.startup_view, StartupView::HostsPage);
        assert_eq!(defaults.host_navigation_mode, HostNavigationMode::Both);
        assert_eq!(defaults.hosts_page_layout, HostsPageLayout::Grid);
        assert_eq!(defaults.hosts_page_sort, HostsPageSort::Name);
        assert!(defaults.starts_on_hosts_page(None));
        assert!(defaults.starts_on_hosts_page(Some(false)));

        let custom = AppSettings {
            startup_view: StartupView::RestoreLast,
            host_navigation_mode: HostNavigationMode::HostsTabOnly,
            hosts_page_layout: HostsPageLayout::List,
            hosts_page_sort: HostsPageSort::Recent,
            ..AppSettings::default()
        };
        let json = export_settings_json(&custom).expect("export startup/nav settings");
        let imported = import_settings_json(&json).expect("import startup/nav settings");
        assert_eq!(imported.startup_view, StartupView::RestoreLast);
        assert_eq!(
            imported.host_navigation_mode,
            HostNavigationMode::HostsTabOnly
        );
        assert_eq!(imported.hosts_page_layout, HostsPageLayout::List);
        assert_eq!(imported.hosts_page_sort, HostsPageSort::Recent);

        // RestoreLast honors persisted last view when Hosts tab is enabled.
        assert!(imported.starts_on_hosts_page(None));
        assert!(imported.starts_on_hosts_page(Some(true)));
        assert!(!imported.starts_on_hosts_page(Some(false)));

        // Workspace startup never opens Hosts Page initially.
        let workspace_first = AppSettings {
            startup_view: StartupView::Workspace,
            host_navigation_mode: HostNavigationMode::Both,
            ..AppSettings::default()
        };
        assert!(!workspace_first.starts_on_hosts_page(Some(true)));

        // SidebarOnly disables Hosts Page regardless of startup_view.
        let sidebar_only = AppSettings {
            startup_view: StartupView::HostsPage,
            host_navigation_mode: HostNavigationMode::SidebarOnly,
            ..AppSettings::default()
        };
        assert!(!sidebar_only.host_navigation_mode.shows_hosts_tab());
        assert!(!sidebar_only.starts_on_hosts_page(Some(true)));
        assert!(!sidebar_only.starts_on_hosts_page(None));
    }

    #[test]
    fn sftp_edit_on_save_settings_round_trip_and_sanitize() {
        let defaults = AppSettings::default();
        assert_eq!(
            defaults.sftp_double_click_action,
            SftpDoubleClickAction::Download
        );
        assert!(defaults.sftp_editor_command.is_empty());

        let custom = AppSettings {
            sftp_double_click_action: SftpDoubleClickAction::EditLocally,
            sftp_editor_command: "  code --wait\n\t ".into(),
            ..AppSettings::default()
        };
        let json = export_settings_json(&custom).expect("export sftp edit settings");
        let imported = import_settings_json(&json).expect("import sftp edit settings");
        assert_eq!(
            imported.sftp_double_click_action,
            SftpDoubleClickAction::EditLocally
        );
        assert_eq!(imported.sftp_editor_command, "code --wait");
    }

    #[test]
    fn sync_is_strictly_opt_out_by_default_and_excluded_from_exports_and_synced_settings() {
        let defaults = AppSettings::default();
        assert!(!defaults.sync_enabled);
        assert!(defaults.webdav_url.is_empty());
        assert!(defaults.webdav_username.is_empty());
        assert!(defaults.sync_include_settings);
        assert!(!defaults.sync_include_secrets);
        assert!(defaults.sync_auto);

        let configured = AppSettings {
            theme: AppThemePreference::Light,
            sftp_editor_command: "code --wait".into(),
            sidebar_width: Some(320.0),
            sync_enabled: true,
            webdav_url: "https://cloud.example.com/remote.php/dav/files/alice/rsterm".into(),
            webdav_username: "alice".into(),
            sync_include_settings: true,
            sync_include_secrets: true,
            sync_auto: false,
            ..AppSettings::default()
        }
        .normalized();
        assert!(configured.sync_enabled);

        // ExportedSettings JSON must omit all sync fields and URL/username
        let exported = export_settings_json(&configured).unwrap();
        for forbidden in [
            "sync_enabled",
            "webdav_url",
            "webdav_username",
            "sync_include_secrets",
            "cloud.example.com",
            "alice",
            "secret",
        ] {
            assert!(
                !exported.to_lowercase().contains(forbidden),
                "exported settings must exclude {forbidden:?}"
            );
        }
        let reimported = import_settings_json(&exported).unwrap();
        assert!(!reimported.sync_enabled);
        assert!(reimported.webdav_url.is_empty());
        assert!(reimported.webdav_username.is_empty());
        assert!(!reimported.sync_include_secrets);

        // Synced portable settings must exclude sftp_editor_command, pane sizes, and sync transport
        let portable = configured.to_synced_settings();
        assert!(portable.sftp_editor_command.is_empty());
        assert_eq!(portable.sidebar_width, None);
        assert!(!portable.sync_enabled);
        assert!(portable.webdav_url.is_empty());

        // Applying portable settings preserves local device's editor command, pane sizes, and sync config
        let mut target = AppSettings {
            follow_system_theme: Some(false),
            linux_decorations: LinuxDecorations::System,
            linux_use_desktop_font: false,
            sftp_editor_command: "vim".into(),
            sidebar_width: Some(260.0),
            sync_enabled: true,
            webdav_url: "https://other.example.com/dav".into(),
            webdav_username: "bob".into(),
            ..AppSettings::default()
        }
        .normalized();
        target.apply_synced_settings(&portable);
        assert_eq!(target.follow_system_theme, Some(false));
        assert_eq!(target.linux_decorations, LinuxDecorations::System);
        assert!(!target.linux_use_desktop_font);
        assert_eq!(
            target.to_synced_settings().linux_decorations,
            LinuxDecorations::Automatic
        );
        assert_eq!(target.to_synced_settings().follow_system_theme, None);
        assert!(target.to_synced_settings().linux_use_desktop_font);
        assert_eq!(target.theme, AppThemePreference::Light);
        assert_eq!(target.sftp_editor_command, "vim");
        assert_eq!(target.sidebar_width, Some(260.0));
        assert!(target.sync_enabled);
        assert_eq!(target.webdav_url, "https://other.example.com/dav");
        assert_eq!(target.webdav_username, "bob");
    }
}
