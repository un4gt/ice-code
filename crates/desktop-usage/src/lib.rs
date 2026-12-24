use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
};

use ice::config::ConfigFile;
use ice::usage::{PriceTable, Snapshot};
use ice_ui::Element;
pub use ice_ui::usage::{Metric, Period, Preferences};
use ice_ui::{breadcrumb, menu};
use iced::{
    Center, Color, Fill, Padding, Size, Task, border,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    dialog,
    icon::lucide,
    primitive::{Layer, layer::Animation, listbox},
    scroll_area::scroll_area,
};
use time::OffsetDateTime;

use ice_desktop_client::remote::usage::Summary;
use ice_desktop_i18n as i18n;
use ice_ui::{
    motion::{self, Presence, SpringParams},
    shortcuts::Shortcut,
    style::{self, ButtonStyle, Colors},
};

mod controls;
mod data;
mod overview;
mod prices;
mod sources;

pub use sources::{Connection, Source, Sources};

#[cfg(test)]
mod tests;

use self::{
    controls::{divider, dropdown, provider_mark, segmented, text_medium},
    data::{Environment, Model, Provider, Query, ReportCache, Reports},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Filter {
    Environments,
    Providers,
    Period,
    Metric,
}

#[derive(Clone, Debug)]
pub enum Message {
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
    Cached(
        Environment,
        u64,
        Result<(Snapshot, Arc<PriceTable>), String>,
    ),
    Refreshed(Environment, u64, Result<Snapshot, String>),
    RemoteSummary {
        id: Environment,
        revision: u64,
        cached: bool,
        result: Result<Arc<Summary>, String>,
    },
    Rates(Environment, u64, Result<Arc<PriceTable>, String>),
    Calculated(u64, Result<Arc<Reports>, String>),
}

pub enum Action {
    None,
    Task(Task<Message>),
    Load {
        revision: u64,
        cached: bool,
        task: Task<Message>,
    },
}

pub struct Usage {
    presence: Presence,
    preferences: Preferences,
    sources: Sources,
    follow_all: bool,
    environments: BTreeSet<Environment>,
    snapshots: BTreeMap<Environment, Snapshot>,
    summaries: BTreeMap<Environment, Arc<Summary>>,
    rate_tables: BTreeMap<Environment, Arc<PriceTable>>,
    filter: Option<Filter>,
    by_time: bool,
    model: Option<Model>,
    model_presence: Presence,
    prices: prices::Prices,
    now: OffsetDateTime,
    source_revision: u64,
    report: Arc<Reports>,
    report_cache: Arc<Mutex<ReportCache>>,
    revision: u64,
    calculating: Option<u64>,
    error: Option<String>,
    price_error: Option<String>,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            presence: Presence::closed(SpringParams::GENTLE),
            preferences: Preferences::default(),
            sources: Sources::new(),
            follow_all: true,
            environments: BTreeSet::new(),
            snapshots: BTreeMap::new(),
            summaries: BTreeMap::new(),
            rate_tables: BTreeMap::new(),
            filter: None,
            by_time: false,
            model: None,
            model_presence: Presence::closed(SpringParams::GENTLE),
            prices: prices::Prices::default(),
            now: local_now(),
            source_revision: 0,
            report: Arc::default(),
            report_cache: Arc::default(),
            revision: 0,
            calculating: None,
            error: None,
            price_error: None,
        }
    }
}

impl Usage {
    pub fn restore(&mut self, preferences: Preferences) {
        self.preferences = preferences;
    }

