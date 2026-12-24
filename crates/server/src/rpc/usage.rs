//! WebSocket RPC handlers for local usage summaries and model pricing rates.

use std::{
    collections::{BTreeMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Instant, SystemTime},
};

use chrono::{DateTime, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use ice::orchestration::timestamp;
use ice::usage::PriceOverride;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    ServerState,
    local::Session,
    usage::{PriceTable, Provider, Snapshot, SourceSnapshot, Totals},
};

use super::commands::decode;

const USAGE_CONTRACT_VERSION: u32 = 6;
const PROVISIONAL_FRESH_MS: i64 = 15_000;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    model: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    include: Option<Vec<ModelSelector>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exclude: Option<Vec<ModelSelector>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageSummaryInput {
    since_day: String,
    until_day: String,
    time_zone: String,
    resolution: Option<String>,
    since_time: Option<String>,
    until_time: Option<String>,
    #[serde(default)]
    await_refresh: bool,
    #[serde(default)]
    provisional: bool,
    model_filter: Option<ModelFilter>,
    price_overrides: Option<BTreeMap<String, PriceOverride>>,
}

pub(crate) async fn get_summary(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: UsageSummaryInput = decode(payload)?;
    let since_day = parse_day(&input.since_day, "sinceDay")?;
    let until_day = parse_day(&input.until_day, "untilDay")?;
    if since_day > until_day {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sinceDay must not be after untilDay",
        ));
    }
    let time_zone = input.time_zone.trim();
    if time_zone.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "timeZone cannot be empty",
        ));
    }
    let tz = parse_time_zone(time_zone)?;
    let hourly = match input.resolution.as_deref() {
        None | Some("day") => false,
        Some("hour") => true,
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "resolution must be 'day' or 'hour'",
            ));
        }
    };
    let since_ms = input
        .since_time
        .as_deref()
        .map(|raw| parse_iso_ms(raw, "sinceTime"))
        .transpose()?;
    let until_ms = input
        .until_time
        .as_deref()
        .map(|raw| parse_iso_ms(raw, "untilTime"))
        .transpose()?;

    let session = Session(Arc::clone(&state.orchestration));
    let provisional = input.provisional && !input.await_refresh;
    let refresh_scan = !provisional;
    let started = Instant::now();
    let scan_session = session.clone();
    let snapshot = actix_web::web::block(move || scan_session.usage(refresh_scan))
        .await
        .map_err(io::Error::other)??;
    let scan_duration_ms = started.elapsed().as_millis() as u64;

    let now_ms = Utc::now().timestamp_millis();
    let mark_refreshing = provisional
        && snapshot
            .scanned_at
            .is_none_or(|scanned| now_ms.saturating_sub(scanned) > PROVISIONAL_FRESH_MS);

    let mut prices = session.cached_usage_prices();
    if prices.is_empty()
        && !provisional
        && let Ok(refreshed) = session.refresh_usage_prices().await
    {
        prices = refreshed;
    }

    let pricing = pricing_json(&session, &prices);

    Ok(build_summary(
        &snapshot,
        &prices,
        pricing,
        SummaryWindow {
            since_day,
            until_day,
            since_day_raw: &input.since_day,
            until_day_raw: &input.until_day,
            time_zone,
            tz,
            hourly,
            since_ms,
            until_ms,
            model_filter: input.model_filter.as_ref(),
            price_overrides: input.price_overrides.as_ref(),
            scan_duration_ms,
            mark_refreshing,
        },
    ))
}

pub(super) async fn refresh_rates(state: &ServerState) -> io::Result<Value> {
    let session = Session(Arc::clone(&state.orchestration));
    let prices = match session.refresh_usage_prices().await {
        Ok(table) => table,
        Err(_) => session.cached_usage_prices(),
    };
    Ok(pricing_json(&session, &prices))
}

struct SummaryWindow<'a> {
    since_day: NaiveDate,
    until_day: NaiveDate,
    since_day_raw: &'a str,
    until_day_raw: &'a str,
    time_zone: &'a str,
    tz: Tz,
    hourly: bool,
    since_ms: Option<i64>,
    until_ms: Option<i64>,
    model_filter: Option<&'a ModelFilter>,
    price_overrides: Option<&'a BTreeMap<String, PriceOverride>>,
    scan_duration_ms: u64,
    mark_refreshing: bool,
}

