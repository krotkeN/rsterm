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

use super::{Overlay, SessionTab, TabTarget, WorkspaceMain};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Tab(usize),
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
    pub(super) fn active_ssh_tab(&self) -> Option<&SessionTab> {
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
            && self.tabs[index].state.is_open()
        {
            let id = self.tabs[index].id;
            self.select_tab(id, window, cx);
            if let TabTarget::Saved(id) = target {
                self.remember_host(id, cx);
            }
            return;
        }
        let (host, saved_id) = match &target {
            TabTarget::Saved(id) => {
                let Some(host) = self.saved_host(*id) else {
                    return;
                };
                (host.value.host.clone(), Some(*id))
            }
            TabTarget::AdHoc(host) => (host.clone(), None),
        };
        let id = self.next_tab;
        self.next_tab += 1;
        let (control, events) = self.ssh.start(
            ConnectionRequest {
                host,
                saved_id,
                inline_secret: None,
                probe: false,
            },
            self.terminal_size,
        );
        let sftp = cx.new(|_| SftpPane::new(control.sftp()));
        let tab = SessionTab {
            id,
            target,
            state: ConnectionState::Connecting,
            control: Some(control),
            frame: None,
            sftp,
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
        self.listen(Owner::Tab(id), events, window, cx);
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
        let (control, events) = self.ssh.start(request, self.terminal_size);
        self.probe = Some(Probe {
            id,
            editor,
            _control: control,
        });
        self.listen(Owner::Probe(id), events, window, cx);
    }

    fn listen(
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

        if let Owner::Tab(id) = owner {
            cx.spawn(async move |this, cx| {
                while frames.changed().await.is_ok() {
                    let frame = frames.borrow_and_update().clone();
                    let result = this.update(cx, |workspace, cx| {
                        if let Some(tab) = workspace.tabs.iter_mut().find(|tab| tab.id == id) {
                            tab.frame = frame;
                            if workspace.active_tab == Some(id) {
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
            SessionEvent::State(state) => {
                match owner {
                    Owner::Tab(id) => {
                        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                            let connected = matches!(state, ConnectionState::Connected(_));
                            tab.sftp
                                .update(cx, |pane, cx| pane.set_online(connected, cx));
                            if !state.is_open() {
                                tab.control = None;
                            }
                            tab.state = state;
                        }
                        if self.active_tab == Some(id) {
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
                if matches!(owner, Owner::Tab(id) if self.active_tab == Some(id)) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            SessionEvent::Latency(latency) => {
                if let Owner::Tab(id) = owner
                    && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id)
                    && let ConnectionState::Connected(info) = &mut tab.state
                {
                    info.latency = latency;
                    if Some(id) == self.active_tab {
                        cx.notify();
                    }
                }
            }
        }
    }

    fn owns(&self, owner: Owner) -> bool {
        match owner {
            Owner::Tab(id) => self
                .tabs
                .iter()
                .any(|tab| tab.id == id && tab.control.is_some()),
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
                Overlay::QuickConnect => self.command_input.read(cx).focus_handle(cx),
                _ => self.terminal_focus.clone(),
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
                        .child(Input::new(input).appearance(false).p_0()),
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

    pub(in crate::ui) fn terminal_input(
        &mut self,
        command: TerminalCommand,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(control) = self
            .active_ssh_tab()
            .filter(|tab| matches!(tab.state, ConnectionState::Connected(_)))
            .and_then(|tab| tab.control.as_ref())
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
        if self.active_tab != Some(id) {
            return;
        }
        self.terminal_size = size;
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            if let Some(control) = &tab.control {
                control.resize(size);
            }
            if let ConnectionState::Connected(info) = &mut tab.state {
                info.size = size;
                cx.notify();
            }
        }
    }

    pub(in crate::ui) fn disconnect_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
        {
            tab.control = None;
            tab.state = ConnectionState::Disconnected;
            tab.sftp.update(cx, |pane, cx| pane.set_online(false, cx));
        }
        self.prune_prompts(window, cx);
        cx.notify();
    }

    pub(super) fn edit_failed_auth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.states_preview {
            self.edit_selected_host(window, cx);
            return;
        }
        let Some(tab) = self.active_ssh_tab() else {
            return;
        };
        match &tab.target {
            TabTarget::Saved(id) => {
                if let Some(host) = self.saved_host(*id).cloned() {
                    self.show_editor_for(Some(host), None, true, window, cx);
                }
            }
            TabTarget::AdHoc(host) => {
                self.show_editor_for(None, Some(host.clone()), true, window, cx)
            }
        }
    }
}
