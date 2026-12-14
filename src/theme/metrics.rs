//! Standardized desktop control sizing, accessible hit targets, and chrome metrics.
//!
//! All buttons, inputs, icon buttons, steppers, and modal rows pull from these
//! constants so every view shares one cohesive visual rhythm and accessible target floor.

use gpui_kit::{Pixels, px};

use super::tokens::{RADIUS_MD, SPACE_MD, SPACE_SM};

/// 1px hairline border/divider thickness matching the Figma spec.
pub const HAIRLINE: Pixels = px(1.0);

/// Standard height for form, settings, and dialog buttons, inputs, selects, and steppers.
pub const CONTROL_HEIGHT: Pixels = px(34.0);

/// Horizontal padding for standard form, settings, and dialog buttons (`>= 12px`).
pub const CONTROL_PADDING_X: Pixels = SPACE_MD;

/// Readable label text size for standard form, settings, and dialog controls.
pub const CONTROL_FONT_SIZE: Pixels = px(13.0);

/// Uniform corner radius shared by standard buttons, inputs, selects, and segmented controls.
pub const CONTROL_RADIUS: Pixels = RADIUS_MD;

/// Minimum accessible hit target (`28×28px`) for every icon button and compact toolbar action.
pub const ICON_BUTTON_SIZE: Pixels = px(28.0);

/// Minimum height (`28px`) for compact toolbar pills, inline row actions, and filter chips.
pub const TOOLBAR_CONTROL_HEIGHT: Pixels = px(28.0);

/// Horizontal padding for compact toolbar pills and inline row actions.
pub const TOOLBAR_CONTROL_PADDING_X: Pixels = SPACE_SM;

/// Standard Lucide stroke icon size centered inside icon buttons.
pub const ICON_SIZE: Pixels = px(16.0);

/// Height for `PaneHeader` and `SftpPaneHeader` accommodating `28px` icon buttons cleanly.
pub const PANE_HEADER_HEIGHT: Pixels = px(36.0);

/// Comfortable minimum height (`>= 44px`) for every setting row in `SettingsModal`.
pub const SETTING_ROW_MIN_HEIGHT: Pixels = px(48.0);

/// Height of the integrated title and session tab bar.
pub const TITLE_TAB_BAR_HEIGHT: Pixels = px(38.0);

/// Standard height for `BottomNavStrip` and session tabs outside the titlebar.
pub const CHROME_BAR_HEIGHT: Pixels = px(36.0);

/// Height for `StatusBar` ensuring `28px`-adjacent readability and clean vertical centering.
pub const STATUS_BAR_HEIGHT: Pixels = px(26.0);

/// Standard width for `Select` and `Input` controls aligned on the right of `SettingsModal` rows.
pub const SETTINGS_CONTROL_WIDTH: Pixels = px(224.0);

/// Focus ring border width (`2px`) for focused keyboard controls where emphasis is needed.
pub const FOCUS_RING_WIDTH: Pixels = px(2.0);
