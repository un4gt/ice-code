//! Accounting uses explicit input/output counters or a native journal.
//! An ACP usage_update with only used/size describes context occupancy.
use std::collections::BTreeMap;

use ice::{
    orchestration::{RunUsage, Thread, TokenUsage},
    usage::{Provider, Record},
};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// ACP v1 describes session totals. Some agents explicitly report only the
/// individual prompt. Never infer the scope from the size of two replies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Session,
    Prompt,
}

pub fn prompt_usage(value: &Value) -> Option<TokenUsage> {
    Some(TokenUsage {
        input_tokens: value["inputTokens"].as_u64()?,
        output_tokens: value["outputTokens"].as_u64()?,
        cached_input_tokens: value["cachedReadTokens"].as_u64().unwrap_or_default(),
        cache_creation_tokens: value["cachedWriteTokens"].as_u64().unwrap_or_default(),
        reasoning_tokens: value["thoughtTokens"].as_u64().unwrap_or_default(),
    })
}

fn apply_counts(record: &mut Record, usage: TokenUsage) {
    let read = usage.cached_input_tokens.min(usage.input_tokens);
    let write = usage.cache_creation_tokens.min(usage.input_tokens - read);
    record.tokens = [
        usage.input_tokens - read - write,
        read,
        write,
        usage.output_tokens,
    ];
    record.reasoning = usage.reasoning_tokens.min(usage.output_tokens);
}

/// FreeHand charges model calls (including compactions) and successful cache
/// keepalives. The latter have no model field and reuse the preceding request.
pub fn freehand_record(value: &Value, last_model: &mut String) -> Option<Record> {
    let kind = value["kind"].as_str()?;
    match kind {
        "model_call" => {
            let model = ["request_model", "model"]
                .into_iter()
                .filter_map(|key| value[key].as_str())
                .map(str::trim)
                .find(|model| !model.is_empty())?;
            model.clone_into(last_model);
        }
        "cache_keepalive" if value["ok"] == true => {}
        _ => return None,
    }
    let seconds = value["ts"].as_f64()?;
    if !(0.0..=253_402_300_799.999).contains(&seconds) {
        return None;
    }
    let at = (seconds * 1000.0).round() as i64;
    let model = if last_model.is_empty() {
        "unknown"
    } else {
        last_model.as_str()
    };
    let mut record = Record::new(Provider::FreeHand, at, model, "");
    apply_counts(
        &mut record,
        TokenUsage {
            input_tokens: value["input_tokens"].as_u64()?,
            cached_input_tokens: value["cached_tokens"].as_u64().unwrap_or_default(),
            cache_creation_tokens: value["cache_write_tokens"].as_u64().unwrap_or_default(),
            output_tokens: value["output_tokens"].as_u64()?,
            reasoning_tokens: value["reasoning_tokens"].as_u64().unwrap_or_default(),
        },
    );
    record.reported_cost = value["cost_usd"]
        .as_f64()
        .filter(|cost| cost.is_finite() && *cost >= 0.0);
    // A FreeHand fork copies the parent's journal verbatim. Its new calls
    // continue in another file, so a session path cannot identify a request.
    record.key = serde_json::to_string(&(
        kind,
        at,
        value["turn"].as_u64(),
        value["request"].as_u64(),
        model,
        record.tokens,
    ))
    .ok();
    Some(record)
}

pub fn thread_records(thread: &Thread, scopes: &BTreeMap<String, Scope>) -> Vec<Record> {
    if scopes.is_empty() {
        return Vec::new();
    }
    let runs: Vec<_> = thread.local_runs().iter().map(RunUsage::from).collect();
    usage_records(&thread.id, &runs, scopes)
}

pub fn usage_records(
    thread_id: &str,
    local_runs: &[RunUsage],
    scopes: &BTreeMap<String, Scope>,
) -> Vec<Record> {
    let mut records = Vec::new();
    if scopes.is_empty() {
        return records;
    }
    let mut previous = BTreeMap::new();
    for run in local_runs {
        let instance = &run.model.instance_id;
        let (Some(scope), Some(sample)) = (scopes.get(instance), run.token_usage) else {
            continue;
        };
        let native = run.provider_thread_id.as_deref().unwrap_or(thread_id);
        let usage = match scope {
            Scope::Prompt => sample,
            Scope::Session => previous
                .insert((instance, native), sample)
                .and_then(|prior| sample.delta_since(prior))
                .unwrap_or(sample),
        };
        if usage.total() == 0 {
            continue;
        }
        let timestamp = run
            .completed_at
            .as_ref()
            .or(run.started_at.as_ref())
            .unwrap_or(&run.requested_at);
        let Ok(at) = OffsetDateTime::parse(timestamp, &Rfc3339) else {
            continue;
        };
        let model = &run.model.model;
        let mut record = Record::new(
            Provider::Acp,
            (at.unix_timestamp_nanos() / 1_000_000) as i64,
            &format!("{instance}/{model}"),
            &format!("{instance}/{native}"),
        );
        record.rate_model = Some(model.clone());
        apply_counts(&mut record, usage);
        records.push(record);
    }
    records
}
