use iced::{
    Center, Color, Element, Fill, Length, Padding,
    alignment::Horizontal,
    font::Weight,
    widget::{Column, Space, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    chart::{self, Curve, Series},
    dialog, font,
    icon::lucide,
    scroll_area::scroll_area,
    tooltip::tooltip,
};
use time::OffsetDateTime;

use super::{
    ButtonStyle, Colors, Locale, Message, Metric, Period,
    controls::{divider, dot, provider_mark, segmented, text_medium},
    data::{MetricValue, Model, Provider, Report, Totals, mix, provider_color},
    style,
};

pub(super) fn view(
    report: &Report,
    by_time: bool,
    metric: Metric,
    period: Period,
    wide: bool,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let ut = locale.usage();
    let totals = report.total;
    let providers = report.active_providers().collect::<Vec<_>>();
    let mut ranked = providers.clone();
    ranked.sort_by(|a, b| {
        report.providers[*b as usize]
            .value(metric)
            .total_cmp(&report.providers[*a as usize].value(metric))
    });
    let mut summary = column![headline(totals, metric, locale, cs)].spacing(20);
    for provider in ranked {
        summary = summary.push(provider_summary(
            provider,
            report.providers[provider as usize],
            totals,
            metric,
            locale,
            cs,
        ));
    }
    let title = match (period == Period::Day, metric) {
        (true, Metric::Tokens) => ut.hourly_tokens,
        (false, Metric::Tokens) => ut.daily_tokens,
        (true, _) => ut.hourly_cost,
        (false, _) => ut.daily_cost,
    };
    let plot = column![
        text_medium(title, 14),
        provider_chart(report, &providers, metric, period, locale, cs)
    ]
    .spacing(12)
    .width(Fill);
    let hero: Element<'_, Message> = if wide {
        row![summary.width(288), plot]
            .spacing(24)
            .width(Fill)
            .into()
    } else {
        column![summary.width(Fill), plot]
            .spacing(24)
            .width(Fill)
            .into()
    };
    let breakdown = row![
        text_medium(ut.breakdown, 14),
        Space::new().width(Fill),
        segmented(
            [(false, ut.model), (true, period.breakdown_label(locale))],
            by_time,
            Message::TimeBreakdown,
            cs
        ),
    ]
    .align_y(Center);
    let table = if by_time {
        time_breakdown(report, &providers, period, locale, cs)
    } else {
        model_breakdown(report, metric, locale, cs)
    };
    let mut body = column![hero, total_metrics(totals, locale, cs)]
        .width(Fill)
        .spacing(24);
    if totals.processed() > 0 {
        let bars: Element<'_, Message> = if metric == Metric::Tokens {
            let bar = token_bar(totals, locale, cs);
            if wide {
                row![bar, Space::new().width(Fill)]
                    .spacing(48)
                    .width(Fill)
                    .into()
            } else {
                bar
            }
        } else {
            let cost = cost_bar(totals, locale, cs);
            if let Some(speed) = speed_bar(totals, locale, cs) {
                if wide {
                    row![cost, speed].spacing(48).width(Fill).into()
                } else {
                    column![cost, speed].spacing(24).width(Fill).into()
                }
            } else {
                cost
            }
        };
        body = body.push(bars);
    }
    body.push(column![breakdown, table].spacing(12).width(Fill))
        .into()
}

fn headline(
    total: Totals,
    metric: Metric,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let sessions = session_label(total.sessions, locale);
    let detail = if metric == Metric::Cost {
        locale.usage_headline_cost(&sessions)
    } else {
        sessions
    };
    let unpriced = (metric == Metric::Cost && total.unpriced_tokens > 0).then(|| {
        let pct = percent(share(
            total.unpriced_tokens as f64,
            total.processed() as f64,
        ));
        tooltip(
            lucide::INFO.sized(12).color(cs.muted),
            locale.usage_unpriced_tooltip(&pct),
        )
    });
    column![
        big_number(format_value(total.value(metric), metric), 36),
        row![text(detail).size(12).color(cs.muted), unpriced]
            .spacing(4)
            .align_y(Center),
    ]
    .spacing(4)
    .into()
}

