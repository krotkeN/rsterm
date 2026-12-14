use std::{collections::HashMap, rc::Rc};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, menu::ShowContextMenu};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{
    metrics::{
        CONTROL_MD_FONT_SIZE, CONTROL_SM_FONT_SIZE, HAIRLINE, ICON_SIZE, MENU_ITEM_HEIGHT,
        MENU_MIN_WIDTH, MENU_PADDING_X,
    },
    tokens::{RADIUS_MD, RADIUS_SM, SPACE_SM, SPACE_XS},
};
use crate::ui::{column, icon, row, separator};

actions!(
    context_menu,
    [PreviousItem, NextItem, ActivateItem, DismissMenu]
);

pub(in crate::ui) fn bind_context_menu_keys(cx: &mut App) {
    let context = Some("RstermContextMenu");
    cx.bind_keys([
        KeyBinding::new("up", PreviousItem, context),
        KeyBinding::new("down", NextItem, context),
        KeyBinding::new("enter", ActivateItem, context),
        KeyBinding::new("escape", DismissMenu, context),
    ]);
}

type MenuAction = Rc<dyn Fn(&mut Window, &mut App)>;

pub(in crate::ui) struct ContextMenuItem {
    label: SharedString,
    glyph: Option<IconName>,
    shortcut: Option<&'static str>,
    disabled: bool,
    danger: bool,
    action: MenuAction,
}

