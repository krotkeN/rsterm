//! Slide-over Folder Settings drawer for editing inheritable `FolderDefaults`.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath,
    input::{Input, InputState},
    select::{Select, SelectState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    folder::{FolderDefaults, InheritedSources, resolve_folder_inheritance},
    host::{AuthMethod, HOST_ACCENT_PRESETS, HostOverrides, RecordId},
    settings::{AppSettings, DEFAULT_TERMINAL_FONT_FAMILY},
    theme::{all_themes, is_builtin_theme_id},
    window::{MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE},
};
use rsterm::storage::vault::VaultSnapshot;

use crate::app::CloseOverlay;
use crate::theme::metrics::{CONTROL_MD_FONT_SIZE, CONTROL_MD_HEIGHT, FOCUS_RING_WIDTH, HAIRLINE};
use crate::theme::tokens::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    WorkspaceMain, column,
    components::{ActionButton, ControlStyle as _},
    icon_button, mono, row, separator,
    vault_worker::VaultWorker,
};

pub(super) struct FolderEditorContext<'a> {
    pub snapshot: &'a VaultSnapshot,
    pub settings: &'a AppSettings,
    pub system_fonts: &'a [String],
    pub worker: Option<VaultWorker>,
    pub workspace: WeakEntity<WorkspaceMain>,
}

pub(super) struct FolderEditorDrawer {
    folder_id: RecordId,
    folder_path_label: String,
    parent_inherited: InheritedSources,
    workspace: WeakEntity<WorkspaceMain>,
    worker: Option<VaultWorker>,
    username: Entity<InputState>,
    port: Entity<InputState>,
    auth: Option<AuthMethod>,
    jump_host: Entity<SelectState<Vec<SharedString>>>,
    jump_host_ids: Vec<Option<String>>,
    forward_agent: Option<bool>,
    startup_command: Entity<InputState>,
    theme_override: Entity<SelectState<Vec<SharedString>>>,
    theme_override_ids: Vec<Option<String>>,
    font_override: Entity<SelectState<Vec<SharedString>>>,
    font_override_values: Vec<Option<String>>,
    font_size_override: Entity<InputState>,
    accent_color: Option<u32>,
    pending: bool,
    status: Option<(String, bool)>,
    scroll: ScrollHandle,
}

