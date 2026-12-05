//! Compact desktop text input layered over `shadcn-iced`.
//!
//! Locks the font size to the desktop scale so narrow windows do not jump to
//! mobile 16px text.

pub use shadcn_iced::input::{Input, style};

/// Creates a compact desktop [`Input`] with fixed desktop font sizing.
pub fn input<'a, Message: Clone + 'a>(placeholder: &str, value: &str) -> Input<'a, Message> {
    shadcn_iced::input::input(placeholder, value)
        .text_size(crate::DEFAULT_TEXT_SIZE)
        .padding([5, 10])
}
