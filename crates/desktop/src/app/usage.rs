use std::collections::BTreeMap;

use iced::{
    Center, Element, Fill, Length, alignment,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    breadcrumb::breadcrumb,
    chart::{self, Curve, Series},
    empty::empty,
    icon::lucide,
    scroll_area::scroll_area,
    table::table,
    toggle::Size,
    toggle_group::toggle_group,
};
use t3coder_core::orchestration::{TokenUsage, Workspace};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::style::{self, ButtonStyle, Colors};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Period {
    #[default]
    Day,
    Week,
    Month,
    Quarter,
}

impl Period {
    fn label(self) -> &'static str {
        match self {
            Self::Day => "Past 24h",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "90 days",
        }
    }

    fn buckets(self) -> (i64, usize) {
        match self {
            Self::Day => (3600, 24),
            Self::Week => (86400, 7),
            Self::Month => (86400, 30),
            Self::Quarter => (86400 * 3, 30),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Message {
    Period(Period),
    TimeBreakdown(bool),
    Close,
}

#[derive(Default)]
pub(super) struct Usage {
    period: Period,
    by_time: bool,
}

impl Usage {
    pub(super) fn update(&mut self, message: Message) -> bool {
        match message {
            Message::Period(period) => self.period = period,
            Message::TimeBreakdown(by_time) => self.by_time = by_time,
            Message::Close => return true,
        }
        false
    }

    pub(super) fn view<'a>(&'a self, workspace: &'a Workspace, cs: Colors) -> Element<'a, Message> {
        let mut periods = toggle_group(&[self.period], Message::Period)
            .size(Size::Sm)
            .spacing(3.0);
        for period in [Period::Day, Period::Week, Period::Month, Period::Quarter] {
            periods = periods.label(period, period.label());
        }
        let header = row![
            breadcrumb()
                .separator(lucide::SLASH)
                .item(text("Usage").size(17))
                .page("Tokens"),
            Space::new().width(Fill),
            periods,
            style::control("Close", ButtonStyle::Quiet).on_press(Message::Close),
        ]
        .spacing(8)
        .align_y(Center);
        let report = Report::new(workspace, self.period);
        let mut body = column![].spacing(24).width(Fill);
        if report.turns == 0 {
            body = body.push(
                empty("No token usage in this period")
                    .icon(lucide::CHART_NO_AXES_COLUMN)
                    .description("Codex reports usage as it processes a turn."),
            );
        } else {
            let label = if self.period == Period::Day {
                "Hourly processed tokens"
            } else {
                "Processed tokens over time"
            };
            let turns = if report.turns == 1 { "turn" } else { "turns" };
            let buckets =
                (0..report.buckets.len()).map(|index| report.bucket_name(index, self.period));
            let values = report.buckets.iter().map(|&tokens| tokens as f32);
            let format_tokens = |tokens: f32| number(tokens.round() as u64);
            let chart = column![
                text(label).size(15),
                chart::area(buckets)
                    .series(Series::new("Processed tokens", values).color(cs.accent))
                    .height(218.0)
                    .curve(Curve::Linear)
                    .fill_opacity(0.16)
                    .category_axis(false)
                    .value_axis(true)
                    .value_ticks(4)
                    .value_tick_formatter(format_tokens)
                    .tooltip_formatter(format_tokens)
                    .legend(false),
                row![
                    text(self.period.label()).size(12).color(cs.muted),
                    Space::new().width(Fill),
                    text("Now").size(12).color(cs.muted)
                ],
            ]
            .spacing(8)
            .width(Fill);
            body = body.push(
                row![
                    column![
                        text(number(report.total.total())).size(38),
                        text(format!("{} Codex {turns}", report.turns))
                            .size(14)
                            .color(cs.muted),
                    ]
                    .spacing(6)
                    .width(188),
                    chart,
                ]
                .spacing(20),
            );
            let cached = report
                .total
                .cached_input_tokens
                .min(report.total.input_tokens);
            body = body.push(
                column![
                    text("Totals").size(17),
                    row![
                        metric("Processed", report.total.total(), cs),
                        metric("Cached input", cached, cs),
                        metric("Uncached input", report.total.input_tokens - cached, cs),
                        metric("Output", report.total.output_tokens, cs),
                    ]
                    .spacing(18),
                ]
                .spacing(12),
            );
            body = body.push(tokens_by_type(report.total, cached, cs));
            let controls = row![
                text("Breakdown").size(17),
                Space::new().width(Fill),
                toggle_group(&[self.by_time], Message::TimeBreakdown)
                    .size(Size::Sm)
                    .spacing(3.0)
                    .label(false, "Model")
                    .label(true, "Time"),
            ]
            .align_y(Center);
            let dimension = if self.by_time { "Period" } else { "Model" };
            let mut entries = table([dimension, "Share", "Tokens"])
                .widths([Fill, Length::Fixed(86.0), Length::Fixed(96.0)])
                .align(1, alignment::Horizontal::Right)
                .align(2, alignment::Horizontal::Right);
            if self.by_time {
                for (index, &tokens) in report
                    .buckets
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, value)| **value > 0)
                {
                    let name = report.bucket_name(index, self.period);
                    entries = entries.row(entry(name, tokens, report.total.total()));
                }
            } else {
                let mut models = report.models.into_iter().collect::<Vec<_>>();
                models.sort_by_key(|(_, tokens)| std::cmp::Reverse(*tokens));
                for (name, tokens) in models {
                    entries = entries.row(entry(name, tokens, report.total.total()));
                }
            }
            body = body.push(column![controls, entries].spacing(9));
        }
        let content = container(container(body).max_width(1030).padding([24, 28])).center_x(Fill);
        column![
            style::surface(header.padding([9, 19]), cs.sidebar, 0.0).width(Fill),
            scroll_area(content).height(Fill),
        ]
        .height(Fill)
        .width(Fill)
        .into()
    }
}

