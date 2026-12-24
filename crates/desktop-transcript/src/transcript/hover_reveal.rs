use ice_ui::Element;
use iced::{
    Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    alignment::Horizontal,
};
use shadcn_iced::primitive::focus;

/// Keeps `revealed` in layout (so height never jumps and keyboard focus works),
/// but only paints it while hovered, focused within, explicitly pinned, or
/// hosting an open overlay.
pub(super) struct HoverReveal<'a, Message> {
    body: Element<'a, Message>,
    revealed: Element<'a, Message>,
    pinned: Option<Element<'a, Message>>,
    width: Length,
    align: Horizontal,
    spacing: f32,
    footer_spacing: f32,
    always_visible: bool,
}

impl<'a, Message> HoverReveal<'a, Message> {
    pub(super) fn new(
        body: impl Into<Element<'a, Message>>,
        revealed: impl Into<Element<'a, Message>>,
    ) -> Self {
        Self {
            body: body.into(),
            revealed: revealed.into(),
            pinned: None,
            width: Length::Fill,
            align: Horizontal::Left,
            spacing: 0.0,
            footer_spacing: 4.0,
            always_visible: false,
        }
    }

    pub(super) fn pinned(mut self, element: Option<Element<'a, Message>>) -> Self {
        self.pinned = element;
        self
    }

    pub(super) fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    pub(super) fn align(mut self, align: Horizontal) -> Self {
        self.align = align;
        self
    }

    pub(super) fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    pub(super) fn footer_spacing(mut self, spacing: f32) -> Self {
        self.footer_spacing = spacing;
        self
    }

    pub(super) fn always_visible(mut self, always_visible: bool) -> Self {
        self.always_visible = always_visible;
        self
    }
}

#[derive(Default)]
struct State {
    hovered: bool,
    focused: bool,
    revealed_overlay_open: bool,
}

impl State {
    fn visible(&self, always_visible: bool) -> bool {
        always_visible || self.hovered || self.focused || self.revealed_overlay_open
    }
}

fn align_x(align: Horizontal, available: f32, width: f32) -> f32 {
    match align {
        Horizontal::Left => 0.0,
        Horizontal::Center => ((available - width) * 0.5).max(0.0),
        Horizontal::Right => (available - width).max(0.0),
    }
}

