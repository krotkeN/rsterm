use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::tokens::{SPACE_SM, SPACE_XS};
use crate::ui::{HAIRLINE, icon, mono, row};

pub(in crate::ui) struct FileRow {
    pub name: &'static str,
    pub size: &'static str,
    pub perms: &'static str,
    pub modified: &'static str,
}

impl FileRow {
    pub fn element(&self, selected: bool, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let directory = self.size == "—";
        Self::columns(cx)
            .id((ElementId::from("FileRow"), self.name))
            .h(px(32.0))
            .font_family(theme.mono_font_family.clone())
            .when(selected, |row| row.bg(theme.popover))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(SPACE_XS)
                    .pr(SPACE_XS)
                    .child(icon(
                        if directory {
                            IconName::File
                        } else {
                            IconName::FileText
                        },
                        if directory {
                            theme.primary
                        } else {
                            theme.secondary_foreground
                        },
                    ))
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.foreground)
                            .child(self.name),
                    ),
            )
            .children(Self::metadata(self.size, self.perms, self.modified))
    }

    pub fn header(cx: &App) -> impl IntoElement {
        Self::columns(cx)
            .id("FileTableHeader")
            .h(px(28.0))
            .bg(cx.theme().popover)
            .child(div().flex_1().min_w_0().child("Name"))
            .children(Self::metadata("Size", "Perms", "Modified"))
    }

    fn columns(cx: &App) -> Div {
        row()
            .w_full()
            .flex_shrink_0()
            .gap(SPACE_XS)
            .px(SPACE_SM)
            .border_b(HAIRLINE)
            .border_color(cx.theme().border)
            .text_color(cx.theme().secondary_foreground)
    }

    fn metadata(size: &'static str, perms: &'static str, modified: &'static str) -> [Div; 3] {
        [
            div().w(px(44.0)).flex_shrink_0().text_right().child(size),
            div().w(px(48.0)).flex_shrink_0().child(perms),
            div().w(px(54.0)).flex_shrink_0().child(modified),
        ]
    }
}
