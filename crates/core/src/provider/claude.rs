use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdleCompaction {
    #[default]
    Default,
    OnReturn,
    BeforeCacheExpires,
    Off,
}

impl IdleCompaction {
    pub fn resolve(self, environment: Self) -> Self {
        if self != Self::Default {
            self
        } else if environment != Self::Default {
            environment
        } else {
            Self::OnReturn
        }
    }
}
impl fmt::Display for IdleCompaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Default => "Use default",
            Self::OnReturn => "When you return",
            Self::BeforeCacheExpires => "Before cache expires",
            Self::Off => "Never",
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub home_path: String,
    pub auto_compact_window: String,
    pub idle_compaction: IdleCompaction,
    pub usage_access: bool,
}

impl Settings {
    pub(super) fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Status text also sent to older clients through the provider catalog.
pub const SETUP_REQUIRED: &str = "Claude runtime setup required.";
