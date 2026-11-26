use std::collections::{BTreeMap, BTreeSet};

use iced::{Color, color};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::{Metric, Period, style::Colors};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::app) enum Environment {
    Local,
    DevServer,
    Laptop,
}

impl Environment {
    pub(super) const ALL: [Self; 3] = [Self::Local, Self::DevServer, Self::Laptop];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::DevServer => "Dev server",
            Self::Laptop => "Laptop",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app) enum Provider {
    Codex,
    Claude,
    Grok,
    Cursor,
    OpenCode,
    Antigravity,
    Pi,
    Muse,
}

impl Provider {
    pub(super) const ALL: [Self; 8] = [
        Self::Codex,
        Self::Claude,
        Self::Grok,
        Self::Cursor,
        Self::OpenCode,
        Self::Antigravity,
        Self::Pi,
        Self::Muse,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Grok => "Grok Build",
            Self::Cursor => "Cursor",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::Muse => "Muse Code",
        }
    }

    pub(super) fn color(self, cs: Colors) -> Color {
        match self {
            Self::Codex => cs.text,
            Self::Claude => color!(0xd97757),
            Self::Grok => mix(cs.text, cs.background, 0.72),
            Self::Cursor => color!(0x8b8b8b),
            Self::OpenCode => color!(0x5b9bbd),
            Self::Antigravity => color!(0x8c7bd1),
            Self::Pi => color!(0x4d9f8a),
            Self::Muse => color!(0x0866ff),
        }
    }
}

pub(super) fn mix(ink: Color, background: Color, amount: f32) -> Color {
    Color::from_rgb(
        background.r + (ink.r - background.r) * amount,
        background.g + (ink.g - background.g) * amount,
        background.b + (ink.b - background.b) * amount,
    )
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::app) struct Model {
    pub(super) provider: Provider,
    pub(super) id: &'static str,
}

pub(super) const TOKEN_TYPES: [&str; 4] = ["Input", "Cache read", "Cache write", "Output"];
pub(super) const COST_TYPES: [&str; 5] = ["Input", "Cache read", "Cache write", "Output", "Other"];
pub(super) const SPEEDS: [&str; 3] = ["Standard", "Fast", "Ultrafast"];

#[derive(Clone, Copy, Default)]
pub(super) struct Totals {
    pub(super) tokens: [u64; 4],
    pub(super) cost_by_type: [f64; 5],
    pub(super) cost_by_speed: [f64; 3],
    pub(super) cache_savings: f64,
    pub(super) premium: f64,
    pub(super) unpriced_tokens: u64,
    pub(super) sessions: u64,
}

impl Totals {
    fn add(&mut self, other: Self) {
        for (total, value) in self.tokens.iter_mut().zip(other.tokens) {
            *total += value;
        }
        for (total, value) in self.cost_by_type.iter_mut().zip(other.cost_by_type) {
            *total += value;
        }
        for (total, value) in self.cost_by_speed.iter_mut().zip(other.cost_by_speed) {
            *total += value;
        }
        self.cache_savings += other.cache_savings;
        self.premium += other.premium;
        self.unpriced_tokens += other.unpriced_tokens;
        self.sessions += other.sessions;
    }

    pub(super) fn processed(self) -> u64 {
        self.tokens.iter().sum()
    }

    pub(super) fn cost(self) -> f64 {
        self.cost_by_type.iter().sum()
    }

    pub(super) fn is_unpriced(self) -> bool {
        self.unpriced_tokens > 0 && self.unpriced_tokens == self.processed()
    }

    pub(super) fn value(self, metric: Metric) -> f64 {
        match metric {
            Metric::Cost => self.cost(),
            Metric::Tokens => self.processed() as f64,
            Metric::Limits => 0.0,
        }
    }
}

pub(super) struct Bucket {
    pub(super) at: OffsetDateTime,
    pub(super) total: Totals,
    pub(super) providers: [Totals; Provider::ALL.len()],
}

pub(super) struct Report {
    pub(super) total: Totals,
    pub(super) providers: [Totals; Provider::ALL.len()],
    pub(super) models: BTreeMap<Model, Totals>,
    pub(super) buckets: Vec<Bucket>,
}

