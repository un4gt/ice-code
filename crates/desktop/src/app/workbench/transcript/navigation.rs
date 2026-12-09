use std::time::{Duration, Instant};

use ice::orchestration::Thread;
use iced::{
    Color, Element, Event, Fill, Length, Rectangle, Renderer, Size, Task, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse,
        renderer::{self, Renderer as _},
        widget::{Tree, operation::scrollable::AbsoluteOffset, tree},
    },
    border,
    widget::{self, column, container, tooltip},
};
use shadcn_iced::{primitive::Pressable, tokens};

use super::Message;
use crate::app::{i18n, scrolling, style::Colors};

pub(super) const WIDTH: f32 = 30.0;
const HIT_HEIGHT: f32 = 10.0;
const NORMAL_WIDTH: f32 = 5.0;
const HOVERED_WIDTH: f32 = 20.0;
const GROW: Duration = Duration::from_millis(150);

pub(super) fn rail(thread: &Thread, cs: Colors) -> Element<'_, Message> {
    let total = thread.runs.len();
    let rows = column(thread.runs.iter().enumerate().map(|(index, run)| {
        let age = index as f32 / total.saturating_sub(1).max(1) as f32;
        let marker = Element::new(Marker {
            ink: cs.muted,
            opacity: if total == 1 { 0.94 } else { 0.24 + 0.70 * age },
        });
        let control = Pressable::new(marker)
            .focusable(true)
            .ring(|theme, _, focused| {
                focused.then(|| shadcn_iced::primitive::focus::Ring {
                    color: tokens(theme).palette.ring,
                    width: 1.0,
                    radius: border::radius(4.0),
                })
            })
            .style(|_, _| widget::button::Style::default())
            .on_press(Message::Jump(run.message_id.clone()));
        let summary = if run.is_system_delivery() {
            i18n::transcript().delegated_task_completed.to_owned()
        } else if run.prompt.trim().is_empty() {
            run.attachments
                .iter()
                .map(|attachment| attachment.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            run.prompt.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let title = if summary.is_empty() {
            i18n::transcript().user_message.into()
        } else {
            super::super::sidebar::short(&summary, 74)
        };
        tooltip(
            control,
            container(
                widget::text(title)
                    .size(ice_ui::DEFAULT_TEXT_SIZE)
                    .color(cs.text),
            )
            .padding([5, 8])
            .max_width(280)
            .style(ice_ui::tooltip::style),
            tooltip::Position::Right,
        )
        .gap(3.0)
        .into()
    }));
    container(scrolling::vertical(rows, |scroll| {
        scroll.height(Length::Shrink).width(WIDTH)
    }))
    .height(Fill)
    .align_y(iced::Center)
    .width(WIDTH)
    .into()
}

struct Marker {
    ink: Color,
    opacity: f32,
}

#[derive(Default)]
struct MarkerState {
    hovered: bool,
    transition: Option<(f32, Instant)>,
}

impl MarkerState {
    fn width(&self, now: Instant) -> f32 {
        let target = if self.hovered {
            HOVERED_WIDTH
        } else {
            NORMAL_WIDTH
        };
        self.transition.map_or(target, |(from, start)| {
            let progress =
                (now.saturating_duration_since(start).as_secs_f32() / GROW.as_secs_f32()).min(1.0);
            from + (target - from) * (1.0 - (1.0 - progress).powi(3))
        })
    }
}

impl Widget<Message, Theme, Renderer> for Marker {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<MarkerState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(MarkerState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(WIDTH.into(), HIT_HEIGHT.into())
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(WIDTH, HIT_HEIGHT, Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        _: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<MarkerState>();
        let hovered = layout
            .bounds()
            .intersection(viewport)
            .is_some_and(|hit| cursor.is_over(hit));
        let now = Instant::now();
        if hovered != state.hovered {
            let from = state.width(now);
            state.hovered = hovered;
            state.transition = Some((from, now));
            shell.request_redraw();
        }
        if let Some((_, started)) = state.transition {
            if now.duration_since(started) < GROW {
                shell.request_redraw_at(now + Duration::from_millis(16));
            } else {
                state.transition = None;
            }
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<MarkerState>();
        let inset = (bounds.width * 0.3).min(9.0);
        let width = state.width(Instant::now()).min(bounds.width - inset);
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: bounds.x + inset,
                    y: bounds.center_y() - 1.0,
                    width,
                    height: 2.0,
                },
                border: border::rounded(1.0),
                ..renderer::Quad::default()
            },
            self.ink
                .scale_alpha(if state.hovered { 1.0 } else { self.opacity }),
        );
    }
}

pub(in crate::app::workbench) fn transcript_id(thread: &str) -> widget::Id {
    widget::Id::from(format!("transcript/{thread}"))
}

pub(in crate::app::workbench) fn message_id(thread: &str, message: &str) -> widget::Id {
    widget::Id::from(format!("transcript/{thread}/user/{message}"))
}

pub(super) fn jump(thread: &str, message: &str) -> Task<Message> {
    let timeline = transcript_id(thread);
    let target = message_id(thread, message);
    let (thread, message) = (thread.to_owned(), message.to_owned());
    scrolling::locate(timeline, target).map(move |position| Message::Located {
        thread: thread.clone(),
        message: message.clone(),
        position,
    })
}

pub(super) fn scroll_to(thread: &str, y: f32) -> Task<Message> {
    widget::operation::scroll_to(transcript_id(thread), AbsoluteOffset { x: 0.0, y })
}
