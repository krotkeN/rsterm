pub(super) mod management;
mod splits;
mod ssh;
pub(in crate::ui) mod sync;

use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, ThemeMode, WindowExt as _,
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    host::{Host, HostPlacement, HostRecord, RecordId, Saved},
    hosts_dashboard::{FolderFilter, HostsQuery, filter_and_sort_hosts},
    navigation::{History, HistoryDirection, selection_index},
    panes::{Direction, PaneId, PaneTree, SplitAxis},
    responsive::{StatusBarLayout, WorkspacePaneSizes, resolve_workspace_panes},
    settings::{
        AppSettings, AppThemePreference, CtrlDAction, HostNavigationMode, HostsPageLayout,
        HostsPageSort, SftpDockSide, clamp_bottom_pane_height, clamp_side_pane_width,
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
    AcceptSshPrompt, AddHost, ClearHostsSearch, CloseOverlay, CloseSession, ConnectSelectedHost,
    EditFailedAuth, EditHost, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp,
    HostsPageConnect, HostsPageNext, HostsPagePrevious, ImportSshConfig, NavigateBack,
    NavigateForward, NextSession, OpenHostsPage, OpenSettings, PreviousSession,
    ReconnectActivePane, ShowHostKeyPreview, SplitHorizontal, SplitVertical, TerminalZoomIn,
    TerminalZoomOut, TerminalZoomReset, ToggleBroadcastInput, ToggleHostSidebar,
    ToggleQuickConnect, ToggleSftpPane, ToggleTerminalSearch, ToggleTheme, WORKSPACE_CONTEXT,
    mouse_history,
};
use crate::theme::{
    self,
    metrics::{
        PANE_HEADER_HEIGHT, PANE_RESIZE_HANDLE_WIDTH, STATUS_BAR_HEIGHT, TITLE_TAB_BAR_HEIGHT,
    },
    tokens::{RADIUS_LG, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS},
};
use crate::ui::{
    BODY_LINE, HAIRLINE, column,
    components::{
        ActionButton, ButtonSize, ButtonVariant, ContextMenu, ContextMenuHost, TabItem,
        TabItemState,
    },
    dot,
    folder_editor_drawer::{FolderEditorContext, FolderEditorDrawer},
    host_editor_drawer::{HostEditorContext, HostEditorDrawer},
    host_sidebar::HostSidebar,
    icon, icon_button, menu_item, mono,
    quick_connect::{PaletteChoice, QuickConnectPalette},
    row,
    settings_modal::{SettingsCategory, SettingsModal, SettingsModalEvent},
    sftp_pane::SftpPane,
    snippet_prompt_modal::SnippetPromptModal,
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
    FolderEditor(Entity<FolderEditorDrawer>),
    HostKey(Entity<HostEditorDrawer>),
    Management(Entity<ManagementEditor>),
    SnippetPrompt(Entity<SnippetPromptModal>),
    Settings {
        modal: Entity<SettingsModal>,
        _subscription: Subscription,
    },
    ConfirmCloseTab(usize),
}

#[derive(Clone, PartialEq)]
pub(in crate::ui) enum TabTarget {
    Saved(RecordId),
    AdHoc(Box<Host>),
}

pub(in crate::ui) struct SessionTab {
    id: usize,
    target: TabTarget,
    tree: PaneTree,
    panes: Vec<SessionPane>,
    active_pane: PaneId,
    pub(in crate::ui) broadcast_input: bool,
    sftp: Entity<SftpPane>,
    pub(in crate::ui) tunnels: Vec<LiveTunnel>,
}

pub struct WorkspaceMain {
    sidebar_open: bool,
    sftp_open: bool,
    pub(super) hosts_page_active: bool,
    pub(super) hosts_page_section: SidebarView,
    hosts_page_history: History<SidebarView>,
    pub(super) hosts_page_focus: FocusHandle,
    pub(super) hosts_page_search: Entity<InputState>,
    pub(super) hosts_sort_select: Entity<SelectState<Vec<SharedString>>>,
    pub(super) hosts_page_folder_filter: FolderFilter,
    pub(super) hosts_page_tag_filter: Option<RecordId>,
    pub(super) hosts_page_selection: Option<RecordId>,
    pub(super) hosts_grid_width: Rc<Cell<f32>>,
    _hosts_page_subscriptions: [Subscription; 2],
    pub(super) states_preview: bool,
    overlay: Overlay,
    pub(super) tabs: Vec<SessionTab>,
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
    context_menu: Entity<ContextMenuHost>,
    last_window_state: Option<WindowState>,
    window_save_task: Option<Task<()>>,
    pub(super) vault: VaultSnapshot,
    worker: VaultWorker,
    pub(super) vault_ready: bool,
    pub(super) vault_busy: bool,
    pub(super) notice: Option<(String, bool)>,
    pub(super) collapsed_folders: HashSet<RecordId>,
    pub(super) ungrouped_collapsed: bool,
    sidebar_view: SidebarView,
    pub(super) confirm_record: Option<RecordAction>,
    pub(super) management_selection: Option<ManagementRow>,
    pub(super) expanded_known_key: Option<RecordId>,
    pub(super) run_snippets: bool,
    pub(super) broadcast_snippets: bool,
    pub(super) sync_state: sync::SyncRuntimeState,
    pub(super) last_synced_at_ms: Option<i64>,
    pub(super) sync_in_flight: bool,
    pub(super) sync_debounce_task: Option<Task<()>>,
    sync_startup_done: bool,
}

