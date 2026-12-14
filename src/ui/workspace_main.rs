mod ssh;

use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, ThemeMode,
    input::{InputEvent, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::host::{Host, HostRecord, RecordId, Saved};
use rsterm::ssh::{
    runtime::{ConnectionState, SessionControl, SshClient},
    terminal::{TerminalFrame, TerminalSize},
};
use rsterm::storage::{ssh_config::load_default_config, vault::VaultSnapshot};

use crate::app::{
    AcceptSshPrompt, AddHost, CloseOverlay, CloseSession, ConnectSelectedHost, EditFailedAuth,
    EditHost, ImportSshConfig, ShowHostKeyPreview, ToggleHostSidebar, ToggleQuickConnect,
    ToggleSftpPane, ToggleTheme, WORKSPACE_CONTEXT,
};
use crate::theme::{
    self,
    tokens::{RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS},
};
use crate::ui::{
    BODY_LINE, HAIRLINE, column,
    components::{ActionButton, TabItem, TabItemState},
    dot,
    host_editor_drawer::HostEditorDrawer,
    host_sidebar::HostSidebar,
    icon, icon_button, icon_slot, mono,
    quick_connect::{PaletteChoice, QuickConnectPalette},
    row,
    sftp_pane::SftpPane,
    states::{ConnectionErrorBanner, EmptyVaultState, HostKeyVerifyDialog, StatesReference},
    terminal_pane::{TerminalPane, TerminalPresentation, TerminalViewport},
    vault_worker::VaultWorker,
};

enum Overlay {
    None,
    QuickConnect,
    HostEditor(Entity<HostEditorDrawer>),
    HostKey(Entity<HostEditorDrawer>),
}

#[derive(PartialEq, Eq)]
enum TabTarget {
    Saved(RecordId),
    AdHoc(Host),
}

struct SessionTab {
    id: usize,
    target: TabTarget,
    state: ConnectionState,
    control: Option<SessionControl>,
    frame: Option<Arc<TerminalFrame>>,
    sftp: Entity<SftpPane>,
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
    viewport: TerminalViewport,
    terminal_size: TerminalSize,
    terminal_feedback: Option<&'static str>,
    terminal_focus: FocusHandle,
    overlay_focus: FocusHandle,
    host_filter: Entity<InputState>,
    command_input: Entity<InputState>,
    palette_selection: usize,
    palette_scroll: ScrollHandle,
    _input_subscriptions: [Subscription; 2],
    vault: VaultSnapshot,
    worker: VaultWorker,
    vault_ready: bool,
    vault_busy: bool,
    notice: Option<(String, bool)>,
    collapsed_folders: HashSet<RecordId>,
}

impl WorkspaceMain {
    pub fn new(
        states_preview: bool,
        vault_path: Option<PathBuf>,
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
                        let results = QuickConnectPalette::results(&query, &this.vault);
                        let index = this.palette_selection.min(results.len().saturating_sub(1));
                        if let Some(result) = results.into_iter().nth(index) {
                            this.activate_palette(result.choice, window, cx);
                        }
                    }
                    _ => {}
                }
            }),
        ];
        let mut workspace = Self {
            sidebar_open: true,
            sftp_open: true,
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
            viewport: TerminalViewport::default(),
            terminal_size: TerminalSize::default(),
            terminal_feedback: None,
            terminal_focus,
            overlay_focus: cx.focus_handle(),
            host_filter,
            command_input,
            palette_selection: 0,
            palette_scroll: ScrollHandle::new(),
            _input_subscriptions: subscriptions,
            vault: if states_preview {
                StatesReference::vault()
            } else {
                VaultSnapshot::default()
            },
            worker: if states_preview {
                VaultWorker::default()
            } else {
                VaultWorker::start(vault_path)
            },
            vault_ready: false,
            vault_busy: false,
            notice: None,
            collapsed_folders: HashSet::new(),
        };
        if !states_preview {
            workspace.load_vault(cx);
        }
        workspace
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
            self.prune_prompts(window, cx);
            if !self.tabs.iter().any(|tab| Some(tab.id) == self.active_tab) {
                self.active_tab = self.tabs.last().map(|tab| tab.id);
            }
        }
        self.close_overlay(window, cx);
    }

    fn saved_host(&self, id: RecordId) -> Option<&Saved<HostRecord>> {
        self.vault.hosts.iter().find(|host| host.id == id)
    }

    fn tab_host<'a>(&'a self, tab: &'a SessionTab) -> Option<&'a Host> {
        match &tab.target {
            TabTarget::Saved(id) => self.saved_host(*id).map(|host| &host.value.host),
            TabTarget::AdHoc(host) => Some(host),
        }
    }

    fn selected_host(&self) -> Option<RecordId> {
        let tab = self
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == self.active_tab)?;
        match tab.target {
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

    fn select_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Some(id);
        self.sidebar_selection = self.selected_host();
        self.terminal_feedback = None;
        self.overlay = Overlay::None;
        self.open_sftp_if_visible(cx);
        self.terminal_focus.focus(window, cx);
        cx.notify();
    }

    fn open_sftp_if_visible(&self, cx: &mut Context<Self>) {
        if self.sftp_open
            && let Some(tab) = self.active_ssh_tab()
        {
            tab.sftp.update(cx, SftpPane::open_if_needed);
        }
    }

    fn toggle_sftp(&mut self, cx: &mut Context<Self>) {
        self.sftp_open = !self.sftp_open;
        self.open_sftp_if_visible(cx);
        cx.notify();
    }

    pub(super) fn toggle_folder(&mut self, id: RecordId, cx: &mut Context<Self>) {
        if !self.collapsed_folders.remove(&id) {
            self.collapsed_folders.insert(id);
        }
        cx.notify();
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editor(None, window, cx);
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
        self.show_editor_for(host, None, false, window, cx);
    }

    fn show_editor_for(
        &mut self,
        host: Option<Saved<HostRecord>>,
        draft: Option<Host>,
        focus_auth: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault_busy || matches!(self.overlay, Overlay::HostEditor(_) | Overlay::HostKey(_)) {
            return;
        }
        let workspace = cx.entity().downgrade();
        let worker = (!self.states_preview).then(|| self.worker.clone());
        let drawer = cx.new(|cx| {
            HostEditorDrawer::new(host, draft, &self.vault, worker, workspace, window, cx)
        });
        self.overlay_focus.focus(window, cx);
        let weak = drawer.downgrade();
        window.on_next_frame(move |window, cx| {
            if let Some(drawer) = weak.upgrade() {
                let drawer = drawer.read(cx);
                let focus = if focus_auth {
                    drawer.focus_handle_for_auth(cx)
                } else {
                    drawer.focus_handle_for_alias(cx)
                };
                focus.focus(window, cx);
            }
        });
        self.overlay = Overlay::HostEditor(drawer);
        cx.notify();
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.overlay {
            Overlay::HostEditor(_) | Overlay::HostKey(_) => return,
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
        let results = QuickConnectPalette::results(&query, &self.vault);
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
        let results = QuickConnectPalette::results(&query, &self.vault);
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
                if let Some(snippet) = self.vault.snippets.iter().find(|snippet| snippet.id == id) {
                    cx.write_to_clipboard(ClipboardItem::new_string(snippet.value.command.clone()));
                    self.notice = Some((
                        format!("Copied {} to the clipboard.", snippet.value.name),
                        false,
                    ));
                    self.close_overlay(window, cx);
                }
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
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::HostKey(editor) => {
                editor.read(cx).focus_handle_for_alias(cx).focus(window, cx);
                self.overlay = Overlay::HostEditor(editor);
            }
            Overlay::HostEditor(_) => {
                self.probe = None;
                self.terminal_focus.focus(window, cx);
            }
            _ => self.terminal_focus.focus(window, cx),
        }
        cx.notify();
    }

    fn close_session(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs[index]
            .sftp
            .update(cx, |pane, cx| pane.set_online(false, cx));
        self.tabs.remove(index);
        self.prune_prompts(window, cx);
        if self.active_tab == Some(id) {
            self.active_tab = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.last())
                .map(|tab| tab.id);
            self.open_sftp_if_visible(cx);
        }
        self.terminal_focus.focus(window, cx);
        cx.notify();
    }

    fn title_tab_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let quick_key = if cfg!(target_os = "macos") {
            "Cmd+K"
        } else if self.terminal_focus.is_focused(window)
            && self
                .active_ssh_tab()
                .is_some_and(|tab| matches!(tab.state, ConnectionState::Connected(_)))
        {
            "Ctrl+Shift+K"
        } else {
            "Ctrl+K"
        };
        row()
            .id("TitleTabBar")
            .h(px(36.0))
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .child(
                icon_button(
                    "SidebarToggle",
                    IconName::PanelLeft,
                    theme.secondary_foreground,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .child(
                row()
                    .id("SessionTabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .children(self.tabs.iter().filter_map(|tab| {
                        let id = tab.id;
                        let host = self.tab_host(tab)?;
                        let connected = matches!(tab.state, ConnectionState::Connected(_));
                        let state = match (tab.state.is_open(), Some(id) == self.active_tab) {
                            (true, true) => TabItemState::Active,
                            (true, false) => TabItemState::Inactive,
                            _ => TabItemState::Disconnected,
                        };
                        Some(
                            TabItem::element(id, host.alias.clone(), state, connected, cx)
                                .min_w(px(100.0))
                                .flex_shrink_1()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_tab(id, window, cx);
                                    if let Some(host) = this.selected_host() {
                                        this.remember_host(host, cx);
                                    }
                                }))
                                .child(TabItem::close_icon(cx).on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_session(id, window, cx);
                                    },
                                ))),
                        )
                    }))
                    .child(
                        icon_button("NewTab", IconName::Plus, theme.secondary_foreground, cx)
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!(
                                    "New Connection / Quick Connect ({quick_key})"
                                ))
                                .build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                            ),
                    ),
            )
            .child(
                row()
                    .h_full()
                    .flex_shrink_0()
                    .gap(SPACE_XS)
                    .pr(SPACE_SM)
                    .child(
                        row()
                            .id("QuickConnect")
                            .gap(SPACE_SM)
                            .h(px(26.0))
                            .px(SPACE_SM)
                            .rounded(RADIUS_SM)
                            .bg(theme.popover)
                            .text_color(theme.secondary_foreground)
                            .cursor_pointer()
                            .child(icon(IconName::Search, theme.secondary_foreground))
                            .child(div().whitespace_nowrap().child("Quick Connect"))
                            .child(mono(cx).whitespace_nowrap().child(quick_key))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                            ),
                    )
                    .child(icon_slot(IconName::Columns2, theme.secondary_foreground))
                    .child(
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
                        .when(self.sftp_open, |button| button.bg(theme.popover))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sftp(cx))),
                    )
                    .child(
                        icon_button(
                            "Settings",
                            IconName::Settings,
                            theme.secondary_foreground,
                            cx,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.edit_selected_host(window, cx)),
                        ),
                    ),
            )
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        if !self.sidebar_open && matches!(self.overlay, Overlay::None) {
            self.terminal_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn status_bar(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let tab = self.active_ssh_tab();
        let connected = tab.and_then(|tab| match &tab.state {
            ConnectionState::Connected(info) => Some(info),
            _ => None,
        });
        let state = tab.map_or("Disconnected", |tab| tab.state.label());
        row()
            .id("StatusBar")
            .h(px(24.0))
            .px(SPACE_MD)
            .gap(SPACE_MD)
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .text_color(theme.secondary_foreground)
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(dot(if connected.is_some() {
                        theme.success
                    } else {
                        theme.muted_foreground
                    }))
                    .child(div().truncate().child(connected.map_or_else(
                        || state.into(),
                        |info| format!("Connected • {}", info.authentication.label()),
                    ))),
            )
            .children(
                self.terminal_feedback
                    .map(|message| div().truncate().text_color(theme.warning).child(message)),
            )
            .child(div().flex_1())
            .children(connected.map(|info| {
                mono(cx).whitespace_nowrap().child(format!(
                    "UTF-8 • {}×{} • {}ms",
                    info.size.cols,
                    info.size.rows,
                    info.latency.as_millis()
                ))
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
        let error = tab.and_then(|tab| match &tab.state {
            ConnectionState::Failed(message) => Some(message.clone()),
            _ => None,
        });
        let show_vault_panel = !self.vault_ready || self.vault.hosts.is_empty();
        let show_panes = !show_vault_panel || active.is_some();
        column()
            .size_full()
            .child(self.title_tab_bar(window, cx))
            .child(
                row()
                    .id("BodyRow")
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .when(self.sidebar_open, |body| {
                        body.child(HostSidebar::element(
                            &self.vault,
                            self.sidebar_selection,
                            &self.collapsed_folders,
                            &self.host_filter,
                            &self.sidebar_focus,
                            cx,
                        ))
                    })
                    .child(
                        column()
                            .id("WorkspaceSplit")
                            .flex_1()
                            .h_full()
                            .min_h_0()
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
                                                .child("Importing SSH configuration…")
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
                                    row()
                                        .flex_1()
                                        .min_h_0()
                                        .w_full()
                                        .items_start()
                                        .child(TerminalPane::element(
                                            active,
                                            tab.map(|tab| TerminalPresentation {
                                                id: tab.id,
                                                state: &tab.state,
                                                frame: tab.frame.as_ref(),
                                            }),
                                            &self.terminal_focus,
                                            &self.viewport,
                                            cx,
                                        ))
                                        .when(self.sftp_open, |split| {
                                            if let Some(tab) = tab {
                                                split.child(tab.sftp.clone())
                                            } else {
                                                split.child(SftpPane::inactive(
                                                    "Connect to browse remote files.",
                                                    cx,
                                                ))
                                            }
                                        }),
                                )
                            }),
                    ),
            )
            .child(self.status_bar(cx))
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
                        ),
                        self.palette_selection,
                        &self.palette_scroll,
                        cx,
                    )),
            ),
            Overlay::HostEditor(editor) => Some(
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
        div()
            .id("WorkspaceMain")
            .key_context(WORKSPACE_CONTEXT)
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .line_height(BODY_LINE)
            .on_action(cx.listener(|this, _: &ToggleHostSidebar, window, cx| {
                this.toggle_sidebar(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSftpPane, _, cx| this.toggle_sftp(cx)))
            .on_action(cx.listener(|this, _: &ToggleQuickConnect, window, cx| {
                this.toggle_palette(window, cx)
            }))
            .on_action(cx.listener(|_, _: &ToggleTheme, _, cx| {
                let mode = if cx.theme().mode == ThemeMode::Dark {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                theme::apply(mode, cx);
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
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| {
                if matches!(this.overlay, Overlay::None) && this.prompts.is_empty() {
                    if let Some(tab) = this.active_tab {
                        this.close_session(tab, window, cx);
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
    }
}
