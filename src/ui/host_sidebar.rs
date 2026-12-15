use std::collections::{HashMap, HashSet};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    host::{Folder, HostRecord, RecordId, Saved},
    responsive::HostSidebarToolbarLayout,
    settings::SidebarModules,
};
use rsterm::storage::vault::VaultSnapshot;

use crate::app::{
    AddHost, HOST_SIDEBAR_CONTEXT, ImportSshConfig, ToggleQuickConnect, mouse_history,
};
use crate::theme::metrics::{
    CHROME_BAR_HEIGHT, CONTROL_SM_FONT_SIZE, ICON_BUTTON_SIZE, PANE_HEADER_HEIGHT,
};
use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::workspace_main::management::SidebarView;
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{
        ActionButton, ButtonSize, ButtonVariant, ContextMenuExt as _, ControlStyle as _, HostRow,
        HostRowState,
    },
    icon, icon_button, icon_slot, menu_item, row,
};

pub(super) struct HostSidebar;

impl HostSidebar {
    pub fn hosts(
        vault: &VaultSnapshot,
        selected: Option<RecordId>,
        collapsed: &HashSet<RecordId>,
        ungrouped_collapsed: bool,
        filter: &Entity<InputState>,
        sidebar_width: f32,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let query = filter.read(cx).value().trim().to_lowercase();
        let has_query = !query.is_empty();
        let tree = HostTree::new(vault, collapsed, ungrouped_collapsed, &query, selected);
        let mut groups = tree.groups(None, cx);
        if let Some(hosts) = tree.hosts.get(&None) {
            groups.push(tree.group(None, "Ungrouped", hosts, Vec::new(), cx));
        }
        let no_matches = groups.is_empty() && has_query && !vault.hosts.is_empty();
        let filter_for_clear = filter.clone();
        column()
            .id("HostsView")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                column()
                    .pb(SPACE_SM)
                    .px(SPACE_MD)
                    .gap(SPACE_SM)
                    .child(Self::toolbar(sidebar_width, cx))
                    .child(
                        row()
                            .id("HostFilter")
                            .control_sm()
                            .min_w_0()
                            .gap(SPACE_SM)
                            .bg(theme.background)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .child(icon(IconName::Search, theme.secondary_foreground))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(filter)
                                        .control_sm()
                                        .appearance(false)
                                        .focus_bordered(false)
                                        .p_0(),
                                ),
                            )
                            .children(has_query.then(|| {
                                icon_button(
                                    "ClearHostFilter",
                                    IconName::X,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Clear filter").build(window, cx)
                                })
                                .on_click(cx.listener(
                                    move |_, _, window, cx| {
                                        filter_for_clear.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                        });
                                    },
                                ))
                            })),
                    ),
            )
            .child(
                column()
                    .id("HostTree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(SPACE_SM)
                    .px(SPACE_MD)
                    .children(groups)
                    .children(no_matches.then(|| {
                        div()
                            .px(SPACE_XS)
                            .text_color(theme.muted_foreground)
                            .child("No matching hosts")
                    })),
            )
    }

    pub fn frame(
        body: AnyElement,
        active: SidebarView,
        modules: &SidebarModules,
        width: Pixels,
        focus: &FocusHandle,
        quick_key: &'static str,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let show_nav = modules.show_keychain || modules.show_snippets || modules.show_forwards;
        column()
            .id("HostSidebar")
            .when(active == SidebarView::Hosts, |sidebar| {
                sidebar.key_context(HOST_SIDEBAR_CONTEXT)
            })
            .track_focus(focus)
            .w(width)
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(theme.sidebar)
            .on_any_mouse_down(
                cx.listener(|workspace, event: &MouseDownEvent, window, cx| {
                    if let Some(direction) = mouse_history(event.button) {
                        cx.stop_propagation();
                        workspace.navigate_sidebar_history(direction, window, cx);
                    }
                }),
            )
            .child(Self::header(active, cx))
            .child(Self::quick_connect_bar(f32::from(width), quick_key, cx))
            .child(body)
            .when(show_nav, |sidebar| {
                sidebar.child(Self::bottom_nav(active, modules, cx))
            })
    }

    fn header(active: SidebarView, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let (glyph, heading) = match active {
            SidebarView::Hosts => (IconName::Server, "HOSTS"),
            SidebarView::Keychain => (IconName::KeyRound, "KEYCHAIN"),
            SidebarView::Snippets => (IconName::CodeXml, "SNIPPETS"),
            SidebarView::Forwards => (IconName::ArrowRightLeft, "PORT FORWARDS"),
        };
        row()
            .id("HostSidebarHeader")
            .h(PANE_HEADER_HEIGHT)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .px(SPACE_MD)
            .gap(SPACE_SM)
            .bg(theme.group_box)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .child(icon(glyph, theme.primary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.secondary_foreground)
                    .child(heading),
            )
    }

    fn quick_connect_bar(width: f32, quick_key: &'static str, cx: &App) -> impl IntoElement {
        let show_hint = HostSidebarToolbarLayout::for_width(width).show_shortcut_hint;
        column()
            .id("HostSidebarQuickConnect")
            .flex_shrink_0()
            .pt(SPACE_MD)
            .px(SPACE_MD)
            .pb(SPACE_SM)
            .child(
                ActionButton::compact(
                    "SidebarQuickConnect",
                    "",
                    Some(IconName::Zap),
                    ButtonVariant::Secondary,
                    cx,
                )
                .w_full()
                .min_w_0()
                .justify_start()
                .child(div().flex_1().min_w_0().truncate().child("Quick Connect"))
                .when(show_hint, |button| {
                    button.child(
                        div()
                            .flex_shrink_0()
                            .text_color(cx.theme().muted_foreground)
                            .child(quick_key),
                    )
                })
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("Quick Connect ({quick_key})")).build(window, cx)
                })
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleQuickConnect), cx)),
            )
    }

    fn toolbar(sidebar_width: f32, cx: &App) -> impl IntoElement {
        let layout = HostSidebarToolbarLayout::for_width(sidebar_width);
        let new_label = if layout.show_action_labels {
            "New Host"
        } else {
            ""
        };
        let import_label = if layout.show_action_labels {
            "Import"
        } else {
            ""
        };
        row()
            .id("HostSidebarToolbar")
            .min_w_0()
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(
                ActionButton::styled(
                    "NewHost",
                    new_label,
                    Some(IconName::Plus),
                    ButtonVariant::Primary,
                    ButtonSize::Compact,
                    cx,
                )
                .flex_1()
                .min_w_0()
                .tooltip(|window, cx| Tooltip::new("Add a new SSH host").build(window, cx))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(AddHost), cx)),
            )
            .child(
                ActionButton::styled(
                    "ImportSshConfig",
                    import_label,
                    Some(IconName::Download),
                    ButtonVariant::Secondary,
                    ButtonSize::Compact,
                    cx,
                )
                .flex_1()
                .min_w_0()
                .tooltip(|window, cx| Tooltip::new("Import ~/.ssh/config").build(window, cx))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ImportSshConfig), cx)),
            )
    }

    fn bottom_nav(
        active: SidebarView,
        modules: &SidebarModules,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let items: Vec<(SidebarView, IconName)> = [
            (SidebarView::Hosts, IconName::Server, true),
            (
                SidebarView::Keychain,
                IconName::KeyRound,
                modules.show_keychain,
            ),
            (
                SidebarView::Snippets,
                IconName::CodeXml,
                modules.show_snippets,
            ),
            (
                SidebarView::Forwards,
                IconName::ArrowRightLeft,
                modules.show_forwards,
            ),
        ]
        .into_iter()
        .filter_map(|(view, glyph, enabled)| enabled.then_some((view, glyph)))
        .collect();
        row()
            .id("BottomNavStrip")
            .h(CHROME_BAR_HEIGHT)
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .px(SPACE_MD)
            .gap(SPACE_XS)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .children(items.into_iter().map(|(view, glyph)| {
                let selected = active == view;
                let label = view.label();
                let color = if selected {
                    theme.primary
                } else {
                    theme.secondary_foreground
                };
                row()
                    .id((ElementId::from("SidebarView"), label))
                    .h(ICON_BUTTON_SIZE)
                    .justify_center()
                    .rounded(RADIUS_SM)
                    .cursor_pointer()
                    .text_color(color)
                    .when_else(
                        selected,
                        |item| {
                            item.flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .px(SPACE_XS)
                                .bg(theme.popover)
                        },
                        |item| item.w(ICON_BUTTON_SIZE).flex_shrink_0(),
                    )
                    .hover(move |style| style.bg(theme.popover))
                    .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                    .child(icon_slot(glyph, color))
                    .children(selected.then(|| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .child(label)
                    }))
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        workspace.switch_sidebar(view, window, cx)
                    }))
            }))
    }
}

