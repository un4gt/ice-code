use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use ice::usage::{PriceOverride, PriceTable, Record, Snapshot};
use iced::{Color, color};
use time::{Duration, OffsetDateTime, Time};
use uuid::Uuid;

use super::{Metric, Period, style::Colors};

pub(super) use ice::usage::{Provider, Totals};

pub type Environment = Uuid;
pub(super) type Environments = BTreeMap<Environment, String>;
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
        rates: &BTreeMap<Environment, Arc<PriceTable>>,
        overrides: &PriceOverrides,
    ) -> Reports {
        let window = Window::new(query.period, query.now);
        let mut all = Report::new(&window);
        let mut single = query.model.as_ref().map(|_| Report::new(&window));
        let empty = PriceTable::default();
        for id in &query.environments {
            let Some(snapshot) = snapshots.get(id) else {
                continue;
            };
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
                        all.add(index, provider, group.totals);
                        let model = Model {
                            provider,
                            id: name.clone(),
                        };
                        if let Some(single) = &mut single
                            && query.model.as_ref() == Some(&model)
                        {
                            single.add(index, provider, group.totals);
                        }
                        all.models.entry(model).or_default().add(group.totals);
                        models
                            .entry(name)
                            .or_default()
                            .extend(group.sessions.iter().map(String::as_str));
                        sessions.extend(group.sessions.iter().map(String::as_str));
                    }
                }
                let count = sessions.len() as u64;
                all.total.sessions += count;
                all.providers[provider as usize].sessions += count;
                for (name, sessions) in models {
                    let model = Model {
                        provider,
                        id: name.to_owned(),
                    };
                    let count = sessions.len() as u64;
                    if let Some(total) = all.models.get_mut(&model) {
                        total.sessions += count;
                    }
                    if let Some(single) = &mut single
                        && query.model.as_ref() == Some(&model)
                    {
                        single.total.sessions += count;
                        single.providers[provider as usize].sessions += count;
                    }
                }
            }
        }
        Reports {
            all,
            model: query.model.clone().zip(single),
        }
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
        let (displayed, custom) = mapped_price(prices, &record.model);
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

fn mapped_price<'a>(
    overrides: Option<&'a ModelPrices>,
    model: &'a str,
) -> (&'a str, Option<&'a PriceOverride>) {
    let Some(overrides) = overrides else {
        return (model, None);
    };
    let mut target = model;
    let mut remaining = overrides.len();
    while let Some(price) = overrides.get(target) {
        let Some(mapped) = price.map_to.as_deref() else {
            return (target, Some(price));
        };
        if remaining == 0 {
            return (model, None);
        }
        remaining -= 1;
        target = mapped;
    }
    (target, None)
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
    first: OffsetDateTime,
    last: OffsetDateTime,
    step: Duration,
    length: i32,
}

impl Window {
    fn new(period: Period, now: OffsetDateTime) -> Self {
        let (length, step, first) = if period == Period::Day {
            (24, Duration::hours(1), now - Duration::hours(24))
        } else {
            let days = i32::from(period.days());
            (
                days,
                Duration::days(1),
                now.replace_time(Time::MIDNIGHT) - Duration::days(i64::from(days - 1)),
            )
        };
        Self {
            first,
            last: first + step * length,
            step,
            length,
        }
    }

    fn bounds(&self) -> impl Iterator<Item = Bounds> {
        let first = millis(self.first);
        let step = self.step.whole_milliseconds() as i64;
        (0..self.length).map(move |index| {
            let start = first + step * i64::from(index);
            (start, start + step)
        })
    }

    fn keep(&self, (start, end): Bounds) -> bool {
        const HOUR_MS: i64 = 3_600_000;
        if end - start == HOUR_MS && self.step == Duration::hours(1) {
            let first = millis(self.first);
            return start >= first && end <= millis(self.last) && (start - first) % HOUR_MS == 0;
        }
        true
    }
}

fn millis(at: OffsetDateTime) -> i64 {
    at.unix_timestamp_nanos().div_euclid(1_000_000) as i64
}
