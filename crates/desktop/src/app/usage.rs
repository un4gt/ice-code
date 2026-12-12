use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
};

use ice::config::ConfigFile;
use ice_code_server::{
    local::{ProviderCatalogs, ProviderDriver, Session},
    usage::{PriceTable, Snapshot},
};
use ice_ui::{breadcrumb, menu};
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
use time::OffsetDateTime;

use super::{
    backend, i18n,
    motion::{self, Presence, SpringParams},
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

    fn label(self) -> &'static str {
        let ut = i18n::usage();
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

    fn breakdown_label(self) -> &'static str {
        let ut = i18n::usage();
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

    fn label(self) -> &'static str {
        let ut = i18n::usage();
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

pub(super) struct Usage {
    presence: Presence,
    preferences: Preferences,
    available: Environments,
    environments: BTreeSet<Environment>,
    snapshots: BTreeMap<Environment, Snapshot>,
    rate_tables: BTreeMap<Environment, Arc<PriceTable>>,
    filter: Option<Filter>,
    by_time: bool,
    model: Option<Model>,
    model_presence: Presence,
    prices: prices::Prices,
    now: OffsetDateTime,
    include_other_providers: bool,
    enabled_providers: BTreeSet<Provider>,
    source_revision: u64,
    refreshing: bool,
    report: Arc<Reports>,
    report_cache: Arc<Mutex<ReportCache>>,
    revision: u64,
    calculating: bool,
    error: Option<String>,
    price_error: Option<String>,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            presence: Presence::closed(SpringParams::GENTLE),
            preferences: Preferences::default(),
            available: Environments::new(),
            environments: BTreeSet::new(),
            snapshots: BTreeMap::new(),
            rate_tables: BTreeMap::new(),
            filter: None,
            by_time: false,
            model: None,
            model_presence: Presence::closed(SpringParams::GENTLE),
            prices: prices::Prices::default(),
            now: local_now(),
            include_other_providers: false,
            enabled_providers: BTreeSet::new(),
            source_revision: 0,
            refreshing: false,
            report: Arc::default(),
            report_cache: Arc::default(),
            revision: 0,
            calculating: false,
            error: None,
            price_error: None,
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
        self.presence.is_open()
    }

    pub(super) fn is_animating(&self) -> bool {
        self.presence.is_animating()
            || self.model_presence.is_animating()
            || self.prices.is_animating()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        let was_mounted = self.presence.is_mounted();
        self.presence.step(dt);
        if was_mounted && self.presence.is_dismissed() {
            self.clear_cached_data();
        }
        self.model_presence.step(dt);
        if self.model_presence.is_dismissed() {
            self.model = None;
        }
        self.prices.advance_motion(dt);
    }

    fn clear_cached_data(&mut self) {
        self.source_revision = self.source_revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        self.refreshing = false;
        self.calculating = false;
        self.snapshots.clear();
        self.report = Arc::default();
        self.report_cache = Arc::default();
    }

    pub(super) fn sync_providers(&mut self, catalogs: Option<&ProviderCatalogs>) {
        let Some(catalogs) = catalogs else {
            return;
        };
        let mut enabled = BTreeSet::new();
        for catalog in catalogs.values() {
            if !catalog.enabled {
                continue;
            }
            let provider = match catalog.driver {
                ProviderDriver::Codex => Provider::Codex,
                ProviderDriver::Claude => Provider::Claude,
                ProviderDriver::OpenCode => Provider::OpenCode,
                ProviderDriver::Antigravity => Provider::Antigravity,
                ProviderDriver::Pi => Provider::Pi,
                ProviderDriver::Acp => continue,
            };
            enabled.insert(provider);
        }
        self.enabled_providers = enabled;
    }

    fn selectable_providers(&self) -> Vec<Provider> {
        let mut available = BTreeSet::new();
        for snapshot in self.snapshots.values() {
            available.extend(snapshot.providers.iter().copied());
            for (&provider, records) in &snapshot.records {
                if !records.is_empty() {
                    available.insert(provider);
                }
            }
        }
        if available.is_empty() {
            available.extend(self.enabled_providers.iter().copied());
        }
        let selected: Vec<_> = Provider::READERS
            .into_iter()
            .filter(|provider| available.contains(provider))
            .collect();
        if selected.is_empty() {
            Provider::READERS.to_vec()
        } else {
            selected
        }
    }

    pub(super) fn show(&mut self, session: Option<&Session>) -> Task<Message> {
        if self.presence.is_open() {
            return Task::none();
        }
        self.presence.show();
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
        self.clear_cached_data();
        self.model = None;
        self.model_presence.snap(false);
        if self.presence.is_open() {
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
        if self.filter.is_some() || self.model_presence.is_open() || self.prices.is_open() {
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
                self.presence.hide();
                self.filter = None;
                self.model = None;
                self.model_presence.snap(false);
                self.prices.close_immediate();
                if self.presence.is_dismissed() {
                    self.clear_cached_data();
                }
            }
            Message::Metric(metric) => {
                self.preferences.metric = metric;
                self.filter = None;
                self.model = None;
                self.model_presence.snap(false);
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
                let selectable = self.selectable_providers();
                let hidden = &mut self.preferences.hidden_providers;
                if let Some(provider) = provider {
                    if !hidden.remove(&provider) {
                        hidden.insert(provider);
                    }
                } else if selectable.iter().all(|provider| !hidden.contains(provider)) {
                    hidden.extend(selectable);
                } else {
                    for provider in selectable {
                        hidden.remove(&provider);
                    }
                }
                return self.recalculate();
            }
            Message::Model(model) => {
                let already_ready = self.report.model.as_ref().map(|(m, _)| m) == Some(&model);
                self.model = Some(model);
                if already_ready {
                    self.model_presence.restart_open();
                } else {
                    self.model_presence.snap(false);
                }
                return self.recalculate();
            }
            Message::CloseModel => {
                self.model_presence.hide();
                if self.model_presence.is_dismissed() {
                    self.model = None;
                }
            }
            Message::OpenPrices(model) => {
                self.filter = None;
                self.model = None;
                self.model_presence.snap(false);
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
                    Err(error) => self.error = Some(i18n::current().usage_refresh_error(&error)),
                }
            }
            Message::Cached(..) | Message::Refreshed(..) => {}
            Message::Rates(id, result) => {
                self.price_error = result
                    .as_ref()
                    .err()
                    .map(|_| i18n::usage().auto_prices_unavailable.to_owned());
                if let Ok(prices) = result
                    && self
                        .rate_tables
                        .get(&id)
                        .is_none_or(|previous| !Arc::ptr_eq(previous, &prices))
                {
                    self.rate_tables.insert(id, prices);
                    if self.presence.is_open() {
                        return self.recalculate();
                    }
                }
            }
            Message::Calculated(revision, result) => {
                self.calculating = false;
                if !self.presence.is_open() {
                    return Task::none();
                }
                if revision != self.revision {
                    return self.calculate();
                }
                let had_model = self.model.is_some()
                    && self.report.model.as_ref().map(|(m, _)| m) == self.model.as_ref();
                match result {
                    Ok(report) => {
                        self.report = report;
                        let has_model = self.model.is_some()
                            && self.report.model.as_ref().map(|(m, _)| m) == self.model.as_ref();
                        if !had_model && has_model {
                            self.model_presence.restart_open();
                        }
                    }
                    Err(error) => self.error = Some(i18n::current().usage_group_error(&error)),
                }
            }
        }
        Task::none()
    }

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, workbench::Message>,
        viewport: Size,
        cs: Colors,
    ) -> Element<'a, workbench::Message> {
        let inset: f32 = if viewport.width >= 1024.0 { 40.0 } else { 24.0 };
        let padding = Padding {
            top: inset.max(34.0),
            ..Padding::new(inset)
        };
        let progress = self.presence.progress();
        let mounted = self.presence.is_mounted();
        let open = self.presence.is_open();
        let panel: Element<'a, Message> = if mounted {
            let width = (viewport.width - inset * 2.0).min(1280.0);
            let modal_cs = cs.with_alpha(motion::modal_opacity(progress, open));
            motion::modal_reveal(
                progress,
                open,
                self.view(width, viewport.width >= 1024.0, modal_cs),
            )
            .into()
        } else {
            Space::new().into()
        };
        let dark = cs.dark;
        Layer::new(base, panel.map(workbench::Message::Usage), mounted)
            .animation(Animation::None)
            .padding(padding)
            .backdrop_with(move |_| {
                Color::BLACK.scale_alpha(motion::backdrop_alpha(progress, dark))
            })
            .on_dismiss(workbench::Message::Usage(Message::Close))
            .into()
    }

    fn view(&self, width: f32, wide: bool, cs: Colors) -> Element<'_, Message> {
        let ut = i18n::usage();
        let metric = self.preferences.metric;
        let period = self.preferences.period;
        let model_progress = self.model_presence.progress();
        let model_open = self.model_presence.is_open();
        let model_cs = cs.with_alpha(motion::modal_opacity(model_progress, model_open));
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
                        model_cs,
                    ))
                });
                let mut content = column![].spacing(14);
                for warning in self.error.iter().chain(&self.price_error).chain(
                    self.environments
                        .iter()
                        .filter_map(|id| self.snapshots.get(id))
                        .flat_map(|snapshot| snapshot.warnings.iter()),
                ) {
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
                self.header(width, cs),
                divider(1.0),
                crate::app::scrolling::smooth(
                    scroll_area(container(body).center_x(Fill)).height(Fill),
                ),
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
                .color(
                    shadcn_iced::theme::tokens(theme)
                        .palette
                        .border
                        .scale_alpha(cs.opacity),
                )
                .width(1),
            shadow: Shadow {
                color: Color::BLACK.scale_alpha(0.24 * cs.opacity),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 26.0,
            },
            ..Default::default()
        });
        let model_mounted = self.model_presence.is_mounted() && model.is_some();
        let model_open = model_open && model.is_some();
        let model_panel: Element<'_, Message> = if model_mounted {
            model.map_or_else(
                || Space::new().into(),
                |modal| motion::modal_reveal(model_progress, model_open, modal).into(),
            )
        } else {
            Space::new().into()
        };
        let dark = cs.dark;
        let content = Layer::new(content, model_panel, model_mounted)
            .animation(Animation::None)
            .padding(dialog::LAYER_PADDING)
            .backdrop_with(move |_| {
                Color::BLACK.scale_alpha(motion::backdrop_alpha(model_progress, dark))
            })
            .on_dismiss(Message::CloseModel);
        self.prices.overlay(content.into(), cs)
    }

    fn header(&self, width: f32, cs: Colors) -> Element<'_, Message> {
        let ut = i18n::usage();
        let metric = self.preferences.metric;
        let period = self.preferences.period;
        let slash = || breadcrumb::slash(14.0);
        let breadcrumb = row![
            text_medium(ut.title, 14),
            slash(),
            dropdown(
                controls::environment_label(&self.environments, &self.available),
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
                self.provider_label(),
                self.filter == Some(Filter::Providers),
                Message::OpenFilter(Filter::Providers),
                Message::DismissFilter(Filter::Providers),
                self.provider_menu(cs),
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
                Period::ALL.map(|item| (item, item.label())),
                period,
                Message::Period,
                cs,
            )
        } else {
            segmented(
                Period::ALL.map(|item| (item, item.label())),
                period,
                Message::Period,
                cs,
            )
        };
        let metrics = if compact {
            self.options(
                Filter::Metric,
                Metric::ALL.map(|item| (item, item.label())),
                metric,
                Message::Metric,
                cs,
            )
        } else {
            segmented(
                Metric::ALL.map(|item| (item, item.label())),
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
        let mut options = listbox::Listbox::new(menu::highlight)
            .min_width(style::rem(9.0))
            .highlighted(items.iter().position(|(item, _)| *item == current))
            .typeahead(true);
        for (item, label) in items {
            options = options
                .item(
                    controls::checked_row(controls::filter_label(label), item == current, None),
                    Some(message(item)),
                )
                .text_value(label);
        }
        dropdown(
            label.to_owned(),
            self.filter == Some(filter),
            Message::OpenFilter(filter),
            Message::DismissFilter(filter),
            menu::panel_with(options),
            true,
            cs,
        )
    }

    fn provider_label(&self) -> String {
        let locale = i18n::current();
        let ut = locale.usage();
        let selectable = self.selectable_providers();
        let visible: Vec<_> = selectable
            .iter()
            .copied()
            .filter(|provider| !self.preferences.hidden_providers.contains(provider))
            .collect();
        match visible.as_slice() {
            [] => ut.no_providers.to_owned(),
            [provider] => provider.label().to_owned(),
            providers if providers.len() == selectable.len() => ut.all_providers.to_owned(),
            providers => locale.usage_providers_count(providers.len()),
        }
    }

    fn provider_menu(&self, cs: Colors) -> Element<'static, Message> {
        let ut = i18n::usage();
        let hidden = &self.preferences.hidden_providers;
        let selectable = self.selectable_providers();
        let mut options = listbox::Listbox::new(menu::highlight)
            .min_width(style::rem(11.5))
            .typeahead(true)
            .item(
                controls::checked_row(
                    controls::filter_label(ut.all_providers),
                    selectable.iter().all(|provider| !hidden.contains(provider)),
                    None,
                ),
                Some(Message::Provider(None)),
            )
            .text_value(ut.all_providers)
            .push(menu::separator());
        for provider in selectable {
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
