//! A row handles the press in its scrolled coordinate space. The workbench
//! tracks the rest of the gesture in window coordinates, across pane boundaries.
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Id, Operation, Tree, tree},
    },
    border, keyboard,
    widget::{container, row},
    window,
};
use shadcn_iced::icon::lucide;

use super::{Backend, Colors, Message, Surface, Workbench, sidebar, style};

const DRAG_DISTANCE: f32 = 6.0;

pub(super) fn area<'a>(
    content: Element<'a, Message>,
    workbench: &'a Workbench,
    backend: &'a Backend,
    sidebar_width: f32,
    colors: Colors,
) -> Element<'a, Message> {
    Element::new(Area {
        content,
        workbench,
        backend,
        sidebar_width,
        colors,
    })
}

struct Area<'a> {
    content: Element<'a, Message>,
    workbench: &'a Workbench,
    backend: &'a Backend,
    sidebar_width: f32,
    colors: Colors,
}

struct Gesture {
    source: String,
    origin: Point,
    badge: Option<Badge>,
    targets: Option<Targets>,
}

// Shape the title once per drag. Only the drawing offset follows the cursor.
struct Badge {
    element: Element<'static, Message>,
    tree: Tree,
    node: layout::Node,
}

impl Badge {
    fn new(title: &str, cs: Colors, renderer: &Renderer, viewport: &Rectangle) -> Self {
        let label = sidebar::short(title.trim(), 28);
        let mut badge: Element<'_, Message> = container(
            row![
                lucide::MESSAGES_SQUARE.sized(16).color(cs.muted),
                style::ui_text(label)
                    .size(style::TEXT_SIZE)
                    .color(cs.text)
                    .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(8)
            .align_y(iced::Center),
        )
        .padding([8, 12])
        .max_width(288)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(cs.composer_surface.into()),
            border: border::rounded(8).color(cs.composer_border).width(1),
            shadow: style::shadow_alpha(style::ShadowLevel::Subtle, cs.dark, cs.opacity),
            ..Default::default()
        })
        .into();
        let mut badge_tree = Tree::new(&badge);
        let node = badge.as_widget_mut().layout(
            &mut badge_tree,
            renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        Self {
            element: badge,
            tree: badge_tree,
            node,
        }
    }
}

struct Targets {
    main: Option<Rectangle>,
    side: Option<Rectangle>,
    side_id: Option<Id>,
    dirty: bool,
}

impl Operation for Targets {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        let Some(id) = id else { return };
        if id == &Id::from("composer-shell") {
            self.main = Some(bounds);
        } else if self.side_id.as_ref() == Some(id) {
            self.side = Some(bounds);
        }
    }
}

impl Area<'_> {
    fn side_chat(&self) -> Option<&str> {
        match self.workbench.right_panel.active() {
            Some(Surface::SideChat(id)) if self.workbench.right_panel.is_side_chat_visible(id) => {
                Some(id)
            }
            _ => None,
        }
    }

    fn targets(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer) -> Targets {
        let mut targets = Targets {
            main: None,
            side: None,
            dirty: false,
            side_id: self
                .side_chat()
                .map(|id| Id::from(format!("side-chat-{id}-composer-shell"))),
        };
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, &mut targets);
        targets
    }
}

