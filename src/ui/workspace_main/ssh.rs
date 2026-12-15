use crate::ui::components::ControlStyle as _;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::*;
use rsterm::domain::host::{HostRecord, RecordId, Saved};
use rsterm::ssh::{
    runtime::{
        ConnectionRequest, ConnectionState, CredentialChallenge, HostKeyChallenge, SessionControl,
        SessionEvent, SessionEvents,
    },
    terminal::{TerminalCommand, TerminalSize},
};
use zeroize::Zeroizing;

use crate::app::{AcceptSshPrompt, CloseOverlay};
use crate::theme::tokens::{RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM};
use crate::ui::{
    HAIRLINE, column, components::ActionButton, host_editor_drawer::HostEditorDrawer, mono, row,
    sftp_pane::SftpPane, states::HostKeyVerifyDialog,
};

use super::{Overlay, SessionPane, SessionTab, TabTarget, WorkspaceMain};
use rsterm::domain::panes::{PaneTree, resolve_broadcast_targets};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    Pane(usize, usize),
    Probe(usize),
}

pub(super) struct Probe {
    id: usize,
    editor: WeakEntity<HostEditorDrawer>,
    _control: SessionControl,
}

enum Prompt {
    HostKey(HostKeyChallenge),
    Credential {
        challenge: CredentialChallenge,
        input: Entity<InputState>,
        _enter: Subscription,
    },
}

pub(super) struct PendingPrompt {
    owner: Owner,
    content: Prompt,
}