struct HostTree<'a> {
    vault: &'a VaultSnapshot,
    collapsed: &'a HashSet<RecordId>,
    ungrouped_collapsed: bool,
    filtering: bool,
    selected: Option<RecordId>,
    folders: HashMap<Option<RecordId>, Vec<&'a Saved<Folder>>>,
    hosts: HashMap<Option<RecordId>, Vec<&'a Saved<HostRecord>>>,
    counts: HashMap<RecordId, usize>,
}

impl<'a> HostTree<'a> {
    fn new(
        vault: &'a VaultSnapshot,
        collapsed: &'a HashSet<RecordId>,
        ungrouped_collapsed: bool,
        query: &str,
        selected: Option<RecordId>,
    ) -> Self {
        let mut folders = HashMap::<_, Vec<_>>::new();
        let parents = vault
            .folders
            .iter()
            .map(|folder| (folder.id, folder.value.parent))
            .collect::<HashMap<_, _>>();
        for folder in &vault.folders {
            folders.entry(folder.value.parent).or_default().push(folder);
        }
        let mut hosts = HashMap::<_, Vec<_>>::new();
        for saved in &vault.hosts {
            let record = &saved.value;
            let host = &record.host;
            if query.is_empty()
                || host.alias.to_lowercase().contains(query)
                || host.endpoint().to_lowercase().contains(query)
                || vault
                    .tag_names(&record.tags)
                    .any(|tag| tag.to_lowercase().contains(query))
            {
                hosts.entry(record.folder).or_default().push(saved);
            }
        }
        let mut counts = HashMap::new();
        for (&folder, hosts) in &hosts {
            let mut ancestor = folder;
            while let Some(id) = ancestor {
                *counts.entry(id).or_default() += hosts.len();
                ancestor = parents.get(&id).copied().flatten();
            }
        }
        Self {
            vault,
            collapsed,
            ungrouped_collapsed,
            filtering: !query.is_empty(),
            selected,
            folders,
            hosts,
            counts,
        }
    }