impl FolderEditorDrawer {
    pub fn new(
        folder_id: RecordId,
        editor: FolderEditorContext<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let FolderEditorContext {
            snapshot,
            settings,
            system_fonts,
            worker,
            workspace,
        } = editor;
        let folder_path_label = snapshot.folder_path(Some(folder_id)).join(" / ");
        let parent_id = snapshot
            .folders
            .iter()
            .find(|entry| entry.id == folder_id)
            .and_then(|entry| entry.value.parent);
        let (_, parent_inherited) =
            resolve_folder_inheritance(parent_id, &snapshot.folders, &snapshot.folder_defaults);
        let current = snapshot
            .folder_defaults
            .get(&folder_id)
            .cloned()
            .unwrap_or_default()
            .normalized();

        let username_ph = parent_inherited
            .username
            .as_ref()
            .map(|(src, val)| format!("Inherited from {src}: {val}"))
            .unwrap_or_else(|| "Inherit / none".into());
        let username = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(current.default_username.clone().unwrap_or_default())
                .placeholder(username_ph)
        });

        let port_ph = parent_inherited
            .port
            .as_ref()
            .map(|(src, val)| format!("Inherited from {src}: {val}"))
            .unwrap_or_else(|| "22".into());
        let port = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    current
                        .default_port
                        .map(|p| p.to_string())
                        .unwrap_or_default(),
                )
                .placeholder(port_ph)
        });

        let mut jump_labels = vec![SharedString::from("Inherit / None (Direct)")];
        let mut jump_host_ids: Vec<Option<String>> = vec![None];
        for saved in &snapshot.hosts {
            jump_labels.push(
                format!(
                    "{} — {}",
                    saved.value.host.alias,
                    saved.value.host.endpoint()
                )
                .into(),
            );
            jump_host_ids.push(Some(saved.id.to_string()));
        }
        let selected_jump = current
            .default_jump_host_id
            .as_deref()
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

        let cmd_ph = parent_inherited
            .startup_command
            .as_ref()
            .map(|(src, val)| format!("Inherited from {src}: {val}"))
            .unwrap_or_else(|| "e.g. tmux new-session -A -s main".into());
        let startup_command = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(current.default_startup_command.clone().unwrap_or_default())
                .placeholder(cmd_ph)
        });

        let overrides = current.default_overrides.clone().normalized();
        let mut theme_labels = vec![SharedString::from("Inherit / Global")];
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
        let selected_theme = overrides
            .terminal_theme
            .as_deref()
            .and_then(|target| {
                theme_override_ids
                    .iter()
                    .position(|id| id.as_deref() == Some(target))
            })
            .unwrap_or(0);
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
            SharedString::from("Inherit / Global"),
            SharedString::from(format!("{DEFAULT_TERMINAL_FONT_FAMILY} (Bundled)")),
        ];
        let mut font_override_values = vec![None, Some(DEFAULT_TERMINAL_FONT_FAMILY.to_owned())];
        for font in system_fonts {
            if font.eq_ignore_ascii_case(DEFAULT_TERMINAL_FONT_FAMILY) {
                continue;
            }
            font_labels.push(font.clone().into());
            font_override_values.push(Some(font.clone()));
        }
        let selected_font = overrides
            .terminal_font_family
            .as_deref()
            .and_then(|target| {
                font_override_values.iter().position(|val| {
                    val.as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(target))
                })
            })
            .unwrap_or(0);
        let font_override = cx.new(|cx| {
            SelectState::new(font_labels, Some(IndexPath::new(selected_font)), window, cx)
                .searchable(true)
        });

        let font_size_override = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    overrides
                        .terminal_font_size
                        .map(|s| format!("{}", s.round() as u16))
                        .unwrap_or_default(),
                )
                .placeholder("Inherit / Global · 9–24")
        });

        Self {
            folder_id,
            folder_path_label,
            parent_inherited,
            workspace,
            worker,
            username,
            port,
            auth: current.default_auth,
            jump_host,
            jump_host_ids,
            forward_agent: current.default_forward_agent,
            startup_command,
            theme_override,
            theme_override_ids,
            font_override,
            font_override_values,
            font_size_override,
            accent_color: overrides.accent_color,
            pending: false,
            status: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.username.read(cx).focus_handle(cx)
    }

    fn build_defaults(&self, cx: &App) -> Result<FolderDefaults, &'static str> {
        let user_raw = self.username.read(cx).value();
        let user_trim = user_raw.trim();
        if user_trim
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
            || user_trim.contains('@')
        {
            return Err("Default username cannot contain spaces or '@'.");
        }
        let port_raw = self.port.read(cx).value();
        let port_trim = port_raw.trim();
        let default_port = if port_trim.is_empty() {
            None
        } else {
            let parsed = port_trim
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or("Enter a default port between 1 and 65535, or leave blank.")?;
            Some(parsed)
        };
        let font_size_raw = self.font_size_override.read(cx).value();
        let font_size_trim = font_size_raw.trim();
        let terminal_font_size = if font_size_trim.is_empty() {
            None
        } else {
            let parsed = font_size_trim
                .parse::<f32>()
                .ok()
                .filter(|v| {
                    v.is_finite() && (*v >= MIN_TERMINAL_FONT_SIZE && *v <= MAX_TERMINAL_FONT_SIZE)
                })
                .ok_or("Enter a terminal font size between 9 and 24 px, or leave blank.")?;
            Some(parsed)
        };
        let default_jump_host_id = self
            .jump_host
            .read(cx)
            .selected_index(cx)
            .and_then(|idx| self.jump_host_ids.get(idx.row).cloned().flatten());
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
        let cmd_raw = self.startup_command.read(cx).value();
        let default_startup_command =
            (!cmd_raw.trim().is_empty()).then(|| cmd_raw.trim().to_owned());
        Ok(FolderDefaults {
            default_username: (!user_trim.is_empty()).then(|| user_trim.to_owned()),
            default_port,
            default_auth: self.auth,
            default_jump_host_id,
            default_forward_agent: self.forward_agent,
            default_startup_command,
            default_overrides: HostOverrides {
                terminal_font_family,
                terminal_font_size,
                terminal_theme,
                accent_color: self.accent_color,
            }
            .normalized(),
        }
        .normalized())
    }

    fn save(&mut self, defaults: FolderDefaults, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(worker) = self.worker.clone() else {
            self.status = Some(("Changes are disabled in the preview.".into(), false));
            cx.notify();
            return;
        };
        let folder_id = self.folder_id;
        self.pending = true;
        self.status = None;
        cx.notify();
        let workspace = self.workspace.clone();
        let task = worker.request(move |vault| {
            vault
                .save_folder_defaults(folder_id, &defaults)
                .map_err(|error| error.to_string())?;
            vault.snapshot().map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            match result {
                Ok(snapshot) => {
                    let _ = this.update_in(cx, |drawer, _, cx| {
                        drawer.pending = false;
                        cx.notify();
                    });
                    let _ = workspace.update_in(cx, |workspace, window, cx| {
                        workspace.editor_saved(Ok(snapshot), None, window, cx);
                    });
                }
                Err(error) => {
                    let _ = this.update_in(cx, |drawer, _, cx| {
                        drawer.pending = false;
                        drawer.status = Some((error, true));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn field(
        label: &'static str,
        hint: Option<String>,
        control: impl IntoElement,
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
            .child(control)
    }

    fn input(
        &self,
        label: &'static str,
        hint: Option<String>,
        input: &Entity<InputState>,
        cx: &App,
    ) -> Div {
        Self::field(
            label,
            hint,
            Input::new(input)
                .control_md()
                .font_family(cx.theme().mono_font_family.clone())
                .disabled(self.pending),
            cx,
        )
    }
}

impl Render for FolderEditorDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let auth_hint = self.parent_inherited.auth.as_ref().map(|(src, method)| {
            let name = match method {
                AuthMethod::Key => "SSH Key",
                AuthMethod::Agent => "SSH Agent",
                AuthMethod::Password => "Password",
            };
            format!("Parent {src}: {name}")
        });
        let agent_hint = self
            .parent_inherited
            .forward_agent
            .as_ref()
            .map(|(src, enabled)| {
                format!(
                    "Parent {src}: {}",
                    if *enabled { "Enabled" } else { "Disabled" }
                )
            });

        column()
            .id("FolderEditorDrawer")
            .size_full()
            .occlude()
            .bg(theme.group_box)
            .border(HAIRLINE)
            .border_color(theme.border)
            .child(
                row()
                    .id("FolderDrawerHeader")
                    .h(px(44.0))
                    .px(SPACE_LG)
                    .gap(SPACE_SM)
                    .flex_shrink_0()
                    .bg(theme.sidebar)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("Folder Settings · {}", self.folder_path_label)),
                    )
                    .child(
                        icon_button(
                            "CloseFolderEditor",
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
                    .id("FolderFormContent")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(SPACE_LG)
                    .gap(SPACE_MD)
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.secondary_foreground)
                            .child("Hosts and subfolders inherit any unset fields from these folder defaults."),
                    )
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(self.input("Default Username", None, &self.username, cx).flex_1())
                            .child(
                                self.input("Default Port", None, &self.port, cx)
                                    .w(px(96.0))
                                    .flex_shrink_0(),
                            ),
                    )
                    .child(Self::field(
                        "Default Authentication",
                        auth_hint,
                        row().gap(SPACE_XS).children(
                            [
                                ("Inherit", None),
                                ("SSH Key", Some(AuthMethod::Key)),
                                ("Agent", Some(AuthMethod::Agent)),
                                ("Password", Some(AuthMethod::Password)),
                            ]
                            .map(|(label, option)| {
                                let selected = self.auth == option;
                                ActionButton::element(
                                    (ElementId::from("FolderAuthSegment"), label),
                                    label,
                                    selected,
                                    cx,
                                )
                                .flex_1()
                                .min_w_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.pending {
                                        this.auth = option;
                                        cx.notify();
                                    }
                                }))
                            }),
                        ),
                        cx,
                    ))
                    .child(Self::field(
                        "Default Jump Host (ProxyJump)",
                        None,
                        Select::new(&self.jump_host)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Default Jump Host")
                            .w_full(),
                        cx,
                    ))
                    .child(Self::field(
                        "Default Agent Forwarding (-A)",
                        agent_hint,
                        row().gap(SPACE_XS).children(
                            [
                                ("Inherit", None),
                                ("Disabled", Some(false)),
                                ("Enabled", Some(true)),
                            ]
                            .map(|(label, option)| {
                                let selected = self.forward_agent == option;
                                ActionButton::element(
                                    (ElementId::from("FolderForwardAgent"), label),
                                    label,
                                    selected,
                                    cx,
                                )
                                .flex_1()
                                .min_w_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.pending {
                                        this.forward_agent = option;
                                        cx.notify();
                                    }
                                }))
                            }),
                        ),
                        cx,
                    ))
                    .child(self.input(
                        "Default Startup Command",
                        None,
                        &self.startup_command,
                        cx,
                    ))
                    .child(separator(cx))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("Default Appearance Overrides"),
                    )
                    .child(Self::field(
                        "Terminal Theme",
                        None,
                        Select::new(&self.theme_override)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Folder Terminal Theme")
                            .w_full(),
                        cx,
                    ))
                    .child(Self::field(
                        "Terminal Font",
                        None,
                        Select::new(&self.font_override)
                            .control_md()
                            .disabled(self.pending)
                            .accessibility_label("Folder Terminal Font")
                            .w_full(),
                        cx,
                    ))
                    .child(self.input(
                        "Terminal Font Size (px)",
                        None,
                        &self.font_size_override,
                        cx,
                    ))
                    .child(Self::field(
                        "Accent Badge",
                        None,
                        row().gap(SPACE_XS).flex_wrap().children(
                            HOST_ACCENT_PRESETS
                                .iter()
                                .enumerate()
                                .map(|(idx, &(label, color))| {
                                    let active = self.accent_color == color;
                                    let focus = theme.ring;
                                    let hover = theme.popover;
                                    row()
                                        .id(("FolderAccentPreset", idx))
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
                    )),
            )
            .child(
                column()
                    .flex_shrink_0()
                    .bg(theme.sidebar)
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .children(self.status.as_ref().map(|(message, is_error)| {
                        mono(cx)
                            .px(SPACE_LG)
                            .pt(SPACE_SM)
                            .text_size(CONTROL_MD_FONT_SIZE)
                            .text_color(if *is_error {
                                theme.danger
                            } else {
                                theme.secondary_foreground
                            })
                            .child(message.clone())
                    }))
                    .child(
                        row()
                            .h(px(58.0))
                            .px(SPACE_LG)
                            .gap(SPACE_SM)
                            .child(
                                ActionButton::element("ClearFolderDefaults", "Clear", false, cx)
                                    .h(CONTROL_MD_HEIGHT)
                                    .on_click(cx.listener(|drawer, _, window, cx| {
                                        drawer.save(FolderDefaults::default(), window, cx);
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                ActionButton::element("CancelFolderDefaults", "Cancel", false, cx)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(CloseOverlay), cx)
                                    }),
                            )
                            .child(
                                ActionButton::element(
                                    "SaveFolderDefaults",
                                    if self.pending { "Saving…" } else { "Save" },
                                    true,
                                    cx,
                                )
                                .on_click(cx.listener(|drawer, _, window, cx| {
                                    match drawer.build_defaults(cx) {
                                        Ok(defaults) => drawer.save(defaults, window, cx),
                                        Err(msg) => {
                                            drawer.status = Some((msg.into(), true));
                                            cx.notify();
                                        }
                                    }
                                })),
                            ),
                    ),
            )
    }
}