#[derive(Default)]
struct BucketAccumulator {
    totals: Totals,
    records: u64,
    unpriced_records: u64,
    provider_reported_records: u64,
    model_priced_records: u64,
    sessions: HashSet<String>,
}

fn build_summary(
    snapshot: &Snapshot,
    prices: &PriceTable,
    pricing: Value,
    window: SummaryWindow<'_>,
) -> Value {
    let fallback_sources: Vec<SourceSnapshot>;
    let source_list: &[SourceSnapshot] = if !snapshot.sources.is_empty() {
        &snapshot.sources
    } else {
        fallback_sources = fallback_sources_from_snapshot(snapshot);
        &fallback_sources
    };

    let mut buckets: BTreeMap<
        (String, Option<String>, Provider, String, String),
        BucketAccumulator,
    > = BTreeMap::new();
    let mut source_sessions: Vec<HashSet<String>> = vec![HashSet::new(); source_list.len()];

    for (source_idx, source) in source_list.iter().enumerate() {
        let provider_key = provider_wire_name(source.provider);
        let source_path = source_home_path(source);
        for record in source.records.iter() {
            if let Some(since_ms) = window.since_ms
                && record.at < since_ms
            {
                continue;
            }
            if let Some(until_ms) = window.until_ms
                && record.at > until_ms
            {
                continue;
            }
            if let Some(filter) = window.model_filter
                && !matches_model_filter(filter, provider_key, &record.model)
            {
                continue;
            }
            let Some((day_date, day, hour_start)) =
                bucket_timestamp(record.at, window.tz, window.hourly)
            else {
                continue;
            };
            if day_date < window.since_day || day_date > window.until_day {
                continue;
            }
            let (model, custom) = PriceOverride::resolve(
                window.price_overrides,
                normalize_model_label(&record.model),
            );
            let priced = prices.price(record, model, custom);
            let entry = buckets
                .entry((
                    day,
                    hour_start,
                    source.provider,
                    source_path.clone(),
                    model.to_owned(),
                ))
                .or_default();
            entry.totals.add(priced);
            entry.records = entry.records.saturating_add(1);
            if priced.is_unpriced() {
                entry.unpriced_records = entry.unpriced_records.saturating_add(1);
            } else if record.reported_cost.is_some() && custom.is_none() {
                entry.provider_reported_records = entry.provider_reported_records.saturating_add(1);
            } else {
                entry.model_priced_records = entry.model_priced_records.saturating_add(1);
            }
            if !record.session.is_empty() {
                entry.sessions.insert(record.session.clone());
                source_sessions[source_idx].insert(record.session.clone());
            }
        }
    }

    let bucket_values: Vec<Value> = buckets
        .into_iter()
        .map(|((day, hour_start, provider, source_path, model), acc)| {
            let cost_source = if acc.provider_reported_records > 0
                && acc.model_priced_records == 0
                && acc.unpriced_records == 0
            {
                "providerReported"
            } else if acc.provider_reported_records > 0 || acc.model_priced_records > 0 {
                "modelPriced"
            } else {
                "unpriced"
            };
            let mut bucket = json!({
                "day": day,
                "provider": provider_wire_name(provider),
                "model": model,
                "sourcePath": source_path,
                "totals": {
                    "uncachedInputTokens": acc.totals.tokens[0],
                    "cachedInputTokens": acc.totals.tokens[1],
                    "cacheCreationTokens": acc.totals.tokens[2],
                    "outputTokens": acc.totals.tokens[3],
                    "reasoningTokens": acc.totals.reasoning,
                },
                "costUsd": sanitize_f64(acc.totals.cost()),
                "cacheSavingsUsd": sanitize_f64(acc.totals.cache_savings),
                "categoryCostUsd": {
                    "input": sanitize_f64(acc.totals.cost_by_type[0]),
                    "cacheRead": sanitize_f64(acc.totals.cost_by_type[1]),
                    "cacheWrite": sanitize_f64(acc.totals.cost_by_type[2]),
                    "output": sanitize_f64(acc.totals.cost_by_type[3]),
                },
                "costSource": cost_source,
                "records": acc.records,
                "unpricedRecords": acc.unpriced_records,
                "unpricedTokens": acc.totals.unpriced_tokens,
                "sessions": acc.sessions.len(),
            });
            if let Some(hour) = hour_start {
                bucket["hourStart"] = json!(hour);
            }
            if acc.totals.cost_by_speed[1] > 0.0 {
                bucket["fastCostUsd"] = json!(sanitize_f64(acc.totals.cost_by_speed[1]));
            }
            if acc.totals.cost_by_speed[2] > 0.0 {
                bucket["ultrafastCostUsd"] = json!(sanitize_f64(acc.totals.cost_by_speed[2]));
            }
            if acc.totals.premium > 0.0 {
                bucket["speedPremiumUsd"] = json!(sanitize_f64(acc.totals.premium));
            }
            bucket
        })
        .collect();

    let host_id = stable_host_id(&snapshot.environment.id);
    let warning_message = snapshot
        .warnings
        .first()
        .map(|w| w.trim())
        .filter(|w| !w.is_empty());

    let sources: Vec<Value> = source_list
        .iter()
        .enumerate()
        .map(|(idx, source)| {
            let provider_key = provider_wire_name(source.provider);
            let resolved_home_path = source_home_path(source);
            let volume_id = volume_id_for_path(&source.root);
            let status = source_status(source);
            let message = match status {
                "partial" | "failed" => warning_message.map(str::to_owned).or_else(|| {
                    if source.skipped_files > 0 {
                        Some(format!(
                            "Could not read {} {} history file(s).",
                            source.skipped_files,
                            source.provider.label()
                        ))
                    } else if source.malformed_records > 0 {
                        Some(format!(
                            "Skipped {} malformed {} record(s).",
                            source.malformed_records,
                            source.provider.label()
                        ))
                    } else {
                        None
                    }
                }),
                _ => None,
            };
            let mut entry = json!({
                "fingerprint": {
                    "hostId": host_id,
                    "provider": provider_key,
                    "resolvedHomePath": resolved_home_path,
                    "volumeId": volume_id,
                },
                "status": status,
                "scannedFiles": source.scanned_files,
                "skippedFiles": source.skipped_files,
                "malformedRecords": source.malformed_records,
                "distinctSessions": source_sessions[idx].len(),
                "message": message,
            });
            if window.mark_refreshing {
                entry["refreshing"] = json!(true);
            }
            entry
        })
        .collect();

    let mut summary = json!({
        "contractVersion": USAGE_CONTRACT_VERSION,
        "readAt": timestamp(),
        "timeZone": window.time_zone,
        "sinceDay": window.since_day_raw,
        "untilDay": window.until_day_raw,
        "buckets": bucket_values,
        "sources": sources,
        "pricing": pricing,
        "scanDurationMs": window.scan_duration_ms,
    });
    if let Some(filter) = window.model_filter {
        summary["modelFilter"] = json!(filter);
    }
    summary
}

