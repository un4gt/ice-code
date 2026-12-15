use super::{Action, Card};
use crate::style::{self, ButtonStyle, Colors};
use ice::visualization::Reference;
use ice_ui::Element;
use iced::{
    Fill, Size,
    widget::{Space, column, row, scrollable, text},
};
use shadcn_iced::{
    dialog,
    primitive::{Layer, layer::Animation},
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Event {
    Open(Arc<Card>, Reference),
    Zoom(i8),
    Close,
    Page(Action),
}

pub struct Dialog {
    card: Arc<Card>,
    reference: Reference,
    percent: i16,
}

impl Dialog {
    pub fn open(card: &Card, reference: Reference) -> Self {
        Self {
            card: Card::new(card.source.clone()),
            reference,
            percent: 100,
        }
    }
    pub fn zoom(&mut self, steps: i8) {
        self.percent = if steps == 0 {
            100
        } else {
            (self.percent + 25 * i16::from(steps)).clamp(50, 200)
        };
    }
    pub fn overlay<'a, Parent: Clone + 'a>(
        dialog: Option<&'a Self>,
        base: Element<'a, Parent>,
        viewport: Size,
        cs: Colors,
        map: fn(Event) -> Parent,
    ) -> Element<'a, Parent> {
        let content: Element<'a, Parent> = if let Some(d) = dialog {
            let zoom = |label: String, steps| {
                style::control(label, ButtonStyle::Quiet).on_press(map(Event::Zoom(steps)))
            };
            let toolbar = row![
                text(&d.reference.title).width(Fill).color(cs.text),
                zoom("−".into(), -1),
                zoom(format!("{}%", d.percent), 0),
                zoom("+".into(), 1),
                dialog::close_button(Some(map(Event::Close))),
            ]
            .spacing(6)
            .align_y(iced::Center);
            let page = super::view(&d.card, &d.reference, cs, d.percent as f32 / 100., true)
                .map(move |a| map(Event::Page(a)));
            style::surface(
                column![toolbar, scrollable(page).height(Fill)].spacing(10),
                cs.background,
                10.,
            )
            .width((viewport.width * 0.92).min(1176.))
            .height(viewport.height * 0.92)
            .padding(16)
            .into()
        } else {
            Space::new().into()
        };
        Layer::new(base, content, dialog.is_some())
            .animation(Animation::None)
            .backdrop_with(|_| iced::Color::BLACK.scale_alpha(0.55))
            .on_dismiss(map(Event::Close))
            .into()
    }
}
