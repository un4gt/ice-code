use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

use memchr::{memchr, memmem};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Provider, Record, Speed};

const MAX_LINE: usize = 8 * 1024 * 1024;
const ANCHOR_BYTES: u64 = 256;

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Transcript {
    position: u64,
    start: Vec<u8>,
    boundary: Vec<u8>,
    state: State,
    pub(super) records: Vec<Record>,
    pub(super) tail: Vec<Record>,
    pub(super) oversized_lines: u64,
    #[serde(default)]
    pub(super) malformed_lines: u64,
}

impl Transcript {
    pub(super) fn can_resume(&self, file: &mut (impl Read + Seek)) -> io::Result<bool> {
        if self.position == 0 {
            return Ok(true);
        }
        let (start, boundary) = anchors(file, self.position)?;
        Ok(start == self.start && boundary == self.boundary)
    }

    pub(super) fn append(
        &mut self,
        file: &mut (impl Read + Seek),
        length: u64,
        provider: Provider,
        cutoff: i64,
    ) -> io::Result<()> {
        file.seek(SeekFrom::Start(self.position))?;
        let reader = BufReader::new((&mut *file).take(length.saturating_sub(self.position)));
        self.scan(reader, provider, cutoff)?;
        let (start, boundary) = anchors(file, self.position)?;
        self.start = start;
        self.boundary = boundary;
        Ok(())
    }

    pub(super) fn scan(
        &mut self,
        mut reader: impl BufRead,
        provider: Provider,
        cutoff: i64,
    ) -> io::Result<()> {
        let mut line = Vec::new();
        self.tail.clear();
        while let Some((length, terminated, oversized)) = read_line(&mut reader, &mut line)? {
            if !terminated {
                if oversized {
                    self.oversized_lines += 1;
                } else {
                    let mut ignored_tail_malformed = 0u64;
                    parse(
                        provider,
                        &line,
                        &mut self.state.clone(),
                        &mut self.tail,
                        cutoff,
                        &mut ignored_tail_malformed,
                    );
                }
                break;
            }
            self.position += length;
            if oversized {
                self.oversized_lines += 1;
            } else {
                parse(
                    provider,
                    &line,
                    &mut self.state,
                    &mut self.records,
                    cutoff,
                    &mut self.malformed_lines,
                );
            }
        }
        Ok(())
    }
}

fn anchors(file: &mut (impl Read + Seek), position: u64) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let length = position.min(ANCHOR_BYTES) as usize;
    let mut buffer = vec![0; length];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut buffer)?;
    let start = digest(&SHA256, &buffer).as_ref().to_vec();
    file.seek(SeekFrom::Start(position - length as u64))?;
    file.read_exact(&mut buffer)?;
    Ok((start, digest(&SHA256, &buffer).as_ref().to_vec()))
}

fn read_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
) -> io::Result<Option<(u64, bool, bool)>> {
    line.clear();
    let mut length = 0u64;
    let mut oversized = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok((length != 0).then_some((length, false, oversized)));
        }
        let newline = memchr(b'\n', buffer);
        let take = newline.map_or(buffer.len(), |index| index + 1);
        length += take as u64;
        if !oversized {
            if line.len() + take > MAX_LINE {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&buffer[..take]);
            }
        }
        reader.consume(take);
        if newline.is_some() {
            return Ok(Some((length, true, oversized)));
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct State {
    session: String,
    codex: Codex,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    freehand_model: String,
}

fn parse(
    provider: Provider,
    line: &[u8],
    state: &mut State,
    records: &mut Vec<Record>,
    cutoff: i64,
    malformed_lines: &mut u64,
) {
    let trimmed = line.trim_ascii();
    if trimmed.is_empty() {
        return;
    }
    if !trimmed.starts_with(b"{") {
        *malformed_lines = malformed_lines.saturating_add(1);
        return;
    }
    let relevant = match provider {
        Provider::Codex => [
            b"\"token_count\"".as_slice(),
            b"\"token_usage_record\"",
            b"\"session_meta\"",
            b"\"turn_context\"",
            b"\"thread_settings_applied\"",
        ]
        .into_iter()
        .any(|marker| contains(line, marker)),
        Provider::Claude => contains(line, b"\"usage\"") && contains(line, b"\"assistant\""),
        Provider::Antigravity => {
            contains(line, b"\"input_tokens\"") || contains(line, b"\"output_tokens\"")
        }
        Provider::Pi => contains(line, b"\"usage\"") || contains(line, b"\"session\""),
        Provider::FreeHand => {
            contains(line, b"\"model_call\"") || contains(line, b"\"cache_keepalive\"")
        }
        _ => false,
    };
    if !relevant {
        return;
    }
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        *malformed_lines = malformed_lines.saturating_add(1);
        return;
    };
    let start = records.len();
    match provider {
        Provider::Codex => parse_codex(&value, state, records),
        Provider::Claude => parse_claude(&value, records),
        Provider::Antigravity => parse_antigravity(&value, records),
        Provider::Pi => parse_pi(&value, state, records),
        Provider::FreeHand => {
            if let Some(record) =
                ice_provider_acp::usage::freehand_record(&value, &mut state.freehand_model)
            {
                records.push(record);
            } else if value["kind"] == "model_call"
                || (value["kind"] == "cache_keepalive" && value["ok"] == true)
            {
                *malformed_lines = malformed_lines.saturating_add(1);
            }
        }
        _ => {}
    }
    // Keep carrying metadata and counters across dates even when their usage has expired.
    if records.len() > start {
        let mut index = start;
        while index < records.len() {
            if records[index].at < cutoff || !records[index].contributes() {
                records.remove(index);
            } else {
                index += 1;
            }
        }
    }
}

