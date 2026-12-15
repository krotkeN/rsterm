use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath,
    input::{Input, InputEvent, InputState},
    select::{Select, SelectEvent, SelectState},
    switch::Switch,
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    settings::{
        AppSettings, CtrlDBehavior, DEFAULT_TERMINAL_FONT_FAMILY, DEFAULT_UI_FONT_FAMILY,
        HostNavigationMode, MAX_KEEPALIVE_SECONDS, MAX_SCROLLBACK_LINES, MAX_TERMINAL_LINE_HEIGHT,
        MAX_UI_FONT_SIZE, MIN_SCROLLBACK_LINES, MIN_TERMINAL_LINE_HEIGHT, MIN_UI_FONT_SIZE,
        Osc52Mode, SftpDockSide, SftpDoubleClickAction, StartupView, TerminalCursorStyle,
        export_settings_json, import_settings_json, resolve_font_family,
    },
    theme::{
        ThemeDefinition, all_themes, export_theme_json, import_theme_json, is_builtin_theme_id,
    },
    window::{MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE, TERMINAL_FONT_ZOOM_STEP},
};
use zeroize::Zeroizing;

use crate::app::CloseOverlay;
use crate::theme::metrics::{
    CONTROL_MD_FONT_SIZE, CONTROL_MD_HEIGHT, CONTROL_RADIUS, FOCUS_RING_WIDTH,
    SETTING_ROW_MIN_HEIGHT, SETTINGS_CONTROL_WIDTH,
};
use crate::theme::tokens::{
    RADIUS_LG, RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
};

use super::{
    BODY_LINE, HAIRLINE, column,
    components::{ActionButton, ButtonSize, ButtonVariant, ControlStyle as _},
    icon, icon_button, mono, row, separator,
    settings_sync::SyncPanelState,
    workspace_main::sync::SyncRuntimeState,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SettingsCategory {
    #[default]
    Appearance,
    Workspace,
    Terminal,
    Keyboard,
    SshSftp,
    Integrations,
    Sync,
    Backup,
}

impl SettingsCategory {
    const ALL: [Self; 8] = [
        Self::Appearance,
        Self::Workspace,
        Self::Terminal,
        Self::Keyboard,
        Self::SshSftp,
        Self::Integrations,
        Self::Sync,
        Self::Backup,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Workspace => "Workspace",
            Self::Terminal => "Terminal",
            Self::Keyboard => "Keyboard",
            Self::SshSftp => "SSH & SFTP",
            Self::Integrations => "Integrations",
            Self::Sync => "Sync",
            Self::Backup => "Backup",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Workspace => IconName::LayoutPanelLeft,
            Self::Terminal => IconName::SquareTerminal,
            Self::Keyboard => IconName::Keyboard,
            Self::SshSftp => IconName::Server,
            Self::Integrations => IconName::Plug,
            Self::Sync => IconName::RefreshCw,
            Self::Backup => IconName::Archive,
        }
    }
}

pub enum SettingsModalEvent {
    Changed(Box<AppSettings>),
    SyncTestConnection {
        url: String,
        username: String,
        password: Zeroizing<String>,
    },
    SyncTestActiveConnection,
    SyncEnableChain {
        url: String,
        username: String,
        password: Zeroizing<String>,
        entropy: Zeroizing<[u8; 32]>,
    },
    SyncJoinPairing {
        code: String,
        pin: Zeroizing<String>,
    },
    SyncJoinManual {
        url: String,
        username: String,
        password: Zeroizing<String>,
        phrase: Zeroizing<String>,
    },
    SyncNow,
    SyncGeneratePairing,
    SyncRevealRecoveryKey,
    SyncLeaveChain,
    Closed,
}

