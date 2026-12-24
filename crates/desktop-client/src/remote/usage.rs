//! Use the same bounded, server-priced summaries as the Web dashboard.
//! Neither transcript records nor session identifiers leave the environment.
use super::Remote;
use ice::usage::{PriceOverride, Provider, Totals};
use ice_ui::usage::Period;
use serde::Deserialize;
use serde_json::json;
use std::{collections::BTreeMap, io};
use time::{Duration, OffsetDateTime, Time, UtcOffset, format_description::well_known::Rfc3339};

#[derive(Debug)]
pub struct Summary {
    pub first: OffsetDateTime,
    pub step: Duration,
    pub length: i32,
    pub buckets: Vec<Bucket>,
    pub sessions: BTreeMap<Provider, u64>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct Bucket {
    pub index: usize,
    pub provider: Provider,
    pub model: String,
    pub totals: Totals,
}

#[derive(Deserialize)]
struct Response {
    buckets: Vec<WireBucket>,
    sources: Vec<Source>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    fingerprint: Fingerprint,
    distinct_sessions: u64,
    message: Option<String>,
}

#[derive(Deserialize)]
struct Fingerprint {
    provider: Provider,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireBucket {
    day: String,
    hour_start: Option<String>,
    provider: Provider,
    model: String,
    totals: Tokens,
    cost_usd: f64,
    category_cost_usd: Costs,
    cache_savings_usd: f64,
    unpriced_tokens: u64,
    #[serde(default)]
    fast_cost_usd: f64,
    #[serde(default)]
    ultrafast_cost_usd: f64,
    #[serde(default)]
    speed_premium_usd: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    uncached_input_tokens: u64,
    cached_input_tokens: u64,
    cache_creation_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Costs {
    input: f64,
    cache_read: f64,
    cache_write: f64,
    output: f64,
}

impl WireBucket {
    fn totals(&self) -> Totals {
        let cost = &self.category_cost_usd;
        let allocated = cost.input + cost.cache_read + cost.cache_write + cost.output;
        let standard = self.cost_usd - self.fast_cost_usd - self.ultrafast_cost_usd;
        Totals {
            tokens: [
                self.totals.uncached_input_tokens,
                self.totals.cached_input_tokens,
                self.totals.cache_creation_tokens,
                self.totals.output_tokens,
            ],
            reasoning: self.totals.reasoning_tokens,
            cost_by_type: [
                cost.input,
                cost.cache_read,
                cost.cache_write,
                cost.output,
                (self.cost_usd - allocated).max(0.0),
            ],
            cost_by_speed: [
                standard.max(0.0),
                self.fast_cost_usd,
                self.ultrafast_cost_usd,
            ],
            cache_savings: self.cache_savings_usd,
            premium: self.speed_premium_usd,
            unpriced_tokens: self.unpriced_tokens,
            ..Totals::default()
        }
    }
}

impl Remote {
    pub async fn usage_summary(
        &self,
        period: Period,
        now: OffsetDateTime,
        cached: bool,
        prices: &BTreeMap<String, PriceOverride>,
    ) -> io::Result<Summary> {
        let (zone, now) = match iana_time_zone::get_timezone() {
            Ok(zone) => (zone, now),
            Err(_) => ("UTC".to_owned(), now.to_offset(UtcOffset::UTC)),
        };
        let hourly = period == Period::Day;
        let start = if hourly {
            now - Duration::hours(24)
        } else {
            now.replace_time(Time::MIDNIGHT) - Duration::days(i64::from(period.days()) - 1)
        };
        let mut request = json!({
            "sinceDay": start.date().to_string(),
            "untilDay": now.date().to_string(),
            "timeZone": zone,
            "resolution": if hourly { "hour" } else { "day" },
            "provisional": cached,
            "awaitRefresh": !cached,
        });
        if hourly {
            request["sinceTime"] = json!(start.format(&Rfc3339).map_err(io::Error::other)?);
            request["untilTime"] = json!(now.format(&Rfc3339).map_err(io::Error::other)?);
        }
        if !prices.is_empty() {
            request["priceOverrides"] = json!(prices);
        }
        let query = self.request("server.getUsageSummary", request);
        let value = if cached {
            // A slow provisional read must not block the actual refresh.
            tokio::time::timeout(std::time::Duration::from_secs(12), query)
                .await
                .map_err(io::Error::other)??
        } else {
            query.await?
        };
        self.ensure_online()?;
        let response: Response = serde_json::from_value(value).map_err(io::Error::other)?;
        response.into_summary(period, start)
    }
}

impl Response {
    fn into_summary(self, period: Period, start: OffsetDateTime) -> io::Result<Summary> {
        // The server aligns hours to the clock. A rolling day can have two
        // partial hours at the ends; both are already clipped by sinceTime/untilTime.
        let (first, step, length) = if period == Period::Day {
            let hour = Time::from_hms(start.hour(), 0, 0).map_err(io::Error::other)?;
            (start.replace_time(hour), Duration::hours(1), 25)
        } else {
            (start, Duration::days(1), i32::from(period.days()))
        };
        let mut summary = Summary {
            first,
            step,
            length,
            buckets: Vec::with_capacity(self.buckets.len()),
            sessions: BTreeMap::new(),
            warnings: Vec::new(),
        };
        for source in self.sources {
            let count = summary
                .sessions
                .entry(source.fingerprint.provider)
                .or_default();
            *count = count.saturating_add(source.distinct_sessions);
            if let Some(message) = source.message
                && !summary.warnings.contains(&message)
            {
                summary.warnings.push(message);
            }
        }
        for bucket in self.buckets {
            let index = if period == Period::Day {
                let hour = bucket
                    .hour_start
                    .as_deref()
                    .ok_or_else(|| io::Error::other("Missing usage hour"))?;
                let at = OffsetDateTime::parse(hour, &Rfc3339).map_err(io::Error::other)?;
                (at - first).whole_hours()
            } else {
                let date = time::Date::parse(
                    &bucket.day,
                    &time::format_description::well_known::Iso8601::DATE,
                )
                .map_err(io::Error::other)?;
                (date - first.date()).whole_days()
            };
            if !(0..i64::from(length)).contains(&index) {
                return Err(io::Error::other("Usage bucket outside requested period"));
            }
            summary.buckets.push(Bucket {
                index: index as usize,
                totals: bucket.totals(),
                model: bucket.model,
                provider: bucket.provider,
            });
        }
        Ok(summary)
    }
}
