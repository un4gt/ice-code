//! Shared runtime typography state for desktop UI controls.

use std::{
    cell::Cell,
    sync::atomic::{AtomicU8, AtomicU32, Ordering},
};

use iced::{Font, font, widget::text};

/// Interface font family choices shared between desktop settings and UI controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontFamily {
    #[default]
    Default,
    SansSerif,
    Serif,
    Monospace,
}

impl FontFamily {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Default => 0,
            Self::SansSerif => 1,
            Self::Serif => 2,
            Self::Monospace => 3,
        }
    }

    const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::SansSerif,
            2 => Self::Serif,
            3 => Self::Monospace,
            _ => Self::Default,
        }
    }

    /// Resolves this family with a specific font weight.
    pub fn with_weight(self, weight: font::Weight) -> Font {
        match self {
            Self::Default => {
                #[cfg(windows)]
                if ui_cjk_mode() {
                    // On Windows with Simplified Chinese, `Microsoft YaHei UI` ships 300/400/700
                    // weights (no 500/600), so map Medium/Semibold/Bold to Weight::Bold (700) to
                    // hit crisp `msyhbd.ttc` glyphs instead of silently falling back to Regular.
                    return match weight {
                        font::Weight::Medium | font::Weight::Semibold | font::Weight::Bold => {
                            Font {
                                weight: font::Weight::Bold,
                                ..Font::with_name("Microsoft YaHei UI")
                            }
                        }
                        _ => Font::with_name("Microsoft YaHei UI"),
                    };
                }
                match weight {
                    font::Weight::Medium => shadcn_iced::font::medium(),
                    font::Weight::Semibold => shadcn_iced::font::semibold(),
                    font::Weight::Bold => shadcn_iced::font::bold(),
                    _ => shadcn_iced::font::sans(),
                }
            }
            Self::SansSerif => Font {
                family: font::Family::SansSerif,
                weight,
                ..Font::DEFAULT
            },
            Self::Serif => Font {
                family: font::Family::Serif,
                weight,
                ..Font::DEFAULT
            },
            Self::Monospace => Font {
                family: font::Family::Monospace,
                weight,
                ..Font::DEFAULT
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct State {
    family: FontFamily,
    scale: f32,
}

static ACTIVE_FAMILY: AtomicU8 = AtomicU8::new(0);
static ACTIVE_SCALE_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static ACTIVE_CJK_MODE: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static THREAD_OVERRIDE: Cell<Option<State>> = const { Cell::new(None) };
    static THREAD_CJK_OVERRIDE: Cell<Option<bool>> = const { Cell::new(None) };
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(0.75, 2.0)
    } else {
        1.0
    }
}

fn current() -> State {
    if let Some(state) = THREAD_OVERRIDE.with(Cell::get) {
        return state;
    }
    State {
        family: FontFamily::from_u8(ACTIVE_FAMILY.load(Ordering::Relaxed)),
        scale: sanitize_scale(f32::from_bits(ACTIVE_SCALE_BITS.load(Ordering::Relaxed))),
    }
}

/// Updates the process-wide interface font family and scale factor.
pub fn set_ui_typography(family: FontFamily, scale: f32) {
    let scale = sanitize_scale(scale);
    ACTIVE_FAMILY.store(family.to_u8(), Ordering::Relaxed);
    ACTIVE_SCALE_BITS.store(scale.to_bits(), Ordering::Relaxed);
}

/// Updates the current thread's interface typography without affecting sibling test threads.
pub fn set_thread_ui_typography(family: FontFamily, scale: f32) {
    let scale = sanitize_scale(scale);
    THREAD_OVERRIDE.with(|cell| cell.set(Some(State { family, scale })));
}

/// Updates the process-wide CJK UI font hint (selects crisp `Microsoft YaHei UI` on Windows).
pub fn set_ui_cjk_mode(enabled: bool) {
    ACTIVE_CJK_MODE.store(if enabled { 2 } else { 1 }, Ordering::Relaxed);
}

/// Updates the current thread's CJK UI font hint without affecting sibling test threads.
pub fn set_thread_ui_cjk_mode(enabled: Option<bool>) {
    THREAD_CJK_OVERRIDE.with(|cell| cell.set(enabled));
}

/// Returns whether the CJK UI font hint is active.
pub fn ui_cjk_mode() -> bool {
    if let Some(enabled) = THREAD_CJK_OVERRIDE.with(Cell::get) {
        return enabled;
    }
    match ACTIVE_CJK_MODE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => ice_desktop_i18n::current() == ice_desktop_i18n::Locale::ZhCn,
    }
}

/// Active interface scale factor (`1.0` at the default UI font size).
pub fn ui_scale() -> f32 {
    current().scale
}

/// Scales a logical pixel size by the active interface scale factor.
pub fn scaled(px: f32) -> f32 {
    px * ui_scale()
}

/// Default interface body text size scaled by the active interface scale factor.
pub fn ui_text_size() -> f32 {
    scaled(crate::DEFAULT_TEXT_SIZE)
}

/// Active interface font family.
pub fn ui_font_family() -> FontFamily {
    current().family
}

/// Active regular interface [`Font`].
pub fn ui_font() -> Font {
    current().family.with_weight(font::Weight::Normal)
}

/// Active medium-weight interface [`Font`].
pub fn ui_font_medium() -> Font {
    current().family.with_weight(font::Weight::Medium)
}

/// Active semibold interface [`Font`].
pub fn ui_font_semibold() -> Font {
    current().family.with_weight(font::Weight::Semibold)
}

/// Creates a [`text::Text`] styled with the active interface font.
pub fn ui_text<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content).font(ui_font())
}
