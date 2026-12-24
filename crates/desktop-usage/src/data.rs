use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use ice::usage::{PriceOverride, PriceTable, Record, Snapshot};
use ice_desktop_client::remote::usage::Summary;
use iced::{Color, color};
use time::{Duration, OffsetDateTime, Time};
use uuid::Uuid;

use super::{Metric, Period, style::Colors};

pub(super) use ice::usage::{Provider, Totals};

pub type Environment = Uuid;
pub(super) type Environments = indexmap::IndexMap<Environment, String>;
pub(super) type PriceOverrides = BTreeMap<Environment, BTreeMap<String, PriceOverride>>;

pub(super) fn provider_color(provider: Provider, cs: Colors) -> Color {
    match provider {
        Provider::Codex => cs.text,
        Provider::Claude => color!(0xd97757).scale_alpha(cs.opacity),
        Provider::Grok => mix(cs.text, cs.background, 0.72),
        Provider::Cursor => color!(0x8b8b8b).scale_alpha(cs.opacity),
        Provider::OpenCode => color!(0x5b9bbd).scale_alpha(cs.opacity),
        Provider::Antigravity => color!(0x8c7bd1).scale_alpha(cs.opacity),
        Provider::Pi => color!(0x4d9f8a).scale_alpha(cs.opacity),
        Provider::Muse => color!(0x0866ff).scale_alpha(cs.opacity),
        Provider::FreeHand => color!(0x9b72d8).scale_alpha(cs.opacity),
        Provider::Acp => color!(0x309baf).scale_alpha(cs.opacity),
    }
}

pub(super) fn mix(ink: Color, background: Color, amount: f32) -> Color {
    Color::from_rgba(
        background.r + (ink.r - background.r) * amount,
        background.g + (ink.g - background.g) * amount,
        background.b + (ink.b - background.b) * amount,
        background.a + (ink.a - background.a) * amount,
    )
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Model {
    pub(super) provider: Provider,
    pub(super) id: String,
}

pub(super) trait MetricValue {
    fn value(self, metric: Metric) -> f64;
}

impl MetricValue for Totals {
    fn value(self, metric: Metric) -> f64 {
        match metric {
            Metric::Cost => self.cost(),
            Metric::Tokens => self.processed() as f64,
        }
    }
}

#[derive(Debug)]
pub(super) struct Bucket {
    pub(super) at: OffsetDateTime,
    pub(super) total: Totals,
    pub(super) providers: [Totals; Provider::ALL.len()],
}

#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) total: Totals,
    pub(super) providers: [Totals; Provider::ALL.len()],
    pub(super) models: BTreeMap<Model, Totals>,
    pub(super) buckets: Vec<Bucket>,
}

#[derive(Debug, Default)]
pub struct Reports {
    pub(super) all: Report,
    pub(super) model: Option<(Model, Report)>,
    pub(super) environments: BTreeMap<Environment, Totals>,
}

impl Reports {
    fn add_bucket(&mut self, id: Environment, index: usize, model: Model, totals: Totals) {
        self.environments.entry(id).or_default().add(totals);
        self.all.add(index, model.provider, totals);
        if let Some((selected, report)) = &mut self.model
            && *selected == model
        {
            report.add(index, model.provider, totals);
        }
        self.all.models.entry(model).or_default().add(totals);
    }

    // A session can span multiple dates and models. Each environment counts
    // distinct sessions over the whole period before we combine providers.
    fn add_sessions(&mut self, id: Environment, provider: Provider, count: u64) {
        self.environments.entry(id).or_default().sessions += count;
        self.all.providers[provider as usize].sessions += count;
        self.all.total.sessions += count;
    }

    fn add_remote(&mut self, id: Environment, summary: &Summary, query: &Query) {
        for bucket in &summary.buckets {
            if query.hidden.contains(&bucket.provider) {
                continue;
            }
            let model = Model {
                provider: bucket.provider,
                id: bucket.model.clone(),
            };
            self.add_bucket(id, bucket.index, model, bucket.totals);
        }
        for (&provider, &sessions) in &summary.sessions {
            if !query.hidden.contains(&provider) {
                self.add_sessions(id, provider, sessions);
            }
        }
    }
}

