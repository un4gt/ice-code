use crate::typography;
use ice_desktop_i18n::{self as i18n, Language};
use ice_desktop_platform::notifications;
use ice_ui::style::Appearance;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Preferences {
    pub language: Language,
    pub render_engine: RenderEngine,
    pub log_level: ice::logging::LogLevel,
    pub memory_diagnostics: bool,
    pub appearance: Appearance,
    pub in_app_notifications: bool,
    pub notification_mode: notifications::Mode,
    pub show_details: bool,
    pub animations: bool,
    pub show_timestamps: bool,
    pub show_skills_in_slash_menu: bool,
    pub time_format: TimeFormat,
    pub group_threads: bool,
    pub project_order: ProjectOrder,
    pub working_section: bool,
    pub confirm_unpin: bool,
    pub confirm_archive: bool,
    pub confirm_delete: bool,
    pub auto_settle_threads: bool,
    #[serde(alias = "send_with_enter", deserialize_with = "read_send_shortcut")]
    pub send_shortcut: SendShortcut,
    pub follow_up_behavior: FollowUpBehavior,
    pub chat_width: ChatWidth,
    pub diff_layout: DiffLayout,
    pub typography: typography::Typography,
    pub pull_requests_in_app: bool,
}

impl Preferences {
    pub const DEFAULTS: Self = Self {
        language: Language::System,
        render_engine: RenderEngine::Auto,
        log_level: ice::logging::LogLevel::Info,
        memory_diagnostics: false,
        appearance: Appearance::Light,
        in_app_notifications: false,
        notification_mode: notifications::Mode::Off,
        show_details: true,
        animations: true,
        show_timestamps: false,
        show_skills_in_slash_menu: true,
        time_format: TimeFormat::TwentyFourHour,
        group_threads: false,
        project_order: ProjectOrder::RecentActivity,
        working_section: true,
        confirm_unpin: false,
        confirm_archive: false,
        confirm_delete: true,
        auto_settle_threads: true,
        send_shortcut: SendShortcut::Enter,
        follow_up_behavior: FollowUpBehavior::Steer,
        chat_width: ChatWidth::Comfortable,
        diff_layout: DiffLayout::Unified,
        typography: typography::Typography::DEFAULTS,
        pull_requests_in_app: true,
    };
}

impl Default for Preferences {
    fn default() -> Self {
        Self::DEFAULTS
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RenderEngine {
    Wgpu,
    TinySkia,
    Cpui,
    #[serde(other)]
    Auto,
}

impl RenderEngine {
    pub fn backends(self) -> Option<&'static str> {
        // Keep the settings accessible if the preferred compositor fails to initialize.
        match self {
            Self::Auto => None,
            Self::Wgpu => Some("wgpu,tiny-skia"),
            Self::TinySkia => Some("tiny-skia,wgpu"),
            Self::Cpui => Some("cpui,wgpu,tiny-skia"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TimeFormat {
    TwelveHour,
    TwentyFourHour,
}

impl TimeFormat {
    pub fn clock(self, date: time::OffsetDateTime) -> String {
        let hour = date.hour();
        let minute = date.minute();
        match self {
            Self::TwelveHour => {
                let suffix = if hour >= 12 { "PM" } else { "AM" };
                let hour = if hour.is_multiple_of(12) {
                    12
                } else {
                    hour % 12
                };
                format!("{hour}:{minute:02} {suffix}")
            }
            Self::TwentyFourHour => format!("{hour:02}:{minute:02}"),
        }
    }
}

impl std::fmt::Display for TimeFormat {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::TwelveHour => t.time_12h,
            Self::TwentyFourHour => t.time_24h,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SendShortcut {
    Enter,
    ModEnterMultiline,
    ModEnter,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FollowUpBehavior {
    Queue,
    Steer,
}

impl FollowUpBehavior {
    pub fn resolve(self, can_steer: bool, alternate: bool) -> Self {
        match (can_steer, alternate, self) {
            (false, _, _) => Self::Queue,
            (true, true, Self::Queue) => Self::Steer,
            (true, true, Self::Steer) => Self::Queue,
            _ => self,
        }
    }
}

impl std::fmt::Display for FollowUpBehavior {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::Queue => t.follow_up_queue,
            Self::Steer => t.follow_up_steer,
        })
    }
}

impl SendShortcut {
    pub fn key(self, prompt: &str) -> &'static str {
        match self {
            Self::ModEnter => "Ctrl+Enter",
            Self::ModEnterMultiline if prompt.contains(['\r', '\n']) => "Ctrl+Enter",
            _ => "Enter",
        }
    }

    pub fn alternate_key(self, prompt: &str) -> &'static str {
        if self.key(prompt) == "Enter" {
            "Ctrl+Enter"
        } else {
            "Ctrl+Shift+Enter"
        }
    }

    pub fn submission(
        self,
        prompt: &str,
        running: bool,
        control: bool,
        shift: bool,
    ) -> Option<bool> {
        let requires_control = self.key(prompt) != "Enter";
        if running && control && shift == requires_control {
            Some(true)
        } else if !shift && (control || !requires_control) {
            Some(false)
        } else {
            None
        }
    }
}

impl std::fmt::Display for SendShortcut {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::Enter => t.send_shortcut_enter,
            Self::ModEnterMultiline => t.send_shortcut_multiline,
            Self::ModEnter => t.send_shortcut_always,
        })
    }
}

fn read_send_shortcut<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SendShortcut, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Shortcut(SendShortcut),
        SendWithEnter(bool),
    }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Shortcut(shortcut) => shortcut,
        Stored::SendWithEnter(true) => SendShortcut::Enter,
        Stored::SendWithEnter(false) => SendShortcut::ModEnter,
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ChatWidth {
    Comfortable,
    Wide,
    Full,
}

impl std::fmt::Display for ChatWidth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::Comfortable => t.chat_width_comfortable,
            Self::Wide => t.chat_width_wide,
            Self::Full => t.chat_width_full,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DiffLayout {
    Unified,
    Split,
}

impl std::fmt::Display for DiffLayout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::Unified => t.diff_unified,
            Self::Split => t.diff_split,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum ProjectOrder {
    RecentActivity,
    Name,
}

impl std::fmt::Display for ProjectOrder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::RecentActivity => t.project_order_recent,
            Self::Name => t.project_order_name,
        })
    }
}