pub struct SettingsModal {
    category: SettingsCategory,
    history: rsterm::domain::navigation::History<SettingsCategory>,
    pub(super) settings: AppSettings,
    logs_dir: PathBuf,
    system_fonts: Vec<String>,
    ui_theme_select: Entity<SelectState<Vec<SharedString>>>,
    ui_theme_ids: Vec<String>,
    terminal_theme_select: Entity<SelectState<Vec<SharedString>>>,
    terminal_theme_ids: Vec<Option<String>>,
    ui_font_select: Entity<SelectState<Vec<SharedString>>>,
    ui_font_values: Vec<String>,
    terminal_font_select: Entity<SelectState<Vec<SharedString>>>,
    terminal_font_values: Vec<String>,
    scrollback_input: Entity<InputState>,
    keepalive_input: Entity<InputState>,
    default_port_input: Entity<InputState>,
    sftp_editor_input: Entity<InputState>,
    pub(super) sync: SyncPanelState,
    pub(super) status_banner: Option<(SharedString, bool)>,
    confirm_reset: bool,
    picker_open: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsModalEvent> for SettingsModal {}

impl SettingsModal {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        initial_category: SettingsCategory,
        settings: AppSettings,
        logs_dir: PathBuf,
        system_fonts: Vec<String>,
        sync_runtime: SyncRuntimeState,
        last_synced_at_ms: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = settings.normalized();
        let (ui_theme_ids, ui_theme_labels, ui_theme_idx) = build_ui_theme_options(&settings);
        let ui_theme_select = cx.new(|cx| {
            SelectState::new(
                ui_theme_labels,
                Some(IndexPath::new(ui_theme_idx)),
                window,
                cx,
            )
            .searchable(true)
        });
        let (terminal_theme_ids, terminal_theme_labels, terminal_theme_idx) =
            build_terminal_theme_options(&settings);
        let terminal_theme_select = cx.new(|cx| {
            SelectState::new(
                terminal_theme_labels,
                Some(IndexPath::new(terminal_theme_idx)),
                window,
                cx,
            )
            .searchable(true)
        });
        let (ui_font_values, ui_font_labels, ui_font_idx) = build_font_options(
            &settings.ui_font_family,
            DEFAULT_UI_FONT_FAMILY,
            &system_fonts,
        );
        let ui_font_select = cx.new(|cx| {
            SelectState::new(
                ui_font_labels,
                Some(IndexPath::new(ui_font_idx)),
                window,
                cx,
            )
            .searchable(true)
        });
        let (terminal_font_values, terminal_font_labels, terminal_font_idx) = build_font_options(
            &settings.terminal_font_family,
            DEFAULT_TERMINAL_FONT_FAMILY,
            &system_fonts,
        );
        let terminal_font_select = cx.new(|cx| {
            SelectState::new(
                terminal_font_labels,
                Some(IndexPath::new(terminal_font_idx)),
                window,
                cx,
            )
            .searchable(true)
        });
        let scrollback_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.scrollback_lines.to_string())
                .placeholder("10000")
        });
        let keepalive_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.keepalive_seconds.to_string())
                .placeholder("30")
        });
        let default_port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.default_ssh_port.to_string())
                .placeholder("22")
        });
        let sftp_editor_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.sftp_editor_command.clone())
                .placeholder("OS default (e.g. code --wait)")
        });
        let sync = SyncPanelState::new(
            &settings.webdav_url,
            &settings.webdav_username,
            sync_runtime,
            last_synced_at_ms,
            window,
            cx,
        );
        let subscriptions = vec![
            cx.subscribe_in(&sync.url_input, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sync.test_feedback = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&sync.pairing_code_input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&sync.pairing_pin_input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&sync.recovery_phrase_input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&ui_theme_select, window, |this, select, event, _, cx| {
                if let SelectEvent::Confirm(_) = event
                    && let Some(idx) = select.read(cx).selected_index(cx)
                    && let Some(id) = this.ui_theme_ids.get(idx.row).cloned()
                    && this.settings.ui_theme_id != id
                {
                    this.update_settings(cx, |s| s.ui_theme_id = id);
                }
            }),
            cx.subscribe_in(
                &terminal_theme_select,
                window,
                |this, select, event, _, cx| {
                    if let SelectEvent::Confirm(_) = event
                        && let Some(idx) = select.read(cx).selected_index(cx)
                        && let Some(id) = this.terminal_theme_ids.get(idx.row).cloned()
                        && this.settings.terminal_theme_id != id
                    {
                        this.update_settings(cx, |s| s.terminal_theme_id = id);
                    }
                },
            ),
            cx.subscribe_in(&ui_font_select, window, |this, select, event, _, cx| {
                if let SelectEvent::Confirm(_) = event
                    && let Some(idx) = select.read(cx).selected_index(cx)
                    && let Some(font) = this.ui_font_values.get(idx.row).cloned()
                    && this.settings.ui_font_family != font
                {
                    this.update_settings(cx, |s| s.ui_font_family = font);
                }
            }),
            cx.subscribe_in(
                &terminal_font_select,
                window,
                |this, select, event, _, cx| {
                    if let SelectEvent::Confirm(_) = event
                        && let Some(idx) = select.read(cx).selected_index(cx)
                        && let Some(font) = this.terminal_font_values.get(idx.row).cloned()
                        && this.settings.terminal_font_family != font
                    {
                        this.update_settings(cx, |s| s.terminal_font_family = font);
                    }
                },
            ),
            cx.subscribe_in(&scrollback_input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::Blur) {
                    this.commit_scrollback(input.read(cx).value().as_str(), cx);
                }
            }),
            cx.subscribe_in(&keepalive_input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::Blur) {
                    this.commit_keepalive(input.read(cx).value().as_str(), cx);
                }
            }),
            cx.subscribe_in(&default_port_input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::Blur) {
                    this.commit_default_port(input.read(cx).value().as_str(), cx);
                }
            }),
            cx.subscribe_in(&sftp_editor_input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::Blur) {
                    let cmd = input.read(cx).value().trim().to_owned();
                    if this.settings.sftp_editor_command != cmd {
                        this.update_settings(cx, |s| s.sftp_editor_command = cmd);
                    }
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            category: initial_category,
            history: Default::default(),
            settings,
            logs_dir,
            system_fonts,
            ui_theme_select,
            ui_theme_ids,
            terminal_theme_select,
            terminal_theme_ids,
            ui_font_select,
            ui_font_values,
            terminal_font_select,
            terminal_font_values,
            scrollback_input,
            keepalive_input,
            default_port_input,
            sftp_editor_input,
            sync,
            status_banner: None,
            confirm_reset: false,
            picker_open: false,
            focus,
            _subscriptions: subscriptions,
        }
    }

    pub fn sync_external(
        &mut self,
        settings: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = settings.normalized();
        self.refresh_theme_and_font_selects(window, cx);
        let scrollback = self.settings.scrollback_lines.to_string();
        let keepalive = self.settings.keepalive_seconds.to_string();
        let port = self.settings.default_ssh_port.to_string();
        let editor = self.settings.sftp_editor_command.clone();
        self.scrollback_input
            .update(cx, |input, cx| input.set_value(scrollback, window, cx));
        self.keepalive_input
            .update(cx, |input, cx| input.set_value(keepalive, window, cx));
        self.default_port_input
            .update(cx, |input, cx| input.set_value(port, window, cx));
        self.sftp_editor_input
            .update(cx, |input, cx| input.set_value(editor, window, cx));
        self.status_banner = None;
        self.confirm_reset = false;
        cx.notify();
    }

    fn refresh_theme_and_font_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ui_theme_ids, ui_theme_labels, ui_theme_idx) = build_ui_theme_options(&self.settings);
        self.ui_theme_ids = ui_theme_ids;
        self.ui_theme_select.update(cx, |select, cx| {
            select.set_items(ui_theme_labels, window, cx);
            select.set_selected_index(Some(IndexPath::new(ui_theme_idx)), window, cx);
        });

        let (terminal_theme_ids, terminal_theme_labels, terminal_theme_idx) =
            build_terminal_theme_options(&self.settings);
        self.terminal_theme_ids = terminal_theme_ids;
        self.terminal_theme_select.update(cx, |select, cx| {
            select.set_items(terminal_theme_labels, window, cx);
            select.set_selected_index(Some(IndexPath::new(terminal_theme_idx)), window, cx);
        });

        let (ui_font_values, ui_font_labels, ui_font_idx) = build_font_options(
            &self.settings.ui_font_family,
            DEFAULT_UI_FONT_FAMILY,
            &self.system_fonts,
        );
        self.ui_font_values = ui_font_values;
        self.ui_font_select.update(cx, |select, cx| {
            select.set_items(ui_font_labels, window, cx);
            select.set_selected_index(Some(IndexPath::new(ui_font_idx)), window, cx);
        });

        let (terminal_font_values, terminal_font_labels, terminal_font_idx) = build_font_options(
            &self.settings.terminal_font_family,
            DEFAULT_TERMINAL_FONT_FAMILY,
            &self.system_fonts,
        );
        self.terminal_font_values = terminal_font_values;
        self.terminal_font_select.update(cx, |select, cx| {
            select.set_items(terminal_font_labels, window, cx);
            select.set_selected_index(Some(IndexPath::new(terminal_font_idx)), window, cx);
        });
    }

    pub(super) fn update_settings(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut AppSettings),
    ) {
        mutate(&mut self.settings);
        self.settings = self.settings.clone().normalized();
        self.status_banner = None;
        self.confirm_reset = false;
        cx.emit(SettingsModalEvent::Changed(Box::new(self.settings.clone())));
        cx.notify();
    }

    fn commit_scrollback(&mut self, raw: &str, cx: &mut Context<Self>) {
        let trimmed = raw.trim();
        match trimmed.parse::<usize>() {
            Ok(value) if (MIN_SCROLLBACK_LINES..=MAX_SCROLLBACK_LINES).contains(&value) => {
                if self.settings.scrollback_lines != value {
                    self.update_settings(cx, |s| s.scrollback_lines = value);
                } else {
                    self.status_banner = None;
                    cx.notify();
                }
            }
            _ => {
                self.status_banner = Some((
                    format!(
                        "Scrollback lines must be between {MIN_SCROLLBACK_LINES} and {MAX_SCROLLBACK_LINES}."
                    )
                    .into(),
                    true,
                ));
                cx.notify();
            }
        }
    }

    fn commit_keepalive(&mut self, raw: &str, cx: &mut Context<Self>) {
        let trimmed = raw.trim();
        match trimmed.parse::<u64>() {
            Ok(value) if value <= MAX_KEEPALIVE_SECONDS => {
                if self.settings.keepalive_seconds != value {
                    self.update_settings(cx, |s| s.keepalive_seconds = value);
                } else {
                    self.status_banner = None;
                    cx.notify();
                }
            }
            _ => {
                self.status_banner = Some((
                    format!(
                        "Keepalive interval must be between 0 (disabled) and {MAX_KEEPALIVE_SECONDS} seconds."
                    )
                    .into(),
                    true,
                ));
                cx.notify();
            }
        }
    }

    fn commit_default_port(&mut self, raw: &str, cx: &mut Context<Self>) {
        let trimmed = raw.trim();
        match trimmed.parse::<u16>() {
            Ok(port) if port > 0 => {
                if self.settings.default_ssh_port != port {
                    self.update_settings(cx, |s| s.default_ssh_port = port);
                } else {
                    self.status_banner = None;
                    cx.notify();
                }
            }
            _ => {
                self.status_banner =
                    Some(("Default SSH port must be between 1 and 65535.".into(), true));
                cx.notify();
            }
        }
    }

    fn reset_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Preserve active sync transport config so resetting UI/terminal preferences does not disconnect sync.
        let defaults = AppSettings {
            sync_enabled: self.settings.sync_enabled,
            webdav_url: self.settings.webdav_url.clone(),
            webdav_username: self.settings.webdav_username.clone(),
            sync_include_settings: self.settings.sync_include_settings,
            sync_include_secrets: self.settings.sync_include_secrets,
            sync_auto: self.settings.sync_auto,
            ..AppSettings::default()
        }
        .normalized();
        self.sync_external(defaults.clone(), window, cx);
        self.status_banner = Some(("Settings restored to defaults.".into(), false));
        cx.emit(SettingsModalEvent::Changed(Box::new(defaults)));
        cx.notify();
    }

    fn export_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_open {
            return;
        }
        let payload = match export_settings_json(&self.settings) {
            Ok(json) => json,
            Err(error) => {
                self.status_banner = Some((format!("Export failed: {error}").into(), true));
                cx.notify();
                return;
            }
        };
        self.picker_open = true;
        let default_dir = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let picker = cx.prompt_for_new_path(&default_dir, Some("rsterm-settings.json"));
        cx.spawn_in(window, async move |this, cx| {
            let picked = picker.await.ok().and_then(Result::ok);
            let write_result = match picked {
                Some(Some(path)) => {
                    let target = path.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&target, payload) })
                        .await;
                    Some((path, res))
                }
                _ => None,
            };
            let _ = this.update_in(cx, |modal, _, cx| {
                modal.picker_open = false;
                if let Some((path, res)) = write_result {
                    match res {
                        Ok(()) => {
                            modal.status_banner = Some((
                                format!("Exported settings to {}.", path.display()).into(),
                                false,
                            ));
                        }
                        Err(error) => {
                            modal.status_banner = Some((
                                format!("Could not write settings file: {error}").into(),
                                true,
                            ));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_open {
            return;
        }
        self.picker_open = true;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select an rsterm settings JSON file".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picker.await.ok().and_then(Result::ok).flatten();
            let loaded = match picked.and_then(|mut paths| paths.pop()) {
                Some(path) => {
                    let target = path.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let raw = std::fs::read_to_string(&target)
                                .map_err(|err| format!("Could not read settings file: {err}"))?;
                            import_settings_json(&raw).map_err(|err| err.to_string())
                        })
                        .await;
                    Some((path, res))
                }
                None => None,
            };
            let _ = this.update_in(cx, |modal, window, cx| {
                modal.picker_open = false;
                if let Some((path, res)) = loaded {
                    match res {
                        Ok(mut imported) => {
                            // Preserve active sync chain configuration when importing a non-sync settings backup.
                            imported.sync_enabled = modal.settings.sync_enabled;
                            imported.webdav_url = modal.settings.webdav_url.clone();
                            imported.webdav_username = modal.settings.webdav_username.clone();
                            imported.sync_include_settings = modal.settings.sync_include_settings;
                            imported.sync_include_secrets = modal.settings.sync_include_secrets;
                            imported.sync_auto = modal.settings.sync_auto;
                            let imported = imported.normalized();
                            modal.sync_external(imported.clone(), window, cx);
                            modal.status_banner = Some((
                                format!("Imported settings from {}.", path.display()).into(),
                                false,
                            ));
                            cx.emit(SettingsModalEvent::Changed(Box::new(imported)));
                        }
                        Err(message) => {
                            modal.status_banner = Some((message.into(), true));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_active_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_open {
            return;
        }
        let active = self.settings.resolved_ui_theme();
        let filename = format!("rsterm-theme-{}.json", active.id);
        let payload = match export_theme_json(&active) {
            Ok(json) => json,
            Err(error) => {
                self.status_banner = Some((format!("Theme export failed: {error}").into(), true));
                cx.notify();
                return;
            }
        };
        self.picker_open = true;
        let default_dir = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let picker = cx.prompt_for_new_path(&default_dir, Some(&filename));
        cx.spawn_in(window, async move |this, cx| {
            let picked = picker.await.ok().and_then(Result::ok);
            let write_result = match picked {
                Some(Some(path)) => {
                    let target = path.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&target, payload) })
                        .await;
                    Some((path, res))
                }
                _ => None,
            };
            let _ = this.update_in(cx, |modal, _, cx| {
                modal.picker_open = false;
                if let Some((path, res)) = write_result {
                    match res {
                        Ok(()) => {
                            modal.status_banner = Some((
                                format!("Exported theme to {}.", path.display()).into(),
                                false,
                            ));
                        }
                        Err(error) => {
                            modal.status_banner =
                                Some((format!("Could not write theme file: {error}").into(), true));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_custom_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_open {
            return;
        }
        self.picker_open = true;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select a custom rsterm theme JSON file".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picker.await.ok().and_then(Result::ok).flatten();
            let loaded = match picked.and_then(|mut paths| paths.pop()) {
                Some(path) => {
                    let target = path.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let raw = std::fs::read_to_string(&target)
                                .map_err(|err| format!("Could not read theme file: {err}"))?;
                            import_theme_json(&raw).map_err(|err| err.to_string())
                        })
                        .await;
                    Some((path, res))
                }
                None => None,
            };
            let _ = this.update_in(cx, |modal, window, cx| {
                modal.picker_open = false;
                if let Some((path, res)) = loaded {
                    match res {
                        Ok(theme_def) => {
                            let name = theme_def.name.clone();
                            let id = theme_def.id.clone();
                            modal.settings.upsert_custom_theme(theme_def);
                            modal.settings.ui_theme_id = id;
                            modal.settings = modal.settings.clone().normalized();
                            modal.refresh_theme_and_font_selects(window, cx);
                            modal.status_banner = Some((
                                format!(
                                    "Imported custom theme \"{name}\" from {}.",
                                    path.display()
                                )
                                .into(),
                                false,
                            ));
                            cx.emit(SettingsModalEvent::Changed(Box::new(
                                modal.settings.clone(),
                            )));
                        }
                        Err(message) => {
                            modal.status_banner = Some((message.into(), true));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_active_custom_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_id = self.settings.ui_theme_id.clone();
        if is_builtin_theme_id(&active_id) {
            return;
        }
        if self.settings.remove_custom_theme(&active_id) {
            self.settings = self.settings.clone().normalized();
            self.refresh_theme_and_font_selects(window, cx);
            self.status_banner = Some(("Removed custom theme.".into(), false));
            cx.emit(SettingsModalEvent::Changed(Box::new(self.settings.clone())));
            cx.notify();
        }
    }

    pub(super) fn navigate_history(
        &mut self,
        direction: rsterm::domain::navigation::HistoryDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picker_open {
            return;
        }
        if std::mem::take(&mut self.confirm_reset) {
            self.focus.focus(window, cx);
            cx.notify();
        } else if let Some(category) = self.history.step(&self.category, direction) {
            self.category = category;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    fn render_category(&self, cx: &mut Context<Self>) -> Div {
        match self.category {
            SettingsCategory::Appearance => self.render_appearance(cx),
            SettingsCategory::Workspace => self.render_workspace(cx),
            SettingsCategory::Terminal => self.render_terminal(cx),
            SettingsCategory::Keyboard => self.render_keyboard(cx),
            SettingsCategory::SshSftp => self.render_ssh_sftp(cx),
            SettingsCategory::Integrations => self.render_integrations(cx),
            SettingsCategory::Sync => self.render_sync(cx),
            SettingsCategory::Backup => self.render_backup(cx),
        }
    }

    fn render_workspace(&self, cx: &mut Context<Self>) -> Div {
        let ws = &self.settings.workspace;
        let toolbar = &ws.toolbar;
        let modules = &ws.sidebar_modules;
        column()
            .gap(SPACE_MD)
            .child(section_heading("Startup & Navigation", cx))
            .child(setting_row(
                "On Startup",
                "Choose whether rsterm opens onto the Hosts dashboard, the session workspace, or restores your last view.",
                segmented_control(
                    "SettingsStartupView",
                    &[
                        ("Hosts Page", StartupView::HostsPage),
                        ("Workspace", StartupView::Workspace),
                        ("Restore Last", StartupView::RestoreLast),
                    ],
                    self.settings.startup_view,
                    cx,
                    |value, this, _, cx| {
                        this.update_settings(cx, |s| s.startup_view = value);
                    },
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Host Navigation Mode",
                "Use a pinned Hosts tab, the left host sidebar, or both.",
                segmented_control(
                    "SettingsHostNavigationMode",
                    &[
                        ("Hosts Tab", HostNavigationMode::HostsTabOnly),
                        ("Sidebar", HostNavigationMode::SidebarOnly),
                        ("Both", HostNavigationMode::Both),
                    ],
                    self.settings.host_navigation_mode,
                    cx,
                    |value, this, _, cx| {
                        this.update_settings(cx, |s| s.host_navigation_mode = value);
                    },
                ),
                cx,
            ))
            .child(div().pt(SPACE_SM).child(section_heading("Panels & Chrome", cx)))
            .child(setting_row(
                "Show Host Sidebar",
                "Display the left sidebar containing hosts, keychain, snippets, and port forwards.",
                Switch::new("SettingsShowSidebar")
                    .checked(self.settings.sidebar_open)
                    .accessibility_label("Show Host Sidebar")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.sidebar_open = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Show Status Bar",
                "Display the bottom status bar with connection state, active tunnels, and grid metrics.",
                Switch::new("SettingsShowStatusBar")
                    .checked(ws.show_status_bar)
                    .accessibility_label("Show Status Bar")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.workspace.show_status_bar = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Show Single-Pane Header",
                "Hide the terminal pane header when only one pane is open for a minimal view. Split panes always keep headers.",
                Switch::new("SettingsShowPaneHeader")
                    .checked(ws.show_pane_header)
                    .accessibility_label("Show Single-Pane Header")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.workspace.show_pane_header = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "SFTP Dock Side",
                "Choose whether the SFTP browser docks along the right edge or bottom edge of the workspace.",
                segmented_control(
                    "SettingsSftpDock",
                    &[
                        ("Right", SftpDockSide::Right),
                        ("Bottom", SftpDockSide::Bottom),
                    ],
                    ws.sftp_dock,
                    cx,
                    |value, this, _, cx| {
                        this.update_settings(cx, |s| s.workspace.sftp_dock = value);
                    },
                ),
                cx,
            ))
            .child(div().pt(SPACE_SM).child(section_heading("Toolbar Buttons", cx)))
            .child(setting_row(
                "Split Pane Buttons",
                "Show horizontal and vertical split buttons in each terminal pane header.",
                Switch::new("SettingsShowSplitButtons")
                    .checked(toolbar.show_split_buttons)
                    .accessibility_label("Split Pane Buttons")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.toolbar.show_split_buttons = *checked
                        });
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "SFTP Toggle Button",
                "Show the SFTP browser toggle icon in the title bar.",
                Switch::new("SettingsShowSftpToggle")
                    .checked(toolbar.show_sftp_toggle)
                    .accessibility_label("SFTP Toggle Button")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.toolbar.show_sftp_toggle = *checked
                        });
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Snippets Shortcut Button",
                "Show the Snippets quick-open icon in the terminal pane header.",
                Switch::new("SettingsShowSnippetsBtn")
                    .checked(toolbar.show_snippets_button)
                    .accessibility_label("Snippets Shortcut Button")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.toolbar.show_snippets_button = *checked
                        });
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Theme Quick-Toggle",
                "Show the Sun/Moon Dark/Light theme toggle icon in the title bar.",
                Switch::new("SettingsShowThemeToggle")
                    .checked(toolbar.show_theme_toggle)
                    .accessibility_label("Theme Quick-Toggle")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.toolbar.show_theme_toggle = *checked
                        });
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Active Tunnels Pill",
                "Show the active port-forward count pill in the status bar.",
                Switch::new("SettingsShowTunnelsPill")
                    .checked(toolbar.show_status_tunnels_pill)
                    .accessibility_label("Active Tunnels Pill")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.toolbar.show_status_tunnels_pill = *checked
                        });
                    })),
                cx,
            ))
            .child(div().pt(SPACE_SM).child(section_heading("Sidebar Modules", cx)))
            .child(setting_row(
                "Keychain Tab",
                "Show the Keychain & trusted host keys module in the sidebar bottom navigation.",
                Switch::new("SettingsShowModKeychain")
                    .checked(modules.show_keychain)
                    .accessibility_label("Keychain Tab")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.sidebar_modules.show_keychain = *checked
                        });
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Snippets Tab",
                "Show the saved Snippets module in the sidebar bottom navigation.",
                Switch::new("SettingsShowModSnippets")
                    .checked(modules.show_snippets)
                    .accessibility_label("Snippets Tab")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.sidebar_modules.show_snippets = *checked
                        });
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Port Forwards Tab",
                "Show the Port Forwards (-L/-R/-D) module in the sidebar bottom navigation.",
                Switch::new("SettingsShowModForwards")
                    .checked(modules.show_forwards)
                    .accessibility_label("Port Forwards Tab")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| {
                            s.workspace.sidebar_modules.show_forwards = *checked
                        });
                    })),
                cx,
            ))
    }

    fn render_backup(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        column()
            .gap(SPACE_MD)
            .child(section_heading("Settings Backup & Portability", cx))
            .child(
                div()
                    .p(SPACE_MD)
                    .rounded(CONTROL_RADIUS)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .text_size(px(12.0))
                    .text_color(theme.secondary_foreground)
                    .child("Exported files are human-readable JSON (schema v1) containing preferences, custom themes, font choices, and workspace layout. Vault keys, passwords, passphrases, private keys, and known_hosts are never exported."),
            )
            .child(setting_row(
                "Export Settings",
                "Save your current preferences and modular layout to a portable rsterm-settings.json file.",
                ActionButton::with_icon(
                    "SettingsExportBtn",
                    "Export Settings…",
                    IconName::FileUp,
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.export_settings(window, cx);
                })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Import Settings",
                "Load preferences from an exported JSON file. Schema version and bounds are validated automatically.",
                ActionButton::with_icon(
                    "SettingsImportBtn",
                    "Import Settings…",
                    IconName::FileDown,
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.import_settings(window, cx);
                })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Reset to Defaults",
                "Restore all appearance, terminal, keyboard, SSH/SFTP, and modular workspace settings to defaults.",
                if self.confirm_reset {
                    row()
                        .gap(SPACE_SM)
                        .child(
                            ActionButton::element("BackupCancelReset", "Cancel", false, cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_reset = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            ActionButton::danger(
                                "BackupConfirmReset",
                                "Confirm Reset",
                                Some(IconName::Trash),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_defaults(window, cx);
                            })),
                        )
                        .into_any_element()
                } else {
                    ActionButton::danger(
                        "BackupResetBtn",
                        "Reset to Defaults",
                        Some(IconName::Trash),
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_reset = true;
                        cx.notify();
                    }))
                    .into_any_element()
                },
                cx,
            ))
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> Div {
        let active_ui = self.settings.resolved_ui_theme();
        let active_term = self.settings.resolved_terminal_theme(None);
        let is_custom_ui = !is_builtin_theme_id(&active_ui.id);
        let ui_font_size = self.settings.ui_font_size;
        let can_shrink_ui = ui_font_size > MIN_UI_FONT_SIZE + 0.01;
        let can_grow_ui = ui_font_size < MAX_UI_FONT_SIZE - 0.01;
        let resolved_ui_font = resolve_font_family(
            &self.settings.ui_font_family,
            &self.system_fonts,
            DEFAULT_UI_FONT_FAMILY,
        );
        let ui_font_desc = if resolved_ui_font.eq_ignore_ascii_case(&self.settings.ui_font_family) {
            "Font used across tabs, sidebars, and dialogs. Defaults to bundled Inter.".to_owned()
        } else {
            format!(
                "\"{}\" is not installed on this system — falling back to \"{resolved_ui_font}\".",
                self.settings.ui_font_family
            )
        };
        let ui_size_stepper = stepper_control(
            "SettingsUiFontDec",
            "SettingsUiFontInc",
            format!("{ui_font_size:.1} px"),
            can_shrink_ui,
            can_grow_ui,
            cx,
            |this, _, cx| this.update_settings(cx, |s| s.ui_font_size -= 0.5),
            |this, _, cx| this.update_settings(cx, |s| s.ui_font_size += 0.5),
        );

        column()
            .gap(SPACE_MD)
            .child(section_heading("Themes", cx))
            .child(theme_preview_card(&active_ui, &active_term, cx))
            .child(setting_row(
                "UI Color Theme",
                "Select a built-in or imported theme for the workspace chrome.",
                div().w(SETTINGS_CONTROL_WIDTH).child(
                    Select::new(&self.ui_theme_select).control_md()
                        .accessibility_label("UI Color Theme"),
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Terminal Color Scheme",
                "Link the terminal ANSI palette to the UI theme or pick an independent terminal theme.",
                div().w(SETTINGS_CONTROL_WIDTH).child(
                    Select::new(&self.terminal_theme_select).control_md()
                        .accessibility_label("Terminal Color Scheme"),
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Custom Theme JSON",
                "Import a custom theme file or export the active theme as a JSON template.",
                row()
                    .gap(SPACE_SM)
                    .child(
                        ActionButton::with_icon(
                            "SettingsImportTheme",
                            "Import…",
                            IconName::FileDown,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.import_custom_theme(window, cx);
                        })),
                    )
                    .child(
                        ActionButton::with_icon(
                            "SettingsExportTheme",
                            "Export…",
                            IconName::FileUp,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.export_active_theme(window, cx);
                        })),
                    )
                    .when(is_custom_ui, |actions| {
                        actions.child(
                            ActionButton::danger(
                                "SettingsDeleteCustomTheme",
                                "Delete",
                                Some(IconName::Trash),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.delete_active_custom_theme(window, cx);
                            })),
                        )
                    }),
                cx,
            ))
            .child(div().pt(SPACE_SM).child(section_heading("Interface Typography", cx)))
            .child(setting_row(
                "UI Font Family",
                ui_font_desc,
                div().w(SETTINGS_CONTROL_WIDTH).child(
                    Select::new(&self.ui_font_select).control_md()
                        .accessibility_label("UI Font Family"),
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "UI Font Size",
                "Base interface text size (11.0–15.0 px, default 12.0 px).",
                ui_size_stepper,
                cx,
            ))
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> Div {
        let font_size = self.settings.font_size;
        let can_zoom_out = font_size > MIN_TERMINAL_FONT_SIZE + 0.01;
        let can_zoom_in = font_size < MAX_TERMINAL_FONT_SIZE - 0.01;
        let line_height = self.settings.terminal_line_height;
        let can_tighten_lh = line_height > MIN_TERMINAL_LINE_HEIGHT + 0.01;
        let can_loosen_lh = line_height < MAX_TERMINAL_LINE_HEIGHT - 0.01;
        let resolved_term_font = resolve_font_family(
            &self.settings.terminal_font_family,
            &self.system_fonts,
            DEFAULT_TERMINAL_FONT_FAMILY,
        );
        let term_font_desc = if resolved_term_font
            .eq_ignore_ascii_case(&self.settings.terminal_font_family)
        {
            "Monospace font for terminal cells, hostnames, and paths. Defaults to JetBrains Mono."
                .to_owned()
        } else {
            format!(
                "\"{}\" is not installed on this system — falling back to \"{resolved_term_font}\".",
                self.settings.terminal_font_family
            )
        };
        let font_stepper = stepper_control(
            "SettingsFontDec",
            "SettingsFontInc",
            format!("{} px", font_size.round() as u16),
            can_zoom_out,
            can_zoom_in,
            cx,
            |this, _, cx| {
                this.update_settings(cx, |s| {
                    s.font_size -= TERMINAL_FONT_ZOOM_STEP;
                });
            },
            |this, _, cx| {
                this.update_settings(cx, |s| {
                    s.font_size += TERMINAL_FONT_ZOOM_STEP;
                });
            },
        );

        let line_height_stepper = stepper_control(
            "SettingsLineHeightDec",
            "SettingsLineHeightInc",
            format!("{line_height:.2}×"),
            can_tighten_lh,
            can_loosen_lh,
            cx,
            |this, _, cx| {
                this.update_settings(cx, |s| {
                    s.terminal_line_height -= 0.05;
                });
            },
            |this, _, cx| {
                this.update_settings(cx, |s| {
                    s.terminal_line_height += 0.05;
                });
            },
        );

        let theme = cx.theme();
        let scrollback_control = row()
            .gap(SPACE_XS)
            .child(
                div()
                    .w(px(100.0))
                    .child(Input::new(&self.scrollback_input).control_md()),
            )
            .children(
                [(10_000usize, "10k"), (50_000, "50k"), (100_000, "100k")].map(
                    |(preset, label)| {
                        let active = self.settings.scrollback_lines == preset;
                        let border = if active { theme.ring } else { theme.border };
                        let bg = if active {
                            theme.popover
                        } else {
                            theme.background
                        };
                        let hover_bg = theme.popover;
                        let focus = theme.ring;
                        div()
                            .id(("SettingsScrollPreset", preset))
                            .control_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(CONTROL_RADIUS)
                            .border(HAIRLINE)
                            .border_color(border)
                            .bg(bg)
                            .text_size(CONTROL_MD_FONT_SIZE)
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active {
                                theme.foreground
                            } else {
                                theme.secondary_foreground
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).border_color(focus))
                            .focus_visible(move |s| s.border(FOCUS_RING_WIDTH).border_color(focus))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.scrollback_input.update(cx, |input, cx| {
                                    input.set_value(preset.to_string(), window, cx);
                                });
                                this.update_settings(cx, |s| s.scrollback_lines = preset);
                            }))
                            .child(label)
                    },
                ),
            );

        column()
            .gap(SPACE_MD)
            .child(section_heading("Terminal", cx))
            .child(setting_row(
                "Terminal Font Family",
                term_font_desc,
                div().w(SETTINGS_CONTROL_WIDTH).child(
                    Select::new(&self.terminal_font_select).control_md()
                        .accessibility_label("Terminal Font Family"),
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Font Size",
                "Global terminal font size (9–24 px). Also adjustable with Ctrl/Cmd + / − / 0.",
                font_stepper,
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Line Height",
                "Vertical line spacing multiplier (1.00×–1.60×, default 1.25×).",
                line_height_stepper,
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Font Ligatures",
                "Enable contextual alternates (e.g., ->, !=, ===) when supported by the terminal font.",
                Switch::new("SettingsFontLigatures")
                    .checked(self.settings.terminal_ligatures)
                    .accessibility_label("Font Ligatures")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.terminal_ligatures = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Cursor Style",
                "Default cursor shape used when the remote shell does not override it.",
                segmented_control(
                    "SettingsCursorStyle",
                    &[
                        ("Block", TerminalCursorStyle::Block),
                        ("Beam", TerminalCursorStyle::Beam),
                        ("Underline", TerminalCursorStyle::Underline),
                    ],
                    self.settings.cursor_style,
                    cx,
                    |value, this, _, cx| {
                        this.update_settings(cx, |s| s.cursor_style = value);
                    },
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Cursor Blink",
                "Blink the active terminal cursor while the pane is focused.",
                Switch::new("SettingsCursorBlink")
                    .checked(self.settings.cursor_blink)
                    .accessibility_label("Cursor Blink")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.cursor_blink = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Scrollback Lines",
                "Maximum lines retained per terminal pane (1,000–100,000).",
                scrollback_control,
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Copy on Select",
                "Automatically copy highlighted terminal text to the clipboard on mouse release.",
                Switch::new("SettingsCopyOnSelect")
                    .checked(self.settings.copy_on_select)
                    .accessibility_label("Copy on Select")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.copy_on_select = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Right-Click Paste",
                "Paste clipboard contents when right-clicking a terminal outside mouse-reporting apps.",
                Switch::new("SettingsRightClickPaste")
                    .checked(self.settings.right_click_paste)
                    .accessibility_label("Right-Click Paste")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.right_click_paste = *checked);
                    })),
                cx,
            ))
    }

    fn render_keyboard(&self, cx: &mut Context<Self>) -> Div {
        let ctrl_d_desc = if cfg!(target_os = "macos") {
            "Applies on Windows/Linux. On macOS, Cmd+D always splits and Ctrl+D always sends EOF."
        } else {
            "Choose whether Ctrl+D splits the active pane horizontally or sends shell EOF (Ctrl+Alt+D always sends EOF)."
        };
        let shortcuts = shortcut_cheatsheet(&self.settings);
        let ctrl_d_control = segmented_control(
            "SettingsCtrlDBehavior",
            &[
                ("Split Horizontal", CtrlDBehavior::SplitPaneHorizontal),
                ("Send Shell EOF", CtrlDBehavior::SendShellEof),
            ],
            self.settings.ctrl_d_behavior,
            cx,
            |value, this, _, cx| {
                this.update_settings(cx, |s| s.ctrl_d_behavior = value);
            },
        );
        let theme = cx.theme();

        column()
            .gap(SPACE_MD)
            .child(section_heading("Keyboard", cx))
            .child(setting_row(
                "Windows / Linux Ctrl+D",
                ctrl_d_desc,
                ctrl_d_control,
                cx,
            ))
            .child(separator(cx))
            .child(
                column()
                    .gap(SPACE_SM)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("Keyboard Shortcuts"),
                    )
                    .child(
                        column()
                            .rounded(RADIUS_MD)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .bg(theme.background)
                            .overflow_hidden()
                            .children(shortcuts.into_iter().enumerate().map(
                                |(idx, (action, keys))| {
                                    row()
                                        .px(SPACE_MD)
                                        .py(SPACE_XS)
                                        .justify_between()
                                        .gap(SPACE_SM)
                                        .when(idx > 0, |el| {
                                            el.border_t(HAIRLINE).border_color(theme.border)
                                        })
                                        .child(
                                            div()
                                                .text_color(theme.secondary_foreground)
                                                .child(action),
                                        )
                                        .child(
                                            mono(cx)
                                                .px(SPACE_XS)
                                                .py(px(1.0))
                                                .rounded(RADIUS_SM)
                                                .bg(theme.popover)
                                                .text_size(px(11.0))
                                                .text_color(theme.foreground)
                                                .child(keys),
                                        )
                                },
                            )),
                    ),
            )
    }

    fn render_ssh_sftp(&self, cx: &mut Context<Self>) -> Div {
        column()
            .gap(SPACE_MD)
            .child(section_heading("SSH & SFTP", cx))
            .child(setting_row(
                "SSH Keepalive Interval (seconds)",
                "Send keepalive probes every N seconds (0 disables keepalives). Applies to new connections.",
                div().w(px(104.0)).child(Input::new(&self.keepalive_input).control_md()),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Default SSH Port",
                "Pre-filled port for new hosts and ad-hoc Quick Connect destinations without :port.",
                div()
                    .w(px(104.0))
                    .child(Input::new(&self.default_port_input).control_md()),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Show Hidden Dotfiles by Default",
                "Show dotfiles (entries starting with '.') in the SFTP browser by default.",
                Switch::new("SettingsSftpShowHidden")
                    .checked(self.settings.sftp_show_hidden)
                    .accessibility_label("Show Hidden Dotfiles by Default")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.sftp_show_hidden = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "SFTP File Double-Click Action",
                "Choose whether double-clicking (or pressing Enter on) a remote file downloads it or opens it locally with edit-on-save.",
                segmented_control(
                    "SettingsSftpDoubleClick",
                    &[
                        ("Download", SftpDoubleClickAction::Download),
                        ("Edit Locally", SftpDoubleClickAction::EditLocally),
                    ],
                    self.settings.sftp_double_click_action,
                    cx,
                    |value, this, _, cx| {
                        this.update_settings(cx, |s| s.sftp_double_click_action = value);
                    },
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "SFTP Local Editor Command",
                "Optional command used by Edit Locally (e.g. code --wait). Leave empty to open with your OS default editor.",
                div()
                    .w(SETTINGS_CONTROL_WIDTH)
                    .child(Input::new(&self.sftp_editor_input).control_md()),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Confirm Before Closing Active SSH Tab",
                "Ask for confirmation before closing a tab that has a live SSH connection.",
                Switch::new("SettingsConfirmCloseTab")
                    .checked(self.settings.confirm_close_active_tab)
                    .accessibility_label("Confirm Before Closing Active SSH Tab")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.confirm_close_active_tab = *checked);
                    })),
                cx,
            ))
    }

    fn render_integrations(&self, cx: &mut Context<Self>) -> Div {
        column()
            .gap(SPACE_MD)
            .child(section_heading("Integrations", cx))
            .child(setting_row(
                "OSC 52 Remote Clipboard",
                "Allow remote apps (tmux, vim, neovim) to copy text to your local clipboard. Read is never permitted.",
                segmented_control(
                    "SettingsOsc52",
                    &[
                        ("Disabled", Osc52Mode::Disabled),
                        ("Allow Write", Osc52Mode::AllowWrite),
                    ],
                    self.settings.osc52_clipboard,
                    cx,
                    |value, this, _, cx| {
                        this.update_settings(cx, |s| s.osc52_clipboard = value);
                    },
                ),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "OSC 7 Auto-Follow SFTP Directory",
                "Automatically navigate the SFTP browser when your remote shell emits OSC 7 working directory updates.",
                Switch::new("SettingsOsc7Follow")
                    .checked(self.settings.osc7_follow_sftp)
                    .accessibility_label("OSC 7 Auto-Follow SFTP Directory")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.osc7_follow_sftp = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Visual Bell",
                "Briefly pulse the terminal pane border (or background tab indicator) when the remote shell rings BEL.",
                Switch::new("SettingsVisualBell")
                    .checked(self.settings.visual_bell)
                    .accessibility_label("Visual Bell")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.visual_bell = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Audible Bell",
                "Play the OS system alert sound when the remote shell rings BEL (rate-limited, opt-in).",
                Switch::new("SettingsAudibleBell")
                    .checked(self.settings.audible_bell)
                    .accessibility_label("Audible Bell")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.audible_bell = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child({
                let logs_dir = self.logs_dir.clone();
                let log_path_display = logs_dir.display().to_string();
                setting_row(
                    "Diagnostic Logs",
                    format!("Daily rotating logs stored in {log_path_display}"),
                    ActionButton::with_icon(
                        "SettingsOpenLogsFolder",
                        "Open Logs Folder",
                        IconName::Folder,
                        false,
                        cx,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let target = logs_dir.clone();
                        cx.background_executor()
                            .spawn(async move {
                                open_logs_folder(&target);
                            })
                            .detach();
                    })),
                    cx,
                )
            })
    }
}

