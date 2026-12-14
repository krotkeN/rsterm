use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::metrics::{
    CONTROL_FONT_SIZE, CONTROL_HEIGHT, CONTROL_PADDING_X, CONTROL_RADIUS, FOCUS_RING_WIDTH,
    HAIRLINE, TOOLBAR_CONTROL_HEIGHT, TOOLBAR_CONTROL_PADDING_X,
};
use crate::theme::tokens::{RADIUS_SM, SPACE_SM, SPACE_XS};
use crate::ui::{icon, row};

/// Uniform visual hierarchy shared by every button across modals, drawers, and toolbars.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Standardized button density tiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum ButtonSize {
    /// Form, settings, and dialog buttons (`34px` height, `12px` x-padding, `13px` label).
    Standard,
    /// Inline toolbar / row-action buttons (`28px` accessible height floor, `8px` x-padding).
    Compact,
}

pub(in crate::ui) struct ActionButton;

impl ActionButton {
    pub fn element(
        id: impl Into<ElementId>,
        label: &'static str,
        primary: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let variant = if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        Self::styled(id, label, None, variant, ButtonSize::Standard, cx)
    }

    pub fn with_icon(
        id: impl Into<ElementId>,
        label: &'static str,
        glyph: IconName,
        primary: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let variant = if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        Self::styled(id, label, Some(glyph), variant, ButtonSize::Standard, cx)
    }

    pub fn danger(
        id: impl Into<ElementId>,
        label: &'static str,
        glyph: Option<IconName>,
        cx: &App,
    ) -> Stateful<Div> {
        Self::styled(
            id,
            label,
            glyph,
            ButtonVariant::Danger,
            ButtonSize::Standard,
            cx,
        )
    }

    pub fn compact(
        id: impl Into<ElementId>,
        label: &'static str,
        glyph: Option<IconName>,
        variant: ButtonVariant,
        cx: &App,
    ) -> Stateful<Div> {
        Self::styled(id, label, glyph, variant, ButtonSize::Compact, cx)
    }

    pub fn styled(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        glyph: Option<IconName>,
        variant: ButtonVariant,
        size: ButtonSize,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (background, hover_bg, active_bg, foreground, icon_color, border, hover_border) =
            match variant {
                ButtonVariant::Primary => (
                    theme.primary,
                    theme.primary.opacity(0.90),
                    theme.primary.opacity(0.80),
                    theme.primary_foreground,
                    theme.primary_foreground,
                    theme.primary,
                    theme.ring,
                ),
                ButtonVariant::Secondary => (
                    theme.popover,
                    theme.popover.opacity(0.85),
                    theme.background,
                    theme.foreground,
                    theme.secondary_foreground,
                    theme.border,
                    theme.ring,
                ),
                ButtonVariant::Ghost => (
                    Hsla::transparent_black(),
                    theme.popover,
                    theme.popover.opacity(0.75),
                    theme.foreground,
                    theme.secondary_foreground,
                    Hsla::transparent_black(),
                    theme.border,
                ),
                ButtonVariant::Danger => (
                    theme.danger.opacity(0.10),
                    theme.danger.opacity(0.18),
                    theme.danger.opacity(0.26),
                    theme.danger,
                    theme.danger,
                    theme.danger.opacity(0.55),
                    theme.danger,
                ),
            };
        let (height, pad_x, font_size, radius, gap) = match size {
            ButtonSize::Standard => (
                CONTROL_HEIGHT,
                CONTROL_PADDING_X,
                CONTROL_FONT_SIZE,
                CONTROL_RADIUS,
                SPACE_SM,
            ),
            ButtonSize::Compact => (
                TOOLBAR_CONTROL_HEIGHT,
                TOOLBAR_CONTROL_PADDING_X,
                px(12.0),
                RADIUS_SM,
                SPACE_XS,
            ),
        };
        let focus = theme.ring;
        let label = label.into();
        let has_label = !label.is_empty();
        row()
            .id(id.into())
            .h(height)
            .min_w(height)
            .px(pad_x)
            .gap(gap)
            .flex_shrink_0()
            .justify_center()
            .rounded(radius)
            .border(HAIRLINE)
            .border_color(border)
            .bg(background)
            .text_size(font_size)
            .text_color(foreground)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg).border_color(hover_border))
            .active(move |style| style.bg(active_bg))
            .focus_visible(move |style| style.border(FOCUS_RING_WIDTH).border_color(focus))
            .children(glyph.map(|glyph| icon(glyph, icon_color)))
            .when(has_label, |btn| btn.child(label))
    }
}
