use crate::ui::components::ControlStyle as _;
use std::{collections::HashMap, path::PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath,
    input::{Input, InputState},
    select::{Select, SelectState},
    switch::Switch,
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    folder::{
        FolderDefaults, InheritedSources, find_folder_by_path, resolve_folder_inheritance,
        would_create_jump_cycle,
    },
    host::{
        AuthMethod, Folder, HOST_ACCENT_PRESETS, Host, HostOverrides, HostPlacement, HostRecord,
        RecordId, Saved,
    },
    settings::{AppSettings, DEFAULT_TERMINAL_FONT_FAMILY},
    theme::{all_themes, is_builtin_theme_id},
    window::{MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE},
};
use rsterm::ssh::runtime::{ConnectionRequest, ConnectionState};
use rsterm::storage::vault::{SecretChange, Vault, VaultSnapshot};
use zeroize::Zeroizing;

use crate::app::{CloseOverlay, ShowHostKeyPreview};
use crate::theme::metrics::{
    CONTROL_MD_FONT_SIZE, CONTROL_MD_HEIGHT, CONTROL_MD_PADDING_X, CONTROL_RADIUS, FOCUS_RING_WIDTH,
};
use crate::theme::tokens::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column, components::ActionButton, icon, icon_button, mono, row,
    separator, vault_worker::VaultWorker,
};

pub(super) struct HostEditorContext<'a> {
    pub snapshot: &'a VaultSnapshot,
    pub default_folder: Option<RecordId>,
    pub settings: &'a AppSettings,
    pub system_fonts: &'a [String],
    pub worker: Option<VaultWorker>,
    pub workspace: WeakEntity<WorkspaceMain>,
}

pub(super) struct HostEditorDrawer {
    original: Option<Saved<HostRecord>>,
    folders: Vec<Saved<Folder>>,
    folder_defaults: HashMap<RecordId, FolderDefaults>,
    host_aliases: HashMap<RecordId, String>,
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
    jump_host: Entity<SelectState<Vec<SharedString>>>,
    jump_host_ids: Vec<Option<String>>,
    proxy_jump: Entity<InputState>,
    startup_command: Entity<InputState>,
    snippet: Entity<SelectState<Vec<SharedString>>>,
    snippet_ids: Vec<Option<RecordId>>,
    theme_override: Entity<SelectState<Vec<SharedString>>>,
    theme_override_ids: Vec<Option<String>>,
    font_override: Entity<SelectState<Vec<SharedString>>>,
    font_override_values: Vec<Option<String>>,
    font_size_override: Entity<InputState>,
    accent_color: Option<u32>,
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
    form_scroll: ScrollHandle,
}

