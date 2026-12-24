use std::io;

use ice::environment::EnvironmentIdentity;
use ice::usage::{Record, Speed};
use time::Duration;

use super::*;

fn local_source(name: &str) -> Source {
    Source::new(name.to_owned(), Connection::Local, false, None)
}

#[test]
fn sidebar_scope_selects_the_initial_environment_but_keeps_other_choices() {
    let windows = Environment::from_u128(1);
    let wsl = Environment::from_u128(2);
    let sources = || {
        Sources::from([
            (windows, local_source("Windows")),
            (
                wsl,
                Source::new("WSL · Ubuntu".into(), Connection::Offline, false, None),
            ),
        ])
    };
    let mut usage = Usage::default();
    let open = usage.show(sources(), Some(wsl));
    assert!(matches!(open, Action::Task(_)), "no local scan for WSL");
    assert_eq!(usage.environments, BTreeSet::from([wsl]));
    assert_eq!(usage.names().len(), 2);
    assert_eq!(
        controls::environment_label(&usage.environments, &usage.names()),
        "WSL · Ubuntu"
    );
    assert!(
        usage
            .warnings()
            .iter()
            .any(|warning| warning.contains("WSL"))
    );
    assert!(matches!(
        usage.update(Message::Environment(Some(windows))),
        Action::Load { .. }
    ));
    assert_eq!(usage.environments, BTreeSet::from([windows, wsl]));

    let _ = usage.update(Message::Close);
    let _ = usage.show(Sources::from([(windows, local_source("Windows"))]), None);
    assert_eq!(
        controls::environment_label(&usage.environments, &usage.names()),
        "Windows"
    );
    let first = usage.sources[&windows].revision;
    let _ = usage.sync_sources(sources());
    assert_eq!(usage.environments, BTreeSet::from([windows, wsl]));
    assert_eq!(
        usage.sources[&windows].revision, first,
        "connecting WSL must not restart Windows"
    );
    let _ = usage.update(Message::Environment(Some(windows)));
    let _ = usage.sync_sources(sources());
    assert_eq!(usage.environments, BTreeSet::from([wsl]));
    assert!(!usage.refreshing());
}