fn open_logs_folder(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.render_category(cx);
        let theme = cx.theme();
        let active_category = self.category;

        column()
            .id("SettingsModal")
            .key_context("WorkspaceOverlay")
            .track_focus(&self.focus)
            .w(px(780.0))
            .h(px(580.0))
            .max_w_full()
            .max_h_full()
            .rounded(RADIUS_LG)
            .border(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .overflow_hidden()
            .text_size(theme.font_size)
            .line_height(BODY_LINE)
            .text_color(theme.foreground)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .id("SettingsHeader")
                    .h(px(48.0))
                    .px(SPACE_LG)
                    .justify_between()
                    .flex_shrink_0()
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(icon(IconName::Settings, theme.primary))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(14.0))
                                    .child("Settings"),
                            ),
                    )
                    .child(
                        icon_button("CloseSettings", IconName::X, theme.secondary_foreground, cx)
                            .tooltip(|window, cx| {
                                Tooltip::new("Close Settings (Esc)").build(window, cx)
                            })
                            .on_click(cx.listener(|_, _, window, cx| {
                                cx.emit(SettingsModalEvent::Closed);
                                window.dispatch_action(Box::new(CloseOverlay), cx);
                            })),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        column()
                            .id("SettingsCategoryRail")
                            .w(px(184.0))
                            .flex_shrink_0()
                            .overflow_y_scroll()
                            .p(SPACE_SM)
                            .gap(SPACE_XS)
                            .bg(theme.sidebar)
                            .border_r(HAIRLINE)
                            .border_color(theme.border)
                            .children(SettingsCategory::ALL.into_iter().map(|cat| {
                                let selected = cat == active_category;
                                let hover = theme.popover;
                                let focus = theme.ring;
                                row()
                                    .id(("SettingsCat", cat as usize))
                                    .control_md()
                                    .gap(SPACE_SM)
                                    .rounded(CONTROL_RADIUS)
                                    .border(HAIRLINE)
                                    .border_color(if selected {
                                        theme.border
                                    } else {
                                        Hsla::transparent_black()
                                    })
                                    .when(selected, |el| el.bg(theme.popover))
                                    .when(!selected, |el| el.hover(move |s| s.bg(hover)))
                                    .focus_visible(move |s| {
                                        s.border(FOCUS_RING_WIDTH).border_color(focus)
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.history.visit(&this.category, &cat);
                                        this.category = cat;
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        cat.icon(),
                                        if selected {
                                            theme.primary
                                        } else {
                                            theme.secondary_foreground
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(CONTROL_MD_FONT_SIZE)
                                            .text_color(if selected {
                                                theme.foreground
                                            } else {
                                                theme.secondary_foreground
                                            })
                                            .when(selected, |el| el.font_weight(FontWeight::MEDIUM))
                                            .child(cat.label()),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .id("SettingsContentScroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(SPACE_LG)
                            .child(content),
                    ),
            )
            .child(
                row()
                    .id("SettingsFooter")
                    .h(px(54.0))
                    .px(SPACE_LG)
                    .gap(SPACE_MD)
                    .flex_shrink_0()
                    .justify_between()
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(match &self.status_banner {
                                Some((_, true)) => theme.danger,
                                Some((_, false)) => theme.success,
                                None => theme.muted_foreground,
                            })
                            .child(
                                self.status_banner
                                    .as_ref()
                                    .map(|(msg, _)| msg.clone())
                                    .unwrap_or_else(|| {
                                        "Saved automatically to your encrypted local vault.".into()
                                    }),
                            ),
                    )
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .flex_shrink_0()
                            .when_else(
                                self.confirm_reset,
                                |bar| {
                                    bar.child(
                                        ActionButton::element(
                                            "CancelResetSettings",
                                            "Cancel",
                                            false,
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.confirm_reset = false;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        ActionButton::danger(
                                            "ConfirmResetSettings",
                                            "Confirm Reset",
                                            None,
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.reset_defaults(window, cx);
                                            }),
                                        ),
                                    )
                                },
                                |bar| {
                                    bar.child(
                                        ActionButton::styled(
                                            "ResetSettings",
                                            "Reset Defaults",
                                            None,
                                            ButtonVariant::Ghost,
                                            ButtonSize::Standard,
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.confirm_reset = true;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                },
                            )
                            .child(
                                ActionButton::element("DoneSettings", "Done", true, cx).on_click(
                                    cx.listener(|_, _, window, cx| {
                                        cx.emit(SettingsModalEvent::Closed);
                                        window.dispatch_action(Box::new(CloseOverlay), cx);
                                    }),
                                ),
                            ),
                    ),
            )
    }
}

pub(super) fn section_heading(title: &'static str, cx: &App) -> Div {
    div()
        .pb(SPACE_XS)
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(title)
}

pub(super) fn setting_row(
    title: &'static str,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    row()
        .w_full()
        .min_h(SETTING_ROW_MIN_HEIGHT)
        .py(SPACE_XS)
        .justify_between()
        .gap(SPACE_LG)
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(CONTROL_MD_FONT_SIZE)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.secondary_foreground)
                        .child(description.into()),
                ),
        )
        .child(
            row()
                .flex_shrink_0()
                .min_h(CONTROL_MD_HEIGHT)
                .child(control),
        )
}