impl HostEditorDrawer {
    pub fn new(
        original: Option<Saved<HostRecord>>,
        draft: Option<Host>,
        editor: HostEditorContext<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let HostEditorContext {
            snapshot,
            default_folder,
            settings,
            system_fonts,
            worker,
            workspace,
        } = editor;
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
                .folder_path(
                    original
                        .as_ref()
                        .map_or(default_folder, |record| record.value.folder),
                )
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
        let proxy_jump = input(&host.proxy_jump.join(","), "Optional ad-hoc user@host:port");
        let startup_command = input(
            original
                .as_ref()
                .and_then(|record| record.value.startup_command.as_deref())
                .unwrap_or_default(),
            "e.g. tmux new-session -A -s main",
        );
        let self_id = original.as_ref().map(|record| record.id);
        let mut jump_labels = vec![SharedString::from("None (Direct)")];
        let mut jump_host_ids: Vec<Option<String>> = vec![None];
        for candidate in &snapshot.hosts {
            if would_create_jump_cycle(
                self_id,
                candidate.id,
                &snapshot.hosts,
                &snapshot.folders,
                &snapshot.folder_defaults,
            ) {
                continue;
            }
            jump_labels.push(
                format!(
                    "{} — {}",
                    candidate.value.host.alias,
                    candidate.value.host.endpoint()
                )
                .into(),
            );
            jump_host_ids.push(Some(candidate.id.to_string()));
        }
        let current_jump = original
            .as_ref()
            .and_then(|record| record.value.jump_host_id.as_deref());
        let selected_jump = current_jump
            .and_then(|target| {
                jump_host_ids
                    .iter()
                    .position(|id| id.as_deref() == Some(target))
            })
            .unwrap_or(0);
        let jump_host = cx.new(|cx| {
            SelectState::new(jump_labels, Some(IndexPath::new(selected_jump)), window, cx)
                .searchable(true)
        });
        let folders = snapshot.folders.clone();
        let folder_defaults = snapshot.folder_defaults.clone();
        let host_aliases = snapshot
            .hosts
            .iter()
            .map(|entry| (entry.id, entry.value.host.alias.clone()))
            .collect();
        let auth = host.auth;
        let identity_files = host.identity_files.clone();
        let forward_agent = original.as_ref().map_or(host.forward_agent, |record| {
            record.value.forward_agent || host.forward_agent
        });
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

        let overrides = host.overrides.clone().normalized();
        let mut theme_labels = vec![SharedString::from("Default (Global)")];
        let mut theme_override_ids = vec![None];
        for theme_def in all_themes(&settings.custom_themes) {
            let label = if is_builtin_theme_id(&theme_def.id) {
                theme_def.name
            } else {
                format!("{} (Custom)", theme_def.name)
            };
            theme_labels.push(label.into());
            theme_override_ids.push(Some(theme_def.id));
        }
        if let Some(saved_theme) = overrides.terminal_theme.as_ref()
            && !theme_override_ids
                .iter()
                .any(|id| id.as_deref() == Some(saved_theme.as_str()))
        {
            theme_labels.push(format!("{saved_theme} (missing · global)").into());
            theme_override_ids.push(Some(saved_theme.clone()));
        }
        let selected_theme = match overrides.terminal_theme.as_deref() {
            None => 0,
            Some(target) => theme_override_ids
                .iter()
                .position(|id| id.as_deref() == Some(target))
                .unwrap_or(0),
        };
        let theme_override = cx.new(|cx| {
            SelectState::new(
                theme_labels,
                Some(IndexPath::new(selected_theme)),
                window,
                cx,
            )
            .searchable(true)
        });

        let mut font_labels = vec![
            SharedString::from("Default (Global)"),
            SharedString::from(format!("{DEFAULT_TERMINAL_FONT_FAMILY} (Bundled)")),
        ];
        let mut font_override_values = vec![None, Some(DEFAULT_TERMINAL_FONT_FAMILY.to_owned())];
        if let Some(saved_font) = overrides.terminal_font_family.as_ref()
            && !saved_font.eq_ignore_ascii_case(DEFAULT_TERMINAL_FONT_FAMILY)
            && !system_fonts
                .iter()
                .any(|name| name.eq_ignore_ascii_case(saved_font))
        {
            font_labels.push(format!("{saved_font} (missing · fallback)").into());
            font_override_values.push(Some(saved_font.clone()));
        }
        for font in system_fonts {
            if font.eq_ignore_ascii_case(DEFAULT_TERMINAL_FONT_FAMILY) {
                continue;
            }
            font_labels.push(font.clone().into());
            font_override_values.push(Some(font.clone()));
        }
        let selected_font = match overrides.terminal_font_family.as_deref() {
            None => 0,
            Some(target) => font_override_values
                .iter()
                .position(|val| {
                    val.as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(target))
                })
                .unwrap_or(0),
        };
        let font_override = cx.new(|cx| {
            SelectState::new(font_labels, Some(IndexPath::new(selected_font)), window, cx)
                .searchable(true)
        });
        let font_size_initial = overrides
            .terminal_font_size
            .map(|size| format!("{}", size.round() as u16))
            .unwrap_or_default();
        let font_size_override = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(font_size_initial)
                .placeholder("Default (Global) · 9–24")
        });
        let accent_color = overrides.accent_color;
        Self {
            original,
            folders,
            folder_defaults,
            host_aliases,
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
            jump_host,
            jump_host_ids,
            proxy_jump,
            startup_command,
            snippet,
            snippet_ids,
            theme_override,
            theme_override_ids,
            font_override,
            font_override_values,
            font_size_override,
            accent_color,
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
            form_scroll: ScrollHandle::new(),
        }
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn focus_handle_for_alias(&self, cx: &App) -> FocusHandle {
        self.alias.read(cx).focus_handle(cx)
    }

    pub fn focus_auth(&self, window: &mut Window, cx: &mut App) {
        // Authentication follows General and its divider in FormContent.
        self.form_scroll.scroll_to_top_of_item(2);
        let focus = match self.auth {
            AuthMethod::Agent => self.auth_focus.clone(),
            AuthMethod::Key => self.passphrase.read(cx).focus_handle(cx),
            AuthMethod::Password => self.password.read(cx).focus_handle(cx),
        };
        focus.focus(window, cx);
        window.refresh();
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
        let port_raw = self.port.read(cx).value();
        let port_trimmed = port_raw.trim();
        let port = if port_trimmed.is_empty() {
            22
        } else {
            port_trimmed
                .parse::<u16>()
                .ok()
                .filter(|port| *port > 0)
                .ok_or("Enter a port between 1 and 65535.")?
        };
        if self.auth == AuthMethod::Key && self.identity_files.is_empty() {
            return Err("Choose a private key file for SSH Key authentication.");
        }
        let font_size_raw = self.font_size_override.read(cx).value();
        let font_size_trimmed = font_size_raw.trim();
        let terminal_font_size = if font_size_trimmed.is_empty() {
            None
        } else {
            let parsed = font_size_trimmed
                .parse::<f32>()
                .ok()
                .filter(|v| {
                    v.is_finite() && (*v >= MIN_TERMINAL_FONT_SIZE && *v <= MAX_TERMINAL_FONT_SIZE)
                })
                .ok_or("Enter a terminal font size between 9 and 24 px, or leave blank.")?;
            Some(parsed)
        };
        let terminal_theme = self
            .theme_override
            .read(cx)
            .selected_index(cx)
            .and_then(|idx| self.theme_override_ids.get(idx.row).cloned().flatten());
        let terminal_font_family = self
            .font_override
            .read(cx)
            .selected_index(cx)
            .and_then(|idx| self.font_override_values.get(idx.row).cloned().flatten());
        let overrides = HostOverrides {
            terminal_font_family,
            terminal_font_size,
            terminal_theme,
            accent_color: self.accent_color,
        }
        .normalized();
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
            overrides,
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
        let jump_host_id = self
            .jump_host
            .read(cx)
            .selected_index(cx)
            .and_then(|idx| self.jump_host_ids.get(idx.row).cloned().flatten());
        let startup_cmd_raw = self.startup_command.read(cx).value();
        let startup_command =
            (!startup_cmd_raw.trim().is_empty()).then(|| startup_cmd_raw.trim().to_owned());
        let placement = HostPlacement {
            folder_path: split_field(&self.folder.read(cx).value(), '/'),
            tags: split_field(&self.tags.read(cx).value(), ','),
            startup_snippet: self
                .snippet
                .read(cx)
                .selected_index(cx)
                .and_then(|index| self.snippet_ids.get(index.row).copied().flatten()),
            jump_host_id,
            startup_command,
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
        let jump_host_id = self
            .jump_host
            .read(cx)
            .selected_index(cx)
            .and_then(|idx| self.jump_host_ids.get(idx.row).cloned().flatten());
        let startup_cmd_raw = self.startup_command.read(cx).value();
        let startup_command =
            (!startup_cmd_raw.trim().is_empty()).then(|| startup_cmd_raw.trim().to_owned());
        let request = ConnectionRequest {
            host,
            saved_id,
            jump_host_id,
            startup_command,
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
                | ConnectionState::ExitedWithCode(_)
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
            .h(CONTROL_MD_HEIGHT)
            .gap(SPACE_XS)
            .px(CONTROL_MD_PADDING_X)
            .rounded(CONTROL_RADIUS)
            .bg(cx.theme().background)
            .border(HAIRLINE)
            .border_color(cx.theme().border)
    }

    fn inherited_sources(&self, cx: &App) -> InheritedSources {
        let folder_path = split_field(&self.folder.read(cx).value(), '/');
        let folder_id = find_folder_by_path(&folder_path, &self.folders);
        let (_, sources) =
            resolve_folder_inheritance(folder_id, &self.folders, &self.folder_defaults);
        sources
    }

    fn field_with_hint(
        label: &'static str,
        hint: Option<String>,
        field: impl IntoElement,
        cx: &App,
    ) -> Div {
        column()
            .gap(SPACE_XS)
            .child(
                row()
                    .justify_between()
                    .gap(SPACE_SM)
                    .child(
                        div()
                            .text_color(cx.theme().secondary_foreground)
                            .child(label),
                    )
                    .children(hint.map(|text| {
                        div()
                            .text_size(px(11.0))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(text)
                    })),
            )
            .child(field)
    }

    fn field(label: &'static str, field: impl IntoElement, cx: &App) -> Div {
        Self::field_with_hint(label, None, field, cx)
    }

    fn input(&self, label: &'static str, input: &Entity<InputState>, cx: &App) -> Div {
        self.input_with_hint(label, None, input, cx)
    }

    fn input_with_hint(
        &self,
        label: &'static str,
        hint: Option<String>,
        input: &Entity<InputState>,
        cx: &App,
    ) -> Div {
        Self::field_with_hint(
            label,
            hint,
            Input::new(input)
                .control_md()
                .font_family(cx.theme().mono_font_family.clone())
                .disabled(self.pending),
            cx,
        )
    }

    fn general(&self, inherited: &InheritedSources, cx: &App) -> impl IntoElement {
        let user_hint = inherited
            .username
            .as_ref()
            .map(|(src, val)| format!("Inherited from {src}: {val}"));
        let port_hint = inherited
            .port
            .as_ref()
            .map(|(src, val)| format!("From {src}: {val}"));
        column()
            .id("General")
            .gap(SPACE_MD)
            .flex_shrink_0()
            .child(section_title("General"))
            .child(self.input("Alias", &self.alias, cx))
            .child(
                row()
                    .gap(SPACE_SM)
                    .child(self.input("Hostname/IP", &self.address, cx).flex_1())
                    .child(
                        self.input_with_hint("Port", port_hint, &self.port, cx)
                            .w(px(108.0))
                            .flex_shrink_0(),
                    ),
            )
            .child(self.input_with_hint("Username", user_hint, &self.user, cx))
            .child(self.input("Folder", &self.folder, cx))
            .child(self.input("Tags", &self.tags, cx))
    }

    fn authentication(&self, inherited: &InheritedSources, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let auth_hint = inherited.auth.as_ref().map(|(src, method)| {
            let name = match method {
                AuthMethod::Key => "SSH Key",
                AuthMethod::Agent => "SSH Agent",
                AuthMethod::Password => "Password",
            };
            format!("Inherited from {src}: {name}")
        });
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
            .gap(SPACE_MD)
            .flex_shrink_0()
            .child(
                row()
                    .justify_between()
                    .gap(SPACE_SM)
                    .child(section_title("Authentication"))
                    .children(auth_hint.map(|hint| {
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(hint)
                    })),
            )
            .child(
                row().id("AuthMethod").gap(SPACE_XS).children(
                    [
                        ("SSH Key", AuthMethod::Key),
                        ("SSH Agent", AuthMethod::Agent),
                        ("Password", AuthMethod::Password),
                    ]
                    .map(|(label, method)| {
                        let selected = self.auth == method;
                        ActionButton::element(
                            (ElementId::from("AuthSegment"), label),
                            label,
                            selected,
                            cx,
                        )
                        .flex_1()
                        .min_w_0()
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
                    .gap(SPACE_MD)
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
                    .child("Authenticates via your OS SSH agent (OpenSSH / 1Password) without storing private keys in the vault."),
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

    fn advanced(&self, inherited: &InheritedSources, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let jump_hint = inherited.jump_host_id.as_ref().map(|(src, id_str)| {
            let label = id_str
                .parse::<RecordId>()
                .ok()
                .and_then(|id| self.host_aliases.get(&id))
                .map_or(id_str.as_str(), String::as_str);
            format!("Inherited from {src}: {label}")
        });
        let cmd_hint = inherited
            .startup_command
            .as_ref()
            .map(|(src, cmd)| format!("Inherited from {src}: {cmd}"));
        let forward_hint = inherited
            .forward_agent
            .as_ref()
            .filter(|(_, enabled)| *enabled)
            .map(|(src, _)| format!("Inherited from {src}: Enabled"));
        let theme_hint = inherited
            .terminal_theme
            .as_ref()
            .map(|(src, val)| format!("From {src}: {val}"));
        let font_hint = inherited
            .terminal_font_family
            .as_ref()
            .map(|(src, val)| format!("From {src}: {val}"));
        let size_hint = inherited
            .terminal_font_size
            .as_ref()
            .map(|(src, val)| format!("From {src}: {} px", val.round() as u16));
        column()
            .id("Advanced")
            .gap(SPACE_MD)
            .flex_shrink_0()
            .child(
                row()
                    .id("ToggleAdvanced")
                    .control_md()
                    .px_0()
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
                    .child(Self::field_with_hint(
                        "Jump Host (ProxyJump)",
                        jump_hint,
                        Select::new(&self.jump_host)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Jump Host (ProxyJump)")
                            .w_full(),
                        cx,
                    ))
                    .child(self.input("Manual ProxyJump Spec", &self.proxy_jump, cx))
                    .child(self.input_with_hint(
                        "Startup Command",
                        cmd_hint,
                        &self.startup_command,
                        cx,
                    ))
                    .child(Self::field(
                        "Startup Snippet",
                        Select::new(&self.snippet)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Startup Snippet")
                            .w_full(),
                        cx,
                    ))
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(
                                column()
                                    .flex_1()
                                    .gap(SPACE_XS)
                                    .child(
                                        row()
                                            .gap(SPACE_SM)
                                            .child("Agent Forwarding (-A)")
                                            .children(forward_hint.map(|hint| {
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.muted_foreground)
                                                    .child(hint)
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.muted_foreground)
                                            .child("Opt-in only. Allows the remote host to sign with your local agent — enable only on trusted hosts."),
                                    ),
                            )
                            .child(
                                row().h(CONTROL_MD_HEIGHT).child(
                                    Switch::new("ForwardAgent")
                                        .checked(self.forward_agent)
                                        .disabled(self.pending)
                                        .accessibility_label("Agent Forwarding (-A)")
                                        .on_click(cx.listener(|this, checked, _, cx| {
                                            this.forward_agent = *checked;
                                            cx.notify();
                                        })),
                                ),
                            ),
                    )
                    .child(separator(cx))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("Appearance Overrides"),
                    )
                    .child(Self::field_with_hint(
                        "Terminal Theme",
                        theme_hint,
                        Select::new(&self.theme_override)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Terminal Theme Override")
                            .w_full(),
                        cx,
                    ))
                    .child(Self::field_with_hint(
                        "Terminal Font",
                        font_hint,
                        Select::new(&self.font_override)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Terminal Font Override")
                            .w_full(),
                        cx,
                    ))
                    .child(self.input_with_hint(
                        "Terminal Font Size (px)",
                        size_hint,
                        &self.font_size_override,
                        cx,
                    ))
                    .child(Self::field(
                        "Tab & Header Accent Badge",
                        row().gap(SPACE_XS).flex_wrap().children(
                            HOST_ACCENT_PRESETS
                                .iter()
                                .enumerate()
                                .map(|(idx, &(label, color))| {
                                    let active = self.accent_color == color;
                                    let focus = theme.ring;
                                    let hover = theme.popover;
                                    row()
                                        .id(("HostAccentPreset", idx))
                                        .control_md()
                                        .gap(SPACE_XS)
                                        .border(HAIRLINE)
                                        .border_color(if active {
                                            theme.ring
                                        } else {
                                            theme.border
                                        })
                                        .bg(if active {
                                            theme.popover
                                        } else {
                                            theme.background
                                        })
                                        .text_color(if active {
                                            theme.foreground
                                        } else {
                                            theme.secondary_foreground
                                        })
                                        .hover(move |s| s.bg(hover).border_color(focus))
                                        .focus_visible(move |s| {
                                            s.border(FOCUS_RING_WIDTH).border_color(focus)
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.pending {
                                                this.accent_color = color;
                                                cx.notify();
                                            }
                                        }))
                                        .when_some(color, |el, hex| {
                                            el.child(
                                                div()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .flex_shrink_0()
                                                    .bg(rgb(hex)),
                                            )
                                        })
                                        .child(label)
                                }),
                        ),
                        cx,
                    ))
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
                    .h(px(58.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_MD_FONT_SIZE)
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
                        ActionButton::danger(
                            "ConfirmDelete",
                            if self.pending {
                                "Deleting…"
                            } else {
                                "Delete"
                            },
                            None,
                            cx,
                        )
                        .when(self.testing, |button| {
                            button.opacity(0.5).tooltip(|window, cx| {
                                Tooltip::new("Wait for connection test to finish").build(window, cx)
                            })
                        })
                        .on_click(cx.listener(|drawer, _, window, cx| drawer.delete(window, cx))),
                    )
            } else {
                row()
                    .h(px(58.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .children(self.original.as_ref().map(|_| {
                        ActionButton::danger("DeleteHost", "Delete", None, cx).on_click(
                            cx.listener(|drawer, _, _, cx| {
                                if !drawer.pending {
                                    drawer.deleting = true;
                                    cx.notify();
                                }
                            }),
                        )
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
                        .when(self.testing, |button| {
                            button.opacity(0.5).tooltip(|window, cx| {
                                Tooltip::new("Wait for connection test to finish").build(window, cx)
                            })
                        })
                        .on_click(cx.listener(|drawer, _, window, cx| drawer.save(window, cx))),
                    )
            })
    }
}

impl Render for HostEditorDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let inherited = self.inherited_sources(cx);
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
                        .tooltip(|window, cx| Tooltip::new("Close (Esc)").build(window, cx))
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
                    .track_scroll(&self.form_scroll)
                    .p(SPACE_LG)
                    .gap(SPACE_LG)
                    .child(self.general(&inherited, cx))
                    .child(separator(cx))
                    .child(self.authentication(&inherited, cx))
                    .child(separator(cx))
                    .child(self.advanced(&inherited, cx)),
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