    pub fn restore_prices(&mut self, config: ConfigFile) {
        self.prices.restore(config);
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    pub fn is_animating(&self) -> bool {
        self.presence.is_animating()
            || self.model_presence.is_animating()
            || self.prices.is_animating()
    }

    pub fn advance_motion(&mut self, dt: f32) {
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

    pub fn is_mounted(&self) -> bool {
        self.presence.is_mounted()
    }

    fn clear_cached_data(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.calculating = None;
        self.sources.clear();
        self.snapshots.clear();
        self.summaries.clear();
        self.rate_tables.clear();
        self.error = None;
        self.price_error = None;
        self.report = Arc::default();
        self.report_cache = Arc::default();
    }

    fn selectable_providers(&self) -> Vec<Provider> {
        let mut available = BTreeSet::new();
        // Keep the provider filter stable while narrowing the environment filter.
        for summary in self.summaries.values() {
            available.extend(summary.sessions.keys().copied());
            available.extend(summary.buckets.iter().map(|bucket| bucket.provider));
        }
        for snapshot in self.snapshots.values() {
            available.extend(snapshot.providers.iter().copied());
            for (&provider, records) in &snapshot.records {
                if !records.is_empty() {
                    available.insert(provider);
                }
            }
        }
        if available.is_empty() {
            for source in self.sources.values() {
                available.extend(source.providers.iter().copied());
            }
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

    fn recalculate(&mut self) -> Task<Message> {
        self.revision = self.revision.wrapping_add(1);
        if self.calculating.is_some() {
            return Task::none();
        }
        self.calculate()
    }

    fn calculate(&mut self) -> Task<Message> {
        let revision = self.revision;
        self.calculating = Some(revision);
        let query = Query {
            period: self.preferences.period,
            now: self.now,
            environments: self.environments.clone(),
            hidden: self.preferences.hidden_providers.clone(),
            model: self.model.clone(),
        };
        let snapshots = self.snapshots.clone();
        let summaries = self.summaries.clone();
        let rates = self.rate_tables.clone();
        let prices = self.prices.overrides();
        let cache = Arc::clone(&self.report_cache);
        Task::perform(
            ice_desktop_platform::blocking(move || {
                let mut cache = cache
                    .lock()
                    .map_err(|_| io::Error::other("Usage report cache is unavailable"))?;
                Ok(Arc::new(
                    cache.build(&query, &snapshots, &summaries, &rates, &prices),
                ))
            }),
            move |result| Message::Calculated(revision, result),
        )
    }

    pub fn shortcut(&self, shortcut: Shortcut) -> Option<Message> {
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

    pub fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Close => {
                self.presence.hide();
                for source in self.sources.values_mut() {
                    source.request = None;
                }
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
                let changed = self.preferences.period != period;
                self.preferences.period = period;
                self.filter = None;
                if changed {
                    self.report = Arc::default();
                    return self.reload_summaries();
                }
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
                    self.sources.keys().copied(),
                );
                self.follow_all = self.environments.len() == self.sources.len();
                self.report = Arc::default();
                return self.load_selected();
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
                return Action::Task(self.recalculate());
            }
            Message::Model(model) => {
                let already_ready = self.report.model.as_ref().map(|(m, _)| m) == Some(&model);
                self.model = Some(model);
                if already_ready {
                    self.model_presence.restart_open();
                } else {
                    self.model_presence.snap(false);
                }
                return Action::Task(self.recalculate());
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
                self.prices
                    .open(self.names(), self.environments.clone(), model.as_deref());
            }
            Message::Prices(message) => {
                let saved = matches!(message, prices::Message::Save);
                self.prices.update(message);
                if saved {
                    return self.reload_summaries();
                }
            }
            Message::Refresh => return self.refresh(),
            Message::RemoteSummary {
                id,
                revision,
                cached,
                result,
            } => {
                let Some(source) = self.source_for(id, revision).filter(|s| s.pending) else {
                    return Action::None;
                };
                if !cached {
                    source.pending = false;
                    source.request = None;
                }
                match result {
                    Ok(summary) => {
                        self.summaries.insert(id, summary);
                        return Action::Task(self.recalculate());
                    }
                    Err(error) if !cached => source.error = Some(error),
                    Err(_) => {}
                }
            }
            Message::Cached(id, revision, Ok((snapshot, prices)))
                if self.source_for(id, revision).is_some_and(|s| s.pending)
                    && id == snapshot.environment.id =>
            {
                self.rate_tables.entry(id).or_insert(prices);
                self.snapshots.insert(id, snapshot);
                return Action::Task(self.recalculate());
            }
            Message::Cached(..) => {}
            Message::Refreshed(id, revision, result) => {
                let Some(source) = self.source_for(id, revision).filter(|s| s.pending) else {
                    return Action::None;
                };
                source.pending = false;
                match result {
                    Ok(snapshot) if id == snapshot.environment.id => {
                        self.snapshots.insert(id, snapshot);
                        return Action::Task(self.recalculate());
                    }
                    Ok(_) => source.error = Some(i18n::usage().failed.to_owned()),
                    Err(error) => source.error = Some(error),
                }
            }
            Message::Rates(id, revision, result) => {
                if self.source_for(id, revision).is_none() {
                    return Action::None;
                }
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
                        return Action::Task(self.recalculate());
                    }
                }
            }
            Message::Calculated(revision, result) => {
                if self.calculating != Some(revision) {
                    return Action::None;
                }
                self.calculating = None;
                if !self.presence.is_open() {
                    return Action::None;
                }
                if revision != self.revision {
                    return Action::Task(self.calculate());
                }
                let had_model = self.model.is_some()
                    && self.report.model.as_ref().map(|(m, _)| m) == self.model.as_ref();
                match result {
                    Ok(report) => {
                        self.error = None;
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
        Action::None
    }

    pub fn overlay(&self, viewport: Size, scale_factor: f32, cs: Colors) -> Element<'_, Message> {
        let inset: f32 = if viewport.width >= 1024.0 { 40.0 } else { 24.0 };
        let padding = Padding {
            top: inset.max(34.0),
            ..Padding::new(inset)
        };
        let progress = self.presence.progress();
        let mounted = self.presence.is_mounted();
        let open = self.presence.is_open();
        let panel: Element<'_, Message> = if mounted {
            let width = (viewport.width - inset * 2.0).min(1280.0);
            let modal_cs = cs.with_alpha(motion::modal_opacity(progress, open));
            motion::modal_reveal(
                progress,
                open,
                self.view(width, viewport.width >= 1024.0, scale_factor, modal_cs),
            )
            .into()
        } else {
            Space::new().into()
        };
        let dark = cs.dark;
        Layer::new(Space::new().width(Fill).height(Fill), panel, mounted)
            .animation(Animation::None)
            .padding(padding)
            .backdrop_with(move |_| {
                Color::BLACK.scale_alpha(motion::backdrop_alpha(progress, dark))
            })
            .on_dismiss(Message::Close)
            .into()
    }

    fn environment_totals(&self, cs: Colors) -> Element<'_, Message> {
        use data::MetricValue;
        let metric = self.preferences.metric;
        let mut items = row![].spacing(20);
        for (id, source) in self.selected_sources() {
            let label = if let Some(amount) = self.report.environments.get(id) {
                let value = overview::format_value(amount.value(metric), metric);
                if source.error.is_some() {
                    format!("{value} · {}", i18n::usage().cached)
                } else if source.pending {
                    format!("{value} · {}", i18n::usage().scanning)
                } else {
                    value
                }
            } else if !source.offline() && source.error.is_none() {
                i18n::usage().updating.to_owned()
            } else {
                source.status().unwrap_or("—").to_owned()
            };
            items = items.push(
                row![
                    text(&source.name).size(12).color(cs.muted),
                    text_medium(label, 12),
                ]
                .spacing(6)
                .align_y(Center),
            );
        }
        items.wrap().into()
    }

    fn selected_sources(&self) -> impl Iterator<Item = (&Environment, &Source)> {
        self.sources
            .iter()
            .filter(|(id, _)| self.environments.contains(*id))
    }

    fn warnings(&self) -> Vec<String> {
        let mut warnings: Vec<_> = self.error.iter().cloned().collect();
        for (id, source) in self.selected_sources() {
            let mut add = |warning: &str| warnings.push(format!("{} · {warning}", source.name));
            if source.offline() {
                if self.environments.len() == 1 {
                    add(i18n::usage().offline);
                }
                continue;
            }
            if let Some(error) = &source.error {
                add(&i18n::current().usage_refresh_error(error));
            }
            if matches!(source.connection, Connection::Local)
                && let Some(error) = &self.price_error
            {
                add(error);
            }
            if let Some(snapshot) = self.snapshots.get(id) {
                for warning in &snapshot.warnings {
                    add(warning);
                }
            }
            if let Some(summary) = self.summaries.get(id) {
                for warning in &summary.warnings {
                    add(warning);
                }
            }
        }
        warnings
    }

    fn view(&self, width: f32, wide: bool, scale_factor: f32, cs: Colors) -> Element<'_, Message> {
        let ut = i18n::usage();
        let model_progress = self.model_presence.progress();
        let model_open = self.model_presence.is_open();
        let model_cs = cs.with_alpha(motion::modal_opacity(model_progress, model_open));
        let (body, model): (Element<'_, Message>, Option<Element<'_, Message>>) =
            if self.environments.is_empty() {
                let message = if self.sources.is_empty() {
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
                        &self.preferences,
                        scale_factor,
                        model_cs,
                    ))
                });
                let mut content = column![].spacing(14);
                if self.environments.len() > 1 {
                    content = content.push(self.environment_totals(cs));
                }
                for warning in self.warnings() {
                    content = content.push(text(warning).size(13).color(cs.muted));
                }
                if report.models.is_empty() && (self.refreshing() || self.calculating.is_some()) {
                    content = content.push(text(ut.loading_history).size(14).color(cs.muted));
                } else if report.models.is_empty()
                    && self.environments.iter().any(|id| {
                        self.snapshots.contains_key(id) || self.summaries.contains_key(id)
                    })
                {
                    content = content.push(text(ut.no_usage_in_range).size(14).color(cs.muted));
                } else if report.models.is_empty() {
                    content = content.push(text(ut.unavailable).size(14).color(cs.muted));
                } else {
                    content = content.push(overview::view(
                        report,
                        self.by_time,
                        &self.preferences,
                        wide,
                        scale_factor,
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
        let content =
            container(
                column![
                    self.header(width, cs),
                    divider(1.0),
                    ice_ui::scrolling::smooth(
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
            // The border and backdrop separate the panel. A large blurred shadow
            // accumulates outside the repainted region on partial software redraws.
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
        let names = self.names();
        let breadcrumb = row![
            text_medium(ut.title, 14),
            slash(),
            dropdown(
                controls::environment_label(&self.environments, &names),
                self.filter == Some(Filter::Environments),
                Message::OpenFilter(Filter::Environments),
                Message::DismissFilter(Filter::Environments),
                menu::panel_with(
                    controls::environment_menu(
                        &self.environments,
                        &names,
                        |id| self.sources.get(id).and_then(Source::status),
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
            (self.refreshing() || self.calculating.is_some())
                .then(|| text(ut.updating).size(11).color(cs.muted)),
            periods,
            metrics,
            style::icon_button(
                lucide::REFRESH_CW,
                ut.refresh_usage,
                ButtonStyle::Quiet,
                self.can_refresh().then_some(Message::Refresh)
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
