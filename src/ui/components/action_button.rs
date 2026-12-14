use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_XS};
use crate::ui::{HAIRLINE, icon, row};

pub(in crate::ui) struct ActionButton;

impl ActionButton {
    pub fn element(
        id: &'static str,
        label: &'static str,
        primary: bool,
        cx: &App,
    ) -> Stateful<Div> {
        Self::button(id, label, None, primary, cx)
    }

    pub fn with_icon(
        id: &'static str,
        label: &'static str,
        glyph: IconName,
        primary: bool,
        cx: &App,
    ) -> Stateful<Div> {
        Self::button(id, label, Some(glyph), primary, cx)
    }

    fn button(
        id: &'static str,
        label: &'static str,
        glyph: Option<IconName>,
        primary: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let background = if primary {
            theme.primary
        } else {
            theme.popover
        };
        let foreground = if primary {
            theme.primary_foreground
        } else {
            theme.foreground
        };
        let border = if primary { theme.primary } else { theme.border };
        let focus = theme.ring;
        row()
            .id((ElementId::from("ActionButton"), id))
            .h(px(30.0))
            .px(SPACE_MD)
            .gap(SPACE_XS)
            .justify_center()
            .rounded(RADIUS_SM)
            .border(HAIRLINE)
            .border_color(border)
            .bg(background)
            .text_color(foreground)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |style| style.border_color(focus))
            .children(glyph.map(|glyph| icon(glyph, foreground)))
            .child(label)
    }
}
