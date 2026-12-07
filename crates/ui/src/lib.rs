//! Compact desktop UI components layered over `shadcn-iced` primitives.

pub mod breadcrumb;
pub mod button;
pub mod ellipsized;
pub mod input;
pub mod menu;
pub mod select;
pub mod tooltip;
pub mod typography;

pub use menu::{context_menu, dropdown_menu};
pub use tooltip::tooltip;
pub use typography::{
    FontFamily, scaled, set_thread_ui_typography, set_ui_typography, ui_font, ui_font_family,
    ui_font_medium, ui_font_semibold, ui_scale, ui_text, ui_text_size,
};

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
