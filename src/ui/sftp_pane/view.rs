use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, input::Input, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::transfer::{
    SftpColumn, SftpEntry, SftpKind, TransferDirection, TransferProgress, TransferStatus,
    format_rate, remote_path::display_name,
};

use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, column,
    components::{ActionButton, FileRow},
    icon, icon_button, mono, row,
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
            .w(px(380.0) + HAIRLINE)
            .max_w(relative(0.58))
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .flex_shrink_0()
            .border_l(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
    }

    fn heading(cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        row()
            .id("SftpPaneHeader")
            .h(px(30.0))
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .px(SPACE_SM)
            .gap(SPACE_XS)
            .border_b(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .child(icon(IconName::Folder, theme.primary))
    }

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let available = self.listing.is_some() && self.online;
        let theme = cx.theme();
        let crumbs = self.location().map(|path| path.breadcrumbs());
        Self::heading(cx)
            .child(
                row()
                    .id("SftpBreadcrumb")
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .font_family(theme.mono_font_family.clone())
                    .when(crumbs.is_none(), |bar| bar.child("/"))
                    .children(crumbs.into_iter().flatten().enumerate().map(
                        |(index, (label, path))| {
                            let description = path.to_string();
                            row()
                                .flex_shrink_0()
                                .when(index > 1, |part| part.child("/"))
                                .child(
                                    div()
                                        .id(("SftpPath", index))
                                        .px(SPACE_XS)
                                        .max_w(px(144.0))
                                        .truncate()
                                        .rounded(RADIUS_SM)
                                        .cursor_pointer()
                                        .hover(move |style| style.bg(theme.popover))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(description.clone()).build(window, cx)
                                        })
                                        .child(label)
                                        .on_click(cx.listener(move |pane, _, _, cx| {
                                            pane.load(Some(path.clone()), cx)
                                        })),
                                )
                        },
                    )),
            )
            .when(available, |bar| {
                bar.child(
                    Self::tool("SftpNewFolder", IconName::FolderPlus, "New Folder", cx).on_click(
                        cx.listener(|pane, _, window, cx| {
                            if let Some(path) = pane.location().cloned() {
                                pane.begin_name(NameTarget::Folder(path), "", window, cx);
                            }
                        }),
                    ),
                )
                .child(
                    Self::tool("SftpUpload", IconName::Upload, "Upload files", cx)
                        .on_click(cx.listener(|pane, _, window, cx| pane.pick_upload(window, cx))),
                )
                .child(
                    Self::tool("SftpRefresh", IconName::RefreshCw, "Refresh", cx)
                        .on_click(cx.listener(|pane, _, _, cx| pane.refresh(cx))),
                )
                .child(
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
                    .on_click(cx.listener(|pane, _, _, cx| {
                        pane.show_hidden = !pane.show_hidden;
                        if !pane.show_hidden
                            && let Some(path) = &pane.selected
                            && pane.listing.as_ref().is_some_and(|listing| {
                                listing
                                    .entries
                                    .iter()
                                    .any(|entry| &entry.path == path && entry.hidden())
                            })
                        {
                            pane.selected = None;
                            pane.edit = None;
                        }
                        cx.notify();
                    })),
                )
            })
    }

    fn tool(id: &'static str, glyph: IconName, label: &'static str, cx: &App) -> Stateful<Div> {
        icon_button(id, glyph, cx.theme().secondary_foreground, cx)
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
    }

    fn table_head(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let cells = SftpColumn::ALL.map(|column| {
            let arrow = if self.sort.descending { '▾' } else { '▴' };
            let selected = self.sort.column == column;
            let label = if selected {
                format!("{}{arrow}", column.label())
            } else {
                column.label().to_owned()
            };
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
                .child(label)
                .on_click(cx.listener(move |pane, _, _, cx| pane.sort_by(column, cx)))
                .into_any_element()
        });
        FileRow::header(cells, cx)
    }

    fn table(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut table = column()
            .id("FileTable")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if let Some(listing) = &self.listing {
            let parent = listing.path.parent();
            table = table.children(parent.map(|path| {
                FileRow::parent(cx)
                    .on_click(cx.listener(move |pane, _, _, cx| pane.load(Some(path.clone()), cx)))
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
                table = table.child(FileRow::element(entry, selected, cx).on_click(cx.listener(
                    move |pane, event: &ClickEvent, window, cx| {
                        if pane.busy {
                            return;
                        }
                        if pane.selected.as_ref() != Some(&item.path) {
                            pane.edit = None;
                        }
                        pane.selected = Some(item.path.clone());
                        if event.click_count() == 2 {
                            pane.activate(item.clone(), window, cx);
                        }
                        cx.notify();
                    },
                )));
                if selected {
                    table = table.children(self.row_actions(entry, cx));
                }
            }
            table.child(Self::message(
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
            ))
        } else if self.error.is_none() {
            table.child(Self::message(
                if self.online {
                    "Loading remote files…"
                } else {
                    "Connect to browse remote files."
                },
                cx,
            ))
        } else {
            table
        }
    }

    fn message(message: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .px(SPACE_SM)
            .py(SPACE_XS)
            .text_color(cx.theme().muted_foreground)
            .child(message.into())
    }

    fn row_actions(&self, entry: &SftpEntry, cx: &Context<Self>) -> Option<AnyElement> {
        let entry = entry.clone();
        let name = std::str::from_utf8(&entry.name)
            .unwrap_or_default()
            .to_owned();
        if let Some(edit) = &self.edit {
            match edit {
                InlineEdit::Name {
                    target: NameTarget::Rename(path),
                    input,
                    ..
                } if path == &entry.path => {
                    return Some(
                        self.name_form(input.clone(), "RenameFileSubmit", "Rename", cx)
                            .into_any_element(),
                    );
                }
                InlineEdit::Delete(target) if target.path == entry.path => {
                    return Some(self.delete_form(target, cx).into_any_element());
                }
                _ => return None,
            }
        }
        let download = entry.clone();
        let rename = entry.path.clone();
        let usable = matches!(entry.kind, SftpKind::File | SftpKind::Symlink { .. });
        Some(
            row()
                .id("SftpFileActions")
                .px(SPACE_SM)
                .py(SPACE_XS)
                .gap(SPACE_XS)
                .flex_wrap()
                .when(usable, |bar| {
                    bar.child(
                        ActionButton::element("DownloadRemoteFile", "Download", false, cx)
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.pick_download(download.clone(), window, cx)
                            })),
                    )
                })
                .child(
                    ActionButton::element("RenameRemoteFile", "Rename", false, cx).on_click(
                        cx.listener(move |pane, _, window, cx| {
                            pane.begin_name(NameTarget::Rename(rename.clone()), &name, window, cx)
                        }),
                    ),
                )
                .child(
                    ActionButton::element("DeleteRemoteFile", "Delete", false, cx).on_click(
                        cx.listener(move |pane, _, _, cx| {
                            if !pane.busy {
                                pane.edit = Some(InlineEdit::Delete(entry.clone()));
                                pane.error = None;
                                cx.notify();
                            }
                        }),
                    ),
                )
                .into_any_element(),
        )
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
            .px(SPACE_SM)
            .py(SPACE_XS)
            .gap(SPACE_XS)
            .child(div().flex_1().min_w(px(64.0)).child(Input::new(&input)))
            .child(self.confirm(id, label, cx))
            .child(Self::cancel_edit(cx))
    }

    fn delete_form(&self, entry: &SftpEntry, cx: &Context<Self>) -> impl IntoElement {
        let name = display_name(&entry.name);
        column()
            .id("ConfirmRemoteDelete")
            .px(SPACE_SM)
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
                    .child(self.confirm("ConfirmRemoteDeleteButton", "Delete", cx))
                    .child(Self::cancel_edit(cx)),
            )
    }

    fn confirm(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        ActionButton::element(id, if self.busy { "Working…" } else { label }, true, cx)
            .on_click(cx.listener(|pane, _, _, cx| pane.submit_edit(cx)))
    }

    fn cancel_edit(cx: &Context<Self>) -> impl IntoElement {
        ActionButton::element("CancelSftpEdit", "Cancel", false, cx).on_click(cx.listener(
            |pane, _, _, cx| {
                if !pane.busy {
                    pane.edit = None;
                    pane.error = None;
                    cx.notify();
                }
            },
        ))
    }

    fn error_notice(&self, message: &str, cx: &Context<Self>) -> impl IntoElement {
        column()
            .id("SftpError")
            .px(SPACE_SM)
            .py(SPACE_XS)
            .gap(SPACE_XS)
            .text_color(cx.theme().danger)
            .child(message.to_owned())
            .when(self.edit.is_none(), |notice| {
                notice.child(
                    row().child(
                        ActionButton::element("RetrySftp", "Retry", false, cx)
                            .on_click(cx.listener(|pane, _, _, cx| pane.retry(cx))),
                    ),
                )
            })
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
                            div()
                                .id(("CancelSftpTransfer", id.0 as usize))
                                .px(SPACE_XS)
                                .rounded(RADIUS_SM)
                                .cursor_pointer()
                                .hover(move |style| style.bg(theme.popover))
                                .child(if cancelling {
                                    "Cancelling…"
                                } else {
                                    "Cancel"
                                })
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    if let Some(active) =
                                        pane.transfers.iter().find(|item| item.progress.id == id)
                                    {
                                        active.control.cancel();
                                        cx.notify();
                                    }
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_allowed = self.online && self.listing.is_some() && !self.busy;
        Self::frame(cx)
            .when(drop_allowed, |pane| {
                pane.drag_over::<ExternalPaths>(|style, _, _, cx| {
                    style.border_color(cx.theme().primary)
                })
                .on_drop(cx.listener(|pane, paths: &ExternalPaths, _, cx| {
                    if let Some(directory) = pane.location().cloned() {
                        pane.upload(paths.0.to_vec(), &directory, cx);
                    }
                }))
            })
            .child(self.toolbar(cx))
            .children(self.listing.as_ref().map(|_| self.table_head(cx)))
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
            .child(self.table(cx))
            .children(self.transfer_bar(cx))
    }
}