impl<Message> Widget<Message, Theme, Renderer> for HoverReveal<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        let mut children = Vec::with_capacity(if self.pinned.is_some() { 3 } else { 2 });
        children.push(Tree::new(&self.body));
        children.push(Tree::new(&self.revealed));
        if let Some(pinned) = &self.pinned {
            children.push(Tree::new(pinned));
        }
        children
    }

    fn diff(&self, tree: &mut Tree) {
        if let Some(pinned) = &self.pinned {
            tree.diff_children(&[&self.body, &self.revealed, pinned]);
        } else {
            tree.diff_children(&[&self.body, &self.revealed]);
        }
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.width(self.width);
        let [body_tree, rest @ ..] = tree.children.as_mut_slice() else {
            return layout::Node::new(Size::ZERO);
        };
        let [revealed_tree, pinned_rest @ ..] = rest else {
            return layout::Node::new(Size::ZERO);
        };

        let mut body_node = self
            .body
            .as_widget_mut()
            .layout(body_tree, renderer, &limits);
        let body_size = body_node.size();

        let footer_y = body_size.height + self.spacing;
        let footer_limits = limits.shrink(Size::new(0.0, footer_y));

        let mut pinned_node =
            self.pinned
                .as_mut()
                .zip(pinned_rest.first_mut())
                .map(|(pinned, pinned_tree)| {
                    pinned
                        .as_widget_mut()
                        .layout(pinned_tree, renderer, &footer_limits)
                });

        let revealed_limits = match &pinned_node {
            Some(node) => {
                footer_limits.shrink(Size::new(node.size().width + self.footer_spacing, 0.0))
            }
            None => footer_limits,
        };
        let mut revealed_node =
            self.revealed
                .as_widget_mut()
                .layout(revealed_tree, renderer, &revealed_limits);
        let revealed_size = revealed_node.size();

        let (footer_width, footer_height) = match &pinned_node {
            Some(node) => (
                revealed_size.width + self.footer_spacing + node.size().width,
                revealed_size.height.max(node.size().height),
            ),
            None => (revealed_size.width, revealed_size.height),
        };

        let intrinsic = Size::new(body_size.width.max(footer_width), footer_y + footer_height);
        let total = limits.resolve(self.width, Length::Shrink, intrinsic);

        body_node.move_to_mut(Point::new(
            align_x(self.align, total.width, body_size.width),
            0.0,
        ));

        let footer_x = align_x(self.align, total.width, footer_width);
        let revealed_y = footer_y + (footer_height - revealed_size.height) * 0.5;
        revealed_node.move_to_mut(Point::new(footer_x, revealed_y));

        let mut nodes = Vec::with_capacity(if pinned_node.is_some() { 3 } else { 2 });
        nodes.push(body_node);
        nodes.push(revealed_node);
        if let Some(mut node) = pinned_node.take() {
            let pinned_x = footer_x + revealed_size.width + self.footer_spacing;
            let pinned_y = footer_y + (footer_height - node.size().height) * 0.5;
            node.move_to_mut(Point::new(pinned_x, pinned_y));
            nodes.push(node);
        }

        layout::Node::with_children(total, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.traverse(&mut |operation| {
            let mut layouts = layout.children();
            let (Some(body_layout), Some(revealed_layout)) = (layouts.next(), layouts.next())
            else {
                return;
            };
            let pinned_layout = layouts.next();
            let [body_tree, rest @ ..] = tree.children.as_mut_slice() else {
                return;
            };
            let [revealed_tree, pinned_rest @ ..] = rest else {
                return;
            };
            self.body
                .as_widget_mut()
                .operate(body_tree, body_layout, renderer, operation);
            self.revealed.as_widget_mut().operate(
                revealed_tree,
                revealed_layout,
                renderer,
                operation,
            );
            if let (Some(pinned), Some(pinned_layout), Some(pinned_tree)) =
                (&mut self.pinned, pinned_layout, pinned_rest.first_mut())
            {
                pinned
                    .as_widget_mut()
                    .operate(pinned_tree, pinned_layout, renderer, operation);
            }
        });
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
        let hovered = layout
            .bounds()
            .intersection(viewport)
            .is_some_and(|hit| cursor.is_over(hit));

        let mut layouts = layout.children();
        let (Some(body_layout), Some(revealed_layout)) = (layouts.next(), layouts.next()) else {
            return;
        };
        let pinned_layout = layouts.next();
        let [body_tree, rest @ ..] = tree.children.as_mut_slice() else {
            return;
        };
        let [revealed_tree, pinned_rest @ ..] = rest else {
            return;
        };

        self.body.as_widget_mut().update(
            body_tree,
            event,
            body_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        self.revealed.as_widget_mut().update(
            revealed_tree,
            event,
            revealed_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if let (Some(pinned), Some(pinned_layout), Some(pinned_tree)) =
            (&mut self.pinned, pinned_layout, pinned_rest.first_mut())
        {
            pinned.as_widget_mut().update(
                pinned_tree,
                event,
                pinned_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        let mut focused = false;
        let mut blurred = false;
        focus::for_each_control(
            &mut self.revealed,
            revealed_tree,
            revealed_layout,
            renderer,
            |_, control| {
                if control.is_visible() {
                    focused = true;
                } else if control.is_focused() {
                    control.blur();
                    blurred = true;
                }
            },
        );
        let state = tree.state.downcast_mut::<State>();
        let was_visible = state.visible(self.always_visible);
        state.hovered = hovered;
        state.focused = focused;
        if blurred || state.visible(self.always_visible) != was_visible {
            shell.request_redraw();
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
        let mut layouts = layout.children();
        let (Some(body_layout), Some(revealed_layout)) = (layouts.next(), layouts.next()) else {
            return mouse::Interaction::None;
        };
        let pinned_layout = layouts.next();
        let Some(body_tree) = tree.children.first() else {
            return mouse::Interaction::None;
        };
        let interaction = self.body.as_widget().mouse_interaction(
            body_tree,
            body_layout,
            cursor,
            viewport,
            renderer,
        );
        if interaction != mouse::Interaction::None {
            return interaction;
        }
        let state = tree.state.downcast_ref::<State>();
        if state.visible(self.always_visible)
            && let Some(revealed_tree) = tree.children.get(1)
        {
            let interaction = self.revealed.as_widget().mouse_interaction(
                revealed_tree,
                revealed_layout,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        }
        if let (Some(pinned), Some(pinned_layout), Some(pinned_tree)) =
            (&self.pinned, pinned_layout, tree.children.get(2))
        {
            return pinned.as_widget().mouse_interaction(
                pinned_tree,
                pinned_layout,
                cursor,
                viewport,
                renderer,
            );
        }
        mouse::Interaction::None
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
        let mut layouts = layout.children();
        let (Some(body_layout), Some(revealed_layout)) = (layouts.next(), layouts.next()) else {
            return;
        };
        let pinned_layout = layouts.next();
        if let Some(body_tree) = tree.children.first() {
            self.body.as_widget().draw(
                body_tree,
                renderer,
                theme,
                style,
                body_layout,
                cursor,
                viewport,
            );
        }
        let state = tree.state.downcast_ref::<State>();
        if state.visible(self.always_visible)
            && let Some(revealed_tree) = tree.children.get(1)
        {
            self.revealed.as_widget().draw(
                revealed_tree,
                renderer,
                theme,
                style,
                revealed_layout,
                cursor,
                viewport,
            );
        }
        if let (Some(pinned), Some(pinned_layout), Some(pinned_tree)) =
            (&self.pinned, pinned_layout, tree.children.get(2))
        {
            pinned.as_widget().draw(
                pinned_tree,
                renderer,
                theme,
                style,
                pinned_layout,
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        let mut layouts = layout.children();
        let (Some(body_layout), Some(revealed_layout)) = (layouts.next(), layouts.next()) else {
            return None;
        };
        let pinned_layout = layouts.next();
        let [body_tree, rest @ ..] = tree.children.as_mut_slice() else {
            return None;
        };
        let [revealed_tree, pinned_rest @ ..] = rest else {
            return None;
        };
        let mut overlays = Vec::new();
        if let Some(element) = self.body.as_widget_mut().overlay(
            body_tree,
            body_layout,
            renderer,
            viewport,
            translation,
        ) {
            overlays.push(element);
        }
        if state.visible(self.always_visible) {
            // A modal menu takes the cursor away from its trigger during redraw.
            // Keep routing its overlay until the menu itself dismisses it.
            let revealed_overlay = self.revealed.as_widget_mut().overlay(
                revealed_tree,
                revealed_layout,
                renderer,
                viewport,
                translation,
            );
            state.revealed_overlay_open = revealed_overlay.is_some();
            overlays.extend(revealed_overlay);
        }
        if let (Some(pinned), Some(pinned_layout), Some(pinned_tree)) =
            (&mut self.pinned, pinned_layout, pinned_rest.first_mut())
            && let Some(element) = pinned.as_widget_mut().overlay(
                pinned_tree,
                pinned_layout,
                renderer,
                viewport,
                translation,
            )
        {
            overlays.push(element);
        }
        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }
}

impl<'a, Message: 'a> From<HoverReveal<'a, Message>> for Element<'a, Message> {
    fn from(value: HoverReveal<'a, Message>) -> Self {
        Element::new(value)
    }
}
