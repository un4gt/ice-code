use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

use ice::http::{Client, Options, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Record, Speed, write_atomic};

const RATES_FILE: &str = "usage-model-prices.json";
const RATES_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const RATES_TTL: Duration = Duration::from_secs(86_400);
const MAX_RATES_FILE: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct PriceOverride {
    pub map_to: Option<String>,
    pub input: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub output: Option<f64>,
}

impl PriceOverride {
    fn rates(&self) -> Option<Rates> {
        let valid = |value: Option<f64>| value.filter(|value| value.is_finite() && *value >= 0.0);
        let input = valid(self.input)?;
        let write = valid(self.cache_write).unwrap_or(input);
        Some(Rates(
            [
                input,
                valid(self.cache_read).unwrap_or(input),
                write,
                valid(self.output)?,
                write,
            ]
            .map(|rate| rate / 1_000_000.0),
        ))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Totals {
    pub tokens: [u64; 4],
    pub reasoning: u64,
    pub cost_by_type: [f64; 5],
    pub cost_by_speed: [f64; 3],
    pub cache_savings: f64,
    pub premium: f64,
    pub unpriced_tokens: u64,
    pub sessions: u64,
}

impl Totals {
    pub fn add(&mut self, other: Self) {
        for (total, value) in self.tokens.iter_mut().zip(other.tokens) {
            *total = total.saturating_add(value);
        }
        for (total, value) in self.cost_by_type.iter_mut().zip(other.cost_by_type) {
            *total += value;
        }
        for (total, value) in self.cost_by_speed.iter_mut().zip(other.cost_by_speed) {
            *total += value;
        }
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
        self.cache_savings += other.cache_savings;
        self.premium += other.premium;
        self.unpriced_tokens = self.unpriced_tokens.saturating_add(other.unpriced_tokens);
        self.sessions = self.sessions.saturating_add(other.sessions);
    }

    pub fn processed(self) -> u64 {
        self.tokens.into_iter().fold(0, u64::saturating_add)
    }

    pub fn cost(self) -> f64 {
        self.cost_by_type.iter().sum()
    }

    pub fn is_unpriced(self) -> bool {
        self.unpriced_tokens > 0 && self.unpriced_tokens == self.processed() && self.cost() == 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates([f64; 5]);

#[derive(Clone, Copy, Debug, PartialEq)]
struct SpeedRates {
    standard: Rates,
    fast: Option<Rates>,
    ultrafast: Option<Rates>,
}

impl SpeedRates {
    fn speed(self, speed: Speed) -> Option<Rates> {
        match speed {
            Speed::Standard => Some(self.standard),
            Speed::Fast => self.fast,
            Speed::Ultrafast => self.ultrafast,
        }
    }

    fn merge(self, other: Self) -> Option<Self> {
        if self.standard != other.standard {
            return None;
        }
        let merge = |a: Option<Rates>, b: Option<Rates>| match (a, b) {
            (Some(a), Some(b)) if a != b => None,
            _ => Some(a.or(b)),
        };
        Some(Self {
            standard: self.standard,
            fast: merge(self.fast, other.fast)?,
            ultrafast: merge(self.ultrafast, other.ultrafast)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ModelPrices {
    base: SpeedRates,
    tiers: Vec<(u64, SpeedRates)>,
}

impl ModelPrices {
    fn rate(&self, speed: Speed, tokens: [u64; 4]) -> Rates {
        let prompt = tokens[..3].iter().copied().fold(0u64, u64::saturating_add);
        let tier = self
            .tiers
            .iter()
            .find(|(threshold, _)| prompt > *threshold)
            .map(|(_, rate)| *rate);
        tier.and_then(|rate| rate.speed(speed))
            .or_else(|| self.base.speed(speed))
            .unwrap_or_else(|| tier.unwrap_or(self.base).standard)
    }

    fn merge(&self, other: &Self) -> Option<Self> {
        let base = self.base.merge(other.base)?;
        let tiers = match (self.tiers.as_slice(), other.tiers.as_slice()) {
            ([], other) => other.to_vec(),
            (own, []) => own.to_vec(),
            (own, other) if own.len() == other.len() => own
                .iter()
                .zip(other)
                .map(|(a, b)| {
                    (a.0 == b.0).then_some(())?;
                    Some((a.0, a.1.merge(b.1)?))
                })
                .collect::<Option<_>>()?,
            _ => return None,
        };
        Some(Self { base, tiers })
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct PriceTable(BTreeMap<String, ModelPrices>);

impl PriceTable {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn read(raw: &Value) -> Self {
        let mut rates = BTreeMap::new();
        for (name, value) in raw.as_object().into_iter().flatten() {
            let Some(base) = read_rate(value, "", None, None) else {
                continue;
            };
            let thresholds: BTreeSet<_> = value
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(key, _)| {
                    let suffix = key.strip_prefix("input_cost_per_token_above_")?;
                    let (threshold, rest) = suffix.split_once("k_tokens")?;
                    matches!(rest, "" | "_priority" | "_ultrafast")
                        .then(|| threshold.parse::<u64>().ok())
                        .flatten()
                })
                .collect();
            let tiers = thresholds
                .into_iter()
                .rev()
                .map(|threshold| {
                    let suffix = format!("_above_{threshold}k_tokens");
                    let tier =
                        read_rate(value, &suffix, Some(base), Some(base.0[3])).unwrap_or(base);
                    (
                        threshold.saturating_mul(1_000),
                        read_speeds(value, tier, &suffix),
                    )
                })
                .collect();
            rates.insert(
                normalize(name),
                ModelPrices {
                    base: read_speeds(value, base, ""),
                    tiers,
                },
            );
        }
        let mut aliases: BTreeMap<&str, (Option<ModelPrices>, bool)> = BTreeMap::new();
        for (key, value) in &rates {
            let alias = key
                .rsplit_once('/')
                .map(|(_, bare)| bare)
                .or_else(|| key.strip_prefix("anthropic."));
            let Some(alias) =
                alias.filter(|alias| !alias.is_empty() && !rates.contains_key(*alias))
            else {
                continue;
            };
            let first_party = key.split_once('/').is_some_and(|(prefix, _)| {
                matches!(
                    prefix,
                    "anthropic" | "deepseek" | "gemini" | "meta" | "mistral" | "openai" | "xai"
                )
            });
            let held = aliases
                .entry(alias)
                .or_insert_with(|| (Some(value.clone()), first_party));
            if first_party && !held.1 {
                *held = (Some(value.clone()), true);
            } else if first_party == held.1
                && let Some(previous) = &held.0
                && previous != value
            {
                held.0 = previous.merge(value);
            }
        }
        let aliases: Vec<_> = aliases
            .into_iter()
            .filter_map(|(name, (rate, _))| Some((name.to_owned(), rate?)))
            .collect();
        rates.extend(aliases);
        Self(rates)
    }

    pub fn price(
        &self,
        record: &Record,
        displayed_model: &str,
        override_price: Option<&PriceOverride>,
    ) -> Totals {
        let mut total = Totals {
            tokens: record.tokens,
            reasoning: record.reasoning,
            ..Totals::default()
        };
        let custom = override_price.and_then(PriceOverride::rates);
        let reported = record.reported_cost.filter(|_| custom.is_none());
        let automatic = if displayed_model == record.model {
            record
                .rate_model
                .as_deref()
                .and_then(|model| self.lookup(model))
                .or_else(|| self.lookup(displayed_model))
        } else {
            self.lookup(displayed_model).or_else(|| {
                if record.provider == super::Provider::Pi {
                    self.lookup(displayed_model.split_once('/')?.1)
                } else {
                    None
                }
            })
        };
        let rates =
            custom.or_else(|| automatic.map(|price| price.rate(record.speed, record.tokens)));
        let speed = record.speed as usize;
        if let Some(rates) = rates {
            let category = split_cost(record, rates);
            let list: f64 = category.iter().sum();
            let amount = reported.unwrap_or(list);
            let scale = if list > 0.0 { amount / list } else { 1.0 };
            if list > 0.0 || reported.is_none() {
                total.cost_by_type[..4].copy_from_slice(&category.map(|cost| cost * scale));
            } else {
                total.cost_by_type[4] = amount;
            }
            total.cost_by_speed[speed] = amount;
            let standard = custom
                .or_else(|| automatic.map(|price| price.rate(Speed::Standard, record.tokens)));
            if record.speed != Speed::Standard
                && let Some(standard) = standard
            {
                total.premium = (list - split_cost(record, standard).iter().sum::<f64>()) * scale;
            }
            total.cache_savings = record.tokens[1] as f64 * (rates.0[0] - rates.0[1]);
        } else if let Some(reported) = reported {
            total.cost_by_type[4] = reported;
            total.cost_by_speed[speed] = reported;
        } else {
            total.unpriced_tokens = total.processed();
        }
        total
    }

    fn lookup(&self, model: &str) -> Option<&ModelPrices> {
        let model = normalize(model.split_once('[').map_or(model, |(base, _)| base));
        let bare = model.rsplit('/').next().unwrap_or_default();
        if matches!(
            bare,
            "" | "<synthetic>" | "synthetic" | "opus" | "sonnet" | "haiku" | "fable"
        ) {
            return None;
        }
        self.0.get(&model)
    }
}

fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

fn finite(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|value| value.is_finite() && *value >= 0.0)
}

fn read_rate(
    raw: &Value,
    suffix: &str,
    fallback: Option<Rates>,
    output: Option<f64>,
) -> Option<Rates> {
    let rate = |prefix: &str| finite(&raw[format!("{prefix}{suffix}")]);
    let input = rate("input_cost_per_token")?;
    let output = rate("output_cost_per_token").or(output)?;
    let cache = |prefix, index, default| {
        rate(prefix)
            .or_else(|| {
                let base = fallback?;
                (base.0[0] > 0.0).then(|| base.0[index] / base.0[0] * input)
            })
            .unwrap_or(default)
    };
    let read = cache("cache_read_input_token_cost", 1, input);
    let write = cache("cache_creation_input_token_cost", 2, input);
    let hour = cache("cache_creation_input_token_cost_above_1hr", 4, write);
    Some(Rates([input, read, write, output, hour]))
}

fn read_speeds(raw: &Value, standard: Rates, suffix: &str) -> SpeedRates {
    let fast = finite(&raw["provider_specific_entry"]["fast"])
        .filter(|value| *value > 0.0)
        .map(|factor| Rates(standard.0.map(|rate| factor * rate)))
        .or_else(|| read_rate(raw, &format!("{suffix}_priority"), Some(standard), None));
    let ultrafast = read_rate(raw, &format!("{suffix}_ultrafast"), Some(standard), None);
    SpeedRates {
        standard,
        fast,
        ultrafast,
    }
}

fn split_cost(record: &Record, rates: Rates) -> [f64; 4] {
    let hour = record.cache_write_1h.min(record.tokens[2]);
    [
        record.tokens[0] as f64 * rates.0[0],
        record.tokens[1] as f64 * rates.0[1],
        (record.tokens[2] - hour) as f64 * rates.0[2] + hour as f64 * rates.0[4],
        record.tokens[3] as f64 * rates.0[3],
    ]
}

fn parse(bytes: &[u8]) -> io::Result<PriceTable> {
    let value = serde_json::from_slice::<Value>(bytes)?;
    let table = PriceTable::read(&value);
    if table.0.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No valid model rates",
        ));
    }
    Ok(table)
}

pub(super) fn load(userdata: &Path) -> io::Result<PriceTable> {
    let path = userdata.join(RATES_FILE);
    if fs::metadata(&path)?.len() > MAX_RATES_FILE as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Model rate file is too large",
        ));
    }
    parse(&fs::read(path)?)
}

pub(super) fn modified(userdata: &Path) -> Option<SystemTime> {
    fs::metadata(userdata.join(RATES_FILE))
        .and_then(|metadata| metadata.modified())
        .ok()
}

pub(super) fn fresh(modified: Option<SystemTime>) -> bool {
    modified
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|age| age < RATES_TTL)
}

pub(super) async fn refresh(userdata: &Path) -> io::Result<PriceTable> {
    let path = userdata.join(RATES_FILE);
    if fresh(modified(userdata))
        && let Ok(table) = load(userdata)
    {
        return Ok(table);
    }
    match download().await {
        Ok((bytes, table)) => {
            write_atomic(&path, &bytes)?;
            Ok(table)
        }
        Err(error) => load(userdata).or(Err(error)),
    }
}

async fn download() -> io::Result<(Vec<u8>, PriceTable)> {
    let client = Client::new(Options {
        use_env_proxy: true,
        follow_redirects: true,
        timeout: Some(Duration::from_secs(8)),
        ..Options::default()
    })?;
    let mut response = client
        .get(RATES_URL)
        .send()
        .await
        .and_then(Response::error_for_status)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > MAX_RATES_FILE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Model rate file is too large",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let table = parse(&bytes)?;
    Ok((bytes, table))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::usage::Provider;

    #[test]
    fn prices_keep_reported_cost_and_apply_custom_rates_by_token_type() {
        let table = PriceTable::read(&json!({
            "openai/model": {
                "input_cost_per_token": 0.001,
                "output_cost_per_token": 0.002,
                "cache_read_input_token_cost": 0.0001,
                "cache_creation_input_token_cost": 0.003,
                "cache_creation_input_token_cost_above_1hr": 0.004,
                "input_cost_per_token_above_1k_tokens": 0.002,
                "output_cost_per_token_above_1k_tokens": 0.004,
                "provider_specific_entry": {"fast": 2.0}
            }
        }));
        let mut record = Record::new(Provider::Codex, 0, "model", "session");
        record.tokens = [1_000, 100, 10, 50];
        record.reasoning = 25;
        record.cache_write_1h = 5;
        record.speed = Speed::Fast;

        let expected = [4.0, 0.04, 0.14, 0.4, 0.0];
        let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-10, "{a} differs from {b}");
        let estimated = table.price(&record, &record.model, None);
        for (actual, expected) in estimated.cost_by_type.into_iter().zip(expected) {
            close(actual, expected);
        }
        assert_eq!(estimated.processed(), 1_160);
        assert_eq!(estimated.reasoning, 25);
        close(estimated.premium, 2.29);
        close(estimated.cache_savings, 0.36);

        record.reported_cost = Some(1.0);
        close(table.price(&record, "openai/model", None).cost(), 1.0);
        let custom = PriceOverride {
            input: Some(2.0),
            cache_read: Some(0.0),
            cache_write: Some(3.0),
            output: Some(4.0),
            ..PriceOverride::default()
        };
        close(
            table.price(&record, &record.model, Some(&custom)).cost(),
            0.00223,
        );
        record.reported_cost = None;
        assert_eq!(
            table.price(&record, "unknown-model", None).unpriced_tokens,
            1_160
        );
    }
}
