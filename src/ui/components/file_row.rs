use crate::theme::metrics::CONTROL_SM_HEIGHT;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    responsive::SftpToolbarLayout,
    transfer::{SftpEntry, SftpKind, format_permissions, format_size, remote_path::display_name},
};

use crate::theme::tokens::{SPACE_MD, SPACE_XS};
use crate::ui::{HAIRLINE, icon, row};

pub(in crate::ui) struct FileRow;

impl FileRow {
    pub fn element(
        entry: &SftpEntry,
        selected: bool,
        layout: SftpToolbarLayout,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let name = display_name(&entry.name);
        let description = match &entry.kind {
            SftpKind::Symlink {
                target: Some(target),
            } => format!("{name} → {}", display_name(target)),
            _ => name.clone(),
        };
        let glyph = match entry.kind {
            SftpKind::Directory => IconName::Folder,
            SftpKind::Symlink { .. } => IconName::Link2,
            SftpKind::File | SftpKind::Other => IconName::FileText,
        };
        let size = entry
            .size
            .filter(|_| !entry.directory())
            .map_or_else(|| "—".into(), format_size);
        let permissions = entry
            .permissions
            .map_or_else(|| "—".into(), |mode| format!("{mode:04o}"));
        let timestamp = entry
            .modified
            .and_then(|seconds| jiff::Timestamp::from_second(i64::from(seconds)).ok());
        let modified =
            timestamp.map_or_else(|| "—".into(), |time| time.strftime("%b %d").to_string());

        Self::columns(cx)
            .id((ElementId::from("FileRow"), SharedString::from(name.clone())))
            .h(px(32.0))
            .font_family(theme.mono_font_family.clone())
            .cursor_pointer()
            .hover(move |style| style.bg(theme.popover))
            .when(selected, |row| row.bg(theme.popover))
            .child(Self::name(name, description, glyph, entry.directory(), cx))
            .children(Self::metadata(
                [
                    div().truncate().child(size).into_any_element(),
                    div()
                        .id("FilePermissions")
                        .truncate()
                        .child(permissions)
                        .when_some(entry.permissions, |cell, mode| {
                            cell.tooltip(move |window, cx| {
                                Tooltip::new(format_permissions(mode)).build(window, cx)
                            })
                        })
                        .into_any_element(),
                    div()
                        .id("FileModified")
                        .truncate()
                        .child(modified)
                        .when_some(timestamp, |cell, timestamp| {
                            cell.tooltip(move |window, cx| {
                                Tooltip::new(timestamp.strftime("%F %T UTC").to_string())
                                    .build(window, cx)
                            })
                        })
                        .into_any_element(),
                ],
                layout,
            ))
    }

    pub fn parent(cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        Self::columns(cx)
            .id("SftpParentRow")
            .h(px(32.0))
            .font_family(theme.mono_font_family.clone())
            .cursor_pointer()
            .hover(move |style| style.bg(theme.popover))
            .child(Self::name(
                "..".into(),
                "Parent folder".into(),
                IconName::Folder,
                true,
                cx,
            ))
    }

    pub fn header(cells: [AnyElement; 4], layout: SftpToolbarLayout, cx: &App) -> impl IntoElement {
        let [name, size, perms, modified] = cells;
        Self::columns(cx)
            .id("FileTableHeader")
            .h(CONTROL_SM_HEIGHT)
            .bg(cx.theme().popover)
            .child(div().flex_1().min_w_0().overflow_hidden().child(name))
            .children(Self::metadata([size, perms, modified], layout))
    }

    fn name(
        name: String,
        description: String,
        glyph: IconName,
        directory: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        row()
            .id("FileName")
            .flex_1()
            .min_w_0()
            .gap(SPACE_XS)
            .pr(SPACE_XS)
            .child(icon(
                glyph,
                if directory {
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
                    .text_color(theme.foreground)
                    .child(name),
            )
            .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
    }

    fn columns(cx: &App) -> Div {
        row()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .gap(SPACE_XS)
            .px(SPACE_MD)
            .border_b(HAIRLINE)
            .border_color(cx.theme().border)
            .text_color(cx.theme().secondary_foreground)
    }

    fn metadata([size, perms, modified]: [AnyElement; 3], layout: SftpToolbarLayout) -> Vec<Div> {
        let mut cells = Vec::with_capacity(3);
        if layout.show_size_column {
            cells.push(div().w(px(48.0)).flex_shrink_0().text_right().child(size));
        }
        if layout.show_perms_column {
            cells.push(div().w(px(48.0)).flex_shrink_0().child(perms));
        }
        if layout.show_modified_column {
            cells.push(div().w(px(56.0)).flex_shrink_0().child(modified));
        }
        cells
    }
}
