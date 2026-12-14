use gpui_kit::*;

use crate::theme::metrics::{
    CONTROL_MD_FONT_SIZE, CONTROL_MD_HEIGHT, CONTROL_MD_PADDING_X, CONTROL_RADIUS,
    CONTROL_SM_FONT_SIZE, CONTROL_SM_HEIGHT, CONTROL_SM_PADDING_X,
};

pub(in crate::ui) trait ControlStyle: Styled + Sized {
    fn control_md(self) -> Self {
        self.h(CONTROL_MD_HEIGHT)
            .px(CONTROL_MD_PADDING_X)
            .py_0()
            .rounded(CONTROL_RADIUS)
            .text_size(CONTROL_MD_FONT_SIZE)
    }

    fn control_sm(self) -> Self {
        self.h(CONTROL_SM_HEIGHT)
            .px(CONTROL_SM_PADDING_X)
            .py_0()
            .rounded(CONTROL_RADIUS)
            .text_size(CONTROL_SM_FONT_SIZE)
    }
}

impl<T: Styled> ControlStyle for T {}
