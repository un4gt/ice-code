use iced::{
    Element, Event, Fill, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Overlay, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree},
    },
    touch,
};

use super::{Event as Suggestion, Message};

pub(in crate::app::workbench::composer) fn view(
    menu: Element<'_, Message>,
    inset: f32,
) -> Element<'_, Message> {
    Element::new(Anchor { menu, inset })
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