fn provider_summary(
    provider: Provider,
    value: Totals,
    all: Totals,
    metric: Metric,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let ratio = percent(share(value.value(metric), all.value(metric)));
    let detail = if metric == Metric::Cost {
        locale.usage_provider_cost_detail(&ratio, &tokens(value.processed()))
    } else {
        locale.usage_provider_tokens_detail(&ratio, &usd(value.cost()))
    };
    column![
        row![
            dot(provider_color(provider, cs), 8),
            provider_mark(provider, 16, cs),
            row![
                text(provider.label()).size(14),
                text(session_label(value.sessions, locale))
                    .size(11)
                    .color(cs.muted)
            ]
            .spacing(6)
            .align_y(Center)
            .width(Fill),
            text_medium(format_value(value.value(metric), metric), 14),
        ]
        .spacing(8)
        .align_y(Center)
        .width(Fill),
        text(detail).size(12).color(cs.muted),
    ]
    .spacing(4)
    .width(Fill)
    .into()
}

fn provider_chart(
    report: &Report,
    providers: &[Provider],
    metric: Metric,
    period: Period,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let labels = report
        .buckets
        .iter()
        .map(|bucket| bucket_label(bucket.at, period, true, locale));
    let has_values = report.total.value(metric) > 0.0;
    let mut plot = chart::area(labels)
        .height(230.0)
        .margin(Padding {
            top: 8.0,
            bottom: 6.0,
            left: if has_values { 4.0 } else { 64.0 },
            right: 0.0,
        })
        .curve(Curve::Monotone)
        .fill_opacity(0.12)
        .stroke_width(2.0)
        .active_dot(0.0)
        .category_axis(false)
        .value_axis(has_values)
        .value_ticks(5)
        .value_tick_formatter(move |value| {
            if value == 0.0 {
                "0".into()
            } else {
                format_value(f64::from(value), metric)
            }
        })
        .tooltip(!providers.is_empty())
        .tooltip_formatter(move |value| format_value(f64::from(value), metric))
        .tooltip_total(true)
        .legend(false);
    let mut layers = providers.to_vec();
    layers.sort_by(|a, b| {
        report.providers[*b as usize]
            .value(metric)
            .total_cmp(&report.providers[*a as usize].value(metric))
    });
    for provider in layers {
        let values = report
            .buckets
            .iter()
            .map(|bucket| bucket.providers[provider as usize].value(metric) as f32);
        plot =
            plot.series(Series::new(provider.label(), values).color(provider_color(provider, cs)));
    }
    let ticks = [
        0,
        report.buckets.len() / 2,
        report.buckets.len().saturating_sub(1),
    ]
    .map(|index| {
        report
            .buckets
            .get(index)
            .map_or_else(String::new, |bucket| {
                bucket_label(bucket.at, period, false, locale).to_uppercase()
            })
    });
    let axis = row![
        text(ticks[0].clone()).size(10).width(Fill),
        text(ticks[1].clone())
            .size(10)
            .width(Fill)
            .align_x(Horizontal::Center),
        text(ticks[2].clone())
            .size(10)
            .width(Fill)
            .align_x(Horizontal::Right),
    ]
    .padding(Padding::default().left(64.0));
    column![
        plot,
        container(axis).style(move |_| container::Style::default().color(cs.muted))
    ]
    .spacing(4)
    .width(Fill)
    .into()
}

fn total_metrics(total: Totals, locale: Locale, cs: Colors) -> Element<'static, Message> {
    let ut = locale.usage();
    let metrics = [
        (ut.processed_tokens, tokens(total.processed())),
        (ut.cached_input, tokens(total.tokens[1])),
        (ut.uncached_input, tokens(total.tokens[0])),
        (ut.output, tokens(total.tokens[3])),
        (ut.cache_savings, usd(total.cache_savings)),
    ];
    column![
        text_medium(ut.totals, 14),
        metrics_grid(metrics.into_iter(), 5, 16, cs),
    ]
    .spacing(10)
    .width(Fill)
    .into()
}

fn metrics_grid(
    metrics: impl Iterator<Item = (&'static str, String)>,
    columns: usize,
    size: u32,
    cs: Colors,
) -> Column<'static, Message> {
    let mut rows = column![].spacing(16);
    let mut line = row![].spacing(24).width(Fill);
    for (index, (label, value)) in metrics.enumerate() {
        if index != 0 && index % columns == 0 {
            rows = rows.push(line);
            line = row![].spacing(24).width(Fill);
        }
        line = line.push(
            column![
                text(label).size(12).color(cs.muted),
                big_number(value, size),
            ]
            .spacing(2)
            .width(Fill),
        );
    }
    rows.push(line)
}

