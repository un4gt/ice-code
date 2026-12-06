use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
};

use ice_code_server::{
    local::Session,
    usage::{PriceTable, Snapshot},
};
use ice_ui::menu::{self, menu};
use iced::{
    Center, Color, Element, Fill, Padding, Shadow, Size, Task, Vector, border,
    widget::{Space, column, container, row, text},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    dialog,
    icon::lucide,
    primitive::{Layer, layer::Animation, listbox},
    scroll_area::scroll_area,
};
use t3coder_core::config::ConfigFile;
use time::OffsetDateTime;

use super::{
    backend,
    i18n::Locale,
    style::{self, ButtonStyle, Colors},
    windows::Shortcut,
    workbench,
};

mod controls;
mod data;
mod overview;
mod prices;

#[cfg(test)]
mod tests;

use self::{
    controls::{divider, dropdown, provider_mark, segmented, text_medium},
    data::{Environment, Environments, Model, Provider, Query, ReportCache, Reports},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Period {
    Day,
    Week,
    #[default]
    Month,
    Quarter,
}

impl Period {
    pub(super) const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Quarter];

    fn label(self, locale: Locale) -> &'static str {
        let ut = locale.usage();
        match self {
            Self::Day => ut.period_day,
            Self::Week => ut.period_week,
            Self::Month => ut.period_month,
            Self::Quarter => ut.period_quarter,
        }
    }

    fn days(self) -> u8 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }

    fn breakdown_label(self, locale: Locale) -> &'static str {
        let ut = locale.usage();
        if self == Self::Day {
            ut.breakdown_hour
        } else {
            ut.breakdown_day
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Metric {
    #[default]
    #[serde(alias = "limits")]
    Cost,
    Tokens,
}

impl Metric {
    const ALL: [Self; 2] = [Self::Cost, Self::Tokens];

    fn label(self, locale: Locale) -> &'static str {
        let ut = locale.usage();
        match self {
            Self::Cost => ut.metric_cost,
            Self::Tokens => ut.metric_tokens,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    metric: Metric,
    period: Period,
    hidden_providers: BTreeSet<Provider>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Filter {
    Environments,
    Providers,
    Period,
    Metric,
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Close,
    Metric(Metric),
    Period(Period),
    TimeBreakdown(bool),
    OpenFilter(Filter),
    DismissFilter(Filter),
    Environment(Option<Environment>),
    Provider(Option<Provider>),
    Model(Model),
    CloseModel,
    OpenPrices(Option<String>),
    Prices(prices::Message),
    Refresh,
    Cached(u64, Result<(Snapshot, Arc<PriceTable>), String>),
    Refreshed(u64, Result<Snapshot, String>),
    Rates(Environment, Result<Arc<PriceTable>, String>),
    Calculated(u64, Result<Arc<Reports>, String>),
}

enum UsageError {
    Refresh(String),
    Group(String),
}

impl UsageError {
    fn format(&self, locale: Locale) -> String {
        match self {
            Self::Refresh(error) => locale.usage_refresh_error(error),
            Self::Group(error) => locale.usage_group_error(error),
        }
    }
}

pub(super) struct Usage {
    open: bool,
    preferences: Preferences,
    available: Environments,
    environments: BTreeSet<Environment>,
    snapshots: BTreeMap<Environment, Snapshot>,
    rate_tables: BTreeMap<Environment, Arc<PriceTable>>,
    filter: Option<Filter>,
    by_time: bool,
    model: Option<Model>,
    prices: prices::Prices,
    now: OffsetDateTime,
    include_other_providers: bool,
    source_revision: u64,
    refreshing: bool,
    report: Arc<Reports>,
    report_cache: Arc<Mutex<ReportCache>>,
    revision: u64,
    calculating: bool,
    error: Option<UsageError>,
    price_error: bool,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            open: false,
            preferences: Preferences::default(),
            available: Environments::new(),
            environments: BTreeSet::new(),
            snapshots: BTreeMap::new(),
            rate_tables: BTreeMap::new(),
            filter: None,
            by_time: false,
            model: None,
            prices: prices::Prices::default(),
            now: local_now(),
            include_other_providers: false,
            source_revision: 0,
            refreshing: false,
            report: Arc::default(),
            report_cache: Arc::default(),
            revision: 0,
            calculating: false,
            error: None,
            price_error: false,
        }
    }
}

impl Usage {
    pub(super) fn restore(&mut self, preferences: Preferences) {
        self.preferences = preferences;
    }

    pub(super) fn restore_prices(&mut self, config: ConfigFile) {
        self.prices.restore(config);
    }

    pub(super) fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn show(&mut self, session: Option<&Session>) -> Task<Message> {
        if self.open {
            return Task::none();
        }
        self.open = true;
        self.environments = self.available.keys().copied().collect();
        self.by_time = false;
        self.now = local_now();
        self.reload_sources(session)
    }

    pub(super) fn sync_source_scope(
        &mut self,
        include_other: bool,
        session: Option<&Session>,
    ) -> Task<Message> {
        if include_other == self.include_other_providers {
            return Task::none();
        }
        self.include_other_providers = include_other;
        self.reload_sources(session)
    }

    pub(super) fn reload_sources(&mut self, session: Option<&Session>) -> Task<Message> {
        self.source_revision = self.source_revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        self.refreshing = false;
        self.snapshots.clear();
        self.report = Arc::default();
        self.model = None;
        if self.open {
            self.refresh(session)
        } else {
            Task::none()
        }
    }

    pub(super) fn refresh(&mut self, session: Option<&Session>) -> Task<Message> {
        let Some(session) = session.cloned() else {
            return Task::none();
        };
        let identity = session.environment();
        let id = identity.id;
        if self.available.insert(id, identity.name.clone()).is_none() {
            self.environments.insert(id);
        }
        if self.refreshing {
            return Task::none();
        }
        self.refreshing = true;
        self.error = None;
        let revision = self.source_revision;
        let cached = session.clone();
        let scanning = session.clone();
        let scan = Task::perform(
            backend::blocking(move || scanning.usage(true)),
            move |result| Message::Refreshed(revision, result),
        );
        let history = if self.snapshots.contains_key(&id) {
            scan
        } else {
            Task::perform(
                backend::blocking(move || Ok((cached.usage(false)?, cached.cached_usage_prices()))),
                move |result| Message::Cached(revision, result),
            )
            .chain(scan)
        };
        let rates = Task::perform(
            async move {
                session
                    .refresh_usage_prices()
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| Message::Rates(id, result),
        );
        Task::batch([history, rates])
    }

    fn recalculate(&mut self) -> Task<Message> {
        self.revision = self.revision.wrapping_add(1);
        if self.calculating {
            return Task::none();
        }
        self.calculate()
    }

    fn calculate(&mut self) -> Task<Message> {
        self.calculating = true;
        let revision = self.revision;
        let query = Query {
            period: self.preferences.period,
            now: self.now,
            environments: self.environments.clone(),
            hidden: self.preferences.hidden_providers.clone(),
            model: self.model.clone(),
        };
        let snapshots = self.snapshots.clone();
        let rates = self.rate_tables.clone();
        let prices = self.prices.overrides();
        let cache = Arc::clone(&self.report_cache);
        Task::perform(
            backend::blocking(move || {
                let mut cache = cache
                    .lock()
                    .map_err(|_| io::Error::other("Usage report cache is unavailable"))?;
                Ok(Arc::new(cache.build(&query, &snapshots, &rates, &prices)))
            }),
            move |result| Message::Calculated(revision, result),
        )
    }

    pub(super) fn shortcut(&self, shortcut: Shortcut) -> Option<Message> {
        if self.filter.is_some() || self.model.is_some() || self.prices.is_open() {
            return None;
        }
        match shortcut {
            Shortcut::UsageMetric(metric) => Some(Message::Metric(metric)),
            Shortcut::UsagePeriod(period) => Some(Message::Period(period)),
            Shortcut::Usage | Shortcut::Escape => Some(Message::Close),
            _ => None,
        }
    }

    pub(super) fn update(&mut self, message: Message, session: Option<&Session>) -> Task<Message> {
        match message {
            Message::Close => {
                self.open = false;
                self.filter = None;
                self.model = None;
                self.prices.close();
            }
            Message::Metric(metric) => {
                self.preferences.metric = metric;
                self.filter = None;
                self.model = None;
            }
            Message::Period(period) => {
                self.preferences.period = period;
                self.filter = None;
                return self.recalculate();
            }
            Message::TimeBreakdown(by_time) => self.by_time = by_time,
            Message::OpenFilter(filter) => {
                self.filter = if self.filter == Some(filter) {
                    None
                } else {
                    Some(filter)
                };
            }
            Message::DismissFilter(filter) => {
                if self.filter == Some(filter) {
                    self.filter = None;
                }
            }
            Message::Environment(environment) => {
                controls::toggle(
                    &mut self.environments,
                    environment,
                    self.available.keys().copied(),
                );
                return self.recalculate();
            }
            Message::Provider(provider) => {
                let hidden = &mut self.preferences.hidden_providers;
                if let Some(provider) = provider {
                    if !hidden.remove(&provider) {
                        hidden.insert(provider);
                    }
                } else if Provider::READERS
                    .iter()
                    .all(|provider| !hidden.contains(provider))
                {
                    hidden.extend(Provider::READERS);
                } else {
                    for provider in Provider::READERS {
                        hidden.remove(&provider);
                    }
                }
                return self.recalculate();
            }
            Message::Model(model) => {
                self.model = Some(model);
                return self.recalculate();
            }
            Message::CloseModel => self.model = None,
            Message::OpenPrices(model) => {
                self.filter = None;
                self.model = None;
                self.prices.open(
                    self.available.clone(),
                    self.environments.clone(),
                    model.as_deref(),
                );
            }
            Message::Prices(message) => {
                let saved = matches!(message, prices::Message::Save);
                self.prices.update(message);
                if saved {
                    return self.recalculate();
                }
            }
            Message::Refresh => return self.refresh(session),
            Message::Cached(revision, Ok((snapshot, prices)))
                if revision == self.source_revision =>
            {
                let id = snapshot.environment.id;
                self.rate_tables.entry(id).or_insert(prices);
                self.snapshots.insert(id, snapshot);
                return self.recalculate();
            }
            Message::Refreshed(revision, result) if revision == self.source_revision => {
                self.now = local_now();
                self.refreshing = false;
                match result {
                    Ok(snapshot) => {
                        self.snapshots.insert(snapshot.environment.id, snapshot);
                        return self.recalculate();
                    }
                    Err(error) => self.error = Some(UsageError::Refresh(error)),
                }
            }
            Message::Cached(..) | Message::Refreshed(..) => {}
            Message::Rates(id, result) => {
                self.price_error = result.is_err();
                if let Ok(prices) = result
                    && self
                        .rate_tables
                        .get(&id)
                        .is_none_or(|previous| !Arc::ptr_eq(previous, &prices))
                {
                    self.rate_tables.insert(id, prices);
                    return self.recalculate();
                }
            }
            Message::Calculated(revision, result) => {
                self.calculating = false;
                if revision != self.revision {
                    return self.calculate();
                }
                match result {
                    Ok(report) => self.report = report,
                    Err(error) => self.error = Some(UsageError::Group(error)),
                }
            }
        }
        Task::none()
    }

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, workbench::Message>,
        viewport: Size,
        locale: Locale,
        cs: Colors,
    ) -> Element<'a, workbench::Message> {
        let inset: f32 = if viewport.width >= 1024.0 { 40.0 } else { 24.0 };
        let padding = Padding {
            top: inset.max(34.0),
            ..Padding::new(inset)
        };
        let panel = if self.open {
            let width = (viewport.width - inset * 2.0).min(1280.0);
            self.view(width, viewport.width >= 1024.0, locale, cs)
        } else {
            Space::new().into()
        };
        Layer::new(base, panel.map(workbench::Message::Usage), self.open)
            .animation(Animation::None)
            .padding(padding)
            .backdrop_with(dialog::backdrop)
            .on_dismiss(workbench::Message::Usage(Message::Close))
            .into()
    }

    fn view(&self, width: f32, wide: bool, locale: Locale, cs: Colors) -> Element<'_, Message> {
        let ut = locale.usage();
        let metric = self.preferences.metric;
        let period = self.preferences.period;
        let (body, model): (Element<'_, Message>, Option<Element<'_, Message>>) =
            if self.environments.is_empty() {
                let message = if self.available.is_empty() {
                    ut.waiting_environment
                } else {
                    ut.select_environment
                };
                (text(message).size(14).color(cs.muted).into(), None)
            } else {
                let report = &self.report.all;
                let details = self.report.model.as_ref().and_then(|(model, single)| {
                    if self.model.as_ref() != Some(model) {
                        return None;
                    }
                    let amounts = *report.models.get(model)?;
                    Some(overview::model_details(
                        model,
                        amounts,
                        report.total,
                        single,
                        metric,
                        period,
                        locale,
                        cs,
                    ))
                });
                let mut content = column![].spacing(14);
                if let Some(error) = &self.error {
                    content = content.push(text(error.format(locale)).size(13).color(cs.muted));
                }
                if self.price_error {
                    content =
                        content.push(text(ut.auto_prices_unavailable).size(13).color(cs.muted));
                }
                for warning in self
                    .environments
                    .iter()
                    .filter_map(|id| self.snapshots.get(id))
                    .flat_map(|snapshot| snapshot.warnings.iter())
                {
                    content = content.push(text(warning.clone()).size(13).color(cs.muted));
                }
                if report.models.is_empty() && (self.refreshing || self.calculating) {
                    content = content.push(text(ut.loading_history).size(14).color(cs.muted));
                } else if report.models.is_empty() {
                    content = content.push(text(ut.no_usage_in_range).size(14).color(cs.muted));
                } else {
                    content = content.push(overview::view(
                        report,
                        self.by_time,
                        metric,
                        period,
                        wide,
                        locale,
                        cs,
                    ));
                }
                (content.into(), details)
            };
        let body = container(body)
            .padding(Padding {
                top: 24.0,
                right: 24.0,
                bottom: 48.0,
                left: 24.0,
            })
            .max_width(1024)
            .width(Fill);
        let content = container(
            column![
                self.header(width, locale, cs),
                divider(1.0),
                scroll_area(container(body).center_x(Fill)).height(Fill),
            ]
            .height(Fill)
            .width(Fill),
        )
        .width(Fill)
        .height(Fill)
        .max_width(1280)
        .max_height(960)
        .clip(true)
        .style(move |theme| container::Style {
            background: Some(cs.background.into()),
            text_color: Some(cs.text),
            border: border::rounded(16)
                .color(shadcn_iced::theme::tokens(theme).palette.border)
                .width(1),
            shadow: Shadow {
                color: Color::BLACK.scale_alpha(0.24),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 26.0,
            },
            ..Default::default()
        });
        let model_open = model.is_some();
        let content = Layer::new(
            content,
            model.unwrap_or_else(|| Space::new().into()),
            model_open,
        )
        .animation(Animation::None)
        .padding(dialog::LAYER_PADDING)
        .backdrop_with(dialog::backdrop)
        .on_dismiss(Message::CloseModel);
        self.prices.overlay(content.into(), locale, cs)
    }

    fn header(&self, width: f32, locale: Locale, cs: Colors) -> Element<'_, Message> {
        let ut = locale.usage();
        let metric = self.preferences.metric;
        let period = self.preferences.period;
        let slash = || lucide::SLASH.sized(13).color(cs.muted.scale_alpha(0.65));
        let breadcrumb = row![
            text_medium(ut.title, 14),
            slash(),
            dropdown(
                controls::environment_label(&self.environments, &self.available, locale),
                self.filter == Some(Filter::Environments),
                Message::OpenFilter(Filter::Environments),
                Message::DismissFilter(Filter::Environments),
                menu::panel_with(
                    controls::environment_menu(
                        &self.environments,
                        &self.available,
                        Some(if self.refreshing {
                            ut.scanning
                        } else {
                            ut.ready
                        }),
                        Message::Environment,
                        locale,
                        cs,
                    )
                    .push(menu::separator())
                    .item(
                        listbox::row(
                            row![
                                lucide::SLIDERS_HORIZONTAL.sized(16),
                                controls::filter_label(ut.model_prices)
                            ]
                            .spacing(8)
                            .align_y(Center),
                            None,
                        )
                        .padding([4, 8]),
                        Some(Message::OpenPrices(None)),
                    )
                    .text_value(ut.model_prices),
                ),
                false,
                cs,
            ),
            slash(),
            dropdown(
                self.provider_label(locale),
                self.filter == Some(Filter::Providers),
                Message::OpenFilter(Filter::Providers),
                Message::DismissFilter(Filter::Providers),
                self.provider_menu(locale, cs),
                false,
                cs,
            ),
        ]
        .spacing(7)
        .align_y(Center);
        let compact = width < 956.0;
        let periods = if compact {
            self.options(
                Filter::Period,
                Period::ALL.map(|item| (item, item.label(locale))),
                period,
                Message::Period,
                cs,
            )
        } else {
            segmented(
                Period::ALL.map(|item| (item, item.label(locale))),
                period,
                Message::Period,
                cs,
            )
        };
        let metrics = if compact {
            self.options(
                Filter::Metric,
                Metric::ALL.map(|item| (item, item.label(locale))),
                metric,
                Message::Metric,
                cs,
            )
        } else {
            segmented(
                Metric::ALL.map(|item| (item, item.label(locale))),
                metric,
                Message::Metric,
                cs,
            )
        };
        row![
            breadcrumb,
            Space::new().width(Fill),
            (self.refreshing || self.calculating)
                .then(|| text(ut.updating).size(11).color(cs.muted)),
            periods,
            metrics,
            style::icon_button(
                lucide::REFRESH_CW,
                ut.refresh_usage,
                ButtonStyle::Quiet,
                (!self.refreshing && !self.available.is_empty()).then_some(Message::Refresh)
            ),
            style::icon_button(
                lucide::X,
                ut.close_esc,
                ButtonStyle::Quiet,
                Some(Message::Close)
            ),
        ]
        .spacing(if compact { 3 } else { 8 })
        .align_y(Center)
        .height(48)
        .width(Fill)
        .padding(Padding::default().left(20).right(8))
        .into()
    }

    fn options<T: Copy + Eq, const N: usize>(
        &self,
        filter: Filter,
        items: [(T, &'static str); N],
        current: T,
        message: fn(T) -> Message,
        cs: Colors,
    ) -> Element<'static, Message> {
        let label = items
            .iter()
            .find(|(value, _)| *value == current)
            .map_or("", |(_, label)| *label);
        let options = items
            .into_iter()
            .fold(menu().min_width(110.0), |menu, (item, label)| {
                menu.radio(label, item == current, message(item))
            });
        dropdown(
            label.to_owned(),
            self.filter == Some(filter),
            Message::OpenFilter(filter),
            Message::DismissFilter(filter),
            options,
            true,
            cs,
        )
    }

    fn provider_label(&self, locale: Locale) -> String {
        let ut = locale.usage();
        let visible: Vec<_> = Provider::READERS
            .into_iter()
            .filter(|provider| !self.preferences.hidden_providers.contains(provider))
            .collect();
        match visible.as_slice() {
            [] => ut.no_providers.to_owned(),
            [provider] => provider.label().to_owned(),
            providers if providers.len() == Provider::READERS.len() => ut.all_providers.to_owned(),
            providers => locale.usage_providers_count(providers.len()),
        }
    }

    fn provider_menu(&self, locale: Locale, cs: Colors) -> Element<'static, Message> {
        let ut = locale.usage();
        let hidden = &self.preferences.hidden_providers;
        let mut options = listbox::Listbox::new(menu::highlight)
            .width(176)
            .typeahead(true)
            .item(
                controls::checked_row(
                    controls::filter_label(ut.all_providers),
                    Provider::READERS
                        .iter()
                        .all(|provider| !hidden.contains(provider)),
                    None,
                ),
                Some(Message::Provider(None)),
            )
            .text_value(ut.all_providers)
            .push(menu::separator());
        for provider in Provider::READERS {
            let content = row![
                provider_mark(provider, 14, cs),
                controls::filter_label(provider.label())
            ]
            .spacing(8)
            .align_y(Center);
            options = options
                .item(
                    controls::checked_row(content, !hidden.contains(&provider), None),
                    Some(Message::Provider(Some(provider))),
                )
                .text_value(provider.label());
        }
        menu::panel_with(options)
    }
}

fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}
