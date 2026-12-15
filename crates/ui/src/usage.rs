//! Shared dashboard preferences and labels used by settings and shortcuts.
use ice::usage::Provider;
use ice_desktop_i18n as i18n;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Day,
    Week,
    #[default]
    Month,
    Quarter,
}

impl Period {
    pub const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Quarter];

    pub fn label(self) -> &'static str {
        let ut = i18n::usage();
        match self {
            Self::Day => ut.period_day,
            Self::Week => ut.period_week,
            Self::Month => ut.period_month,
            Self::Quarter => ut.period_quarter,
        }
    }

    pub fn days(self) -> u8 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }

    pub fn breakdown_label(self) -> &'static str {
        let ut = i18n::usage();
        if self == Self::Day {
            ut.breakdown_hour
        } else {
            ut.breakdown_day
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    #[default]
    #[serde(alias = "limits")]
    Cost,
    Tokens,
}

impl Metric {
    pub const ALL: [Self; 2] = [Self::Cost, Self::Tokens];

    pub fn label(self) -> &'static str {
        let ut = i18n::usage();
        match self {
            Self::Cost => ut.metric_cost,
            Self::Tokens => ut.metric_tokens,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub metric: Metric,
    pub period: Period,
    pub hidden_providers: BTreeSet<Provider>,
}
