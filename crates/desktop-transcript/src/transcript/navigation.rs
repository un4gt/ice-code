use std::time::Instant;

use ice::orchestration::Thread;
use ice_ui::Element;
use iced::{
    Color, Event, Fill, Length, Rectangle, Renderer, Size, Task, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse,
        renderer::{self, Renderer as _},
        widget::{Tree, operation::scrollable::AbsoluteOffset, tree},
    },
    border,
    widget::{self, column, container, tooltip},
    window,
};
use shadcn_iced::{primitive::Pressable, tokens};

use super::Message;
use crate::{
    i18n, motion, scrolling,
    style::{self, Colors, Radius, ShadowLevel},
};

pub(super) const WIDTH: f32 = 30.0;
const HIT_HEIGHT: f32 = 10.0;
const NORMAL_WIDTH: f32 = 5.0;
const ACTIVE_WIDTH: f32 = 11.0;
const HOVERED_WIDTH: f32 = 20.0;

pub(super) fn rail<'a>(
    thread: &'a Thread,
    active: Option<&str>,
    cs: Colors,
) -> Element<'a, Message> {
    let runs = thread
        .runs
        .iter()
        .filter_map(|run| Some((run, run.chat_message_id()?)));
    let total = runs.clone().count();
    let rows = column(runs.enumerate().map(|(index, (run, message_id))| {
        let age = index as f32 / total.saturating_sub(1).max(1) as f32;
        let is_active = active == Some(message_id);
        let marker = Element::new(Marker {
            ink: if is_active { cs.accent } else { cs.muted },
            opacity: if is_active {
                0.96
            } else if total == 1 {
                0.94
            } else {
                0.24 + 0.62 * age
            },
            resting_width: if is_active {
                ACTIVE_WIDTH
            } else {
                NORMAL_WIDTH
            },
        });
        let control = ice_ui::blur_pointer_focus(
            Pressable::new(marker)
                .focusable(true)
                .ring(|theme, _, focused| {
                    focused.then(|| shadcn_iced::primitive::focus::Ring {
                        color: tokens(theme).palette.ring,
                        width: 1.0,
                        radius: border::radius(4.0),
                    })
                })
                .style(|_, _| widget::button::Style::default())
                .on_press(Message::Jump(message_id.to_owned())),
        );
        let summary = if run.is_system_delivery() {
            run.steering
                .first()
                .map(|message| ice::prompt_context::readable(&message.text).into_owned())
                .unwrap_or_default()
        } else if run.prompt.trim().is_empty() {
            run.attachments
                .iter()
                .map(|attachment| attachment.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            ice::prompt_context::readable(&run.prompt)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let title = if summary.is_empty() {
            i18n::transcript().user_message.into()
        } else {
            ice_desktop_client::short(&summary, 74)
        };
        tooltip(
            control,
            style::elevated_surface(
                widget::text(title).size(style::text_xs()).color(cs.text),
                cs.elevated,
                cs.border,
                Radius::MD,
                ShadowLevel::Floating,
                cs.dark,
            )
            .padding([6, 10])
            .max_width(280),
            tooltip::Position::Right,
        )
        .gap(4.0)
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
    resting_width: f32,
}

struct MarkerState {
    hovered: bool,
    spring: motion::Spring,
    last_step: Option<Instant>,
}

impl Default for MarkerState {
    fn default() -> Self {
        Self {
            hovered: false,
            spring: motion::Spring::settled(0.0, motion::SpringParams::MICRO),
            last_step: None,
        }
    }
}

impl MarkerState {
    fn advance(&mut self, now: Instant) -> bool {
        if !self.spring.is_active() {
            self.last_step = None;
            return false;
        }
        let dt = self.last_step.map_or(motion::FIRST_FRAME_DT, |previous| {
            now.saturating_duration_since(previous)
                .as_secs_f32()
                .min(motion::MAX_FRAME_DT)
        });
        if dt > 0.0 {
            self.last_step = Some(now);
            self.spring.step(dt);
        } else if self.last_step.is_none() {
            self.last_step = Some(now);
        }
        if !self.spring.is_active() {
            self.last_step = None;
            return false;
        }
        true
    }

    fn progress(&self) -> f32 {
        self.spring.effective(if self.hovered { 1.0 } else { 0.0 })
    }

    fn width(&self, resting_width: f32) -> f32 {
        motion::lerp(resting_width, HOVERED_WIDTH, self.progress()).max(1.0)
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
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<MarkerState>();
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => *now,
            _ => Instant::now(),
        };
        let hovered = layout
            .bounds()
            .intersection(viewport)
            .is_some_and(|hit| cursor.is_over(hit));
        if hovered != state.hovered {
            state.advance(now);
            state.hovered = hovered;
            state.spring.animate_to(if hovered { 1.0 } else { 0.0 });
            state.last_step = state.spring.is_active().then_some(now);
            shell.request_redraw();
            return;
        }
        if matches!(event, Event::Window(window::Event::RedrawRequested(_)))
            && state.spring.is_active()
            && state.advance(now)
        {
            shell.request_redraw();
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
        let width = state.width(self.resting_width).min(bounds.width - inset);
        let alpha = motion::lerp(self.opacity, 1.0, state.progress().clamp(0.0, 1.0));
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
            self.ink.scale_alpha(alpha),
        );
    }
}

pub fn transcript_id(thread: &str) -> widget::Id {
    widget::Id::from(format!("transcript/{thread}"))
}

pub fn message_id(thread: &str, message: &str) -> widget::Id {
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