impl Report {
    pub(super) fn new(
        period: Period,
        now: OffsetDateTime,
        environments: &BTreeSet<Environment>,
        hidden: &BTreeSet<Provider>,
        model_filter: Option<Model>,
    ) -> Self {
        let mut report = Self {
            total: Totals::default(),
            providers: [Totals::default(); Provider::ALL.len()],
            models: BTreeMap::new(),
            buckets: Vec::new(),
        };
        let fixtures: Vec<_> = SAMPLES
            .iter()
            .enumerate()
            .filter(|(_, sample)| {
                environments.contains(&sample.environment)
                    && !hidden.contains(&sample.model.provider)
                    && model_filter.is_none_or(|model| model == sample.model)
            })
            .collect();
        let hourly = period == Period::Day;
        let count = if hourly {
            24
        } else {
            usize::from(period.days())
        };
        for age in (0..count).rev() {
            let at = now
                - if hourly {
                    Duration::hours(age as i64)
                } else {
                    Duration::days(age as i64)
                };
            let mut bucket = Bucket {
                at,
                total: Totals::default(),
                providers: [Totals::default(); Provider::ALL.len()],
            };
            for &(index, sample) in &fixtures {
                let value = sample.at(age, index, hourly);
                if value.processed() == 0 {
                    continue;
                }
                let slot = sample.model.provider as usize;
                bucket.providers[slot].add(value);
                bucket.total.add(value);
                report.providers[slot].add(value);
                report.models.entry(sample.model).or_default().add(value);
            }
            report.total.add(bucket.total);
            report.buckets.push(bucket);
        }
        report
    }

    pub(super) fn active_providers(&self) -> impl Iterator<Item = Provider> + '_ {
        Provider::ALL
            .into_iter()
            .filter(|provider| self.providers[*provider as usize].processed() > 0)
    }
}

struct Sample {
    environment: Environment,
    model: Model,
    tokens: u64,
    cost: f64,
}

impl Sample {
    const fn new(
        environment: Environment,
        provider: Provider,
        id: &'static str,
        tokens: u64,
        cost: f64,
    ) -> Self {
        Self {
            environment,
            model: Model { provider, id },
            tokens,
            cost,
        }
    }

    fn at(&self, age: usize, index: usize, hourly: bool) -> Totals {
        const ACTIVITY: [u64; 28] = [
            18, 54, 26, 83, 44, 0, 19, 66, 104, 31, 52, 67, 13, 4, 28, 79, 38, 21, 130, 71, 0, 14,
            45, 88, 47, 9, 59, 33,
        ];
        let phase = age + index * 7 + age / ACTIVITY.len() * 5;
        let activity = ACTIVITY[phase % ACTIVITY.len()];
        let divisor = if hourly { 1_200 } else { 100 };
        let tokens = self.tokens * activity / divisor;
        let cost = self.cost * activity as f64 / divisor as f64;
        let cache_write = if self.model.provider == Provider::Claude {
            tokens / 12
        } else {
            0
        };
        let cache_read = tokens * (59 + index as u64 % 20) / 100;
        let output = tokens / 18;
        let other = if self.model.provider == Provider::Cursor {
            cost * 0.14
        } else {
            0.0
        };
        let fast_share = if self.model.provider == Provider::Codex {
            0.24
        } else {
            0.0
        };
        let ultra_share = if self.model.provider == Provider::Claude {
            0.09
        } else {
            0.0
        };
        let cache_cost = if cache_write > 0 { cost * 0.11 } else { 0.0 };
        Totals {
            tokens: [
                tokens - cache_read - cache_write - output,
                cache_read,
                cache_write,
                output,
            ],
            cost_by_type: [
                cost * 0.37,
                cost * 0.09,
                cache_cost,
                cost * 0.54 - cache_cost - other,
                other,
            ],
            cost_by_speed: [
                cost * (1.0 - fast_share - ultra_share),
                cost * fast_share,
                cost * ultra_share,
            ],
            cache_savings: cost * 0.42,
            premium: cost * (fast_share * 0.42 + ultra_share * 0.60),
            unpriced_tokens: if self.cost == 0.0 { tokens } else { 0 },
            sessions: if tokens == 0 {
                0
            } else {
                (tokens / 185_000).max(1)
            },
        }
    }
}

use Environment::{DevServer, Laptop, Local};
use Provider::{Claude, Codex, Cursor, OpenCode, Pi};

const SAMPLES: &[Sample] = &[
    Sample::new(Local, Codex, "gpt-6.2-sol", 3_800_000, 7.10),
    Sample::new(Local, Codex, "gpt-5.4", 1_550_000, 3.0),
    Sample::new(Local, Claude, "claude-opus-4-8", 1_400_000, 7.8),
    Sample::new(Local, Cursor, "composer-2", 1_060_000, 0.9),
    Sample::new(DevServer, Codex, "gpt-6.2-sol", 2_450_000, 4.40),
    Sample::new(DevServer, Claude, "claude-sonnet-4-6", 1_900_000, 4.20),
    Sample::new(DevServer, OpenCode, "deepseek-v4-pro", 560_000, 0.52),
    Sample::new(DevServer, Pi, "local/qwen3-coder", 240_000, 0.0),
    Sample::new(Laptop, Codex, "gpt-5.4-mini", 780_000, 0.78),
    Sample::new(Laptop, Claude, "claude-sonnet-4-6", 840_000, 2.0),
    Sample::new(Laptop, Cursor, "composer-2", 490_000, 0.43),
];