#[allow(clippy::too_many_arguments)]
fn stepper_control(
    dec_id: &'static str,
    inc_id: &'static str,
    value_label: impl Into<SharedString>,
    can_dec: bool,
    can_inc: bool,
    cx: &mut Context<SettingsModal>,
    on_dec: impl Fn(&mut SettingsModal, &mut Window, &mut Context<SettingsModal>) + 'static,
    on_inc: impl Fn(&mut SettingsModal, &mut Window, &mut Context<SettingsModal>) + 'static,
) -> Div {
    let step = |id, glyph, enabled| {
        ActionButton::styled(
            id,
            "",
            Some(glyph),
            if enabled {
                ButtonVariant::Secondary
            } else {
                ButtonVariant::Disabled
            },
            ButtonSize::Standard,
            cx,
        )
        .size(CONTROL_MD_HEIGHT)
        .px_0()
    };
    row()
        .gap(SPACE_XS)
        .flex_shrink_0()
        .child(
            step(dec_id, IconName::Minus, can_dec).when(can_dec, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| on_dec(this, window, cx)))
            }),
        )
        .child(
            mono(cx)
                .w(px(64.0))
                .text_center()
                .text_size(CONTROL_MD_FONT_SIZE)
                .text_color(cx.theme().foreground)
                .child(value_label.into()),
        )
        .child(
            step(inc_id, IconName::Plus, can_inc).when(can_inc, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| on_inc(this, window, cx)))
            }),
        )
}

