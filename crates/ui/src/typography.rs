//! Shared runtime typography state for desktop UI controls.

use std::{
    cell::Cell,
    sync::atomic::{AtomicU8, AtomicU32, Ordering},
};

use iced::{Font, font, widget::text};

#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
struct CjkFont {
    family: &'static str,
    has_medium: bool,
    has_semibold: bool,
    has_bold: bool,
    variable_weight: bool,
}

#[cfg(windows)]
impl CjkFont {
    fn resolve_weight(self, weight: font::Weight) -> font::Weight {
        match weight {
            font::Weight::Medium => {
                if self.has_medium || self.variable_weight {
                    font::Weight::Medium
                } else if self.has_semibold {
                    font::Weight::Semibold
                } else {
                    font::Weight::Bold
                }
            }
            font::Weight::Semibold => {
                if self.has_semibold || self.variable_weight {
                    font::Weight::Semibold
                } else if self.has_medium {
                    font::Weight::Medium
                } else {
                    font::Weight::Bold
                }
            }
            font::Weight::Bold => {
                if self.has_bold {
                    font::Weight::Bold
                } else if self.variable_weight || self.has_semibold {
                    // Variable fonts register only their default weight (400) in fontdb, so
                    // requesting Bold (700) lets cosmic-text's script fallback hijack Han glyphs
                    // into static Microsoft YaHei UI Bold. Semibold (600) stays on the variable
                    // font and renders crisp wght=600 via swash.
                    font::Weight::Semibold
                } else {
                    font::Weight::Bold
                }
            }
            other => other,
        }
    }

    fn font(self, weight: font::Weight) -> Font {
        Font {
            weight: self.resolve_weight(weight),
            ..Font::with_name(self.family)
        }
    }
}

#[cfg(windows)]
fn detect_cjk_font() -> CjkFont {
    use std::sync::OnceLock;

    use iced::advanced::graphics::text::{cosmic_text::fontdb, font_system};

    // Ordered by stroke clarity under grayscale (non-ClearType) rasterization
    // and native multi-weight availability.
    const CANDIDATES: &[&str] = &[
        "PingFang SC",
        "HarmonyOS Sans SC",
        "MiSans",
        "OPPO Sans",
        "Noto Sans SC",
        "Source Han Sans SC",
        "Sarasa UI SC",
        "Microsoft YaHei UI",
    ];

    static RESOLVED: OnceLock<CjkFont> = OnceLock::new();
    *RESOLVED.get_or_init(|| {
        let mut system = font_system()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let raw = system.raw();

        for &candidate in CANDIDATES {
            let mut matched_id = None;
            let mut has_medium = false;
            let mut has_semibold = false;
            let mut has_bold = false;

            for face in raw.db().faces() {
                if face.style != fontdb::Style::Normal {
                    continue;
                }
                if !face
                    .families
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(candidate))
                {
                    continue;
                }
                if matched_id.is_none() || face.weight == fontdb::Weight::NORMAL {
                    matched_id = Some(face.id);
                }
                match face.weight.0 {
                    450..=550 => has_medium = true,
                    551..=650 => has_semibold = true,
                    651..=750 => has_bold = true,
                    _ => {}
                }
            }

            if let Some(id) = matched_id {
                let variable_weight =
                    raw.get_font(id, fontdb::Weight::NORMAL)
                        .is_some_and(|font| {
                            font.as_swash()
                                .variations()
                                .any(|axis| axis.tag().to_be_bytes() == *b"wght")
                        });
                return CjkFont {
                    family: candidate,
                    has_medium,
                    has_semibold,
                    has_bold,
                    variable_weight,
                };
            }
        }

        CjkFont {
            family: "Microsoft YaHei UI",
            has_medium: false,
            has_semibold: false,
            has_bold: true,
            variable_weight: false,
        }
    })
}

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
                    return detect_cjk_font().font(weight);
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

    /// Resolves this family for a specific locale and weight (used for startup/locale-explicit UI).
    pub fn with_locale_weight(
        self,
        locale: ice_desktop_i18n::Locale,
        weight: font::Weight,
    ) -> Font {
        if self != Self::Default {
            return self.with_weight(weight);
        }
        #[cfg(windows)]
        if matches!(locale, ice_desktop_i18n::Locale::ZhCn) {
            return detect_cjk_font().font(weight);
        }
        let _ = locale;
        match weight {
            font::Weight::Medium => shadcn_iced::font::medium(),
            font::Weight::Semibold => shadcn_iced::font::semibold(),
            font::Weight::Bold => shadcn_iced::font::bold(),
            _ => shadcn_iced::font::sans(),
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
        // Keep the full range of interface sizes, including 9px at a 14px baseline.
        scale.clamp(0.5, 2.0)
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
