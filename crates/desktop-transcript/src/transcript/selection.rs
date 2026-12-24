//! A single selection lives on the transcript so dragging can cross Markdown blocks.
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc, sync::Arc};

use ice_ui::Element;
use iced::{
    Color, Event, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        text::{self, Renderer as _},
        widget::{Id, Operation, Tree, tree},
    },
    keyboard,
    widget::{container, span},
};
use unicode_segmentation::UnicodeSegmentation;

use super::Message;
mod geometry;
use geometry::{Collect, Geometry, Source};

#[cfg(windows)]
mod reading;

pub(super) fn body_text<'a>(
    colors: crate::style::Colors,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    #[cfg(windows)]
    if colors.mist_chat {
        return reading::wrap(body, colors.dark);
    }
    #[cfg(not(windows))]
    let _ = colors;
    body
}

pub(super) struct PromptClip;

#[derive(Clone, Default)]
pub(super) struct Document(Rc<RefCell<HashMap<Id, Source>>>);

impl Document {
    fn mark<'a>(&self, source: Source, body: Element<'a, Message>) -> Element<'a, Message> {
        let id = Id::unique();
        self.0.borrow_mut().insert(id.clone(), source);
        container(body).id(id).into()
    }

    pub(super) fn rich<'a>(
        &self,
        spans: Arc<[text::Span<'static, String>]>,
        size: Pixels,
        line_height: text::LineHeight,
        wrap: text::Wrapping,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        self.mark(
            Source::Rich {
                spans,
                size,
                line_height,
                wrap,
                continuation: false,
            },
            body,
        )
    }

    pub(super) fn fragment<'a>(
        &self,
        spans: Arc<[text::Span<'static, String>]>,
        size: Pixels,
        continuation: bool,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        self.mark(
            Source::Rich {
                spans,
                size,
                line_height: super::prose::LINE_HEIGHT.into(),
                wrap: text::Wrapping::WordOrGlyph,
                continuation,
            },
            body,
        )
    }

    pub(super) fn formula<'a>(
        &self,
        content: Arc<str>,
        continuation: bool,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        self.mark(
            Source::Formula {
                content,
                continuation,
            },
            body,
        )
    }

    pub(super) fn plain<'a>(
        &self,
        value: &str,
        size: f32,
        font: Font,
        color: Option<Color>,
    ) -> Element<'a, Message> {
        let spans: Arc<[_]> = [span(value.to_owned()).font(font)].into();
        let wrap = text::Wrapping::WordOrGlyph;
        let line_height = text::LineHeight::Relative(super::prose::LINE_HEIGHT);
        let body = iced::widget::text(value.to_owned())
            .font(font)
            .size(size)
            .line_height(line_height)
            .wrapping(wrap)
            .color_maybe(color);
        self.rich(spans, Pixels(size), line_height, wrap, body.into())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn code<'a>(
        &self,
        content: &str,
        size: f32,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        self.mark(
            Source::Code {
                content: content.trim_end_matches('\n').into(),
                size,
            },
            body,
        )
    }

    pub(super) fn area<'a>(
        self,
        thread: &'a str,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        Element::new(Area {
            thread,
            body,
            sources: self.0.take(),
            geometry: None,
        })
    }
}

struct Area<'a> {
    thread: &'a str,
    body: Element<'a, Message>,
    sources: HashMap<Id, Source>,
    geometry: Option<Geometry>,
}

#[derive(Default)]
struct State {
    thread: String,
    anchor: usize,
    end: usize,
    dragging: bool,
    click: Option<mouse::Click>,
    // Used to discard a selection if its text changed during a streamed update.
    selected: String,
}

impl State {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.end)..self.anchor.max(self.end)
    }
    fn clear(&mut self) {
        self.anchor = 0;
        self.end = 0;
        self.dragging = false;
        self.selected.clear();
    }
}

impl Area<'_> {
    fn measure(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer) {
        let mut collect = Collect::new(&self.sources, layout.bounds());
        self.body
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut collect);
        self.geometry = Some(collect.geometry);
    }
}