    fn groups(&self, parent: Option<RecordId>, cx: &Context<WorkspaceMain>) -> Vec<Stateful<Div>> {
        self.folders
            .get(&parent)
            .into_iter()
            .flatten()
            .filter_map(|folder| {
                let id = Some(folder.id);
                let hosts = self.hosts.get(&id).map_or([].as_slice(), Vec::as_slice);
                let subfolders = self.groups(id, cx);
                if self.filtering && hosts.is_empty() && subfolders.is_empty() {
                    return None;
                }
                Some(self.group(id, &folder.value.name, hosts, subfolders, cx))
            })
            .collect()
    }

    fn group(
        &self,
        id: Option<RecordId>,
        name: &str,
        hosts: &[&Saved<HostRecord>],
        subfolders: Vec<Stateful<Div>>,
        cx: &Context<WorkspaceMain>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let count = id
            .and_then(|id| self.counts.get(&id).copied())
            .unwrap_or(hosts.len());
        let expanded = self.filtering
            || match id {
                Some(folder_id) => !self.collapsed.contains(&folder_id),
                None => !self.ungrouped_collapsed,
            };
        let glyph = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let folder_tooltip = SharedString::from(name.to_owned());
        let mut header = row()
            .id(("FolderDisclosure", id.unwrap_or_default() as usize))
            .control_sm()
            .gap(SPACE_XS)
            .tooltip(move |window, cx| Tooltip::new(folder_tooltip.clone()).build(window, cx))
            .child(icon(glyph, theme.secondary_foreground))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.secondary_foreground)
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(count.to_string()),
            );
        if !self.filtering {
            let hover_bg = theme.popover;
            header = header
                .cursor_pointer()
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| match id {
                    Some(folder_id) => this.toggle_folder(folder_id, cx),
                    None => this.toggle_ungrouped(cx),
                }));
        }
        let owner = cx.entity().downgrade();
        let group = column()
            .id(("HostGroup", id.unwrap_or_default() as usize))
            .flex_shrink_0()
            .child(header.context_menu(move |menu, _, _| match id {
                Some(id) => {
                    let owner_settings = owner.clone();
                    menu.item(
                        menu_item(
                            "New Host in Folder",
                            &owner,
                            move |workspace, window, cx| {
                                workspace.open_editor_in_folder(id, window, cx);
                            },
                        )
                        .icon(IconName::FolderPlus),
                    )
                    .item(
                        menu_item(
                            "Folder Settings…",
                            &owner_settings,
                            move |workspace, window, cx| {
                                workspace.open_folder_settings(id, window, cx);
                            },
                        )
                        .icon(IconName::Settings),
                    )
                }
                None => menu,
            }));
        if !expanded {
            return group;
        }
        group
            .children(hosts.iter().map(|saved| {
                let id = saved.id;
                let owner = cx.entity().downgrade();
                let selected_row = self.selected == Some(id);
                let state = if selected_row {
                    HostRowState::Selected
                } else {
                    HostRowState::Default
                };
                let effective = self.vault.effective_host(id);
                let jump_badge = effective
                    .as_ref()
                    .and_then(|eff| eff.jump_host_id.as_deref())
                    .and_then(|jid| jid.parse::<RecordId>().ok())
                    .and_then(|jid| self.vault.hosts.iter().find(|h| h.id == jid))
                    .map(|h| format!("via {}", h.value.host.alias))
                    .or_else(|| {
                        saved
                            .value
                            .host
                            .proxy_jump
                            .first()
                            .map(|spec| format!("via {spec}"))
                    });
                let badge = if selected_row {
                    None
                } else {
                    jump_badge
                        .or_else(|| {
                            self.vault
                                .tag_names(&saved.value.tags)
                                .next()
                                .map(str::to_owned)
                        })
                        .or_else(|| {
                            let eff_auth = effective
                                .as_ref()
                                .map_or(saved.value.host.auth, |e| e.host.auth);
                            (eff_auth == rsterm::domain::host::AuthMethod::Agent)
                                .then(|| "Agent".to_owned())
                        })
                };
                HostRow::element(
                    id,
                    effective.as_ref().map_or(&saved.value.host, |e| &e.host),
                    badge.as_deref(),
                    state,
                    true,
                    cx,
                )
                .children(selected_row.then(|| {
                    row()
                        .flex_shrink_0()
                        .gap(px(2.0))
                        .child(
                            icon_button(
                                ("ConnectHostRow", id as usize),
                                IconName::Play,
                                theme.primary,
                                cx,
                            )
                            .tooltip(|window, cx| Tooltip::new("Connect").build(window, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.connect_saved_host(id, window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button(
                                ("EditHostRow", id as usize),
                                IconName::Pencil,
                                theme.secondary_foreground,
                                cx,
                            )
                            .tooltip(|window, cx| Tooltip::new("Edit host").build(window, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.edit_saved_host(id, window, cx);
                                },
                            )),
                        )
                }))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 && this.sidebar_host_is_selected(id) {
                        this.connect_saved_host(id, window, cx);
                    } else {
                        this.highlight_saved_host(id, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.highlight_saved_host(id, window, cx);
                    }),
                )
                .context_menu({
                    let pinned = saved.value.pinned;
                    move |menu, _, _| {
                        menu.item(
                            menu_item("Connect", &owner, move |workspace, window, cx| {
                                workspace.connect_saved_host(id, window, cx);
                            })
                            .icon(IconName::Play),
                        )
                        .item(
                            menu_item(
                                "Connect in Split Pane",
                                &owner,
                                move |workspace, window, cx| {
                                    workspace.connect_host_in_split(id, window, cx);
                                },
                            )
                            .icon(IconName::Columns2),
                        )
                        .separator()
                        .item(
                            menu_item(
                                if pinned { "Unpin Host" } else { "Pin Host" },
                                &owner,
                                move |workspace, _, cx| {
                                    workspace.toggle_host_pinned(id, cx);
                                },
                            )
                            .icon(if pinned {
                                IconName::PinOff
                            } else {
                                IconName::Pin
                            }),
                        )
                        .item(
                            menu_item("Edit Host", &owner, move |workspace, window, cx| {
                                workspace.edit_saved_host(id, window, cx);
                            })
                            .icon(IconName::Pencil),
                        )
                        .item(
                            menu_item("Duplicate Host", &owner, move |workspace, _, cx| {
                                workspace.duplicate_saved_host(id, cx);
                            })
                            .icon(IconName::Copy),
                        )
                        .item(
                            menu_item("Copy SSH Command", &owner, move |workspace, _, cx| {
                                if let Some(host) = workspace.saved_host(id) {
                                    let command =
                                        host.value.host.ssh_command(cfg!(target_os = "windows"));
                                    cx.write_to_clipboard(ClipboardItem::new_string(command));
                                }
                            })
                            .icon(IconName::Terminal),
                        )
                        .separator()
                        .item(
                            menu_item("Delete Host", &owner, move |workspace, window, cx| {
                                workspace.request_delete_host(id, window, cx);
                            })
                            .icon(IconName::Trash)
                            .danger(),
                        )
                    }
                })
            }))
            .children((!subfolders.is_empty()).then(|| column().pl(SPACE_SM).children(subfolders)))
    }
}
