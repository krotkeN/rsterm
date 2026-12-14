mod components;
mod host_editor_drawer;
mod host_sidebar;
mod quick_connect;
mod settings_modal;
mod sftp_pane;
mod states;
mod terminal_pane;
mod vault_worker;
mod workspace_main;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, menu::PopupMenuItem};
use gpui_kit::*;

use crate::theme::metrics::{FOCUS_RING_WIDTH, HAIRLINE, ICON_BUTTON_SIZE, ICON_SIZE};
use crate::theme::tokens::{DARK, LIGHT, RADIUS_SM, SPACE_XS};

pub use workspace_main::WorkspaceMain;

const BODY_LINE: Pixels = px(16.0);

fn menu_item<V: 'static>(
    label: &'static str,
    owner: &WeakEntity<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> PopupMenuItem {
    let owner = owner.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let _ = owner.update(cx, |view, cx| action(view, window, cx));
    })
}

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
        .size(ICON_SIZE)
        .flex_shrink_0()
        .text_color(color)
}

fn icon_slot(name: IconName, color: Hsla) -> Div {
    row()
        .size(ICON_BUTTON_SIZE)
        .flex_shrink_0()
        .justify_center()
        .child(icon(name, color))
}

fn icon_button(id: impl Into<ElementId>, name: IconName, color: Hsla, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.popover;
    let active = theme.popover.opacity(0.75);
    let focus = theme.ring;
    icon_slot(name, color)
        .id(id)
        .rounded(RADIUS_SM)
        .border(HAIRLINE)
        .border_color(Hsla::transparent_black())
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(active))
        .focus_visible(move |style| style.border(FOCUS_RING_WIDTH).border_color(focus))
        .cursor_pointer()
}

fn disabled_icon_button(id: impl Into<ElementId>, name: IconName, cx: &App) -> Stateful<Div> {
    icon_slot(name, cx.theme().muted_foreground)
        .id(id)
        .rounded(RADIUS_SM)
        .opacity(0.45)
}

fn v_separator(cx: &App) -> Div {
    div()
        .w(HAIRLINE)
        .h(px(14.0))
        .flex_shrink_0()
        .bg(cx.theme().border)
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

fn terminal_background_for(dark: bool) -> Hsla {
    rgb(if dark {
        DARK.bg_terminal
    } else {
        LIGHT.bg_surface
    })
    .into()
}
