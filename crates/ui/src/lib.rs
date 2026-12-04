//! Compact desktop UI components layered over `shadcn-iced` primitives.

pub mod ellipsized;
pub mod menu;
pub mod select;

pub use menu::{context_menu, dropdown_menu};

/// Logical pixels per rem. Iced applies the window DPI scale after layout.
pub const fn rem(value: f32) -> f32 {
    12.8 * value
}

/// Default logical font size (in pixels) for compact desktop dropdowns and menus.
/// Matches Settings `TEXT_SM` (`0.875 * 12.8`).
pub const DEFAULT_TEXT_SIZE: f32 = rem(0.875);

pub(crate) fn line_height_px(text_size: f32) -> f32 {
    text_size * 1.3
}

pub(crate) fn icon_size(text_size: f32) -> f32 {
    (text_size * 1.15).round().max(12.0)
}
