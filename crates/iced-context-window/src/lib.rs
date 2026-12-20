//! A compact, controlled context window for Iced. The host supplies localized
//! labels, provider capabilities and the currently reported usage.
mod meter;

use iced::{
    Center, Color, Element, Fill, Font, Shadow, Vector, border,
    time::Duration,
    widget::{Space, button, column, container, row, text},
};
use meter::Meter;
use shadcn_iced::{
    icon::lucide,
    primitive::{Align, Anchored, Side},
    spinner::spinner,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Pin(bool),
    Compact,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub surface: Color,
    pub popup: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub danger: Color,
    pub font: Font,
    pub medium: Font,
}

#[derive(Clone, Copy)]
pub struct Command<'a> {
    pub label: &'a str,
    pub disabled_reason: Option<&'a str>,
}

pub struct ContextWindow<'a> {
    pub title: &'a str,
    pub summary: String,
    pub fraction: Option<f32>,
    pub processed: Option<(&'a str, String)>,
    pub cost: Option<(&'a str, String)>,
    pub note: Option<String>,
    pub command: Option<Command<'a>>,
    pub compacting: bool,
    pub pinned: bool,
    pub style: Style,
}

impl<'a> ContextWindow<'a> {
    pub fn view(self) -> Element<'a, Event> {
        let style = self.style;
        let pinned = self.pinned;
        let fraction = self
            .fraction
            .filter(|f| f.is_finite())
            .map(|f| f.clamp(0., 1.));
        let fill = if fraction.is_some_and(|value| value > 0.9) {
            style.danger
        } else {
            style.muted.scale_alpha(0.72)
        };
        let indicator: Element<'a, Event> = if self.compacting {
            container(spinner().size(16.0)).center(20).into()
        } else if let Some(fraction) = fraction {
            Meter::ring(fraction, style.muted.scale_alpha(0.24), fill)
        } else {
            container(lucide::LAYERS.sized(16)).center(20).into()
        };
        let trigger = button(indicator)
            .padding(4)
            .on_press(Event::Pin(!pinned))
            .style(move |_, status| button::Style {
                background: (pinned || status == button::Status::Hovered)
                    .then(|| style.text.scale_alpha(0.065).into()),
                text_color: style.muted,
                border: border::rounded(7),
                ..Default::default()
            });
        let pair = |label: &'a str, value: String| {
            row![
                text(label).font(style.font).size(12).color(style.muted),
                Space::new().width(Fill),
                text(value).size(12).font(style.medium).color(style.text)
            ]
            .spacing(6)
            .align_y(Center)
        };

        let mut body = column![pair(self.title, self.summary)].spacing(8);
        if let Some(fraction) = fraction {
            body = body.push(Meter::bar(fraction, style.muted.scale_alpha(0.16), fill));
        }
        for (label, value) in [self.processed, self.cost].into_iter().flatten() {
            body = body.push(pair(label, value));
        }
        if let Some(note) = self.note {
            body = body.push(text(note).font(style.font).size(12).color(style.muted));
        }
        if let Some(command) = self.command {
            let enabled = !self.compacting && command.disabled_reason.is_none();
            let action = row![
                lucide::MINIMIZE_2.sized(14),
                text(command.label).size(12).font(style.medium),
            ]
            .align_y(Center)
            .spacing(7);
            let action = button(container(action).center_x(Fill))
                .padding([7, 10])
                .on_press_maybe(enabled.then_some(Event::Compact))
                .style(move |_, status| {
                    let tint = match status {
                        button::Status::Hovered => style.text.scale_alpha(0.06),
                        button::Status::Pressed => style.text.scale_alpha(0.11),
                        _ => style.surface,
                    };
                    button::Style {
                        text_color: if enabled {
                            style.text
                        } else {
                            style.muted.scale_alpha(0.75)
                        },
                        border: border::rounded(7).width(1).color(style.border),
                        background: Some(tint.into()),
                        ..Default::default()
                    }
                });
            body = body.push(action);
            if let Some(reason) = command.disabled_reason {
                body = body.push(text(reason).font(style.font).size(12).color(style.muted));
            }
        }
        let panel = container(body)
            .padding(12)
            .width(268)
            .style(move |_| container::Style {
                text_color: Some(style.text),
                background: Some(style.popup.into()),
                border: border::rounded(11)
                    .color(style.border.scale_alpha(0.8))
                    .width(1),
                shadow: Shadow {
                    color: Color::BLACK.scale_alpha(0.14),
                    offset: Vector::new(0.0, 5.0),
                    blur_radius: 18.0,
                },
                ..Default::default()
            });
        let anchor = Anchored::new(trigger, panel)
            .side(Side::Top)
            .align(Align::End)
            .offset(7.0)
            .collision_padding(10.0);
        if pinned {
            anchor.open(true).on_dismiss(Event::Pin(false)).into()
        } else {
            let delay = Duration::from_millis(150);
            let close = if self.command.is_some() {
                delay
            } else {
                Duration::ZERO
            };
            anchor.hover(delay, close).into()
        }
    }
}
