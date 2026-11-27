use std::collections::BTreeSet;

use iced::{
    Center, Color, Element, Fill, Point, Rectangle, Renderer, Size, Theme, border, mouse,
    widget::{Space, Stack, canvas, column, container, row, text},
};
use shadcn_iced::{
    button::Size as ButtonSize,
    font,
    icon::lucide,
    primitive::{Align, Anchored, Side},
    theme::tokens,
    tooltip::tooltip,
};

use super::{
    ButtonStyle, Colors, Message as UsageMessage,
    controls::{divider, provider_mark, text_medium},
    mock::{Environment, Provider},
    style,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Window {
    Session,
    Weekly,
    Opus,
    Monthly,
    Auto,
    Api,
}

impl Window {
    const ALL: [Self; 6] = [
        Self::Session,
        Self::Weekly,
        Self::Opus,
        Self::Monthly,
        Self::Auto,
        Self::Api,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Weekly => "Weekly",
            Self::Opus => "Weekly · Opus",
            Self::Monthly => "Monthly included usage",
            Self::Auto => "Monthly · Auto",
            Self::Api => "Monthly · API",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::app) struct Segment(usize, Window);

#[derive(Clone, Copy, Debug)]
pub(in crate::app) enum Message {
    Open(Segment),
    Close(Segment),
    UseReset(Segment),
}

#[derive(Default)]
pub(super) struct Limits {
    active: Option<Segment>,
    used_credits: BTreeSet<usize>,
}

impl Limits {
    pub(super) fn update(&mut self, message: Message) {
        match message {
            Message::Open(segment) => {
                self.active = (self.active != Some(segment)).then_some(segment);
            }
            Message::Close(segment) => {
                if self.active == Some(segment) {
                    self.close();
                }
            }
            Message::UseReset(segment) => {
                self.used_credits.insert(segment.0);
            }
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn close(&mut self) {
        self.active = None;
    }

    pub(super) fn view(
        &self,
        environments: &BTreeSet<Environment>,
        hidden: &BTreeSet<Provider>,
        width: f32,
        cs: Colors,
    ) -> Element<'static, UsageMessage> {
        // The 42rem pool breakpoint includes the page padding and the card summary.
        let compact = width < 952.0;
        let mut sections = column![].spacing(32).width(Fill);
        let mut count = 0;
        for provider in Provider::ALL
            .into_iter()
            .filter(|provider| !hidden.contains(provider))
        {
            let mut accounts: Vec<_> = ACCOUNTS
                .iter()
                .enumerate()
                .filter(|(_, account)| {
                    account.provider == provider && environments.contains(&account.environment)
                })
                .collect();
            if accounts.is_empty() {
                continue;
            }
            accounts.sort_by_key(|(_, account)| account.readings[0].1.minutes);
            count += 1;
            let mut section = column![
                row![
                    provider_mark(provider, 16, cs),
                    text_medium(provider.label(), 14)
                ]
                .spacing(8)
                .align_y(Center),
            ]
            .spacing(12)
            .width(Fill);
            for window in Window::ALL {
                if let Some(card) = self.card(window, &accounts, provider.color(cs), compact, cs) {
                    section = section.push(card);
                }
            }
            sections = sections.push(section);
        }
        if count == 0 {
            return text("No provider on the selected environments reports subscription limits.")
                .size(14)
                .color(cs.muted)
                .into();
        }
        sections.into()
    }

    fn card(
        &self,
        window: Window,
        accounts: &[(usize, &Account)],
        color: Color,
        compact: bool,
        cs: Colors,
    ) -> Option<Element<'static, UsageMessage>> {
        let readings: Vec<_> = accounts
            .iter()
            .map(|(index, account)| {
                account
                    .readings
                    .iter()
                    .find(|(kind, _)| *kind == window)
                    .map(|(_, reading)| {
                        let used = window == Window::Session && self.used_credits.contains(index);
                        if used {
                            Reading::new(100, 300)
                        } else {
                            *reading
                        }
                    })
            })
            .collect();
        let reported = readings.iter().flatten().count() as u16;
        if reported == 0 {
            return None;
        }
        let left: u16 = readings
            .iter()
            .flatten()
            .map(|reading| u16::from(reading.left))
            .sum();
        let pooled = (left + reported / 2) / reported;
        let next = readings
            .iter()
            .flatten()
            .filter(|reading| reading.left < 100)
            .min_by_key(|reading| reading.minutes);
        let regain = next.map(|reading| (100 - u16::from(reading.left)).div_ceil(reported));
        let indicator = tooltip(
            lucide::GAUGE.sized(15).color(cs.muted),
            "On pace with the window",
        );
        let summary = column![
            text_medium(window.label(), 14),
            row![
                text(format!("{pooled}%"))
                    .size(30)
                    .font(font::weight(font::sans(), iced::font::Weight::Semibold)),
                text("left").size(14).color(cs.muted),
                indicator,
            ]
            .spacing(7)
            .align_y(Center),
            regain.filter(|_| accounts.len() > 1).map(|restores| {
                row![
                    lucide::REFRESH_CW.sized(12).color(cs.muted),
                    text_medium(format!("+{restores}%"), 12),
                ]
                .spacing(4)
                .align_y(Center)
            }),
        ]
        .spacing(4);
        let mut segments = row![].spacing(4).width(Fill);
        let mut legend = column![].spacing(4).width(Fill);
        for (position, (&(index, account), reading)) in accounts.iter().zip(readings).enumerate() {
            if let Some(reading) = reading {
                let (bar, label) = self.segment(
                    Segment(index, window),
                    account,
                    reading,
                    color,
                    compact.then_some(position + 1),
                    cs,
                );
                segments = segments.push(bar);
                legend = legend.push(label);
            } else {
                segments = segments.push(Space::new().width(Fill));
            }
        }
        let pool = column![segments, compact.then_some(legend)]
            .spacing(4)
            .width(Fill);
        let body = row![summary.width(176), pool]
            .spacing(24)
            .align_y(Center)
            .width(Fill);
        Some(
            container(body)
                .width(Fill)
                .padding(16)
                .style(|theme| {
                    container::Style::default().border(
                        border::rounded(8)
                            .color(tokens(theme).palette.border.scale_alpha(0.6))
                            .width(1),
                    )
                })
                .into(),
        )
    }

    fn segment(
        &self,
        segment: Segment,
        account: &Account,
        reading: Reading,
        color: Color,
        compact_index: Option<usize>,
        cs: Colors,
    ) -> (
        Element<'static, UsageMessage>,
        Option<Element<'static, UsageMessage>>,
    ) {
        let Segment(index, window) = segment;
        let credits = if window == Window::Session {
            account
                .credits
                .saturating_sub(u8::from(self.used_credits.contains(&index)))
        } else {
            0
        };
        let countdown = reset_in(reading.minutes);
        let reset = || {
            row![
                text(countdown.clone()).size(10).color(cs.muted),
                (credits > 0).then(|| row![
                    lucide::TICKET.sized(12),
                    text(credits.to_string()).size(10)
                ]
                .spacing(3)
                .align_y(Center)),
            ]
            .spacing(5)
            .align_y(Center)
        };
        let remaining = || text_medium(format!("{}%", reading.left), 12);
        let mut height = 32;
        let label: Element<'static, UsageMessage> = if let Some(position) = compact_index {
            height = 20;
            text_medium(position.to_string(), 10).into()
        } else {
            let next =
                style::surface(reset(), cs.background.scale_alpha(0.85), 4.0).padding([3, 5]);
            row![text_medium(account.name, 12), remaining().width(Fill), next]
                .spacing(6)
                .align_y(Center)
                .width(Fill)
                .into()
        };
        let legend = compact_index.map(|position| {
            let badge = style::surface(
                text_medium(position.to_string(), 10),
                color.scale_alpha(0.35),
                3.0,
            )
            .center(16);
            style::control_with(
                row![
                    badge,
                    text_medium(account.name, 12),
                    remaining(),
                    Space::new().width(Fill),
                    reset()
                ]
                .spacing(6)
                .align_y(Center)
                .width(Fill),
                ButtonStyle::Plain,
            )
            .size(ButtonSize::Xs)
            .padding_x(0.0)
            .width(Fill)
            .on_press(UsageMessage::Limits(Message::Open(segment)))
            .into()
        });
        let pace = pace(window, reading.minutes);
        let visuals = Stack::new()
            .push(
                canvas::Canvas::new(Quota {
                    color,
                    left: reading.left,
                    pace,
                })
                .width(Fill)
                .height(height),
            )
            .push(
                container(label)
                    .padding([0, 8])
                    .center_y(height)
                    .center_x(Fill)
                    .clip(true),
            );
        let trigger = style::control_with(visuals, ButtonStyle::Plain)
            .size(if compact_index.is_some() {
                ButtonSize::Xs
            } else {
                ButtonSize::Default
            })
            .padding_x(0.0)
            .width(Fill)
            .on_press(UsageMessage::Limits(Message::Open(segment)));
        let mut detail = column![
            row![
                provider_mark(account.provider, 17, cs),
                text_medium(account.name, 14)
            ]
            .spacing(8)
            .align_y(Center),
            text(account.provider.label()).size(12).color(cs.muted),
            divider(0.6),
            detail_row("Plan", account.plan.to_owned(), cs),
            detail_row("Signed in", account.environment.label().to_owned(), cs),
            divider(0.6),
            detail_row("Left", format!("{}%", reading.left), cs),
            detail_row("Resets", format!("in {countdown}"), cs),
            detail_row("Even pace", format!("{pace}% left by now"), cs),
        ]
        .spacing(8)
        .width(Fill);
        if credits > 0 && reading.left < 100 {
            detail = detail.push(divider(0.6)).push(
                row![
                    text(format!("{credits} reset credits"))
                        .size(12)
                        .color(cs.muted)
                        .width(Fill),
                    style::control("Use reset", ButtonStyle::Plain)
                        .size(ButtonSize::Xs)
                        .on_press(UsageMessage::Limits(Message::UseReset(segment))),
                ]
                .align_y(Center),
            );
        }
        let panel = container(detail)
            .width(288.0)
            .padding(12)
            .style(shadcn_iced::dialog::panel);
        let bar = Anchored::new(trigger, panel)
            .open(self.active == Some(segment))
            .on_dismiss(UsageMessage::Limits(Message::Close(segment)))
            .side(Side::Bottom)
            .align(Align::Start)
            .offset(5.0)
            .modal(true)
            .animate(false)
            .into();
        (bar, legend)
    }
}

fn detail_row(label: &'static str, value: String, cs: Colors) -> Element<'static, UsageMessage> {
    row![
        text(label).size(12).color(cs.muted).width(72),
        text(value).size(12)
    ]
    .spacing(8)
    .align_y(Center)
    .into()
}

fn pace(window: Window, minutes: u16) -> u8 {
    let duration: u32 = match window {
        Window::Session => 300,
        Window::Weekly | Window::Opus => 10_080,
        Window::Monthly | Window::Auto | Window::Api => 43_200,
    };
    (u32::from(minutes) * 100 / duration).min(100) as u8
}

fn reset_in(minutes: u16) -> String {
    if minutes >= 1_440 {
        format!("{}d {}h", minutes / 1_440, minutes / 60 % 24)
    } else if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

struct Quota {
    color: Color,
    left: u8,
    pace: u8,
}

impl canvas::Program<UsageMessage> for Quota {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let width = bounds.width;
        let height = bounds.height;
        let palette = tokens(theme).palette;
        frame.fill(
            &canvas::Path::rounded_rectangle(
                Point::ORIGIN,
                bounds.size(),
                border::Radius::from(6.0),
            ),
            palette.muted,
        );
        let filled = width * f32::from(self.left) / 100.0;
        if filled > 0.0 {
            frame.fill(
                &canvas::Path::rounded_rectangle(
                    Point::ORIGIN,
                    Size::new(filled, height),
                    border::Radius::from(6.0),
                ),
                self.color.scale_alpha(0.35),
            );
        }
        let stripe_end = width - 2.0;
        if filled < stripe_end {
            let run = height - 4.0;
            let stripes = canvas::Path::new(|path| {
                let mut x = filled - run;
                while x < stripe_end {
                    let start = x.max(filled);
                    let end = (x + run).min(stripe_end);
                    path.move_to(Point::new(start, height - 2.0 - (start - x)));
                    path.line_to(Point::new(end, height - 2.0 - (end - x)));
                    x += 7.0;
                }
            });
            frame.stroke(
                &stripes,
                canvas::Stroke::default()
                    .with_color(self.color.scale_alpha(0.2))
                    .with_width(1.0),
            );
        }
        if width >= 6.0 {
            let marker = (width * f32::from(self.pace) / 100.0).clamp(3.0, width - 3.0);
            frame.fill_rectangle(
                Point::new(marker - 3.0, 0.0),
                Size::new(6.0, height),
                palette.background,
            );
            frame.fill(
                &canvas::Path::rounded_rectangle(
                    Point::new(marker - 1.0, 2.0),
                    Size::new(2.0, height - 4.0),
                    border::Radius::from(1.0),
                ),
                palette.foreground,
            );
        }
        vec![frame.into_geometry()]
    }
}

#[derive(Clone, Copy)]
struct Reading {
    left: u8,
    minutes: u16,
}

impl Reading {
    const fn new(left: u8, minutes: u16) -> Self {
        Self { left, minutes }
    }
}

struct Account {
    provider: Provider,
    environment: Environment,
    name: &'static str,
    plan: &'static str,
    credits: u8,
    readings: &'static [(Window, Reading)],
}

use Environment::{DevServer, Laptop, Local};
use Provider::{Claude, Codex, Cursor};
use Window::{Api, Auto, Monthly, Opus, Session, Weekly};

const ACCOUNTS: &[Account] = &[
    Account {
        provider: Codex,
        environment: Local,
        name: "Personal",
        plan: "Pro",
        credits: 2,
        readings: &[
            (Session, Reading::new(64, 132)),
            (Weekly, Reading::new(73, 5_640)),
        ],
    },
    Account {
        provider: Codex,
        environment: DevServer,
        name: "Team",
        plan: "Business",
        credits: 0,
        readings: &[
            (Session, Reading::new(88, 218)),
            (Weekly, Reading::new(91, 7_200)),
        ],
    },
    Account {
        provider: Codex,
        environment: Laptop,
        name: "Laptop",
        plan: "Plus",
        credits: 0,
        readings: &[
            (Session, Reading::new(42, 61)),
            (Weekly, Reading::new(57, 3_040)),
        ],
    },
    Account {
        provider: Claude,
        environment: Local,
        name: "Personal",
        plan: "Max",
        credits: 1,
        readings: &[
            (Session, Reading::new(82, 182)),
            (Weekly, Reading::new(71, 4_950)),
            (Opus, Reading::new(46, 4_950)),
        ],
    },
    Account {
        provider: Claude,
        environment: DevServer,
        name: "Team",
        plan: "Pro",
        credits: 0,
        readings: &[
            (Session, Reading::new(58, 87)),
            (Weekly, Reading::new(84, 6_220)),
        ],
    },
    Account {
        provider: Cursor,
        environment: Laptop,
        name: "Personal",
        plan: "Pro",
        credits: 0,
        readings: &[
            (Monthly, Reading::new(75, 21_240)),
            (Auto, Reading::new(83, 21_240)),
            (Api, Reading::new(64, 21_240)),
        ],
    },
];