pub(super) struct Query {
    pub(super) period: Period,
    pub(super) now: OffsetDateTime,
    pub(super) environments: BTreeSet<Environment>,
    pub(super) hidden: BTreeSet<Provider>,
    pub(super) model: Option<Model>,
}

#[derive(Default)]
pub(super) struct ReportCache {
    providers: BTreeMap<(Environment, Provider), ProviderBuckets>,
}

impl ReportCache {
    pub(super) fn build(
        &mut self,
        query: &Query,
        snapshots: &BTreeMap<Environment, Snapshot>,
        summaries: &BTreeMap<Environment, Arc<Summary>>,
        rates: &BTreeMap<Environment, Arc<PriceTable>>,
        overrides: &PriceOverrides,
    ) -> Reports {
        let window = Window::new(query.period, query.now);
        let mut reports = Reports {
            all: Report::new(&window),
            model: query
                .model
                .clone()
                .map(|model| (model, Report::new(&window))),
            environments: BTreeMap::new(),
        };
        let empty = PriceTable::default();
        for id in &query.environments {
            if let Some(summary) = summaries.get(id) {
                reports.environments.entry(*id).or_default();
                reports.add_remote(*id, summary, query);
                continue;
            }
            let Some(snapshot) = snapshots.get(id) else {
                continue;
            };
            reports.environments.entry(*id).or_default();
            let rates = rates.get(id);
            let prices = overrides.get(id);
            let table = rates.map_or(&empty, Arc::as_ref);
            for (&provider, records) in &snapshot.records {
                if query.hidden.contains(&provider) || records.is_empty() {
                    continue;
                }
                let provider_buckets = self.providers.entry((*id, provider)).or_default();
                provider_buckets.update(records, rates, prices, table, &window);
                let mut sessions = HashSet::new();
                let mut models = BTreeMap::<&str, HashSet<&str>>::new();
                for (index, bounds) in window.bounds().enumerate() {
                    let groups = &provider_buckets.buckets[&bounds];
                    for (name, group) in groups {
                        let model = Model {
                            provider,
                            id: name.clone(),
                        };
                        reports.add_bucket(*id, index, model, group.totals);
                        models
                            .entry(name)
                            .or_default()
                            .extend(group.sessions.iter().map(String::as_str));
                        sessions.extend(group.sessions.iter().map(String::as_str));
                    }
                }
                reports.add_sessions(*id, provider, sessions.len() as u64);
                for (name, sessions) in models {
                    let model = Model {
                        provider,
                        id: name.to_owned(),
                    };
                    let count = sessions.len() as u64;
                    if let Some(total) = reports.all.models.get_mut(&model) {
                        total.sessions += count;
                    }
                    if let Some((selected, single)) = &mut reports.model
                        && *selected == model
                    {
                        single.total.sessions += count;
                        single.providers[provider as usize].sessions += count;
                    }
                }
            }
        }
        reports
    }
}

type Bounds = (i64, i64);
type ModelPrices = BTreeMap<String, PriceOverride>;
type Groups = BTreeMap<String, Group>;

#[derive(Default)]
struct Group {
    totals: Totals,
    sessions: HashSet<String>,
}

#[derive(Default)]
struct ProviderBuckets {
    records: Arc<[Record]>,
    rates: Option<Arc<PriceTable>>,
    prices: Option<ModelPrices>,
    buckets: BTreeMap<Bounds, Groups>,
}

