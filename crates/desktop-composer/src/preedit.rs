use ice_ui::Element;
use iced::{
    Event, Font, Length, Padding, Pixels, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, InputMethod, Layout, Renderer as _, Shell, Widget, input_method, layout, mouse,
        renderer,
        text::Wrapping,
        widget::{Operation, Tree, tree},
    },
    widget::{rich_text, span},
    window,
};
use shadcn_iced::tokens;
use std::cell::RefCell;

use super::Message;

#[cfg(test)]
mod tests;

pub(super) fn editor(
    content: Element<'_, Message>,
    font: Font,
    padding: Padding,
) -> Element<'_, Message> {
    Element::new(Editor {
        content,
        font,
        padding,
    })
}

struct Editor<'a> {
    content: Element<'a, Message>,
    font: Font,
    padding: Padding,
}

#[derive(Default)]
struct State {
    preedit: Option<(Rectangle, input_method::Preedit)>,
    label: RefCell<Option<Tree>>,
}

impl Widget<Message, Theme, Renderer> for Editor<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        let mut messages = Vec::new();
        let mut child = Shell::new(&mut messages);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut child,
            viewport,
        );
        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            // Keep the editor's native candidate anchor. Drawing its preedit here avoids
            // iced_winit's opaque window-coloured overlay on top of the composer surface.
            let state = tree.state.downcast_mut::<State>();
            state.preedit = match child.input_method_mut() {
                InputMethod::Enabled {
                    cursor, preedit, ..
                } => preedit
                    .take()
                    .filter(|p| !p.content.is_empty())
                    .map(|p| (*cursor, p)),
                InputMethod::Disabled => None,
            };
            if state.preedit.is_none() {
                *state.label.get_mut() = None;
            }
        }
        shell.merge(child, |message| message);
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let state = tree.state.downcast_ref::<State>();
        let Some((caret, preedit)) = &state.preedit else {
            return;
        };
        let bounds = layout.bounds().shrink(self.padding);
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let palette = tokens(theme).palette;
        let value = preedit.content.as_str();
        let plain = |s| span::<(), Font>(s).underline(true);
        let spans = match preedit.selection.as_ref() {
            Some(r)
                if r.start <= r.end
                    && value.is_char_boundary(r.start)
                    && value.is_char_boundary(r.end) =>
            {
                let selection = if r.is_empty() {
                    "\u{200a}"
                } else {
                    &value[r.clone()]
                };
                vec![
                    plain(&value[..r.start]),
                    plain(selection)
                        .color(palette.card)
                        .background(palette.card_foreground),
                    plain(&value[r.end..]),
                ]
            }
            _ => vec![plain(value)],
        };
        let mut label: Element<'_, Message> = rich_text(spans)
            .font(self.font)
            .size(preedit.text_size.unwrap_or(Pixels(caret.height)))
            .line_height(Pixels(caret.height))
            .wrapping(Wrapping::WordOrGlyph)
            .color(palette.card_foreground)
            .into();
        let mut cached = state.label.borrow_mut();
        let label_tree = cached.get_or_insert_with(|| Tree::new(&label));
        let node = label.as_widget_mut().layout(
            label_tree,
            renderer,
            &layout::Limits::new(Size::ZERO, bounds.size()),
        );
        let x = caret
            .x
            .min(bounds.x + bounds.width - node.size().width)
            .max(bounds.x);
        let node = node.move_to(Point::new(x, caret.y));
        renderer.with_layer(clip, |renderer| {
            // Mask the underlying caret and any committed text after it with the actual field surface.
            renderer.fill_quad(
                renderer::Quad {
                    bounds: node.bounds(),
                    ..Default::default()
                },
                palette.card,
            );
            label.as_widget().draw(
                label_tree,
                renderer,
                theme,
                style,
                Layout::new(&node),
                cursor,
                &clip,
            );
        });
    }
}