impl Widget<Message, Theme, Renderer> for Area<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            thread: self.thread.to_owned(),
            ..State::default()
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.body)]
    }
    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<State>().thread != self.thread {
            tree.state = self.state();
        }
        tree.children[0].diff(&self.body);
    }
    fn size(&self) -> Size<Length> {
        self.body.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .body
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        self.geometry = None;
        let state = tree.state.downcast_ref::<State>();
        if state.dragging || !state.selected.is_empty() {
            self.measure(tree, Layout::new(&node), renderer);
            let state = tree.state.downcast_mut::<State>();
            if self
                .geometry
                .as_ref()
                .and_then(|g| g.text.get(state.range()))
                != Some(&state.selected)
            {
                state.clear();
            }
        }
        node
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.body
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let pointer_event = matches!(
            event,
            Event::Mouse(
                mouse::Event::ButtonPressed(mouse::Button::Left) | mouse::Event::CursorMoved { .. }
            )
        );
        if pointer_event
            && self.geometry.is_none()
            && cursor.is_over(*viewport)
            && cursor.is_over(layout.bounds())
        {
            self.measure(tree, layout, renderer);
        }
        let state = tree.state.downcast_mut::<State>();
        let local = cursor.land().position_from(layout.position());
        let hit = |nearest| {
            self.geometry
                .as_ref()?
                .hit(local?, nearest, renderer.default_font())
        };
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.clear();
                if cursor.is_over(*viewport)
                    && let Some(byte) = hit(false)
                    && let Some(point) = local
                {
                    let click = mouse::Click::new(point, mouse::Button::Left, state.click);
                    state.click = Some(click);
                    state.anchor = byte;
                    state.end = byte;
                    state.dragging = true;
                    if let Some(g) = &self.geometry {
                        let range = match click.kind() {
                            mouse::click::Kind::Double => g.formula_at(point).or_else(|| {
                                g.text
                                    .split_word_bound_indices()
                                    .find(|(i, word)| *i <= byte && byte < i + word.len())
                                    .map(|(i, s)| i..i + s.len())
                            }),
                            mouse::click::Kind::Triple => Some(
                                g.text[..byte].rfind('\n').map_or(0, |i| i + 1)
                                    ..byte
                                        + g.text[byte..].find('\n').unwrap_or(g.text.len() - byte),
                            ),
                            _ => None,
                        };
                        if let Some(range) = range {
                            state.anchor = range.start;
                            state.end = range.end;
                            state.selected = g.text[range].to_owned();
                        }
                    }
                } else {
                    state.click = None;
                }
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                if let Some(byte) = hit(true)
                    && let Some(g) = &self.geometry
                {
                    state.end = byte;
                    state.selected = g.text.get(state.range()).unwrap_or_default().to_owned();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.dragging => {
                state.dragging = false;
                if !state.selected.is_empty() {
                    // Release the child's pressed span without activating the link under the drag.
                    self.body.as_widget_mut().update(
                        &mut tree.children[0],
                        event,
                        layout,
                        mouse::Cursor::Unavailable,
                        renderer,
                        clipboard,
                        shell,
                        viewport,
                    );
                    shell.capture_event();
                    return;
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if modifiers.command()
                    && matches!(key.as_ref(),keyboard::Key::Character(c) if c.eq_ignore_ascii_case("c"))
                    && !state.selected.is_empty() =>
            {
                shell.publish(Message::Copy(state.selected.clone()));
                shell.capture_event();
                return;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape | keyboard::key::Named::Tab),
                ..
            }) => {
                state.clear();
                state.click = None;
                shell.request_redraw();
            }
            Event::Window(iced::window::Event::Unfocused) => state.dragging = false,
            _ => {}
        }
        self.body.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })) {
            self.geometry = None;
            if state.dragging || !state.selected.is_empty() {
                self.measure(tree, layout, renderer);
            }
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.body.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let range = tree.state.downcast_ref::<State>().range();
        if !range.is_empty()
            && let Some(g) = &self.geometry
        {
            let offset = layout.position() - Point::ORIGIN;
            g.highlights(range, *viewport - offset, renderer.default_font(), |rect| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: rect + offset,
                        ..Default::default()
                    },
                    theme.palette().primary.scale_alpha(0.35),
                );
            });
        }
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let interaction = self.body.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        let on_text = cursor.position_in(layout.bounds()).is_some_and(|point| {
            cursor.is_over(*viewport) && self.geometry.as_ref().is_some_and(|g| g.contains(point))
        });
        if tree.state.downcast_ref::<State>().dragging
            || (on_text && interaction == mouse::Interaction::None)
        {
            mouse::Interaction::Text
        } else {
            interaction
        }
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        self.body.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests;