#[test]
fn local_and_remote_share_partial_first_and_last_hours() {
    use ice_desktop_client::remote::usage::Bucket;
    let now = OffsetDateTime::UNIX_EPOCH + Duration::hours(25) + Duration::minutes(30);
    let first = now - Duration::hours(24);
    let start = first.unix_timestamp() * 1000;
    let end = now.unix_timestamp() * 1000;
    let provider = Provider::Codex;
    let local = Environment::from_u128(1);
    let remote = Environment::from_u128(2);
    let snapshots = BTreeMap::from([(
        local,
        snapshot(
            local,
            vec![
                record(provider, start - 1, 100),
                record(provider, start, 4),
                record(provider, end, 7),
                record(provider, end + 1, 100),
            ],
        ),
    )]);
    let summary = Summary {
        first: first - Duration::minutes(30),
        step: Duration::hours(1),
        length: 25,
        sessions: BTreeMap::from([(provider, 1)]),
        buckets: [0, 24]
            .into_iter()
            .map(|index| Bucket {
                index,
                provider,
                model: "model".into(),
                totals: ice::usage::Totals {
                    tokens: [2, 0, 0, 0],
                    ..Default::default()
                },
            })
            .collect(),
        warnings: vec![],
    };
    let query = Query {
        now,
        period: Period::Day,
        environments: BTreeSet::from([local, remote]),
        hidden: BTreeSet::new(),
        model: None,
    };
    let result = ReportCache::default().build(
        &query,
        &snapshots,
        &BTreeMap::from([(remote, Arc::new(summary))]),
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(result.all.total.processed(), 15);
    assert_eq!(result.all.total.sessions, 2);
    assert_eq!(result.all.buckets[0].total.processed(), 6);
    assert_eq!(result.all.buckets[24].total.processed(), 9);
}

#[test]
fn source_changes_ignore_results_from_the_old_scan() {
    let mut usage = Usage::default();
    let id = Environment::from_u128(1);
    let _ = usage.show(Sources::from([(id, local_source("Windows"))]), None);
    let old = usage.source_revision;
    let _ = usage.sync_sources(Sources::from([(
        id,
        Source::new("Windows".to_owned(), Connection::Local, true, None),
    )]));
    let broad = snapshot(id, vec![record(Provider::Codex, 0, 10)]);
    let _ = usage.update(Message::Cached(
        id,
        old,
        Ok((broad.clone(), Arc::default())),
    ));
    let _ = usage.update(Message::Refreshed(id, old, Ok(broad)));
    let _ = usage.update(Message::RemoteSummary {
        id,
        revision: old,
        cached: false,
        result: Err("previous connection".into()),
    });
    assert!(usage.snapshots.is_empty());
    assert!(usage.sources[&id].error.is_none());
    assert!(usage.refreshing());
}

#[test]
fn remote_filters_keep_distinct_session_counts_across_days_and_models() {
    use ice::usage::Totals;
    use ice_desktop_client::remote::usage::Bucket;

    let bucket = |index, provider, model: &str, input| Bucket {
        index,
        provider,
        model: model.into(),
        totals: Totals {
            tokens: [input, 0, 0, 0],
            ..Totals::default()
        },
    };
    let summary = Summary {
        first: OffsetDateTime::UNIX_EPOCH,
        step: Duration::days(1),
        length: 7,
        buckets: vec![
            bucket(0, Provider::Pi, "a", 3),
            bucket(1, Provider::Pi, "a", 4),
            bucket(1, Provider::Pi, "b", 5),
            bucket(1, Provider::Codex, "a", 15),
        ],
        sessions: BTreeMap::from([(Provider::Pi, 1), (Provider::Codex, 2)]),
        warnings: Vec::new(),
    };
    let local = Environment::from_u128(1);
    let remote = Environment::from_u128(2);
    let mut query = Query {
        period: Period::Week,
        now: OffsetDateTime::UNIX_EPOCH + Duration::days(6),
        environments: BTreeSet::from([remote]),
        hidden: BTreeSet::from([Provider::Codex]),
        model: Some(Model {
            provider: Provider::Pi,
            id: "a".into(),
        }),
    };
    let local_record = Record {
        model: "a".into(),
        ..record(Provider::Pi, 0, 9)
    };
    let snapshots = BTreeMap::from([(local, snapshot(local, vec![local_record]))]);
    let summaries = BTreeMap::from([(remote, Arc::new(summary))]);
    let report = |query: &Query| {
        ReportCache::default().build(
            query,
            &snapshots,
            &summaries,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
    };
    let reports = report(&query);
    assert_eq!(reports.all.total.processed(), 12);
    assert_eq!(reports.all.total.sessions, 1);
    assert_eq!(
        reports.model.map(|(_, report)| report.total.processed()),
        Some(7)
    );
    query.hidden.clear();
    assert_eq!(report(&query).all.total.sessions, 3);
    query.environments.insert(local);
    let combined = report(&query);
    assert_eq!(combined.all.total.processed(), 36);
    assert_eq!(combined.all.total.sessions, 4);
    assert_eq!(combined.environments[&remote].processed(), 27);
    assert_eq!(combined.environments[&local].processed(), 9);
    assert_eq!(combined.all.buckets[0].total.processed(), 12);
    assert_eq!(
        combined.model.map(|(_, report)| report.total.processed()),
        Some(16)
    );
    query.environments.remove(&remote);
    assert_eq!(report(&query).all.total.processed(), 9);
    query.environments.clear();
    assert!(report(&query).all.models.is_empty());
}

#[test]
fn closing_and_reloading_usage_releases_cached_snapshots_and_report_cache() {
    let environment = Environment::from_u128(1);
    let mut usage = Usage::default();
    let _ = usage.show(Sources::from([(environment, local_source("Local"))]), None);
    let at = (usage.now - Duration::hours(1)).unix_timestamp() * 1_000;
    usage.snapshots.insert(
        environment,
        snapshot(environment, vec![record(Provider::Codex, at, 42)]),
    );
    let old_cache = Arc::clone(&usage.report_cache);
    let _ = usage.sync_sources(Sources::new());
    assert!(usage.snapshots.is_empty());
    assert!(!Arc::ptr_eq(&old_cache, &usage.report_cache));

    usage.snapshots.insert(
        environment,
        snapshot(environment, vec![record(Provider::Codex, at, 42)]),
    );
    let before_close = Arc::clone(&usage.report_cache);
    let _ = usage.update(Message::Close);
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
    let _ = usage.show(
        Sources::from([
            (local, local_source("Local")),
            (dev_server, local_source("Dev server")),
        ]),
        None,
    );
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

    let _ = usage.update(Message::OpenFilter(Filter::Environments));
    let _ = usage.update(Message::Environment(None));
    assert!(usage.environments.is_empty());
    let _ = usage.update(Message::Environment(Some(local)));
    assert_eq!(usage.filter, Some(Filter::Environments));
    assert_eq!(
        controls::environment_label(&usage.environments, &usage.names()),
        "Local"
    );

    let _ = usage.update(Message::OpenFilter(Filter::Providers));
    let _ = usage.update(Message::Provider(None));
    assert_eq!(usage.provider_label(), "No providers");
    let _ = usage.update(Message::Provider(Some(Provider::OpenCode)));
    assert_eq!(usage.filter, Some(Filter::Providers));
    assert_eq!(usage.provider_label(), "OpenCode");

    let mut cache = ReportCache::default();
    assert!(report(&mut cache, &usage).all.models.is_empty());
    let _ = usage.update(Message::Environment(Some(dev_server)));
    let filtered = report(&mut cache, &usage).all;
    assert_eq!(
        filtered.active_providers().collect::<Vec<_>>(),
        [Provider::OpenCode]
    );
    assert_eq!(filtered.total.processed(), 12);
    assert_eq!(filtered.total.sessions, 1);

    let _ = usage.update(Message::Environment(None));
    assert!(report(&mut cache, &usage).all.models.is_empty());
    let _ = usage.update(Message::Environment(None));
    let _ = usage.update(Message::Provider(None));
    assert_eq!(
        controls::environment_label(&usage.environments, &usage.names()),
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
    let _ = usage.show(Sources::from([(environment, local_source("Local"))]), None);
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
    let _ = usage.update(Message::Period(Period::Quarter));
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
    let available = data::Environments::from([(env, "Local".to_owned())]);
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
        &usage.summaries,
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
