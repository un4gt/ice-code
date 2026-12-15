//! Usage snapshots from the provider histories on this environment.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use ice::{config::ConfigFile, environment::EnvironmentIdentity};
use serde::{Deserialize, Serialize};

mod archive;
mod cache;
mod opencode;
mod pricing;
mod sources;
mod transcript;

#[cfg(test)]
mod tests;

pub use pricing::{PriceOverride, PriceTable, Totals};

const MILLIS_PER_DAY: i64 = 86_400_000;
const RETENTION_MS: i64 = 92 * MILLIS_PER_DAY;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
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
    pub const ALL: [Self; 8] = [
        Self::Codex,
        Self::Claude,
        Self::Grok,
        Self::Cursor,
        Self::OpenCode,
        Self::Antigravity,
        Self::Pi,
        Self::Muse,
    ];
    pub const READERS: [Self; 5] = [
        Self::Codex,
        Self::Claude,
        Self::OpenCode,
        Self::Antigravity,
        Self::Pi,
    ];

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
    fn from_tier(value: &str) -> Self {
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
    fn new(provider: Provider, at: i64, model: &str, session: &str) -> Self {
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

    fn contributes(&self) -> bool {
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

#[derive(Default)]
pub(crate) struct Service {
    cache: Mutex<Option<cache::Cache>>,
    prices: Mutex<Option<CachedPrices>>,
    rates_refresh: tokio::sync::Mutex<()>,
}

struct CachedPrices {
    modified: Option<SystemTime>,
    table: Arc<PriceTable>,
}

impl Service {
    pub(crate) fn snapshot(
        &self,
        userdata: &Path,
        config: &ConfigFile,
        environment: &EnvironmentIdentity,
        used: &BTreeSet<String>,
        include_other: bool,
        refresh: bool,
    ) -> io::Result<Snapshot> {
        let mut state = self
            .cache
            .lock()
            .map_err(|_| io::Error::other("Usage cache lock was poisoned"))?;
        if state.is_none() {
            *state = Some(cache::Cache::open(userdata)?);
        }
        let cache = state
            .as_mut()
            .ok_or_else(|| io::Error::other("Usage cache unavailable"))?;
        let now = chrono::Utc::now().timestamp_millis();
        let discovered = sources::discover(userdata, config, used, include_other)?;
        if refresh {
            cache.refresh(discovered.sources, now)?;
        } else {
            cache.select_sources(discovered.sources, now);
        }
        let mut snapshot = cache.snapshot(environment.clone());
        let mut providers = discovered.providers;
        for (&provider, records) in &snapshot.records {
            if !records.is_empty() {
                providers.insert(provider);
            }
        }
        snapshot.providers = providers;
        Ok(snapshot)
    }

    pub(crate) async fn refresh_prices(&self, userdata: &Path) -> io::Result<Arc<PriceTable>> {
        let _refresh = self.rates_refresh.lock().await;
        let modified = pricing::modified(userdata);
        if pricing::fresh(modified)
            && let Some(table) = self.remembered_prices(modified)
        {
            return Ok(table);
        }
        let table = pricing::refresh(userdata).await?;
        Ok(self.store_prices(pricing::modified(userdata), table))
    }

    pub(crate) fn cached_prices(&self, userdata: &Path) -> Arc<PriceTable> {
        let modified = pricing::modified(userdata);
        if let Some(table) = self.remembered_prices(modified) {
            return table;
        }
        match pricing::load(userdata) {
            Ok(table) => self.store_prices(modified, table),
            Err(_) => Arc::default(),
        }
    }

    pub(crate) fn price_metadata(&self, userdata: &Path) -> (Option<SystemTime>, bool) {
        let modified = pricing::modified(userdata);
        (modified, pricing::fresh(modified))
    }

    fn remembered_prices(&self, modified: Option<SystemTime>) -> Option<Arc<PriceTable>> {
        let prices = self.prices.lock().ok()?;
        let prices = prices
            .as_ref()
            .filter(|prices| prices.modified == modified)?;
        Some(Arc::clone(&prices.table))
    }

    fn store_prices(&self, modified: Option<SystemTime>, table: PriceTable) -> Arc<PriceTable> {
        let Ok(mut held) = self.prices.lock() else {
            return Arc::new(table);
        };
        if let Some(prices) = held.as_mut()
            && *prices.table == table
        {
            prices.modified = modified;
            return Arc::clone(&prices.table);
        }
        let table = Arc::new(table);
        *held = Some(CachedPrices {
            modified,
            table: Arc::clone(&table),
        });
        table
    }
}

fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing usage storage directory"))?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(contents)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
