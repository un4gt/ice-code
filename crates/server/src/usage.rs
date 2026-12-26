//! Usage snapshots from the provider histories on this environment.

use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use ice::{config::ConfigFile, environment::EnvironmentIdentity};

mod archive;
mod cache;
mod opencode;
mod pricing;
mod sources;
mod transcript;
mod workspace;

#[cfg(test)]
mod tests;

pub use ice::usage::{
    PriceOverride, PriceTable, Provider, Record, Snapshot, SourceSnapshot, Speed, Totals,
};

const MILLIS_PER_DAY: i64 = 86_400_000;
const RETENTION_MS: i64 = 92 * MILLIS_PER_DAY;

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
        threads: &ice::orchestration::ThreadIndex,
        include_other: bool,
        refresh: bool,
    ) -> io::Result<Snapshot> {
        let started = std::time::Instant::now();
        tracing::debug!(refresh, include_other, "usage snapshot requested");
        let mut state = self
            .cache
            .lock()
            .map_err(|_| io::Error::other("Usage cache lock was poisoned"))?;
        tracing::trace!(
            wait_ms = started.elapsed().as_millis(),
            loaded = state.is_some(),
            "usage cache locked"
        );
        if state.is_none() {
            *state = Some(cache::Cache::open(userdata)?);
        }
        let cache = state
            .as_mut()
            .ok_or_else(|| io::Error::other("Usage cache unavailable"))?;
        let now = chrono::Utc::now().timestamp_millis();
        let used = cache.workspace.sync(threads)?;
        let discovered = sources::discover(userdata, config, &used, include_other)?;
        tracing::trace!(
            sources = discovered.sources.len(),
            elapsed_ms = started.elapsed().as_millis(),
            "usage sources discovered"
        );
        if refresh {
            cache.refresh(discovered.sources, now)?;
        } else {
            cache.select_sources(discovered.sources, now);
        }
        let mut snapshot = cache.snapshot(environment.clone());
        cache.workspace.include_acp(
            &mut snapshot,
            userdata,
            discovered.acp,
            now - RETENTION_MS,
            threads,
        )?;
        let mut providers = discovered.providers;
        for (&provider, records) in &snapshot.records {
            if !records.is_empty() {
                providers.insert(provider);
            }
        }
        snapshot.providers = providers;
        tracing::debug!(
            providers = snapshot.providers.len(),
            elapsed_ms = started.elapsed().as_millis(),
            "usage snapshot ready"
        );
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