fn token_bar(total: Totals, locale: Locale, cs: Colors) -> Element<'static, Message> {
    let ut = locale.usage();
    share_bar(
        ut.tokens_by_type,
        ut.token_types,
        total.tokens.map(|value| value as f64),
        [0.60, 0.30, 0.72, 1.0],
        Metric::Tokens,
        None,
        locale,
        cs,
    )
}

fn cost_bar(total: Totals, locale: Locale, cs: Colors) -> Element<'static, Message> {
    let ut = locale.usage();
    share_bar(
        ut.cost_by_type,
        ut.cost_types,
        total.cost_by_type,
        [0.60, 0.30, 0.72, 1.0, 0.44],
        Metric::Cost,
        None,
        locale,
        cs,
    )
}

fn speed_bar(total: Totals, locale: Locale, cs: Colors) -> Option<Element<'static, Message>> {
    let ut = locale.usage();
    (total.cost_by_speed[1] + total.cost_by_speed[2] > 0.0).then(|| {
        share_bar(
            ut.cost_by_speed,
            ut.speeds,
            total.cost_by_speed,
            [0.34, 0.66, 1.0],
            Metric::Cost,
            Some(total.premium),
            locale,
            cs,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn share_bar<const N: usize>(
    title: &'static str,
    labels: [&'static str; N],
    values: [f64; N],
    shades: [f32; N],
    metric: Metric,
    premium: Option<f64>,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let ut = locale.usage();
    let total = values.iter().sum();
    let mut bar = row![].spacing(2).width(Fill);
    let mut legend = row![].spacing(12).width(Fill);
    for ((label, amount), strength) in labels.into_iter().zip(values).zip(shades) {
        if amount <= 0.0 {
            continue;
        }
        let color = mix(cs.text, cs.background, strength);
        let formatted = format_value(amount, metric);
        let part = share(amount, total);
        let portion = (part * 1000.0).round().max(1.0) as u16;
        bar = bar.push(tooltip(
            style::surface(Space::new(), color, 4.0)
                .height(8)
                .width(Length::FillPortion(portion)),
            format!("{label} · {formatted} · {}", percent(part)),
        ));
        legend = legend.push(
            row![
                style::surface(Space::new(), color, 2.0).width(8).height(8),
                text(label).size(12).color(cs.muted),
                text(formatted).size(12),
            ]
            .spacing(5)
            .align_y(Center),
        );
    }
    column![
        row![
            text_medium(title, 14),
            Space::new().width(Fill),
            premium.map(|amount| row![
                text(ut.premium).size(12).color(cs.muted),
                text(usd(amount)).size(12)
            ]
            .spacing(5)),
        ]
        .align_y(Center),
        bar,
        legend.wrap(),
    ]
    .spacing(10)
    .width(Fill)
    .into()
}

fn model_breakdown(
    report: &Report,
    metric: Metric,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let ut = locale.usage();
    let mut rows = column![
        row![
            heading("#", 24, cs),
            heading(ut.model, Fill, cs),
            end_heading(ut.metric_cost, 100, cs),
            end_heading(ut.share, 78, cs),
            end_heading(ut.metric_tokens, 92, cs),
        ]
        .padding([8, 8]),
        divider(1.0),
    ]
    .width(Fill);
    let mut models: Vec<_> = report.models.iter().collect();
    models.sort_by(|(_, a), (_, b)| {
        b.value(metric)
            .total_cmp(&a.value(metric))
            .then_with(|| b.cost().total_cmp(&a.cost()))
    });
    let Some((_, first)) = models.first() else {
        return rows.push(empty_row(locale, cs)).into();
    };
    let peak = first.value(metric);
    let total = report.total.value(metric);
    for (index, (model, &amount)) in models.into_iter().enumerate() {
        let value = amount.value(metric);
        let mut model_label = column![
            row![
                provider_mark(model.provider, 14, cs),
                text(model.id.clone()).size(14)
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(5)
        .width(Fill);
        if value > 0.0 {
            model_label = model_label.push(
                style::surface(Space::new(), provider_color(model.provider, cs), 1.0)
                    .height(2)
                    .width((192.0 * share(value, peak) as f32).max(8.0)),
            );
        }
        let cost = if amount.is_unpriced() {
            ut.unpriced.to_owned()
        } else {
            usd(amount.cost())
        };
        let ratio = if metric == Metric::Cost && amount.is_unpriced() {
            String::new()
        } else {
            percent(share(value, total))
        };
        rows = rows
            .push(
                style::control_with(
                    row![
                        text((index + 1).to_string())
                            .size(12)
                            .width(24)
                            .color(cs.muted),
                        model_label,
                        value_cell(
                            cost,
                            100,
                            if amount.is_unpriced() {
                                cs.muted
                            } else {
                                cs.text
                            }
                        ),
                        value_cell(ratio, 78, cs.muted),
                        value_cell(tokens(amount.processed()), 92, cs.muted),
                    ]
                    .align_y(Center)
                    .width(Fill),
                    ButtonStyle::Plain,
                )
                .size(Size::Lg)
                .padding_x(8.0)
                .width(Fill)
                .on_press(Message::Model(model.clone())),
            )
            .push(divider(0.5));
    }
    rows.into()
}

fn time_breakdown(
    report: &Report,
    providers: &[Provider],
    period: Period,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let ut = locale.usage();
    let provider_width = if providers.len() > 3 { 102 } else { 113 };
    let mut header = row![heading(period.breakdown_label(locale), Fill, cs)];
    for provider in providers {
        header = header.push(end_heading(provider.label(), provider_width, cs));
    }
    header = header
        .push(end_heading(ut.total, 85, cs))
        .push(end_heading(ut.metric_tokens, 80, cs));
    let mut rows = column![header.padding([8, 8]), divider(1.0)].width(Fill);
    let mut active = false;
    for bucket in report
        .buckets
        .iter()
        .rev()
        .filter(|bucket| bucket.total.processed() > 0)
    {
        active = true;
        let mut line = row![
            text(bucket_label(bucket.at, period, false, locale))
                .size(14)
                .width(Fill)
        ];
        for &provider in providers {
            line = line.push(value_cell(
                usd(bucket.providers[provider as usize].cost()),
                provider_width,
                cs.muted,
            ));
        }
        rows = rows
            .push(
                line.push(value_cell(usd(bucket.total.cost()), 85, cs.text))
                    .push(value_cell(tokens(bucket.total.processed()), 80, cs.muted))
                    .padding([8, 8]),
            )
            .push(divider(0.5));
    }
    if !active {
        rows = rows.push(empty_row(locale, cs));
    }
    rows.into()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn model_details(
    model: &Model,
    amount: Totals,
    total: Totals,
    single: &Report,
    metric: Metric,
    period: Period,
    locale: Locale,
    cs: Colors,
) -> Element<'static, Message> {
    let ut = locale.usage();
    let unknown = amount.is_unpriced();
    let label = if unknown {
        model.provider.label().to_owned()
    } else {
        locale.usage_model_cost_share(
            model.provider.label(),
            &percent(share(amount.cost(), total.cost())),
        )
    };
    let header = row![
        column![
            row![
                provider_mark(model.provider, 20, cs),
                text_medium(model.id.clone(), 18)
            ]
            .spacing(8)
            .align_y(Center),
            text(label).size(13).color(cs.muted),
        ]
        .spacing(5)
        .width(Fill),
        dialog::close_button(Some(Message::CloseModel)),
    ];
    let mut stats = vec![
        (
            ut.metric_cost,
            if unknown {
                ut.unpriced.into()
            } else {
                usd(amount.cost())
            },
        ),
        (ut.metric_tokens, tokens(amount.processed())),
    ];
    if !unknown && amount.processed() > amount.unpriced_tokens {
        stats.push((
            ut.per_million_tokens,
            usd(amount.cost() * 1_000_000.0 / (amount.processed() - amount.unpriced_tokens) as f64),
        ));
    }
    let total_input: u64 = amount.tokens[..3].iter().sum();
    if total_input > 0 {
        stats.push((
            ut.cache_hit,
            percent(share(amount.tokens[1] as f64, total_input as f64)),
        ));
    }
    let plot = provider_chart(
        single,
        &[model.provider],
        if unknown { Metric::Tokens } else { metric },
        period,
        locale,
        cs,
    );
    let bars = row![
        (!unknown).then(|| cost_bar(amount, locale, cs)),
        token_bar(amount, locale, cs),
    ]
    .spacing(36)
    .width(Fill);
    let content = column![
        metrics_grid(stats.into_iter(), 4, 24, cs),
        plot,
        bars,
        speed_bar(amount, locale, cs)
    ]
    .spacing(24)
    .width(Fill);
    let footer = (amount.unpriced_tokens > 0).then(|| {
        row![
            text(locale.usage_tokens_no_known_price(&tokens(amount.unpriced_tokens)))
                .size(12)
                .color(cs.muted)
                .width(Fill),
            style::control(ut.set_price, ButtonStyle::Primary)
                .size(Size::Sm)
                .on_press(Message::OpenPrices(Some(model.id.clone()))),
        ]
        .align_y(Center)
    });
    dialog::surface(
        column![
            header,
            container(scroll_area(content)).max_height(495),
            footer,
        ]
        .spacing(18)
        .padding(22)
        .width(Fill),
        768.0,
    )
}

fn heading(label: &str, width: impl Into<Length>, cs: Colors) -> iced::widget::Text<'static> {
    text(label.to_owned()).size(12).color(cs.muted).width(width)
}

fn end_heading(label: &str, width: u32, cs: Colors) -> iced::widget::Text<'static> {
    heading(label, width, cs).align_x(Horizontal::Right)
}

fn value_cell(value: String, width: u32, color: Color) -> iced::widget::Text<'static> {
    text(value)
        .size(14)
        .width(width)
        .align_x(Horizontal::Right)
        .color(color)
}

fn empty_row(locale: Locale, cs: Colors) -> Element<'static, Message> {
    container(
        text(locale.usage().no_activity_in_window)
            .size(14)
            .color(cs.muted),
    )
    .center_x(Fill)
    .padding([24, 0])
    .into()
}

fn big_number(value: String, size: u32) -> iced::widget::Text<'static> {
    text(value).size(size).font(font::weight(
        font::sans(),
        if size >= 24 {
            Weight::Semibold
        } else {
            Weight::Medium
        },
    ))
}

fn share(part: f64, total: f64) -> f64 {
    if total > 0.0 { part / total } else { 0.0 }
}

fn percent(ratio: f64) -> String {
    let value = ratio * 100.0;
    if value > 0.0 && value < 0.1 {
        "<0.1%".into()
    } else {
        format!("{value:.1}%")
    }
}

fn session_label(sessions: u64, locale: Locale) -> String {
    locale.usage_sessions(sessions, &count(sessions))
}

fn format_value(amount: f64, metric: Metric) -> String {
    if metric == Metric::Tokens {
        tokens(amount.round() as u64)
    } else {
        usd(amount)
    }
}

fn usd(value: f64) -> String {
    let cents = (value * 100.0).round() as u64;
    format!("${}.{:02}", count(cents / 100), cents % 100)
}

fn tokens(value: u64) -> String {
    if value < 1_000 {
        return value.to_string();
    }
    let mut scaled = value as f64 / 1_000.0;
    let mut unit = 0;
    while scaled.round() >= 1_000.0 && unit < 3 {
        scaled /= 1_000.0;
        unit += 1;
    }
    let digits = if scaled >= 100.0 {
        0
    } else if scaled >= 10.0 {
        1
    } else {
        2
    };
    let mut amount = format!("{scaled:.digits$}");
    if amount
        .split_once('.')
        .is_some_and(|(_, fraction)| fraction.bytes().all(|byte| byte == b'0'))
    {
        amount.truncate(amount.find('.').expect("decimal separator"));
    }
    format!("{amount}{}", ["K", "M", "B", "T"][unit])
}

fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn bucket_label(at: OffsetDateTime, period: Period, with_date: bool, locale: Locale) -> String {
    match locale {
        Locale::En => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            let day = || {
                format!(
                    "{} {}",
                    MONTHS[usize::from(u8::from(at.month())) - 1],
                    at.day()
                )
            };
            if period != Period::Day {
                return day();
            }
            let hour = match at.hour() % 12 {
                0 => 12,
                value => value,
            };
            let meridiem = if at.hour() < 12 { "AM" } else { "PM" };
            if with_date {
                format!("{}, {hour} {meridiem}", day())
            } else {
                format!("{hour} {meridiem}")
            }
        }
        Locale::ZhCn => {
            let day = || format!("{}月{}日", u8::from(at.month()), at.day());
            if period != Period::Day {
                return day();
            }
            if with_date {
                format!("{} {:02}:00", day(), at.hour())
            } else {
                format!("{:02}:00", at.hour())
            }
        }
    }
}