impl WorkspaceMain {
    pub(in crate::ui) fn active_ssh_tab(&self) -> Option<&SessionTab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active_tab)
    }

    pub(in crate::ui) fn connect_saved_host(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saved_host(id).is_some() {
            self.connect_target(TabTarget::Saved(id), window, cx);
        }
    }

    pub(super) fn connect_sidebar_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filter = self.host_filter.read(cx).value();
        let query = filter.trim().to_lowercase();
        let matching = |entry: &&Saved<HostRecord>| {
            let host = &entry.value.host;
            query.is_empty()
                || host.alias.to_lowercase().contains(&query)
                || host.endpoint().to_lowercase().contains(&query)
                || self
                    .vault
                    .tag_names(&entry.value.tags)
                    .any(|tag| tag.to_lowercase().contains(&query))
        };
        let selected = self
            .sidebar_selection
            .and_then(|id| self.saved_host(id))
            .filter(matching);
        let selected = selected
            .or_else(|| self.vault.hosts.iter().find(matching))
            .map(|host| host.id);
        if let Some(id) = selected {
            self.connect_saved_host(id, window, cx);
        }
    }

    pub(super) fn connect_target(
        &mut self,
        target: TabTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.states_preview {
            self.close_overlay(window, cx);
            return;
        }
        let existing = self.tabs.iter().position(|tab| tab.target == target);
        if let Some(index) = existing
            && self.tabs[index].is_open()
        {
            let id = self.tabs[index].id;
            self.select_tab(id, window, cx);
            if let TabTarget::Saved(id) = target {
                self.remember_host(id, cx);
            }
            return;
        }
        let (host, saved_id, jump_host_id, startup_command) = match &target {
            TabTarget::Saved(id) => {
                let Some(host) = self.saved_host(*id) else {
                    return;
                };
                (
                    host.value.host.clone(),
                    Some(*id),
                    host.value.jump_host_id.clone(),
                    host.value.startup_command.clone(),
                )
            }
            TabTarget::AdHoc(host) => ((**host).clone(), None, None, None),
        };
        let id = self.next_tab;
        self.next_tab += 1;
        let (control, events) = self.ssh.start(
            ConnectionRequest {
                host,
                saved_id,
                jump_host_id,
                startup_command,
                inline_secret: None,
                probe: false,
            },
            TerminalSize::default(),
        );
        let sftp = cx.new(|cx| {
            SftpPane::new(
                id as u64,
                control.sftp(),
                self.settings.sftp_show_hidden,
                self.settings.sftp_double_click_action,
                self.settings.sftp_editor_command.clone(),
                cx,
            )
        });
        let tab = SessionTab {
            id,
            target: target.clone(),
            tree: PaneTree::Leaf(id),
            panes: vec![SessionPane::new(
                id,
                target,
                control,
                TerminalSize::default(),
                cx,
            )],
            active_pane: id,
            broadcast_input: false,
            sftp,
            tunnels: Vec::new(),
        };
        if let Some(index) = existing {
            self.tabs[index] = tab;
        } else {
            self.tabs.push(tab);
        }
        self.select_tab(id, window, cx);
        if let Some(id) = saved_id {
            self.remember_host(id, cx);
        }
        self.listen(Owner::Pane(id, id), events, window, cx);
    }

    pub(in crate::ui) fn start_probe(
        &mut self,
        request: ConnectionRequest,
        editor: WeakEntity<HostEditorDrawer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab;
        self.next_tab += 1;
        let (control, events) = self.ssh.start(request, TerminalSize::default());
        self.probe = Some(Probe {
            id,
            editor,
            _control: control,
        });
        self.listen(Owner::Probe(id), events, window, cx);
    }

    pub(super) fn listen(
        &self,
        owner: Owner,
        events: SessionEvents,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SessionEvents {
            mut messages,
            mut frames,
        } = events;
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = messages.recv().await {
                let result = this.update_in(cx, |workspace, window, cx| {
                    workspace.session_event(owner, event, window, cx);
                });
                if result.is_err() {
                    return;
                }
            }
            let _ = this.update_in(cx, |workspace, window, cx| {
                if let Owner::Probe(id) = owner
                    && workspace.probe.as_ref().is_some_and(|probe| probe.id == id)
                {
                    workspace.probe = None;
                }
                workspace.prune_prompts(window, cx);
            });
        })
        .detach();

        if let Owner::Pane(tab_id, pane_id) = owner {
            cx.spawn(async move |this, cx| {
                while frames.changed().await.is_ok() {
                    let frame = frames.borrow_and_update().clone();
                    let result = this.update(cx, |workspace, cx| {
                        if let Some(tab) = workspace.tabs.iter_mut().find(|tab| tab.id == tab_id)
                            && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id)
                        {
                            pane.frame = frame;
                            if workspace.active_tab == Some(tab_id) {
                                cx.notify();
                            }
                        }
                    });
                    if result.is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
    }

    fn session_event(
        &mut self,
        owner: Owner,
        event: SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.owns(owner) {
            return;
        }
        match event {
            SessionEvent::Trace(trace) => {
                if let Owner::Pane(tab_id, pane_id) = owner
                    && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
                    && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id)
                {
                    pane.trace = trace;
                    if self.active_tab == Some(tab_id) {
                        cx.notify();
                    }
                }
            }
            SessionEvent::HostKey(challenge) => {
                self.queue_prompt(owner, Prompt::HostKey(challenge), window, cx)
            }
            SessionEvent::Credential(challenge) => {
                let input = cx.new(|cx| InputState::new(window, cx).masked(true));
                let enter =
                    cx.subscribe_in(&input, window, |workspace, source, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. })
                            && matches!(workspace.prompts.front().map(|prompt| &prompt.content),
                            Some(Prompt::Credential { input, .. }) if input == source)
                        {
                            workspace.resolve_prompt(true, window, cx);
                        }
                    });
                self.queue_prompt(
                    owner,
                    Prompt::Credential {
                        challenge,
                        input,
                        _enter: enter,
                    },
                    window,
                    cx,
                );
            }
            SessionEvent::State(ConnectionState::Exited) => match owner {
                Owner::Pane(tab_id, pane_id) => {
                    self.close_pane_in_tab(tab_id, pane_id, window, cx);
                }
                Owner::Probe(_) => {
                    if let Some(probe) = &self.probe {
                        let _ = probe.editor.update(cx, |editor, cx| {
                            editor.probe_state(&ConnectionState::Exited, cx)
                        });
                    }
                }
            },
            SessionEvent::State(state) => {
                match owner {
                    Owner::Pane(tab_id, pane_id) => {
                        let mut newly_connected_host = None;
                        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
                            && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id)
                        {
                            let was_connected = matches!(pane.state, ConnectionState::Connected(_));
                            let is_connected = matches!(state, ConnectionState::Connected(_));
                            if !was_connected
                                && is_connected
                                && let TabTarget::Saved(host_id) = pane.target
                            {
                                newly_connected_host = Some(host_id);
                            }
                            if !state.is_open() {
                                pane.control = None;
                            }
                            pane.state = state;
                            let connected = tab.is_sftp_connected();
                            if !tab.is_open() {
                                tab.tunnels.clear();
                            }
                            tab.sftp
                                .update(cx, |browser, cx| browser.set_online(connected, cx));
                        }
                        if let Some(host_id) = newly_connected_host {
                            self.record_host_connected(host_id, cx);
                        }
                        if self.active_tab == Some(tab_id) {
                            self.open_sftp_if_visible(cx);
                        }
                    }
                    Owner::Probe(_) => {
                        if let Some(probe) = &self.probe {
                            let _ = probe
                                .editor
                                .update(cx, |editor, cx| editor.probe_state(&state, cx));
                        }
                    }
                }
                self.prune_prompts(window, cx);
                cx.notify();
            }
            SessionEvent::Clipboard(text) => {
                if matches!(owner, Owner::Pane(tab, pane) if self.active_ssh_tab().is_some_and(|active| active.id == tab && active.active_pane == pane))
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            SessionEvent::Title(title) => {
                if let Owner::Pane(tab_id, pane_id) = owner
                    && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
                    && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id)
                    && pane.title != title
                {
                    pane.title = title;
                    cx.notify();
                }
            }
            SessionEvent::InputWarning(message) => {
                if matches!(owner, Owner::Pane(tab, _) if self.active_tab == Some(tab)) {
                    self.terminal_feedback = Some(message);
                    cx.notify();
                }
            }
            SessionEvent::Latency(latency) => {
                if let Owner::Pane(tab_id, pane_id) = owner
                    && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
                    && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id)
                    && let ConnectionState::Connected(info) = &mut pane.state
                {
                    info.latency = latency;
                    if Some(tab_id) == self.active_tab {
                        cx.notify();
                    }
                }
            }
            SessionEvent::Bell => {
                if let Owner::Pane(tab_id, pane_id) = owner {
                    if self.settings.visual_bell {
                        if self.active_tab == Some(tab_id) {
                            self.trigger_visual_bell(pane_id, cx);
                        } else if self.bell_tabs.insert(tab_id) {
                            cx.notify();
                        }
                    }
                    if self.settings.audible_bell {
                        self.trigger_audible_bell(cx);
                    }
                }
            }
            SessionEvent::RemoteCwd(path) => {
                if let Owner::Pane(tab_id, pane_id) = owner
                    && self.settings.osc7_follow_sftp
                    && let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id)
                    && tab.active_pane == pane_id
                    && tab.panes.first().is_some_and(|primary| {
                        primary.id == pane_id && primary.target == tab.target
                    })
                {
                    let sftp = tab.sftp.clone();
                    sftp.update(cx, |browser, cx| browser.follow_cwd(path, cx));
                }
            }
        }
    }

    fn owns(&self, owner: Owner) -> bool {
        match owner {
            Owner::Pane(tab, pane) => self.tabs.iter().any(|entry| {
                entry.id == tab
                    && entry
                        .panes
                        .iter()
                        .any(|view| view.id == pane && view.control.is_some())
            }),
            Owner::Probe(id) => self.probe.as_ref().is_some_and(|probe| probe.id == id),
        }
    }

    fn queue_prompt(
        &mut self,
        owner: Owner,
        content: Prompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_empty = self.prompts.is_empty();
        self.prompts.push_back(PendingPrompt { owner, content });
        if was_empty {
            self.focus_prompt(window, cx);
        }
        cx.notify();
    }

    pub(super) fn prune_prompts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.prompts.front().map(|prompt| prompt.owner);
        let mut prompts = std::mem::take(&mut self.prompts);
        prompts.retain(|prompt| self.owns(prompt.owner));
        self.prompts = prompts;
        if previous != self.prompts.front().map(|prompt| prompt.owner) {
            self.focus_prompt(window, cx);
        }
    }

    pub(super) fn resolve_prompt(
        &mut self,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = self.prompts.pop_front() {
            match prompt.content {
                Prompt::HostKey(challenge) => {
                    let _ = challenge.decision.send(accept);
                }
                Prompt::Credential {
                    challenge, input, ..
                } => {
                    let secret =
                        accept.then(|| Zeroizing::new(input.read(cx).value().as_bytes().to_vec()));
                    let _ = challenge.decision.send(secret);
                }
            }
            self.focus_prompt(window, cx);
            cx.notify();
        } else if matches!(self.overlay, Overlay::HostKey(_)) {
            self.close_overlay(window, cx);
        }
    }

    fn focus_prompt(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match self.prompts.front().map(|prompt| &prompt.content) {
            Some(Prompt::HostKey(_)) => self.prompt_focus.clone(),
            Some(Prompt::Credential { input, .. }) => input.read(cx).focus_handle(cx),
            None => match &self.overlay {
                Overlay::HostEditor(editor) => editor.read(cx).focus_handle_for_alias(cx),
                Overlay::Management(editor) => editor.read(cx).initial_focus(cx),
                Overlay::SnippetPrompt(modal) => modal
                    .read(cx)
                    .initial_focus(cx)
                    .unwrap_or_else(|| self.active_focus()),
                Overlay::QuickConnect => self.command_input.read(cx).focus_handle(cx),
                _ => self.active_focus(),
            },
        };
        focus.focus(window, cx);
    }

    pub(super) fn prompt_layer(&self, cx: &App) -> Option<Stateful<Div>> {
        let prompt = self.prompts.front()?;
        let theme = cx.theme();
        let card = match &prompt.content {
            Prompt::HostKey(challenge) => {
                HostKeyVerifyDialog::challenge(Some(challenge), cx).into_any_element()
            }
            Prompt::Credential {
                challenge, input, ..
            } => column()
                .id("SshCredentialDialog")
                .occlude()
                .p(SPACE_LG)
                .gap(SPACE_MD)
                .rounded(RADIUS_LG)
                .border(HAIRLINE)
                .border_color(theme.border)
                .bg(theme.group_box)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(challenge.kind.label()),
                )
                .child(
                    mono(cx)
                        .truncate()
                        .text_color(theme.secondary_foreground)
                        .child(challenge.endpoint.clone()),
                )
                .child(
                    row()
                        .px(SPACE_SM)
                        .rounded(RADIUS_SM)
                        .border(HAIRLINE)
                        .border_color(theme.border)
                        .bg(theme.background)
                        .child(Input::new(input).control_md().appearance(false).p_0()),
                )
                .child(
                    row()
                        .gap(SPACE_SM)
                        .justify_end()
                        .child(
                            ActionButton::element("CancelCredential", "Cancel", false, cx)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(CloseOverlay), cx)
                                }),
                        )
                        .child(
                            ActionButton::element("ContinueCredential", "Continue", true, cx)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(AcceptSshPrompt), cx)
                                }),
                        ),
                )
                .into_any_element(),
        };
        Some(
            div()
                .id("SshPromptLayer")
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&self.prompt_focus)
                .child(
                    row()
                        .size_full()
                        .justify_center()
                        .px(SPACE_LG)
                        .child(div().w(px(800.0)).max_w_full().child(card)),
                ),
        )
    }

    pub(in crate::ui) fn terminal_input_for(
        &mut self,
        pane_id: Option<usize>,
        command: TerminalCommand,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.active_ssh_tab() else {
            return false;
        };
        let pane = tab.pane();
        if !pane_id.is_none_or(|id| pane.id == id) {
            return false;
        }
        let local_command = matches!(
            command,
            TerminalCommand::Copy
                | TerminalCommand::Scroll(_)
                | TerminalCommand::ScrollTo(_)
                | TerminalCommand::PageScroll { .. }
                | TerminalCommand::ClearScrollback
                | TerminalCommand::SelectStart { .. }
                | TerminalCommand::SelectUpdate(_)
                | TerminalCommand::SelectClear
                | TerminalCommand::SearchSet(_)
                | TerminalCommand::SearchStep { .. }
                | TerminalCommand::SearchClear
        );
        let is_local_page = matches!(
            &command,
            TerminalCommand::Key(key)
                if pane.frame.as_ref().is_some_and(|frame| {
                    rsterm::ssh::terminal::local_scrollback_page(key, frame.mode).is_some()
                })
        );
        let resets_blink = !is_local_page
            && matches!(
                command,
                TerminalCommand::Key(_)
                    | TerminalCommand::Text(_)
                    | TerminalCommand::Paste(_)
                    | TerminalCommand::Snippet { .. }
            );
        let target_pane_id = pane.id;
        let broadcast_active = tab.broadcast_input && tab.panes.len() >= 2;
        if broadcast_active
            && !local_command
            && !is_local_page
            && command.clone_for_broadcast().is_some()
        {
            if matches!(&command, TerminalCommand::Paste(text) if text.len() > 1024 * 1024) {
                let feedback = Some("The terminal accepts up to 1 MiB per paste.");
                if std::mem::replace(&mut self.terminal_feedback, feedback) != feedback {
                    cx.notify();
                }
                return true;
            }
            let pane_states: Vec<_> = tab
                .panes
                .iter()
                .map(|p| {
                    (
                        p.id,
                        matches!(p.state, ConnectionState::Connected(_)) && p.control.is_some(),
                    )
                })
                .collect();
            let targets = resolve_broadcast_targets(&pane_states, tab.active_pane, true);
            if targets.is_empty() {
                return false;
            }
            let mut all_ok = true;
            for id in targets {
                if let Some(target_pane) = tab.panes.iter().find(|p| p.id == id)
                    && let Some(control) = target_pane.control.as_ref()
                    && let Some(cloned) = command.clone_for_broadcast()
                    && !control.command(cloned)
                {
                    all_ok = false;
                }
            }
            let feedback = if all_ok {
                None
            } else {
                Some("Terminal input is busy. Try again.")
            };
            if resets_blink {
                self.reset_cursor_blink(cx);
            }
            if std::mem::replace(&mut self.terminal_feedback, feedback) != feedback {
                cx.notify();
            }
            return true;
        }

        let Some(control) = pane
            .control
            .as_ref()
            .filter(|_| local_command || matches!(pane.state, ConnectionState::Connected(_)))
        else {
            return false;
        };
        let feedback = if matches!(&command, TerminalCommand::Paste(text) if text.len() > 1024 * 1024)
        {
            Some("The terminal accepts up to 1 MiB per paste.")
        } else if control.command(command) {
            None
        } else {
            Some("Terminal input is busy. Try again.")
        };
        if is_local_page {
            self.flash_scrollbar(target_pane_id, cx);
        }
        if resets_blink {
            self.reset_cursor_blink(cx);
        }
        if std::mem::replace(&mut self.terminal_feedback, feedback) != feedback {
            cx.notify();
        }
        true
    }

    pub(in crate::ui) fn resize_terminal(
        &mut self,
        id: usize,
        size: TerminalSize,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
            && let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == id)
        {
            pane.size = size;
            if let Some(control) = &pane.control {
                control.resize(size);
            }
            if let ConnectionState::Connected(info) = &mut pane.state {
                info.size = size;
                cx.notify();
            }
        }
    }

    pub(in crate::ui) fn disconnect_pane(
        &mut self,
        pane_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
        {
            if let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id) {
                pane.control = None;
                pane.state = ConnectionState::Disconnected;
            }
            let connected = tab.is_connected();
            if !tab.is_open() {
                tab.tunnels.clear();
            }
            tab.sftp
                .update(cx, |browser, cx| browser.set_online(connected, cx));
        }
        self.prune_prompts(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn disconnect_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.active_ssh_tab().map(|tab| tab.active_pane) {
            self.disconnect_pane(pane_id, window, cx);
        }
    }

    pub(in crate::ui) fn reconnect_pane(
        &mut self,
        pane_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.states_preview {
            return;
        }
        let Some(tab_index) = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active_tab)
        else {
            return;
        };
        let Some(pane_index) = self.tabs[tab_index]
            .panes
            .iter()
            .position(|pane| pane.id == pane_id)
        else {
            return;
        };
        if self.tabs[tab_index].panes[pane_index].state.is_open() {
            return;
        }
        let tab_id = self.tabs[tab_index].id;
        let pane_size = self.tabs[tab_index].panes[pane_index].size;
        let target = self.tabs[tab_index].panes[pane_index].target.clone();

        // If a sibling pane in the same tab is still connected, open a new PTY on its connection.
        let sibling_split = self.tabs[tab_index]
            .panes
            .iter()
            .find(|pane| {
                pane.id != pane_id
                    && pane.target == target
                    && matches!(pane.state, ConnectionState::Connected(_))
            })
            .and_then(|pane| pane.control.as_ref())
            .and_then(|control| control.split(pane_size));

        let (control, events) = if let Some(opened) = sibling_split {
            opened
        } else {
            let (host, saved_id, jump_host_id, startup_command) = match &target {
                TabTarget::Saved(id) => {
                    let Some(saved) = self.saved_host(*id) else {
                        return;
                    };
                    (
                        saved.value.host.clone(),
                        Some(*id),
                        saved.value.jump_host_id.clone(),
                        saved.value.startup_command.clone(),
                    )
                }
                TabTarget::AdHoc(host) => ((**host).clone(), None, None, None),
            };
            let (control, events) = self.ssh.start(
                ConnectionRequest {
                    host,
                    saved_id,
                    jump_host_id,
                    startup_command,
                    inline_secret: None,
                    probe: false,
                },
                pane_size,
            );
            if self.tabs[tab_index].target == target {
                let sftp_access = control.sftp();
                self.tabs[tab_index]
                    .sftp
                    .update(cx, |sftp, cx| sftp.reattach(sftp_access, cx));
            }
            (control, events)
        };

        let pane = &mut self.tabs[tab_index].panes[pane_index];
        pane.state = ConnectionState::Connecting;
        pane.control = Some(control);
        pane.frame = None;
        pane.title = None;
        pane.trace = rsterm::domain::trace::HandshakeTrace::default();
        pane.trace_expanded = false;
        self.terminal_feedback = None;
        self.focus_pane(pane_id, window, cx);
        self.listen(Owner::Pane(tab_id, pane_id), events, window, cx);
    }

    pub(super) fn reconnect_active_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane_id) = self.active_ssh_tab().map(|tab| tab.active_pane) {
            self.reconnect_pane(pane_id, window, cx);
        }
    }

    pub(super) fn edit_failed_auth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.states_preview {
            self.edit_selected_host(window, cx);
            return;
        }
        let Some(tab) = self.active_ssh_tab() else {
            return;
        };
        match &tab.pane().target {
            TabTarget::Saved(id) => {
                if let Some(host) = self.saved_host(*id).cloned() {
                    self.show_editor_for(Some(host), None, None, true, window, cx);
                }
            }
            TabTarget::AdHoc(host) => {
                self.show_editor_for(None, Some((**host).clone()), None, true, window, cx)
            }
        }
    }
}