impl ContextMenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        action: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            glyph: None,
            shortcut: None,
            disabled: false,
            danger: false,
            action: Rc::new(action),
        }
    }

    pub fn icon(mut self, glyph: IconName) -> Self {
        self.glyph = Some(glyph);
        self
    }

    pub fn shortcut(mut self, shortcut: &'static str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

pub(in crate::ui) fn menu_item<V: 'static>(
    label: impl Into<SharedString>,
    owner: &WeakEntity<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> ContextMenuItem {
    let owner = owner.clone();
    ContextMenuItem::new(label, move |window, cx| {
        let _ = owner.update(cx, |view, cx| action(view, window, cx));
    })
}

#[derive(Default)]
pub(in crate::ui) struct ContextMenu {
    items: Vec<Option<ContextMenuItem>>,
}

impl ContextMenu {
    pub fn item(mut self, item: ContextMenuItem) -> Self {
        self.items.push(Some(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.items.push(None);
        self
    }

    pub fn open_at(self, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(host) = menu_host(window, cx) else {
            return;
        };
        host.update(cx, |host, cx| {
            if self.items.is_empty() {
                return;
            }
            if !host.focus.is_focused(window) {
                host.previous_focus = window.focused(cx);
            }
            host.menu = self;
            host.position = position;
            host.selected = None;
            host.scroll.set_offset(Point::default());
            host.focus.focus(window, cx);
            cx.notify();
        });
    }

    pub fn dismiss(window: &mut Window, cx: &mut App) -> bool {
        menu_host(window, cx).is_some_and(|host| host.update(cx, |host, cx| host.close(window, cx)))
    }
}

pub(in crate::ui) trait ContextMenuExt: InteractiveElement + Sized {
    fn context_menu(
        self,
        build: impl Fn(ContextMenu, &mut Window, &mut App) -> ContextMenu + 'static,
    ) -> Self {
        let build = Rc::new(build);
        let on_keyboard = build.clone();
        self.on_mouse_down(MouseButton::Right, move |event, window, cx| {
            let menu = build(ContextMenu::default(), window, cx);
            if !menu.items.is_empty() {
                cx.stop_propagation();
                menu.open_at(event.position, window, cx);
            }
        })
        .on_action(move |_: &ShowContextMenu, window, cx| {
            let menu = on_keyboard(ContextMenu::default(), window, cx);
            if menu.items.is_empty() {
                cx.propagate();
            } else {
                menu.open_at(window.mouse_position(), window, cx);
            }
        })
    }
}

impl<E: InteractiveElement> ContextMenuExt for E {}

#[derive(Default)]
struct MenuHosts(HashMap<WindowId, WeakEntity<ContextMenuHost>>);
impl Global for MenuHosts {}

fn menu_host(window: &Window, cx: &App) -> Option<Entity<ContextMenuHost>> {
    cx.try_global::<MenuHosts>()?
        .0
        .get(&window.window_handle().window_id())?
        .upgrade()
}

pub(in crate::ui) struct ContextMenuHost {
    menu: ContextMenu,
    position: Point<Pixels>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    selected: Option<usize>,
    scroll: ScrollHandle,
}

impl ContextMenuHost {
    pub fn mount(window: &Window, cx: &mut App) -> Entity<Self> {
        let host = cx.new(|cx| Self {
            menu: ContextMenu::default(),
            position: Point::default(),
            focus: cx.focus_handle(),
            previous_focus: None,
            selected: None,
            scroll: ScrollHandle::new(),
        });
        let hosts = cx.default_global::<MenuHosts>();
        hosts.0.retain(|_, host| host.upgrade().is_some());
        hosts
            .0
            .insert(window.window_handle().window_id(), host.downgrade());
        host
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.items.is_empty() {
            return false;
        }
        self.menu.items.clear();
        if let Some(focus) = self.previous_focus.take()
            && self.focus.is_focused(window)
        {
            focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .menu
            .items
            .get(index)
            .and_then(Option::as_ref)
            .filter(|item| !item.disabled)
        else {
            return;
        };
        let action = item.action.clone();
        self.close(window, cx);
        action(window, cx);
    }

    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let enabled: Vec<_> = self
            .menu
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| item.as_ref().filter(|item| !item.disabled).map(|_| index))
            .collect();
        let count = enabled.len();
        if count == 0 {
            return;
        }
        let next = match self
            .selected
            .and_then(|selected| enabled.iter().position(|&i| i == selected))
        {
            Some(index) if forward => (index + 1) % count,
            Some(index) => (index + count - 1) % count,
            None if forward => 0,
            None => count - 1,
        };
        self.selected = Some(enabled[next]);
        self.scroll.scroll_to_item(enabled[next]);
        cx.notify();
    }
}

impl Render for ContextMenuHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = div().id("ContextMenuLayer").absolute().inset_0();
        if self.menu.items.is_empty() {
            return layer;
        }
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let max_width = viewport.width - 2.0 * SPACE_SM;
        let surface = column()
            .id("ContextMenu")
            .role(Role::Menu)
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .min_w(MENU_MIN_WIDTH.min(max_width))
            .max_w(max_width)
            .max_h(viewport.height - 2.0 * SPACE_SM)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(SPACE_XS)
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .font_family(theme.font_family.clone())
            .text_size(CONTROL_MD_FONT_SIZE)
            .children(self.menu.items.iter().enumerate().map(|(index, item)| {
                let Some(item) = item else {
                    return div()
                        .py(SPACE_XS)
                        .px(SPACE_XS)
                        .child(separator(cx))
                        .into_any_element();
                };
                let (color, highlight) = if item.disabled {
                    (theme.muted_foreground, Hsla::transparent_black())
                } else if item.danger {
                    (theme.danger, theme.danger.opacity(0.13))
                } else {
                    (theme.foreground, theme.popover)
                };
                row()
                    .id(("ContextMenuItem", index))
                    .role(Role::MenuItem)
                    .aria_label(item.label.clone())
                    .h(MENU_ITEM_HEIGHT)
                    .flex_shrink_0()
                    .gap(SPACE_SM)
                    .px(MENU_PADDING_X)
                    .rounded(RADIUS_SM)
                    .text_color(color)
                    .when(self.selected == Some(index), |item| item.bg(highlight))
                    .when(!item.disabled, |item| {
                        item.cursor_pointer()
                            .hover(move |style| style.bg(highlight))
                            .on_hover(cx.listener(move |host, hovered, _, cx| {
                                if *hovered {
                                    host.selected = Some(index);
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |host, _, window, cx| {
                                host.activate(index, window, cx)
                            }))
                    })
                    .child(
                        div()
                            .size(ICON_SIZE)
                            .flex_shrink_0()
                            .children(item.glyph.map(|glyph| icon(glyph, color))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(item.label.clone()),
                    )
                    .children(item.shortcut.map(|shortcut| {
                        div()
                            .flex_shrink_0()
                            .text_size(CONTROL_SM_FONT_SIZE)
                            .text_color(theme.muted_foreground)
                            .whitespace_nowrap()
                            .child(shortcut)
                    }))
                    .into_any_element()
            }));

        layer
            .track_focus(&self.focus)
            .key_context("RstermContextMenu")
            .on_action(cx.listener(|host, _: &DismissMenu, window, cx| {
                host.close(window, cx);
            }))
            .on_action(cx.listener(|host, _: &PreviousItem, _, cx| host.move_selection(false, cx)))
            .on_action(cx.listener(|host, _: &NextItem, _, cx| host.move_selection(true, cx)))
            .on_action(cx.listener(|host, _: &ActivateItem, window, cx| {
                if let Some(index) = host.selected {
                    host.activate(index, window, cx);
                }
            }))
            .child(
                div()
                    .id("ContextMenuBackdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(cx.listener(|host, _, window, cx| {
                        cx.stop_propagation();
                        host.close(window, cx);
                    })),
            )
            .child(
                anchored()
                    .position(self.position)
                    .snap_to_window_with_margin(Edges::all(SPACE_SM))
                    .child(surface),
            )
    }
}
