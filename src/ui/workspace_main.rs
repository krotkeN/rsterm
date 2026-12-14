pub(super) mod management;
mod splits;
mod ssh;

use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, ThemeMode, WindowExt as _,
    input::{InputEvent, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    host::{Host, HostPlacement, HostRecord, RecordId, Saved},
    navigation::{History, HistoryDirection},
    panes::{Direction, PaneId, PaneTree, SplitAxis},
    responsive::{StatusBarLayout, TitleBarLayout},
    settings::{
        AppSettings, AppThemePreference, CtrlDAction, DEFAULT_SFTP_BOTTOM_HEIGHT,
        DEFAULT_SFTP_PANE_SIZE, DEFAULT_SIDEBAR_WIDTH, SftpDockSide, clamp_sftp_pane_size,
        clamp_sidebar_width,
    },
    theme::{DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID},
    window::{
        DEFAULT_TERMINAL_FONT_SIZE, Rect, TERMINAL_FONT_ZOOM_STEP, WindowMode, WindowState,
        clamp_terminal_font_size,
    },
};
use rsterm::ssh::{
    runtime::{ConnectionState, SshClient},
    terminal::{CellPosition, SearchQuery, TerminalCommand, TerminalOptions},
};
use rsterm::storage::{
    ssh_config::load_default_config,
    vault::{SecretChange, VaultSnapshot},
};

use crate::app::{
    AcceptSshPrompt, AddHost, CloseOverlay, CloseSession, ConnectSelectedHost, EditFailedAuth,
    EditHost, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, ImportSshConfig,
    NavigateBack, NavigateForward, NextSession, OpenSettings, PreviousSession, ReconnectActivePane,
    ShowHostKeyPreview, SplitHorizontal, SplitVertical, TerminalZoomIn, TerminalZoomOut,
    TerminalZoomReset, ToggleHostSidebar, ToggleQuickConnect, ToggleSftpPane, ToggleTerminalSearch,
    ToggleTheme, WORKSPACE_CONTEXT, mouse_history,
};
use crate::theme::{
    self,
    metrics::{STATUS_BAR_HEIGHT, TITLE_TAB_BAR_HEIGHT, TOOLBAR_CONTROL_HEIGHT},
    tokens::{RADIUS_LG, RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS},
};
use crate::ui::{
    BODY_LINE, HAIRLINE, column,
    components::{ActionButton, TabItem, TabItemState},
    dot,
    host_editor_drawer::{HostEditorContext, HostEditorDrawer},
    host_sidebar::HostSidebar,
    icon, icon_button, mono,
    quick_connect::{PaletteChoice, QuickConnectPalette},
    row, separator,
    settings_modal::{SettingsModal, SettingsModalEvent},
    sftp_pane::SftpPane,
    states::{ConnectionErrorBanner, EmptyVaultState, HostKeyVerifyDialog, StatesReference},
    terminal_pane::{TerminalPane, TerminalViewport},
    v_separator,
    vault_worker::VaultWorker,
};
use management::{LiveTunnel, ManagementEditor, ManagementRow, RecordAction, SidebarView};
use splits::SessionPane;

const TRAFFIC_LIGHT_INSET: Pixels = px(78.0);
const WINDOWS_CAPTION_WIDTH: Pixels = px(46.0);
const CAPTION_ICON_SIZE: Pixels = px(12.0);
const WINDOW_DRAG_THRESHOLD: Pixels = px(3.0);

#[derive(Clone, Copy)]
enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PaneResizeTarget {
    Sidebar,
    SftpRight,
    SftpBottom,
}

