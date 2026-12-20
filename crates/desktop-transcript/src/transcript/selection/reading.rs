//! Scope the reading treatment to the paragraph draw. Keep the underlying
//! widget tree, hit testing and link overlays intact when the theme changes.
use super::*;
use ice_iced_text::Treatment;

pub(super) fn wrap(body: Element<'_, Message>, dark: bool) -> Element<'_, Message> {
    let treatment = if dark {
        Treatment::Dark
    } else {
        Treatment::Light
    };
    Element::new(Reading { body, treatment })
}

struct Reading<'a> {
    body: Element<'a, Message>,
    treatment: Treatment,
}

impl Widget<Message, Theme, Renderer> for Reading<'_> {
    fn tag(&self) -> tree::Tag {
        self.body.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.body.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.body.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.body.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.body.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.body.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.body.as_widget_mut().layout(tree, renderer, limits)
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
            .operate(tree, layout, renderer, operation);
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
        self.body.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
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
        self.treatment.draw(|| {
            self.body
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport)
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.body
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        self.body
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}