fn fallback_sources_from_snapshot(snapshot: &Snapshot) -> Vec<SourceSnapshot> {
    let mut providers: Vec<Provider> = Provider::READERS
        .into_iter()
        .filter(|provider| {
            snapshot.providers.contains(provider)
                || snapshot
                    .records
                    .get(provider)
                    .is_some_and(|list| !list.is_empty())
        })
        .collect();
    for &provider in snapshot.records.keys() {
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    providers
        .into_iter()
        .map(|provider| {
            let records = snapshot
                .records
                .get(&provider)
                .cloned()
                .unwrap_or_else(|| Arc::from([]));
            let has_records = !records.is_empty();
            SourceSnapshot {
                provider,
                root: PathBuf::from(format!("ice-local/{}", provider_wire_name(provider))),
                exists: has_records,
                scanned_files: usize::from(has_records),
                skipped_files: 0,
                malformed_records: 0,
                partial: false,
                records,
            }
        })
        .collect()
}

fn source_home_path(source: &SourceSnapshot) -> String {
    let text = source.root.to_string_lossy().trim().to_owned();
    if text.is_empty() {
        format!("ice-local/{}", provider_wire_name(source.provider))
    } else {
        text
    }
}

fn source_status(source: &SourceSnapshot) -> &'static str {
    if !source.exists
        && source.scanned_files == 0
        && source.skipped_files == 0
        && source.records.is_empty()
    {
        "missing"
    } else if source.partial || source.skipped_files > 0 || source.malformed_records > 0 {
        if source.scanned_files == 0 && source.skipped_files > 0 {
            "failed"
        } else {
            "partial"
        }
    } else {
        "ok"
    }
}

fn stable_host_id(env_id: &uuid::Uuid) -> String {
    hostname::get()
        .ok()
        .and_then(|name| name.into_string().ok())
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| env_id.to_string())
}

