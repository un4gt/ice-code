//! Compact desktop UI components layered over `shadcn-iced` primitives.

use iced::{Color, Shadow, Vector, border, widget::container};
use shadcn_iced::{menu::menu_tokens, theme::alpha, tokens};

pub type Renderer = iced::Renderer;
pub type Theme = iced::Theme;
pub type Element<'a, Message> = iced::Element<'a, Message, Theme, Renderer>;

pub mod brand;
pub mod motion;
pub mod panels;
pub mod scrolling;
pub mod shortcuts;
pub mod snooze;
pub mod style;
pub mod titlebar;
pub mod usage;
pub mod window;

pub mod breadcrumb;
pub mod button;
pub mod chart;
pub mod ellipsized;
pub mod focus;
pub mod input;
pub mod menu;
pub mod select;
pub mod tooltip;
pub mod typography;

pub use focus::blur_pointer_focus;
pub use menu::{context_menu, dropdown_menu};
pub use tooltip::tooltip;
pub use typography::{
    FontFamily, scaled, set_thread_ui_cjk_mode, set_thread_ui_typography, set_ui_cjk_mode,
    set_ui_typography, ui_cjk_mode, ui_font, ui_font_family, ui_font_medium, ui_font_semibold,
    ui_scale, ui_text, ui_text_size,
};

/// Logical pixels per rem. Iced applies the window DPI scale after layout.
pub const fn rem(value: f32) -> f32 {
    12.8 * value
}

/// Reference size of one interface rem, before the window's DPI transform.
pub const DEFAULT_UI_SIZE: u8 = 14;

/// Compact labels, menu items and settings rows use the web UI's text-sm ratio.
pub const DEFAULT_TEXT_SIZE: f32 = DEFAULT_UI_SIZE as f32 * 0.875;

/// Corner radius for floating menus, select popups, and popover surfaces.
pub const PANEL_RADIUS: f32 = 12.0;

/// Corner radius for compact controls, segmented pills, and menu items.
pub const ITEM_RADIUS: f32 = 6.0;

pub(crate) fn line_height_px(text_size: f32) -> f32 {
    text_size * 1.35
}

pub(crate) fn icon_size(text_size: f32) -> f32 {
    (text_size * 1.15).round().max(12.0)
}

pub(crate) fn is_dark_theme(theme: &Theme) -> bool {
    let bg = tokens(theme).palette.background;
    (0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b) < 0.5
}

/// Restrained floating shadow calibrated for light and dark themes.
pub fn floating_shadow(theme: &Theme) -> Shadow {
    if is_dark_theme(theme) {
        Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.46),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.085),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 20.0,
        }
    }
}

/// Subtle raised shadow for active segmented pills and light-mode raised chips.
pub fn subtle_shadow(theme: &Theme) -> Shadow {
    if is_dark_theme(theme) {
        Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.28),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.05),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        }
    }
}

/// Unified floating surface style (`12px` radius, `1px` hairline border, floating shadow).
pub fn floating_panel(theme: &Theme) -> container::Style {
    let t = menu_tokens(theme);
    let p = t.palette;
    let border_color = if is_dark_theme(theme) {
        alpha(p.foreground, 0.12)
    } else {
        alpha(p.foreground, 0.10)
    };
    container::Style {
        background: Some(p.popover.into()),
        text_color: Some(p.popover_foreground),
        border: border::rounded(PANEL_RADIUS).color(border_color).width(1),
        shadow: floating_shadow(theme),
        snap: false,
    }
}

/// Container style for a compact segmented-control track.
pub fn segmented_track(theme: &Theme) -> container::Style {
    let p = tokens(theme).palette;
    container::Style {
        background: Some(p.muted.into()),
        text_color: Some(p.muted_foreground),
        border: border::rounded(ITEM_RADIUS + 2.0)
            .color(alpha(p.foreground, 0.07))
            .width(1),
        ..container::Style::default()
    }
}

/// Container style for a single item inside a segmented control.
pub fn segmented_item(theme: &Theme, active: bool, hovered: bool) -> container::Style {
    let p = tokens(theme).palette;
    if active {
        container::Style {
            background: Some(p.card.into()),
            text_color: Some(p.foreground),
            border: border::rounded(ITEM_RADIUS)
                .color(alpha(p.foreground, 0.12))
                .width(1),
            shadow: subtle_shadow(theme),
            snap: false,
        }
    } else if hovered {
        container::Style {
            background: Some(alpha(p.foreground, 0.05).into()),
            text_color: Some(p.foreground),
            border: border::rounded(ITEM_RADIUS),
            ..container::Style::default()
        }
    } else {
        container::Style {
            background: None,
            text_color: Some(p.muted_foreground),
            border: border::rounded(ITEM_RADIUS),
            ..container::Style::default()
        }
    }
}

#[cfg(feature = "test-interface")]
pub mod test_interface;