fn contains(line: &[u8], needle: &[u8]) -> bool {
    memmem::find(line, needle).is_some()
}

pub(super) fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub(super) fn count(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|number| number.is_finite() && *number >= 0.0)
                .map(|number| number as u64)
        })
        .unwrap_or_default()
}

pub(super) fn cost(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn time(value: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn key(parts: impl Serialize) -> Option<String> {
    serde_json::to_string(&parts).ok()
}

fn parse_antigravity(value: &Value, records: &mut Vec<Record>) {
    let Some(at) = time(&value["created_at"]) else {
        return;
    };
    let model = text(&value["model"]);
    if model.is_empty() {
        return;
    }
    let mut record = Record::new(Provider::Antigravity, at, model, "");
    record.tokens = [
        count(&value["input_tokens"]),
        count(&value["cache_read_tokens"]),
        0,
        count(&value["output_tokens"]),
    ];
    for suffix in ["-xhigh", "-high", "-medium", "-low", "-minimal"] {
        if let Some(base) = model.strip_suffix(suffix)
            && !base.is_empty()
        {
            record.rate_model = Some(base.to_owned());
            break;
        }
    }
    records.push(record);
}

fn parse_claude(value: &Value, records: &mut Vec<Record>) {
    if text(&value["type"]) != "assistant" {
        return;
    }
    let Some(at) = time(&value["timestamp"]) else {
        return;
    };
    let message = &value["message"];
    let usage = &message["usage"];
    let model = text(&message["model"]);
    if model.is_empty() || model == "<synthetic>" || !usage.is_object() {
        return;
    }
    let session = text(&value["sessionId"]);
    let message_id = text(&message["id"]);
    let request_id = text(&value["requestId"]);
    let usage_key = (!message_id.is_empty() || !request_id.is_empty())
        .then(|| key((message_id, request_id)))
        .flatten();
    let speed = Speed::from_tier(text(&usage["speed"]));
    let make = |model, source: &Value| {
        let mut record = Record::new(Provider::Claude, at, model, session);
        record.tokens = [
            count(&source["input_tokens"]),
            count(&source["cache_read_input_tokens"]),
            count(&source["cache_creation_input_tokens"]),
            count(&source["output_tokens"]),
        ];
        record.cache_write_1h = count(&source["cache_creation"]["ephemeral_1h_input_tokens"]);
        record.speed = speed;
        record
    };
    let mut record = make(model, usage);
    record.reported_cost = cost(&value["costUSD"]);
    record.key.clone_from(&usage_key);
    records.push(record);
    for (index, advisor) in usage["iterations"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let model = text(&advisor["model"]);
        if text(&advisor["type"]) == "advisor_message"
            && !model.is_empty()
            && model != "<synthetic>"
        {
            let mut record = make(model, advisor);
            record.key = usage_key
                .as_ref()
                .map(|key| format!("{key}:advisor:{index}"));
            records.push(record);
        }
    }
}

fn parse_pi(value: &Value, state: &mut State, records: &mut Vec<Record>) {
    let (source, has_model) = match text(&value["type"]) {
        "session" => {
            state.session = text(&value["id"]).to_owned();
            return;
        }
        "message" if text(&value["message"]["role"]) == "assistant" => (&value["message"], true),
        "message" if text(&value["message"]["role"]) == "toolResult" => (&value["message"], false),
        "usage" => (value, true),
        "compaction" | "branch_summary" => (value, false),
        _ => return,
    };
    let Some(at) = time(&value["timestamp"]) else {
        return;
    };
    let usage = &source["usage"];
    let id = text(&value["id"]);
    if id.is_empty() || !usage.is_object() {
        return;
    }
    let (model, rate_model) = if has_model {
        let provider = text(&source["provider"]);
        let model = text(&source["model"]);
        if provider.is_empty() || model.is_empty() {
            return;
        }
        let actual = if text(&value["type"]) == "message" {
            source["responseModel"]
                .as_str()
                .filter(|model| !model.is_empty())
                .unwrap_or(model)
        } else {
            model
        };
        (format!("{provider}/{actual}"), Some(actual))
    } else {
        ("Tools/summaries".to_owned(), None)
    };
    let mut record = Record::new(Provider::Pi, at, &model, &state.session);
    record.rate_model = rate_model.map(str::to_owned);
    record.tokens = [
        count(&usage["input"]),
        count(&usage["cacheRead"]),
        count(&usage["cacheWrite"]),
        count(&usage["output"]),
    ];
    record.reasoning = count(&usage["reasoning"]).min(record.tokens[3]);
    record.reported_cost = cost(&usage["cost"]["total"]).filter(|cost| *cost > 0.0);
    record.key = key((id, at, model));
    records.push(record);
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct Counts([u64; 6]);

impl Counts {
    fn read(value: &Value) -> Option<Self> {
        let raw = value.as_object()?;
        let optional = |key: &str, default| raw.get(key).map_or(Some(default), Value::as_u64);
        let input = value["input_tokens"].as_u64()?;
        let output = value["output_tokens"].as_u64()?;
        let counts = Self([
            input,
            optional("cached_input_tokens", 0)?,
            optional("cache_write_input_tokens", 0)?,
            output,
            optional("reasoning_output_tokens", 0)?,
            optional("total_tokens", input.saturating_add(output))?,
        ]);
        counts.valid().then_some(counts)
    }

    fn valid(self) -> bool {
        let [input, read, write, output, reasoning, total] = self.0;
        read <= input
            && write <= input - read
            && reasoning <= output
            && input.checked_add(output).is_some_and(|sum| sum <= total)
    }

    fn difference(self, base: Self) -> Option<Self> {
        let mut difference = [0; 6];
        for (index, value) in difference.iter_mut().enumerate() {
            *value = self.0[index].checked_sub(base.0[index])?;
        }
        Some(Self(difference))
    }

    fn add(self, next: Self) -> Self {
        Self(std::array::from_fn(|index| {
            self.0[index].saturating_add(next.0[index])
        }))
    }

    fn processed(self) -> u64 {
        self.0[0].saturating_add(self.0[3])
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Codex {
    model: String,
    speed: Speed,
    saw_meta: bool,
    fork_anchor: Option<i64>,
    previous: Option<Counts>,
    previous_at: Option<i64>,
    last: Option<Counts>,
    sequence_start: Option<(i64, Counts)>,
    ledger: bool,
    pending: Vec<RecordAndCounts>,
}

#[derive(Clone, Deserialize, Serialize)]
struct RecordAndCounts {
    record: Record,
    counts: Counts,
}

impl Codex {
    fn is_copy(&mut self, at: i64) -> bool {
        if self
            .fork_anchor
            .is_some_and(|anchor| at.saturating_sub(anchor) < 1_000)
        {
            self.fork_anchor = Some(at);
            true
        } else {
            self.fork_anchor = None;
            false
        }
    }

    fn date_baseline(&mut self, at: i64) {
        self.previous_at = Some(self.previous_at.map_or(at, |previous| previous.max(at)));
    }

    fn rebase(&mut self, cumulative: Counts, at: i64) {
        self.previous = Some(cumulative);
        self.date_baseline(at);
        self.pending.clear();
        if cumulative.processed() == 0 {
            self.sequence_start = None;
        }
    }

    fn record(&self, session: &str, at: i64, usage: Counts) -> Record {
        let mut record = Record::new(Provider::Codex, at, &self.model, session);
        set_codex_counts(&mut record, usage);
        record.speed = self.speed;
        record
    }
}

fn set_codex_counts(record: &mut Record, usage: Counts) {
    let [input, read, write, output, reasoning, _] = usage.0;
    record.tokens = [input - read - write, read, write, output];
    record.reasoning = reasoning;
}

fn parse_codex(value: &Value, state: &mut State, records: &mut Vec<Record>) {
    let codex = &mut state.codex;
    let payload = &value["payload"];
    let kind = text(&value["type"]);
    if kind == "session_meta" {
        if !codex.saw_meta {
            codex.saw_meta = true;
            state.session = payload["id"]
                .as_str()
                .or_else(|| payload["session_id"].as_str())
                .unwrap_or_default()
                .to_owned();
            if payload["forked_from_id"].is_string()
                || payload["source"]["subagent"]["thread_spawn"]["parent_thread_id"].is_string()
            {
                codex.fork_anchor = time(&value["timestamp"]);
            }
        }
        return;
    }
    if kind == "turn_context" {
        if let Some(model) = payload["model"].as_str() {
            codex.model = model.to_owned();
        }
        if let Some(tier) = payload["service_tier"].as_str() {
            codex.speed = Speed::from_tier(tier);
        }
        codex.ledger = false;
        return;
    }
    if text(&payload["type"]) == "thread_settings_applied" {
        codex.speed = Speed::from_tier(text(&payload["thread_settings"]["service_tier"]));
        return;
    }
    let Some(at) = time(&value["timestamp"]) else {
        return;
    };
    if codex.model.is_empty() {
        return;
    }
    if kind == "token_usage_record" {
        let Some(counts) = Counts::read(&payload["usage"]) else {
            return;
        };
        if codex.is_copy(at) {
            return;
        }
        let mut record = codex.record(&state.session, at, counts);
        let response = text(&payload["response_id"]);
        if response.is_empty() {
            codex.ledger = false;
            codex.pending.push(RecordAndCounts { record, counts });
        } else {
            codex.ledger = true;
            let mut cumulative = codex.previous.unwrap_or_default();
            for pending in codex.pending.drain(..) {
                cumulative = cumulative.add(pending.counts);
                records.push(pending.record);
            }
            codex.previous = Some(cumulative.add(counts));
            codex.date_baseline(at);
            record.key = key((&state.session, response));
            records.push(record);
        }
        return;
    }
    if text(&payload["type"]) != "token_count" {
        return;
    }
    let info = &payload["info"];
    let raw_cumulative = &info["total_token_usage"];
    let cumulative = Counts::read(raw_cumulative);
    let last = Counts::read(&info["last_token_usage"]);
    if codex.is_copy(at) {
        if let Some(cumulative) = cumulative {
            codex.rebase(cumulative, at);
        } else if raw_cumulative.is_null()
            && let Some(last) = last
            && codex.last != Some(last)
        {
            codex.previous = Some(codex.previous.unwrap_or_default().add(last));
            codex.date_baseline(at);
        }
        codex.last = last;
        return;
    }
    if codex.ledger {
        if let Some(cumulative) = cumulative {
            codex.rebase(cumulative, at);
        }
        return;
    }
    let previous = codex.previous;
    let previous_at = codex.previous_at;
    let pending = if let Some(cumulative) = cumulative {
        let pending = std::mem::take(&mut codex.pending);
        codex.rebase(cumulative, at);
        pending
    } else {
        Vec::new()
    };
    let Some(last) = last.filter(|_| raw_cumulative.is_null() || cumulative.is_some()) else {
        return;
    };
    if last.processed() == 0 {
        codex.last = None;
        return;
    }
    if last.0[5] != last.processed() {
        return;
    }
    if let Some(cumulative) = cumulative {
        if previous == Some(cumulative) {
            return;
        }
        let restarted = cumulative == last;
        if restarted && codex.sequence_start == Some((at, last)) {
            codex.previous = previous;
            codex.previous_at = previous_at;
            return;
        }
        let gap = previous.and_then(|base| cumulative.difference(base));
        let lowered = previous.is_some() && gap.is_none();
        let rewound = lowered && previous_at.is_some_and(|previous_at| at > previous_at);
        let reconciled = if previous.is_none() || rewound {
            cumulative.difference(last).is_some_and(Counts::valid)
        } else {
            gap == Some(last)
        };
        if !restarted && !reconciled {
            let sum = pending
                .iter()
                .fold(Counts::default(), |sum, request| sum.add(request.counts));
            let mut pending = pending;
            let remainder = pending
                .last()
                .and_then(|request| request.counts.difference(last))
                .filter(|usage| usage.valid());
            if gap != Some(sum) || remainder.is_none() {
                if previous_at.is_some_and(|previous_at| {
                    at < previous_at || (at == previous_at && lowered && cumulative.processed() > 0)
                }) {
                    codex.previous = previous;
                    codex.previous_at = previous_at;
                    codex.pending = pending;
                }
                return;
            }
            if let (Some(final_request), Some(remainder)) = (pending.last_mut(), remainder) {
                set_codex_counts(&mut final_request.record, remainder);
            }
            records.extend(pending.into_iter().map(|request| request.record));
        }
        if restarted {
            codex.sequence_start = Some((at, last));
        }
    } else {
        if codex.last == Some(last) {
            return;
        }
        codex.previous = Some(previous.unwrap_or_default().add(last));
        codex.date_baseline(at);
    }
    codex.last = Some(last);
    records.push(codex.record(&state.session, at, last));
}
