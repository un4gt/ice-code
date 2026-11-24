use std::collections::BTreeMap;

use iced::{
    Center, Element, Fill, Length, Point, Rectangle, Renderer, Theme, mouse,
    widget::{Space, canvas, column, container, row, scrollable, text},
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
        let mut header = row![
            text("Usage").size(17),
            text("/").color(cs.muted),
            text("Tokens").size(14).color(cs.muted),
            Space::new().width(Fill),
        ]
        .spacing(8)
        .align_y(Center);
        for period in [Period::Day, Period::Week, Period::Month, Period::Quarter] {
            let variant = if self.period == period {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Quiet
            };
            header = header.push(
                style::control(period.label(), cs, variant).on_press(Message::Period(period)),
            );
        }
        header =
            header.push(style::control("Close", cs, ButtonStyle::Quiet).on_press(Message::Close));
        let report = Report::new(workspace, self.period);
        let mut body = column![].spacing(24).width(Fill);
        if report.turns == 0 {
            body = body
                .push(text("No token usage in this period").size(25))
                .push(
                    text("Codex reports usage as it processes a turn.")
                        .size(14)
                        .color(cs.muted),
                );
        } else {
            let label = if self.period == Period::Day {
                "Hourly processed tokens"
            } else {
                "Processed tokens over time"
            };
            let turns = if report.turns == 1 { "turn" } else { "turns" };
            let chart = column![
                text(label).size(15),
                canvas::Canvas::new(Chart {
                    buckets: report.buckets.clone(),
                    cs
                })
                .height(218)
                .width(Fill),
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
            let variant = |time| {
                if self.by_time == time {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Quiet
                }
            };
            let mut entries = column![
                row![
                    text("Breakdown").size(17),
                    Space::new().width(Fill),
                    style::control("Model", cs, variant(false))
                        .on_press(Message::TimeBreakdown(false)),
                    style::control("Time", cs, variant(true))
                        .on_press(Message::TimeBreakdown(true)),
                ]
                .align_y(Center),
            ]
            .spacing(9);
            if self.by_time {
                for (index, &tokens) in report
                    .buckets
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, value)| **value > 0)
                {
                    let age = (report.buckets.len() - 1 - index) as i64 * report.width;
                    let (divisor, unit) = if self.period == Period::Day {
                        (3600, "h")
                    } else {
                        (86400, "d")
                    };
                    let name = if age == 0 {
                        "Current period".into()
                    } else {
                        format!("{}{unit} ago", age / divisor)
                    };
                    entries = entries.push(entry(name, tokens, report.total.total(), cs));
                }
            } else {
                let mut models = report.models.into_iter().collect::<Vec<_>>();
                models.sort_by_key(|(_, tokens)| std::cmp::Reverse(*tokens));
                for (name, tokens) in models {
                    entries = entries.push(entry(name, tokens, report.total.total(), cs));
                }
            }
            body = body.push(entries);
        }
        let content = container(container(body).max_width(1030).padding([24, 28])).center_x(Fill);
        column![
            style::surface(header.padding([9, 19]), cs.sidebar, None, 0.0).width(Fill),
            scrollable(content).height(Fill),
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
                style::surface(Space::new(), color, None, 3.0)
                    .height(7)
                    .width(Length::FillPortion(portion)),
            );
        }
        legend = legend.push(
            row![
                style::surface(Space::new(), color, None, 2.0)
                    .width(7)
                    .height(7),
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

fn entry(name: String, tokens: u64, total: u64, cs: Colors) -> Element<'static, Message> {
    let share = tokens as f64 / total.max(1) as f64 * 100.0;
    style::surface(
        row![
            text(name).size(14),
            Space::new().width(Fill),
            text(format!("{share:.1}%"))
                .size(13)
                .color(cs.muted)
                .align_x(iced::Right)
                .width(65),
            text(number(tokens)).size(14).align_x(iced::Right).width(80),
        ]
        .padding([9, 12])
        .align_y(Center),
        cs.surface,
        None,
        6.0,
    )
    .width(Fill)
    .into()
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
}

struct Chart {
    buckets: Vec<u64>,
    cs: Colors,
}

impl canvas::Program<Message> for Chart {
    type State = ();

    fn draw(
        &self,
        _: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let bottom = (bounds.height - 10.0).max(12.0);
        let left = 42.0;
        let width = (bounds.width - left - 6.0).max(1.0);
        let high = self.buckets.iter().copied().max().unwrap_or(0).max(3);
        for index in 0..=3 {
            let y = bottom - (bottom - 14.0) * index as f32 / 3.0;
            let line = canvas::Path::line(Point::new(left, y), Point::new(left + width, y));
            frame.stroke(&line, canvas::Stroke::default().with_color(self.cs.line));
            frame.fill_text(canvas::Text {
                content: number(high.saturating_mul(index) / 3),
                position: Point::new(0.0, y - 7.0),
                color: self.cs.muted,
                size: 11.into(),
                ..Default::default()
            });
        }
        let step = width / (self.buckets.len() - 1) as f32;
        let points = self.buckets.iter().enumerate().map(|(index, tokens)| {
            let height = *tokens as f32 / high as f32 * (bottom - 14.0);
            Point::new(left + index as f32 * step, bottom - height)
        });
        let area = canvas::Path::new(|path| {
            path.move_to(Point::new(left, bottom));
            for point in points.clone() {
                path.line_to(point);
            }
            path.line_to(Point::new(left + width, bottom));
            path.close();
        });
        let line = canvas::Path::new(|path| {
            let mut points = points;
            if let Some(first) = points.next() {
                path.move_to(first);
                for point in points {
                    path.line_to(point);
                }
            }
        });
        frame.fill(&area, self.cs.accent.scale_alpha(0.16));
        frame.stroke(
            &line,
            canvas::Stroke::default()
                .with_width(2.0)
                .with_color(self.cs.accent),
        );
        vec![frame.into_geometry()]
    }
}
