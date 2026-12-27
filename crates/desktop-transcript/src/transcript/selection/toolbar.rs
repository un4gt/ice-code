use super::{Element, Message};
use crate::{
    i18n,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};
use iced::{
    Event, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Overlay, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree},
    },
};
use shadcn_iced::{button, icon::lucide};

pub(in crate::transcript) fn button(colors: Colors) -> Element<'static, Message> {
    let button = style::control(i18n::composer().cite, ButtonStyle::Quiet)
        .size(button::Size::Xs)
        .icon(lucide::QUOTE)
        .on_press(Message::UseSelection);
    style::elevated_surface_alpha(
        button,
        colors.elevated,
        colors.border,
        Radius::LG,
        ShadowLevel::Subtle,
        colors.dark,
        colors.opacity,
    )
    .into()
}

pub(super) fn overlay<'a>(
    button: &'a mut Element<'_, Message>,
    tree: &'a mut Tree,
    anchor: Rectangle,
    reverse: bool,
    viewport: Rectangle,
) -> overlay::Element<'a, Message, Theme, Renderer> {
    overlay::Element::new(Box::new(Toolbar {
        content: button.as_widget_mut(),
        tree,
        anchor,
        reverse,
        viewport,
    }))
}

struct Toolbar<'a> {
    content: &'a mut dyn Widget<Message, Theme, Renderer>,
    tree: &'a mut Tree,
    anchor: Rectangle,
    reverse: bool,
    viewport: Rectangle,
}

impl Overlay<Message, Theme, Renderer> for Toolbar<'_> {
    fn layout(&mut self, renderer: &Renderer, _: Size) -> layout::Node {
        let limits = layout::Limits::new(Size::ZERO, self.viewport.size());
        let node = self.content.layout(self.tree, renderer, &limits);
        let size = node.size();
        let left = self.viewport.x;
        let right = left + (self.viewport.width - size.width).max(0.0);
        let top = self.viewport.y;
        let bottom = top + (self.viewport.height - size.height).max(0.0);
        let x = if self.reverse {
            self.anchor.x - size.width
        } else {
            self.anchor.x + self.anchor.width
        };
        let below = self.anchor.y + self.anchor.height + 3.0;
        let above = self.anchor.y - size.height - 3.0;
        let y = if below > bottom || (self.reverse && above >= top) {
            above
        } else {
            below
        };
        node.move_to(Point::new(x.clamp(left, right), y.clamp(top, bottom)))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.content.draw(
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
        self.content.operate(self.tree, layout, renderer, operation);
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
        self.content.update(
            self.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
        if cursor.is_over(layout.bounds())
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::ButtonReleased(_))
            )
        {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .mouse_interaction(self.tree, layout, cursor, &layout.bounds(), renderer)
    }
}