fn metric(label: &str, value: u64, cs: Colors) -> Element<'_, Message> {
    column![
        text(label).size(13).color(cs.muted),
        text(number(value)).size(17)
    ]
    .spacing(5)
    .width(Fill)
    .into()
}

fn tokens_by_type(usage: TokenUsage, cached: u64, cs: Colors) -> Element<'static, Message> {
    let mut bar = row![].spacing(2).width(Fill);
    let mut legend = row![].spacing(16);
    let total = usage.total().max(1);
    for (label, tokens, color) in [
        ("Uncached input", usage.input_tokens - cached, cs.text),
        ("Cached input", cached, cs.muted),
        ("Output", usage.output_tokens, cs.accent),
    ] {
        if tokens > 0 {
            let portion = (u128::from(tokens) * 1000 / u128::from(total)).max(1) as u16;
            bar = bar.push(
                style::surface(Space::new(), color, 3.0)
                    .height(7)
                    .width(Length::FillPortion(portion)),
            );
        }
        legend = legend.push(
            row![
                style::surface(Space::new(), color, 2.0).width(7).height(7),
                text(format!("{label} {}", number(tokens)))
                    .size(13)
                    .color(cs.muted),
            ]
            .spacing(6)
            .align_y(Center),
        );
    }
    column![text("Tokens by type").size(17), bar, legend]
        .spacing(9)
        .max_width(500)
        .into()
}

fn entry(name: String, tokens: u64, total: u64) -> [String; 3] {
    let share = tokens as f64 / total.max(1) as f64 * 100.0;
    [name, format!("{share:.1}%"), number(tokens)]
}

fn number(value: u64) -> String {
    match value {
        0..=999 => value.to_string(),
        1000..=999_999 => format!("{:.1}K", value as f64 / 1000.0),
        _ => format!("{:.2}M", value as f64 / 1_000_000.0),
    }
}

struct Report {
    turns: usize,
    total: TokenUsage,
    buckets: Vec<u64>,
    models: BTreeMap<String, u64>,
    width: i64,
}

impl Report {
    fn new(workspace: &Workspace, period: Period) -> Self {
        let (width, count) = period.buckets();
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let mut report = Self {
            turns: 0,
            total: TokenUsage::default(),
            buckets: vec![0; count],
            models: BTreeMap::new(),
            width,
        };
        for run in workspace.threads.values().flat_map(|thread| &thread.runs) {
            let Some(usage) = run.token_usage else {
                continue;
            };
            let Ok(time) = OffsetDateTime::parse(&run.requested_at, &Rfc3339) else {
                continue;
            };
            let age = now.saturating_sub(time.unix_timestamp());
            if age < 0 || age >= width * count as i64 {
                continue;
            }
            let index = count - 1 - (age / width) as usize;
            report.buckets[index] = report.buckets[index].saturating_add(usage.total());
            report.total.add(usage);
            report.turns += 1;
            let model = report.models.entry(run.model.model.clone()).or_default();
            *model = model.saturating_add(usage.total());
        }
        report
    }

    fn bucket_name(&self, index: usize, period: Period) -> String {
        let age = (self.buckets.len() - 1 - index) as i64 * self.width;
        if age == 0 {
            return "Current period".into();
        }
        let (divisor, unit) = if period == Period::Day {
            (3600, "h")
        } else {
            (86400, "d")
        };
        format!("{}{unit} ago", age / divisor)
    }
}