fn volume_id_for_path(path: &Path) -> String {
    let mut current = Some(path);
    let existing = loop {
        match current {
            Some(candidate) if candidate.exists() => break Some(candidate),
            Some(candidate) => current = candidate.parent(),
            None => break None,
        }
    };
    let Some(existing) = existing else {
        return String::new();
    };
    platform_volume_id(existing).unwrap_or_default()
}

#[cfg(unix)]
fn platform_volume_id(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    Some(format!("dev:{:x}", meta.dev()))
}

#[cfg(windows)]
fn platform_volume_id(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut mount_point = vec![0u16; wide.len().max(260) + 1];
    // SAFETY: `wide` is NUL-terminated and `mount_point` has length `mount_point.len()`.
    let ok = unsafe {
        GetVolumePathNameW(
            wide.as_ptr(),
            mount_point.as_mut_ptr(),
            mount_point.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let mut serial = 0u32;
    // SAFETY: `mount_point` is NUL-terminated; optional output pointers may be null.
    let info_ok = unsafe {
        GetVolumeInformationW(
            mount_point.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if info_ok == 0 {
        return None;
    }
    Some(format!("vol:{serial:08x}"))
}

#[cfg(not(any(unix, windows)))]
fn platform_volume_id(_path: &Path) -> Option<String> {
    None
}

fn parse_time_zone(raw: &str) -> io::Result<Tz> {
    if let Ok(tz) = raw.parse::<Tz>() {
        return Ok(tz);
    }
    match raw.to_ascii_uppercase().as_str() {
        "UTC" | "ETC/UTC" => Ok(Tz::UTC),
        "GMT" | "ETC/GMT" => Ok(Tz::GMT),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unknown timeZone: {raw}"),
        )),
    }
}

fn pricing_json(session: &Session, prices: &PriceTable) -> Value {
    let (modified, fresh) = session.usage_price_metadata();
    let status = if prices.is_empty() {
        "unavailable"
    } else if fresh {
        "fresh"
    } else {
        "cached"
    };
    let fetched_at = modified.and_then(format_system_time);
    json!({
        "status": status,
        "source": "litellm",
        "fetchedAt": fetched_at,
        "knownModels": prices.len(),
    })
}

fn format_system_time(time: SystemTime) -> Option<String> {
    let dt: DateTime<Utc> = time.into();
    Some(dt.to_rfc3339())
}

fn provider_wire_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "codex",
        Provider::Claude => "claude",
        Provider::Grok => "grok",
        Provider::Cursor => "cursor",
        Provider::OpenCode => "opencode",
        Provider::Antigravity => "antigravity",
        Provider::Pi => "pi",
        Provider::Muse => "muse",
        Provider::FreeHand => "freehand",
        Provider::Acp => "acp",
    }
}

fn normalize_model_label(model: &str) -> &str {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    }
}

fn matches_model_filter(filter: &ModelFilter, provider: &str, model: &str) -> bool {
    let matches_selector = |selector: &ModelSelector| {
        selector
            .provider
            .as_deref()
            .is_none_or(|p| p.eq_ignore_ascii_case(provider))
            && selector.model.eq_ignore_ascii_case(model)
    };
    if let Some(include) = &filter.include
        && !include.iter().any(matches_selector)
    {
        return false;
    }
    if let Some(exclude) = &filter.exclude
        && exclude.iter().any(matches_selector)
    {
        return false;
    }
    true
}

fn bucket_timestamp(
    at_ms: i64,
    tz: Tz,
    hourly: bool,
) -> Option<(NaiveDate, String, Option<String>)> {
    let utc = Utc.timestamp_millis_opt(at_ms).single()?;
    let zoned = utc.with_timezone(&tz);
    let date = zoned.date_naive();
    let day = date.format("%Y-%m-%d").to_string();
    let hour = hourly.then(|| {
        let local_secs = i64::from(zoned.minute()) * 60 + i64::from(zoned.second());
        let local_nanos = i64::from(zoned.nanosecond());
        let truncated = utc
            - chrono::Duration::seconds(local_secs)
            - chrono::Duration::nanoseconds(local_nanos);
        truncated.to_rfc3339()
    });
    Some((date, day, hour))
}

fn parse_day(raw: &str, field: &str) -> io::Result<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("Invalid {field}")))
}

fn parse_iso_ms(raw: &str, field: &str) -> io::Result<i64> {
    let dt = OffsetDateTime::parse(raw.trim(), &Rfc3339)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("Invalid {field}")))?;
    Ok((dt.unix_timestamp_nanos() / 1_000_000) as i64)
}