pub(super) fn segmented_control<T: Copy + Eq + 'static>(
    id: &'static str,
    options: &[(&'static str, T)],
    current: T,
    cx: &mut Context<SettingsModal>,
    on_select: impl Fn(T, &mut SettingsModal, &mut Window, &mut Context<SettingsModal>) + Copy + 'static,
) -> Div {
    row()
        .gap(SPACE_XS)
        .children(options.iter().enumerate().map(|(index, &(label, value))| {
            let selected = value == current;
            ActionButton::styled(
                (id, index),
                label,
                None,
                if selected {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                },
                ButtonSize::Standard,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if !selected {
                    on_select(value, this, window, cx);
                }
            }))
        }))
}

fn shortcut_cheatsheet(settings: &AppSettings) -> Vec<(&'static str, &'static str)> {
    if cfg!(target_os = "macos") {
        vec![
            ("Quick Connect / New Tab", "Cmd+K / Cmd+T"),
            ("Open Hosts / Vault Page", "Cmd+Shift+H"),
            ("Open Settings", "Cmd+,"),
            ("Toggle Host Sidebar", "Cmd+B"),
            ("Toggle SFTP Browser", "Cmd+Shift+E"),
            ("Split Pane Horizontally", "Cmd+D"),
            ("Split Pane Vertically", "Cmd+Shift+D"),
            ("Toggle Broadcast Input (Split Panes)", "Cmd+Shift+B"),
            ("Close Active Pane / Tab", "Cmd+W"),
            ("Search Scrollback", "Cmd+F"),
            ("Reconnect Active Pane", "Cmd+R"),
            (
                "Terminal Font Zoom In / Out / Reset",
                "Cmd+= / Cmd+- / Cmd+0",
            ),
            ("Copy / Paste in Terminal", "Cmd+C / Cmd+V"),
            ("Focus Neighbor Split Pane", "Alt+Shift+Arrows"),
            ("Next / Previous Tab", "Ctrl+Tab / Ctrl+Shift+Tab"),
            ("Send Shell EOF", "Ctrl+D"),
            ("Toggle Dark / Light Theme", "Cmd+Shift+L"),
        ]
    } else {
        let split_h = match settings.ctrl_d_behavior {
            CtrlDBehavior::SplitPaneHorizontal => "Ctrl+D",
            CtrlDBehavior::SendShellEof => "Ctrl+Alt+H / Header",
        };
        let eof = match settings.ctrl_d_behavior {
            CtrlDBehavior::SplitPaneHorizontal => "Ctrl+Alt+D",
            CtrlDBehavior::SendShellEof => "Ctrl+D / Ctrl+Alt+D",
        };
        vec![
            ("Quick Connect / New Tab", "Ctrl+Shift+K / Ctrl+Shift+T"),
            ("Open Hosts / Vault Page", "Ctrl+Shift+H"),
            ("Open Settings", "Ctrl+,"),
            ("Toggle Host Sidebar", "Ctrl+B / Ctrl+Alt+B"),
            ("Toggle SFTP Browser", "Ctrl+Shift+E"),
            ("Split Pane Horizontally", split_h),
            ("Split Pane Vertically", "Ctrl+Shift+D"),
            ("Toggle Broadcast Input (Split Panes)", "Ctrl+Shift+B"),
            ("Close Active Pane / Tab", "Ctrl+Shift+W"),
            ("Search Scrollback", "Ctrl+Shift+F"),
            ("Reconnect Active Pane", "Ctrl+Shift+R"),
            (
                "Terminal Font Zoom In / Out / Reset",
                "Ctrl+= / Ctrl+- / Ctrl+0",
            ),
            ("Copy / Paste in Terminal", "Ctrl+Shift+C / Ctrl+Shift+V"),
            ("Focus Neighbor Split Pane", "Alt+Shift+Arrows"),
            ("Next / Previous Tab", "Ctrl+Tab / Ctrl+Shift+Tab"),
            ("Send Shell EOF", eof),
            ("Toggle Dark / Light Theme", "Ctrl+Shift+L"),
        ]
    }
}

