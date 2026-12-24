//! Usage records, snapshots and pricing shared by clients and collectors.
use crate::{environment::EnvironmentIdentity, provider::ProviderDriver};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

mod pricing;
pub use pricing::{PriceOverride, PriceTable, Totals};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Codex,
    Claude,
    Grok,
    Cursor,
    #[serde(alias = "opencode")]
    OpenCode,
    Antigravity,
    Pi,
    Muse,
    #[serde(rename = "freehand")]
    FreeHand,
    Acp,
}

impl Provider {
    pub const ALL: [Self; 10] = [
        Self::Codex,
        Self::Claude,
        Self::Grok,
        Self::Cursor,
        Self::OpenCode,
        Self::Antigravity,
        Self::Pi,
        Self::Muse,
        Self::FreeHand,
        Self::Acp,
    ];
    pub const READERS: [Self; 7] = [
        Self::Codex,
        Self::Claude,
        Self::OpenCode,
        Self::Antigravity,
        Self::Pi,
        Self::FreeHand,
        Self::Acp,
    ];

    /// Select one authoritative history per driver, even if it also speaks ACP.
    pub fn for_driver(driver: ProviderDriver, command: Option<&str>) -> Self {
        match driver {
            ProviderDriver::Codex => Self::Codex,
            ProviderDriver::Claude => Self::Claude,
            ProviderDriver::OpenCode => Self::OpenCode,
            ProviderDriver::Antigravity => Self::Antigravity,
            ProviderDriver::Pi => Self::Pi,
            ProviderDriver::Acp => {
                let program = command.unwrap_or_default().trim().trim_matches('"');
                let binary = program.rsplit(['/', '\\']).next().unwrap_or_default();
                match binary.to_ascii_lowercase().as_str() {
                    "freehand" | "freehand.exe" | "freehand.cmd" | "freehand.bat" => Self::FreeHand,
                    _ => Self::Acp,
                }
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Grok => "Grok Build",
            Self::Cursor => "Cursor",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::Muse => "Muse Code",
            Self::FreeHand => "FreeHand",
            Self::Acp => "ACP",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Speed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

impl Speed {
    pub fn from_tier(value: &str) -> Self {
        match value {
            "fast" | "priority" => Self::Fast,
            "ultrafast" => Self::Ultrafast,
            _ => Self::Standard,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Record {
    pub provider: Provider,
    pub at: i64,
    pub model: String,
    pub rate_model: Option<String>,
    pub session: String,
    /// Uncached input, cache read, cache write, output (including reasoning).
    pub tokens: [u64; 4],
    pub reasoning: u64,
    pub cache_write_1h: u64,
    pub reported_cost: Option<f64>,
    pub speed: Speed,
    pub key: Option<String>,
}

impl Record {
    pub fn new(provider: Provider, at: i64, model: &str, session: &str) -> Self {
        Self {
            provider,
            at,
            model: model.to_owned(),
            session: session.to_owned(),
            rate_model: None,
            tokens: [0; 4],
            reasoning: 0,
            cache_write_1h: 0,
            reported_cost: None,
            speed: Speed::Standard,
            key: None,
        }
    }

    pub fn contributes(&self) -> bool {
        self.tokens.iter().any(|count| *count > 0)
            || self.reported_cost.is_some_and(|cost| cost > 0.0)
    }
}

#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    pub provider: Provider,
    pub root: PathBuf,
    pub exists: bool,
    pub scanned_files: usize,
    pub skipped_files: usize,
    pub malformed_records: u64,
    pub partial: bool,
    pub records: Arc<[Record]>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub environment: EnvironmentIdentity,
    /// Providers currently in scope for this environment (enabled or with collected usage).
    pub providers: BTreeSet<Provider>,
    /// Records sorted by timestamp within each provider.
    pub records: BTreeMap<Provider, Arc<[Record]>>,
    /// Per-source snapshots preserving real directory identity and scan diagnostics.
    pub sources: Vec<SourceSnapshot>,
    pub scanned_at: Option<i64>,
    pub warnings: Vec<String>,
}
