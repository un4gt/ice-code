#[cfg(any(test, feature = "test-locale"))]
use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

pub mod common;
mod provider_failure;
pub mod settings;
pub mod updates;
pub mod usage;
pub mod workbench;

static ACTIVE_LOCALE: AtomicU8 = AtomicU8::new(0);

#[cfg(any(test, feature = "test-locale"))]
thread_local! {
    static TEST_LOCALE: Cell<Option<Locale>> = const { Cell::new(None) };
}

pub fn set_active_locale(locale: Locale) {
    #[cfg(any(test, feature = "test-locale"))]
    if TEST_LOCALE.with(Cell::get).is_some() {
        TEST_LOCALE.with(|cell| cell.set(Some(locale)));
        return;
    }
    ACTIVE_LOCALE.store(locale.to_u8(), Ordering::Relaxed);
}

pub fn current() -> Locale {
    #[cfg(any(test, feature = "test-locale"))]
    if let Some(locale) = TEST_LOCALE.with(Cell::get) {
        return locale;
    }
    Locale::from_u8(ACTIVE_LOCALE.load(Ordering::Relaxed))
}

#[cfg(any(test, feature = "test-locale"))]
pub fn isolate_locale_for_test() {
    TEST_LOCALE.with(|cell| {
        if cell.get().is_none() {
            cell.set(Some(Locale::En));
        }
    });
}

pub fn common() -> &'static common::Text {
    current().common()
}

pub fn settings() -> &'static settings::Text {
    current().settings()
}

pub fn providers() -> &'static settings::providers::Text {
    current().providers()
}

pub fn updates() -> &'static updates::Text {
    current().updates()
}

pub fn usage() -> &'static usage::Text {
    current().usage()
}

pub fn workbench() -> &'static workbench::Text {
    current().workbench()
}

pub fn composer() -> &'static workbench::composer::Text {
    current().composer()
}

pub fn panels() -> &'static workbench::panels::Text {
    current().panels()
}

pub fn transcript() -> &'static workbench::transcript::Text {
    current().transcript()
}

#[cfg(any(test, feature = "test-locale"))]
pub struct LocaleGuard {
    previous: Option<Locale>,
}

#[cfg(any(test, feature = "test-locale"))]
impl LocaleGuard {
    pub fn enter(locale: Locale) -> Self {
        let previous = TEST_LOCALE.with(|cell| cell.replace(Some(locale)));
        Self { previous }
    }
}

#[cfg(any(test, feature = "test-locale"))]
impl Drop for LocaleGuard {
    fn drop(&mut self) {
        TEST_LOCALE.with(|cell| cell.set(self.previous));
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[default]
    System,
    En,
    ZhCn,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    En,
    ZhCn,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::System, Self::En, Self::ZhCn];

    pub const fn resolve(self, system: Locale) -> Locale {
        match self {
            Self::System => system,
            Self::En => Locale::En,
            Self::ZhCn => Locale::ZhCn,
        }
    }

    pub fn option_label(self, locale: Locale, system: Locale) -> String {
        match self {
            Self::System => match locale {
                Locale::En => format!("Follow system ({})", system.native_name()),
                Locale::ZhCn => format!("跟随系统（{}）", system.native_name()),
            },
            Self::En => Locale::En.native_name().to_owned(),
            Self::ZhCn => Locale::ZhCn.native_name().to_owned(),
        }
    }
}

impl Locale {
    const fn to_u8(self) -> u8 {
        match self {
            Self::En => 0,
            Self::ZhCn => 1,
        }
    }

    const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::ZhCn,
            _ => Self::En,
        }
    }

    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::ZhCn => "简体中文",
        }
    }

    pub fn from_tag(tag: &str) -> Self {
        let normalized = tag.trim().to_ascii_lowercase();
        if normalized == "zh" || normalized.starts_with("zh-") || normalized.starts_with("zh_") {
            Self::ZhCn
        } else {
            Self::En
        }
    }

    pub const fn common(self) -> &'static common::Text {
        common::text(self)
    }

    pub const fn settings(self) -> &'static settings::Text {
        settings::text(self)
    }

    pub const fn updates(self) -> &'static updates::Text {
        updates::text(self)
    }

    pub const fn usage(self) -> &'static usage::Text {
        usage::text(self)
    }

    pub const fn workbench(self) -> &'static workbench::Text {
        workbench::text(self)
    }

    pub const fn panels(self) -> &'static workbench::panels::Text {
        workbench::panels::text(self)
    }
}

pub fn detect_system_locale() -> Locale {
    sys_locale::get_locale()
        .as_deref()
        .map(Locale::from_tag)
        .unwrap_or(Locale::En)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_from_tag_recognizes_chinese_variants_and_falls_back_to_english() {
        for tag in [
            "zh",
            "zh-CN",
            "zh_CN",
            "zh_CN.UTF-8",
            "zh-Hans-CN",
            "zh-SG",
            "ZH-TW",
            "  zh-cn  ",
        ] {
            assert_eq!(Locale::from_tag(tag), Locale::ZhCn, "tag: {tag}");
        }
        for tag in [
            "",
            "C",
            "POSIX",
            "en",
            "en-US",
            "ja-JP",
            "fr_FR.UTF-8",
            "zho",
        ] {
            assert_eq!(Locale::from_tag(tag), Locale::En, "tag: {tag}");
        }
    }

    #[test]
    fn language_resolves_against_system_locale_and_keeps_native_names() {
        assert_eq!(Language::System.resolve(Locale::En), Locale::En);
        assert_eq!(Language::System.resolve(Locale::ZhCn), Locale::ZhCn);
        assert_eq!(Language::En.resolve(Locale::ZhCn), Locale::En);
        assert_eq!(Language::ZhCn.resolve(Locale::En), Locale::ZhCn);

        assert_eq!(
            Language::System.option_label(Locale::En, Locale::ZhCn),
            "Follow system (简体中文)"
        );
        assert_eq!(
            Language::System.option_label(Locale::ZhCn, Locale::En),
            "跟随系统（English）"
        );
        assert_eq!(
            Language::En.option_label(Locale::ZhCn, Locale::ZhCn),
            "English"
        );
        assert_eq!(
            Language::ZhCn.option_label(Locale::En, Locale::En),
            "简体中文"
        );
    }

    #[test]
    fn active_locale_guard_isolates_thread_and_restores_previous_value() {
        let _reset = LocaleGuard::enter(Locale::En);
        assert_eq!(current(), Locale::En);
        {
            let _zh = LocaleGuard::enter(Locale::ZhCn);
            assert_eq!(current(), Locale::ZhCn);
            assert_eq!(common().settings, "设置");
        }
        assert_eq!(current(), Locale::En);
        assert_eq!(common().settings, "Settings");
    }
}
