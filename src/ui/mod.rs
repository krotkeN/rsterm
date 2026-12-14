mod components;
mod host_editor_drawer;
mod host_sidebar;
mod quick_connect;
mod sftp_pane;
mod states;
mod terminal_pane;
mod vault_worker;
mod workspace_main;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, ThemeMode};
use gpui_kit::*;

use crate::theme::tokens::{DARK, LIGHT, RADIUS_SM, SPACE_XS};

pub use workspace_main::WorkspaceMain;

const HAIRLINE: Pixels = px(1.0);
const BODY_LINE: Pixels = px(16.0);

fn row() -> Div {
    div().flex().flex_row().items_center()
}

fn column() -> Div {
    div().flex().flex_col().min_w_0()
}

fn mono(cx: &App) -> Div {
    div().font_family(cx.theme().mono_font_family.clone())
}

fn icon(name: IconName, color: Hsla) -> Svg {
    svg()
        .path(name.path())
        .size(px(16.0))
        .flex_shrink_0()
        .text_color(color)
}

fn icon_slot(name: IconName, color: Hsla) -> Div {
    row()
        .size(px(28.0))
        .flex_shrink_0()
        .justify_center()
        .child(icon(name, color))
}

fn icon_button(id: impl Into<ElementId>, name: IconName, color: Hsla, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().popover;
    icon_slot(name, color)
        .id(id)
        .rounded(RADIUS_SM)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
}

fn dot(color: Hsla) -> Div {
    div().size(px(6.0)).flex_shrink_0().rounded_full().bg(color)
}

fn tag(label: impl Into<SharedString>, cx: &App) -> Div {
    row()
        .flex_shrink_0()
        .px(SPACE_XS)
        .rounded(RADIUS_SM)
        .bg(cx.theme().popover)
        .text_color(cx.theme().secondary_foreground)
        .child(div().min_w_0().truncate().child(label.into()))
}

fn separator(cx: &App) -> Div {
    div()
        .h(HAIRLINE)
        .w_full()
        .flex_shrink_0()
        .bg(cx.theme().border)
}

fn terminal_background(cx: &App) -> Hsla {
    rgb(match cx.theme().mode {
        ThemeMode::Dark => DARK.bg_terminal,
        ThemeMode::Light => LIGHT.bg_terminal,
    })
    .into()
}

fn terminal_text() -> Hsla {
    rgb(DARK.text_primary).into()
}
