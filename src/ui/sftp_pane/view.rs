use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, input::Input, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    navigation::HistoryDirection,
    responsive::{BreadcrumbSegment, SftpToolbarLayout, compact_breadcrumbs},
    transfer::{
        SftpColumn, SftpEntry, SftpKind, TransferDirection, TransferProgress, TransferStatus,
        format_rate, remote_path::display_name,
    },
};

use rsterm::sftp::edit_watch::EditSyncState;

use crate::app::{
    SftpCancelEdit, SftpDelete, SftpEditLocally, SftpNextRow, SftpOpenRow, SftpParent,
    SftpPreviousRow, SftpRename, mouse_history,
};
use crate::theme::metrics::{FOCUS_RING_WIDTH, ICON_BUTTON_SIZE, PANE_HEADER_HEIGHT};
use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column,
    components::{
        ActionButton, ButtonVariant, ContextMenu, ContextMenuExt as _, ControlStyle as _, FileRow,
    },
    disabled_icon_button, icon, icon_button, menu_item, mono, row,
};

use super::{InlineEdit, NameTarget, SftpPane};

impl SftpPane {
    pub(in crate::ui) fn inactive(message: &'static str, cx: &App) -> impl IntoElement {
        Self::frame(cx)
            .child(Self::heading(cx).child(mono(cx).child("/")))
            .child(Self::message(message, cx))
    }

