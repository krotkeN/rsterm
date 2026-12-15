//! Dedicated full-canvas Hosts / Vault dashboard page (`Hosts`, `Keychain`, `Snippets`, `Port Forwards`).

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, input::Input, select::Select, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::{
    domain::{
        forward::{ForwardKind, ForwardRule},
        host::{AuthMethod, HostRecord, KnownHostKey, RecordId, Saved},
        hosts_dashboard::{
            FolderFilter, HostsQuery, filter_and_sort_hosts, folder_is_or_descendant,
            folder_path_names, format_relative_time, pinned_and_recent_hosts,
        },
        responsive::{HOSTS_GRID_GAP, HOSTS_GRID_MIN_CARD_WIDTH, hosts_grid_columns},
        settings::{HostsPageLayout, HostsPageSort},
        snippet::Snippet,
    },
    ssh::tunnels::TunnelState,
};

use crate::app::{AddHost, HOSTS_PAGE_CONTEXT, ImportSshConfig, ToggleQuickConnect, mouse_history};
use crate::theme::{
    metrics::{
        CONTROL_MD_FONT_SIZE, CONTROL_MD_HEIGHT, CONTROL_RADIUS, CONTROL_SM_FONT_SIZE,
        CONTROL_SM_HEIGHT, FOCUS_RING_WIDTH, HAIRLINE,
    },
    tokens::{RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS},
};
use crate::ui::{
    WorkspaceMain, column,
    components::{ActionButton, ButtonSize, ButtonVariant, ContextMenuExt as _, ControlStyle as _},
    dot, icon, icon_button, menu_item, mono, row, separator,
    states::EmptyVaultState,
    tag,
    workspace_main::management::{ManagementRow, RecordAction, SidebarView},
};

const RAIL_WIDTH: Pixels = px(196.0);

