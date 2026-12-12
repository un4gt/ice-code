use std::io;

use ice::environment::EnvironmentIdentity;
use ice_code_server::usage::{Record, Speed};
use time::Duration;

use super::*;

#[test]
fn source_changes_ignore_results_from_the_old_scan() {
    let mut usage = Usage::default();
    let id = Environment::from_u128(1);
    let _ = usage.sync_source_scope(true, None);
    let old = usage.source_revision;
    let _ = usage.sync_source_scope(false, None);
    let broad = snapshot(id, vec![record(Provider::Codex, 0, 10)]);
    let _ = usage.update(
        Message::Cached(old, Ok((broad.clone(), Arc::default()))),
        None,
    );
    let _ = usage.update(Message::Refreshed(old, Ok(broad)), None);
    assert!(usage.snapshots.is_empty());
}

#[test]
fn closing_and_reloading_usage_releases_cached_snapshots_and_report_cache() {
    let environment = Environment::from_u128(1);
    let mut usage = Usage::default();
    usage.available.insert(environment, "Local".into());
    let _ = usage.show(None);
    let at = (usage.now - Duration::hours(1)).unix_timestamp() * 1_000;
    usage.snapshots.insert(
        environment,
        snapshot(environment, vec![record(Provider::Codex, at, 42)]),
    );
    let old_cache = Arc::clone(&usage.report_cache);
    let _ = usage.reload_sources(None);
    assert!(usage.snapshots.is_empty());
    assert!(!Arc::ptr_eq(&old_cache, &usage.report_cache));

    usage.snapshots.insert(
        environment,
        snapshot(environment, vec![record(Provider::Codex, at, 42)]),
    );
    let before_close = Arc::clone(&usage.report_cache);
    let _ = usage.update(Message::Close, None);
    for _ in 0..120 {
        usage.advance_motion(1.0 / 60.0);
        if usage.presence.is_dismissed() {
            break;
        }
    }
    assert!(usage.presence.is_dismissed());
    assert!(usage.snapshots.is_empty());
    assert!(!Arc::ptr_eq(&before_close, &usage.report_cache));
}

#[test]
fn usage_filters_intersect_and_allow_empty_selections() {
    let local = Environment::from_u128(1);
    let dev_server = Environment::from_u128(2);
    let mut usage = Usage::default();
    usage.available.insert(local, "Local".into());
    usage.available.insert(dev_server, "Dev server".into());
    let _ = usage.show(None);
    let at = (usage.now - Duration::hours(2)).unix_timestamp() * 1_000;
    usage.snapshots.insert(
        local,
        snapshot(local, vec![record(Provider::Codex, at, 10)]),
    );
    usage.snapshots.insert(
        dev_server,
        snapshot(
            dev_server,
            vec![
                record(Provider::OpenCode, at, 5),
                record(Provider::OpenCode, at + 1_000, 7),
            ],
        ),
    );

    let _ = usage.update(Message::OpenFilter(Filter::Environments), None);
    let _ = usage.update(Message::Environment(None), None);
    assert!(usage.environments.is_empty());
    let _ = usage.update(Message::Environment(Some(local)), None);
    assert_eq!(usage.filter, Some(Filter::Environments));
    assert_eq!(
        controls::environment_label(&usage.environments, &usage.available),
        "Local"
    );

    let _ = usage.update(Message::OpenFilter(Filter::Providers), None);
    let _ = usage.update(Message::Provider(None), None);
    assert_eq!(usage.provider_label(), "No providers");
    let _ = usage.update(Message::Provider(Some(Provider::OpenCode)), None);
    assert_eq!(usage.filter, Some(Filter::Providers));
    assert_eq!(usage.provider_label(), "OpenCode");

    let mut cache = ReportCache::default();
    assert!(report(&mut cache, &usage).all.models.is_empty());
    let _ = usage.update(Message::Environment(Some(dev_server)), None);
    let filtered = report(&mut cache, &usage).all;
    assert_eq!(
        filtered.active_providers().collect::<Vec<_>>(),
        [Provider::OpenCode]
    );
    assert_eq!(filtered.total.processed(), 12);
    assert_eq!(filtered.total.sessions, 1);

    let _ = usage.update(Message::Environment(None), None);
    assert!(report(&mut cache, &usage).all.models.is_empty());
    let _ = usage.update(Message::Environment(None), None);
    let _ = usage.update(Message::Provider(None), None);
    assert_eq!(
        controls::environment_label(&usage.environments, &usage.available),
        "All environments"
    );
    assert_eq!(usage.provider_label(), "All providers");
    let all = report(&mut cache, &usage).all;
    assert_eq!(all.total.processed(), 22);
    assert_eq!(all.total.sessions, 2);
}

