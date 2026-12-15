use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath,
    input::{Input, InputState, Textarea, TextareaState},
    select::{Select, SelectState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::{
    domain::{
        forward::{Destination, ForwardKind, ForwardRule},
        host::{AuthMethod, HostRecord, KnownHostKey, RecordId, Saved},
        settings::SidebarSection,
        snippet::{Snippet, parse_snippet_variables, render_snippet_template},
    },
    ssh::{
        runtime::ConnectionState,
        terminal::TerminalCommand,
        tunnels::{TunnelControl, TunnelState},
    },
    storage::vault::VaultSnapshot,
};

use crate::app::CloseOverlay;
use crate::theme::metrics::CONTROL_RADIUS;
use crate::theme::tokens::{RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{ActionButton, ButtonVariant, ContextMenuExt as _, ControlStyle as _},
    dot, icon, icon_button, menu_item, mono, row, separator,
    snippet_prompt_modal::{SnippetPromptModal, SnippetPromptTarget},
    tag,
    vault_worker::VaultWorker,
};

use super::{Overlay, SessionTab, TabTarget};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::ui) enum SidebarView {
    #[default]
    Hosts,
    Keychain,
    Snippets,
    Forwards,
}

impl SidebarView {
    pub fn from_section(section: SidebarSection) -> Self {
        match section {
            SidebarSection::Hosts => Self::Hosts,
            SidebarSection::Keychain => Self::Keychain,
            SidebarSection::Snippets => Self::Snippets,
            SidebarSection::Forwards => Self::Forwards,
        }
    }

