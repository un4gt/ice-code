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
mod toolbar;
use geometry::{Collect, Geometry, Source};
pub(super) use toolbar::button as cite_button;

pub(super) enum Action<'a> {
    Cite(Arc<ice::prompt_context::Citation>, Element<'a, Message>),
    Comment(ice_desktop_client::CitationSource<'a>),
    Highlight(&'a ice::prompt_context::Citation),
}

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
pub(super) struct Document(
    Rc<RefCell<HashMap<Id, Source>>>,
    Rc<RefCell<HashMap<Id, uuid::Uuid>>>,
);

impl Document {
    pub(super) fn reply_id(&self, thread: &str, id: uuid::Uuid) -> Id {
        let widget = super::navigation::message_id(thread, &id.to_string());
        self.1.borrow_mut().insert(widget.clone(), id);
        widget
    }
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

    #[cfg(test)]
    pub(super) fn area<'a>(
        self,
        thread: &'a str,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        self.with_selection(thread, body, None)
    }

    pub(super) fn with_selection<'a>(
        self,
        thread: &'a str,
        body: Element<'a, Message>,
        action: Option<Action<'a>>,
    ) -> Element<'a, Message> {
        Element::new(Area {
            thread,
            body,
            replies: self.1.take(),
            action,
            sources: self.0.take(),
            geometry: None,
        })
    }
}

struct Area<'a> {
    replies: HashMap<Id, uuid::Uuid>,
    action: Option<Action<'a>>,
    thread: &'a str,
    body: Element<'a, Message>,
    sources: HashMap<Id, Source>,
    geometry: Option<Geometry>,
}

#[derive(Default)]
struct State {
    quoted: bool,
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
        self.quoted = false;
        self.anchor = 0;
        self.end = 0;
        self.dragging = false;
        self.selected.clear();
    }
}

impl Area<'_> {
    fn measure(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer) {
        let mut collect = Collect::new(&self.sources, layout.bounds());
        collect.replies = Some(&self.replies);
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
        let mut children = vec![Tree::new(&self.body)];
        if let Some(Action::Cite(_, button)) = &self.action {
            children.push(Tree::new(button));
        }
        children
    }
    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<State>().thread != self.thread {
            tree.state = self.state();
        }
        if let Some(Action::Cite(_, button)) = &self.action {
            tree.diff_children(&[&self.body, button]);
        } else {
            let state = tree.state.downcast_mut::<State>();
            if state.quoted && self.action.is_none() {
                state.clear();
            }
            tree.diff_children(std::slice::from_ref(&self.body));
        }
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
        if state.dragging || !state.selected.is_empty() || self.action.is_some() {
            self.measure(tree, Layout::new(&node), renderer);
            let state = tree.state.downcast_mut::<State>();
            if !state.dragging
                && let Some(action) = &self.action
            {
                let citation = match action {
                    Action::Cite(citation, _) => citation.as_ref(),
                    Action::Highlight(citation) => *citation,
                    Action::Comment(source) => source.citation,
                };
                if let Some(range) = self.geometry.as_ref().and_then(|g| g.locate(citation)) {
                    let reverse = matches!(action, Action::Cite(..)) && state.anchor > state.end;
                    (state.anchor, state.end) = if reverse {
                        (range.end, range.start)
                    } else {
                        (range.start, range.end)
                    };
                    state.selected.clone_from(&citation.text);
                } else {
                    state.clear();
                }
                // Escape and outside clicks still dismiss a citation after its
                // source row has been unmounted by the virtual list.
                state.quoted = true;
            }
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
        if let (Some(Action::Highlight(citation)), Some(geometry)) = (&self.action, &self.geometry)
            && let Some(range) = geometry.locate(citation)
        {
            let mut first = None;
            geometry.highlights(
                range,
                Rectangle::with_size(layout.bounds().size()),
                renderer.default_font(),
                |bounds| {
                    first.get_or_insert(bounds);
                },
            );
            if let Some(bounds) = first {
                let id = super::navigation::message_id(self.thread, &citation.message);
                operation.container(Some(&id), bounds + (layout.position() - Point::ORIGIN));
            }
        }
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
                if state.quoted {
                    shell.publish(Message::Selection(None));
                }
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
                    if let Some(citation) = self
                        .geometry
                        .as_ref()
                        .and_then(|g| g.citation(self.thread, state.range()))
                    {
                        shell.publish(Message::Selection(Some(Arc::new(citation))));
                        state.quoted = true;
                    }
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
                    && !matches!(self.action, Some(Action::Comment(_)))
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
                if state.quoted {
                    shell.publish(Message::Selection(None));
                }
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
        let (body_tree, rest) = tree.children.split_first_mut()?;
        let body =
            self.body
                .as_widget_mut()
                .overlay(body_tree, layout, renderer, viewport, translation);
        let state = tree.state.downcast_ref::<State>();
        let Some(geometry) = &self.geometry else {
            return body;
        };
        if !matches!(self.action, Some(Action::Cite(..) | Action::Comment(_))) {
            return body;
        };
        // The scrollable supplies its visible viewport and the current scroll
        // translation. Anchor to the same clipped runs that draw the selection.
        let offset = layout.position() - Point::ORIGIN + translation;
        let mut anchor = None;
        geometry.highlights(
            state.range(),
            *viewport - offset,
            renderer.default_font(),
            |rect| {
                if state.anchor <= state.end || anchor.is_none() {
                    anchor = Some(rect + offset);
                }
            },
        );
        if let Some(Action::Comment(source)) = &self.action {
            source.bounds.set(anchor);
            return body;
        }
        let (Some(Action::Cite(_, button)), Some(tree), Some(anchor)) =
            (&mut self.action, rest.first_mut(), anchor)
        else {
            return body;
        };
        let bar = toolbar::overlay(button, tree, anchor, state.anchor > state.end, *viewport);
        Some(match body {
            Some(body) => overlay::Group::with_children(vec![body, bar]).overlay(),
            None => bar,
        })
    }
}

#[cfg(test)]
mod tests;