#[derive(Clone, Copy)]
struct ActivePaneResize {
    target: PaneResizeTarget,
    start_pos: f32,
    start_size: f32,
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct TerminalContextMenuState {
    pub pane_id: PaneId,
    pub position: Point<Pixels>,
    pub has_selection: bool,
    pub connected: bool,
    pub can_clear_scrollback: bool,
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct PaneOverflowMenuState {
    pub pane_id: Option<PaneId>,
    pub position: Point<Pixels>,
    pub open: bool,
    pub connected: bool,
    pub show_search: bool,
    pub show_snippets: bool,
    pub show_splits: bool,
}

enum Overlay {
    None,
    QuickConnect,
    HostEditor(Entity<HostEditorDrawer>),
    HostKey(Entity<HostEditorDrawer>),
    Management(Entity<ManagementEditor>),
    Settings {
        modal: Entity<SettingsModal>,
        _subscription: Subscription,
    },
    ConfirmCloseTab(usize),
    TerminalContextMenu(TerminalContextMenuState),
    PaneOverflowMenu(PaneOverflowMenuState),
}

#[derive(Clone, PartialEq)]
enum TabTarget {
    Saved(RecordId),
    AdHoc(Box<Host>),
}

struct SessionTab {
    id: usize,
    target: TabTarget,
    tree: PaneTree,
    panes: Vec<SessionPane>,
    active_pane: PaneId,
    sftp: Entity<SftpPane>,
    tunnels: Vec<LiveTunnel>,
}

pub struct WorkspaceMain {
    sidebar_open: bool,
    sftp_open: bool,
    states_preview: bool,
    overlay: Overlay,
    tabs: Vec<SessionTab>,
    next_tab: usize,
    active_tab: Option<usize>,
    ssh: SshClient,
    probe: Option<ssh::Probe>,
    prompts: VecDeque<ssh::PendingPrompt>,
    prompt_focus: FocusHandle,
    sidebar_focus: FocusHandle,
    sidebar_selection: Option<RecordId>,
    sidebar_history: History<SidebarView>,
    viewport: TerminalViewport,
    pub(super) split_bounds: Rc<Cell<Option<Size<Pixels>>>>,
    workspace_split_size: Rc<Cell<Option<Size<Pixels>>>>,
    active_pane_resize: Option<ActivePaneResize>,
    logs_dir: PathBuf,
    pub(super) system_fonts: Vec<String>,
    pub(super) settings: AppSettings,
    pub(super) cursor_blink_on: bool,
    cursor_blink_task: Option<Task<()>>,
    pub(super) bell_pane: Option<PaneId>,
    bell_task: Option<Task<()>>,
    pub(super) bell_tabs: HashSet<usize>,
    last_audible_bell: Option<Instant>,
    pub(super) scrollbar_active_pane: Option<PaneId>,
    scrollbar_hide_task: Option<Task<()>>,
    drag_autoscroll_task: Option<Task<()>>,
    pub(super) search_open: bool,
    pub(super) search_case_sensitive: bool,
    pub(super) search_input: Entity<InputState>,
    terminal_feedback: Option<&'static str>,
    terminal_focus: FocusHandle,
    overlay_focus: FocusHandle,
    host_filter: Entity<InputState>,
    command_input: Entity<InputState>,
    palette_selection: usize,
    palette_scroll: ScrollHandle,
    tab_scroll: ScrollHandle,
    titlebar_press: Option<Point<Pixels>>,
    _input_subscriptions: [Subscription; 3],
    _window_bounds_subscription: Subscription,
    last_window_state: Option<WindowState>,
    window_save_task: Option<Task<()>>,
    vault: VaultSnapshot,
    worker: VaultWorker,
    vault_ready: bool,
    vault_busy: bool,
    notice: Option<(String, bool)>,
    collapsed_folders: HashSet<RecordId>,
    ungrouped_collapsed: bool,
    sidebar_view: SidebarView,
    confirm_record: Option<RecordAction>,
    management_selection: Option<ManagementRow>,
    expanded_known_key: Option<RecordId>,
    run_snippets: bool,
    broadcast_snippets: bool,
}

impl WorkspaceMain {
    pub fn new(
        states_preview: bool,
        vault_path: Option<PathBuf>,
        settings: AppSettings,
        ssh: SshClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal_focus = cx.focus_handle();
        let initial_focus = terminal_focus.clone();
        window.on_next_frame(move |window, cx| initial_focus.focus(window, cx));
        let host_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter hosts or tags…"));
        let command_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("ssh user@host or search…"));
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal…"));
        let subscriptions = [
            cx.subscribe_in(
                &host_filter,
                window,
                |workspace, _, event, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => {
                        workspace.connect_sidebar_selection(window, cx)
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&command_input, window, |this, _, event, window, cx| {
                if !matches!(this.overlay, Overlay::QuickConnect) {
                    return;
                }
                match event {
                    InputEvent::Change => this.reset_palette_selection(cx),
                    InputEvent::PressEnter { .. } => {
                        let query = this.command_input.read(cx).value();
                        let results = QuickConnectPalette::results(
                            &query,
                            &this.vault,
                            this.settings.default_ssh_port,
                        );
                        let index = this.palette_selection.min(results.len().saturating_sub(1));
                        if let Some(result) = results.into_iter().nth(index) {
                            this.activate_palette(result.choice, window, cx);
                        }
                    }
                    _ => {}
                }
            }),
            cx.subscribe_in(&search_input, window, |this, _, event, _, cx| {
                if !this.search_open {
                    return;
                }
                match event {
                    InputEvent::Change => this.push_terminal_search(cx),
                    InputEvent::PressEnter { secondary, shift } => {
                        this.step_terminal_search(!(*secondary || *shift), cx);
                    }
                    _ => {}
                }
            }),
        ];
        let window_bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.schedule_window_state_save(window, cx);
        });
        let logs_dir = crate::logs_dir(vault_path.as_deref());
        let system_fonts = cx.text_system().all_font_names();
        let worker = if states_preview {
            VaultWorker::default()
        } else {
            VaultWorker::start(vault_path)
        };
        if !states_preview {
            let weak = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = weak.update(cx, |workspace, _| {
                    workspace.save_window_state_on_close(window);
                });
                true
            });
        }
        let settings = settings.normalized();
        let mut workspace = Self {
            sidebar_open: if states_preview {
                true
            } else {
                settings.sidebar_open
            },
            sftp_open: if states_preview {
                true
            } else {
                settings.sftp_open
            },
            states_preview,
            overlay: Overlay::None,
            tabs: Vec::new(),
            next_tab: 0,
            active_tab: None,
            ssh,
            probe: None,
            prompts: VecDeque::new(),
            prompt_focus: cx.focus_handle(),
            sidebar_focus: cx.focus_handle(),
            sidebar_selection: None,
            sidebar_history: History::default(),
            viewport: TerminalViewport::default(),
            split_bounds: Rc::new(Cell::new(None)),
            workspace_split_size: Rc::new(Cell::new(None)),
            active_pane_resize: None,
            logs_dir,
            system_fonts,
            settings: settings.clone(),
            cursor_blink_on: true,
            cursor_blink_task: None,
            bell_pane: None,
            bell_task: None,
            bell_tabs: HashSet::new(),
            last_audible_bell: None,
            scrollbar_active_pane: None,
            scrollbar_hide_task: None,
            drag_autoscroll_task: None,
            search_open: false,
            search_case_sensitive: false,
            search_input,
            terminal_feedback: None,
            terminal_focus,
            overlay_focus: cx.focus_handle(),
            host_filter,
            command_input,
            palette_selection: 0,
            palette_scroll: ScrollHandle::new(),
            tab_scroll: ScrollHandle::new(),
            titlebar_press: None,
            _input_subscriptions: subscriptions,
            _window_bounds_subscription: window_bounds_subscription,
            last_window_state: None,
            window_save_task: None,
            vault: if states_preview {
                StatesReference::vault()
            } else {
                VaultSnapshot::default()
            },
            worker,
            vault_ready: false,
            vault_busy: false,
            notice: None,
            collapsed_folders: HashSet::new(),
            ungrouped_collapsed: false,
            sidebar_view: if states_preview {
                SidebarView::Hosts
            } else {
                SidebarView::from_section(settings.workspace.active_sidebar_view)
            },
            confirm_record: None,
            management_selection: None,
            expanded_known_key: None,
            run_snippets: false,
            broadcast_snippets: false,
        };
        workspace
            .ssh
            .set_terminal_options(TerminalOptions::from(&workspace.settings));
        workspace.sync_cursor_blink_timer(cx);
        if !states_preview {
            workspace.load_vault(cx);
        }
        workspace
    }

    fn schedule_window_state_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.states_preview {
            return;
        }
        let state = window_state_from_gpui(window.window_bounds());
        if !state.is_valid() || self.last_window_state == Some(state) {
            return;
        }
        self.last_window_state = Some(state);
        let worker = self.worker.clone();
        self.window_save_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = worker
                .request(move |vault| {
                    vault
                        .save_window_state(&state)
                        .map_err(|error| error.to_string())
                })
                .await;
        }));
    }

    fn save_window_state_on_close(&mut self, window: &Window) {
        if self.states_preview {
            return;
        }
        let state = window_state_from_gpui(window.window_bounds());
        self.window_save_task = None;
        self.last_window_state = Some(state);
        if state.is_valid() {
            let _ = self.worker.run_blocking(move |vault| {
                vault
                    .save_window_state(&state)
                    .map_err(|error| error.to_string())
            });
        }
    }

    fn load_vault(&mut self, cx: &mut Context<Self>) {
        if self.vault_busy {
            return;
        }
        self.vault_busy = true;
        self.notice = None;
        cx.notify();
        let task = self
            .worker
            .request(|vault| vault.snapshot().map_err(|error| error.to_string()));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.vault_busy = false;
                workspace.replace_snapshot(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        if self.states_preview || self.vault_busy {
            return;
        }
        self.vault_busy = true;
        self.notice = None;
        cx.notify();
        let task = self.worker.request(|vault| {
            let hosts = load_default_config().map_err(|error| error.to_string())?;
            let report = vault
                .import_hosts(hosts)
                .map_err(|error| error.to_string())?;
            let snapshot = vault.snapshot().map_err(|error| error.to_string());
            Ok((report, snapshot))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.vault_busy = false;
                match result {
                    Ok((report, snapshot)) => {
                        workspace.notice = Some((
                            format!(
                                "Imported {} {} · {} already saved.",
                                report.added,
                                if report.added == 1 { "host" } else { "hosts" },
                                report.skipped
                            ),
                            false,
                        ));
                        workspace.replace_snapshot(snapshot);
                    }
                    Err(error) => workspace.notice = Some((error, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn replace_snapshot(&mut self, result: Result<VaultSnapshot, String>) {
        match result {
            Ok(mut snapshot) => {
                if self.vault_ready {
                    snapshot.recent.clone_from(&self.vault.recent);
                    snapshot
                        .recent
                        .retain(|id| snapshot.hosts.iter().any(|entry| entry.id == *id));
                }
                self.vault = snapshot;
                self.vault_ready = true;
            }
            Err(error) => self.notice = Some((error, true)),
        }
    }

    pub(super) fn editor_saved(
        &mut self,
        snapshot: Result<VaultSnapshot, String>,
        removed: Option<RecordId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        self.replace_snapshot(snapshot);
        if let Some(id) = removed {
            if self.sidebar_selection == Some(id) {
                self.sidebar_selection = None;
            }
            self.tabs.retain(|tab| tab.target != TabTarget::Saved(id));
            let removed_panes: Vec<_> = self
                .tabs
                .iter()
                .flat_map(|tab| {
                    tab.panes.iter().filter_map(move |pane| {
                        (pane.target == TabTarget::Saved(id)).then_some((tab.id, pane.id))
                    })
                })
                .collect();
            for (tab, pane) in removed_panes {
                self.close_pane_in_tab(tab, pane, window, cx);
            }
            self.prune_prompts(window, cx);
            if !self.tabs.iter().any(|tab| Some(tab.id) == self.active_tab) {
                self.active_tab = self.tabs.last().map(|tab| tab.id);
            }
        }
        self.close_overlay(window, cx);
    }

    pub(super) fn saved_host(&self, id: RecordId) -> Option<&Saved<HostRecord>> {
        self.vault.hosts.iter().find(|host| host.id == id)
    }

    fn tab_host<'a>(&'a self, tab: &'a SessionTab) -> Option<&'a Host> {
        self.host_for_target(&tab.target)
    }

    fn host_for_target<'a>(&'a self, target: &'a TabTarget) -> Option<&'a Host> {
        match target {
            TabTarget::Saved(id) => self.saved_host(*id).map(|host| &host.value.host),
            TabTarget::AdHoc(host) => Some(host),
        }
    }

    fn selected_host(&self) -> Option<RecordId> {
        let tab = self
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == self.active_tab)?;
        match tab.pane().target {
            TabTarget::Saved(id) => Some(id),
            TabTarget::AdHoc(_) => None,
        }
    }

    pub(super) fn highlight_saved_host(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_selection = Some(id);
        self.sidebar_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn sidebar_host_is_selected(&self, id: RecordId) -> bool {
        self.sidebar_selection == Some(id)
    }

    fn remember_host(&mut self, id: RecordId, cx: &mut Context<Self>) {
        self.vault.recent.retain(|recent| *recent != id);
        self.vault.recent.insert(0, id);
        let task = self
            .worker
            .request(move |vault| vault.mark_host_used(id).map_err(|error| error.to_string()));
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                let _ = this.update(cx, |workspace, cx| {
                    workspace.notice = Some((error, true));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn adjust_terminal_font_size(
        &mut self,
        delta: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_terminal_font_size(self.settings.font_size + delta, window, cx);
    }

    fn reset_terminal_font_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_terminal_font_size(DEFAULT_TERMINAL_FONT_SIZE, window, cx);
    }

    fn set_terminal_font_size(&mut self, size: f32, window: &mut Window, cx: &mut Context<Self>) {
        let clamped = clamp_terminal_font_size(size);
        if (clamped - self.settings.font_size).abs() < f32::EPSILON {
            return;
        }
        let mut next = self.settings.clone();
        next.font_size = clamped;
        self.apply_settings(next, true, window, cx);
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Overlay::Settings { .. } = &self.overlay {
            self.close_overlay(window, cx);
            return;
        }
        if matches!(
            self.overlay,
            Overlay::HostEditor(_) | Overlay::HostKey(_) | Overlay::Management(_)
        ) {
            return;
        }
        let settings = self.settings.clone();
        let logs_dir = self.logs_dir.clone();
        let system_fonts = self.system_fonts.clone();
        let modal = cx.new(|cx| SettingsModal::new(settings, logs_dir, system_fonts, window, cx));
        let subscription =
            cx.subscribe_in(&modal, window, |this, _, event, window, cx| match event {
                SettingsModalEvent::Changed(next) => {
                    this.apply_settings(next.clone(), false, window, cx);
                }
                SettingsModalEvent::Closed => {}
            });
        self.overlay = Overlay::Settings {
            modal,
            _subscription: subscription,
        };
        cx.notify();
    }

    fn apply_settings(
        &mut self,
        next: AppSettings,
        sync_modal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = next.normalized();
        let theme_changed = self.settings.theme != next.theme
            || self.settings.ui_theme_id != next.ui_theme_id
            || self.settings.custom_themes != next.custom_themes
            || self.settings.ui_font_family != next.ui_font_family
            || (self.settings.ui_font_size - next.ui_font_size).abs() > f32::EPSILON
            || self.settings.terminal_font_family != next.terminal_font_family;
        let show_hidden_changed = self.settings.sftp_show_hidden != next.sftp_show_hidden;
        let sftp_opened = !self.sftp_open && next.sftp_open;
        let term_opts_changed =
            TerminalOptions::from(&self.settings) != TerminalOptions::from(&next);
        self.settings = next.clone();
        if !self.states_preview {
            self.sidebar_open = self.settings.sidebar_open;
            self.sftp_open = self.settings.sftp_open;
            let allowed_view =
                SidebarView::from_section(self.settings.workspace.active_sidebar_view);
            if !self
                .settings
                .workspace
                .sidebar_modules
                .allows(self.sidebar_view.to_section())
            {
                self.sidebar_view = allowed_view;
            }
        }
        if sftp_opened {
            self.open_sftp_if_visible(cx);
        }

        if theme_changed {
            theme::apply_settings(&self.settings, &self.system_fonts, cx);
        }

        self.ssh
            .set_keepalive_seconds(self.settings.keepalive_seconds);
        let term_options = TerminalOptions::from(&self.settings);
        self.ssh.set_terminal_options(term_options);
        if term_opts_changed {
            for tab in &self.tabs {
                for pane in &tab.panes {
                    if let Some(control) = pane.control.as_ref() {
                        control.command(TerminalCommand::ApplyOptions(term_options));
                    }
                }
            }
        }
        if show_hidden_changed {
            let show_hidden = self.settings.sftp_show_hidden;
            for tab in &self.tabs {
                tab.sftp
                    .update(cx, |browser, cx| browser.set_show_hidden(show_hidden, cx));
            }
        }
        self.sync_cursor_blink_timer(cx);

        if sync_modal && let Overlay::Settings { modal, .. } = &self.overlay {
            let snapshot = self.settings.clone();
            modal.update(cx, |modal, cx| modal.sync_external(snapshot, window, cx));
        }

        if !self.states_preview {
            self.persist_settings(cx);
        }
        cx.notify();
    }

    fn persist_settings(&self, cx: &mut Context<Self>) {
        if self.states_preview {
            return;
        }
        let worker = self.worker.clone();
        let to_save = self.settings.clone().normalized();
        cx.spawn(async move |_, _| {
            let _ = worker
                .request(move |vault| {
                    vault
                        .save_app_settings(&to_save)
                        .map_err(|error| error.to_string())
                })
                .await;
        })
        .detach();
    }

    fn finish_pane_resize(&mut self, cx: &mut Context<Self>) {
        if self.active_pane_resize.take().is_some() {
            self.persist_settings(cx);
            cx.notify();
        }
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = self.settings.clone();
        match cx.theme().mode {
            ThemeMode::Dark => {
                next.theme = AppThemePreference::Light;
                next.ui_theme_id = DEFAULT_LIGHT_THEME_ID.to_owned();
            }
            ThemeMode::Light => {
                next.theme = AppThemePreference::Dark;
                next.ui_theme_id = DEFAULT_DARK_THEME_ID.to_owned();
            }
        }
        self.apply_settings(next, true, window, cx);
    }

    fn sync_cursor_blink_timer(&mut self, cx: &mut Context<Self>) {
        self.cursor_blink_on = true;
        if !self.settings.cursor_blink {
            self.cursor_blink_task = None;
            return;
        }
        if self.cursor_blink_task.is_some() {
            return;
        }
        self.cursor_blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = this
                    .update(cx, |workspace, cx| {
                        if !workspace.settings.cursor_blink {
                            workspace.cursor_blink_on = true;
                            return false;
                        }
                        workspace.cursor_blink_on = !workspace.cursor_blink_on;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    pub(in crate::ui) fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        if !self.settings.cursor_blink {
            return;
        }
        self.cursor_blink_on = true;
        self.cursor_blink_task = None;
        self.sync_cursor_blink_timer(cx);
        cx.notify();
    }

    pub(super) fn trigger_visual_bell(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        self.bell_pane = Some(pane_id);
        cx.notify();
        self.bell_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = this.update(cx, |workspace, cx| {
                if workspace.bell_pane == Some(pane_id) {
                    workspace.bell_pane = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn trigger_audible_bell(&mut self, cx: &mut Context<Self>) {
        const MIN_BELL_INTERVAL: Duration = Duration::from_millis(350);
        let now = Instant::now();
        if self
            .last_audible_bell
            .is_some_and(|prev| now.duration_since(prev) < MIN_BELL_INTERVAL)
        {
            return;
        }
        self.last_audible_bell = Some(now);
        cx.background_executor()
            .spawn(async {
                play_system_bell();
            })
            .detach();
    }

    pub(in crate::ui) fn flash_scrollbar(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        self.scrollbar_active_pane = Some(pane_id);
        cx.notify();
        self.scrollbar_hide_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1100))
                .await;
            let _ = this.update(cx, |workspace, cx| {
                if workspace.scrollbar_active_pane == Some(pane_id) {
                    workspace.scrollbar_active_pane = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(in crate::ui) fn start_drag_autoscroll(
        &mut self,
        pane_id: Option<PaneId>,
        lines: i32,
        edge_pos: CellPosition,
        cx: &mut Context<Self>,
    ) {
        if lines == 0 {
            self.drag_autoscroll_task = None;
            return;
        }
        self.drag_autoscroll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(55))
                    .await;
                let keep_going = this
                    .update(cx, |workspace, cx| {
                        let scrolled = workspace.terminal_input_for(
                            pane_id,
                            TerminalCommand::Scroll(lines),
                            cx,
                        );
                        if scrolled {
                            workspace.terminal_input_for(
                                pane_id,
                                TerminalCommand::SelectUpdate(edge_pos),
                                cx,
                            );
                        }
                        scrolled
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    pub(in crate::ui) fn stop_drag_autoscroll(&mut self) {
        self.drag_autoscroll_task = None;
    }

    pub(in crate::ui) fn open_terminal_context_menu(
        &mut self,
        menu: TerminalContextMenuState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Overlay::TerminalContextMenu(menu);
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn open_pane_overflow_menu(
        &mut self,
        menu: PaneOverflowMenuState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Overlay::PaneOverflowMenu(menu);
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn handle_terminal_ctrl_d(
        &mut self,
        pane_id: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.settings.ctrl_d_action(cfg!(target_os = "macos")) {
            CtrlDAction::SendShellEof => {
                self.terminal_input_for(pane_id, TerminalCommand::Text("\x04".into()), cx);
            }
            CtrlDAction::SplitPaneHorizontal => {
                self.split_active(SplitAxis::Horizontal, window, cx);
            }
        }
    }

    pub(in crate::ui) fn open_sidebar_view(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = true;
        self.switch_sidebar(view, window, cx);
    }

    fn toggle_terminal_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::None)
            || !self.prompts.is_empty()
            || self.active_ssh_tab().is_none()
        {
            return;
        }
        if self.search_open {
            self.search_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            return;
        }
        self.search_open = true;
        self.search_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.push_terminal_search(cx);
        cx.notify();
    }

    pub(in crate::ui) fn close_terminal_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search_open {
            return;
        }
        self.search_open = false;
        self.terminal_input_for(None, TerminalCommand::SearchClear, cx);
        self.active_focus().focus(window, cx);
        cx.notify();
    }

    fn push_terminal_search(&mut self, cx: &mut Context<Self>) {
        let pattern = self.search_input.read(cx).value().to_string();
        self.terminal_input_for(
            None,
            TerminalCommand::SearchSet(SearchQuery {
                pattern,
                case_sensitive: self.search_case_sensitive,
            }),
            cx,
        );
        cx.notify();
    }

    pub(in crate::ui) fn step_terminal_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.terminal_input_for(None, TerminalCommand::SearchStep { forward }, cx);
        cx.notify();
    }

    pub(in crate::ui) fn toggle_terminal_search_case(&mut self, cx: &mut Context<Self>) {
        self.search_case_sensitive = !self.search_case_sensitive;
        self.push_terminal_search(cx);
    }

    fn select_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_open && self.active_tab != Some(id) {
            self.terminal_input_for(None, TerminalCommand::SearchClear, cx);
            self.search_open = false;
        }
        self.active_tab = Some(id);
        self.bell_tabs.remove(&id);
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            self.tab_scroll.scroll_to_item(index);
        }
        self.sidebar_selection = self.selected_host();
        self.terminal_feedback = None;
        self.overlay = Overlay::None;
        self.open_sftp_if_visible(cx);
        self.active_focus().focus(window, cx);
        cx.notify();
    }

    fn cycle_tab(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::None)
            || !self.prompts.is_empty()
            || self.tabs.is_empty()
        {
            return;
        }
        let index = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active_tab);
        let next = match index {
            Some(index) if backward => (index + self.tabs.len() - 1) % self.tabs.len(),
            Some(index) => (index + 1) % self.tabs.len(),
            None => 0,
        };
        self.select_tab(self.tabs[next].id, window, cx);
    }

    fn open_sftp_if_visible(&self, cx: &mut Context<Self>) {
        if self.sftp_open
            && let Some(tab) = self.active_ssh_tab()
        {
            tab.sftp.update(cx, SftpPane::open_if_needed);
        }
    }

    fn toggle_sftp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sftp_open = !self.sftp_open;
        self.settings.sftp_open = self.sftp_open;
        self.persist_settings(cx);
        self.open_sftp_if_visible(cx);
        if !self.sftp_open && matches!(self.overlay, Overlay::None) && self.prompts.is_empty() {
            self.active_focus().focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_folder(&mut self, id: RecordId, cx: &mut Context<Self>) {
        if !self.collapsed_folders.remove(&id) {
            self.collapsed_folders.insert(id);
        }
        cx.notify();
    }

    pub(super) fn toggle_ungrouped(&mut self, cx: &mut Context<Self>) {
        self.ungrouped_collapsed = !self.ungrouped_collapsed;
        cx.notify();
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editor(None, window, cx);
    }

    pub(super) fn open_editor_in_folder(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_editor_for(None, None, Some(id), false, window, cx);
    }

    pub(super) fn edit_saved_host(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.saved_host(id).cloned() {
            self.show_editor(Some(host), window, cx);
        }
    }

    fn edit_selected_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preview_host = self
            .vault
            .hosts
            .first()
            .filter(|_| self.states_preview)
            .map(|host| host.id);
        if let Some(id) = self
            .sidebar_selection
            .or(self.selected_host())
            .or(preview_host)
        {
            self.edit_saved_host(id, window, cx);
        } else {
            self.open_editor(window, cx);
        }
    }

    fn show_editor(
        &mut self,
        host: Option<Saved<HostRecord>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_editor_for(host, None, None, false, window, cx);
    }

    fn show_editor_for(
        &mut self,
        host: Option<Saved<HostRecord>>,
        draft: Option<Host>,
        default_folder: Option<RecordId>,
        focus_auth: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault_busy || matches!(self.overlay, Overlay::HostEditor(_) | Overlay::HostKey(_)) {
            return;
        }
        let workspace = cx.entity().downgrade();
        let worker = (!self.states_preview).then(|| self.worker.clone());
        let default_port = self.settings.default_ssh_port;
        let draft = draft.or_else(|| {
            host.is_none().then(|| Host {
                port: default_port,
                ..Host::default()
            })
        });
        let drawer = cx.new(|cx| {
            HostEditorDrawer::new(
                host,
                draft,
                HostEditorContext {
                    snapshot: &self.vault,
                    default_folder,
                    settings: &self.settings,
                    system_fonts: &self.system_fonts,
                    worker,
                    workspace,
                },
                window,
                cx,
            )
        });
        self.overlay_focus.focus(window, cx);
        let weak = drawer.downgrade();
        window.on_next_frame(move |window, cx| {
            if let Some(drawer) = weak.upgrade() {
                if focus_auth {
                    drawer.update(cx, |drawer, cx| drawer.focus_auth(window, cx));
                } else {
                    drawer.read(cx).focus_handle_for_alias(cx).focus(window, cx);
                }
            }
        });
        self.overlay = Overlay::HostEditor(drawer);
        cx.notify();
    }

    pub(super) fn duplicate_saved_host(&mut self, id: RecordId, cx: &mut Context<Self>) {
        if self.states_preview || self.vault_busy {
            return;
        }
        self.vault_busy = true;
        self.notice = None;
        let task = self.worker.request(move |vault| {
            let snapshot = vault.snapshot().map_err(|error| error.to_string())?;
            let record = &snapshot
                .hosts
                .iter()
                .find(|saved| saved.id == id)
                .ok_or_else(|| "The host is no longer saved.".to_owned())?
                .value;
            let host = record.host.duplicate(
                snapshot
                    .hosts
                    .iter()
                    .map(|saved| saved.value.host.alias.as_str()),
            );
            let placement = HostPlacement {
                folder_path: snapshot.folder_path(record.folder),
                tags: snapshot
                    .tag_names(&record.tags)
                    .map(str::to_owned)
                    .collect(),
                startup_snippet: record.startup_snippet,
            };
            let new_id = vault
                .save_host(None, host, &placement, SecretChange::Keep)
                .map_err(|error| error.to_string())?;
            Ok((new_id, vault.snapshot().map_err(|error| error.to_string())?))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.vault_busy = false;
                match result {
                    Ok((id, snapshot)) => {
                        workspace.replace_snapshot(Ok(snapshot));
                        workspace.sidebar_selection = Some(id);
                    }
                    Err(error) => workspace.notice = Some((error, true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn request_delete_host(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.states_preview || self.vault_busy || window.has_active_dialog(cx) {
            return;
        }
        let Some(alias) = self
            .saved_host(id)
            .map(|saved| saved.value.host.alias.clone())
        else {
            return;
        };
        let owner = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let owner = owner.clone();
            alert
                .confirm()
                .icon(icon(IconName::Trash, cx.theme().danger))
                .title(format!("Delete {alias}?"))
                .description("This removes the saved host and its saved secret.")
                .ok_text("Delete")
                .on_ok(move |_, window, cx| {
                    let _ = owner.update(cx, |workspace, cx| {
                        workspace.delete_saved_host(id, window, cx)
                    });
                    true
                })
        });
    }

    fn delete_saved_host(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.vault_busy {
            return;
        }
        self.vault_busy = true;
        let task = self.worker.request(move |vault| {
            vault.delete_host(id).map_err(|error| error.to_string())?;
            vault.snapshot().map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |workspace, window, cx| {
                workspace.vault_busy = false;
                match result {
                    Ok(snapshot) => workspace.editor_saved(Ok(snapshot), Some(id), window, cx),
                    Err(error) => workspace.notice = Some((error, true)),
                }
                if workspace.sidebar_open && matches!(workspace.overlay, Overlay::None) {
                    workspace.sidebar_focus.focus(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.overlay {
            Overlay::HostEditor(_)
            | Overlay::HostKey(_)
            | Overlay::Management(_)
            | Overlay::Settings { .. }
            | Overlay::ConfirmCloseTab(_) => return,
            Overlay::QuickConnect => {
                self.close_overlay(window, cx);
                return;
            }
            Overlay::None | Overlay::TerminalContextMenu(_) | Overlay::PaneOverflowMenu(_) => {}
        }
        self.command_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.reset_palette_selection(cx);
        self.overlay = Overlay::QuickConnect;
        self.command_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn reset_palette_selection(&mut self, cx: &mut Context<Self>) {
        self.palette_selection = 0;
        self.palette_scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    pub(super) fn move_palette_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let query = self.command_input.read(cx).value();
        let results =
            QuickConnectPalette::results(&query, &self.vault, self.settings.default_ssh_port);
        if results.is_empty() {
            return;
        }
        let last = results.len() - 1;
        self.palette_selection = if forward {
            (self.palette_selection + 1).min(last)
        } else {
            self.palette_selection.min(last).saturating_sub(1)
        };
        self.palette_scroll
            .scroll_to_item(QuickConnectPalette::scroll_index(
                &results,
                self.palette_selection,
                query.trim().is_empty(),
            ));
        cx.notify();
    }

    pub(super) fn complete_palette_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.command_input.read(cx).value();
        let results =
            QuickConnectPalette::results(&query, &self.vault, self.settings.default_ssh_port);
        let index = self.palette_selection.min(results.len().saturating_sub(1));
        if let Some(result) = results.into_iter().nth(index) {
            self.command_input
                .update(cx, |input, cx| input.set_value(result.label, window, cx));
            self.reset_palette_selection(cx);
        }
    }

    pub(super) fn activate_palette(
        &mut self,
        choice: PaletteChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice {
            PaletteChoice::SavedHost(id) => self.connect_saved_host(id, window, cx),
            PaletteChoice::AdHoc(host) => self.connect_target(TabTarget::AdHoc(host), window, cx),
            PaletteChoice::Snippet(id) => {
                self.insert_snippet(id, window, cx);
            }
        }
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prompts.is_empty() {
            self.resolve_prompt(false, window, cx);
            return;
        }
        if matches!(&self.overlay, Overlay::HostEditor(editor) if editor.read(cx).is_pending()) {
            return;
        }
        if matches!(&self.overlay, Overlay::Management(editor) if editor.read(cx).pending()) {
            return;
        }
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::HostKey(editor) => {
                editor.read(cx).focus_handle_for_alias(cx).focus(window, cx);
                self.overlay = Overlay::HostEditor(editor);
            }
            Overlay::HostEditor(_) => {
                self.probe = None;
                self.active_focus().focus(window, cx);
            }
            _ => self.active_focus().focus(window, cx),
        }
        cx.notify();
    }

    fn navigate_history(
        &mut self,
        direction: HistoryDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            if direction == HistoryDirection::Back
                || matches!(self.overlay, Overlay::Settings { .. })
            {
                window.close_dialog(cx);
            }
            return;
        }
        if !self.prompts.is_empty() {
            return;
        }
        match &self.overlay {
            Overlay::Settings { modal, .. } => {
                modal.update(cx, |settings, cx| {
                    settings.navigate_history(direction, window, cx)
                });
            }
            Overlay::None => {
                if self.sftp_open
                    && let Some(sftp) = self.active_ssh_tab().map(|tab| &tab.sftp)
                    && sftp.read(cx).contains_focus(window, cx)
                {
                    sftp.update(cx, |pane, cx| pane.navigate_history(direction, cx));
                } else if self.sidebar_open {
                    self.navigate_sidebar_history(direction, window, cx);
                }
            }
            _ if direction == HistoryDirection::Back => {
                let sidebar_editor = matches!(
                    self.overlay,
                    Overlay::HostEditor(_) | Overlay::Management(_)
                );
                self.close_overlay(window, cx);
                if sidebar_editor && self.sidebar_open && matches!(self.overlay, Overlay::None) {
                    self.sidebar_focus.focus(window, cx);
                }
            }
            _ => {}
        }
    }

    fn request_close_session(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let needs_confirm = self.settings.confirm_close_active_tab
            && self
                .tabs
                .iter()
                .find(|tab| tab.id == id)
                .is_some_and(SessionTab::is_open);
        if needs_confirm {
            self.overlay = Overlay::ConfirmCloseTab(id);
            self.overlay_focus.focus(window, cx);
            cx.notify();
            return;
        }
        self.close_session(id, window, cx);
    }

    fn close_session(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs[index]
            .sftp
            .update(cx, |pane, cx| pane.set_online(false, cx));
        self.tabs.remove(index);
        self.bell_tabs.remove(&id);
        self.prune_prompts(window, cx);
        let was_active = self.active_tab == Some(id);
        if was_active {
            self.active_tab = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.last())
                .map(|tab| tab.id);
            if let Some(active_id) = self.active_tab
                && let Some(active_index) = self.tabs.iter().position(|tab| tab.id == active_id)
            {
                self.tab_scroll.scroll_to_item(active_index);
            }
            self.open_sftp_if_visible(cx);
            if self.active_tab.is_some() {
                self.active_focus().focus(window, cx);
            } else if self.sidebar_open {
                self.sidebar_focus.focus(window, cx);
            } else {
                self.terminal_focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn titlebar_drag_region(
        region: Stateful<Div>,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        region.when(enabled, |region| {
            region.window_control_area(WindowControlArea::Drag).when(
                cfg!(any(target_os = "linux", target_os = "macos")),
                |region| {
                    // Give the compositor a move only after motion so a second click can zoom.
                    region
                        .on_mouse_down_out(cx.listener(|this, _, _, _| {
                            this.titlebar_press = None;
                        }))
                        .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                            if !hovered {
                                this.titlebar_press = None;
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, _| {
                                if event.click_count == 2 {
                                    this.titlebar_press = None;
                                    window.zoom_window();
                                } else {
                                    this.titlebar_press = Some(event.position);
                                }
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.titlebar_press = None;
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                            if event.pressed_button != Some(MouseButton::Left) {
                                this.titlebar_press = None;
                                return;
                            }
                            if let Some(origin) = this.titlebar_press {
                                let delta = event.position - origin;
                                if delta.x.abs().max(delta.y.abs()) >= WINDOW_DRAG_THRESHOLD {
                                    this.titlebar_press = None;
                                    cx.stop_propagation();
                                    window.start_window_move();
                                }
                            }
                        }))
                },
            )
        })
    }

    fn caption_button(
        button: CaptionButton,
        width: Pixels,
        opacity: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (id, icon_name, label, area) = match button {
            CaptionButton::Minimize => (
                "WindowMinimize",
                IconName::WindowMinimize,
                "Minimize",
                WindowControlArea::Min,
            ),
            CaptionButton::Maximize if window.is_maximized() => (
                "WindowMaximize",
                IconName::WindowRestore,
                "Restore",
                WindowControlArea::Max,
            ),
            CaptionButton::Maximize => (
                "WindowMaximize",
                IconName::WindowMaximize,
                "Maximize",
                WindowControlArea::Max,
            ),
            CaptionButton::Close => (
                "WindowClose",
                IconName::WindowClose,
                "Close",
                WindowControlArea::Close,
            ),
        };
        let theme = cx.theme();
        let hover = if matches!(button, CaptionButton::Close) {
            theme.danger.opacity(0.25)
        } else {
            theme.popover
        };
        row()
            .id(id)
            .w(width)
            .h_full()
            .flex_shrink_0()
            .justify_center()
            .occlude()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(hover.opacity(0.75)))
            .child(icon(icon_name, theme.foreground.opacity(opacity)).size(CAPTION_ICON_SIZE))
            .when_else(
                cfg!(target_os = "windows"),
                // GPUI translates these hits to Win32 caption messages and dispatches the actions.
                |control| control.window_control_area(area),
                |control| {
                    control
                        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            match button {
                                CaptionButton::Minimize => window.minimize_window(),
                                CaptionButton::Maximize => window.zoom_window(),
                                CaptionButton::Close => {
                                    this.save_window_state_on_close(window);
                                    window.remove_window();
                                }
                            }
                        }))
                },
            )
    }

    fn title_tab_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let quick_key = if cfg!(target_os = "macos") {
            "Cmd+K"
        } else if self.active_focus().is_focused(window) && self.active_ssh_tab().is_some() {
            "Ctrl+Shift+K"
        } else {
            "Ctrl+K"
        };
        let sidebar_shortcut = if cfg!(target_os = "macos") {
            "Cmd+B"
        } else {
            "Ctrl+Shift+B"
        };
        let sftp_shortcut = if cfg!(target_os = "macos") {
            "Cmd+Shift+E"
        } else {
            "Ctrl+Shift+E"
        };
        let settings_shortcut = if cfg!(target_os = "macos") {
            "Cmd+,"
        } else {
            "Ctrl+,"
        };
        let theme_is_dark = theme.mode == ThemeMode::Dark;
        let toolbar = &self.settings.workspace.toolbar;
        let show_quick_connect = toolbar.show_quick_connect;
        let show_sftp_toggle = toolbar.show_sftp_toggle;
        let show_theme_toggle = toolbar.show_theme_toggle;
        let fullscreen = window.is_fullscreen();
        let linux_csd = cfg!(target_os = "linux")
            && matches!(window.window_decorations(), Decorations::Client { .. });
        let can_drag = !fullscreen && (!cfg!(target_os = "linux") || linux_csd);
        let show_caption = !fullscreen && (cfg!(target_os = "windows") || linux_csd);
        let traffic_light_inset = if cfg!(target_os = "macos") && !fullscreen {
            TRAFFIC_LIGHT_INSET
        } else {
            px(0.0)
        };
        let caption_width = if cfg!(target_os = "windows") {
            WINDOWS_CAPTION_WIDTH
        } else {
            TITLE_TAB_BAR_HEIGHT
        };
        let capabilities = window.window_controls();
        let caption_buttons = [
            capabilities.minimize.then_some(CaptionButton::Minimize),
            capabilities.maximize.then_some(CaptionButton::Maximize),
            Some(CaptionButton::Close),
        ];
        let reserved_width = traffic_light_inset
            + if show_caption {
                caption_width * caption_buttons.iter().flatten().count() as f32
            } else {
                px(0.0)
            };
        let chrome_opacity = if window.is_window_active() { 1.0 } else { 0.7 };
        Self::titlebar_drag_region(row().id("TitleTabBar"), can_drag, cx)
            .h(TITLE_TAB_BAR_HEIGHT)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .pl(traffic_light_inset)
            .bg(theme.sidebar)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .child(
                icon_button(
                    "SidebarToggle",
                    IconName::PanelLeft,
                    if self.sidebar_open {
                        theme.primary
                    } else {
                        theme.secondary_foreground
                    },
                    cx,
                )
                .occlude()
                .opacity(chrome_opacity)
                .when(self.sidebar_open, |button| button.bg(theme.popover))
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("Toggle Sidebar ({sidebar_shortcut})")).build(window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .child(
                row()
                    .id("SessionTabs")
                    // Keep the native caption hit behind the tab viewport and preserve its scroll.
                    .occlude()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        let max_x = this.tab_scroll.max_offset().x;
                        if max_x <= px(0.0) {
                            return;
                        }
                        let delta = match event.delta {
                            ScrollDelta::Lines(lines) => {
                                let primary = if lines.x.abs() > 0.0 {
                                    lines.x
                                } else {
                                    lines.y
                                };
                                px(primary * 48.0)
                            }
                            ScrollDelta::Pixels(pixels) => {
                                if pixels.x != px(0.0) {
                                    pixels.x
                                } else {
                                    pixels.y
                                }
                            }
                        };
                        if delta == px(0.0) {
                            return;
                        }
                        let current = this.tab_scroll.offset();
                        let next_x = (current.x + delta).clamp(-max_x, px(0.0));
                        this.tab_scroll.set_offset(point(next_x, px(0.0)));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .children(self.tabs.iter().filter_map(|tab| {
                        let id = tab.id;
                        let host = self.tab_host(tab)?;
                        let connected = tab.is_connected();
                        let state = match (tab.is_open(), Some(id) == self.active_tab) {
                            (true, true) => TabItemState::Active,
                            (true, false) => TabItemState::Inactive,
                            _ => TabItemState::Disconnected,
                        };
                        let active_title = tab.pane().title.as_deref();
                        let tab_tooltip = match active_title {
                            Some(title) => {
                                format!("{} — {} ({})", host.alias, title, host.endpoint())
                            }
                            None => format!("{} — {}", host.alias, host.endpoint()),
                        };
                        let bell = self.bell_tabs.contains(&id);
                        let accent = host.overrides.accent_color;
                        Some(
                            TabItem::element(
                                id,
                                host.alias.clone(),
                                state,
                                connected,
                                bell,
                                accent,
                                cx,
                            )
                            .h_full()
                            .opacity(chrome_opacity)
                            .cursor_pointer()
                            .tooltip(move |window, cx| {
                                Tooltip::new(tab_tooltip.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_tab(id, window, cx);
                                if let Some(host) = this.selected_host() {
                                    this.remember_host(host, cx);
                                }
                            }))
                            .child(
                                TabItem::close_icon(id, cx).on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.request_close_session(id, window, cx);
                                    },
                                )),
                            ),
                        )
                    })),
            )
            .child(div().min_w(SPACE_LG).h_full().flex_1())
            .child(
                row()
                    .h_full()
                    .flex_shrink_0()
                    .opacity(chrome_opacity)
                    .gap(SPACE_XS)
                    .pl(SPACE_SM)
                    .pr(SPACE_SM)
                    .when_else(
                        show_quick_connect,
                        |bar| {
                            let title_layout = TitleBarLayout::for_width(f32::from(
                                window.viewport_size().width - reserved_width,
                            ));
                            bar.child(
                                row()
                                    .id("QuickConnect")
                                    .occlude()
                                    .gap(SPACE_SM)
                                    .h(TOOLBAR_CONTROL_HEIGHT)
                                    .min_w(TOOLBAR_CONTROL_HEIGHT)
                                    .px(SPACE_SM)
                                    .flex_shrink_0()
                                    .justify_center()
                                    .rounded(RADIUS_SM)
                                    .border(HAIRLINE)
                                    .border_color(theme.border)
                                    .bg(theme.popover)
                                    .text_color(theme.secondary_foreground)
                                    .cursor_pointer()
                                    .hover(|style| style.border_color(theme.ring))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(format!(
                                            "Quick Connect, Saved Hosts & Snippets ({quick_key})"
                                        ))
                                        .build(window, cx)
                                    })
                                    .child(icon(IconName::Search, theme.secondary_foreground))
                                    .when(title_layout.show_quick_connect_label, |pill| {
                                        pill.child(div().whitespace_nowrap().child("Quick Connect"))
                                    })
                                    .when(title_layout.show_quick_connect_shortcut, |pill| {
                                        pill.child(mono(cx).whitespace_nowrap().child(quick_key))
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_palette(window, cx)
                                    })),
                            )
                        },
                        |bar| {
                            bar.child(
                                icon_button(
                                    "NewTabEssential",
                                    IconName::Plus,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .occlude()
                                .tooltip(move |window, cx| {
                                    Tooltip::new(format!("New Connection ({quick_key})"))
                                        .build(window, cx)
                                })
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.toggle_palette(window, cx),
                                )),
                            )
                        },
                    )
                    .child(v_separator(cx))
                    .when(show_sftp_toggle, |bar| {
                        bar.child(
                            icon_button(
                                "SftpDrawerToggle",
                                IconName::Folder,
                                if self.sftp_open {
                                    theme.primary
                                } else {
                                    theme.secondary_foreground
                                },
                                cx,
                            )
                            .occlude()
                            .when(self.sftp_open, |button| button.bg(theme.popover))
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!("Toggle SFTP Browser ({sftp_shortcut})"))
                                    .build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_sftp(window, cx)),
                            ),
                        )
                    })
                    .when(show_theme_toggle, |bar| {
                        bar.child(
                            icon_button(
                                "ThemeToggle",
                                if theme_is_dark {
                                    IconName::Sun
                                } else {
                                    IconName::Moon
                                },
                                theme.secondary_foreground,
                                cx,
                            )
                            .occlude()
                            .tooltip(move |window, cx| {
                                Tooltip::new(if theme_is_dark {
                                    "Switch to Light Theme"
                                } else {
                                    "Switch to Dark Theme"
                                })
                                .build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_theme(window, cx)),
                            ),
                        )
                    })
                    .child(
                        icon_button(
                            "Settings",
                            IconName::Settings,
                            if matches!(self.overlay, Overlay::Settings { .. }) {
                                theme.primary
                            } else {
                                theme.secondary_foreground
                            },
                            cx,
                        )
                        .occlude()
                        .when(matches!(self.overlay, Overlay::Settings { .. }), |button| {
                            button.bg(theme.popover)
                        })
                        .tooltip(move |window, cx| {
                            Tooltip::new(format!("Settings ({settings_shortcut})"))
                                .build(window, cx)
                        })
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
                        ),
                    ),
            )
            .when(show_caption, |bar| {
                bar.children(caption_buttons.into_iter().flatten().map(|button| {
                    Self::caption_button(button, caption_width, chrome_opacity, window, cx)
                }))
            })
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.settings.sidebar_open = self.sidebar_open;
        self.persist_settings(cx);
        if !self.sidebar_open && matches!(self.overlay, Overlay::None) {
            self.active_focus().focus(window, cx);
        }
        cx.notify();
    }

    fn status_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let status_layout = StatusBarLayout::for_width(f32::from(window.viewport_size().width));
        let tab = self.active_ssh_tab();
        let connected = tab.and_then(|tab| match &tab.pane().state {
            ConnectionState::Connected(info) => Some(info),
            _ => None,
        });
        let state = tab.map_or("Disconnected", |tab| tab.pane().state.label());
        let tunnels = self
            .tabs
            .iter()
            .flat_map(|tab| &tab.tunnels)
            .filter(|tunnel| tunnel.active())
            .count();
        let hover_bg = theme.popover;
        row()
            .id("StatusBar")
            .h(STATUS_BAR_HEIGHT)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(SPACE_MD)
            .gap(SPACE_MD)
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .text_color(theme.secondary_foreground)
            .child(
                row()
                    .id("StatusBarConnection")
                    .min_w_0()
                    .gap(SPACE_XS)
                    .tooltip(|window, cx| {
                        Tooltip::new("Active SSH session status and authentication method")
                            .build(window, cx)
                    })
                    .child(dot(if connected.is_some() {
                        theme.success
                    } else {
                        theme.muted_foreground
                    }))
                    .child(div().min_w_0().truncate().child(connected.map_or_else(
                        || state.into(),
                        |info| {
                            if status_layout.show_auth_method {
                                format!("Connected • {}", info.authentication.label())
                            } else {
                                "Connected".into()
                            }
                        },
                    ))),
            )
            .children(self.terminal_feedback.map(|message| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.warning)
                    .child(message)
            }))
            .children(
                (tunnels > 0 && self.settings.workspace.toolbar.show_status_tunnels_pill).then(
                    || {
                        row()
                            .id("StatusBarTunnels")
                            .h(px(22.0))
                            .px(SPACE_XS)
                            .flex_shrink_0()
                            .rounded(RADIUS_SM)
                            .gap(SPACE_XS)
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover_bg))
                            .tooltip(|window, cx| {
                                Tooltip::new("Open Port Forwards").build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_sidebar_view(SidebarView::Forwards, window, cx);
                            }))
                            .child(icon(IconName::Link2, theme.success))
                            .child(if status_layout.show_tunnels_label {
                                format!(
                                    "{tunnels} {} Active",
                                    if tunnels == 1 { "Tunnel" } else { "Tunnels" }
                                )
                            } else {
                                tunnels.to_string()
                            })
                    },
                ),
            )
            .child(div().flex_1().min_w_0())
            .children(connected.map(|info| {
                mono(cx)
                    .id("StatusBarMetrics")
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .tooltip(|window, cx| {
                        Tooltip::new("Terminal encoding, grid size, and SSH keepalive RTT")
                            .build(window, cx)
                    })
                    .child(if status_layout.show_encoding_prefix {
                        format!(
                            "UTF-8 • {}×{} • {}ms",
                            info.size.cols,
                            info.size.rows,
                            info.latency.as_millis()
                        )
                    } else {
                        format!(
                            "{}×{} • {}ms",
                            info.size.cols,
                            info.size.rows,
                            info.latency.as_millis()
                        )
                    })
            }))
    }

    fn vault_notice(&self, cx: &App) -> Option<Stateful<Div>> {
        let theme = cx.theme();
        self.notice.as_ref().map(|(message, error)| {
            div()
                .id("VaultStatus")
                .px(SPACE_LG)
                .py(SPACE_SM)
                .flex_shrink_0()
                .text_color(if *error {
                    theme.danger
                } else {
                    theme.secondary_foreground
                })
                .child(message.clone())
        })
    }

    fn vault_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        column().p(SPACE_LG).items_center().flex_shrink_0().child(
            column()
                .w_full()
                .max_w(px(800.0))
                .children(self.vault_notice(cx))
                .when_else(
                    self.vault_ready,
                    |panel| panel.child(EmptyVaultState::element(self.vault_busy, cx)),
                    |panel| {
                        panel.when_else(
                            self.vault_busy,
                            |panel| panel.child("Opening vault…"),
                            |panel| {
                                panel.child(
                                    ActionButton::element("RetryVault", "Retry", false, cx)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.load_vault(cx)),
                                        ),
                                )
                            },
                        )
                    },
                ),
        )
    }

    fn workspace(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tab = self.active_ssh_tab();
        let active = tab.and_then(|tab| self.tab_host(tab));
        let error = tab.and_then(|tab| match &tab.pane().state {
            ConnectionState::Failed(message) => Some(message.clone()),
            _ => None,
        });
        let show_vault_panel = !self.vault_ready || self.vault.hosts.is_empty();
        let show_panes = !show_vault_panel || active.is_some();
        let split_bounds = self.split_bounds.clone();
        let workspace_split_size = self.workspace_split_size.clone();
        let sftp_dock = self.settings.workspace.sftp_dock;
        let sftp_bottom = sftp_dock == SftpDockSide::Bottom;
        let container_span = self
            .workspace_split_size
            .get()
            .map(|sz| f32::from(if sftp_bottom { sz.height } else { sz.width }));
        let sidebar_width = clamp_sidebar_width(self.settings.sidebar_width);
        let sftp_size = clamp_sftp_pane_size(self.settings.sftp_pane_size, container_span);
        let resizing_sidebar = self
            .active_pane_resize
            .is_some_and(|resize| resize.target == PaneResizeTarget::Sidebar);
        let resizing_sftp = self.active_pane_resize.is_some_and(|resize| {
            matches!(
                resize.target,
                PaneResizeTarget::SftpRight | PaneResizeTarget::SftpBottom
            )
        });
        let show_status_bar = self.settings.workspace.show_status_bar;
        let border_color = theme.border;
        let ring_color = theme.ring;
        column()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(self.title_tab_bar(window, cx))
            .child(
                row()
                    .id("BodyRow")
                    .flex_1()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .items_start()
                    .when(self.sidebar_open, |body| {
                        let content = if self.sidebar_view == SidebarView::Hosts {
                            HostSidebar::hosts(
                                &self.vault,
                                self.sidebar_selection,
                                &self.collapsed_folders,
                                self.ungrouped_collapsed,
                                &self.host_filter,
                                sidebar_width,
                                cx,
                            )
                            .into_any_element()
                        } else {
                            self.management_view(cx).into_any_element()
                        };
                        body.child(HostSidebar::frame(
                            content,
                            self.sidebar_view,
                            &self.settings.workspace.sidebar_modules,
                            px(sidebar_width),
                            &self.sidebar_focus,
                            cx,
                        ))
                        .child(
                            row()
                                .id("HostSidebarResizeHandle")
                                .w(px(5.0))
                                .h_full()
                                .flex_shrink_0()
                                .justify_center()
                                .cursor_col_resize()
                                .bg(if resizing_sidebar {
                                    ring_color.opacity(0.35)
                                } else {
                                    theme.sidebar
                                })
                                .hover(move |style| style.bg(ring_color.opacity(0.35)))
                                .tooltip(|window, cx| {
                                    Tooltip::new("Drag to resize sidebar · Double-click to reset")
                                        .build(window, cx)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if event.click_count >= 2 {
                                            this.active_pane_resize = None;
                                            this.settings.sidebar_width = DEFAULT_SIDEBAR_WIDTH;
                                            this.persist_settings(cx);
                                            cx.notify();
                                        } else {
                                            this.active_pane_resize = Some(ActivePaneResize {
                                                target: PaneResizeTarget::Sidebar,
                                                start_pos: f32::from(event.position.x),
                                                start_size: this.settings.sidebar_width,
                                            });
                                            cx.notify();
                                        }
                                    }),
                                )
                                .child(div().w(HAIRLINE).h_full().bg(if resizing_sidebar {
                                    ring_color
                                } else {
                                    border_color
                                })),
                        )
                    })
                    .child(
                        column()
                            .id("WorkspaceSplit")
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .when(!show_panes, |body| {
                                body.track_focus(&self.terminal_focus).overflow_y_scroll()
                            })
                            .when_else(
                                show_vault_panel,
                                |body| body.child(self.vault_panel(cx)),
                                |body| {
                                    body.children(self.vault_notice(cx)).children(
                                        self.vault_busy.then(|| {
                                            div()
                                                .px(SPACE_LG)
                                                .py(SPACE_SM)
                                                .text_color(theme.secondary_foreground)
                                                .child("Updating vault…")
                                        }),
                                    )
                                },
                            )
                            .children(error.map(|message| {
                                div()
                                    .px(SPACE_LG)
                                    .py(SPACE_SM)
                                    .flex_shrink_0()
                                    .child(ConnectionErrorBanner::for_error(message, cx))
                            }))
                            .when(show_panes, |body| {
                                body.child(
                                    div()
                                        .flex()
                                        .when_else(
                                            sftp_bottom,
                                            |el| el.flex_col(),
                                            |el| el.flex_row().items_start(),
                                        )
                                        .flex_1()
                                        .min_w_0()
                                        .min_h_0()
                                        .w_full()
                                        .overflow_hidden()
                                        .on_children_prepainted(move |bounds, _, _| {
                                            if sftp_bottom {
                                                let height: f32 = bounds
                                                    .iter()
                                                    .map(|b| f32::from(b.size.height))
                                                    .sum();
                                                let width = bounds
                                                    .first()
                                                    .map_or(0.0, |b| f32::from(b.size.width));
                                                if height > 0.0 {
                                                    workspace_split_size
                                                        .set(Some(size(px(width), px(height))));
                                                }
                                            } else {
                                                let width: f32 = bounds
                                                    .iter()
                                                    .map(|b| f32::from(b.size.width))
                                                    .sum();
                                                let height = bounds
                                                    .first()
                                                    .map_or(0.0, |b| f32::from(b.size.height));
                                                if width > 0.0 {
                                                    workspace_split_size
                                                        .set(Some(size(px(width), px(height))));
                                                }
                                            }
                                        })
                                        .child(
                                            column()
                                                .flex_1()
                                                .w_full()
                                                .h_full()
                                                .min_w_0()
                                                .min_h_0()
                                                .overflow_hidden()
                                                .on_children_prepainted(move |bounds, _, _| {
                                                    if let Some(first) = bounds.first() {
                                                        split_bounds.set(Some(first.size));
                                                    }
                                                })
                                                .child(if let Some(tab) = tab {
                                                    self.render_panes(tab, &tab.tree, window, cx)
                                                } else {
                                                    TerminalPane::element(
                                                        None,
                                                        None,
                                                        &self.terminal_focus,
                                                        &self.viewport,
                                                        cx,
                                                    )
                                                    .into_any_element()
                                                }),
                                        )
                                        .when(self.sftp_open, |split| {
                                            let handle = row()
                                                .id("SftpPaneResizeHandle")
                                                .flex_shrink_0()
                                                .justify_center()
                                                .when_else(
                                                    sftp_bottom,
                                                    |el| {
                                                        el.h(px(5.0)).w_full().cursor_row_resize()
                                                    },
                                                    |el| {
                                                        el.w(px(5.0)).h_full().cursor_col_resize()
                                                    },
                                                )
                                                .bg(if resizing_sftp {
                                                    ring_color.opacity(0.35)
                                                } else {
                                                    theme.group_box
                                                })
                                                .hover(move |style| {
                                                    style.bg(ring_color.opacity(0.35))
                                                })
                                                .tooltip(|window, cx| {
                                                    Tooltip::new(
                                                        "Drag to resize SFTP browser · Double-click to reset",
                                                    )
                                                    .build(window, cx)
                                                })
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(
                                                        move |this,
                                                              event: &MouseDownEvent,
                                                              _,
                                                              cx| {
                                                            cx.stop_propagation();
                                                            if event.click_count >= 2 {
                                                                this.active_pane_resize = None;
                                                                this.settings.sftp_pane_size =
                                                                    if sftp_bottom {
                                                                        DEFAULT_SFTP_BOTTOM_HEIGHT
                                                                    } else {
                                                                        DEFAULT_SFTP_PANE_SIZE
                                                                    };
                                                                this.persist_settings(cx);
                                                                cx.notify();
                                                            } else {
                                                                this.active_pane_resize =
                                                                    Some(ActivePaneResize {
                                                                        target: if sftp_bottom {
                                                                            PaneResizeTarget::SftpBottom
                                                                        } else {
                                                                            PaneResizeTarget::SftpRight
                                                                        },
                                                                        start_pos: f32::from(
                                                                            if sftp_bottom {
                                                                                event.position.y
                                                                            } else {
                                                                                event.position.x
                                                                            },
                                                                        ),
                                                                        start_size: this
                                                                            .settings
                                                                            .sftp_pane_size,
                                                                    });
                                                                cx.notify();
                                                            }
                                                        },
                                                    ),
                                                )
                                                .child(div().bg(if resizing_sftp {
                                                    ring_color
                                                } else {
                                                    border_color
                                                }).when_else(
                                                    sftp_bottom,
                                                    |line| line.h(HAIRLINE).w_full(),
                                                    |line| line.w(HAIRLINE).h_full(),
                                                ));
                                            let sftp_shell = column()
                                                .id("SftpPaneContainer")
                                                .when_else(
                                                    sftp_bottom,
                                                    |el| el.h(px(sftp_size)).w_full(),
                                                    |el| el.w(px(sftp_size)).h_full(),
                                                )
                                                .min_w_0()
                                                .min_h_0()
                                                .flex_shrink_0()
                                                .overflow_hidden();
                                            let sftp_shell = if let Some(tab) = tab {
                                                sftp_shell.child(tab.sftp.clone())
                                            } else {
                                                sftp_shell.child(SftpPane::inactive(
                                                    "Connect to browse remote files.",
                                                    cx,
                                                ))
                                            };
                                            split.child(handle).child(sftp_shell)
                                        }),
                                )
                            }),
                    ),
            )
            .when(show_status_bar, |view| {
                view.child(self.status_bar(window, cx))
            })
    }

    fn overlay_layer(&self, window: &Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let layer = div()
            .absolute()
            .inset_0()
            .id("WorkspaceOverlay")
            .track_focus(&self.overlay_focus)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("OverlayBackdrop")
                    .occlude()
                    .on_mouse_down(MouseButton::Right, |_, window, cx| {
                        window.dispatch_action(Box::new(CloseOverlay), cx)
                    })
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseOverlay), cx)),
            );
        match &self.overlay {
            Overlay::None => None,
            Overlay::QuickConnect => Some(
                layer
                    .flex()
                    .justify_center()
                    .items_start()
                    .px(SPACE_LG)
                    .pt(SPACE_LG * 4.0)
                    .pb(SPACE_LG)
                    .child(QuickConnectPalette::element(
                        &self.command_input,
                        QuickConnectPalette::results(
                            &self.command_input.read(cx).value(),
                            &self.vault,
                            self.settings.default_ssh_port,
                        ),
                        self.palette_selection,
                        &self.palette_scroll,
                        cx,
                    )),
            ),
            Overlay::Settings { modal, .. } => Some(
                layer
                    .flex()
                    .justify_center()
                    .items_center()
                    .p(SPACE_LG)
                    .child(modal.clone()),
            ),
            Overlay::ConfirmCloseTab(tab_id) => {
                let id = *tab_id;
                let alias = self
                    .tabs
                    .iter()
                    .find(|tab| tab.id == id)
                    .and_then(|tab| self.tab_host(tab))
                    .map_or_else(|| "this session".to_owned(), |host| host.alias.clone());
                let theme = cx.theme();
                Some(
                    layer
                        .flex()
                        .justify_center()
                        .items_center()
                        .p(SPACE_LG)
                        .child(
                            column()
                                .id("ConfirmCloseTabDialog")
                                .occlude()
                                .w(px(380.0))
                                .max_w_full()
                                .p(SPACE_LG)
                                .gap(SPACE_MD)
                                .rounded(RADIUS_LG)
                                .border(HAIRLINE)
                                .border_color(theme.border)
                                .bg(theme.group_box)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.foreground)
                                        .child(format!("Close active SSH session “{alias}”?")),
                                )
                                .child(
                                    div()
                                        .text_color(theme.secondary_foreground)
                                        .child("Closing this tab will disconnect the active SSH shell, SFTP browser, and any port forwards on it."),
                                )
                                .child(
                                    row()
                                        .justify_end()
                                        .gap(SPACE_SM)
                                        .child(
                                            ActionButton::element(
                                                "CancelCloseTab",
                                                "Cancel",
                                                false,
                                                cx,
                                            )
                                            .on_click(|_, window, cx| {
                                                window.dispatch_action(Box::new(CloseOverlay), cx)
                                            }),
                                        )
                                        .child(
                                            ActionButton::danger(
                                                "ConfirmCloseTabButton",
                                                "Close Session",
                                                None,
                                                cx,
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.overlay = Overlay::None;
                                                this.close_session(id, window, cx);
                                            })),
                                        ),
                                ),
                        ),
                )
            }
            Overlay::TerminalContextMenu(menu) => {
                let menu = *menu;
                let theme = cx.theme();
                let viewport = window.viewport_size();
                let menu_w = 224.0_f32;
                let menu_h = 256.0_f32;
                let max_x = (f32::from(viewport.width) - menu_w - 8.0).max(8.0);
                let max_y = (f32::from(viewport.height) - menu_h - 8.0).max(8.0);
                let x = f32::from(menu.position.x).clamp(8.0, max_x);
                let y = f32::from(menu.position.y).clamp(8.0, max_y);
                let is_macos = cfg!(target_os = "macos");
                let copy_hint = if is_macos { "Cmd+C" } else { "Ctrl+Shift+C" };
                let paste_hint = if is_macos { "Cmd+V" } else { "Ctrl+Shift+V" };
                let split_h_hint = if is_macos { "Cmd+D" } else { "Ctrl+Shift+H" };
                let split_v_hint = if is_macos {
                    "Cmd+Shift+D"
                } else {
                    "Ctrl+Shift+D"
                };
                let reconnect_hint = if is_macos { "Cmd+R" } else { "Ctrl+Shift+R" };
                let close_hint = if is_macos { "Cmd+W" } else { "Ctrl+Shift+W" };
                let menu_item = |id: &'static str,
                                 icon_name: IconName,
                                 label: &'static str,
                                 shortcut: Option<&'static str>,
                                 enabled: bool,
                                 danger: bool| {
                    let fg = if !enabled {
                        theme.muted_foreground
                    } else if danger {
                        theme.danger
                    } else {
                        theme.foreground
                    };
                    let icon_color = if !enabled {
                        theme.muted_foreground
                    } else if danger {
                        theme.danger
                    } else {
                        theme.secondary_foreground
                    };
                    let hover = theme.popover;
                    row()
                        .id(id)
                        .h(px(28.0))
                        .w_full()
                        .px(SPACE_SM)
                        .gap(SPACE_SM)
                        .rounded(RADIUS_SM)
                        .when(enabled, |el| {
                            el.cursor_pointer().hover(move |s| s.bg(hover))
                        })
                        .when(!enabled, |el| el.opacity(0.5))
                        .child(icon(icon_name, icon_color))
                        .child(div().flex_1().min_w_0().text_color(fg).child(label))
                        .when_some(shortcut, |el, hint| {
                            el.child(
                                mono(cx)
                                    .text_size(px(11.0))
                                    .text_color(theme.muted_foreground)
                                    .child(hint),
                            )
                        })
                };
                let pane_id = menu.pane_id;
                Some(
                    layer.child(
                        column()
                            .id("TerminalContextMenu")
                            .occlude()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(menu_w))
                            .p(SPACE_XS)
                            .gap(px(2.0))
                            .rounded(RADIUS_MD)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .child(
                                menu_item(
                                    "CtxCopy",
                                    IconName::Copy,
                                    "Copy",
                                    Some(copy_hint),
                                    menu.has_selection,
                                    false,
                                )
                                .when(menu.has_selection, |el| {
                                    el.on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                        this.terminal_input_for(
                                            Some(pane_id),
                                            TerminalCommand::Copy,
                                            cx,
                                        );
                                    }))
                                }),
                            )
                            .child(
                                menu_item(
                                    "CtxPaste",
                                    IconName::ClipboardPaste,
                                    "Paste",
                                    Some(paste_hint),
                                    menu.connected,
                                    false,
                                )
                                .when(menu.connected, |el| {
                                    el.on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                        if let Some(text) =
                                            cx.read_from_clipboard().and_then(|item| item.text())
                                        {
                                            this.terminal_input_for(
                                                Some(pane_id),
                                                TerminalCommand::Paste(text),
                                                cx,
                                            );
                                        }
                                    }))
                                }),
                            )
                            .child(
                                menu_item(
                                    "CtxClearScrollback",
                                    IconName::Trash,
                                    "Clear Scrollback",
                                    None,
                                    menu.can_clear_scrollback,
                                    false,
                                )
                                .when(
                                    menu.can_clear_scrollback,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, window, cx| {
                                            this.close_overlay(window, cx);
                                            this.terminal_input_for(
                                                Some(pane_id),
                                                TerminalCommand::ClearScrollback,
                                                cx,
                                            );
                                        }))
                                    },
                                ),
                            )
                            .child(div().my(px(2.0)).child(separator(cx)))
                            .child(
                                menu_item(
                                    "CtxSplitHorizontal",
                                    IconName::Columns2,
                                    "Split Horizontal",
                                    Some(split_h_hint),
                                    menu.connected,
                                    false,
                                )
                                .when(menu.connected, |el| {
                                    el.on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                        this.focus_pane(pane_id, window, cx);
                                        this.split_active(SplitAxis::Horizontal, window, cx);
                                    }))
                                }),
                            )
                            .child(
                                menu_item(
                                    "CtxSplitVertical",
                                    IconName::Rows2,
                                    "Split Vertical",
                                    Some(split_v_hint),
                                    menu.connected,
                                    false,
                                )
                                .when(menu.connected, |el| {
                                    el.on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                        this.focus_pane(pane_id, window, cx);
                                        this.split_active(SplitAxis::Vertical, window, cx);
                                    }))
                                }),
                            )
                            .child(div().my(px(2.0)).child(separator(cx)))
                            .child(
                                menu_item(
                                    "CtxReconnect",
                                    IconName::RefreshCw,
                                    "Reconnect",
                                    Some(reconnect_hint),
                                    true,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                        this.reconnect_pane(pane_id, window, cx);
                                    },
                                )),
                            )
                            .child(
                                menu_item(
                                    "CtxClosePane",
                                    IconName::X,
                                    "Close Pane",
                                    Some(close_hint),
                                    true,
                                    true,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                        this.close_pane(pane_id, window, cx);
                                    },
                                )),
                            ),
                    ),
                )
            }
            Overlay::PaneOverflowMenu(menu) => {
                let menu = *menu;
                let theme = cx.theme();
                let viewport = window.viewport_size();
                let menu_w = 220.0_f32;
                let menu_h = 160.0_f32;
                let max_x = (f32::from(viewport.width) - menu_w - 8.0).max(8.0);
                let max_y = (f32::from(viewport.height) - menu_h - 8.0).max(8.0);
                let x = (f32::from(menu.position.x) - menu_w + 14.0).clamp(8.0, max_x);
                let y = (f32::from(menu.position.y) + 12.0).clamp(8.0, max_y);
                let pane_id = menu.pane_id;
                let hover = theme.popover;
                let overflow_item =
                    |id: &'static str, glyph: IconName, label: &'static str, enabled: bool| {
                        row()
                            .id(id)
                            .h(TOOLBAR_CONTROL_HEIGHT)
                            .w_full()
                            .px(SPACE_SM)
                            .gap(SPACE_SM)
                            .rounded(RADIUS_SM)
                            .when(enabled, |el| {
                                el.cursor_pointer().hover(move |s| s.bg(hover))
                            })
                            .when(!enabled, |el| el.opacity(0.5))
                            .child(icon(
                                glyph,
                                if enabled {
                                    theme.secondary_foreground
                                } else {
                                    theme.muted_foreground
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(if enabled {
                                        theme.foreground
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(label),
                            )
                    };
                Some(
                    layer.child(
                        column()
                            .id("PaneHeaderOverflowMenu")
                            .occlude()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(menu_w))
                            .p(SPACE_XS)
                            .gap(px(2.0))
                            .rounded(RADIUS_MD)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(menu.show_search, |col| {
                                col.child(
                                    overflow_item(
                                        "OverflowSearch",
                                        IconName::Search,
                                        "Search Scrollback",
                                        menu.open,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.close_overlay(window, cx);
                                            if let Some(pane_id) = pane_id {
                                                this.focus_pane(pane_id, window, cx);
                                            }
                                            window.dispatch_action(
                                                Box::new(ToggleTerminalSearch),
                                                cx,
                                            );
                                        },
                                    )),
                                )
                            })
                            .when(menu.show_snippets, |col| {
                                col.child(
                                    overflow_item(
                                        "OverflowSnippets",
                                        IconName::CodeXml,
                                        "Snippets",
                                        menu.connected,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.close_overlay(window, cx);
                                            this.open_sidebar_view(
                                                SidebarView::Snippets,
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                                )
                            })
                            .when(menu.show_splits, |col| {
                                col.child(
                                    overflow_item(
                                        "OverflowSplitH",
                                        IconName::Columns2,
                                        "Split Horizontal",
                                        menu.connected,
                                    )
                                    .when(
                                        menu.connected,
                                        |el| {
                                            el.on_click(cx.listener(move |this, _, window, cx| {
                                                this.close_overlay(window, cx);
                                                if let Some(pane_id) = pane_id {
                                                    this.focus_pane(pane_id, window, cx);
                                                }
                                                this.split_active(
                                                    SplitAxis::Horizontal,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                        },
                                    ),
                                )
                                .child(
                                    overflow_item(
                                        "OverflowSplitV",
                                        IconName::Rows2,
                                        "Split Vertical",
                                        menu.connected,
                                    )
                                    .when(
                                        menu.connected,
                                        |el| {
                                            el.on_click(cx.listener(move |this, _, window, cx| {
                                                this.close_overlay(window, cx);
                                                if let Some(pane_id) = pane_id {
                                                    this.focus_pane(pane_id, window, cx);
                                                }
                                                this.split_active(SplitAxis::Vertical, window, cx);
                                            }))
                                        },
                                    ),
                                )
                            }),
                    ),
                )
            }
            Overlay::HostEditor(editor) => Some(
                layer.flex().justify_end().child(
                    div()
                        .w(px(420.0))
                        .max_w_full()
                        .h_full()
                        .child(editor.clone()),
                ),
            ),
            Overlay::Management(editor) => Some(
                layer.flex().justify_end().child(
                    div()
                        .w(px(420.0))
                        .max_w_full()
                        .h_full()
                        .child(editor.clone()),
                ),
            ),
            Overlay::HostKey(editor) => Some(
                layer
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(px(420.0))
                            .max_w_full()
                            .child(editor.clone()),
                    )
                    .child(
                        row()
                            .absolute()
                            .inset_0()
                            .justify_center()
                            .px(SPACE_LG)
                            .child(
                                div()
                                    .w(px(800.0))
                                    .max_w_full()
                                    .child(HostKeyVerifyDialog::element(cx)),
                            ),
                    ),
            ),
        }
    }
}

impl Render for WorkspaceMain {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let navigate_mouse = cx.listener(|this, event: &MouseDownEvent, window, cx| {
            if let Some(direction) = mouse_history(event.button) {
                cx.stop_propagation();
                this.navigate_history(direction, window, cx);
            }
        });
        div()
            .id("WorkspaceMain")
            .key_context(
                if matches!(self.overlay, Overlay::None) && self.prompts.is_empty() {
                    WORKSPACE_CONTEXT
                } else {
                    "WorkspaceMain WorkspaceOverlay"
                },
            )
            .relative()
            .size_full()
            .bg(theme.background)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size)
            .text_color(theme.foreground)
            .line_height(BODY_LINE)
            // A capture layer for an overlay can cover the normal workspace hitbox.
            // Listen after the view under the pointer has had a chance to handle navigation.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase.bubble() {
                                navigate_mouse(event, window, cx);
                            }
                        });
                    },
                )
                .size_0(),
            )
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.navigate_history(HistoryDirection::Back, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                this.navigate_history(HistoryDirection::Forward, window, cx)
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(resize) = this.active_pane_resize else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.finish_pane_resize(cx);
                    return;
                }
                match resize.target {
                    PaneResizeTarget::Sidebar => {
                        let dx = f32::from(event.position.x) - resize.start_pos;
                        let next = clamp_sidebar_width(resize.start_size + dx);
                        if (this.settings.sidebar_width - next).abs() >= 0.5 {
                            this.settings.sidebar_width = next;
                            cx.notify();
                        }
                    }
                    PaneResizeTarget::SftpRight => {
                        let dx = f32::from(event.position.x) - resize.start_pos;
                        let container = this
                            .workspace_split_size
                            .get()
                            .map(|sz| f32::from(sz.width));
                        let next = clamp_sftp_pane_size(resize.start_size - dx, container);
                        if (this.settings.sftp_pane_size - next).abs() >= 0.5 {
                            this.settings.sftp_pane_size = next;
                            cx.notify();
                        }
                    }
                    PaneResizeTarget::SftpBottom => {
                        let dy = f32::from(event.position.y) - resize.start_pos;
                        let container = this
                            .workspace_split_size
                            .get()
                            .map(|sz| f32::from(sz.height));
                        let next = clamp_sftp_pane_size(resize.start_size - dy, container);
                        if (this.settings.sftp_pane_size - next).abs() >= 0.5 {
                            this.settings.sftp_pane_size = next;
                            cx.notify();
                        }
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_pane_resize(cx)),
            )
            .on_action(cx.listener(|this, _: &SplitHorizontal, window, cx| {
                this.split_active(SplitAxis::Horizontal, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SplitVertical, window, cx| {
                this.split_active(SplitAxis::Vertical, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, window, cx| {
                this.focus_neighbor(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneRight, window, cx| {
                this.focus_neighbor(Direction::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, window, cx| {
                this.focus_neighbor(Direction::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneDown, window, cx| {
                this.focus_neighbor(Direction::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleHostSidebar, window, cx| {
                this.toggle_sidebar(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSftpPane, window, cx| this.toggle_sftp(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleQuickConnect, window, cx| {
                this.toggle_palette(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleTerminalSearch, window, cx| {
                this.toggle_terminal_search(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &TerminalZoomIn, window, cx| {
                this.adjust_terminal_font_size(TERMINAL_FONT_ZOOM_STEP, window, cx)
            }))
            .on_action(cx.listener(|this, _: &TerminalZoomOut, window, cx| {
                this.adjust_terminal_font_size(-TERMINAL_FONT_ZOOM_STEP, window, cx)
            }))
            .on_action(cx.listener(|this, _: &TerminalZoomReset, window, cx| {
                this.reset_terminal_font_size(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReconnectActivePane, window, cx| {
                this.reconnect_active_pane(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                this.toggle_theme(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &EditHost, window, cx| this.edit_selected_host(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &EditFailedAuth, window, cx| {
                    this.edit_failed_auth(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ConnectSelectedHost, window, cx| {
                this.connect_sidebar_selection(window, cx)
            }))
            .on_action(cx.listener(|this, _: &AcceptSshPrompt, window, cx| {
                this.resolve_prompt(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AddHost, window, cx| this.open_editor(window, cx)))
            .on_action(cx.listener(|this, _: &ImportSshConfig, _, cx| this.import(cx)))
            .on_action(
                cx.listener(|this, _: &CloseOverlay, window, cx| this.close_overlay(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextSession, window, cx| this.cycle_tab(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousSession, window, cx| {
                    this.cycle_tab(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| {
                if matches!(this.overlay, Overlay::None) && this.prompts.is_empty() {
                    this.close_active_pane(window, cx);
                } else {
                    this.close_overlay(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowHostKeyPreview, window, cx| {
                if this.states_preview
                    && let Overlay::HostEditor(editor) = &this.overlay
                {
                    this.overlay = Overlay::HostKey(editor.clone());
                    this.overlay_focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .when_else(
                self.states_preview,
                |view| view.child(StatesReference::element(&self.terminal_focus, cx)),
                |view| view.child(self.workspace(window, cx)),
            )
            .children(self.overlay_layer(window, cx))
            .children(self.prompt_layer(cx))
    }
}

fn play_system_bell() {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBeep(u_type: u32) -> i32;
        }
        // `MB_OK` (0) plays the user's configured Windows default alert sound via the audio mixer.
        unsafe {
            let _ = MessageBeep(0);
        }
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn NSBeep();
        }
        unsafe {
            NSBeep();
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        use std::process::{Command, Stdio};
        let candidates: &[(&str, &[&str])] = &[
            ("canberra-gtk-play", &["-i", "bell"]),
            (
                "pw-play",
                &["/usr/share/sounds/freedesktop/stereo/bell.oga"],
            ),
            ("paplay", &["/usr/share/sounds/freedesktop/stereo/bell.oga"]),
        ];
        for (bin, args) in candidates {
            if let Ok(mut child) = Command::new(bin)
                .args(*args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let _ = child.wait();
                break;
            }
        }
    }
}

fn window_state_from_gpui(bounds: WindowBounds) -> WindowState {
    let (mode, rect) = match bounds {
        WindowBounds::Windowed(rect) => (WindowMode::Windowed, rect),
        WindowBounds::Maximized(rect) => (WindowMode::Maximized, rect),
        WindowBounds::Fullscreen(rect) => (WindowMode::Fullscreen, rect),
    };
    WindowState {
        mode,
        bounds: Rect {
            x: f32::from(rect.origin.x),
            y: f32::from(rect.origin.y),
            width: f32::from(rect.size.width),
            height: f32::from(rect.size.height),
        },
    }
}
