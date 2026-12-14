//! Standardized desktop control sizing, accessible hit targets, and chrome metrics.
//!
//! All buttons, inputs, icon buttons, steppers, and modal rows pull from these
//! constants so every view shares one cohesive visual rhythm and accessible target floor.

use gpui_kit::{Pixels, px};

use super::tokens::{RADIUS_MD, RADIUS_SM, SPACE_MD};

/// 1px hairline border/divider thickness matching the Figma spec.
pub const HAIRLINE: Pixels = px(1.0);

/// Standard height for form, settings, and dialog buttons, inputs, selects, and steppers.
pub const CONTROL_MD_HEIGHT: Pixels = px(34.0);

pub const CONTROL_MD_PADDING_X: Pixels = SPACE_MD;

pub const CONTROL_MD_FONT_SIZE: Pixels = px(13.0);

/// Uniform corner radius shared by standard buttons, inputs, selects, and segmented controls.
pub const CONTROL_RADIUS: Pixels = RADIUS_MD;

/// Square icon controls use a 16px glyph and the 4px icon radius.
pub const ICON_BUTTON_SIZE: Pixels = px(28.0);
pub const ICON_BUTTON_RADIUS: Pixels = RADIUS_SM;

/// Sidebar controls and inline confirmations.
pub const CONTROL_SM_HEIGHT: Pixels = px(30.0);
pub const CONTROL_SM_PADDING_X: Pixels = px(10.0);
pub const CONTROL_SM_FONT_SIZE: Pixels = px(12.0);

/// Command rows share the same dimensions in context and overflow menus.
pub const MENU_ITEM_HEIGHT: Pixels = px(32.0);
pub const MENU_PADDING_X: Pixels = CONTROL_SM_PADDING_X;
pub const MENU_MIN_WIDTH: Pixels = px(196.0);

/// Standard Lucide stroke icon size centered inside icon buttons.
pub const ICON_SIZE: Pixels = px(16.0);

/// Shared top header strip height across `HostSidebar`, `TerminalPane`, and `SftpPane`
/// so the `1px` `border/subtle` hairline runs continuously across the entire window.
pub const PANE_HEADER_HEIGHT: Pixels = px(38.0);

/// Identical hit-target width/height (`5px`) for horizontal and vertical pane resize handles.
pub const PANE_RESIZE_HANDLE_WIDTH: Pixels = px(rsterm::domain::settings::PANE_RESIZE_HANDLE_WIDTH);

/// Comfortable minimum height (`>= 44px`) for every setting row in `SettingsModal`.
pub const SETTING_ROW_MIN_HEIGHT: Pixels = px(48.0);

/// Height of the integrated title and session tab bar.
pub const TITLE_TAB_BAR_HEIGHT: Pixels = px(38.0);

/// Standard height for `BottomNavStrip` and session tabs outside the titlebar.
pub const CHROME_BAR_HEIGHT: Pixels = px(36.0);

/// Height for `StatusBar` including the compact tunnel control and the divider.
pub const STATUS_BAR_HEIGHT: Pixels = px(32.0);

/// Standard width for `Select` and `Input` controls aligned on the right of `SettingsModal` rows.
pub const SETTINGS_CONTROL_WIDTH: Pixels = px(224.0);

/// Focus ring border width (`2px`) for focused keyboard controls where emphasis is needed.
pub const FOCUS_RING_WIDTH: Pixels = px(2.0);
