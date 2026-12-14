use crate::theme::tokens::{SPACE_SM, SPACE_XS};
use crate::ui::{HAIRLINE, column, components::FileRow, icon, icon_slot, mono, row};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

pub(super) struct SftpPane;

impl SftpPane {
    pub fn element(files: &[FileRow], cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        column()
            .id("SftpPane")
            .w(px(380.0) + HAIRLINE)
            .max_w(relative(0.58))
            .h_full()
            .flex_shrink_0()
            .border_l(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                row()
                    .id("SftpPaneHeader")
                    .h(px(30.0))
                    .flex_shrink_0()
                    .px(SPACE_SM)
                    .gap(SPACE_XS)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(icon(IconName::Folder, theme.primary))
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.secondary_foreground)
                            .child("/"),
                    )
                    .child(icon_slot(IconName::Upload, theme.secondary_foreground))
                    .child(icon_slot(IconName::RefreshCw, theme.secondary_foreground))
                    .child(icon_slot(IconName::Eye, theme.secondary_foreground)),
            )
            .child(FileRow::header(cx))
            .child(
                column()
                    .id("FileTable")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(files.iter().map(|file| file.element(false, cx)))
                    .child(
                        div()
                            .px(SPACE_SM)
                            .py(SPACE_XS)
                            .text_color(theme.muted_foreground)
                            .child(format!("{} items", files.len())),
                    ),
            )
    }
}
