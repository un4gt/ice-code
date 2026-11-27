use std::collections::BTreeSet;

use iced::{
    Center, Color, Element, Fill, Padding, Shadow, Size, Task, Vector, border,
    widget::{Space, column, container, row, text},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    dialog,
    icon::lucide,
    menu::{self, menu},
    primitive::{Layer, layer::Animation, listbox},
    scroll_area::scroll_area,
};
use time::OffsetDateTime;

use super::{
    style::{self, ButtonStyle, Colors},
    windows::Shortcut,
    workbench,
};

mod controls;
mod limits;
mod mock;
mod overview;
mod prices;

#[cfg(test)]
mod tests;

use self::{
    controls::{divider, dropdown, provider_mark, segmented, text_medium},
    mock::{Environment, Model, Provider, Report},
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
        match self {
            Self::Day => "Past 24h",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "90 days",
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
        if self == Self::Day { "Hour" } else { "Day" }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Metric {
    Cost,
    Tokens,
    #[default]
    Limits,
}

impl Metric {
    const ALL: [Self; 3] = [Self::Cost, Self::Tokens, Self::Limits];

    fn label(self) -> &'static str {
        match self {
            Self::Cost => "Cost",
            Self::Tokens => "Tokens",
            Self::Limits => "Limits",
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
    OpenPrices(Option<&'static str>),
    Prices(prices::Message),
    Limits(limits::Message),
    Refresh,
    Refreshed,
}

pub(super) struct Usage {
    open: bool,
    preferences: Preferences,
    environments: BTreeSet<Environment>,
    filter: Option<Filter>,
    by_time: bool,
    model: Option<Model>,
    prices: prices::Prices,
    limits: limits::Limits,
    now: OffsetDateTime,
    refreshing: bool,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            open: false,
            preferences: Preferences::default(),
            environments: Environment::ALL.into(),
            filter: None,
            by_time: false,
            model: None,
            prices: prices::Prices::default(),
            limits: limits::Limits::default(),
            now: local_now(),
            refreshing: false,
        }
    }
}

impl Usage {
    pub(super) fn restore(&mut self, preferences: Preferences) {
        self.preferences = preferences;
    }

    pub(super) fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn show(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.environments = Environment::ALL.into();
        self.by_time = false;
        self.now = local_now();
    }

    pub(super) fn shortcut(&self, shortcut: Shortcut) -> Option<Message> {
        if self.filter.is_some()
            || self.model.is_some()
            || self.prices.is_open()
            || self.limits.is_open()
        {
            return None;
        }
        match shortcut {
            Shortcut::UsageMetric(metric) => Some(Message::Metric(metric)),
            Shortcut::UsagePeriod(period) if self.preferences.metric != Metric::Limits => {
                Some(Message::Period(period))
            }
            Shortcut::Usage | Shortcut::Escape => Some(Message::Close),
            _ => None,
        }
    }

    pub(super) fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Close => {
                self.open = false;
                self.filter = None;
                self.model = None;
                self.prices.close();
                self.limits.close();
            }
            Message::Metric(metric) => {
                self.preferences.metric = metric;
                self.filter = None;
                self.model = None;
                self.limits.close();
            }
            Message::Period(period) if self.preferences.metric != Metric::Limits => {
                self.preferences.period = period;
                self.filter = None;
            }
            Message::Period(_) => {}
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
                controls::toggle(&mut self.environments, environment, Environment::ALL);
                self.limits.close();
            }
            Message::Provider(provider) => {
                let hidden = &mut self.preferences.hidden_providers;
                if let Some(provider) = provider {
                    if !hidden.remove(&provider) {
                        hidden.insert(provider);
                    }
                } else if hidden.is_empty() {
                    *hidden = Provider::ALL.into();
                } else {
                    hidden.clear();
                }
                self.limits.close();
            }
            Message::Model(model) => self.model = Some(model),
            Message::CloseModel => self.model = None,
            Message::OpenPrices(model) => {
                self.filter = None;
                self.model = None;
                self.prices.open(self.environments.clone(), model);
            }
            Message::Prices(message) => self.prices.update(message),
            Message::Limits(message) => self.limits.update(message),
            Message::Refresh if !self.refreshing => {
                self.refreshing = true;
                return Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_millis(350)).await },
                    |()| Message::Refreshed,
                );
            }
            Message::Refresh => {}
            Message::Refreshed => {
                self.now = local_now();
                self.refreshing = false;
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
        let panel = if self.open {
            let width = (viewport.width - inset * 2.0).min(1280.0);
            self.view(width, viewport.width >= 1024.0, cs)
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

    fn view(&self, width: f32, wide: bool, cs: Colors) -> Element<'_, Message> {
        let Preferences {
            metric,
            period,
            hidden_providers,
        } = &self.preferences;
        let (metric, period) = (*metric, *period);
        let limits = metric == Metric::Limits;
        let (body, model): (Element<'_, Message>, Option<Element<'_, Message>>) =
            if self.environments.is_empty() {
                let message = if limits {
                    "Select an environment to see limits."
                } else {
                    "Select an environment to see usage."
                };
                (text(message).size(14).color(cs.muted).into(), None)
            } else if limits {
                (
                    self.limits
                        .view(&self.environments, hidden_providers, width, cs),
                    None,
                )
            } else {
                let report =
                    Report::new(period, self.now, &self.environments, hidden_providers, None);
                let details = self.model.and_then(|model| {
                    let amounts = *report.models.get(&model)?;
                    let single = Report::new(
                        period,
                        self.now,
                        &self.environments,
                        hidden_providers,
                        Some(model),
                    );
                    Some(overview::model_details(
                        model,
                        amounts,
                        report.total,
                        single,
                        metric,
                        period,
                        cs,
                    ))
                });
                (
                    overview::view(report, self.by_time, metric, period, wide, cs),
                    details,
                )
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
        self.prices.overlay(content.into(), cs)
    }

    fn header(&self, width: f32, cs: Colors) -> Element<'_, Message> {
        let metric = self.preferences.metric;
        let period = self.preferences.period;
        let slash = || lucide::SLASH.sized(13).color(cs.muted.scale_alpha(0.65));
        let breadcrumb = row![
            text_medium("Usage", 14),
            slash(),
            dropdown(
                controls::environment_label(&self.environments),
                self.filter == Some(Filter::Environments),
                Message::OpenFilter(Filter::Environments),
                Message::DismissFilter(Filter::Environments),
                menu::panel_with(
                    controls::environment_menu(
                        &self.environments,
                        metric != Metric::Limits,
                        Message::Environment,
                        cs
                    )
                    .push(menu::separator())
                    .item(
                        listbox::row(
                            row![
                                lucide::SLIDERS_HORIZONTAL.sized(16),
                                controls::filter_label("Model prices")
                            ]
                            .spacing(8)
                            .align_y(Center),
                            None,
                        )
                        .padding([4, 8]),
                        Some(Message::OpenPrices(None)),
                    )
                    .text_value("Model prices"),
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
        let periods = (metric != Metric::Limits).then(|| {
            if compact {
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
            }
        });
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
        let refresh_label = if metric == Metric::Limits {
            "Refresh limits"
        } else {
            "Refresh usage"
        };
        row![
            breadcrumb,
            Space::new().width(Fill),
            text("Sample data").size(11).color(cs.muted),
            periods,
            metrics,
            style::icon_button(
                lucide::REFRESH_CW,
                refresh_label,
                ButtonStyle::Quiet,
                (!self.refreshing).then_some(Message::Refresh)
            ),
            style::icon_button(
                lucide::X,
                "Close (Esc)",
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

    fn provider_label(&self) -> String {
        let visible: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|provider| !self.preferences.hidden_providers.contains(provider))
            .collect();
        match visible.as_slice() {
            [] => "No providers".to_owned(),
            [provider] => provider.label().to_owned(),
            providers if providers.len() == Provider::ALL.len() => "All providers".to_owned(),
            providers => format!("{} providers", providers.len()),
        }
    }

    fn provider_menu(&self, cs: Colors) -> Element<'static, Message> {
        let hidden = &self.preferences.hidden_providers;
        let mut options = listbox::Listbox::new(menu::highlight)
            .width(176)
            .typeahead(true)
            .item(
                controls::checked_row(
                    controls::filter_label("All providers"),
                    hidden.is_empty(),
                    None,
                ),
                Some(Message::Provider(None)),
            )
            .text_value("All providers")
            .push(menu::separator());
        for provider in Provider::ALL {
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
