use iced::{
    Element, Event, Fill, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Overlay, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree},
    },
    touch,
};

use super::{Event as Suggestion, Message};
use crate::app::motion;

pub(in crate::app::workbench::composer) fn view(
    menu: Element<'_, Message>,
    inset: f32,
    progress: f32,
    open: bool,
) -> Element<'_, Message> {
    Element::new(Anchor {
        menu: motion::popover_reveal(progress, open, menu).into(),
        inset,
    })
}

// The top edge of the composer anchors the menu without participating in its height.
struct Anchor<'a> {
    menu: Element<'a, Message>,
    inset: f32,
}

impl Widget<Message, Theme, Renderer> for Anchor<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Fill, Fill)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.menu)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.menu));
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _: &Tree,
        _: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _: &Renderer,
        _: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        Some(overlay::Element::new(Box::new(Popup {
            menu: self.menu.as_widget_mut(),
            tree: tree.children.first_mut()?,
            anchor: layout.bounds() + translation,
            inset: self.inset,
        })))
    }
}

struct Popup<'a> {
    menu: &'a mut dyn Widget<Message, Theme, Renderer>,
    tree: &'a mut Tree,
    anchor: Rectangle,
    inset: f32,
}

impl Overlay<Message, Theme, Renderer> for Popup<'_> {
    fn layout(&mut self, renderer: &Renderer, viewport: Size) -> layout::Node {
        let width = (self.anchor.width - self.inset * 2.0).clamp(0.0, viewport.width);
        let bottom = self.anchor.y.clamp(0.0, viewport.height);
        // Keep several choices reachable even when there is little room above the draft.
        let max_height = (bottom - self.inset).max(96.0).min(viewport.height);
        let node = self.menu.layout(
            self.tree,
            renderer,
            &layout::Limits::new(Size::new(width, 0.0), Size::new(width, max_height)),
        );
        let x = (self.anchor.x + self.inset).clamp(0.0, viewport.width - width);
        let y = (bottom - node.size().height).max(0.0);
        node.move_to(Point::new(x, y))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.menu.draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &layout.bounds(),
        );
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.menu.operate(self.tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        // The editor owns typing, IME composition and completion shortcuts.
        if matches!(event, Event::Keyboard(_) | Event::InputMethod(_)) {
            return;
        }
        let pressed = match event {
            Event::Mouse(mouse::Event::ButtonPressed(_)) => cursor.position(),
            Event::Touch(touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => None,
        };
        if pressed.is_some_and(|p| !layout.bounds().contains(p)) {
            shell.publish(Message::Suggest(Suggestion::Close));
            return;
        }
        self.menu.update(
            self.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
        if cursor.is_over(layout.bounds()) && matches!(event, Event::Mouse(_) | Event::Touch(_)) {
            shell.capture_event();
        }
    }

    fn overlay<'b>(
        &'b mut self,
        layout: Layout<'b>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.menu
            .overlay(self.tree, layout, renderer, &layout.bounds(), Vector::ZERO)
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.menu
            .mouse_interaction(self.tree, layout, cursor, &layout.bounds(), renderer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::style::Appearance;
    use iced::{
        Font, Pixels,
        advanced::{clipboard, renderer::Headless, widget::Id},
    };
    use std::collections::HashMap;

    #[derive(Default)]
    struct Labels(HashMap<String, Rectangle>);
    impl Operation for Labels {
        fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
            f(self);
        }
        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
            self.0.insert(text.to_owned(), bounds);
        }
    }

    #[tokio::test]
    async fn narrow_skill_rows_reserve_the_badge_and_show_the_nested_description()
    -> Result<(), Box<dyn std::error::Error>> {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(12.0), Some("tiny-skia"))
            .await
            .ok_or("missing renderer")?;
        let mut menu = super::super::Menu {
            token: "$".into(),
            request: uuid::Uuid::new_v4(),
            inventory_key: None,
            choices: Vec::new(),
            at_start: true,
            compact: false,
            fresh_session: false,
            selected: 0,
            notice: None,
        };
        let short = "This skill has a long summary that cannot fit into the remaining row width.";
        let full = "Complete skill description from the provider.";
        menu.extend(serde_json::from_value(serde_json::json!({"skills":[{"name":"git-commit","enabled":true,"path":"skills/git-commit","scope":"user","shortDescription":short,"description":full}]}))?, false);
        let mut anchor = view(
            menu.view(
                iced::widget::Id::from("composer-suggestions"),
                Appearance::Light.colors(),
            ),
            4.,
            1.0,
            true,
        );
        let mut tree = Tree::new(&anchor);
        let size = Size::new(300., 280.);
        let viewport = Rectangle::with_size(size);
        let anchor_node =
            layout::Node::new(Size::new(size.width, 40.)).move_to(Point::new(0., 200.));
        let mut popup = anchor
            .as_widget_mut()
            .overlay(
                &mut tree,
                Layout::new(&anchor_node),
                &renderer,
                &viewport,
                Vector::ZERO,
            )
            .ok_or("missing suggestion popup")?;
        let popup = popup.as_overlay_mut();
        let node = popup.layout(&renderer, size);
        let layout = Layout::new(&node);
        let mut labels = Labels::default();
        popup.operate(layout, &renderer, &mut labels);
        let summary = labels.0.get(short).ok_or("missing description")?;
        let badge = labels
            .0
            .get("Personal Skill")
            .ok_or("missing source badge")?;
        assert!(
            summary.width > 0.
                && summary.x + summary.width <= badge.x
                && badge.x + badge.width <= size.width
        );
        let point = summary.center();
        let mut messages = Vec::new();
        popup.update(
            &Event::Mouse(mouse::Event::CursorMoved { position: point }),
            layout,
            mouse::Cursor::Available(point),
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
        );
        let mut hint = popup
            .overlay(layout, &renderer)
            .ok_or("missing hover tooltip")?;
        let hint = hint.as_overlay_mut();
        let node = hint.layout(&renderer, size);
        // The native tooltip only exposes its label through layout and drawing.
        let mut expected: Element<'_, Message> = iced::widget::text(full).size(12).into();
        let mut tree = Tree::new(&expected);
        let expected = expected.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size).shrink(iced::Padding::new(8.0)),
        );
        let mut leaf = Layout::new(&node);
        while let Some(child) = leaf.children().next() {
            leaf = child;
        }
        assert_eq!(leaf.bounds().size(), expected.size());
        assert!(leaf.bounds().y + leaf.bounds().height < point.y);
        Ok(())
    }
}
