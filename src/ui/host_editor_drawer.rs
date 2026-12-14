use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Sizable as _,
    input::{Input, InputState},
    select::{Select, SelectState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::host::{AuthMethod, Host, HostPlacement, HostRecord, RecordId, Saved};
use rsterm::ssh::runtime::{ConnectionRequest, ConnectionState};
use rsterm::storage::vault::{SecretChange, Vault, VaultSnapshot};
use zeroize::Zeroizing;

use crate::app::{CloseOverlay, ShowHostKeyPreview};
use crate::theme::tokens::{RADIUS_LG, RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column, components::ActionButton, icon, icon_button, mono, row,
    separator, vault_worker::VaultWorker,
};

pub(super) struct HostEditorDrawer {
    original: Option<Saved<HostRecord>>,
    workspace: WeakEntity<WorkspaceMain>,
    worker: Option<VaultWorker>,
    alias: Entity<InputState>,
    address: Entity<InputState>,
    user: Entity<InputState>,
    port: Entity<InputState>,
    folder: Entity<InputState>,
    tags: Entity<InputState>,
    password: Entity<InputState>,
    passphrase: Entity<InputState>,
    proxy_jump: Entity<InputState>,
    snippet: Entity<SelectState<Vec<SharedString>>>,
    snippet_ids: Vec<Option<RecordId>>,
    identity_files: Vec<PathBuf>,
    auth: AuthMethod,
    advanced: bool,
    forward_agent: bool,
    clear_secret: bool,
    deleting: bool,
    pending: bool,
    picking_key: bool,
    status: Option<(String, bool)>,
    testing: bool,
    auth_focus: FocusHandle,
}

impl HostEditorDrawer {
    pub fn new(
        original: Option<Saved<HostRecord>>,
        draft: Option<Host>,
        snapshot: &VaultSnapshot,
        worker: Option<VaultWorker>,
        workspace: WeakEntity<WorkspaceMain>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let empty = draft.unwrap_or_default();
        let host = original
            .as_ref()
            .map_or(&empty, |record| &record.value.host);
        let mut input = |value: &str, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_owned())
                    .placeholder(placeholder)
            })
        };
        let alias = input(&host.alias, "Host name in the sidebar");
        let address = input(&host.address, "example.com");
        let user = input(host.user.as_deref().unwrap_or_default(), "Local username");
        let port = input(&host.port.to_string(), "22");
        let folder = input(
            &snapshot
                .folder_path(original.as_ref().and_then(|record| record.value.folder))
                .join("/"),
            "None · use / for subfolders",
        );
        let tags = input(
            &original
                .as_ref()
                .map(|record| {
                    snapshot
                        .tag_names(&record.value.tags)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default(),
            "Separate tags with commas",
        );
        let proxy_jump = input(&host.proxy_jump.join(","), "None");
        let auth = host.auth;
        let identity_files = host.identity_files.clone();
        let forward_agent = host.forward_agent;
        let credential_hint = |method| {
            credential_placeholder(original.as_ref().is_some_and(|record| {
                record.value.has_secret && host.keeps_credential(method, &identity_files)
            }))
        };
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(credential_hint(AuthMethod::Password))
        });
        let passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(credential_hint(AuthMethod::Key))
        });
        let mut snippet_titles = vec![SharedString::from("None")];
        let mut snippet_ids = vec![None];
        for entry in &snapshot.snippets {
            snippet_titles.push(entry.value.name.clone().into());
            snippet_ids.push(Some(entry.id));
        }
        let current_snippet = original
            .as_ref()
            .and_then(|record| record.value.startup_snippet);
        let selected = snippet_ids
            .iter()
            .position(|id| *id == current_snippet)
            .unwrap_or_default();
        let snippet = cx
            .new(|cx| SelectState::new(snippet_titles, Some(IndexPath::new(selected)), window, cx));
        Self {
            original,
            workspace,
            worker,
            alias,
            address,
            user,
            port,
            folder,
            tags,
            password,
            passphrase,
            proxy_jump,
            snippet,
            snippet_ids,
            identity_files,
            auth,
            advanced: true,
            forward_agent,
            clear_secret: false,
            deleting: false,
            pending: false,
            picking_key: false,
            status: None,
            testing: false,
            auth_focus: cx.focus_handle(),
        }
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn focus_handle_for_alias(&self, cx: &App) -> FocusHandle {
        self.alias.read(cx).focus_handle(cx)
    }

    pub fn focus_handle_for_auth(&self, cx: &App) -> FocusHandle {
        match self.auth {
            AuthMethod::Agent => self.auth_focus.clone(),
            AuthMethod::Key => self.passphrase.read(cx).focus_handle(cx),
            AuthMethod::Password => self.password.read(cx).focus_handle(cx),
        }
    }

    fn host(&self, cx: &App) -> Result<Host, &'static str> {
        let alias = self.alias.read(cx).value().trim().to_owned();
        let address = self.address.read(cx).value().trim().to_owned();
        let user = self.user.read(cx).value().trim().to_owned();
        if alias.is_empty() || address.is_empty() {
            return Err("Enter an alias and a hostname or IP address.");
        }
        if address
            .chars()
            .chain(user.chars())
            .any(|ch| ch.is_whitespace() || ch.is_control())
            || address.contains(['@', '/', '\\'])
            || user.contains('@')
        {
            return Err("Enter the hostname and username in their own fields.");
        }
        let port = self
            .port
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or("Enter a port between 1 and 65535.")?;
        if self.auth == AuthMethod::Key && self.identity_files.is_empty() {
            return Err("Choose a private key file for SSH Key authentication.");
        }
        Ok(Host {
            alias,
            address,
            user: (!user.is_empty()).then_some(user),
            port,
            auth: self.auth,
            identity_files: self.identity_files.clone(),
            proxy_jump: split_field(&self.proxy_jump.read(cx).value(), ','),
            forward_agent: self.forward_agent,
            forward_agent_socket: self
                .forward_agent
                .then(|| {
                    self.original
                        .as_ref()
                        .and_then(|record| record.value.host.forward_agent_socket.clone())
                })
                .flatten(),
        })
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.picking_key || self.testing {
            return;
        }
        let Ok(host) = self.host(cx).inspect_err(|message| {
            self.status = Some(((*message).into(), true));
            cx.notify();
        }) else {
            return;
        };
        let placement = HostPlacement {
            folder_path: split_field(&self.folder.read(cx).value(), '/'),
            tags: split_field(&self.tags.read(cx).value(), ','),
            startup_snippet: self
                .snippet
                .read(cx)
                .selected_index(cx)
                .and_then(|index| self.snippet_ids.get(index.row).copied().flatten()),
        };
        let field = match self.auth {
            AuthMethod::Key => Some(&self.passphrase),
            AuthMethod::Password => Some(&self.password),
            AuthMethod::Agent => None,
        };
        let value = field.map(|field| field.read(cx).value());
        let secret = match value.filter(|value| !value.is_empty()) {
            Some(value) => SecretChange::Set(Zeroizing::new(value.as_bytes().to_vec())),
            None if self.clear_secret => SecretChange::Remove,
            None => SecretChange::Keep,
        };
        let id = self.original.as_ref().map(|record| record.id);
        self.persist(window, cx, move |vault| {
            vault.save_host(id, host, &placement, secret)?;
            Ok(None)
        });
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.testing {
            return;
        }
        let Some(id) = self.original.as_ref().map(|record| record.id) else {
            return;
        };
        self.persist(window, cx, move |vault| {
            vault.delete_host(id)?;
            Ok(Some(id))
        });
    }

    fn persist(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        operation: impl FnOnce(
            &mut Vault,
        ) -> Result<Option<RecordId>, rsterm::storage::vault::VaultError>
        + Send
        + 'static,
    ) {
        let Some(worker) = &self.worker else {
            self.status = Some(("Changes are disabled in the preview.".into(), false));
            cx.notify();
            return;
        };
        self.pending = true;
        self.status = None;
        cx.notify();
        let workspace = self.workspace.clone();
        let task = worker.request(move |vault| {
            let removed = operation(vault).map_err(|error| error.to_string())?;
            Ok((vault.snapshot().map_err(|error| error.to_string()), removed))
        });
        cx.spawn_in(window, async move |this, cx| match task.await {
            Ok((snapshot, removed)) => {
                let _ = this.update_in(cx, |drawer, _, cx| {
                    drawer.pending = false;
                    cx.notify();
                });
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.editor_saved(snapshot, removed, window, cx);
                });
            }
            Err(error) => {
                let _ = this.update_in(cx, |drawer, _, cx| {
                    drawer.pending = false;
                    drawer.status = Some((error, true));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.worker.is_none() {
            window.dispatch_action(Box::new(ShowHostKeyPreview), cx);
            return;
        }
        if self.testing {
            return;
        }
        let host = match self.host(cx) {
            Ok(host) => host,
            Err(error) => {
                self.status = Some((error.into(), true));
                cx.notify();
                return;
            }
        };
        let inline_secret = match self.auth {
            AuthMethod::Key => Some(self.passphrase.read(cx).value()),
            AuthMethod::Password => Some(self.password.read(cx).value()),
            AuthMethod::Agent => None,
        }
        .filter(|value| !value.is_empty())
        .map(|value| Zeroizing::new(value.as_bytes().to_vec()));
        let saved_id = self
            .original
            .as_ref()
            .filter(|original| {
                let saved = &original.value.host;
                !self.clear_secret
                    && saved.address == host.address
                    && saved.port == host.port
                    && saved.user == host.user
                    && saved.proxy_jump == host.proxy_jump
                    && saved.keeps_credential(host.auth, &host.identity_files)
            })
            .map(|original| original.id);
        let request = ConnectionRequest {
            host,
            saved_id,
            inline_secret,
            probe: true,
        };
        self.testing = true;
        self.status = Some(("Connecting…".into(), false));
        let editor = cx.entity().downgrade();
        let _ = self.workspace.update(cx, |workspace, cx| {
            workspace.start_probe(request, editor, window, cx)
        });
        cx.notify();
    }

    pub(super) fn probe_state(&mut self, state: &ConnectionState, cx: &mut Context<Self>) {
        self.testing = !matches!(
            state,
            ConnectionState::Connected(_)
                | ConnectionState::Failed(_)
                | ConnectionState::Exited
                | ConnectionState::Disconnected
        );
        self.status = Some(match state {
            ConnectionState::Connected(info) => (
                format!(
                    "Authenticated with {} • {:.1} ms RTT",
                    info.authentication.label(),
                    info.latency.as_secs_f64() * 1_000.0
                ),
                false,
            ),
            ConnectionState::Failed(error) => (error.clone(), true),
            state => (state.label().into(), false),
        });
        cx.notify();
    }

    fn pick_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking_key || self.pending {
            return;
        }
        self.picking_key = true;
        cx.notify();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select a private SSH key".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |drawer, window, cx| {
                drawer.picking_key = false;
                match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        drawer.identity_files = paths;
                        drawer.status = None;
                        let placeholder = credential_placeholder(drawer.has_saved_secret());
                        drawer.passphrase.update(cx, |input, cx| {
                            input.set_placeholder(placeholder, window, cx)
                        });
                    }
                    Ok(Ok(_)) => {}
                    _ => {
                        drawer.status =
                            Some(("The key file picker could not be opened.".into(), true))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn has_saved_secret(&self) -> bool {
        self.original.as_ref().is_some_and(|record| {
            record.value.has_secret
                && record
                    .value
                    .host
                    .keeps_credential(self.auth, &self.identity_files)
        })
    }

    fn control(cx: &App) -> Div {
        row()
            .h(px(30.0))
            .gap(SPACE_XS)
            .px(SPACE_SM)
            .rounded(RADIUS_SM)
            .bg(cx.theme().background)
            .border(HAIRLINE)
            .border_color(cx.theme().border)
    }

    fn field(label: &'static str, field: impl IntoElement, cx: &App) -> Div {
        column()
            .gap(SPACE_XS)
            .child(
                div()
                    .text_color(cx.theme().secondary_foreground)
                    .child(label),
            )
            .child(field)
    }

    fn input(&self, label: &'static str, input: &Entity<InputState>, cx: &App) -> Div {
        Self::field(
            label,
            Self::control(cx).child(
                mono(cx).flex_1().min_w_0().child(
                    Input::new(input)
                        .appearance(false)
                        .disabled(self.pending)
                        .text_size(cx.theme().font_size)
                        .p_0(),
                ),
            ),
            cx,
        )
    }

    fn general(&self, cx: &App) -> impl IntoElement {
        column()
            .id("General")
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(section_title("General"))
            .child(self.input("Alias", &self.alias, cx))
            .child(
                row()
                    .gap(SPACE_SM)
                    .child(self.input("Hostname/IP", &self.address, cx).flex_1())
                    .child(
                        self.input("Port", &self.port, cx)
                            .w(px(80.0))
                            .flex_shrink_0(),
                    ),
            )
            .child(self.input("Username", &self.user, cx))
            .child(self.input("Folder", &self.folder, cx))
            .child(self.input("Tags", &self.tags, cx))
    }

    fn authentication(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let path_label = match self.identity_files.split_first() {
            None => "Choose key file…".into(),
            Some((path, others)) => {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                if others.is_empty() {
                    name.into_owned()
                } else {
                    format!("{name} (+{})", others.len())
                }
            }
        };
        let full_paths = self
            .identity_files
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        column()
            .id("Authentication")
            .track_focus(&self.auth_focus)
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(section_title("Authentication"))
            .child(
                row()
                    .id("AuthMethod")
                    .h(px(34.0))
                    .gap(SPACE_XS)
                    .p(SPACE_XS)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.background)
                    .children(
                        [
                            ("SSH Key", AuthMethod::Key),
                            ("Agent", AuthMethod::Agent),
                            ("Password", AuthMethod::Password),
                        ]
                        .map(|(label, method)| {
                            row()
                                .id((ElementId::from("AuthSegment"), label))
                                .flex_1()
                                .h_full()
                                .justify_center()
                                .rounded(RADIUS_SM)
                                .cursor_pointer()
                                .text_color(theme.secondary_foreground)
                                .when(self.auth == method, |segment| {
                                    segment
                                        .bg(theme.popover)
                                        .border(HAIRLINE)
                                        .border_color(theme.ring)
                                        .text_color(theme.primary)
                                })
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.pending {
                                        this.auth = method;
                                        this.clear_secret = false;
                                        cx.notify();
                                    }
                                }))
                        }),
                    ),
            )
            .child(match self.auth {
                AuthMethod::Key => column()
                    .gap(SPACE_SM)
                    .child(Self::field(
                        "Key",
                        Self::control(cx)
                            .id("PickKey")
                            .cursor_pointer()
                            .child(mono(cx).flex_1().min_w_0().truncate().child(path_label))
                            .child(icon(IconName::Folder, theme.secondary_foreground))
                            .when(!full_paths.is_empty(), |picker| {
                                picker.tooltip(move |window, cx| {
                                    Tooltip::new(full_paths.clone())
                                        .max_w(rems(24.0))
                                        .build(window, cx)
                                })
                            })
                            .on_click(
                                cx.listener(|drawer, _, window, cx| drawer.pick_key(window, cx)),
                            ),
                        cx,
                    ))
                    .child(self.input("Key passphrase", &self.passphrase, cx)),
                AuthMethod::Agent => column()
                    .text_color(theme.muted_foreground)
                    .child("Use a key from the local SSH agent."),
                AuthMethod::Password => self.input("Password", &self.password, cx),
            })
            .when(self.has_saved_secret(), |section| {
                section.child(
                    ActionButton::element(
                        "ClearCredential",
                        if self.clear_secret {
                            "Keep saved credential"
                        } else {
                            "Remove saved credential"
                        },
                        false,
                        cx,
                    )
                    .on_click(cx.listener(|drawer, _, _, cx| {
                        if !drawer.pending {
                            drawer.clear_secret = !drawer.clear_secret;
                            cx.notify();
                        }
                    })),
                )
            })
    }

    fn advanced(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("Advanced")
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(
                row()
                    .id("ToggleAdvanced")
                    .gap(SPACE_SM)
                    .cursor_pointer()
                    .child(icon(
                        if self.advanced {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        },
                        theme.secondary_foreground,
                    ))
                    .child(section_title("Advanced").flex_1())
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(if self.advanced {
                                "Expanded"
                            } else {
                                "Collapsed"
                            }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .when(self.advanced, |section| {
                section
                    .child(self.input("Jump Host / ProxyJump", &self.proxy_jump, cx))
                    .child(Self::field(
                        "Startup Snippet",
                        Self::control(cx).child(
                            Select::new(&self.snippet)
                                .small()
                                .appearance(false)
                                .disabled(self.pending)
                                .accessibility_label("Startup Snippet")
                                .w_full(),
                        ),
                        cx,
                    ))
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(
                                column()
                                    .flex_1()
                                    .gap(SPACE_XS)
                                    .child("Forward Agent")
                                    .child(
                                        div()
                                            .text_color(theme.muted_foreground)
                                            .child("Expose local SSH agent to the remote host."),
                                    ),
                            )
                            .child(
                                row()
                                    .id("ForwardAgent")
                                    .w(px(32.0))
                                    .h(px(20.0))
                                    .px(SPACE_XS)
                                    .rounded(RADIUS_LG)
                                    .border(HAIRLINE)
                                    .border_color(theme.border)
                                    .cursor_pointer()
                                    .bg(if self.forward_agent {
                                        theme.primary
                                    } else {
                                        theme.popover
                                    })
                                    .when(self.forward_agent, |toggle| toggle.justify_end())
                                    .child(div().size(px(12.0)).rounded_full().bg(
                                        if self.forward_agent {
                                            theme.primary_foreground
                                        } else {
                                            theme.secondary_foreground
                                        },
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.pending {
                                            this.forward_agent = !this.forward_agent;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
            })
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("StickyFooter")
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .children(self.status.as_ref().map(|(message, error)| {
                div()
                    .px(SPACE_LG)
                    .pt(SPACE_SM)
                    .text_color(if *error {
                        theme.danger
                    } else {
                        theme.secondary_foreground
                    })
                    .child(message.clone())
            }))
            .child(if self.deleting {
                row()
                    .h(px(56.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.danger)
                            .child("Delete this host?"),
                    )
                    .child(
                        ActionButton::element("CancelDelete", "Cancel", false, cx).on_click(
                            cx.listener(|drawer, _, _, cx| {
                                if !drawer.pending {
                                    drawer.deleting = false;
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        ActionButton::element(
                            "ConfirmDelete",
                            if self.pending {
                                "Deleting…"
                            } else {
                                "Delete"
                            },
                            false,
                            cx,
                        )
                        .text_color(theme.danger)
                        .on_click(cx.listener(|drawer, _, window, cx| drawer.delete(window, cx))),
                    )
            } else {
                row()
                    .h(px(56.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .children(self.original.as_ref().map(|_| {
                        ActionButton::element("DeleteHost", "Delete", false, cx)
                            .text_color(theme.danger)
                            .on_click(cx.listener(|drawer, _, _, cx| {
                                if !drawer.pending {
                                    drawer.deleting = true;
                                    cx.notify();
                                }
                            }))
                    }))
                    .child(
                        ActionButton::element(
                            "TestConnection",
                            if self.testing {
                                "Testing…"
                            } else {
                                "Test Connection"
                            },
                            false,
                            cx,
                        )
                        .flex_1()
                        .on_click(cx.listener(|drawer, _, window, cx| {
                            if !drawer.pending {
                                drawer.test_connection(window, cx);
                            }
                        })),
                    )
                    .child(
                        ActionButton::element(
                            "SaveHost",
                            if self.pending {
                                "Saving…"
                            } else {
                                "Save Host"
                            },
                            true,
                            cx,
                        )
                        .flex_1()
                        .on_click(cx.listener(|drawer, _, window, cx| drawer.save(window, cx))),
                    )
            })
    }
}

impl Render for HostEditorDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let title = self.original.as_ref().map_or_else(
            || "Add Host".into(),
            |host| format!("Edit Host · {}", host.value.host.alias),
        );
        column()
            .id("HostEditorDrawer")
            .size_full()
            .occlude()
            .bg(theme.group_box)
            .border(HAIRLINE)
            .border_color(theme.border)
            .child(
                row()
                    .id("DrawerHeader")
                    .h(px(44.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .flex_shrink_0()
                    .bg(theme.sidebar)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(section_title(title).flex_1().truncate())
                    .child(
                        icon_button(
                            "CloseHostEditor",
                            IconName::X,
                            theme.secondary_foreground,
                            cx,
                        )
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseOverlay), cx)
                        }),
                    ),
            )
            .child(
                column()
                    .id("FormContent")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(SPACE_LG)
                    .gap(SPACE_LG)
                    .child(self.general(cx))
                    .child(separator(cx))
                    .child(self.authentication(cx))
                    .child(separator(cx))
                    .child(self.advanced(cx)),
            )
            .child(self.footer(cx))
    }
}

fn section_title(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

fn credential_placeholder(saved: bool) -> &'static str {
    if saved {
        "Leave blank to keep saved credential"
    } else {
        "Optional"
    }
}

fn split_field(value: &str, delimiter: char) -> Vec<String> {
    value
        .split(delimiter)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}