impl WorkspaceMain {
    pub fn new(
        states_preview: bool,
        vault_path: Option<PathBuf>,
        settings: AppSettings,
        last_view_hosts_page: Option<bool>,
        ssh: SshClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = settings.normalized();
        let hosts_page_active =
            !states_preview && settings.starts_on_hosts_page(last_view_hosts_page);
        let terminal_focus = cx.focus_handle();
        let hosts_page_focus = cx.focus_handle();
        let host_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter hosts or tags…"));
        let hosts_page_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search hosts, user@host, folders, or tags…")
        });
        let sort_labels: Vec<SharedString> = HostsPageSort::ALL
            .into_iter()
            .map(|sort| SharedString::from(format!("Sort: {}", sort.label())))
            .collect();
        let sort_index = HostsPageSort::ALL
            .iter()
            .position(|sort| *sort == settings.hosts_page_sort)
            .unwrap_or(0);
        let hosts_sort_select = cx
            .new(|cx| SelectState::new(sort_labels, Some(IndexPath::new(sort_index)), window, cx));
        let command_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("ssh user@host or search…"));
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal…"));
        let initial_focus = if hosts_page_active {
            hosts_page_search.read(cx).focus_handle(cx)
        } else {
            terminal_focus.clone()
        };
        window.on_next_frame(move |window, cx| initial_focus.focus(window, cx));
        let hosts_page_subscriptions = [
            cx.subscribe_in(
                &hosts_page_search,
                window,
                |workspace, _, event, window, cx| match event {
                    InputEvent::Change => {
                        workspace.hosts_page_selection = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. }
                        if workspace.hosts_page_active
                            && workspace.hosts_page_section == SidebarView::Hosts =>
                    {
                        workspace.connect_hosts_page_match(window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &hosts_sort_select,
                window,
                |workspace, select, event, _, cx| {
                    if let SelectEvent::Confirm(_) = event
                        && let Some(idx) = select.read(cx).selected_index(cx)
                        && let Some(&sort) = HostsPageSort::ALL.get(idx.row)
                        && workspace.settings.hosts_page_sort != sort
                    {
                        workspace.set_hosts_page_sort(sort, cx);
                    }
                },
            ),
        ];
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
        let mut workspace = Self {
            sidebar_open: if states_preview {
                true
            } else if settings.host_navigation_mode == HostNavigationMode::HostsTabOnly {
                false
            } else {
                settings.sidebar_open
            },
            sftp_open: if states_preview {
                true
            } else {
                settings.sftp_open
            },
            hosts_page_active,
            hosts_page_section: SidebarView::Hosts,
            hosts_page_history: History::default(),
            hosts_page_focus,
            hosts_page_search,
            hosts_sort_select,
            hosts_page_folder_filter: FolderFilter::All,
            hosts_page_tag_filter: None,
            hosts_page_selection: None,
            hosts_grid_width: Rc::new(Cell::new(0.0)),
            _hosts_page_subscriptions: hosts_page_subscriptions,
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
            context_menu: ContextMenuHost::mount(window, cx),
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
            sync_state: sync::SyncRuntimeState::Idle,
            last_synced_at_ms: None,
            sync_in_flight: false,
            sync_debounce_task: None,
            sync_startup_done: false,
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

    pub(in crate::ui) fn load_vault(&mut self, cx: &mut Context<Self>) {
        if self.vault_busy {
            return;
        }
        self.vault_busy = true;
        self.notice = None;
        cx.notify();
        let task = self.worker.request(|vault| {
            let snapshot = vault.snapshot().map_err(|error| error.to_string())?;
            let last_synced = vault.sync_metadata().ok().and_then(|m| m.last_synced_at_ms);
            Ok((snapshot, last_synced))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.vault_busy = false;
                match result {
                    Ok((snapshot, last_synced)) => {
                        workspace.replace_snapshot(Ok(snapshot));
                        workspace.last_synced_at_ms = last_synced;
                        if let Some(at_ms) = last_synced
                            && matches!(workspace.sync_state, sync::SyncRuntimeState::Idle)
                        {
                            workspace.sync_state = sync::SyncRuntimeState::Synced { at_ms };
                        }
                        if !workspace.sync_startup_done {
                            workspace.sync_startup_done = true;
                            if workspace.settings.sync_enabled
                                && workspace.settings.sync_auto
                                && !workspace.states_preview
                            {
                                workspace.trigger_sync_now(cx);
                            }
                        }
                    }
                    Err(error) => workspace.replace_snapshot(Err(error)),
                }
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
                        if report.added > 0 {
                            workspace.schedule_debounced_sync(cx);
                        }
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
            if self.hosts_page_selection == Some(id) {
                self.hosts_page_selection = None;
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
        self.schedule_debounced_sync(cx);
    }

    pub(in crate::ui) fn saved_host(&self, id: RecordId) -> Option<&Saved<HostRecord>> {
        self.vault.hosts.iter().find(|host| host.id == id)
    }

    pub(in crate::ui) fn host_for_target<'a>(&'a self, target: &'a TabTarget) -> Option<&'a Host> {
        match target {
            TabTarget::Saved(id) => self.saved_host(*id).map(|host| &host.value.host),
            TabTarget::AdHoc(host) => Some(host),
        }
    }

    fn tab_host<'a>(&'a self, tab: &'a SessionTab) -> Option<&'a Host> {
        self.host_for_target(&tab.target)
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

    pub(super) fn record_host_connected(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if let Some(entry) = self.vault.hosts.iter_mut().find(|host| host.id == id) {
            entry.value.last_connected_at_ms = Some(now_ms);
        }
        self.vault.recent.retain(|recent| *recent != id);
        self.vault.recent.insert(0, id);
        if self.states_preview {
            return;
        }
        let task = self.worker.request(move |vault| {
            vault
                .mark_host_connected(id, now_ms)
                .map_err(|error| error.to_string())
        });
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

    pub(in crate::ui) fn toggle_host_pinned(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let Some(entry) = self.vault.hosts.iter_mut().find(|host| host.id == id) else {
            return;
        };
        let next_pinned = !entry.value.pinned;
        entry.value.pinned = next_pinned;
        cx.notify();
        if self.states_preview {
            return;
        }
        let task = self.worker.request(move |vault| {
            vault
                .set_host_pinned(id, next_pinned)
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| match task.await {
            Ok(()) => {
                let _ = this.update(cx, |workspace, cx| {
                    workspace.schedule_debounced_sync(cx);
                });
            }
            Err(error) => {
                let _ = this.update(cx, |workspace, cx| {
                    if let Some(entry) = workspace.vault.hosts.iter_mut().find(|h| h.id == id) {
                        entry.value.pinned = !next_pinned;
                    }
                    workspace.notice = Some((error, true));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn persist_last_view(&self, hosts_page: bool, cx: &mut Context<Self>) {
        if self.states_preview {
            return;
        }
        let worker = self.worker.clone();
        cx.spawn(async move |_, _| {
            let _ = worker
                .request(move |vault| {
                    vault
                        .save_last_active_view_hosts_page(hosts_page)
                        .map_err(|error| error.to_string())
                })
                .await;
        })
        .detach();
    }

    pub(in crate::ui) fn open_hosts_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.host_navigation_mode.shows_hosts_tab() {
            self.sidebar_open = true;
            self.sidebar_focus.focus(window, cx);
            cx.notify();
            return;
        }
        if self.search_open {
            self.terminal_input_for(None, TerminalCommand::SearchClear, cx);
            self.search_open = false;
        }
        self.hosts_page_active = true;
        self.overlay = Overlay::None;
        self.confirm_record = None;
        self.persist_last_view(true, cx);
        let search_focus = self.hosts_page_search.read(cx).focus_handle(cx);
        window.on_next_frame(move |window, cx| search_focus.focus(window, cx));
        cx.notify();
    }

    pub(in crate::ui) fn switch_hosts_page_section(
        &mut self,
        section: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts_page_history
            .visit(&self.hosts_page_section, &section);
        self.show_hosts_page_section(section, window, cx);
    }

    pub(in crate::ui) fn navigate_hosts_page_history(
        &mut self,
        direction: HistoryDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm_record.take().is_some() {
            cx.notify();
            return;
        }
        if let Some(section) = self
            .hosts_page_history
            .step(&self.hosts_page_section, direction)
        {
            self.show_hosts_page_section(section, window, cx);
        }
    }

    fn show_hosts_page_section(
        &mut self,
        section: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts_page_section = section;
        self.confirm_record = None;
        let placeholder = match section {
            SidebarView::Hosts => "Search hosts, user@host, folders, or tags…",
            SidebarView::Keychain => "Search host keys, paths, or fingerprints…",
            SidebarView::Snippets => "Search snippets by name, command, or tag…",
            SidebarView::Forwards => "Search port forwards by name, host, or address…",
        };
        self.hosts_page_search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
        if section == SidebarView::Keychain && !self.states_preview {
            self.load_vault(cx);
        }
        self.hosts_page_focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn set_hosts_page_layout(
        &mut self,
        layout: HostsPageLayout,
        cx: &mut Context<Self>,
    ) {
        if self.settings.hosts_page_layout != layout {
            self.settings.hosts_page_layout = layout;
            self.persist_settings(cx);
            cx.notify();
        }
    }

    pub(in crate::ui) fn set_hosts_page_sort(
        &mut self,
        sort: HostsPageSort,
        cx: &mut Context<Self>,
    ) {
        if self.settings.hosts_page_sort != sort {
            self.settings.hosts_page_sort = sort;
            self.persist_settings(cx);
            cx.notify();
        }
    }

    pub(in crate::ui) fn select_hosts_page_host(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts_page_selection = Some(id);
        self.sidebar_selection = Some(id);
        self.hosts_page_focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn set_hosts_page_folder_filter(
        &mut self,
        filter: FolderFilter,
        cx: &mut Context<Self>,
    ) {
        if self.hosts_page_folder_filter != filter {
            self.hosts_page_folder_filter = filter;
            self.hosts_page_selection = None;
            cx.notify();
        }
    }

    pub(in crate::ui) fn toggle_hosts_page_tag_filter(
        &mut self,
        tag_id: RecordId,
        cx: &mut Context<Self>,
    ) {
        self.hosts_page_tag_filter = if self.hosts_page_tag_filter == Some(tag_id) {
            None
        } else {
            Some(tag_id)
        };
        self.hosts_page_selection = None;
        cx.notify();
    }

    pub(in crate::ui) fn clear_hosts_page_filters(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts_page_folder_filter = FolderFilter::All;
        self.hosts_page_tag_filter = None;
        self.hosts_page_selection = None;
        self.hosts_page_search
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn clear_hosts_page_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.hosts_page_active {
            return;
        }
        let has_query = !self.hosts_page_search.read(cx).value().is_empty();
        if has_query {
            self.hosts_page_search
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        } else if self.hosts_page_folder_filter != FolderFilter::All
            || self.hosts_page_tag_filter.is_some()
        {
            self.hosts_page_folder_filter = FolderFilter::All;
            self.hosts_page_tag_filter = None;
            cx.notify();
        }
    }

    fn hosts_page_filtered_ids(&self, cx: &App) -> Vec<RecordId> {
        let query = self.hosts_page_search.read(cx).value();
        filter_and_sort_hosts(
            &self.vault.hosts,
            &self.vault.folders,
            &self.vault.tags,
            &self.vault.recent,
            HostsQuery {
                text: &query,
                folder: self.hosts_page_folder_filter,
                tag: self.hosts_page_tag_filter,
                sort: self.settings.hosts_page_sort,
            },
        )
        .into_iter()
        .map(|entry| entry.id)
        .collect()
    }

    fn step_hosts_page_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        if !self.hosts_page_active || self.hosts_page_section != SidebarView::Hosts {
            return;
        }
        let ids = self.hosts_page_filtered_ids(cx);
        let current = self
            .hosts_page_selection
            .and_then(|id| ids.iter().position(|candidate| *candidate == id));
        if let Some(next_idx) = selection_index(current, ids.len(), down) {
            let next_id = ids[next_idx];
            self.hosts_page_selection = Some(next_id);
            self.sidebar_selection = Some(next_id);
            cx.notify();
        }
    }

    fn connect_hosts_page_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.hosts_page_active || self.hosts_page_section != SidebarView::Hosts {
            return;
        }
        let ids = self.hosts_page_filtered_ids(cx);
        let target = self
            .hosts_page_selection
            .filter(|id| ids.contains(id))
            .or_else(|| ids.first().copied());
        if let Some(id) = target {
            self.connect_saved_host(id, window, cx);
        }
    }

    pub(in crate::ui) fn connect_host_in_split_from_dashboard(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_tab.is_none()
            && let Some(last) = self.tabs.last().map(|tab| tab.id)
        {
            self.active_tab = Some(last);
        }
        if self.hosts_page_active {
            self.hosts_page_active = false;
            self.persist_last_view(false, cx);
        }
        self.connect_host_in_split(id, window, cx);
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
        self.open_settings_at(SettingsCategory::Appearance, window, cx);
    }

    fn open_settings_at(
        &mut self,
        initial_category: SettingsCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Overlay::Settings { .. } = &self.overlay {
            self.close_overlay(window, cx);
            return;
        }
        if matches!(
            self.overlay,
            Overlay::HostEditor(_)
                | Overlay::FolderEditor(_)
                | Overlay::HostKey(_)
                | Overlay::Management(_)
                | Overlay::SnippetPrompt(_)
        ) {
            return;
        }
        let settings = self.settings.clone();
        let logs_dir = self.logs_dir.clone();
        let system_fonts = self.system_fonts.clone();
        let sync_runtime = self.sync_state.clone();
        let last_synced = self.last_synced_at_ms;
        let modal = cx.new(|cx| {
            SettingsModal::new(
                initial_category,
                settings,
                logs_dir,
                system_fonts,
                sync_runtime,
                last_synced,
                window,
                cx,
            )
        });
        let subscription =
            cx.subscribe_in(&modal, window, |this, _, event, window, cx| match event {
                SettingsModalEvent::Changed(next) => {
                    this.apply_settings((**next).clone(), false, window, cx);
                }
                SettingsModalEvent::SyncTestConnection {
                    url,
                    username,
                    password,
                } => {
                    this.sync_test_connection(url.clone(), username.clone(), password.clone(), cx);
                }
                SettingsModalEvent::SyncTestActiveConnection => {
                    this.sync_test_active_connection(cx);
                }
                SettingsModalEvent::SyncEnableChain {
                    url,
                    username,
                    password,
                    entropy,
                } => {
                    this.sync_enable_chain(
                        url.clone(),
                        username.clone(),
                        password.clone(),
                        entropy.clone(),
                        window,
                        cx,
                    );
                }
                SettingsModalEvent::SyncJoinPairing { code, pin } => {
                    this.sync_join_pairing(code.clone(), pin.clone(), window, cx);
                }
                SettingsModalEvent::SyncJoinManual {
                    url,
                    username,
                    password,
                    phrase,
                } => {
                    this.sync_join_manual(
                        url.clone(),
                        username.clone(),
                        password.clone(),
                        phrase.clone(),
                        window,
                        cx,
                    );
                }
                SettingsModalEvent::SyncNow => {
                    this.trigger_sync_now(cx);
                }
                SettingsModalEvent::SyncGeneratePairing => {
                    this.sync_generate_pairing(cx);
                }
                SettingsModalEvent::SyncRevealRecoveryKey => {
                    this.sync_reveal_recovery_key(cx);
                }
                SettingsModalEvent::SyncLeaveChain => {
                    this.sync_leave_chain(window, cx);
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
        let sftp_double_click_changed =
            self.settings.sftp_double_click_action != next.sftp_double_click_action;
        let sftp_editor_changed = self.settings.sftp_editor_command != next.sftp_editor_command;
        let nav_mode_changed = self.settings.host_navigation_mode != next.host_navigation_mode;
        let sort_changed = self.settings.hosts_page_sort != next.hosts_page_sort;
        let sftp_opened = !self.sftp_open && next.sftp_open;
        let portable_settings_changed =
            self.settings.to_synced_settings() != next.to_synced_settings();
        let sync_include_secrets_changed =
            self.settings.sync_include_secrets != next.sync_include_secrets;
        let term_opts_changed =
            TerminalOptions::from(&self.settings) != TerminalOptions::from(&next);
        self.settings = next.clone();
        if !self.states_preview {
            self.sidebar_open = self.settings.sidebar_open;
            self.sftp_open = self.settings.sftp_open;
            if nav_mode_changed {
                match self.settings.host_navigation_mode {
                    HostNavigationMode::SidebarOnly => {
                        if self.hosts_page_active {
                            self.hosts_page_active = false;
                            self.persist_last_view(false, cx);
                        }
                        self.sidebar_open = true;
                        self.settings.sidebar_open = true;
                    }
                    HostNavigationMode::HostsTabOnly => {
                        self.sidebar_open = false;
                    }
                    HostNavigationMode::Both => {}
                }
            }
            if sort_changed
                && let Some(idx) = HostsPageSort::ALL
                    .iter()
                    .position(|sort| *sort == self.settings.hosts_page_sort)
            {
                self.hosts_sort_select.update(cx, |select, cx| {
                    select.set_selected_index(Some(IndexPath::new(idx)), window, cx);
                });
            }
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
        if show_hidden_changed || sftp_double_click_changed || sftp_editor_changed {
            let show_hidden = self.settings.sftp_show_hidden;
            let double_click_action = self.settings.sftp_double_click_action;
            let editor_command = self.settings.sftp_editor_command.clone();
            for tab in &self.tabs {
                tab.sftp.update(cx, |browser, cx| {
                    if show_hidden_changed {
                        browser.set_show_hidden(show_hidden, cx);
                    }
                    if sftp_double_click_changed {
                        browser.set_double_click_action(double_click_action, cx);
                    }
                    if sftp_editor_changed {
                        browser.set_editor_command(editor_command.clone(), cx);
                    }
                });
            }
        }
        self.sync_cursor_blink_timer(cx);

        if sync_modal && let Overlay::Settings { modal, .. } = &self.overlay {
            let snapshot = self.settings.clone();
            modal.update(cx, |modal, cx| modal.sync_external(snapshot, window, cx));
        }

        if !self.states_preview {
            self.persist_settings(cx);
            if self.settings.sync_enabled
                && self.settings.sync_auto
                && ((portable_settings_changed && self.settings.sync_include_settings)
                    || sync_include_secrets_changed)
            {
                self.schedule_debounced_sync(cx);
            }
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
        let owner = cx.entity().downgrade();
        let id = menu.pane_id;
        let mac = cfg!(target_os = "macos");
        let copy = if mac { "Cmd+C" } else { "Ctrl+Shift+C" };
        let paste = if mac { "Cmd+V" } else { "Ctrl+Shift+V" };
        let reconnect = if mac { "Cmd+R" } else { "Ctrl+Shift+R" };
        let close = if mac { "Cmd+W" } else { "Ctrl+Shift+W" };
        let popup = ContextMenu::default()
            .item(
                menu_item("Copy", &owner, move |this, _, cx| {
                    this.terminal_input_for(Some(id), TerminalCommand::Copy, cx);
                })
                .icon(IconName::Copy)
                .shortcut(copy)
                .disabled(!menu.has_selection),
            )
            .item(
                menu_item("Paste", &owner, move |this, _, cx| {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        this.terminal_input_for(Some(id), TerminalCommand::Paste(text), cx);
                    }
                })
                .icon(IconName::ClipboardPaste)
                .shortcut(paste)
                .disabled(!menu.connected),
            )
            .item(
                menu_item("Clear Scrollback", &owner, move |this, _, cx| {
                    this.terminal_input_for(Some(id), TerminalCommand::ClearScrollback, cx);
                })
                .icon(IconName::Trash)
                .disabled(!menu.can_clear_scrollback),
            )
            .separator();
        self.add_split_menu_items(popup, Some(id), menu.connected, cx)
            .separator()
            .item(
                menu_item("Reconnect", &owner, move |this, window, cx| {
                    this.reconnect_pane(id, window, cx);
                })
                .icon(IconName::RefreshCw)
                .shortcut(reconnect),
            )
            .item(
                menu_item("Close Pane", &owner, move |this, window, cx| {
                    this.close_pane(id, window, cx);
                })
                .icon(IconName::X)
                .shortcut(close)
                .danger(),
            )
            .open_at(menu.position, window, cx);
    }

    pub(in crate::ui) fn open_pane_overflow_menu(
        &mut self,
        menu: PaneOverflowMenuState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.entity().downgrade();
        let id = menu.pane_id;
        let mut popup = ContextMenu::default();
        if menu.show_search {
            popup = popup.item(
                menu_item("Search Scrollback", &owner, move |this, window, cx| {
                    if let Some(id) = id {
                        this.focus_pane(id, window, cx);
                    }
                    window.dispatch_action(Box::new(ToggleTerminalSearch), cx);
                })
                .icon(IconName::Search)
                .disabled(!menu.open),
            );
        }
        if menu.show_snippets {
            popup = popup.item(
                menu_item("Snippets", &owner, |this, window, cx| {
                    this.open_sidebar_view(SidebarView::Snippets, window, cx);
                })
                .icon(IconName::CodeXml)
                .disabled(!menu.connected),
            );
        }
        if menu.show_splits {
            popup = self.add_split_menu_items(popup, id, menu.connected, cx);
        }
        popup.open_at(menu.position + point(px(0.0), SPACE_MD), window, cx);
    }

    fn add_split_menu_items(
        &self,
        mut menu: ContextMenu,
        pane: Option<PaneId>,
        connected: bool,
        cx: &Context<Self>,
    ) -> ContextMenu {
        let owner = cx.entity().downgrade();
        let horizontal = if cfg!(target_os = "macos") {
            "Cmd+D"
        } else {
            "Ctrl+Alt+H"
        };
        let vertical = if cfg!(target_os = "macos") {
            "Cmd+Shift+D"
        } else {
            "Ctrl+Shift+D"
        };
        for (axis, label, glyph, shortcut) in [
            (
                SplitAxis::Horizontal,
                "Split Horizontal",
                IconName::Columns2,
                horizontal,
            ),
            (
                SplitAxis::Vertical,
                "Split Vertical",
                IconName::Rows2,
                vertical,
            ),
        ] {
            menu = menu.item(
                menu_item(label, &owner, move |this, window, cx| {
                    if let Some(id) = pane {
                        this.focus_pane(id, window, cx);
                    }
                    this.split_active(axis, window, cx);
                })
                .icon(glyph)
                .shortcut(shortcut)
                .disabled(!connected),
            );
        }
        menu
    }

    pub(in crate::ui) fn toggle_broadcast_input(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::None) || !self.prompts.is_empty() {
            return;
        }
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
        else {
            return;
        };
        if tab.panes.len() < 2 {
            tab.broadcast_input = false;
            self.terminal_feedback =
                Some("Split the tab into 2 or more panes to use Broadcast Input.");
            cx.notify();
            return;
        }
        tab.broadcast_input = !tab.broadcast_input;
        self.terminal_feedback = None;
        cx.notify();
    }

    pub(in crate::ui) fn stop_broadcast_input(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
            && tab.broadcast_input
        {
            tab.broadcast_input = false;
            cx.notify();
        }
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
        let was_hosts_page = self.hosts_page_active;
        self.hosts_page_active = false;
        if was_hosts_page {
            self.persist_last_view(false, cx);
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
        if self.hosts_page_active {
            let target = if backward {
                self.tabs.last()
            } else {
                self.tabs.first()
            };
            if let Some(tab) = target {
                self.select_tab(tab.id, window, cx);
            }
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
        if !self.hosts_page_active
            && self.sftp_open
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

    pub(in crate::ui) fn open_folder_settings(
        &mut self,
        folder_id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault_busy
            || matches!(
                self.overlay,
                Overlay::HostEditor(_) | Overlay::FolderEditor(_) | Overlay::HostKey(_)
            )
        {
            return;
        }
        let workspace = cx.entity().downgrade();
        let worker = (!self.states_preview).then(|| self.worker.clone());
        let drawer = cx.new(|cx| {
            FolderEditorDrawer::new(
                folder_id,
                FolderEditorContext {
                    snapshot: &self.vault,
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
                drawer.read(cx).initial_focus(cx).focus(window, cx);
            }
        });
        self.overlay = Overlay::FolderEditor(drawer);
        cx.notify();
    }

    pub(in crate::ui) fn toggle_active_pane_trace(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
            && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == tab.active_pane)
        {
            pane.trace_expanded = !pane.trace_expanded;
            cx.notify();
        }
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
            .hosts_page_selection
            .filter(|_| self.hosts_page_active)
            .or(self.sidebar_selection)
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
                jump_host_id: record.jump_host_id.clone(),
                startup_command: record.startup_command.clone(),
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
                if matches!(workspace.overlay, Overlay::None) {
                    if workspace.hosts_page_active {
                        workspace.hosts_page_focus.focus(window, cx);
                    } else if workspace.sidebar_open {
                        workspace.sidebar_focus.focus(window, cx);
                    }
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
            | Overlay::FolderEditor(_)
            | Overlay::HostKey(_)
            | Overlay::Management(_)
            | Overlay::SnippetPrompt(_)
            | Overlay::Settings { .. }
            | Overlay::ConfirmCloseTab(_) => return,
            Overlay::QuickConnect => {
                self.close_overlay(window, cx);
                return;
            }
            Overlay::None => {}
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
        if matches!(&self.overlay, Overlay::FolderEditor(editor) if editor.read(cx).is_pending()) {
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
        if direction == HistoryDirection::Back && ContextMenu::dismiss(window, cx) {
            return;
        }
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
                if self.hosts_page_active {
                    self.navigate_hosts_page_history(direction, window, cx);
                } else if self.sftp_open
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
                    Overlay::HostEditor(_) | Overlay::FolderEditor(_) | Overlay::Management(_)
                );
                self.close_overlay(window, cx);
                if sidebar_editor && matches!(self.overlay, Overlay::None) {
                    if self.hosts_page_active {
                        self.hosts_page_focus.focus(window, cx);
                    } else if self.sidebar_open {
                        self.sidebar_focus.focus(window, cx);
                    }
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
            } else if self.settings.host_navigation_mode.shows_hosts_tab() {
                self.open_hosts_page(window, cx);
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
        let chrome_opacity = if window.is_window_active() { 1.0 } else { 0.7 };
        let show_hosts_tab = self.settings.host_navigation_mode.shows_hosts_tab();
        let hosts_shortcut = if cfg!(target_os = "macos") {
            "Cmd+Shift+H"
        } else {
            "Ctrl+Shift+H"
        };
        let hosts_page_active = self.hosts_page_active;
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
            .when_else(
                show_hosts_tab,
                |bar| {
                    bar.child(
                        TabItem::hosts_tab(hosts_page_active, cx)
                            .h_full()
                            .occlude()
                            .opacity(chrome_opacity)
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!("Hosts & Vault ({hosts_shortcut})"))
                                    .build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_hosts_page(window, cx)),
                            ),
                    )
                    .child(
                        row()
                            .h_full()
                            .flex_shrink_0()
                            .px(px(2.0))
                            .child(v_separator(cx).h(px(18.0))),
                    )
                },
                |bar| {
                    bar.child(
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
                            Tooltip::new(format!("Toggle Sidebar ({sidebar_shortcut})"))
                                .build(window, cx)
                        })
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)),
                        ),
                    )
                },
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
                        let is_active = !hosts_page_active && Some(id) == self.active_tab;
                        let state = match (tab.is_open(), is_active) {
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
                    .when(show_hosts_tab && !hosts_page_active, |bar| {
                        bar.child(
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
                            .when(self.sidebar_open, |button| button.bg(theme.popover))
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!("Toggle Sidebar ({sidebar_shortcut})"))
                                    .build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)),
                            ),
                        )
                    })
                    .when(show_sftp_toggle && !hosts_page_active, |bar| {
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
        let tab = (!self.hosts_page_active)
            .then(|| self.active_ssh_tab())
            .flatten();
        let connected = tab.and_then(|tab| match &tab.pane().state {
            ConnectionState::Connected(info) => Some(info),
            _ => None,
        });
        let vault_host_count = self.vault.hosts.len();
        let state = if self.hosts_page_active {
            format!(
                "Vault • {} {}",
                vault_host_count,
                if vault_host_count == 1 {
                    "host"
                } else {
                    "hosts"
                }
            )
        } else {
            tab.map_or("Disconnected", |tab| tab.pane().state.label())
                .to_owned()
        };
        let tunnels = self
            .tabs
            .iter()
            .flat_map(|tab| &tab.tunnels)
            .filter(|tunnel| tunnel.active())
            .count();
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
                        || state.clone(),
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
                        ActionButton::styled(
                            "StatusBarTunnels",
                            if status_layout.show_tunnels_label {
                                format!(
                                    "{tunnels} {} Active",
                                    if tunnels == 1 { "Tunnel" } else { "Tunnels" }
                                )
                            } else {
                                tunnels.to_string()
                            },
                            Some(IconName::Link2),
                            ButtonVariant::Ghost,
                            ButtonSize::Compact,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Open Port Forwards").build(window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.hosts_page_active {
                                this.switch_hosts_page_section(SidebarView::Forwards, window, cx);
                            } else {
                                this.open_sidebar_view(SidebarView::Forwards, window, cx);
                            }
                        }))
                    },
                ),
            )
            .child(div().flex_1().min_w_0())
            .children(self.settings.sync_enabled.then(|| {
                let sync_tooltip: SharedString = match &self.sync_state {
                    sync::SyncRuntimeState::Syncing => "Vault Sync • Syncing with WebDAV…".into(),
                    sync::SyncRuntimeState::Error(err) => {
                        format!("Vault Sync Error: {err} (click to open Sync settings)").into()
                    }
                    sync::SyncRuntimeState::Synced { .. } | sync::SyncRuntimeState::Idle => {
                        format!(
                            "Vault Sync • Last synced: {} (click to open Sync settings)",
                            sync::format_last_synced(self.last_synced_at_ms)
                        )
                        .into()
                    }
                };
                let pill_label = match &self.sync_state {
                    sync::SyncRuntimeState::Syncing => "Syncing…",
                    sync::SyncRuntimeState::Error(_) => "Sync Error",
                    sync::SyncRuntimeState::Synced { .. } => "Synced",
                    sync::SyncRuntimeState::Idle => "Sync",
                };
                let is_err = matches!(self.sync_state, sync::SyncRuntimeState::Error(_));
                ActionButton::styled(
                    "StatusBarSync",
                    pill_label,
                    Some(if is_err {
                        IconName::TriangleAlert
                    } else {
                        IconName::RefreshCw
                    }),
                    ButtonVariant::Ghost,
                    ButtonSize::Compact,
                    cx,
                )
                .when(is_err, |btn| btn.text_color(theme.danger))
                .tooltip(move |window, cx| Tooltip::new(sync_tooltip.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings_at(SettingsCategory::Sync, window, cx);
                }))
            }))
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

    pub(super) fn vault_notice(&self, cx: &App) -> Option<Stateful<Div>> {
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

    fn resolved_pane_sizes(&self, window: &Window) -> WorkspacePaneSizes {
        let viewport = window.viewport_size();
        let workspace_width = f32::from(viewport.width);
        let status_h = if self.settings.workspace.show_status_bar {
            f32::from(STATUS_BAR_HEIGHT)
        } else {
            0.0
        };
        let workspace_height =
            (f32::from(viewport.height) - f32::from(TITLE_TAB_BAR_HEIGHT) - status_h).max(0.0);
        resolve_workspace_panes(
            workspace_width,
            workspace_height,
            self.sidebar_open,
            self.sftp_open,
            self.settings.workspace.sftp_dock,
            self.settings.sidebar_width,
            self.settings.sftp_pane_size,
            f32::from(PANE_RESIZE_HANDLE_WIDTH),
        )
    }

    fn vertical_resize_handle_chrome(
        resizing: bool,
        show_pane_header: bool,
        theme_group_box: Hsla,
        border_color: Hsla,
        ring_color: Hsla,
    ) -> Div {
        div()
            .relative()
            .size_full()
            .when(show_pane_header, |chrome| {
                chrome.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(PANE_HEADER_HEIGHT)
                        .bg(if resizing {
                            ring_color.opacity(0.35)
                        } else {
                            theme_group_box
                        })
                        .border_b(HAIRLINE)
                        .border_color(border_color),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left((PANE_RESIZE_HANDLE_WIDTH - HAIRLINE) / 2.0)
                    .w(HAIRLINE)
                    .bg(if resizing { ring_color } else { border_color }),
            )
    }

    fn vault_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        column().p(SPACE_MD).items_center().flex_shrink_0().child(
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
        let error = tab.and_then(|tab| {
            let pane = tab.pane();
            match &pane.state {
                ConnectionState::Failed(message) => {
                    Some((message.clone(), pane.trace.clone(), pane.trace_expanded))
                }
                _ => None,
            }
        });
        let show_vault_panel = !self.vault_ready || self.vault.hosts.is_empty();
        let split_bounds = self.split_bounds.clone();
        let workspace_split_size = self.workspace_split_size.clone();
        let sftp_dock = self.settings.workspace.sftp_dock;
        let sftp_bottom = sftp_dock == SftpDockSide::Bottom;
        let pane_sizes = self.resolved_pane_sizes(window);
        let sidebar_width = pane_sizes.sidebar_width;
        let sftp_size = pane_sizes.sftp_size;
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
        let show_pane_header = self.settings.workspace.show_pane_header;
        let border_color = theme.border;
        let ring_color = theme.ring;
        let header_bg = theme.group_box;
        column()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(self.title_tab_bar(window, cx))
            .child(if self.hosts_page_active {
                row()
                    .id("BodyRow")
                    .flex_1()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .items_stretch()
                    .child(self.render_hosts_page(window, cx))
                    .into_any_element()
            } else {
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
                            if cfg!(target_os = "macos") {
                                "Cmd+K"
                            } else if self.active_focus().is_focused(window) && tab.is_some() {
                                "Ctrl+Shift+K"
                            } else {
                                "Ctrl+K"
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .id("HostSidebarResizeHandle")
                                .w(PANE_RESIZE_HANDLE_WIDTH)
                                .h_full()
                                .flex_shrink_0()
                                .cursor_col_resize()
                                .bg(if resizing_sidebar {
                                    ring_color.opacity(0.35)
                                } else {
                                    Hsla::transparent_black()
                                })
                                .hover(move |style| style.bg(ring_color.opacity(0.35)))
                                .tooltip(|window, cx| {
                                    Tooltip::new("Drag to resize sidebar · Double-click to reset")
                                        .build(window, cx)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if event.click_count >= 2 {
                                            this.active_pane_resize = None;
                                            this.settings.sidebar_width = None;
                                            this.persist_settings(cx);
                                            cx.notify();
                                        } else {
                                            this.active_pane_resize = Some(ActivePaneResize {
                                                target: PaneResizeTarget::Sidebar,
                                                start_pos: f32::from(event.position.x),
                                                start_size: sidebar_width,
                                            });
                                            cx.notify();
                                        }
                                    }),
                                )
                                .child(Self::vertical_resize_handle_chrome(
                                    resizing_sidebar,
                                    show_pane_header,
                                    header_bg,
                                    border_color,
                                    ring_color,
                                )),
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
                            .child(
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
                                            .when(!show_vault_panel || active.is_some(), |center| {
                                                center
                                                    .children(self.vault_notice(cx))
                                                    .children(self.vault_busy.then(|| {
                                                        div()
                                                            .px(SPACE_MD)
                                                            .py(SPACE_SM)
                                                            .text_color(theme.secondary_foreground)
                                                            .child("Updating vault…")
                                                    }))
                                                    .children(error.map(
                                                        |(message, trace, expanded)| {
                                                            div()
                                                                .px(SPACE_MD)
                                                                .py(SPACE_SM)
                                                                .flex_shrink_0()
                                                                .child(
                                                                    ConnectionErrorBanner::for_error(
                                                                        message, &trace, expanded,
                                                                        cx,
                                                                    ),
                                                                )
                                                        },
                                                    ))
                                            })
                                            .on_children_prepainted(move |bounds, _, _| {
                                                if let Some(first) = bounds.first() {
                                                    split_bounds.set(Some(first.size));
                                                }
                                            })
                                            .when_some(
                                                tab.filter(|tab| {
                                                    tab.broadcast_input && tab.panes.len() >= 2
                                                }),
                                                |center, tab| {
                                                    let connected_count = tab
                                                        .panes
                                                        .iter()
                                                        .filter(|pane| {
                                                            matches!(
                                                                pane.state,
                                                                ConnectionState::Connected(_)
                                                            )
                                                        })
                                                        .count();
                                                    let shortcut = if cfg!(target_os = "macos") {
                                                        "Cmd+Shift+B"
                                                    } else {
                                                        "Ctrl+Shift+B"
                                                    };
                                                    let summary = if connected_count == 1 {
                                                        format!(
                                                            "Broadcasting input to 1 connected pane — {shortcut} to stop"
                                                        )
                                                    } else {
                                                        format!(
                                                            "Broadcasting input to {connected_count} panes — {shortcut} to stop"
                                                        )
                                                    };
                                                    center.child(
                                                        row()
                                                            .id("BroadcastInputBanner")
                                                            .w_full()
                                                            .flex_shrink_0()
                                                            .px(SPACE_MD)
                                                            .py(SPACE_XS)
                                                            .gap(SPACE_SM)
                                                            .bg(theme.warning.opacity(0.16))
                                                            .border_b(HAIRLINE)
                                                            .border_color(theme.warning)
                                                            .child(icon(
                                                                IconName::Radio,
                                                                theme.warning,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(theme.foreground)
                                                                    .child(summary),
                                                            )
                                                            .child(
                                                                ActionButton::compact(
                                                                    "StopBroadcastInput",
                                                                    "Stop",
                                                                    None,
                                                                    ButtonVariant::Danger,
                                                                    cx,
                                                                )
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.stop_broadcast_input(
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            ),
                                                    )
                                                },
                                            )
                                            .child(if let Some(tab) = tab {
                                                self.render_panes(tab, &tab.tree, window, cx)
                                            } else if show_vault_panel {
                                                column()
                                                    .id("EmptyWorkspaceCenter")
                                                    .flex_1()
                                                    .size_full()
                                                    .min_w_0()
                                                    .min_h_0()
                                                    .overflow_hidden()
                                                    .track_focus(&self.terminal_focus)
                                                    .when(show_pane_header, |pane| {
                                                        pane.child(
                                                            row()
                                                                .id("EmptyCenterPaneHeader")
                                                                .h(PANE_HEADER_HEIGHT)
                                                                .w_full()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .flex_shrink_0()
                                                                .px(SPACE_MD)
                                                                .gap(SPACE_XS)
                                                                .border_b(HAIRLINE)
                                                                .border_color(theme.border)
                                                                .bg(theme.group_box)
                                                                .child(icon(
                                                                    IconName::Terminal,
                                                                    theme.primary,
                                                                ))
                                                                .child(
                                                                    mono(cx)
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .pl(SPACE_XS)
                                                                        .truncate()
                                                                        .text_color(
                                                                            theme.secondary_foreground,
                                                                        )
                                                                        .child("No active session"),
                                                                ),
                                                        )
                                                    })
                                                    .child(
                                                        column()
                                                            .id("EmptyVaultScroll")
                                                            .flex_1()
                                                            .min_h_0()
                                                            .w_full()
                                                            .overflow_y_scroll()
                                                            .child(self.vault_panel(cx)),
                                                    )
                                                    .into_any_element()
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
                                        let handle = div()
                                            .id("SftpPaneResizeHandle")
                                            .flex_shrink_0()
                                            .when_else(
                                                sftp_bottom,
                                                |el| {
                                                    el.h(PANE_RESIZE_HANDLE_WIDTH)
                                                        .w_full()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_row_resize()
                                                },
                                                |el| {
                                                    el.w(PANE_RESIZE_HANDLE_WIDTH)
                                                        .h_full()
                                                        .cursor_col_resize()
                                                },
                                            )
                                            .bg(if resizing_sftp {
                                                ring_color.opacity(0.35)
                                            } else {
                                                Hsla::transparent_black()
                                            })
                                            .hover(move |style| style.bg(ring_color.opacity(0.35)))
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
                                                            this.settings.sftp_pane_size = None;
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
                                                                    start_size: sftp_size,
                                                                });
                                                            cx.notify();
                                                        }
                                                    },
                                                ),
                                            )
                                            .when_else(
                                                sftp_bottom,
                                                |el| {
                                                    el.child(div().h(HAIRLINE).w_full().bg(
                                                        if resizing_sftp {
                                                            ring_color
                                                        } else {
                                                            border_color
                                                        },
                                                    ))
                                                },
                                                |el| {
                                                    el.child(Self::vertical_resize_handle_chrome(
                                                        resizing_sftp,
                                                        show_pane_header,
                                                        header_bg,
                                                        border_color,
                                                        ring_color,
                                                    ))
                                                },
                                            );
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
                            ),
                    )
                    .into_any_element()
            })
            .when(show_status_bar, |view| {
                view.child(self.status_bar(window, cx))
            })
    }

    fn overlay_layer(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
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
            Overlay::HostEditor(editor) => Some(
                layer.flex().justify_end().child(
                    div()
                        .w(px(420.0))
                        .max_w_full()
                        .h_full()
                        .child(editor.clone()),
                ),
            ),
            Overlay::FolderEditor(editor) => Some(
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
            Overlay::SnippetPrompt(modal) => Some(
                layer
                    .flex()
                    .justify_center()
                    .items_center()
                    .p(SPACE_LG)
                    .child(modal.clone()),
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
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some(resize) = this.active_pane_resize else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.finish_pane_resize(cx);
                    return;
                }
                let viewport = window.viewport_size();
                let workspace_width = f32::from(viewport.width);
                let divider = f32::from(PANE_RESIZE_HANDLE_WIDTH);
                match resize.target {
                    PaneResizeTarget::Sidebar => {
                        let dx = f32::from(event.position.x) - resize.start_pos;
                        let sftp_right = this.sftp_open
                            && this.settings.workspace.sftp_dock == SftpDockSide::Right;
                        let h_dividers = (1 + usize::from(sftp_right)) as f32 * divider;
                        let other_side =
                            sftp_right.then(|| this.resolved_pane_sizes(window).sftp_size);
                        let next = clamp_side_pane_width(
                            resize.start_size + dx,
                            Some(workspace_width),
                            other_side,
                            h_dividers,
                        );
                        if this
                            .settings
                            .sidebar_width
                            .is_none_or(|prev| (prev - next).abs() >= 0.5)
                        {
                            this.settings.sidebar_width = Some(next);
                            cx.notify();
                        }
                    }
                    PaneResizeTarget::SftpRight => {
                        let dx = f32::from(event.position.x) - resize.start_pos;
                        let h_dividers = (usize::from(this.sidebar_open) + 1) as f32 * divider;
                        let other_side = this
                            .sidebar_open
                            .then(|| this.resolved_pane_sizes(window).sidebar_width);
                        let next = clamp_side_pane_width(
                            resize.start_size - dx,
                            Some(workspace_width),
                            other_side,
                            h_dividers,
                        );
                        if this
                            .settings
                            .sftp_pane_size
                            .is_none_or(|prev| (prev - next).abs() >= 0.5)
                        {
                            this.settings.sftp_pane_size = Some(next);
                            cx.notify();
                        }
                    }
                    PaneResizeTarget::SftpBottom => {
                        let dy = f32::from(event.position.y) - resize.start_pos;
                        let status_h = if this.settings.workspace.show_status_bar {
                            f32::from(STATUS_BAR_HEIGHT)
                        } else {
                            0.0
                        };
                        let workspace_height = (f32::from(viewport.height)
                            - f32::from(TITLE_TAB_BAR_HEIGHT)
                            - status_h)
                            .max(0.0);
                        let next = clamp_bottom_pane_height(
                            resize.start_size - dy,
                            Some(workspace_height),
                            divider,
                        );
                        if this
                            .settings
                            .sftp_pane_size
                            .is_none_or(|prev| (prev - next).abs() >= 0.5)
                        {
                            this.settings.sftp_pane_size = Some(next);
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
            .on_action(
                cx.listener(|this, _: &ToggleBroadcastInput, _, cx| {
                    this.toggle_broadcast_input(cx)
                }),
            )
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
            .on_action(
                cx.listener(|this, _: &OpenHostsPage, window, cx| this.open_hosts_page(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ClearHostsSearch, window, cx| {
                this.clear_hosts_page_search(window, cx)
            }))
            .on_action(cx.listener(|this, _: &HostsPagePrevious, _, cx| {
                this.step_hosts_page_selection(false, cx)
            }))
            .on_action(cx.listener(|this, _: &HostsPageNext, _, cx| {
                this.step_hosts_page_selection(true, cx)
            }))
            .on_action(cx.listener(|this, _: &HostsPageConnect, window, cx| {
                this.connect_hosts_page_match(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleHostSidebar, window, cx| {
                if !this.hosts_page_active {
                    this.toggle_sidebar(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSftpPane, window, cx| {
                if !this.hosts_page_active {
                    this.toggle_sftp(window, cx);
                }
            }))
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
                    if !this.hosts_page_active {
                        this.close_active_pane(window, cx);
                    }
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
            .children(self.overlay_layer(cx))
            .children(self.prompt_layer(cx))
            .child(self.context_menu.clone())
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
