use iced::{Color, Element, Length};

use crate::app::style;

pub(in crate::app) fn label<Message: 'static>(
    value: &str,
    color: Color,
    width: Length,
) -> Element<'static, Message> {
    ice_ui::ellipsized::sized_label(value, Some(color), width, style::TEXT_SIZE as f32)
}