fn build_ui_theme_options(settings: &AppSettings) -> (Vec<String>, Vec<SharedString>, usize) {
    let themes = all_themes(&settings.custom_themes);
    let mut ids = Vec::with_capacity(themes.len());
    let mut labels = Vec::with_capacity(themes.len());
    for theme in themes {
        let label = if is_builtin_theme_id(&theme.id) {
            theme.name
        } else {
            format!("{} (Custom)", theme.name)
        };
        ids.push(theme.id);
        labels.push(label.into());
    }
    let selected = ids
        .iter()
        .position(|id| id == &settings.ui_theme_id)
        .unwrap_or(0);
    (ids, labels, selected)
}

fn build_terminal_theme_options(
    settings: &AppSettings,
) -> (Vec<Option<String>>, Vec<SharedString>, usize) {
    let themes = all_themes(&settings.custom_themes);
    let mut ids = Vec::with_capacity(themes.len() + 1);
    let mut labels = Vec::with_capacity(themes.len() + 1);
    ids.push(None);
    labels.push("Follow UI Theme".into());
    for theme in themes {
        let label = if is_builtin_theme_id(&theme.id) {
            theme.name
        } else {
            format!("{} (Custom)", theme.name)
        };
        ids.push(Some(theme.id));
        labels.push(label.into());
    }
    let selected = match &settings.terminal_theme_id {
        None => 0,
        Some(target) => ids
            .iter()
            .position(|id| id.as_deref() == Some(target.as_str()))
            .unwrap_or(0),
    };
    (ids, labels, selected)
}

