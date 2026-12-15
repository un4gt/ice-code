use iced::{Color, Element, Length};

use crate::style;

pub fn label<Message: 'static>(
    value: &str,
    color: Color,
    width: Length,
) -> Element<'static, Message> {
    crate::ellipsized::sized_label(value, Some(color), width, style::text_size())
}
