use std::collections::{HashMap, HashSet};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::host::{Folder, HostRecord, RecordId, Saved};
use rsterm::storage::vault::VaultSnapshot;

use crate::app::{AddHost, HOST_SIDEBAR_CONTEXT, ImportSshConfig};
use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::workspace_main::management::SidebarView;
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{ActionButton, HostRow, HostRowState},
    icon, row,
};

pub(super) struct HostSidebar;

impl HostSidebar {
    pub fn hosts(
        vault: &VaultSnapshot,
        selected: Option<RecordId>,
        collapsed: &HashSet<RecordId>,
        filter: &Entity<InputState>,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let query = filter.read(cx).value().trim().to_lowercase();
        let tree = HostTree::new(vault, collapsed, &query, selected);
        let mut groups = tree.groups(None, cx);
        if let Some(hosts) = tree.hosts.get(&None) {
            groups.push(tree.group(None, "Ungrouped", hosts, Vec::new(), cx));
        }
        let no_matches = groups.is_empty() && !query.is_empty() && !vault.hosts.is_empty();
        column()
            .id("HostsView")
            .key_context(HOST_SIDEBAR_CONTEXT)
            .flex_1()
            .min_h_0()
            .child(
                column()
                    .pt(SPACE_MD)
                    .pb(SPACE_SM)
                    .px(SPACE_SM)
                    .gap(SPACE_SM)
                    .child(div().text_color(theme.secondary_foreground).child("HOSTS"))
                    .child(Self::toolbar(cx))
                    .child(
                        row()
                            .id("HostFilter")
                            .h(px(30.0))
                            .px(SPACE_SM)
                            .gap(SPACE_SM)
                            .bg(theme.background)
                            .rounded(RADIUS_SM)
                            .border(HAIRLINE)
                            .border_color(theme.border)
                            .child(icon(IconName::Search, theme.secondary_foreground))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(filter)
                                        .appearance(false)
                                        .focus_bordered(false)
                                        .text_size(theme.font_size)
                                        .p_0(),
                                ),
                            ),
                    ),
            )
            .child(
                column()
                    .id("HostTree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(SPACE_SM)
                    .px(SPACE_SM)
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
        focus: &FocusHandle,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("HostSidebar")
            .track_focus(focus)
            .w(px(240.0))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r(HAIRLINE)
            .border_color(theme.border)
            .child(body)
            .child(Self::bottom_nav(active, cx))
    }

    fn toolbar(cx: &App) -> impl IntoElement {
        row()
            .id("HostSidebarToolbar")
            .gap(SPACE_SM)
            .flex_shrink_0()
            .child(
                ActionButton::with_icon("NewHost", "New Host", IconName::Plus, true, cx)
                    .flex_1()
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(AddHost), cx)),
            )
            .child(
                ActionButton::with_icon("ImportSshConfig", "Import", IconName::Download, false, cx)
                    .flex_shrink_0()
                    .tooltip(|window, cx| Tooltip::new("Import ~/.ssh/config").build(window, cx))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ImportSshConfig), cx)
                    }),
            )
    }

    fn bottom_nav(active: SidebarView, cx: &Context<WorkspaceMain>) -> impl IntoElement {
        let theme = cx.theme();
        row()
            .id("BottomNavStrip")
            .h(px(36.0))
            .flex_shrink_0()
            .px(SPACE_XS)
            .gap(SPACE_XS)
            .border_t(HAIRLINE)
            .border_color(theme.border)
            .children(
                [
                    (SidebarView::Hosts, IconName::Server),
                    (SidebarView::Keychain, IconName::KeyRound),
                    (SidebarView::Snippets, IconName::CodeXml),
                    (SidebarView::Forwards, IconName::ArrowRightLeft),
                ]
                .map(|(view, glyph)| {
                    let selected = active == view;
                    let label = view.label();
                    let color = if selected {
                        theme.primary
                    } else {
                        theme.secondary_foreground
                    };
                    row()
                        .id((ElementId::from("SidebarView"), label))
                        .h(px(28.0))
                        .justify_center()
                        .gap(SPACE_XS)
                        .px(SPACE_XS)
                        .rounded(RADIUS_SM)
                        .cursor_pointer()
                        .text_color(color)
                        .when_else(
                            selected,
                            |item| item.flex_1().min_w_0().bg(theme.popover),
                            |item| item.w(px(36.0)).flex_shrink_0(),
                        )
                        .hover(move |style| style.bg(theme.popover))
                        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                        .child(icon(glyph, color))
                        .children(selected.then(|| div().truncate().child(label)))
                        .on_click(cx.listener(move |workspace, _, window, cx| {
                            workspace.switch_sidebar(view, window, cx)
                        }))
                }),
            )
    }
}

struct HostTree<'a> {
    vault: &'a VaultSnapshot,
    collapsed: &'a HashSet<RecordId>,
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
        let expanded = self.filtering || id.is_none_or(|id| !self.collapsed.contains(&id));
        let glyph = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let mut header = row()
            .id("FolderDisclosure")
            .h(px(28.0))
            .gap(SPACE_XS)
            .px(SPACE_XS)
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
        if let Some(id) = id.filter(|_| !self.filtering) {
            header = header
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_folder(id, cx);
                }));
        }
        let group = column()
            .id(("HostGroup", id.unwrap_or_default() as usize))
            .flex_shrink_0()
            .child(header);
        if !expanded {
            return group;
        }
        group
            .children(hosts.iter().map(|saved| {
                let id = saved.id;
                let state = if self.selected == Some(id) {
                    HostRowState::Selected
                } else {
                    HostRowState::Default
                };
                HostRow::element(
                    id,
                    &saved.value.host,
                    self.vault.tag_names(&saved.value.tags).next(),
                    state,
                    true,
                    cx,
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.connect_saved_host(id, window, cx);
                    } else {
                        this.highlight_saved_host(id, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.edit_saved_host(id, window, cx);
                    }),
                )
            }))
            .children((!subfolders.is_empty()).then(|| column().pl(SPACE_SM).children(subfolders)))
    }
}