impl WorkspaceMain {
    pub(in crate::ui) fn render_hosts_page(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let section = self.hosts_page_section;
        let grid_width = self.hosts_grid_width.clone();
        let fallback_canvas_w = (f32::from(window.viewport_size().width)
            - f32::from(RAIL_WIDTH)
            - f32::from(SPACE_LG) * 2.0)
            .max(HOSTS_GRID_MIN_CARD_WIDTH);
        let measured_w = grid_width.get();
        let effective_w = if measured_w > 120.0 {
            measured_w
        } else {
            fallback_canvas_w
        };
        let columns = hosts_grid_columns(effective_w, HOSTS_GRID_MIN_CARD_WIDTH, HOSTS_GRID_GAP);

        row()
            .id("HostsPage")
            .key_context(HOSTS_PAGE_CONTEXT)
            .track_focus(&self.hosts_page_focus)
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .items_stretch()
            .bg(theme.background)
            .on_any_mouse_down(
                cx.listener(|workspace, event: &MouseDownEvent, window, cx| {
                    if let Some(direction) = mouse_history(event.button) {
                        cx.stop_propagation();
                        workspace.navigate_hosts_page_history(direction, window, cx);
                    }
                }),
            )
            .child(self.hosts_page_rail(section, cx))
            .child(
                column()
                    .id("HostsPageCanvas")
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.hosts_page_top_bar(section, cx))
                    .children(self.vault_notice(cx))
                    .child(
                        column()
                            .id("HostsPageScroll")
                            .flex_1()
                            .w_full()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(SPACE_LG)
                            .gap(SPACE_LG)
                            .child(
                                column()
                                    .w_full()
                                    .min_w_0()
                                    .on_children_prepainted(move |bounds, _, _| {
                                        if let Some(first) = bounds.first() {
                                            let width = f32::from(first.size.width);
                                            if width > 120.0 {
                                                grid_width.set(width);
                                            }
                                        }
                                    })
                                    .child(match section {
                                        SidebarView::Hosts => {
                                            self.hosts_page_hosts_body(columns, effective_w, cx)
                                        }
                                        SidebarView::Keychain => self.hosts_page_keychain_body(cx),
                                        SidebarView::Snippets => {
                                            self.hosts_page_snippets_body(columns, cx)
                                        }
                                        SidebarView::Forwards => self.hosts_page_forwards_body(cx),
                                    }),
                            ),
                    ),
            )
    }

    fn hosts_page_rail(&self, active: SidebarView, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let keychain_count = self
            .vault
            .hosts
            .iter()
            .filter(|entry| {
                entry.value.has_secret
                    || !entry.value.host.identity_files.is_empty()
                    || entry.value.host.auth == AuthMethod::Key
            })
            .count()
            + self.vault.known_keys.len();

        let nav_items = [
            (
                SidebarView::Hosts,
                "Hosts",
                IconName::Server,
                self.vault.hosts.len(),
            ),
            (
                SidebarView::Keychain,
                "Keychain",
                IconName::KeyRound,
                keychain_count,
            ),
            (
                SidebarView::Snippets,
                "Snippets",
                IconName::CodeXml,
                self.vault.snippets.len(),
            ),
            (
                SidebarView::Forwards,
                "Port Forwards",
                IconName::ArrowRightLeft,
                self.vault.forwards.len(),
            ),
        ];

        let open_sessions = self.tabs.iter().filter(|tab| tab.is_open()).count();

        column()
            .id("HostsPageRail")
            .w(RAIL_WIDTH)
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r(HAIRLINE)
            .border_color(theme.border)
            .p(SPACE_MD)
            .gap(SPACE_XS)
            .child(
                div()
                    .px(SPACE_SM)
                    .pb(SPACE_XS)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child("VAULT"),
            )
            .children(nav_items.into_iter().map(|(view, label, glyph, count)| {
                let selected = active == view;
                let hover = theme.popover;
                let focus = theme.ring;
                row()
                    .id((ElementId::from("HostsPageSection"), label))
                    .control_md()
                    .gap(SPACE_SM)
                    .rounded(CONTROL_RADIUS)
                    .border(HAIRLINE)
                    .border_color(if selected {
                        theme.border
                    } else {
                        Hsla::transparent_black()
                    })
                    .when(selected, |el| el.bg(theme.popover))
                    .when(!selected, |el| el.hover(move |s| s.bg(hover)))
                    .focus_visible(move |s| s.border(FOCUS_RING_WIDTH).border_color(focus))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_hosts_page_section(view, window, cx);
                    }))
                    .child(icon(
                        glyph,
                        if selected {
                            theme.primary
                        } else {
                            theme.secondary_foreground
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_MD_FONT_SIZE)
                            .text_color(if selected {
                                theme.foreground
                            } else {
                                theme.secondary_foreground
                            })
                            .when(selected, |el| el.font_weight(FontWeight::MEDIUM))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child(count.to_string()),
                    )
            }))
            .child(div().flex_1())
            .when(open_sessions > 0, |rail| {
                rail.child(separator(cx)).child(
                    row()
                        .px(SPACE_SM)
                        .pt(SPACE_XS)
                        .gap(SPACE_XS)
                        .child(dot(theme.success))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(theme.secondary_foreground)
                                .child(format!(
                                    "{open_sessions} active {}",
                                    if open_sessions == 1 {
                                        "session"
                                    } else {
                                        "sessions"
                                    }
                                )),
                        ),
                )
            })
    }

    fn hosts_page_top_bar(&self, section: SidebarView, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let has_query = !self.hosts_page_search.read(cx).value().is_empty();
        let search_for_clear = self.hosts_page_search.clone();
        let quick_key = if cfg!(target_os = "macos") {
            "Cmd+K"
        } else {
            "Ctrl+K"
        };
        let layout = self.settings.hosts_page_layout;

        row()
            .id("HostsPageTopBar")
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .px(SPACE_LG)
            .py(SPACE_MD)
            .gap(SPACE_SM)
            .bg(theme.group_box)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .child(
                row()
                    .id("HostsPageSearchBox")
                    .control_md()
                    .flex_1()
                    .min_w(px(180.0))
                    .gap(SPACE_SM)
                    .bg(theme.background)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .child(icon(IconName::Search, theme.secondary_foreground))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.hosts_page_search)
                                .control_md()
                                .appearance(false)
                                .focus_bordered(false)
                                .p_0(),
                        ),
                    )
                    .children(has_query.then(|| {
                        icon_button(
                            "ClearHostsPageSearch",
                            IconName::X,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Clear search (Esc)").build(window, cx))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            search_for_clear.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                            });
                        }))
                    })),
            )
            .child(
                ActionButton::styled(
                    "HostsPageQuickConnect",
                    "Quick Connect",
                    Some(IconName::Zap),
                    ButtonVariant::Secondary,
                    ButtonSize::Standard,
                    cx,
                )
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("Quick Connect ({quick_key})")).build(window, cx)
                })
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleQuickConnect), cx)),
            )
            .when(section == SidebarView::Hosts, |bar| {
                bar.child(
                    ActionButton::styled(
                        "HostsPageNewHost",
                        "New Host",
                        Some(IconName::Plus),
                        ButtonVariant::Primary,
                        ButtonSize::Standard,
                        cx,
                    )
                    .tooltip(|window, cx| Tooltip::new("Add a new SSH host").build(window, cx))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(AddHost), cx)),
                )
                .child(
                    ActionButton::styled(
                        "HostsPageImport",
                        "Import",
                        Some(IconName::Download),
                        ButtonVariant::Secondary,
                        ButtonSize::Standard,
                        cx,
                    )
                    .tooltip(|window, cx| Tooltip::new("Import ~/.ssh/config").build(window, cx))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ImportSshConfig), cx)
                    }),
                )
                .child(
                    div().w(px(136.0)).flex_shrink_0().child(
                        Select::new(&self.hosts_sort_select)
                            .control_md()
                            .accessibility_label("Sort Hosts"),
                    ),
                )
                .child(
                    row()
                        .id("HostsPageLayoutToggle")
                        .h(CONTROL_MD_HEIGHT)
                        .flex_shrink_0()
                        .p(px(2.0))
                        .gap(px(2.0))
                        .rounded(CONTROL_RADIUS)
                        .bg(theme.background)
                        .border(HAIRLINE)
                        .border_color(theme.border)
                        .child(
                            icon_button(
                                "HostsPageGridToggle",
                                IconName::LayoutGrid,
                                if layout == HostsPageLayout::Grid {
                                    theme.primary
                                } else {
                                    theme.secondary_foreground
                                },
                                cx,
                            )
                            .when(layout == HostsPageLayout::Grid, |btn| btn.bg(theme.popover))
                            .tooltip(|window, cx| Tooltip::new("Grid view").build(window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_hosts_page_layout(HostsPageLayout::Grid, cx);
                            })),
                        )
                        .child(
                            icon_button(
                                "HostsPageListToggle",
                                IconName::List,
                                if layout == HostsPageLayout::List {
                                    theme.primary
                                } else {
                                    theme.secondary_foreground
                                },
                                cx,
                            )
                            .when(layout == HostsPageLayout::List, |btn| btn.bg(theme.popover))
                            .tooltip(|window, cx| Tooltip::new("List view").build(window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_hosts_page_layout(HostsPageLayout::List, cx);
                            })),
                        ),
                )
            })
            .when(section == SidebarView::Keychain, |bar| {
                bar.child(
                    ActionButton::styled(
                        "HostsPageRefreshKeychain",
                        "Refresh",
                        Some(IconName::RefreshCw),
                        ButtonVariant::Secondary,
                        ButtonSize::Standard,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.states_preview {
                            this.load_vault(cx);
                        }
                    })),
                )
            })
            .when(section == SidebarView::Snippets, |bar| {
                bar.child(
                    ActionButton::styled(
                        "HostsPageNewSnippet",
                        "New Snippet",
                        Some(IconName::Plus),
                        ButtonVariant::Primary,
                        ButtonSize::Standard,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_snippet_editor(None, window, cx);
                    })),
                )
            })
            .when(section == SidebarView::Forwards, |bar| {
                bar.child(
                    ActionButton::styled(
                        "HostsPageNewForward",
                        "New Forward",
                        Some(IconName::Plus),
                        ButtonVariant::Primary,
                        ButtonSize::Standard,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_forward_editor(None, window, cx);
                    })),
                )
            })
    }

    fn hosts_page_hosts_body(
        &self,
        columns: usize,
        canvas_width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        if !self.vault_ready {
            return column()
                .w_full()
                .items_center()
                .py(SPACE_LG * 2.0)
                .gap(SPACE_MD)
                .child(if self.vault_busy {
                    div()
                        .text_color(theme.secondary_foreground)
                        .child("Opening vault…")
                        .into_any_element()
                } else {
                    ActionButton::element("HostsPageRetryVault", "Retry", false, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.load_vault(cx)))
                        .into_any_element()
                })
                .into_any_element();
        }

        if self.vault.hosts.is_empty() {
            return column()
                .w_full()
                .items_center()
                .py(SPACE_LG * 2.0)
                .child(
                    div()
                        .w_full()
                        .max_w(px(640.0))
                        .child(EmptyVaultState::element(self.vault_busy, cx)),
                )
                .into_any_element();
        }

        let query = self.hosts_page_search.read(cx).value().to_string();
        let trimmed_query = query.trim();
        let has_active_filter = !trimmed_query.is_empty()
            || self.hosts_page_folder_filter != FolderFilter::All
            || self.hosts_page_tag_filter.is_some();

        let filtered = filter_and_sort_hosts(
            &self.vault.hosts,
            &self.vault.folders,
            &self.vault.tags,
            &self.vault.recent,
            HostsQuery {
                text: trimmed_query,
                folder: self.hosts_page_folder_filter,
                tag: self.hosts_page_tag_filter,
                sort: self.settings.hosts_page_sort,
            },
        );

        let now_ms = current_epoch_ms();
        let featured = if has_active_filter {
            Vec::new()
        } else {
            pinned_and_recent_hosts(&self.vault.hosts, &self.vault.recent, 6)
        };

        let show_filters_bar = !self.vault.folders.is_empty() || !self.vault.tags.is_empty();
        let layout = self.settings.hosts_page_layout;
        let show_folder_groups = self.settings.hosts_page_sort == HostsPageSort::Folder
            && !has_active_filter
            && !self.vault.folders.is_empty();

        let mut content = column().w_full().min_w_0().gap(SPACE_LG);

        if show_filters_bar {
            content = content.child(self.hosts_page_filter_bar(has_active_filter, cx));
        }

        if !featured.is_empty() {
            content = content.child(
                column()
                    .w_full()
                    .min_w_0()
                    .gap(SPACE_SM)
                    .child(dashboard_section_header(
                        "PINNED & RECENT",
                        featured.len(),
                        cx,
                    ))
                    .child(self.render_hosts_collection(
                        "PinnedRecent",
                        &featured,
                        layout,
                        columns,
                        canvas_width,
                        now_ms,
                        cx,
                    )),
            );
        }

        if filtered.is_empty() {
            content = content.child(
                column()
                    .w_full()
                    .items_center()
                    .py(SPACE_LG * 2.0)
                    .gap(SPACE_SM)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("No matching hosts"),
                    )
                    .child(div().text_color(theme.secondary_foreground).child(
                        "Adjust your search query or clear the active folder and tag filters.",
                    ))
                    .when(has_active_filter, |empty| {
                        empty.child(
                            div().pt(SPACE_XS).child(
                                ActionButton::compact(
                                    "ClearEmptyHostsFilter",
                                    "Clear Filters",
                                    Some(IconName::X),
                                    ButtonVariant::Secondary,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.clear_hosts_page_filters(window, cx);
                                    },
                                )),
                            ),
                        )
                    }),
            );
        } else if show_folder_groups {
            content = content.child(self.render_grouped_hosts_sections(
                &filtered,
                layout,
                columns,
                canvas_width,
                now_ms,
                cx,
            ));
        } else {
            let heading = match self.hosts_page_folder_filter {
                FolderFilter::All
                    if trimmed_query.is_empty() && self.hosts_page_tag_filter.is_none() =>
                {
                    "ALL HOSTS".to_owned()
                }
                FolderFilter::All => "MATCHING HOSTS".to_owned(),
                FolderFilter::Ungrouped => "UNGROUPED".to_owned(),
                FolderFilter::Folder(folder_id) => {
                    folder_path_names(Some(folder_id), &self.vault.folders)
                        .join(" / ")
                        .to_uppercase()
                }
            };
            content = content.child(
                column()
                    .w_full()
                    .min_w_0()
                    .gap(SPACE_SM)
                    .child(dashboard_section_header(&heading, filtered.len(), cx))
                    .child(self.render_hosts_collection(
                        "AllHosts",
                        &filtered,
                        layout,
                        columns,
                        canvas_width,
                        now_ms,
                        cx,
                    )),
            );
        }

        content.into_any_element()
    }

    fn hosts_page_filter_bar(
        &self,
        has_active_filter: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let ungrouped_count = self
            .vault
            .hosts
            .iter()
            .filter(|entry| entry.value.folder.is_none())
            .count();

        let mut bar = column().w_full().min_w_0().gap(SPACE_SM);

        if !self.vault.folders.is_empty() {
            let mut folder_pills = row()
                .id("HostsPageFolderPills")
                .w_full()
                .flex_wrap()
                .gap(SPACE_XS)
                .child(self.filter_pill(
                    ("FolderPill", 0usize),
                    format!("All ({})", self.vault.hosts.len()),
                    None,
                    self.hosts_page_folder_filter == FolderFilter::All,
                    FolderFilter::All,
                    cx,
                ));

            for folder in &self.vault.folders {
                let id = folder.id;
                let count = self
                    .vault
                    .hosts
                    .iter()
                    .filter(|entry| {
                        folder_is_or_descendant(entry.value.folder, id, &self.vault.folders)
                    })
                    .count();
                let label = folder_path_names(Some(id), &self.vault.folders).join(" / ");
                let owner = cx.entity().downgrade();
                let owner_settings = owner.clone();
                folder_pills = folder_pills.child(
                    self.filter_pill(
                        ("FolderPill", id as usize + 1),
                        format!("{label} ({count})"),
                        Some(IconName::Folder),
                        self.hosts_page_folder_filter == FolderFilter::Folder(id),
                        FolderFilter::Folder(id),
                        cx,
                    )
                    .context_menu(move |menu, _, _| {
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
                    }),
                );
            }

            if ungrouped_count > 0 {
                folder_pills = folder_pills.child(self.filter_pill(
                    ("FolderPillUngrouped", 0usize),
                    format!("Ungrouped ({ungrouped_count})"),
                    None,
                    self.hosts_page_folder_filter == FolderFilter::Ungrouped,
                    FolderFilter::Ungrouped,
                    cx,
                ));
            }

            if has_active_filter {
                folder_pills = folder_pills.child(
                    ActionButton::compact(
                        "HostsPageClearFilters",
                        "Clear",
                        Some(IconName::X),
                        ButtonVariant::Ghost,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_hosts_page_filters(window, cx);
                    })),
                );
            }
            bar = bar.child(folder_pills);
        }

        if !self.vault.tags.is_empty() {
            let hover_bg = theme.popover;
            let tag_row = row()
                .id("HostsPageTagChips")
                .w_full()
                .flex_wrap()
                .gap(SPACE_XS)
                .children(self.vault.tags.iter().map(|saved_tag| {
                    let tag_id = saved_tag.id;
                    let active = self.hosts_page_tag_filter == Some(tag_id);
                    row()
                        .id(("HostsTagChip", tag_id as usize))
                        .h(px(26.0))
                        .px(SPACE_SM)
                        .gap(SPACE_XS)
                        .rounded_full()
                        .border(HAIRLINE)
                        .border_color(if active { theme.ring } else { theme.border })
                        .bg(if active {
                            theme.primary.opacity(0.14)
                        } else {
                            theme.group_box
                        })
                        .text_size(px(11.0))
                        .text_color(if active {
                            theme.primary
                        } else {
                            theme.secondary_foreground
                        })
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_hosts_page_tag_filter(tag_id, cx);
                        }))
                        .child(
                            icon(
                                IconName::Tag,
                                if active {
                                    theme.primary
                                } else {
                                    theme.muted_foreground
                                },
                            )
                            .size(px(12.0)),
                        )
                        .child(saved_tag.value.clone())
                }));
            bar = bar.child(tag_row);
        }

        bar
    }

    fn filter_pill(
        &self,
        id: (&'static str, usize),
        label: String,
        glyph: Option<IconName>,
        active: bool,
        target: FolderFilter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let hover_bg = theme.popover;
        let focus = theme.ring;
        row()
            .id(id)
            .h(CONTROL_SM_HEIGHT)
            .px(SPACE_SM)
            .gap(SPACE_XS)
            .rounded(CONTROL_RADIUS)
            .border(HAIRLINE)
            .border_color(if active { theme.ring } else { theme.border })
            .bg(if active {
                theme.popover
            } else {
                theme.group_box
            })
            .text_size(CONTROL_SM_FONT_SIZE)
            .text_color(if active {
                theme.foreground
            } else {
                theme.secondary_foreground
            })
            .when(active, |pill| pill.font_weight(FontWeight::MEDIUM))
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .focus_visible(move |style| style.border(FOCUS_RING_WIDTH).border_color(focus))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_hosts_page_folder_filter(target, cx);
            }))
            .children(glyph.map(|name| {
                icon(
                    name,
                    if active {
                        theme.primary
                    } else {
                        theme.muted_foreground
                    },
                )
                .size(px(13.0))
            }))
            .child(label)
    }

    fn render_grouped_hosts_sections(
        &self,
        hosts: &[&Saved<HostRecord>],
        layout: HostsPageLayout,
        columns: usize,
        canvas_width: f32,
        now_ms: i64,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let mut by_folder: HashMap<Option<RecordId>, Vec<&Saved<HostRecord>>> = HashMap::new();
        for saved in hosts {
            by_folder
                .entry(saved.value.folder)
                .or_default()
                .push(*saved);
        }

        struct FolderHostGroup<'a> {
            id: Option<RecordId>,
            title: String,
            hosts: Vec<&'a Saved<HostRecord>>,
        }
        let mut ordered_groups = Vec::new();
        for folder in &self.vault.folders {
            if let Some(entries) = by_folder.remove(&Some(folder.id)) {
                let path = folder_path_names(Some(folder.id), &self.vault.folders).join(" / ");
                ordered_groups.push(FolderHostGroup {
                    id: Some(folder.id),
                    title: path,
                    hosts: entries,
                });
            }
        }
        ordered_groups.sort_by_key(|group| group.title.to_lowercase());
        if let Some(ungrouped) = by_folder.remove(&None) {
            ordered_groups.push(FolderHostGroup {
                id: None,
                title: "Ungrouped".to_owned(),
                hosts: ungrouped,
            });
        }

        let mut container = column().w_full().min_w_0().gap(SPACE_MD);
        for FolderHostGroup {
            id: folder_id,
            title,
            hosts: group_hosts,
        } in ordered_groups
        {
            let expanded = match folder_id {
                Some(id) => !self.collapsed_folders.contains(&id),
                None => !self.ungrouped_collapsed,
            };
            let glyph = if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            let hover_bg = theme.popover;
            let owner = cx.entity().downgrade();
            let header = row()
                .id((
                    "DashboardFolderGroup",
                    folder_id.unwrap_or_default() as usize,
                ))
                .h(CONTROL_SM_HEIGHT)
                .px(SPACE_SM)
                .gap(SPACE_XS)
                .rounded(RADIUS_SM)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| match folder_id {
                    Some(id) => this.toggle_folder(id, cx),
                    None => this.toggle_ungrouped(cx),
                }))
                .context_menu(move |menu, _, _| match folder_id {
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
                })
                .child(icon(glyph, theme.secondary_foreground))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground)
                        .child(group_hosts.len().to_string()),
                );

            let mut section = column().w_full().min_w_0().gap(SPACE_SM).child(header);
            if expanded {
                let prefix = match folder_id {
                    Some(_) => "FolderGroup",
                    None => "UngroupedGroup",
                };
                section = section.child(self.render_hosts_collection(
                    prefix,
                    &group_hosts,
                    layout,
                    columns,
                    canvas_width,
                    now_ms,
                    cx,
                ));
            }
            container = container.child(section);
        }
        container
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hosts_collection(
        &self,
        scope: &'static str,
        hosts: &[&Saved<HostRecord>],
        layout: HostsPageLayout,
        columns: usize,
        canvas_width: f32,
        now_ms: i64,
        cx: &Context<Self>,
    ) -> AnyElement {
        match layout {
            HostsPageLayout::Grid => self
                .render_hosts_grid(scope, hosts, columns, now_ms, cx)
                .into_any_element(),
            HostsPageLayout::List => self
                .render_hosts_list(scope, hosts, canvas_width, now_ms, cx)
                .into_any_element(),
        }
    }

    fn render_hosts_grid(
        &self,
        scope: &'static str,
        hosts: &[&Saved<HostRecord>],
        columns: usize,
        now_ms: i64,
        cx: &Context<Self>,
    ) -> Div {
        let columns = columns.max(1);
        let mut grid = column().w_full().min_w_0().gap(px(HOSTS_GRID_GAP));
        for chunk in hosts.chunks(columns) {
            let mut row_el = row()
                .w_full()
                .min_w_0()
                .items_stretch()
                .gap(px(HOSTS_GRID_GAP));
            for saved in chunk {
                row_el = row_el.child(self.render_host_card(scope, saved, now_ms, cx));
            }
            for _ in chunk.len()..columns {
                row_el = row_el.child(div().flex_1().min_w(px(HOSTS_GRID_MIN_CARD_WIDTH)));
            }
            grid = grid.child(row_el);
        }
        grid
    }

    fn render_host_card(
        &self,
        scope: &'static str,
        saved: &Saved<HostRecord>,
        now_ms: i64,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let id = saved.id;
        let record = &saved.value;
        let effective = self.vault.effective_host(id);
        let host = effective.as_ref().map_or(&record.host, |e| &e.host);
        let selected = self.hosts_page_selection == Some(id);
        let pinned = record.pinned;
        let accent = host.overrides.accent_color;
        let endpoint = host.endpoint();
        let endpoint_tooltip = SharedString::from(endpoint.clone());
        let jump_badge = effective
            .as_ref()
            .and_then(|e| e.jump_host_id.as_deref())
            .and_then(|jid| jid.parse::<RecordId>().ok())
            .and_then(|jid| self.vault.hosts.iter().find(|h| h.id == jid))
            .map(|h| format!("via {}", h.value.host.alias))
            .or_else(|| host.proxy_jump.first().map(|spec| format!("via {spec}")));
        let folder_label = record.folder.map(|f| {
            folder_path_names(Some(f), &self.vault.folders)
                .last()
                .cloned()
                .unwrap_or_default()
        });
        let relative_time = format_relative_time(record.last_connected_at_ms, now_ms);
        let auth_label = auth_badge_label(host.auth);
        let group_name = SharedString::from(format!("HostCard-{scope}-{id}"));
        let group_for_hover = group_name.clone();
        let hover_bg = theme.popover;
        let hover_border = theme.ring.opacity(0.65);

        let card_body = column()
            .flex_1()
            .min_w_0()
            .p(SPACE_MD)
            .gap(SPACE_SM)
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .gap(SPACE_XS)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_MD_FONT_SIZE)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(host.alias.clone()),
                    )
                    .when(pinned, |hdr| {
                        hdr.child(icon(IconName::Pin, theme.primary).size(px(13.0)))
                    })
                    .child(
                        row()
                            .flex_shrink_0()
                            .gap(px(2.0))
                            .when(!selected, |actions| {
                                actions
                                    .opacity(0.0)
                                    .group_hover(group_for_hover, |s| s.opacity(1.0))
                            })
                            .child(
                                icon_button(
                                    SharedString::from(format!("CardConnect-{scope}-{id}")),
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
                                    SharedString::from(format!("CardPin-{scope}-{id}")),
                                    if pinned {
                                        IconName::PinOff
                                    } else {
                                        IconName::Pin
                                    },
                                    if pinned {
                                        theme.primary
                                    } else {
                                        theme.secondary_foreground
                                    },
                                    cx,
                                )
                                .tooltip(move |window, cx| {
                                    Tooltip::new(if pinned { "Unpin host" } else { "Pin host" })
                                        .build(window, cx)
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_host_pinned(id, cx);
                                    },
                                )),
                            )
                            .child(
                                icon_button(
                                    SharedString::from(format!("CardEdit-{scope}-{id}")),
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
                            ),
                    ),
            )
            .child(
                mono(cx)
                    .id(SharedString::from(format!("CardEndpoint-{scope}-{id}")))
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(CONTROL_SM_FONT_SIZE)
                    .text_color(theme.secondary_foreground)
                    .tooltip(move |window, cx| {
                        Tooltip::new(endpoint_tooltip.clone()).build(window, cx)
                    })
                    .child(endpoint),
            )
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .pt(px(2.0))
                    .gap(SPACE_XS)
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(SPACE_XS)
                            .child(tag(auth_label, cx))
                            .children(jump_badge.map(|jump| tag(jump, cx)))
                            .children(
                                folder_label
                                    .filter(|name| !name.is_empty())
                                    .map(|name| tag(name, cx)),
                            )
                            .children(
                                self.vault
                                    .tag_names(&record.tags)
                                    .take(2)
                                    .map(|label| tag(label.to_owned(), cx)),
                            ),
                    )
                    .children(relative_time.map(|when| {
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child(when)
                    })),
            );

        self.attach_host_context_menu(
            row()
                .id(SharedString::from(format!("HostCard-{scope}-{id}")))
                .group(group_name)
                .flex_1()
                .min_w(px(HOSTS_GRID_MIN_CARD_WIDTH))
                .items_stretch()
                .overflow_hidden()
                .rounded(RADIUS_MD)
                .border(HAIRLINE)
                .border_color(if selected { theme.ring } else { theme.border })
                .bg(if selected {
                    theme.popover
                } else {
                    theme.group_box
                })
                .cursor_pointer()
                .hover(move |style| style.bg(hover_bg).border_color(hover_border))
                .when_some(accent, |card, hex| {
                    card.child(div().w(px(3.0)).flex_shrink_0().bg(rgb(hex)))
                })
                .child(card_body)
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        this.connect_saved_host(id, window, cx);
                    } else {
                        this.select_hosts_page_host(id, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.select_hosts_page_host(id, window, cx);
                    }),
                ),
            id,
            pinned,
            cx,
        )
    }

    fn render_hosts_list(
        &self,
        scope: &'static str,
        hosts: &[&Saved<HostRecord>],
        canvas_width: f32,
        now_ms: i64,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let show_folder_col = canvas_width >= 760.0;
        let show_recent_col = canvas_width >= 660.0;

        column()
            .w_full()
            .min_w_0()
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .overflow_hidden()
            .child(
                row()
                    .h(px(32.0))
                    .w_full()
                    .px(SPACE_MD)
                    .gap(SPACE_MD)
                    .bg(theme.sidebar)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().min_w(px(140.0)).child("HOST"))
                    .child(div().flex_1().min_w(px(160.0)).child("ADDRESS"))
                    .when(show_folder_col, |hdr| {
                        hdr.child(div().w(px(120.0)).child("FOLDER"))
                    })
                    .child(div().w(px(78.0)).child("AUTH"))
                    .when(show_recent_col, |hdr| {
                        hdr.child(div().w(px(96.0)).text_right().child("LAST CONNECTED"))
                    })
                    .child(div().w(px(92.0))),
            )
            .children(hosts.iter().enumerate().map(|(index, saved)| {
                self.render_host_list_row(
                    scope,
                    index,
                    saved,
                    show_folder_col,
                    show_recent_col,
                    now_ms,
                    cx,
                )
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_host_list_row(
        &self,
        scope: &'static str,
        index: usize,
        saved: &Saved<HostRecord>,
        show_folder_col: bool,
        show_recent_col: bool,
        now_ms: i64,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let id = saved.id;
        let record = &saved.value;
        let effective = self.vault.effective_host(id);
        let host = effective.as_ref().map_or(&record.host, |e| &e.host);
        let selected = self.hosts_page_selection == Some(id);
        let pinned = record.pinned;
        let accent = host.overrides.accent_color;
        let endpoint = host.endpoint();
        let jump_badge = effective
            .as_ref()
            .and_then(|e| e.jump_host_id.as_deref())
            .and_then(|jid| jid.parse::<RecordId>().ok())
            .and_then(|jid| self.vault.hosts.iter().find(|h| h.id == jid))
            .map(|h| format!("via {}", h.value.host.alias))
            .or_else(|| host.proxy_jump.first().map(|spec| format!("via {spec}")));
        let folder_name = record
            .folder
            .map(|f| folder_path_names(Some(f), &self.vault.folders).join(" / "))
            .unwrap_or_else(|| "—".to_owned());
        let relative_time =
            format_relative_time(record.last_connected_at_ms, now_ms).unwrap_or_else(|| "—".into());
        let group_name = SharedString::from(format!("HostListRow-{scope}-{id}"));
        let group_for_hover = group_name.clone();
        let hover_bg = theme.popover;

        self.attach_host_context_menu(
            row()
                .id(SharedString::from(format!("HostListRow-{scope}-{id}")))
                .group(group_name)
                .h(px(40.0))
                .w_full()
                .min_w_0()
                .px(SPACE_MD)
                .gap(SPACE_MD)
                .when(index > 0, |r| {
                    r.border_t(HAIRLINE).border_color(theme.border)
                })
                .when(selected, |r| r.bg(theme.popover))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        this.connect_saved_host(id, window, cx);
                    } else {
                        this.select_hosts_page_host(id, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.select_hosts_page_host(id, window, cx);
                    }),
                )
                .child(
                    row()
                        .flex_1()
                        .min_w(px(140.0))
                        .gap(SPACE_SM)
                        .overflow_hidden()
                        .child(dot(accent
                            .map(|hex| rgb(hex).into())
                            .unwrap_or(theme.primary)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(host.alias.clone()),
                        )
                        .when(pinned, |cell| {
                            cell.child(icon(IconName::Pin, theme.primary).size(px(12.0)))
                        })
                        .children(jump_badge.map(|jump| tag(jump, cx))),
                )
                .child(
                    mono(cx)
                        .flex_1()
                        .min_w(px(160.0))
                        .truncate()
                        .text_size(CONTROL_SM_FONT_SIZE)
                        .text_color(theme.secondary_foreground)
                        .child(endpoint),
                )
                .when(show_folder_col, |r| {
                    r.child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.secondary_foreground)
                            .child(folder_name),
                    )
                })
                .child(
                    row()
                        .w(px(78.0))
                        .flex_shrink_0()
                        .child(tag(auth_badge_label(host.auth), cx)),
                )
                .when(show_recent_col, |r| {
                    r.child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.muted_foreground)
                            .child(relative_time),
                    )
                })
                .child(
                    row()
                        .w(px(92.0))
                        .flex_shrink_0()
                        .justify_end()
                        .gap(px(2.0))
                        .when(!selected, |actions| {
                            actions
                                .opacity(0.0)
                                .group_hover(group_for_hover, |s| s.opacity(1.0))
                        })
                        .child(
                            icon_button(
                                SharedString::from(format!("ListConnect-{scope}-{id}")),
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
                                SharedString::from(format!("ListPin-{scope}-{id}")),
                                if pinned {
                                    IconName::PinOff
                                } else {
                                    IconName::Pin
                                },
                                if pinned {
                                    theme.primary
                                } else {
                                    theme.secondary_foreground
                                },
                                cx,
                            )
                            .tooltip(move |window, cx| {
                                Tooltip::new(if pinned { "Unpin host" } else { "Pin host" })
                                    .build(window, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_host_pinned(id, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button(
                                SharedString::from(format!("ListEdit-{scope}-{id}")),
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
                        ),
                ),
            id,
            pinned,
            cx,
        )
    }

    fn attach_host_context_menu(
        &self,
        element: Stateful<Div>,
        id: RecordId,
        pinned: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let owner = cx.entity().downgrade();
        element.context_menu(move |menu, _, _| {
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
                        workspace.connect_host_in_split_from_dashboard(id, window, cx);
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
                        let command = host.value.host.ssh_command(cfg!(target_os = "windows"));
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
        })
    }

    fn hosts_page_keychain_body(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let query = self
            .hosts_page_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();

        let key_hosts: Vec<&Saved<HostRecord>> = self
            .vault
            .hosts
            .iter()
            .filter(|entry| {
                (entry.value.has_secret
                    || !entry.value.host.identity_files.is_empty()
                    || entry.value.host.auth == AuthMethod::Key)
                    && (query.is_empty()
                        || entry.value.host.alias.to_lowercase().contains(&query)
                        || entry.value.host.endpoint().to_lowercase().contains(&query)
                        || entry
                            .value
                            .host
                            .identity_files
                            .iter()
                            .any(|path| path.to_string_lossy().to_lowercase().contains(&query)))
            })
            .collect();

        let known_keys: Vec<&Saved<KnownHostKey>> = self
            .vault
            .known_keys
            .iter()
            .filter(|entry| {
                query.is_empty()
                    || entry.value.address.to_lowercase().contains(&query)
                    || entry.value.algorithm.to_lowercase().contains(&query)
                    || entry.value.fingerprint.to_lowercase().contains(&query)
            })
            .collect();

        column()
            .w_full()
            .min_w_0()
            .gap(SPACE_LG)
            .child(
                column()
                    .w_full()
                    .min_w_0()
                    .gap(SPACE_SM)
                    .child(dashboard_section_header(
                        "HOST KEYS & SAVED SECRETS",
                        key_hosts.len(),
                        cx,
                    ))
                    .child(if key_hosts.is_empty() {
                        empty_section_box(
                            "No saved SSH key paths or OS keychain secrets match this filter.",
                            cx,
                        )
                    } else {
                        column()
                            .w_full()
                            .rounded(RADIUS_MD)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .overflow_hidden()
                            .children(key_hosts.into_iter().enumerate().map(|(index, saved)| {
                                self.dashboard_keychain_host_row(index, saved, cx)
                            }))
                    }),
            )
            .child(
                column()
                    .w_full()
                    .min_w_0()
                    .gap(SPACE_SM)
                    .child(dashboard_section_header(
                        "TRUSTED HOST KEYS (KNOWN HOSTS)",
                        known_keys.len(),
                        cx,
                    ))
                    .child(if known_keys.is_empty() {
                        empty_section_box("No trusted host keys recorded yet.", cx)
                    } else {
                        column()
                            .w_full()
                            .rounded(RADIUS_MD)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .overflow_hidden()
                            .children(known_keys.into_iter().enumerate().map(|(index, saved)| {
                                self.dashboard_known_key_row(index, saved, cx)
                            }))
                    }),
            )
            .into_any_element()
    }

    fn dashboard_keychain_host_row(
        &self,
        index: usize,
        saved: &Saved<HostRecord>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let id = saved.id;
        let host = &saved.value.host;
        let has_secret = saved.value.has_secret;
        let key = ManagementRow::Credential(id);
        let selected = self.management_selection == Some(key);
        let confirming = self.confirm_record == Some(RecordAction::ClearSecret(id));
        let full_paths = host
            .identity_files
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let summary = if full_paths.is_empty() {
            match host.auth {
                AuthMethod::Password => "Password stored in OS keychain".to_owned(),
                AuthMethod::Key => "Default ~/.ssh identity".to_owned(),
                AuthMethod::Agent => "SSH agent".to_owned(),
            }
        } else {
            full_paths.clone()
        };
        let paths_to_copy = full_paths.clone();
        let owner = cx.entity().downgrade();
        let hover_bg = theme.popover;

        column()
            .id(("DashboardKeyHost", id as usize))
            .w_full()
            .px(SPACE_MD)
            .py(SPACE_SM)
            .gap(SPACE_XS)
            .when(index > 0, |r| {
                r.border_t(HAIRLINE).border_color(theme.border)
            })
            .when(selected, |r| r.bg(theme.popover))
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_management_row(key, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select_management_row(key, window, cx);
                if event.click_count() >= 2 {
                    this.edit_host_auth(id, window, cx);
                }
            }))
            .child(
                row()
                    .w_full()
                    .gap(SPACE_MD)
                    .child(
                        row()
                            .w(px(200.0))
                            .flex_shrink_0()
                            .gap(SPACE_SM)
                            .overflow_hidden()
                            .child(icon(IconName::KeyRound, theme.primary))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(host.alias.clone()),
                            ),
                    )
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.secondary_foreground)
                            .child(summary),
                    )
                    .child(
                        row()
                            .flex_shrink_0()
                            .gap(SPACE_XS)
                            .child(tag(auth_badge_label(host.auth), cx))
                            .children(has_secret.then(|| tag("OS Keychain", cx)))
                            .child(
                                icon_button(
                                    ("DashboardEditAuth", id as usize),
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
                                        ("DashboardClearSecret", id as usize),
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
                    ),
            )
            .when(confirming, |r| {
                r.child(self.confirm_strip(
                    ("DashboardConfirmClearSecret", id as usize),
                    "Clear saved secret from OS keychain?",
                    "Clear",
                    RecordAction::ClearSecret(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let paths = paths_to_copy.clone();
                menu.item(
                    menu_item("Edit Auth", &owner, move |workspace, window, cx| {
                        workspace.edit_host_auth(id, window, cx);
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

    fn dashboard_known_key_row(
        &self,
        index: usize,
        saved: &Saved<KnownHostKey>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let id = saved.id;
        let key = &saved.value;
        let row_key = ManagementRow::KnownKey(id);
        let selected = self.management_selection == Some(row_key);
        let confirming = self.confirm_record == Some(RecordAction::RevokeKnownKey(id));
        let endpoint = format!("{}:{}", key.address, key.port);
        let fp_copy = key.fingerprint.clone();
        let fp_menu = key.fingerprint.clone();
        let owner = cx.entity().downgrade();
        let hover_bg = theme.popover;

        column()
            .id(("DashboardKnownKey", id as usize))
            .w_full()
            .px(SPACE_MD)
            .py(SPACE_SM)
            .gap(SPACE_XS)
            .when(index > 0, |r| {
                r.border_t(HAIRLINE).border_color(theme.border)
            })
            .when(selected, |r| r.bg(theme.popover))
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_management_row(row_key, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_management_row(row_key, window, cx);
            }))
            .child(
                row()
                    .w_full()
                    .gap(SPACE_MD)
                    .child(
                        row()
                            .w(px(200.0))
                            .flex_shrink_0()
                            .gap(SPACE_SM)
                            .overflow_hidden()
                            .child(icon(IconName::Shield, theme.success))
                            .child(
                                mono(cx)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.foreground)
                                    .child(endpoint),
                            ),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.muted_foreground)
                            .child(key.algorithm.clone()),
                    )
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.secondary_foreground)
                            .child(key.fingerprint.clone()),
                    )
                    .child(
                        row()
                            .flex_shrink_0()
                            .gap(px(2.0))
                            .child(
                                icon_button(
                                    ("DashboardCopyFp", id as usize),
                                    IconName::Copy,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Copy fingerprint").build(window, cx)
                                })
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            fp_copy.clone(),
                                        ));
                                    },
                                )),
                            )
                            .child(
                                icon_button(
                                    ("DashboardRevokeKey", id as usize),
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
                    ),
            )
            .when(confirming, |r| {
                r.child(self.confirm_strip(
                    ("DashboardConfirmRevokeKey", id as usize),
                    "Revoke trusted host key?",
                    "Revoke",
                    RecordAction::RevokeKnownKey(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let fp = fp_menu.clone();
                menu.item(
                    menu_item("Copy Fingerprint", &owner, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(fp.clone()));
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

    fn hosts_page_snippets_body(&self, columns: usize, cx: &Context<Self>) -> AnyElement {
        let query = self
            .hosts_page_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let snippets: Vec<&Saved<Snippet>> = self
            .vault
            .snippets
            .iter()
            .filter(|saved| {
                let s = &saved.value;
                query.is_empty()
                    || s.name.to_lowercase().contains(&query)
                    || s.command.to_lowercase().contains(&query)
                    || s.description.to_lowercase().contains(&query)
                    || s.tags.iter().any(|t| t.to_lowercase().contains(&query))
            })
            .collect();

        let mode_bar = row()
            .w_full()
            .justify_between()
            .gap(SPACE_SM)
            .child(dashboard_section_header(
                "SAVED SNIPPETS",
                snippets.len(),
                cx,
            ))
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(
                        ActionButton::compact(
                            "DashboardSnippetMode",
                            if self.run_snippets {
                                "Execute on Click"
                            } else {
                                "Paste Only"
                            },
                            Some(if self.run_snippets {
                                IconName::Play
                            } else {
                                IconName::Send
                            }),
                            if self.run_snippets {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Secondary
                            },
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_snippets = !this.run_snippets;
                            cx.notify();
                        })),
                    )
                    .child(
                        ActionButton::compact(
                            "DashboardSnippetBroadcast",
                            if self.broadcast_snippets {
                                "All Panes"
                            } else {
                                "Active Pane"
                            },
                            Some(IconName::Columns2),
                            if self.broadcast_snippets {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Secondary
                            },
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.broadcast_snippets = !this.broadcast_snippets;
                            cx.notify();
                        })),
                    ),
            );

        let body = if snippets.is_empty() {
            empty_section_box(
                "No saved snippets yet. Create one with “New Snippet” to run or paste commands into any session.",
                cx,
            )
        } else {
            let cols = columns.clamp(1, 3);
            let mut grid = column().w_full().min_w_0().gap(px(HOSTS_GRID_GAP));
            for chunk in snippets.chunks(cols) {
                let mut row_el = row()
                    .w_full()
                    .min_w_0()
                    .items_stretch()
                    .gap(px(HOSTS_GRID_GAP));
                for saved in chunk {
                    row_el = row_el.child(self.dashboard_snippet_card(saved, cx));
                }
                for _ in chunk.len()..cols {
                    row_el = row_el.child(div().flex_1().min_w(px(HOSTS_GRID_MIN_CARD_WIDTH)));
                }
                grid = grid.child(row_el);
            }
            grid
        };

        column()
            .w_full()
            .min_w_0()
            .gap(SPACE_MD)
            .child(mode_bar)
            .child(body)
            .into_any_element()
    }

    fn dashboard_snippet_card(&self, saved: &Saved<Snippet>, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let id = saved.id;
        let snippet = &saved.value;
        let key = ManagementRow::Snippet(id);
        let selected = self.management_selection == Some(key);
        let confirming = self.confirm_record == Some(RecordAction::DeleteSnippet(id));
        let original_edit = saved.clone();
        let original_menu = saved.clone();
        let cmd_copy = snippet.command.clone();
        let preview_lines: String = snippet
            .command
            .lines()
            .take(2)
            .collect::<Vec<_>>()
            .join("\n");
        let owner = cx.entity().downgrade();
        let hover_bg = theme.popover;

        column()
            .id(("DashboardSnippetCard", id as usize))
            .flex_1()
            .min_w(px(HOSTS_GRID_MIN_CARD_WIDTH))
            .p(SPACE_MD)
            .gap(SPACE_SM)
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(if selected { theme.ring } else { theme.border })
            .bg(if selected {
                theme.popover
            } else {
                theme.group_box
            })
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_management_row(key, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select_management_row(key, window, cx);
                if event.click_count() >= 2 {
                    this.insert_snippet(id, window, cx);
                }
            }))
            .child(
                row()
                    .w_full()
                    .gap(SPACE_XS)
                    .child(icon(IconName::CodeXml, theme.primary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_MD_FONT_SIZE)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(snippet.name.clone()),
                    )
                    .child(
                        icon_button(
                            ("DashboardRunSnippet", id as usize),
                            if self.run_snippets {
                                IconName::Play
                            } else {
                                IconName::Send
                            },
                            theme.primary,
                            cx,
                        )
                        .tooltip({
                            let run = self.run_snippets;
                            move |window, cx| {
                                Tooltip::new(if run {
                                    "Run in active session"
                                } else {
                                    "Paste into active session"
                                })
                                .build(window, cx)
                            }
                        })
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.insert_snippet(id, window, cx);
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            ("DashboardCopySnippet", id as usize),
                            IconName::Copy,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Copy command").build(window, cx))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd_copy.clone()));
                        })),
                    )
                    .child(
                        icon_button(
                            ("DashboardEditSnippet", id as usize),
                            IconName::Pencil,
                            theme.secondary_foreground,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Edit snippet").build(window, cx))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_snippet_editor(Some(original_edit.clone()), window, cx);
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            ("DashboardDeleteSnippet", id as usize),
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
                    .w_full()
                    .p(SPACE_SM)
                    .rounded(RADIUS_SM)
                    .bg(theme.background)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .text_size(CONTROL_SM_FONT_SIZE)
                    .text_color(theme.secondary_foreground)
                    .overflow_hidden()
                    .child(preview_lines),
            )
            .when(!snippet.description.is_empty(), |card| {
                card.child(
                    div()
                        .text_size(CONTROL_SM_FONT_SIZE)
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(snippet.description.clone()),
                )
            })
            .when(!snippet.tags.is_empty(), |card| {
                card.child(
                    row()
                        .gap(SPACE_XS)
                        .flex_wrap()
                        .children(snippet.tags.iter().map(|t| tag(t.clone(), cx))),
                )
            })
            .when(confirming, |card| {
                card.child(self.confirm_strip(
                    ("DashboardConfirmDeleteSnippet", id as usize),
                    "Delete snippet?",
                    "Delete",
                    RecordAction::DeleteSnippet(id),
                    cx,
                ))
            })
            .context_menu(move |menu, _, _| {
                let original = original_menu.clone();
                menu.item(
                    menu_item(
                        "Execute in Active Pane",
                        &owner,
                        move |workspace, window, cx| {
                            workspace.insert_snippet_with(id, true, false, window, cx);
                        },
                    )
                    .icon(IconName::Play),
                )
                .item(
                    menu_item(
                        "Paste Without Running",
                        &owner,
                        move |workspace, window, cx| {
                            workspace.insert_snippet_with(id, false, false, window, cx);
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
                        workspace.open_snippet_editor(Some(original.clone()), window, cx);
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

    fn hosts_page_forwards_body(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let query = self
            .hosts_page_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let active_tab = self.active_ssh_tab();
        let pane = active_tab.and_then(|tab| tab.forwarding_pane());
        let active_connected = pane.is_some();
        let session_host = pane.and_then(|p| match p.target {
            crate::ui::workspace_main::TabTarget::Saved(id) => Some(id),
            crate::ui::workspace_main::TabTarget::AdHoc(_) => None,
        });
        let session_label = pane
            .and_then(|p| self.host_for_target(&p.target))
            .map(|h| h.alias.clone());

        let forwards: Vec<&Saved<ForwardRule>> = self
            .vault
            .forwards
            .iter()
            .filter(|saved| {
                let rule = &saved.value;
                let host_alias = rule
                    .host
                    .and_then(|hid| self.saved_host(hid))
                    .map(|h| h.value.host.alias.as_str())
                    .unwrap_or("any session");
                query.is_empty()
                    || rule.name.to_lowercase().contains(&query)
                    || rule.bind_ip.to_string().contains(&query)
                    || rule.bind_port.to_string().contains(&query)
                    || host_alias.to_lowercase().contains(&query)
                    || rule
                        .destination
                        .as_ref()
                        .is_some_and(|d| d.host.to_lowercase().contains(&query))
            })
            .collect();

        column()
            .w_full()
            .min_w_0()
            .gap(SPACE_MD)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .gap(SPACE_SM)
                    .child(dashboard_section_header(
                        "PORT FORWARDS (-L / -R / -D)",
                        forwards.len(),
                        cx,
                    ))
                    .child(
                        row()
                            .gap(SPACE_XS)
                            .child(dot(if active_connected {
                                theme.success
                            } else {
                                theme.muted_foreground
                            }))
                            .child(
                                div()
                                    .text_size(CONTROL_SM_FONT_SIZE)
                                    .text_color(theme.secondary_foreground)
                                    .child(match (active_connected, session_label) {
                                        (true, Some(alias)) => format!("Active session: {alias}"),
                                        _ => "Connect to an SSH session to start tunnels".into(),
                                    }),
                            ),
                    ),
            )
            .child(if forwards.is_empty() {
                empty_section_box(
                    "No port-forward rules configured yet. Use “New Forward” to add local, remote, or SOCKS5 rules.",
                    cx,
                )
            } else {
                column()
                    .w_full()
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .overflow_hidden()
                    .children(forwards.into_iter().enumerate().map(|(index, saved)| {
                        self.dashboard_forward_row(
                            index,
                            saved,
                            active_tab,
                            active_connected,
                            session_host,
                            cx,
                        )
                    }))
            })
            .into_any_element()
    }

    fn dashboard_forward_row(
        &self,
        index: usize,
        saved: &Saved<ForwardRule>,
        active_tab: Option<&crate::ui::workspace_main::SessionTab>,
        active_connected: bool,
        session_host: Option<RecordId>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let id = saved.id;
        let rule = &saved.value;
        let key = ManagementRow::Forward(id);
        let selected = self.management_selection == Some(key);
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
        let saved_edit = saved.clone();
        let saved_menu = saved.clone();
        let owner = cx.entity().downgrade();
        let hover_bg = theme.popover;

        column()
            .id(("DashboardForwardRow", id as usize))
            .w_full()
            .px(SPACE_MD)
            .py(SPACE_SM)
            .gap(SPACE_XS)
            .when(index > 0, |r| {
                r.border_t(HAIRLINE).border_color(theme.border)
            })
            .when(selected, |r| r.bg(theme.popover))
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_management_row(key, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select_management_row(key, window, cx);
                if event.click_count() >= 2 {
                    this.toggle_forward(id, window, cx);
                }
            }))
            .child(
                row()
                    .w_full()
                    .gap(SPACE_MD)
                    .child(
                        row()
                            .w(px(200.0))
                            .flex_shrink_0()
                            .gap(SPACE_SM)
                            .overflow_hidden()
                            .child(dot(status_color))
                            .child(tag(kind_short, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(rule.name.clone()),
                            ),
                    )
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.secondary_foreground)
                            .child(summary),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.muted_foreground)
                            .child(scope),
                    )
                    .child(
                        row()
                            .flex_shrink_0()
                            .gap(SPACE_XS)
                            .child(if running {
                                ActionButton::compact(
                                    ("DashboardStopForward", id as usize),
                                    "Stop",
                                    Some(IconName::Square),
                                    ButtonVariant::Secondary,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.stop_tunnel(id, cx);
                                    },
                                ))
                            } else if can_start {
                                ActionButton::compact(
                                    ("DashboardStartForward", id as usize),
                                    "Start",
                                    Some(IconName::Play),
                                    ButtonVariant::Primary,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.start_tunnel(id, cx);
                                    },
                                ))
                            } else {
                                ActionButton::compact(
                                    ("DashboardStartForwardDisabled", id as usize),
                                    "Start",
                                    Some(IconName::Play),
                                    ButtonVariant::Disabled,
                                    cx,
                                )
                            })
                            .child(
                                icon_button(
                                    ("DashboardEditForward", id as usize),
                                    IconName::Pencil,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Edit forward rule").build(window, cx)
                                })
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_forward_editor(
                                            Some(saved_edit.clone()),
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                icon_button(
                                    ("DashboardDeleteForward", id as usize),
                                    IconName::Trash,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Delete forward rule").build(window, cx)
                                })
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
                    ),
            )
            .children(match live {
                Some(TunnelState::Failed(error)) => {
                    Some(div().text_color(theme.danger).child(error.clone()))
                }
                _ => None,
            })
            .when(confirming, |r| {
                r.child(self.confirm_strip(
                    ("DashboardConfirmDeleteForward", id as usize),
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
                        if let Some(addr) = &address {
                            cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                        }
                    })
                    .icon(IconName::Copy)
                    .disabled(local_address.is_none()),
                )
                .item(
                    menu_item("Edit Rule", &owner, move |workspace, window, cx| {
                        workspace.open_forward_editor(Some(original.clone()), window, cx);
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
}

fn dashboard_section_header(title: &str, count: usize, cx: &App) -> Div {
    row()
        .gap(SPACE_SM)
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().secondary_foreground)
                .child(title.to_owned()),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(cx.theme().muted_foreground)
                .child(count.to_string()),
        )
}

fn empty_section_box(message: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w_full()
        .p(SPACE_LG)
        .rounded(RADIUS_MD)
        .border(HAIRLINE)
        .border_color(theme.border)
        .bg(theme.group_box)
        .text_color(theme.secondary_foreground)
        .child(message)
}

fn auth_badge_label(auth: AuthMethod) -> &'static str {
    match auth {
        AuthMethod::Agent => "Agent",
        AuthMethod::Key => "SSH Key",
        AuthMethod::Password => "Password",
    }
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