#[test]
fn cached_buckets_add_new_requests_and_replace_edited_usage() {
    let environment = Environment::from_u128(1);
    let mut usage = Usage::default();
    usage.available.insert(environment, "Local".into());
    let _ = usage.show(None);
    let at = (usage.now - Duration::seconds(5)).unix_timestamp() * 1_000;
    let first = record(Provider::Codex, at, 10);
    let next = record(Provider::Codex, at + 1_000, 7);
    usage
        .snapshots
        .insert(environment, snapshot(environment, vec![first.clone()]));
    let mut cache = ReportCache::default();
    assert_eq!(report(&mut cache, &usage).all.total.processed(), 10);

    usage.snapshots.insert(
        environment,
        snapshot(environment, vec![first, next.clone()]),
    );
    let _ = usage.update(Message::Period(Period::Quarter), None);
    let total = report(&mut cache, &usage).all.total;
    assert_eq!(total.processed(), 17);
    assert_eq!(total.sessions, 1);

    usage.snapshots.insert(
        environment,
        snapshot(environment, vec![record(Provider::Codex, at, 4), next]),
    );
    assert_eq!(report(&mut cache, &usage).all.total.processed(), 11);
}

#[test]
fn model_prices_round_trip_and_reject_circular_mappings() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let config = ConfigFile::new(directory.path().join("config.toml"));
    let env = Environment::from_u128(1);
    let available = BTreeMap::from([(env, "Local".to_owned())]);
    let selected = BTreeSet::from([env]);
    let mut prices = prices::Prices::default();
    prices.restore(config.clone());
    prices.open(available.clone(), selected.clone(), Some("a"));
    prices.update(prices::Message::Field(0, 0, "b".into()));
    prices.update(prices::Message::Save);
    let mut loaded = prices::Prices::default();
    loaded.restore(config);
    let saved = loaded.overrides();
    assert_eq!(saved[&env]["a"].map_to.as_deref(), Some("b"));
    loaded.open(available, selected, Some("b"));
    loaded.update(prices::Message::Field(1, 0, "a".into()));
    loaded.update(prices::Message::Save);
    assert_eq!(loaded.overrides(), saved);
    Ok(())
}

fn report(cache: &mut ReportCache, usage: &Usage) -> Reports {
    cache.build(
        &Query {
            period: usage.preferences.period,
            now: usage.now,
            environments: usage.environments.clone(),
            hidden: usage.preferences.hidden_providers.clone(),
            model: usage.model.clone(),
        },
        &usage.snapshots,
        &usage.rate_tables,
        &usage.prices.overrides(),
    )
}

fn snapshot(id: Environment, records: Vec<Record>) -> Snapshot {
    let mut by_provider = BTreeMap::new();
    for record in records {
        by_provider
            .entry(record.provider)
            .or_insert_with(Vec::new)
            .push(record);
    }
    Snapshot {
        environment: EnvironmentIdentity {
            id,
            name: id.to_string(),
        },
        providers: by_provider.keys().copied().collect(),
        records: by_provider
            .into_iter()
            .map(|(provider, records)| (provider, records.into()))
            .collect(),
        sources: Vec::new(),
        scanned_at: None,
        warnings: Vec::new(),
    }
}

fn record(provider: Provider, at: i64, tokens: u64) -> Record {
    Record {
        provider,
        at,
        model: "model".into(),
        rate_model: None,
        session: "session".into(),
        tokens: [tokens, 0, 0, 0],
        reasoning: 0,
        cache_write_1h: 0,
        reported_cost: None,
        speed: Speed::Standard,
        key: None,
    }
}