fn sanitize_f64(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Record, Speed};
    use ice::environment::EnvironmentIdentity;

    #[test]
    fn builds_v6_usage_summary_with_real_sources_iana_tz_and_provisional_flag() -> io::Result<()> {
        let dir_a = tempfile::tempdir()?;
        let dir_b = tempfile::tempdir()?;
        // 2025-12-06T17:30:00Z -> 2025-12-07 01:30:00 in Asia/Shanghai
        let at_ms = 1_765_042_200_000;
        let rec_a = Record {
            provider: Provider::OpenCode,
            at: at_ms,
            model: "claude-sonnet-4-5".into(),
            rate_model: None,
            session: "sess-a".into(),
            tokens: [1000, 200, 50, 300],
            reasoning: 40,
            cache_write_1h: 0,
            reported_cost: Some(0.0123),
            speed: Speed::Standard,
            key: None,
        };
        let rec_b = Record {
            session: "sess-b".into(),
            ..rec_a.clone()
        };
        let mut records = BTreeMap::new();
        records.insert(
            Provider::OpenCode,
            Arc::from([rec_a.clone(), rec_b.clone()]),
        );
        let snapshot = Snapshot {
            environment: EnvironmentIdentity {
                id: uuid::Uuid::new_v4(),
                name: "TestEnv".into(),
            },
            providers: std::collections::BTreeSet::from([Provider::OpenCode]),
            records,
            sources: vec![
                SourceSnapshot {
                    provider: Provider::OpenCode,
                    root: dir_a.path().to_path_buf(),
                    exists: true,
                    scanned_files: 3,
                    skipped_files: 0,
                    malformed_records: 0,
                    partial: false,
                    records: Arc::from([rec_a]),
                },
                SourceSnapshot {
                    provider: Provider::OpenCode,
                    root: dir_b.path().to_path_buf(),
                    exists: true,
                    scanned_files: 2,
                    skipped_files: 1,
                    malformed_records: 4,
                    partial: true,
                    records: Arc::from([rec_b]),
                },
            ],
            scanned_at: None,
            warnings: Vec::new(),
        };

        let tz = parse_time_zone("Asia/Shanghai")?;
        let summary = build_summary(
            &snapshot,
            &PriceTable::default(),
            json!({"status": "unavailable", "source": "litellm", "fetchedAt": null, "knownModels": 0}),
            SummaryWindow {
                since_day: parse_day("2025-12-07", "sinceDay")?,
                until_day: parse_day("2025-12-07", "untilDay")?,
                since_day_raw: "2025-12-07",
                until_day_raw: "2025-12-07",
                time_zone: "Asia/Shanghai",
                tz,
                hourly: true,
                since_ms: None,
                until_ms: None,
                model_filter: None,
                price_overrides: None,
                scan_duration_ms: 5,
                mark_refreshing: true,
            },
        );

        assert_eq!(summary["contractVersion"], 6);
        let buckets = summary["buckets"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing buckets"))?;
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0]["day"], "2025-12-07");
        assert_eq!(buckets[0]["hourStart"], "2025-12-06T17:00:00+00:00");
        assert_eq!(buckets[0]["costSource"], "providerReported");

        let sources = summary["sources"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing sources"))?;
        assert_eq!(sources.len(), 2);
        assert_eq!(
            sources[0]["fingerprint"]["resolvedHomePath"],
            dir_a.path().to_string_lossy().as_ref()
        );
        assert_eq!(sources[0]["status"], "ok");
        assert_eq!(sources[0]["scannedFiles"], 3);
        assert_eq!(sources[0]["skippedFiles"], 0);
        assert_eq!(sources[0]["malformedRecords"], 0);
        assert_eq!(sources[0]["refreshing"], true);

        assert_eq!(
            sources[1]["fingerprint"]["resolvedHomePath"],
            dir_b.path().to_string_lossy().as_ref()
        );
        assert_eq!(sources[1]["status"], "partial");
        assert_eq!(sources[1]["scannedFiles"], 2);
        assert_eq!(sources[1]["skippedFiles"], 1);
        assert_eq!(sources[1]["malformedRecords"], 4);
        assert_eq!(sources[1]["refreshing"], true);

        assert!(parse_time_zone("Mars/Olympus").is_err());
        Ok(())
    }
}
