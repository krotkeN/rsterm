//! Figma Theme and Metrics variables from `WorkspaceMain` (5:2),
//! backed by the data-driven `ChromePalette` definitions in `rsterm::domain::theme`.

use gpui_kit::{Pixels, px};
pub use rsterm::domain::theme::{
    ChromePalette as Colors, RSTERM_DARK_CHROME as DARK, RSTERM_LIGHT_CHROME as LIGHT,
};

pub const SPACE_XS: Pixels = px(4.0);
pub const SPACE_SM: Pixels = px(8.0);
pub const SPACE_MD: Pixels = px(12.0);
pub const SPACE_LG: Pixels = px(16.0);
pub const RADIUS_SM: Pixels = px(4.0);
pub const RADIUS_MD: Pixels = px(6.0);
pub const RADIUS_LG: Pixels = px(8.0);