    pub fn to_section(self) -> SidebarSection {
        match self {
            Self::Hosts => SidebarSection::Hosts,
            Self::Keychain => SidebarSection::Keychain,
            Self::Snippets => SidebarSection::Snippets,
            Self::Forwards => SidebarSection::Forwards,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hosts => "Hosts",
            Self::Keychain => "Keychain",
            Self::Snippets => "Snippets",
            Self::Forwards => "Forwards",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum RecordAction {
    ClearSecret(RecordId),
    RevokeKnownKey(RecordId),
    DeleteSnippet(RecordId),
    DeleteForward(RecordId),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::ui) enum ManagementRow {
    Credential(RecordId),
    KnownKey(RecordId),
    Snippet(RecordId),
    Forward(RecordId),
}

pub(in crate::ui) struct LiveTunnel {
    pub rule_id: RecordId,
    pub state: TunnelState,
    _control: TunnelControl,
}

impl LiveTunnel {
    pub fn active(&self) -> bool {
        matches!(self.state, TunnelState::Active(_))
    }

    pub fn running(&self) -> bool {
        matches!(self.state, TunnelState::Starting | TunnelState::Active(_))
    }
}

enum EditorMode {
    Snippet {
        original: Option<Saved<Snippet>>,
        name: Entity<InputState>,
        command: Entity<TextareaState>,
        description: Entity<InputState>,
        tags: Entity<InputState>,
    },
    Forward {
        original: Option<Saved<ForwardRule>>,
        name: Entity<InputState>,
        kind: ForwardKind,
        host_select: Entity<SelectState<Vec<SharedString>>>,
        host_ids: Vec<Option<RecordId>>,
        bind_ip: Entity<InputState>,
        bind_port: Entity<InputState>,
        dest_host: Entity<InputState>,
        dest_port: Entity<InputState>,
    },
}

pub(super) struct ManagementEditor {
    mode: EditorMode,
    workspace: WeakEntity<WorkspaceMain>,
    worker: Option<VaultWorker>,
    pending: bool,
    deleting: bool,
    status: Option<(String, bool)>,
}

impl ManagementEditor {
    fn snippet(
        original: Option<Saved<Snippet>>,
        worker: Option<VaultWorker>,
        workspace: WeakEntity<WorkspaceMain>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = original
            .as_ref()
            .map(|saved| saved.value.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.name)
                .placeholder("Snippet title")
        });
        let command = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(initial.command)
                .placeholder("systemctl restart {{service:nginx}}")
                .auto_grow(3, 8)
        });
        let description = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.description)
                .placeholder("Optional note")
        });
        let tags = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.tags.join(", "))
                .placeholder("ops, deploy")
        });
        Self {
            mode: EditorMode::Snippet {
                original,
                name,
                command,
                description,
                tags,
            },
            workspace,
            worker,
            pending: false,
            deleting: false,
            status: None,
        }
    }

    fn forward(
        original: Option<Saved<ForwardRule>>,
        snapshot: &VaultSnapshot,
        worker: Option<VaultWorker>,
        workspace: WeakEntity<WorkspaceMain>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = original
            .as_ref()
            .map(|saved| saved.value.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.name)
                .placeholder("Postgres tunnel")
        });
        let mut host_labels = vec![SharedString::from("Any active session")];
        let mut host_ids = vec![None];
        for entry in &snapshot.hosts {
            host_labels.push(entry.value.host.alias.clone().into());
            host_ids.push(Some(entry.id));
        }
        let selected = host_ids
            .iter()
            .position(|id| *id == initial.host)
            .unwrap_or_default();
        let host_select =
            cx.new(|cx| SelectState::new(host_labels, Some(IndexPath::new(selected)), window, cx));
        let bind_ip = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.bind_ip.to_string())
                .placeholder("127.0.0.1")
        });
        let bind_port = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(if initial.bind_port == 0 {
                    String::new()
                } else {
                    initial.bind_port.to_string()
                })
                .placeholder("0 (auto) or 1-65535")
        });
        let (dest_h, dest_p) = initial.destination.map_or_else(
            || (String::new(), String::new()),
            |dest| (dest.host, dest.port.to_string()),
        );
        let dest_host = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(dest_h)
                .placeholder("127.0.0.1 or internal.host")
        });
        let dest_port = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(dest_p)
                .placeholder("5432")
        });
        Self {
            mode: EditorMode::Forward {
                original,
                name,
                kind: initial.kind,
                host_select,
                host_ids,
                bind_ip,
                bind_port,
                dest_host,
                dest_port,
            },
            workspace,
            worker,
            pending: false,
            deleting: false,
            status: None,
        }
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn initial_focus(&self, cx: &App) -> FocusHandle {
        match &self.mode {
            EditorMode::Snippet { name, .. } | EditorMode::Forward { name, .. } => {
                name.read(cx).focus_handle(cx)
            }
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(worker) = self.worker.clone() else {
            let _ = self
                .workspace
                .update(cx, |workspace, cx| workspace.close_overlay(window, cx));
            return;
        };
        match &self.mode {
            EditorMode::Snippet {
                original,
                name,
                command,
                description,
                tags,
            } => {
                let snippet = Snippet {
                    name: name.read(cx).value().trim().to_owned(),
                    command: command.read(cx).value().to_string(),
                    description: description.read(cx).value().trim().to_owned(),
                    tags: tags
                        .read(cx)
                        .value()
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_owned)
                        .collect(),
                };
                if snippet.name.is_empty() || snippet.command.trim().is_empty() {
                    self.status = Some(("A snippet needs a name and a command.".into(), true));
                    cx.notify();
                    return;
                }
                let id = original.as_ref().map(|saved| saved.id);
                self.pending = true;
                self.status = None;
                cx.notify();
                let task = worker.request(move |vault| {
                    vault
                        .save_snippet(id, &snippet)
                        .map_err(|error| error.to_string())?;
                    vault.snapshot().map_err(|error| error.to_string())
                });
                self.finish_task(task, None, window, cx);
            }
            EditorMode::Forward {
                original,
                name,
                kind,
                host_select,
                host_ids,
                bind_ip,
                bind_port,
                dest_host,
                dest_port,
            } => {
                let ip_raw = bind_ip.read(cx).value();
                let ip_text = if ip_raw.trim().is_empty() {
                    "127.0.0.1"
                } else {
                    ip_raw.trim()
                };
                let Ok(ip) = ip_text.parse::<IpAddr>() else {
                    self.status = Some((
                        "Enter a valid bind IP address (e.g. 127.0.0.1).".into(),
                        true,
                    ));
                    cx.notify();
                    return;
                };
                let port_raw = bind_port.read(cx).value();
                let bind_port = if port_raw.trim().is_empty() {
                    0
                } else if let Ok(port) = port_raw.trim().parse::<u16>() {
                    port
                } else {
                    self.status = Some(("Enter a bind port from 0 to 65535.".into(), true));
                    cx.notify();
                    return;
                };
                let destination = if *kind == ForwardKind::Dynamic {
                    None
                } else {
                    let host = dest_host.read(cx).value().trim().to_owned();
                    let Ok(port) = dest_port.read(cx).value().trim().parse::<u16>() else {
                        self.status =
                            Some(("Enter a destination port from 1 to 65535.".into(), true));
                        cx.notify();
                        return;
                    };
                    Some(Destination { host, port })
                };
                let host = host_select
                    .read(cx)
                    .selected_index(cx)
                    .and_then(|index| host_ids.get(index.row))
                    .copied()
                    .flatten();
                let rule = ForwardRule {
                    name: name.read(cx).value().trim().to_owned(),
                    host,
                    kind: *kind,
                    bind_ip: ip,
                    bind_port,
                    destination,
                };
                if let Err(message) = rule.validate() {
                    self.status = Some((message.into(), true));
                    cx.notify();
                    return;
                }
                let id = original.as_ref().map(|saved| saved.id);
                self.pending = true;
                self.status = None;
                cx.notify();
                let task = worker.request(move |vault| {
                    vault
                        .save_forward(id, &rule)
                        .map_err(|error| error.to_string())?;
                    vault.snapshot().map_err(|error| error.to_string())
                });
                self.finish_task(task, id, window, cx);
            }
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(worker) = self.worker.clone() else {
            return;
        };
        match &self.mode {
            EditorMode::Snippet {
                original: Some(saved),
                ..
            } => {
                let id = saved.id;
                self.pending = true;
                self.deleting = false;
                self.status = None;
                cx.notify();
                let task = worker.request(move |vault| {
                    vault
                        .delete_snippet(id)
                        .map_err(|error| error.to_string())?;
                    vault.snapshot().map_err(|error| error.to_string())
                });
                self.finish_task(task, None, window, cx);
            }
            EditorMode::Forward {
                original: Some(saved),
                ..
            } => {
                let id = saved.id;
                self.pending = true;
                self.deleting = false;
                self.status = None;
                cx.notify();
                let task = worker.request(move |vault| {
                    vault
                        .delete_forward(id)
                        .map_err(|error| error.to_string())?;
                    vault.snapshot().map_err(|error| error.to_string())
                });
                self.finish_task(task, Some(id), window, cx);
            }
            _ => {}
        }
    }

    fn finish_task(
        &self,
        task: impl Future<Output = Result<VaultSnapshot, String>> + 'static,
        stopped_forward: Option<RecordId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.pending = false;
                match result {
                    Ok(snapshot) => {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.management_saved(Ok(snapshot), stopped_forward, window, cx);
                        });
                    }
                    Err(error) => {
                        editor.status = Some((error, true));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn field(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
        column()
            .gap(SPACE_XS)
            .child(
                div()
                    .text_color(cx.theme().secondary_foreground)
                    .child(label),
            )
            .child(control)
    }

    fn input(state: &Entity<InputState>, mono_font: bool, cx: &App) -> Div {
        div().child(Input::new(state).control_md().when(mono_font, |field| {
            field.font_family(cx.theme().mono_font_family.clone())
        }))
    }
}

impl Render for ManagementEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (title, is_edit, delete_label) = match &self.mode {
            EditorMode::Snippet { original, .. } => (
                if original.is_some() {
                    "Edit Snippet"
                } else {
                    "New Snippet"
                },
                original.is_some(),
                "Delete Snippet",
            ),
            EditorMode::Forward { original, .. } => (
                if original.is_some() {
                    "Edit Port Forward"
                } else {
                    "New Port Forward"
                },
                original.is_some(),
                "Delete Forward",
            ),
        };
        let body = match &self.mode {
            EditorMode::Snippet {
                name,
                command,
                description,
                tags,
                ..
            } => column()
                .gap(SPACE_MD)
                .child(Self::field("Name", Self::input(name, false, cx), cx))
                .child(Self::field(
                    "Command",
                    div()
                        .p(SPACE_SM)
                        .rounded(CONTROL_RADIUS)
                        .bg(theme.background)
                        .border(HAIRLINE)
                        .border_color(theme.border)
                        .font_family(theme.mono_font_family.clone())
                        .child(
                            Textarea::new(command)
                                .appearance(false)
                                .bordered(false)
                                .h(px(96.0)),
                        ),
                    cx,
                ))
                .child(Self::field(
                    "Description",
                    Self::input(description, false, cx),
                    cx,
                ))
                .child(Self::field(
                    "Tags (comma-separated)",
                    Self::input(tags, false, cx),
                    cx,
                ))
                .into_any_element(),
            EditorMode::Forward {
                name,
                kind,
                host_select,
                bind_ip,
                bind_port,
                dest_host,
                dest_port,
                ..
            } => {
                let kind = *kind;
                let bind_label = match kind {
                    ForwardKind::Remote => "Remote Bind Address",
                    ForwardKind::Local | ForwardKind::Dynamic => "Local Bind Address",
                };
                let dest_label = match kind {
                    ForwardKind::Remote => "Local Target",
                    ForwardKind::Local | ForwardKind::Dynamic => "Remote Target",
                };
                column()
                    .gap(SPACE_MD)
                    .child(Self::field(
                        "Type",
                        row()
                            .gap(SPACE_XS)
                            .children(ForwardKind::ALL.map(|option| {
                                let selected = kind == option;
                                ActionButton::element((ElementId::from("ForwardKind"), option.label()), option.label(), selected, cx)
                                    .flex_1()
                                    .min_w_0()
                                    .on_click(cx.listener(move |editor, _, _, cx| {
                                        if let EditorMode::Forward { kind, .. } = &mut editor.mode {
                                            *kind = option;
                                            editor.status = None;
                                            cx.notify();
                                        }
                                    }))
                            })),
                        cx,
                    ))
                    .child(Self::field("Name", Self::input(name, false, cx), cx))
                    .child(Self::field(
                        "Session Scope",
                        div().child(Select::new(host_select).control_md()),
                        cx,
                    ))
                    .child(Self::field(
                        bind_label,
                        row()
                            .gap(SPACE_SM)
                            .child(div().flex_1().min_w_0().child(Self::input(bind_ip, true, cx)))
                            .child(div().w(px(120.0)).child(Self::input(bind_port, true, cx))),
                        cx,
                    ))
                    .when(kind != ForwardKind::Dynamic, |form| {
                        form.child(Self::field(
                            dest_label,
                            row()
                                .gap(SPACE_SM)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Self::input(dest_host, true, cx)),
                                )
                                .child(
                                    div().w(px(120.0)).child(Self::input(dest_port, true, cx)),
                                ),
                            cx,
                        ))
                    })
                    .when(kind == ForwardKind::Dynamic, |form| {
                        form.child(
                            div()
                                .p(SPACE_SM)
                                .rounded(RADIUS_SM)
                                .bg(theme.background)
                                .border(HAIRLINE)
                                .border_color(theme.border)
                                .text_color(theme.secondary_foreground)
                                .child("SOCKS5 proxy binds to loopback (127.0.0.1 / ::1) and forwards client destinations over SSH."),
                        )
                    })
                    .into_any_element()
            }
        };

        column()
            .id("ManagementEditorDrawer")
            .size_full()
            .occlude()
            .bg(theme.sidebar)
            .border_l(HAIRLINE)
            .border_color(theme.border)
            .child(
                row()
                    .h(px(48.0))
                    .flex_shrink_0()
                    .px(SPACE_LG)
                    .justify_between()
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        icon_button(
                            "CloseManagementEditor",
                            IconName::X,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Close (Esc)").build(window, cx))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseOverlay), cx)
                        }),
                    ),
            )
            .child(
                column()
                    .id("ManagementEditorBody")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(SPACE_LG)
                    .gap(SPACE_LG)
                    .child(body)
                    .children(self.status.as_ref().map(|(message, is_error)| {
                        div()
                            .p(SPACE_SM)
                            .rounded(RADIUS_SM)
                            .bg(theme.background)
                            .border(HAIRLINE)
                            .border_color(if *is_error {
                                theme.danger
                            } else {
                                theme.border
                            })
                            .text_color(if *is_error {
                                theme.danger
                            } else {
                                theme.secondary_foreground
                            })
                            .child(message.clone())
                    }))
                    .when(is_edit && self.worker.is_some(), |section| {
                        section.child(separator(cx)).child(if self.deleting {
                            row()
                                .gap(SPACE_SM)
                                .justify_between()
                                .child(
                                    div()
                                        .text_color(theme.danger)
                                        .child("Delete this item permanently?"),
                                )
                                .child(
                                    row()
                                        .gap(SPACE_XS)
                                        .child(
                                            ActionButton::element(
                                                "CancelDeleteRecord",
                                                "Cancel",
                                                false,
                                                cx,
                                            )
                                            .on_click(
                                                cx.listener(|editor, _, _, cx| {
                                                    editor.deleting = false;
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            ActionButton::danger(
                                                "ConfirmDeleteRecord",
                                                "Delete",
                                                None,
                                                cx,
                                            )
                                            .on_click(
                                                cx.listener(|editor, _, window, cx| {
                                                    editor.delete(window, cx);
                                                }),
                                            ),
                                        ),
                                )
                        } else {
                            row().child(
                                ActionButton::danger(
                                    "RequestDeleteRecord",
                                    delete_label,
                                    Some(IconName::Trash),
                                    cx,
                                )
                                .on_click(cx.listener(
                                    |editor, _, _, cx| {
                                        editor.deleting = true;
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                    }),
            )
            .child(
                row()
                    .h(px(52.0))
                    .flex_shrink_0()
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .justify_end()
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .child(
                        ActionButton::element("CancelManagementSave", "Cancel", false, cx)
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(CloseOverlay), cx)
                            }),
                    )
                    .child(
                        ActionButton::element(
                            "SaveManagementRecord",
                            if self.pending { "Saving…" } else { "Save" },
                            true,
                            cx,
                        )
                        .on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx))),
                    ),
            )
    }
}

impl WorkspaceMain {
    pub(in crate::ui) fn switch_sidebar(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_history.visit(&self.sidebar_view, &view);
        self.show_sidebar_view(view, window, cx);
    }

    pub(in crate::ui) fn navigate_sidebar_history(
        &mut self,
        direction: rsterm::domain::navigation::HistoryDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm_record.take().is_some() {
            cx.notify();
            return;
        }
        self.sidebar_history.retain(|view| {
            self.settings
                .workspace
                .sidebar_modules
                .allows(view.to_section())
        });
        if let Some(view) = self.sidebar_history.step(&self.sidebar_view, direction) {
            self.show_sidebar_view(view, window, cx);
        }
    }

    fn show_sidebar_view(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_view = view;
        let section = view.to_section();
        if self.settings.workspace.active_sidebar_view != section {
            self.settings.workspace.active_sidebar_view = section;
            self.persist_settings(cx);
        }
        self.confirm_record = None;
        if view == SidebarView::Keychain && !self.states_preview {
            self.load_vault(cx);
        }
        self.sidebar_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn management_saved(
        &mut self,
        snapshot: Result<VaultSnapshot, String>,
        stopped_forward: Option<RecordId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        if let Some(id) = stopped_forward {
            self.stop_tunnels_for_rule(id);
        }
        self.replace_snapshot(snapshot);
        self.schedule_debounced_sync(cx);
        self.close_overlay(window, cx);
    }

    pub(in crate::ui) fn insert_snippet(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert_snippet_with(id, self.run_snippets, self.broadcast_snippets, window, cx);
    }

    pub(in crate::ui) fn insert_snippet_with(
        &mut self,
        id: RecordId,
        execute: bool,
        broadcast: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snippet) = self
            .vault
            .snippets
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.value.clone())
        else {
            return;
        };
        let effective_broadcast = broadcast
            || self
                .active_ssh_tab()
                .is_some_and(|tab| tab.broadcast_input && tab.panes.len() >= 2);
        let variables = parse_snippet_variables(&snippet.command);
        if variables.is_empty() {
            let rendered = render_snippet_template(&snippet.command, &BTreeMap::new());
            self.deliver_snippet_command(rendered, execute, effective_broadcast, window, cx);
            return;
        }
        let target_panes = self.snippet_target_count(effective_broadcast);
        if target_panes == 0 {
            if !matches!(self.overlay, Overlay::None) {
                self.overlay = Overlay::None;
            }
            self.terminal_feedback = Some("Connect to a host before inserting a snippet.");
            self.active_focus().focus(window, cx);
            cx.notify();
            return;
        }
        let workspace = cx.entity().downgrade();
        let modal = cx.new(|cx| {
            SnippetPromptModal::new(
                &snippet,
                variables,
                SnippetPromptTarget {
                    execute,
                    broadcast: effective_broadcast,
                    target_panes,
                },
                workspace,
                window,
                cx,
            )
        });
        if let Some(focus) = modal.read(cx).initial_focus(cx) {
            focus.focus(window, cx);
        }
        self.overlay = Overlay::SnippetPrompt(modal);
        cx.notify();
    }

    fn snippet_target_count(&self, broadcast: bool) -> usize {
        let Some(tab) = self.active_ssh_tab() else {
            return 0;
        };
        if broadcast {
            tab.panes
                .iter()
                .filter(|pane| {
                    matches!(pane.state, ConnectionState::Connected(_)) && pane.control.is_some()
                })
                .count()
        } else {
            let pane = tab.pane();
            usize::from(
                matches!(pane.state, ConnectionState::Connected(_)) && pane.control.is_some(),
            )
        }
    }

    pub(in crate::ui) fn deliver_snippet_command(
        &mut self,
        command: String,
        execute: bool,
        broadcast: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.overlay, Overlay::None) {
            self.overlay = Overlay::None;
        }
        let effective_broadcast = broadcast
            || self
                .active_ssh_tab()
                .is_some_and(|tab| tab.broadcast_input && tab.panes.len() >= 2);
        let sent = if let Some(tab) = self.active_ssh_tab() {
            let controls: Vec<_> = if effective_broadcast {
                tab.panes
                    .iter()
                    .filter(|pane| matches!(pane.state, ConnectionState::Connected(_)))
                    .filter_map(|pane| pane.control.as_ref())
                    .collect()
            } else {
                let pane = tab.pane();
                matches!(pane.state, ConnectionState::Connected(_))
                    .then_some(pane.control.as_ref())
                    .flatten()
                    .into_iter()
                    .collect()
            };
            if controls.is_empty() {
                Err("Connect to a host before inserting a snippet.")
            } else {
                let mut ok = true;
                for control in controls {
                    if !control.command(TerminalCommand::Snippet {
                        command: command.clone(),
                        execute,
                    }) {
                        ok = false;
                    }
                }
                if ok {
                    Ok(())
                } else {
                    Err("Terminal input is busy. Try again.")
                }
            }
        } else {
            Err("Connect to a host before inserting a snippet.")
        };
        if sent.is_ok() && self.hosts_page_active {
            self.hosts_page_active = false;
            self.persist_last_view(false, cx);
        }
        self.terminal_feedback = sent.err();
        self.active_focus().focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn open_snippet_editor(
        &mut self,
        original: Option<Saved<Snippet>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault_busy || !matches!(self.overlay, Overlay::None) {
            return;
        }
        let workspace = cx.entity().downgrade();
        let worker = (!self.states_preview).then(|| self.worker.clone());
        let editor =
            cx.new(|cx| ManagementEditor::snippet(original, worker, workspace, window, cx));
        self.show_management_editor(editor, window, cx);
    }

    pub(in crate::ui) fn open_forward_editor(
        &mut self,
        original: Option<Saved<ForwardRule>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault_busy || !matches!(self.overlay, Overlay::None) {
            return;
        }
        let workspace = cx.entity().downgrade();
        let worker = (!self.states_preview).then(|| self.worker.clone());
        let editor = cx.new(|cx| {
            ManagementEditor::forward(original, &self.vault, worker, workspace, window, cx)
        });
        self.show_management_editor(editor, window, cx);
    }

    fn show_management_editor(
        &mut self,
        editor: Entity<ManagementEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_record = None;
        self.overlay_focus.focus(window, cx);
        let weak = editor.downgrade();
        window.on_next_frame(move |window, cx| {
            if let Some(editor) = weak.upgrade() {
                editor.read(cx).initial_focus(cx).focus(window, cx);
            }
        });
        self.overlay = Overlay::Management(editor);
        cx.notify();
    }

    fn confirm_record_action(&mut self, action: RecordAction, cx: &mut Context<Self>) {
        if self.states_preview || self.vault_busy {
            self.confirm_record = None;
            cx.notify();
            return;
        }
        if let RecordAction::DeleteForward(id) = action {
            self.stop_tunnels_for_rule(id);
        }
        self.confirm_record = None;
        self.vault_busy = true;
        self.notice = None;
        cx.notify();
        let task = self.worker.request(move |vault| {
            match action {
                RecordAction::ClearSecret(id) => vault.clear_host_secret(id),
                RecordAction::RevokeKnownKey(id) => vault.delete_known_host_key(id),
                RecordAction::DeleteSnippet(id) => vault.delete_snippet(id),
                RecordAction::DeleteForward(id) => vault.delete_forward(id),
            }
            .map_err(|error| error.to_string())?;
            vault.snapshot().map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.vault_busy = false;
                workspace.replace_snapshot(result);
                workspace.schedule_debounced_sync(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::ui) fn start_tunnel(&mut self, rule_id: RecordId, cx: &mut Context<Self>) {
        if self.states_preview {
            return;
        }
        let Some(rule) = self
            .vault
            .forwards
            .iter()
            .find(|entry| entry.id == rule_id)
            .map(|entry| entry.value.clone())
        else {
            return;
        };
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
        else {
            return;
        };
        let Some(pane) = tab.forwarding_pane() else {
            self.terminal_feedback = Some("Connect to a host before starting a tunnel.");
            cx.notify();
            return;
        };
        let session_host = match pane.target {
            TabTarget::Saved(id) => Some(id),
            TabTarget::AdHoc(_) => None,
        };
        if !rule.applies_to(session_host) {
            self.terminal_feedback = Some("This port forward is scoped to a different host.");
            cx.notify();
            return;
        }
        if tab
            .tunnels
            .iter()
            .any(|tunnel| tunnel.rule_id == rule_id && tunnel.running())
        {
            return;
        }
        let Some(access) = pane.control.as_ref().map(|control| control.access()) else {
            self.terminal_feedback = Some("Connect to a host before starting a tunnel.");
            cx.notify();
            return;
        };
        let Some((control, mut updates)) = access.start_tunnel(rule) else {
            self.terminal_feedback = Some("The SSH connection is no longer active.");
            cx.notify();
            return;
        };
        let tab_id = tab.id;
        tab.tunnels.retain(|tunnel| tunnel.rule_id != rule_id);
        tab.tunnels.push(LiveTunnel {
            rule_id,
            state: TunnelState::Starting,
            _control: control,
        });
        self.terminal_feedback = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let state = updates.borrow_and_update().clone();
                let stopped = matches!(state, TunnelState::Stopped);
                let result = this.update(cx, |workspace, cx| {
                    if let Some(tab) = workspace.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                        if stopped {
                            tab.tunnels.retain(|tunnel| tunnel.rule_id != rule_id);
                        } else if let Some(tunnel) = tab
                            .tunnels
                            .iter_mut()
                            .find(|tunnel| tunnel.rule_id == rule_id)
                        {
                            tunnel.state = state;
                        }
                        cx.notify();
                    }
                });
                if result.is_err() || stopped {
                    return;
                }
            }
        })
        .detach();
    }

    pub(in crate::ui) fn stop_tunnel(&mut self, rule_id: RecordId, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == self.active_tab)
        {
            tab.tunnels.retain(|tunnel| tunnel.rule_id != rule_id);
            cx.notify();
        }
    }

    fn stop_tunnels_for_rule(&mut self, rule_id: RecordId) {
        for tab in &mut self.tabs {
            tab.tunnels.retain(|tunnel| tunnel.rule_id != rule_id);
        }
    }

    pub(super) fn management_view(&self, cx: &Context<Self>) -> Stateful<Div> {
        match self.sidebar_view {
            SidebarView::Keychain => self.keychain_view(cx),
            SidebarView::Snippets => self.snippets_view(cx),
            SidebarView::Forwards => self.forwards_view(cx),
            SidebarView::Hosts => column().id("HostsPlaceholder").flex_1().min_h_0(),
        }
    }

    pub(in crate::ui) fn edit_host_auth(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(record) = self.saved_host(id).cloned() {
            self.show_editor_for(Some(record), None, None, true, window, cx);
        }
    }

    pub(in crate::ui) fn toggle_known_key_details(&mut self, id: RecordId, cx: &mut Context<Self>) {
        self.expanded_known_key = (self.expanded_known_key != Some(id)).then_some(id);
        cx.notify();
    }

    pub(in crate::ui) fn toggle_forward(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.vault.forwards.iter().find(|entry| entry.id == id) else {
            return;
        };
        if let Some(tab) = self.active_ssh_tab() {
            if tab
                .tunnels
                .iter()
                .any(|tunnel| tunnel.rule_id == id && tunnel.running())
            {
                self.stop_tunnel(id, cx);
                return;
            }
            if tab.forwarding_pane().is_some() {
                self.start_tunnel(id, cx);
                return;
            }
        }
        self.open_forward_editor(Some(saved.clone()), window, cx);
    }

    pub(in crate::ui) fn select_management_row(
        &mut self,
        row: ManagementRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.management_selection != Some(row) {
            self.management_selection = Some(row);
            self.confirm_record = None;
        }
        if self.hosts_page_active {
            self.hosts_page_focus.focus(window, cx);
        } else {
            self.sidebar_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn management_card(
        &self,
        id: (&'static str, usize),
        key: ManagementRow,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        card(id, cx)
            .hover(move |style| style.bg(theme.popover))
            .when(self.management_selection == Some(key), |card| {
                card.bg(theme.popover)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_management_row(key, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let selected = this.management_selection == Some(key);
                this.select_management_row(key, window, cx);
                if event.click_count() == 2 && selected {
                    match key {
                        ManagementRow::Credential(id) => this.edit_host_auth(id, window, cx),
                        ManagementRow::KnownKey(id) => this.toggle_known_key_details(id, cx),
                        ManagementRow::Snippet(id) => this.insert_snippet(id, window, cx),
                        ManagementRow::Forward(id) => this.toggle_forward(id, window, cx),
                    }
                }
            }))
    }

    pub(in crate::ui) fn ask_record_confirmation(
        &mut self,
        row: ManagementRow,
        action: RecordAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_management_row(row, window, cx);
        self.confirm_record = Some(action);
        cx.notify();
    }

    fn keychain_view(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let key_hosts: Vec<&Saved<HostRecord>> = self
            .vault
            .hosts
            .iter()
            .filter(|entry| {
                entry.value.has_secret
                    || !entry.value.host.identity_files.is_empty()
                    || entry.value.host.auth == AuthMethod::Key
            })
            .collect();
        column()
            .id("KeychainView")
            .flex_1()
            .min_h_0()
            .child(
                column().pb(SPACE_SM).px(SPACE_MD).child(
                    ActionButton::compact(
                        "RefreshKeychain",
                        "Refresh",
                        Some(IconName::RefreshCw),
                        ButtonVariant::Secondary,
                        cx,
                    )
                    .w_full()
                    .tooltip(|window, cx| Tooltip::new("Refresh keychain").build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.states_preview {
                            this.load_vault(cx);
                        }
                    })),
                ),
            )
            .child(
                column()
                    .id("KeychainList")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(SPACE_MD)
                    .pb(SPACE_MD)
                    .gap(SPACE_MD)
                    .child(
                        column()
                            .gap(SPACE_XS)
                            .child(section_heading("KEYS & SECRETS", key_hosts.len(), cx))
                            .children(
                                key_hosts
                                    .iter()
                                    .map(|saved| self.keychain_host_card(saved, cx)),
                            )
                            .when(key_hosts.is_empty(), |section| {
                                section.child(
                                    div()
                                        .px(SPACE_XS)
                                        .text_color(theme.muted_foreground)
                                        .child("No saved key paths or keychain secrets."),
                                )
                            }),
                    )
                    .child(separator(cx))
                    .child(
                        column()
                            .gap(SPACE_XS)
                            .child(section_heading(
                                "KNOWN HOSTS",
                                self.vault.known_keys.len(),
                                cx,
                            ))
                            .children(
                                self.vault
                                    .known_keys
                                    .iter()
                                    .map(|saved| self.known_key_card(saved, cx)),
                            )
                            .when(self.vault.known_keys.is_empty(), |section| {
                                section.child(
                                    div()
                                        .px(SPACE_XS)
                                        .text_color(theme.muted_foreground)
                                        .child("No trusted host keys yet."),
                                )
                            }),
                    ),
            )
    }

    fn keychain_host_card(
        &self,
        saved: &Saved<HostRecord>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let id = saved.id;
        let host = &saved.value.host;
        let has_secret = saved.value.has_secret;
        let confirming = self.confirm_record == Some(RecordAction::ClearSecret(id));
        let key_summary = if host.identity_files.is_empty() {
            match host.auth {
                AuthMethod::Password => "Password in OS keychain".to_owned(),
                AuthMethod::Key => "Default ~/.ssh identity".to_owned(),
                AuthMethod::Agent => "SSH agent".to_owned(),
            }
        } else {
            host.identity_files
                .iter()
                .map(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .map_or_else(|| path.display().to_string(), str::to_owned)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let full_paths = host
            .identity_files
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let paths_to_copy = full_paths.clone();
        let owner = cx.entity().downgrade();
        let key = ManagementRow::Credential(id);

        self.management_card(("KeychainHost", id as usize), key, cx)
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(icon(IconName::KeyRound, theme.primary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(host.alias.clone()),
                    )
                    .children(has_secret.then(|| tag("Secret", cx)))
                    .child(
                        icon_button(
                            ("EditHostKeychain", id as usize),
                            IconName::Pencil,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("Edit auth & key files").build(window, cx)
                        })
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.edit_host_auth(id, window, cx);
                            },
                        )),
                    )
                    .when(has_secret, |controls| {
                        controls.child(
                            icon_button(
                                ("ClearSecret", id as usize),
                                IconName::Trash,
                                theme.secondary_foreground,
                                cx,
                            )
                            .tooltip(|window, cx| {
                                Tooltip::new("Clear OS-keychain secret").build(window, cx)
                            })
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.ask_record_confirmation(
                                        key,
                                        RecordAction::ClearSecret(id),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        )
                    }),
            )
            .child(
                mono(cx)
                    .id(("KeychainPath", id as usize))
                    .truncate()
                    .text_color(theme.secondary_foreground)
                    .when(!full_paths.is_empty(), |el| {
                        el.tooltip(move |window, cx| {
                            Tooltip::new(full_paths.clone()).build(window, cx)
                        })
                    })
                    .child(key_summary),
            )
            .when(confirming, |card| {
                card.child(self.confirm_strip(
                    ("ConfirmClearSecret", id as usize),
                    "Clear saved secret?",
                    "Clear",
                    RecordAction::ClearSecret(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let paths = paths_to_copy.clone();
                menu.item(
                    menu_item("Edit Auth", &owner, move |workspace, window, cx| {
                        workspace.edit_host_auth(id, window, cx)
                    })
                    .icon(IconName::Pencil),
                )
                .item(
                    menu_item("Copy Key Path", &owner, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(paths.clone()));
                    })
                    .icon(IconName::Copy)
                    .disabled(paths_to_copy.is_empty()),
                )
                .separator()
                .item(
                    menu_item(
                        "Clear Saved Secret",
                        &owner,
                        move |workspace, window, cx| {
                            workspace.ask_record_confirmation(
                                key,
                                RecordAction::ClearSecret(id),
                                window,
                                cx,
                            );
                        },
                    )
                    .icon(IconName::Trash)
                    .danger()
                    .disabled(!has_secret),
                )
            })
    }

    fn known_key_card(&self, saved: &Saved<KnownHostKey>, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let id = saved.id;
        let key = &saved.value;
        let confirming = self.confirm_record == Some(RecordAction::RevokeKnownKey(id));
        let endpoint = format!("{}:{}", key.address, key.port);
        let full_fp = key.fingerprint.clone();
        let fingerprint = key.fingerprint.clone();
        let saved_host = self
            .vault
            .hosts
            .iter()
            .find(|saved| {
                let host = &saved.value.host;
                host.port == key.port
                    && host
                        .address
                        .trim_end_matches('.')
                        .eq_ignore_ascii_case(key.address.trim_end_matches('.'))
            })
            .map(|saved| saved.id);
        let row_key = ManagementRow::KnownKey(id);
        let expanded = self.expanded_known_key == Some(id);
        let owner = cx.entity().downgrade();

        self.management_card(("KnownHostKey", id as usize), row_key, cx)
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(icon(IconName::Shield, theme.success))
                    .child(mono(cx).flex_1().min_w_0().truncate().child(endpoint))
                    .child(
                        icon_button(
                            ("RevokeKey", id as usize),
                            IconName::Trash,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("Revoke trusted host key").build(window, cx)
                        })
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_record_confirmation(
                                    row_key,
                                    RecordAction::RevokeKnownKey(id),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(key.algorithm.clone()),
            )
            .child(
                mono(cx)
                    .id(("KnownHostFp", id as usize))
                    .when(!expanded, |fp| fp.truncate())
                    .text_color(theme.secondary_foreground)
                    .tooltip(move |window, cx| Tooltip::new(full_fp.clone()).build(window, cx))
                    .child(if expanded {
                        key.fingerprint
                            .chars()
                            .collect::<Vec<_>>()
                            .chunks(24)
                            .map(|part| part.iter().collect::<String>())
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        key.fingerprint.clone()
                    }),
            )
            .when(confirming, |card| {
                card.child(self.confirm_strip(
                    ("ConfirmRevokeKey", id as usize),
                    "Revoke trusted key?",
                    "Revoke",
                    RecordAction::RevokeKnownKey(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let fingerprint = fingerprint.clone();
                let menu = if let Some(host) = saved_host {
                    menu.item(
                        menu_item("Edit Auth", &owner, move |workspace, window, cx| {
                            workspace.edit_host_auth(host, window, cx);
                        })
                        .icon(IconName::Pencil),
                    )
                } else {
                    menu
                };
                menu.item(
                    menu_item(
                        if expanded {
                            "Hide Details"
                        } else {
                            "Show Details"
                        },
                        &owner,
                        move |workspace, _, cx| workspace.toggle_known_key_details(id, cx),
                    )
                    .icon(if expanded {
                        IconName::EyeOff
                    } else {
                        IconName::Eye
                    }),
                )
                .item(
                    menu_item("Copy Fingerprint", &owner, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(fingerprint.clone()));
                    })
                    .icon(IconName::Copy),
                )
                .separator()
                .item(
                    menu_item("Revoke Host Key", &owner, move |workspace, window, cx| {
                        workspace.ask_record_confirmation(
                            row_key,
                            RecordAction::RevokeKnownKey(id),
                            window,
                            cx,
                        );
                    })
                    .icon(IconName::Trash)
                    .danger(),
                )
            })
    }

    fn snippets_view(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        column()
            .id("SnippetsView")
            .flex_1()
            .min_h_0()
            .child(
                column()
                    .pb(SPACE_SM)
                    .px(SPACE_MD)
                    .gap(SPACE_SM)
                    .child(
                        ActionButton::compact(
                            "NewSnippet",
                            "New Snippet",
                            Some(IconName::Plus),
                            ButtonVariant::Primary,
                            cx,
                        )
                        .w_full()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_snippet_editor(None, window, cx)
                        })),
                    )
                    .child(
                        row()
                            .gap(SPACE_XS)
                            .child(
                                mode_pill(
                                    "SnippetModeToggle",
                                    if self.run_snippets {
                                        "Execute"
                                    } else {
                                        "Paste only"
                                    },
                                    self.run_snippets,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Toggle whether snippets append Enter")
                                        .build(window, cx)
                                })
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.run_snippets = !this.run_snippets;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                mode_pill(
                                    "SnippetBroadcastToggle",
                                    if self.broadcast_snippets {
                                        "All panes"
                                    } else {
                                        "Active pane"
                                    },
                                    self.broadcast_snippets,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new(
                                        "Broadcast snippet to all connected panes in this tab",
                                    )
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.broadcast_snippets = !this.broadcast_snippets;
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
            .child(
                column()
                    .id("SnippetList")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(SPACE_MD)
                    .pb(SPACE_MD)
                    .gap(SPACE_SM)
                    .children(
                        self.vault
                            .snippets
                            .iter()
                            .map(|saved| self.snippet_card(saved, cx)),
                    )
                    .when(self.vault.snippets.is_empty(), |list| {
                        list.child(
                            div()
                                .px(SPACE_XS)
                                .text_color(theme.muted_foreground)
                                .child("No saved snippets yet."),
                        )
                    }),
            )
    }

    fn snippet_card(&self, saved: &Saved<Snippet>, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let id = saved.id;
        let snippet = &saved.value;
        let confirming = self.confirm_record == Some(RecordAction::DeleteSnippet(id));
        let action_label = if self.run_snippets {
            "Run in terminal"
        } else {
            "Insert into terminal"
        };
        let snippet_clone = saved.clone();
        let snippet_for_menu = saved.clone();
        let owner = cx.entity().downgrade();
        let key = ManagementRow::Snippet(id);
        let selected = self.management_selection == Some(key);

        self.management_card(("SnippetCard", id as usize), key, cx)
            .group("SnippetCard")
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(icon(IconName::CodeXml, theme.primary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(snippet.name.clone()),
                    )
                    .child(
                        icon_button(
                            ("RunSnippet", id as usize),
                            if self.run_snippets {
                                IconName::Play
                            } else {
                                IconName::Send
                            },
                            theme.primary,
                            cx,
                        )
                        .when(!selected, |button| {
                            button
                                .opacity(0.0)
                                .group_hover("SnippetCard", |style| style.opacity(1.0))
                        })
                        .tooltip(move |window, cx| Tooltip::new(action_label).build(window, cx))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.insert_snippet(id, window, cx);
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            ("EditSnippet", id as usize),
                            IconName::Pencil,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Edit snippet").build(window, cx))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_snippet_editor(Some(snippet_clone.clone()), window, cx);
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            ("DeleteSnippet", id as usize),
                            IconName::Trash,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Delete snippet").build(window, cx))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_record_confirmation(
                                    key,
                                    RecordAction::DeleteSnippet(id),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    ),
            )
            .child(
                mono(cx)
                    .truncate()
                    .text_color(theme.secondary_foreground)
                    .child(
                        snippet
                            .command
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
            )
            .when(!snippet.description.is_empty(), |card| {
                card.child(
                    div()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(snippet.description.clone()),
                )
            })
            .when(!snippet.tags.is_empty(), |card| {
                card.child(
                    row().gap(SPACE_XS).overflow_hidden().children(
                        snippet
                            .tags
                            .iter()
                            .take(3)
                            .map(|label| tag(label.clone(), cx)),
                    ),
                )
            })
            .when(confirming, |card| {
                card.child(self.confirm_strip(
                    ("ConfirmDeleteSnippet", id as usize),
                    "Delete snippet?",
                    "Delete",
                    RecordAction::DeleteSnippet(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let original = snippet_for_menu.clone();
                menu.item(
                    menu_item(
                        "Execute in Active Pane",
                        &owner,
                        move |workspace, window, cx| {
                            workspace.insert_snippet_with(id, true, false, window, cx)
                        },
                    )
                    .icon(IconName::Play),
                )
                .item(
                    menu_item(
                        "Paste Without Running",
                        &owner,
                        move |workspace, window, cx| {
                            workspace.insert_snippet_with(id, false, false, window, cx)
                        },
                    )
                    .icon(IconName::ClipboardPaste),
                )
                .item(
                    menu_item(
                        "Broadcast to All Panes",
                        &owner,
                        move |workspace, window, cx| {
                            workspace.insert_snippet_with(
                                id,
                                workspace.run_snippets,
                                true,
                                window,
                                cx,
                            );
                        },
                    )
                    .icon(IconName::Columns2),
                )
                .separator()
                .item(
                    menu_item("Edit Snippet", &owner, move |workspace, window, cx| {
                        workspace.open_snippet_editor(Some(original.clone()), window, cx)
                    })
                    .icon(IconName::Pencil),
                )
                .item(
                    menu_item("Delete Snippet", &owner, move |workspace, window, cx| {
                        workspace.ask_record_confirmation(
                            key,
                            RecordAction::DeleteSnippet(id),
                            window,
                            cx,
                        );
                    })
                    .icon(IconName::Trash)
                    .danger(),
                )
            })
    }

    fn forwards_view(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let active_tab = self.active_ssh_tab();
        let pane = active_tab.and_then(SessionTab::forwarding_pane);
        let active_connected = pane.is_some();
        let session_host = pane.and_then(|pane| match pane.target {
            TabTarget::Saved(id) => Some(id),
            TabTarget::AdHoc(_) => None,
        });
        let session_label = pane
            .and_then(|pane| self.host_for_target(&pane.target))
            .map(|host| host.alias.clone());

        column()
            .id("ForwardsView")
            .flex_1()
            .min_h_0()
            .child(
                column()
                    .pb(SPACE_SM)
                    .px(SPACE_MD)
                    .gap(SPACE_SM)
                    .child(
                        ActionButton::compact(
                            "NewForward",
                            "New Forward",
                            Some(IconName::Plus),
                            ButtonVariant::Primary,
                            cx,
                        )
                        .w_full()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_forward_editor(None, window, cx)
                        })),
                    )
                    .child(
                        row()
                            .gap(SPACE_XS)
                            .px(SPACE_XS)
                            .child(dot(if active_connected {
                                theme.success
                            } else {
                                theme.muted_foreground
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.secondary_foreground)
                                    .child(match (active_connected, session_label) {
                                        (true, Some(alias)) => format!("Session: {alias}"),
                                        _ => "Connect to start tunnels".into(),
                                    }),
                            ),
                    ),
            )
            .child(
                column()
                    .id("ForwardsList")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(SPACE_MD)
                    .pb(SPACE_MD)
                    .gap(SPACE_SM)
                    .children(self.vault.forwards.iter().map(|saved| {
                        self.forward_card(saved, active_tab, active_connected, session_host, cx)
                    }))
                    .when(self.vault.forwards.is_empty(), |list| {
                        list.child(
                            div()
                                .px(SPACE_XS)
                                .text_color(theme.muted_foreground)
                                .child("No port-forward rules yet."),
                        )
                    }),
            )
    }

    fn forward_card(
        &self,
        saved: &Saved<ForwardRule>,
        active_tab: Option<&SessionTab>,
        active_connected: bool,
        session_host: Option<RecordId>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let id = saved.id;
        let rule = &saved.value;
        let confirming = self.confirm_record == Some(RecordAction::DeleteForward(id));
        let live = active_tab
            .and_then(|tab| tab.tunnels.iter().find(|tunnel| tunnel.rule_id == id))
            .map(|tunnel| &tunnel.state);
        let running = matches!(live, Some(TunnelState::Starting | TunnelState::Active(_)));
        let can_start = active_connected && rule.applies_to(session_host);
        let status_color = match live {
            Some(TunnelState::Active(_)) => theme.success,
            Some(TunnelState::Starting) => theme.warning,
            Some(TunnelState::Failed(_)) => theme.danger,
            _ => theme.muted_foreground,
        };
        let bound = match live {
            Some(TunnelState::Active(addr)) => addr.to_string(),
            _ => SocketAddr::new(rule.bind_ip, rule.bind_port).to_string(),
        };
        let summary = match (&rule.kind, &rule.destination) {
            (ForwardKind::Local, Some(dest)) => format!("{bound} → {}:{}", dest.host, dest.port),
            (ForwardKind::Remote, Some(dest)) => format!("{bound} ← {}:{}", dest.host, dest.port),
            (ForwardKind::Dynamic, _) => format!("SOCKS5 {bound}"),
            _ => bound.clone(),
        };
        let kind_short = match rule.kind {
            ForwardKind::Local => "-L",
            ForwardKind::Remote => "-R",
            ForwardKind::Dynamic => "-D",
        };
        let scope = rule
            .host
            .and_then(|host_id| self.saved_host(host_id))
            .map_or_else(
                || "Any session".to_owned(),
                |entry| entry.value.host.alias.clone(),
            );
        let saved_clone = saved.clone();
        let saved_menu = saved.clone();
        let owner = cx.entity().downgrade();
        let key = ManagementRow::Forward(id);
        let local_address = if rule.kind == ForwardKind::Remote {
            rule.destination.as_ref().map(|destination| {
                destination.host.parse::<IpAddr>().map_or_else(
                    |_| format!("{}:{}", destination.host, destination.port),
                    |ip| SocketAddr::new(ip, destination.port).to_string(),
                )
            })
        } else {
            Some(bound)
        };

        self.management_card(("ForwardCard", id as usize), key, cx)
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(dot(status_color))
                    .child(tag(kind_short, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(rule.name.clone()),
                    )
                    .child(
                        icon_button(
                            ("EditForward", id as usize),
                            IconName::Pencil,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Edit forward rule").build(window, cx))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_forward_editor(Some(saved_clone.clone()), window, cx);
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            ("DeleteForward", id as usize),
                            IconName::Trash,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Delete forward rule").build(window, cx))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_record_confirmation(
                                    key,
                                    RecordAction::DeleteForward(id),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    ),
            )
            .child(
                mono(cx)
                    .truncate()
                    .text_color(theme.secondary_foreground)
                    .child(summary),
            )
            .child(
                row()
                    .justify_between()
                    .gap(SPACE_XS)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(scope),
                    )
                    .child(if running {
                        ActionButton::compact(
                            ("StopForward", id as usize),
                            "Stop",
                            Some(IconName::Square),
                            ButtonVariant::Secondary,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.stop_tunnel(id, cx);
                        }))
                    } else if can_start {
                        ActionButton::compact(
                            ("StartForward", id as usize),
                            "Start",
                            Some(IconName::Play),
                            ButtonVariant::Primary,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.start_tunnel(id, cx);
                        }))
                    } else {
                        let reason = if rule.host.is_some() {
                            "Connect to the scoped SSH host first"
                        } else {
                            "Connect to an active SSH session first"
                        };
                        ActionButton::compact(
                            ("StartForwardDisabled", id as usize),
                            "Start",
                            Some(IconName::Play),
                            ButtonVariant::Disabled,
                            cx,
                        )
                        .tooltip(move |window, cx| Tooltip::new(reason).build(window, cx))
                    }),
            )
            .children(match live {
                Some(TunnelState::Failed(error)) => {
                    Some(div().text_color(theme.danger).child(error.clone()))
                }
                _ => None,
            })
            .when(confirming, |card| {
                card.child(self.confirm_strip(
                    ("ConfirmDeleteForward", id as usize),
                    "Delete forward rule?",
                    "Delete",
                    RecordAction::DeleteForward(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let address = local_address.clone();
                let original = saved_menu.clone();
                menu.item(
                    menu_item(
                        if running {
                            "Stop Tunnel"
                        } else {
                            "Start Tunnel"
                        },
                        &owner,
                        move |workspace, window, cx| {
                            workspace.toggle_forward(id, window, cx);
                        },
                    )
                    .icon(if running {
                        IconName::Square
                    } else {
                        IconName::Play
                    })
                    .disabled(!running && !can_start),
                )
                .item(
                    menu_item("Copy Local Address", &owner, move |_, _, cx| {
                        if let Some(address) = &address {
                            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                        }
                    })
                    .icon(IconName::Copy)
                    .disabled(local_address.is_none()),
                )
                .item(
                    menu_item("Edit Rule", &owner, move |workspace, window, cx| {
                        workspace.open_forward_editor(Some(original.clone()), window, cx)
                    })
                    .icon(IconName::Pencil),
                )
                .separator()
                .item(
                    menu_item("Delete Rule", &owner, move |workspace, window, cx| {
                        workspace.ask_record_confirmation(
                            key,
                            RecordAction::DeleteForward(id),
                            window,
                            cx,
                        );
                    })
                    .icon(IconName::Trash)
                    .danger(),
                )
            })
    }

    pub(in crate::ui) fn confirm_strip(
        &self,
        id: (&'static str, usize),
        prompt: &'static str,
        confirm_label: &'static str,
        action: RecordAction,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        row()
            .id(id)
            .pt(SPACE_XS)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .justify_between()
            .gap(SPACE_XS)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.danger)
                    .child(prompt),
            )
            .child(
                row()
                    .gap(SPACE_XS)
                    .flex_shrink_0()
                    .child(
                        ActionButton::compact(
                            ("CancelConfirm", id.1),
                            "Cancel",
                            None,
                            ButtonVariant::Secondary,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.confirm_record = None;
                            cx.notify();
                        })),
                    )
                    .child(
                        ActionButton::compact(
                            ("ApplyConfirm", id.1),
                            confirm_label,
                            None,
                            ButtonVariant::Danger,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.confirm_record_action(action, cx);
                        })),
                    ),
            )
    }
}

fn section_heading(title: &'static str, count: usize, cx: &App) -> Div {
    row()
        .px(SPACE_XS)
        .justify_between()
        .child(
            div()
                .text_color(cx.theme().secondary_foreground)
                .child(title),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(count.to_string()),
        )
}

fn card(id: (&'static str, usize), cx: &App) -> Stateful<Div> {
    column()
        .id(id)
        .p(SPACE_SM)
        .gap(SPACE_XS)
        .rounded(RADIUS_MD)
        .bg(cx.theme().group_box)
        .border(HAIRLINE)
        .border_color(cx.theme().border)
}

fn mode_pill(id: &'static str, label: &'static str, active: bool, cx: &App) -> Stateful<Div> {
    ActionButton::compact(
        id,
        label,
        None,
        if active {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        },
        cx,
    )
    .flex_1()
    .min_w_0()
}