impl ProviderBuckets {
    fn update(
        &mut self,
        records: &Arc<[Record]>,
        rates: Option<&Arc<PriceTable>>,
        prices: Option<&ModelPrices>,
        table: &PriceTable,
        window: &Window,
    ) {
        let same_rates = match (&self.rates, rates) {
            (Some(held), Some(rates)) => Arc::ptr_eq(held, rates),
            (None, None) => true,
            _ => false,
        };
        if !same_rates || self.prices.as_ref() != prices {
            self.buckets.clear();
            self.rates = rates.cloned();
            self.prices = prices.cloned();
        }

        let cutoff = window.last - Duration::days(93);
        let changed = !Arc::ptr_eq(&self.records, records);
        self.buckets.retain(|&(start, end), groups| {
            if end <= millis(cutoff) || !window.keep((start, end)) {
                return false;
            }
            if changed {
                let old = records_in(&self.records, (start, end));
                let new = records_in(records, (start, end));
                if let Some(appended) = new.strip_prefix(old) {
                    add_records(groups, appended, table, prices);
                } else {
                    return false;
                }
            }
            true
        });
        self.records = Arc::clone(records);
        for bounds in window.bounds() {
            self.buckets.entry(bounds).or_insert_with(|| {
                let mut groups = BTreeMap::new();
                add_records(&mut groups, records_in(records, bounds), table, prices);
                groups
            });
        }
    }
}

fn records_in(records: &[Record], (start, end): Bounds) -> &[Record] {
    let first = records.partition_point(|record| record.at < start);
    let length = records[first..].partition_point(|record| record.at < end);
    &records[first..first + length]
}

fn add_records(
    groups: &mut Groups,
    records: &[Record],
    table: &PriceTable,
    prices: Option<&ModelPrices>,
) {
    for record in records {
        let (displayed, custom) = PriceOverride::resolve(prices, &record.model);
        let amount = table.price(record, displayed, custom);
        let group = match groups.get_mut(displayed) {
            Some(group) => group,
            None => groups.entry(displayed.to_owned()).or_default(),
        };
        group.totals.add(amount);
        if !record.session.is_empty() && !group.sessions.contains(&record.session) {
            group.sessions.insert(record.session.clone());
        }
    }
}

impl Report {
    fn new(window: &Window) -> Self {
        let buckets = (0..window.length)
            .map(|index| Bucket {
                at: window.first + window.step * index,
                total: Totals::default(),
                providers: [Totals::default(); Provider::ALL.len()],
            })
            .collect();
        Self {
            buckets,
            ..Self::default()
        }
    }

    fn add(&mut self, index: usize, provider: Provider, amount: Totals) {
        let bucket = &mut self.buckets[index];
        bucket.total.add(amount);
        bucket.providers[provider as usize].add(amount);
        self.total.add(amount);
        self.providers[provider as usize].add(amount);
    }

    pub(super) fn active_providers(&self) -> impl Iterator<Item = Provider> + '_ {
        Provider::READERS.into_iter().filter(|provider| {
            let total = self.providers[*provider as usize];
            total.processed() > 0 || total.cost() > 0.0
        })
    }
}

struct Window {
    start: OffsetDateTime,
    first: OffsetDateTime,
    last: OffsetDateTime,
    step: Duration,
    length: i32,
}

impl Window {
    fn new(period: Period, now: OffsetDateTime) -> Self {
        if period == Period::Day {
            // The server groups a rolling day into clock hours, including
            // the partial hours at both ends. Use the same axis locally.
            let start = now - Duration::hours(24);
            let first =
                start.replace_time(Time::MIDNIGHT) + Duration::hours(i64::from(start.hour()));
            Self {
                start,
                first,
                last: now + Duration::milliseconds(1),
                step: Duration::hours(1),
                length: 25,
            }
        } else {
            let length = i32::from(period.days());
            let first = now.replace_time(Time::MIDNIGHT) - Duration::days(i64::from(length - 1));
            Self {
                start: first,
                first,
                last: first + Duration::days(i64::from(length)),
                step: Duration::days(1),
                length,
            }
        }
    }
    fn bounds(&self) -> impl Iterator<Item = Bounds> {
        let first = millis(self.first);
        let step = self.step.whole_milliseconds() as i64;
        (0..self.length).map(move |index| {
            let start = first + step * i64::from(index);
            (
                start.max(millis(self.start)),
                (start + step).min(millis(self.last)),
            )
        })
    }

    fn keep(&self, bounds: Bounds) -> bool {
        let (start, end) = bounds;
        end - start > 3_600_000 || self.bounds().any(|current| current == bounds)
    }
}

fn millis(at: OffsetDateTime) -> i64 {
    at.unix_timestamp_nanos().div_euclid(1_000_000) as i64
}