    fn frame(cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        column()
            .id("SftpPane")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.group_box)
    }

    fn heading(cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        row()
            .id("SftpPaneHeader")
            .h(PANE_HEADER_HEIGHT)
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .px(SPACE_MD)
            .gap(SPACE_XS)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .text_color(theme.foreground)
            .child(icon(IconName::Folder, theme.primary))
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.set_show_hidden(!self.show_hidden, cx);
    }

    fn history_button(&self, direction: HistoryDirection, cx: &Context<Self>) -> Stateful<Div> {
        let (id, icon, label) = match direction {
            HistoryDirection::Back => ("SftpBack", IconName::ArrowLeft, "Back"),
            HistoryDirection::Forward => ("SftpForward", IconName::ArrowRight, "Forward"),
        };
        if self.can_navigate_history(direction) {
            Self::tool(id, icon, label, cx).on_click(cx.listener(move |pane, _, window, cx| {
                pane.focus.focus(window, cx);
                pane.navigate_history(direction, cx);
            }))
        } else {
            disabled_icon_button(id, icon, cx)
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        }
    }

    fn toolbar(
        &self,
        layout: SftpToolbarLayout,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let available = self.listing.is_some() && self.online;
        let theme = cx.theme();
        let pane_width = self.pane_width.get();
        let breadcrumb_budget = if pane_width > 0.0 {
            (pane_width
                - layout.toolbar_buttons_width()
                - f32::from(2.0 * (ICON_BUTTON_SIZE + SPACE_XS)))
            .max(96.0)
        } else {
            240.0
        };
        let crumbs = self
            .location()
            .map(|path| compact_breadcrumbs(&path.breadcrumbs(), breadcrumb_budget));
        let hover = theme.popover;
        let focus = theme.ring;
        Self::heading(cx)
            .when(
                self.focus.is_focused(window) && window.last_input_was_keyboard(),
                |bar| bar.border_color(focus),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, _, window, cx| pane.focus.focus(window, cx)),
            )
            .child(self.history_button(HistoryDirection::Back, cx))
            .child(self.history_button(HistoryDirection::Forward, cx))
            .child(
                row()
                    .id("SftpBreadcrumb")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(theme.mono_font_family.clone())
                    .when(crumbs.is_none(), |bar| bar.child("/"))
                    .children(
                        crumbs
                            .into_iter()
                            .flatten()
                            .enumerate()
                            .map(|(index, segment)| match segment {
                                BreadcrumbSegment::Path {
                                    label,
                                    path,
                                    is_current,
                                } => {
                                    let description = path.to_string();
                                    row()
                                        .min_w_0()
                                        .when(!is_current, |part| part.flex_shrink_0())
                                        .when(index > 1, |part| {
                                            part.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_color(theme.muted_foreground)
                                                    .child("/"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("SftpPath", index))
                                                .control_sm()
                                                .flex()
                                                .items_center()
                                                .min_w_0()
                                                .max_w(px(144.0))
                                                .truncate()
                                                .when(is_current, |el| {
                                                    el.font_weight(FontWeight::MEDIUM)
                                                })
                                                .cursor_pointer()
                                                .hover(move |style| style.bg(hover))
                                                .focus_visible(move |s| {
                                                    s.border(FOCUS_RING_WIDTH).border_color(focus)
                                                })
                                                .tooltip(move |window, cx| {
                                                    Tooltip::new(description.clone())
                                                        .build(window, cx)
                                                })
                                                .child(label)
                                                .on_click(cx.listener(move |pane, _, _, cx| {
                                                    pane.navigate_to(path.clone(), cx)
                                                })),
                                        )
                                        .into_any_element()
                                }
                                BreadcrumbSegment::Ellipsis { hidden } => {
                                    let full_hidden = hidden
                                        .iter()
                                        .map(|(label, _)| label.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" / ");
                                    let tooltip_text = format!("Collapsed: {full_hidden}");
                                    icon_button(
                                        ("SftpPathEllipsis", index),
                                        IconName::Ellipsis,
                                        theme.secondary_foreground,
                                        cx,
                                    )
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tooltip_text.clone()).build(window, cx)
                                    })
                                    .on_click(cx.listener(
                                        move |_, event: &ClickEvent, window, cx| {
                                            let owner = cx.entity().downgrade();
                                            let menu = hidden.iter().fold(
                                                ContextMenu::default(),
                                                |menu, (label, path)| {
                                                    let path = path.clone();
                                                    menu.item(
                                                        menu_item(
                                                            label.clone(),
                                                            &owner,
                                                            move |pane, _, cx| {
                                                                pane.navigate_to(path.clone(), cx);
                                                            },
                                                        )
                                                        .icon(IconName::Folder),
                                                    )
                                                },
                                            );
                                            menu.open_at(
                                                event.position() + point(px(0.0), SPACE_MD),
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                    .into_any_element()
                                }
                            }),
                    ),
            )
            .when(available, |bar| {
                bar.when(layout.show_new_folder_inline, |bar| {
                    bar.child(
                        Self::tool("SftpNewFolder", IconName::FolderPlus, "New Folder", cx)
                            .on_click(cx.listener(|pane, _, window, cx| {
                                if let Some(path) = pane.location().cloned() {
                                    pane.begin_name(NameTarget::Folder(path), "", window, cx);
                                }
                            })),
                    )
                })
                .when(layout.show_upload_inline, |bar| {
                    bar.child(
                        Self::tool("SftpUpload", IconName::Upload, "Upload files", cx).on_click(
                            cx.listener(|pane, _, window, cx| pane.pick_upload(window, cx)),
                        ),
                    )
                })
                .when(layout.show_refresh_inline, |bar| {
                    bar.child(
                        Self::tool("SftpRefresh", IconName::RefreshCw, "Refresh", cx)
                            .on_click(cx.listener(|pane, _, _, cx| pane.refresh(cx))),
                    )
                })
                .when(layout.show_hidden_inline, |bar| {
                    bar.child(
                        Self::tool(
                            "SftpHiddenFiles",
                            if self.show_hidden {
                                IconName::EyeOff
                            } else {
                                IconName::Eye
                            },
                            if self.show_hidden {
                                "Hide dotfiles"
                            } else {
                                "Show dotfiles"
                            },
                            cx,
                        )
                        .when(self.show_hidden, |button| button.bg(theme.popover))
                        .on_click(cx.listener(|pane, _, _, cx| pane.toggle_hidden(cx))),
                    )
                })
                .when(layout.has_overflow, |bar| {
                    bar.child(
                        Self::tool(
                            "SftpToolbarOverflow",
                            IconName::Ellipsis,
                            "More SFTP Actions",
                            cx,
                        )
                        .on_click(cx.listener(
                            move |pane, event: &ClickEvent, window, cx| {
                                pane.overflow_menu(layout, cx).open_at(
                                    event.position() + point(px(0.0), SPACE_MD),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    )
                })
            })
    }

    fn overflow_menu(&self, layout: SftpToolbarLayout, cx: &Context<Self>) -> ContextMenu {
        let owner = cx.entity().downgrade();
        let unavailable = self.busy || !self.online;
        let mut menu = ContextMenu::default();
        if !layout.show_new_folder_inline {
            menu = menu.item(
                menu_item("New Folder", &owner, |pane, window, cx| {
                    if let Some(path) = pane.location().cloned() {
                        pane.begin_name(NameTarget::Folder(path), "", window, cx);
                    }
                })
                .icon(IconName::FolderPlus)
                .disabled(unavailable),
            );
        }
        if !layout.show_upload_inline {
            menu = menu.item(
                menu_item("Upload Files…", &owner, |pane, window, cx| {
                    pane.pick_upload(window, cx);
                })
                .icon(IconName::Upload)
                .disabled(unavailable),
            );
        }
        if !layout.show_refresh_inline {
            menu = menu.item(
                menu_item("Refresh", &owner, |pane, _, cx| {
                    pane.refresh(cx);
                })
                .icon(IconName::RefreshCw)
                .disabled(unavailable),
            );
        }
        if !layout.show_hidden_inline {
            let (label, glyph) = if self.show_hidden {
                ("Hide Hidden Files", IconName::EyeOff)
            } else {
                ("Show Hidden Files", IconName::Eye)
            };
            menu = menu.item(
                menu_item(label, &owner, |pane, _, cx| {
                    pane.toggle_hidden(cx);
                })
                .icon(glyph),
            );
        }
        menu
    }

    fn tool(id: &'static str, glyph: IconName, label: &'static str, cx: &App) -> Stateful<Div> {
        icon_button(id, glyph, cx.theme().secondary_foreground, cx)
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
    }

    fn table_head(&self, layout: SftpToolbarLayout, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let cells = SftpColumn::ALL.map(|column| {
            let arrow = if self.sort.descending { '▾' } else { '▴' };
            let selected = self.sort.column == column;
            let label = if selected {
                format!("{}{arrow}", column.label())
            } else {
                column.label().to_owned()
            };
            let tooltip_label = format!("Sort by {}", column.label());
            div()
                .id(("SftpSortColumn", column as usize))
                .text_color(if selected {
                    theme.foreground
                } else {
                    theme.secondary_foreground
                })
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(move |style| style.text_color(theme.primary))
                .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
                .child(label)
                .on_click(cx.listener(move |pane, _, _, cx| pane.sort_by(column, cx)))
                .into_any_element()
        });
        FileRow::header(cells, layout, cx)
    }

    fn table(&self, layout: SftpToolbarLayout, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        let unavailable = self.busy || !self.online;
        let current = self.location().cloned();
        let mut table = column()
            .id("FileTable")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll();
        if let Some(listing) = &self.listing {
            let parent = listing.path.parent();
            table = table.children(parent.map(|path| {
                FileRow::parent(cx)
                    .when(self.selected.as_ref() == Some(&path), |row| {
                        row.bg(cx.theme().popover)
                    })
                    .on_click(cx.listener(move |pane, event: &ClickEvent, window, cx| {
                        let selected = pane.selected.as_ref() == Some(&path);
                        pane.select_path(path.clone(), window, cx);
                        if event.click_count() == 2 && selected {
                            pane.navigate_to(path.clone(), cx);
                        }
                    }))
            }));
            let mut count = 0;
            let mut directories = 0;
            for entry in listing
                .entries
                .iter()
                .filter(|entry| self.show_hidden || !entry.hidden())
            {
                count += 1;
                directories += usize::from(entry.directory());
                let selected = self.selected.as_ref() == Some(&entry.path);
                let item = entry.clone();
                let path = entry.path.clone();
                let menu_entry = entry.clone();
                let menu_owner = owner.clone();
                let is_dir = entry.directory();
                let drop_dir = entry.path.clone();
                let dir_drop_allowed = !unavailable && is_dir;
                let primary_tint = cx.theme().primary.opacity(0.18);
                let primary_border = cx.theme().primary;
                table = table.child(
                    div()
                        .id((
                            ElementId::from("FileRowMenu"),
                            SharedString::from(entry.path.to_string()),
                        ))
                        .flex_shrink_0()
                        .border(HAIRLINE)
                        .border_color(Hsla::transparent_black())
                        .when(dir_drop_allowed, |row_wrap| {
                            row_wrap
                                .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                    style.bg(primary_tint).border_color(primary_border)
                                })
                                .on_drop(cx.listener(move |pane, paths: &ExternalPaths, _, cx| {
                                    cx.stop_propagation();
                                    pane.upload(paths.0.to_vec(), &drop_dir, cx);
                                }))
                        })
                        .child(
                            FileRow::element(entry, selected, layout, cx)
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |pane, _, window, cx| {
                                        pane.select_path(path.clone(), window, cx)
                                    }),
                                )
                                .on_click(cx.listener(
                                    move |pane, event: &ClickEvent, window, cx| {
                                        let selected = pane.selected.as_ref() == Some(&item.path);
                                        pane.select_path(item.path.clone(), window, cx);
                                        if event.click_count() == 2 && selected {
                                            pane.activate(item.clone(), window, cx);
                                        }
                                    },
                                )),
                        )
                        .context_menu(move |menu, _, _| {
                            Self::entry_menu(menu, &menu_entry, &menu_owner, unavailable)
                        }),
                );
                if selected {
                    table = table.children(self.row_actions(entry, cx));
                }
            }
            table = table.child(Self::message(
                format!(
                    "{count} {} · {directories} {}",
                    if count == 1 { "item" } else { "items" },
                    if directories == 1 {
                        "directory"
                    } else {
                        "directories"
                    }
                ),
                cx,
            ));
        } else if self.error.is_none() {
            table = table.child(Self::message(
                if self.online {
                    "Loading remote files…"
                } else {
                    "Connect to browse remote files."
                },
                cx,
            ));
        }

        table.context_menu(move |menu, _, _| {
            let Some(path) = current.clone() else {
                return menu;
            };
            menu.item(
                menu_item("New Folder", &owner, |pane, window, cx| {
                    if let Some(path) = pane.location().cloned() {
                        pane.begin_name(NameTarget::Folder(path), "", window, cx);
                    }
                })
                .icon(IconName::FolderPlus)
                .disabled(unavailable),
            )
            .item(
                menu_item("Upload Files…", &owner, |pane, window, cx| {
                    pane.pick_upload(window, cx)
                })
                .icon(IconName::Upload)
                .disabled(unavailable),
            )
            .item(
                menu_item("Refresh", &owner, |pane, _, cx| pane.refresh(cx))
                    .icon(IconName::RefreshCw)
                    .disabled(unavailable),
            )
            .item(
                menu_item("Toggle Hidden Files", &owner, |pane, _, cx| {
                    pane.toggle_hidden(cx)
                })
                .icon(IconName::Eye),
            )
            .item(
                menu_item("Copy Current Path", &owner, move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
                })
                .icon(IconName::Copy),
            )
        })
    }

    fn entry_menu(
        mut menu: ContextMenu,
        entry: &SftpEntry,
        owner: &WeakEntity<Self>,
        unavailable: bool,
    ) -> ContextMenu {
        let item = entry.clone();
        let open_action = match entry.kind {
            SftpKind::Directory => Some(("Open", IconName::Folder)),
            SftpKind::File => Some(("Download…", IconName::Download)),
            SftpKind::Symlink { .. } => Some(("Open Link", IconName::Link2)),
            SftpKind::Other => None,
        };
        if let Some((label, glyph)) = open_action {
            let download_item = item.clone();
            menu = menu.item(
                menu_item(label, owner, move |pane, window, cx| {
                    if matches!(download_item.kind, SftpKind::File) {
                        pane.pick_download(download_item.clone(), window, cx);
                    } else {
                        pane.activate(download_item.clone(), window, cx);
                    }
                })
                .icon(glyph)
                .disabled(unavailable),
            );
        }
        if matches!(entry.kind, SftpKind::File | SftpKind::Symlink { .. }) {
            let edit_item = entry.clone();
            menu = menu.item(
                menu_item("Edit Locally", owner, move |pane, window, cx| {
                    pane.select_path(edit_item.path.clone(), window, cx);
                    pane.edit_locally(edit_item.clone(), cx);
                })
                .icon(IconName::FilePenLine)
                .shortcut("E")
                .disabled(unavailable),
            );
        }
        let rename = entry.clone();
        let path = entry.path.clone();
        menu = menu
            .item(
                menu_item("Rename", owner, move |pane, window, cx| {
                    pane.select_path(rename.path.clone(), window, cx);
                    pane.rename_selection(window, cx);
                })
                .icon(IconName::Pencil)
                .shortcut("F2")
                .disabled(unavailable),
            )
            .item(
                menu_item("Copy Remote Path", owner, move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
                })
                .icon(IconName::Copy),
            );
        if entry.directory() {
            let parent = entry.path.clone();
            menu = menu.item(
                menu_item("New Folder Inside…", owner, move |pane, window, cx| {
                    pane.begin_name(NameTarget::Folder(parent.clone()), "", window, cx);
                })
                .icon(IconName::FolderPlus)
                .disabled(unavailable),
            );
        }
        let delete = entry.path.clone();
        menu.separator().item(
            menu_item("Delete", owner, move |pane, window, cx| {
                pane.select_path(delete.clone(), window, cx);
                pane.delete_selection(cx);
            })
            .icon(IconName::Trash)
            .shortcut("Del")
            .danger()
            .disabled(unavailable),
        )
    }

    fn message(message: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .px(SPACE_MD)
            .py(SPACE_SM)
            .text_color(cx.theme().muted_foreground)
            .child(message.into())
    }

    fn row_actions(&self, entry: &SftpEntry, cx: &Context<Self>) -> Option<AnyElement> {
        match self.edit.as_ref()? {
            InlineEdit::Name {
                target: NameTarget::Rename(path),
                input,
                ..
            } if path == &entry.path => Some(
                self.name_form(input.clone(), "RenameFileSubmit", "Rename", cx)
                    .into_any_element(),
            ),
            InlineEdit::Delete(target) if target.path == entry.path => {
                Some(self.delete_form(target, cx).into_any_element())
            }
            _ => None,
        }
    }

    fn name_form(
        &self,
        input: Entity<gpui_kit::component::input::InputState>,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        row()
            .id(id)
            .px(SPACE_MD)
            .py(SPACE_XS)
            .gap(SPACE_XS)
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !pane.busy {
                    pane.edit = None;
                    pane.error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(64.0))
                    .child(Input::new(&input).control_sm()),
            )
            .child(self.confirm(id, label, ButtonVariant::Primary, cx))
            .child(Self::cancel_edit_button(cx))
    }

    fn delete_form(&self, entry: &SftpEntry, cx: &Context<Self>) -> impl IntoElement {
        let name = display_name(&entry.name);
        column()
            .id("ConfirmRemoteDelete")
            .px(SPACE_MD)
            .py(SPACE_XS)
            .gap(SPACE_XS)
            .child(div().child(if entry.directory() {
                format!("Delete empty folder “{name}”?")
            } else {
                format!("Delete “{name}” from the server?")
            }))
            .child(
                row()
                    .gap(SPACE_XS)
                    .child(self.confirm(
                        "ConfirmRemoteDeleteButton",
                        "Delete",
                        ButtonVariant::Danger,
                        cx,
                    ))
                    .child(Self::cancel_edit_button(cx)),
            )
    }

    fn confirm(
        &self,
        id: &'static str,
        label: &'static str,
        variant: ButtonVariant,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        ActionButton::compact(
            id,
            if self.busy { "Working…" } else { label },
            None,
            variant,
            cx,
        )
        .on_click(cx.listener(|pane, _, window, cx| pane.submit_edit(window, cx)))
    }

    fn cancel_edit_button(cx: &Context<Self>) -> impl IntoElement {
        ActionButton::compact(
            "CancelSftpEdit",
            "Cancel",
            None,
            ButtonVariant::Secondary,
            cx,
        )
        .on_click(cx.listener(|pane, _, window, cx| pane.cancel_edit(window, cx)))
    }

    fn error_notice(&self, message: &str, cx: &Context<Self>) -> impl IntoElement {
        column()
            .id("SftpError")
            .px(SPACE_MD)
            .py(SPACE_XS)
            .gap(SPACE_XS)
            .text_color(cx.theme().danger)
            .child(message.to_owned())
            .when(self.edit.is_none(), |notice| {
                notice.child(
                    row().child(
                        ActionButton::compact(
                            "RetrySftp",
                            "Retry",
                            None,
                            ButtonVariant::Secondary,
                            cx,
                        )
                        .on_click(cx.listener(|pane, _, _, cx| pane.retry(cx))),
                    ),
                )
            })
    }

    fn edit_watch_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.edit_watch.is_empty() && self.edit_status.is_none() {
            return None;
        }
        let theme = cx.theme();
        let mut entries: Vec<_> = self.edit_watch.entries().collect();
        entries.sort_by_key(|entry| entry.id);
        let online = self.online;
        Some(
            column()
                .id("SftpEditWatchBar")
                .flex_shrink_0()
                .gap(SPACE_XS)
                .px(SPACE_MD)
                .py(SPACE_XS)
                .bg(theme.sidebar)
                .border_t(HAIRLINE)
                .border_color(theme.border)
                .when_some(self.edit_status.as_ref(), |bar, (message, is_error)| {
                    bar.child(
                        row()
                            .gap(SPACE_XS)
                            .child(icon(
                                if *is_error {
                                    IconName::TriangleAlert
                                } else {
                                    IconName::FilePenLine
                                },
                                if *is_error {
                                    theme.danger
                                } else {
                                    theme.primary
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(if *is_error {
                                        theme.danger
                                    } else {
                                        theme.secondary_foreground
                                    })
                                    .child(message.clone()),
                            )
                            .child(
                                icon_button(
                                    "DismissEditStatus",
                                    IconName::X,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| Tooltip::new("Dismiss").build(window, cx))
                                .on_click(cx.listener(
                                    |pane, _, _, cx| {
                                        pane.edit_status = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                })
                .children(entries.into_iter().map(|entry| {
                    let edit_id = entry.id;
                    let failed = matches!(entry.state, EditSyncState::Failed { .. });
                    let uploading = matches!(entry.state, EditSyncState::Uploading { .. });
                    let local_path = entry.local_path.clone();
                    let status_text = match &entry.state {
                        EditSyncState::Synced => "Watching".to_owned(),
                        EditSyncState::Uploading { .. } => "Uploading…".to_owned(),
                        EditSyncState::Failed { .. } => "Sync failed (kept locally)".to_owned(),
                    };
                    let remote_tip = entry.remote_path.to_string();
                    row()
                        .id(("SftpWatchedEdit", edit_id as usize))
                        .gap(SPACE_XS)
                        .child(icon(
                            if failed {
                                IconName::TriangleAlert
                            } else {
                                IconName::FilePenLine
                            },
                            if failed { theme.danger } else { theme.primary },
                        ))
                        .child(
                            mono(cx)
                                .id(("SftpWatchedEditPath", edit_id as usize))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme.foreground)
                                .tooltip(move |window, cx| {
                                    Tooltip::new(remote_tip.clone()).build(window, cx)
                                })
                                .child(entry.display_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .flex_shrink_0()
                                .text_color(if failed {
                                    theme.danger
                                } else if uploading {
                                    theme.primary
                                } else {
                                    theme.muted_foreground
                                })
                                .child(status_text),
                        )
                        .when(failed && online, |line| {
                            line.child(
                                ActionButton::compact(
                                    ("RetryEditUpload", edit_id as usize),
                                    "Retry",
                                    None,
                                    ButtonVariant::Secondary,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |pane, _, _, cx| {
                                        pane.retry_edit_upload(edit_id, cx);
                                    },
                                )),
                            )
                        })
                        .when(failed, |line| {
                            let reveal_path = local_path.clone();
                            line.child(
                                icon_button(
                                    ("RevealEditFile", edit_id as usize),
                                    IconName::FolderOpen,
                                    theme.secondary_foreground,
                                    cx,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::new("Reveal local copy").build(window, cx)
                                })
                                .on_click(move |_, _, cx| {
                                    cx.reveal_path(&reveal_path);
                                }),
                            )
                        })
                        .child(
                            icon_button(
                                ("OpenEditFile", edit_id as usize),
                                IconName::ExternalLink,
                                theme.secondary_foreground,
                                cx,
                            )
                            .tooltip(|window, cx| {
                                Tooltip::new("Open in local editor").build(window, cx)
                            })
                            .on_click(cx.listener(
                                move |pane, _, _, cx| {
                                    pane.open_watched_file(edit_id, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button(
                                ("StopWatchEdit", edit_id as usize),
                                IconName::X,
                                theme.secondary_foreground,
                                cx,
                            )
                            .tooltip(|window, cx| {
                                Tooltip::new("Stop watching file").build(window, cx)
                            })
                            .on_click(cx.listener(
                                move |pane, _, _, cx| {
                                    pane.stop_watching_edit(edit_id, cx);
                                },
                            )),
                        )
                }))
                .into_any_element(),
        )
    }

    fn transfer_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.transfers.is_empty() && self.latest_result.is_none() {
            return None;
        }
        let theme = cx.theme();
        let count = self.transfers.len();
        let total_rate = self
            .transfers
            .iter()
            .map(|item| item.progress.bytes_per_second)
            .sum();
        let label = if count == 1 {
            match self.transfers[0].progress.direction {
                TransferDirection::Upload => "1 active upload".into(),
                TransferDirection::Download => "1 active download".into(),
            }
        } else {
            format!("{count} active transfers")
        };
        Some(
            column()
                .id("TransferBar")
                .max_h(relative(0.36))
                .overflow_y_scroll()
                .flex_shrink_0()
                .gap(SPACE_SM)
                .px(SPACE_MD)
                .py(SPACE_SM)
                .bg(theme.sidebar)
                .border_t(HAIRLINE)
                .border_color(theme.border)
                .when(count > 0, |bar| {
                    let direction = &self.transfers[0].progress.direction;
                    bar.child(
                        row()
                            .gap(SPACE_SM)
                            .child(icon(Self::transfer_icon(*direction), theme.primary))
                            .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(label))
                            .child(
                                mono(cx)
                                    .text_color(theme.secondary_foreground)
                                    .child(format_rate(total_rate)),
                            ),
                    )
                })
                .children(self.transfers.iter().map(|item| {
                    Self::progress(&item.progress, count > 1, item.control.is_cancelled(), cx)
                }))
                .when(count == 0, |bar| {
                    bar.children(
                        self.latest_result
                            .as_ref()
                            .map(|progress| Self::progress(progress, true, false, cx)),
                    )
                })
                .into_any_element(),
        )
    }

    fn transfer_icon(direction: TransferDirection) -> IconName {
        match direction {
            TransferDirection::Upload => IconName::Upload,
            TransferDirection::Download => IconName::Download,
        }
    }

    fn progress(
        progress: &TransferProgress,
        show_direction: bool,
        cancelling: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let id = progress.id;
        let running = progress.status.is_running();
        let fraction = progress.fraction();
        let status = match &progress.status {
            TransferStatus::Queued => "Queued".into(),
            TransferStatus::Active => fraction.map_or_else(
                || rsterm::domain::transfer::format_size(progress.bytes),
                |value| format!("{}%", (value * 100.0).floor() as u32),
            ),
            TransferStatus::Completed => "Completed".into(),
            TransferStatus::Failed(_) => "Failed".into(),
            TransferStatus::Cancelled => "Cancelled".into(),
        };
        column()
            .id(("SftpTransfer", id.0 as usize))
            .gap(SPACE_SM)
            .child(
                row()
                    .gap(SPACE_XS)
                    .children(show_direction.then(|| {
                        icon(
                            Self::transfer_icon(progress.direction),
                            theme.secondary_foreground,
                        )
                    }))
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(progress.name.clone()),
                    )
                    .child(
                        mono(cx)
                            .text_color(if running {
                                theme.primary
                            } else {
                                theme.secondary_foreground
                            })
                            .child(status),
                    )
                    .children((running && show_direction).then(|| {
                        mono(cx)
                            .text_color(theme.secondary_foreground)
                            .child(format_rate(progress.bytes_per_second))
                    }))
                    .when(running, |line| {
                        line.child(
                            ActionButton::compact(
                                ("CancelSftpTransfer", id.0 as usize),
                                if cancelling {
                                    "Cancelling…"
                                } else {
                                    "Cancel"
                                },
                                None,
                                ButtonVariant::Ghost,
                                cx,
                            )
                            .on_click(cx.listener(
                                move |pane, _, _, cx| {
                                    if let Some(active) =
                                        pane.transfers.iter().find(|item| item.progress.id == id)
                                    {
                                        active.control.cancel();
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    })
                    .when(!running, |line| {
                        line.child(
                            icon_button(
                                ("ClearSftpTransfer", id.0 as usize),
                                IconName::X,
                                theme.secondary_foreground,
                                cx,
                            )
                            .tooltip(|window, cx| Tooltip::new("Dismiss").build(window, cx))
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.latest_result = None;
                                cx.notify();
                            })),
                        )
                    }),
            )
            .when(running, |entry| {
                entry.child(
                    div()
                        .id("ProgressTrack")
                        .w_full()
                        .h(SPACE_XS)
                        .rounded(RADIUS_SM)
                        .bg(theme.popover)
                        .child(
                            div()
                                .id("ProgressFill")
                                .w(relative(fraction.unwrap_or(0.0)))
                                .h_full()
                                .rounded(RADIUS_SM)
                                .bg(theme.primary),
                        ),
                )
            })
            .when_some(
                match &progress.status {
                    TransferStatus::Failed(message) => Some(message.clone()),
                    _ => None,
                },
                |entry, message| entry.child(div().text_color(theme.danger).child(message)),
            )
    }
}

impl Render for SftpPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_allowed = self.online && self.listing.is_some() && !self.busy;
        let layout = SftpToolbarLayout::for_width(self.pane_width.get());
        let toolbar_layout = SftpToolbarLayout::for_width(
            (self.pane_width.get() - f32::from(2.0 * (ICON_BUTTON_SIZE + SPACE_XS))).max(0.0),
        );
        let width_cell = self.pane_width.clone();
        let weak = cx.entity().downgrade();
        column()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().group_box)
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(first) = bounds.first() {
                    let measured = f32::from(first.size.width);
                    let prev = width_cell.get();
                    if measured > 0.0 && (measured - prev).abs() >= 2.0 {
                        width_cell.set(measured);
                        let weak = weak.clone();
                        window.on_next_frame(move |_, cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            })
            .id("SftpPane")
            .key_context("SftpPane")
            .track_focus(&self.focus)
            .on_any_mouse_down(cx.listener(|pane, event: &MouseDownEvent, window, cx| {
                if let Some(direction) = mouse_history(event.button) {
                    cx.stop_propagation();
                    pane.focus.focus(window, cx);
                    pane.navigate_history(direction, cx);
                }
            }))
            .on_action(cx.listener(|pane, _: &SftpPreviousRow, window, cx| {
                pane.move_selection(false, window, cx)
            }))
            .on_action(cx.listener(|pane, _: &SftpNextRow, window, cx| {
                pane.move_selection(true, window, cx)
            }))
            .on_action(
                cx.listener(|pane, _: &SftpOpenRow, window, cx| pane.open_selection(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &SftpParent, _, cx| {
                if let Some(path) = pane.location().and_then(super::RemotePath::parent) {
                    pane.navigate_to(path, cx);
                }
            }))
            .on_action(
                cx.listener(|pane, _: &SftpRename, window, cx| pane.rename_selection(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &SftpDelete, _, cx| pane.delete_selection(cx)))
            .on_action(cx.listener(|pane, _: &SftpEditLocally, _, cx| pane.edit_selection(cx)))
            .on_action(
                cx.listener(|pane, _: &SftpCancelEdit, window, cx| pane.cancel_edit(window, cx)),
            )
            .child(self.toolbar(toolbar_layout, window, cx))
            .children(self.listing.as_ref().map(|_| self.table_head(layout, cx)))
            .children(
                self.error
                    .as_deref()
                    .map(|message| self.error_notice(message, cx)),
            )
            .children(match &self.edit {
                Some(InlineEdit::Name {
                    target: NameTarget::Folder(_),
                    input,
                    ..
                }) => Some(self.name_form(input.clone(), "NewSftpFolder", "Create", cx)),
                _ => None,
            })
            .child({
                let drop_dir_label = self
                    .location()
                    .map_or_else(|| "/".to_owned(), ToString::to_string);
                let theme = cx.theme();
                let drop_tint = theme.primary.opacity(0.08);
                let drop_border = theme.primary;
                column()
                    .id("SftpDropZone")
                    .group("SftpDropZone")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .border(HAIRLINE)
                    .border_color(Hsla::transparent_black())
                    .when(drop_allowed, |zone| {
                        zone.drag_over::<ExternalPaths>(move |style, _, _, _| {
                            style.border_color(drop_border).bg(drop_tint)
                        })
                        .on_drop(cx.listener(
                            |pane, paths: &ExternalPaths, _, cx| {
                                if let Some(directory) = pane.location().cloned() {
                                    pane.upload(paths.0.to_vec(), &directory, cx);
                                }
                            },
                        ))
                    })
                    .child(self.table(layout, cx))
                    .when(drop_allowed, |zone| {
                        zone.child(
                            div()
                                .id("SftpDropOverlay")
                                .absolute()
                                .left(SPACE_MD)
                                .right(SPACE_MD)
                                .bottom(SPACE_MD)
                                .flex()
                                .justify_center()
                                .invisible()
                                .opacity(0.0)
                                .group_drag_over::<ExternalPaths>("SftpDropZone", |style| {
                                    style.visible().opacity(1.0)
                                })
                                .child(
                                    row()
                                        .px(SPACE_MD)
                                        .py(SPACE_SM)
                                        .gap(SPACE_SM)
                                        .rounded(RADIUS_SM)
                                        .border(HAIRLINE)
                                        .border_color(theme.primary)
                                        .bg(theme.popover)
                                        .child(icon(IconName::Upload, theme.primary))
                                        .child(
                                            mono(cx)
                                                .truncate()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.foreground)
                                                .child(format!(
                                                    "Drop to upload into {drop_dir_label}"
                                                )),
                                        ),
                                ),
                        )
                    })
            })
            .children(self.edit_watch_bar(cx))
            .children(self.transfer_bar(cx))
    }
}