fn build_font_options(
    current: &str,
    bundled_default: &str,
    installed: &[String],
) -> (Vec<String>, Vec<SharedString>, usize) {
    let mut values = Vec::with_capacity(installed.len() + 2);
    let mut labels = Vec::with_capacity(installed.len() + 2);
    values.push(bundled_default.to_owned());
    labels.push(format!("{bundled_default} (Bundled)").into());

    let trimmed = current.trim();
    let current_in_installed = trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case(bundled_default)
        || installed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(trimmed));
    if !current_in_installed {
        values.push(trimmed.to_owned());
        labels.push(format!("{trimmed} (fallback: {bundled_default})").into());
    }

    for font in installed {
        if font.eq_ignore_ascii_case(bundled_default) {
            continue;
        }
        values.push(font.clone());
        labels.push(font.clone().into());
    }

    let selected = if trimmed.is_empty() {
        0
    } else {
        values
            .iter()
            .position(|name| name.eq_ignore_ascii_case(trimmed))
            .unwrap_or(0)
    };
    (values, labels, selected)
}

fn theme_preview_card(ui_theme: &ThemeDefinition, term_theme: &ThemeDefinition, cx: &App) -> Div {
    let chrome = ui_theme.chrome;
    let term = term_theme.terminal;
    column()
        .w_full()
        .rounded(RADIUS_MD)
        .border(HAIRLINE)
        .border_color(rgb(chrome.border_subtle))
        .bg(rgb(chrome.bg_window))
        .overflow_hidden()
        .child(
            row()
                .h(px(26.0))
                .px(SPACE_SM)
                .gap(SPACE_SM)
                .bg(rgb(chrome.bg_sidebar))
                .border_b(HAIRLINE)
                .border_color(rgb(chrome.border_subtle))
                .child(
                    row()
                        .gap(px(5.0))
                        .child(
                            div()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(rgb(chrome.status_error)),
                        )
                        .child(
                            div()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(rgb(chrome.status_warning)),
                        )
                        .child(
                            div()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(rgb(chrome.status_connected)),
                        ),
                )
                .child(
                    div()
                        .px(SPACE_SM)
                        .h(px(18.0))
                        .flex()
                        .items_center()
                        .rounded(RADIUS_SM)
                        .bg(rgb(chrome.bg_elevated))
                        .border(HAIRLINE)
                        .border_color(rgb(chrome.border_focus))
                        .text_size(px(10.0))
                        .text_color(rgb(chrome.text_primary))
                        .child(ui_theme.name.clone()),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(chrome.text_muted))
                        .child(format!("Terminal: {}", term_theme.name)),
                ),
        )
        .child(
            column()
                .p(SPACE_SM)
                .gap(SPACE_XS)
                .bg(rgb(term.background))
                .child(
                    row()
                        .gap(SPACE_XS)
                        .child(
                            mono(cx)
                                .text_size(px(11.0))
                                .text_color(rgb(term.ansi[2]))
                                .child("ops@prod-01"),
                        )
                        .child(
                            mono(cx)
                                .text_size(px(11.0))
                                .text_color(rgb(term.ansi[4]))
                                .child("~/deploy"),
                        )
                        .child(
                            mono(cx)
                                .text_size(px(11.0))
                                .text_color(rgb(term.foreground))
                                .child("$ git status --short"),
                        )
                        .child(div().w(px(6.0)).h(px(12.0)).bg(rgb(term.cursor))),
                )
                .child(
                    row()
                        .gap(SPACE_SM)
                        .child(
                            mono(cx)
                                .text_size(px(11.0))
                                .text_color(rgb(term.ansi[1]))
                                .child("M Cargo.toml"),
                        )
                        .child(
                            mono(cx)
                                .text_size(px(11.0))
                                .text_color(rgb(term.ansi[3]))
                                .child("?? deploy.sh"),
                        )
                        .child(
                            mono(cx)
                                .text_size(px(11.0))
                                .text_color(rgb(term.ansi[6]))
                                .child("-> ready"),
                        ),
                )
                .child(row().pt(px(2.0)).gap(px(4.0)).children((0..16).map(|idx| {
                    div()
                        .w(px(14.0))
                        .h(px(8.0))
                        .rounded(px(2.0))
                        .bg(rgb(term.ansi[idx]))
                }))),
        )
}