impl Widget<Message, Theme, Renderer> for Area<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Option<Gesture>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(None::<Gesture>)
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
        if let Some(gesture) = tree.state.downcast_mut::<Option<Gesture>>()
            && let Some(targets) = &mut gesture.targets
        {
            targets.dirty = true;
        }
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
        use mouse::{Button, Event as Mouse};
        let state = tree.state.downcast_mut::<Option<Gesture>>();
        let child = &mut tree.children[0];
        let pressed = matches!(event, Event::Mouse(Mouse::ButtonPressed(Button::Left)));
        let released = matches!(event, Event::Mouse(Mouse::ButtonReleased(Button::Left)));
        let cancelled = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) | Event::Window(window::Event::Unfocused)
                | Event::Mouse(Mouse::CursorLeft)
        );
        if pressed {
            *state = None;
            self.workbench.pressed_thread.take();
        }
        if let Some(gesture) = state {
            if (matches!(event, Event::Mouse(Mouse::CursorMoved { .. })) || released)
                && let Some(point) = cursor.position()
                && (gesture.badge.is_some() || gesture.origin.distance(point) >= DRAG_DISTANCE)
            {
                if gesture.badge.is_none()
                    && let Some(thread) = self.backend.workspace.threads.get(&gesture.source)
                {
                    gesture.badge =
                        Some(Badge::new(&thread.title, self.colors, renderer, viewport));
                }
                shell.request_redraw();
            }
            if gesture.badge.is_some()
                && gesture.targets.as_ref().is_none_or(|targets| targets.dirty)
            {
                gesture.targets = Some(self.targets(child, layout, renderer));
            }
            if cancelled || (released && gesture.badge.is_some()) {
                // Reset the original Pressable without activating it, including
                // when the drag returned to the same row or was cancelled.
                self.content.as_widget_mut().update(
                    child,
                    &Event::Mouse(Mouse::ButtonReleased(Button::Left)),
                    layout,
                    mouse::Cursor::Unavailable,
                    renderer,
                    clipboard,
                    shell,
                    viewport,
                );
                if released && let Some(targets) = &gesture.targets {
                    if targets.main.is_some_and(|bounds| cursor.is_over(bounds)) {
                        shell.publish(Message::ThreadDropped {
                            source: gesture.source.clone(),
                            side_chat: None,
                        });
                    } else if targets.side.is_some_and(|bounds| cursor.is_over(bounds))
                        && let Some(id) = self.side_chat()
                    {
                        shell.publish(Message::ThreadDropped {
                            source: gesture.source.clone(),
                            side_chat: Some(id.to_owned()),
                        });
                    }
                }
                *state = None;
                shell.request_redraw();
                shell.capture_event();
                return;
            }
            if released {
                *state = None;
            }
        }
        self.content.as_widget_mut().update(
            child, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        if pressed
            && let Some(source) = self.workbench.pressed_thread.take()
            && let Some(origin) = cursor.position()
            && self.backend.environment().is_some()
        {
            *state = Some(Gesture {
                source,
                origin,
                badge: None,
                targets: None,
            });
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            defaults,
            layout,
            cursor,
            viewport,
        );
        let Some(gesture) = tree.state.downcast_ref::<Option<Gesture>>() else {
            return;
        };
        let Some(point) = cursor.position() else {
            return;
        };
        if point.x < layout.bounds().x + self.sidebar_width {
            return;
        }
        let Some(badge) = gesture.badge.as_ref() else {
            return;
        };
        // The composer can paint in nested layers above the base layer.
        // Put both the drop highlight and the badge above those layers.
        renderer.with_layer(*viewport, |renderer| {
            let cs = self.colors;
            if let Some(targets) = &gesture.targets {
                for bounds in [targets.main, targets.side].into_iter().flatten() {
                    if cursor.is_over(bounds) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds,
                                border: border::rounded(16)
                                    .color(cs.accent.scale_alpha(0.75))
                                    .width(1.0),
                                ..Default::default()
                            },
                            cs.accent.scale_alpha(0.09),
                        );
                    }
                }
            }
            let offset = Vector::new(
                (point.x + 12.0).min(viewport.x + viewport.width - badge.node.size().width),
                (point.y + 12.0).min(viewport.y + viewport.height - badge.node.size().height),
            );
            badge.element.as_widget().draw(
                &badge.tree,
                renderer,
                theme,
                defaults,
                Layout::with_offset(offset, &badge.node),
                mouse::Cursor::Unavailable,
                viewport,
            );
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
        if tree
            .state
            .downcast_ref::<Option<Gesture>>()
            .as_ref()
            .is_some_and(|gesture| gesture.badge.is_some())
        {
            return mouse::Interaction::Grabbing;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
