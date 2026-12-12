//! Keeps the primary pane in a fixed widget-tree slot across single-pane and split layouts
//! so Iced preserves inner widget state (such as transcript scroll offset and editor cursor)
//! when secondary panes open, close, animate, or expand.

use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::Space,
};
use shadcn_iced::resizable::{Resizable, resizable};

struct SplitSlotTag;

pub(super) enum SplitSlot<'a, Message> {
    FirstOnly(Element<'a, Message>),
    SecondOnly(Element<'a, Message>),
    Split(Resizable<'a, Message>),
}

pub(super) fn first_only<'a, Message: 'a>(
    first: impl Into<Element<'a, Message>>,
) -> SplitSlot<'a, Message> {
    SplitSlot::FirstOnly(first.into())
}

pub(super) fn second_only<'a, Message: 'a>(
    second: impl Into<Element<'a, Message>>,
) -> SplitSlot<'a, Message> {
    SplitSlot::SecondOnly(second.into())
}

pub(super) fn split<'a, Message: 'a>(pane: Resizable<'a, Message>) -> SplitSlot<'a, Message> {
    SplitSlot::Split(pane)
}

impl<'a, Message: 'a> Widget<Message, Theme, Renderer> for SplitSlot<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SplitSlotTag>()
    }

    fn state(&self) -> tree::State {
        match self {
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::state(pane),
            Self::FirstOnly(_) | Self::SecondOnly(_) => {
                let placeholder: Resizable<'_, Message> = resizable(Space::new(), Space::new());
                Widget::<Message, Theme, Renderer>::state(&placeholder)
            }
        }
    }

    fn children(&self) -> Vec<Tree> {
        match self {
            Self::FirstOnly(first) => vec![Tree::new(first), Tree::empty()],
            Self::SecondOnly(second) => vec![Tree::empty(), Tree::new(second)],
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::children(pane),
        }
    }

    fn diff(&self, tree: &mut Tree) {
        if tree.children.len() < 2 {
            tree.children.resize_with(2, Tree::empty);
        }
        match self {
            Self::FirstOnly(first) => {
                tree.children[0].diff(first.as_widget());
                tree.children[1] = Tree::empty();
            }
            Self::SecondOnly(second) => {
                // Keep tree.children[0] untouched so the primary pane retains its scroll/editor state
                // while hidden behind an expanded right panel.
                tree.children[1].diff(second.as_widget());
            }
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::diff(pane, tree),
        }
    }

    fn size(&self) -> Size<Length> {
        match self {
            Self::FirstOnly(first) => first.as_widget().size(),
            Self::SecondOnly(second) => second.as_widget().size(),
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::size(pane),
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        match self {
            Self::FirstOnly(first) => {
                let Some(child) = tree.children.get_mut(0) else {
                    return layout::Node::new(Size::ZERO);
                };
                first.as_widget_mut().layout(child, renderer, limits)
            }
            Self::SecondOnly(second) => {
                let Some(child) = tree.children.get_mut(1) else {
                    return layout::Node::new(Size::ZERO);
                };
                second.as_widget_mut().layout(child, renderer, limits)
            }
            Self::Split(pane) => {
                Widget::<Message, Theme, Renderer>::layout(pane, tree, renderer, limits)
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        match self {
            Self::FirstOnly(first) => {
                if let Some(child) = tree.children.get_mut(0) {
                    first
                        .as_widget_mut()
                        .operate(child, layout, renderer, operation);
                }
            }
            Self::SecondOnly(second) => {
                if let Some(child) = tree.children.get_mut(1) {
                    second
                        .as_widget_mut()
                        .operate(child, layout, renderer, operation);
                }
            }
            Self::Split(pane) => {
                Widget::<Message, Theme, Renderer>::operate(pane, tree, layout, renderer, operation)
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
        match self {
            Self::FirstOnly(first) => {
                if let Some(child) = tree.children.get_mut(0) {
                    first.as_widget_mut().update(
                        child, event, layout, cursor, renderer, clipboard, shell, viewport,
                    );
                }
            }
            Self::SecondOnly(second) => {
                if let Some(child) = tree.children.get_mut(1) {
                    second.as_widget_mut().update(
                        child, event, layout, cursor, renderer, clipboard, shell, viewport,
                    );
                }
            }
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::update(
                pane, tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            ),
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
        match self {
            Self::FirstOnly(first) => {
                if let Some(child) = tree.children.first() {
                    first
                        .as_widget()
                        .draw(child, renderer, theme, style, layout, cursor, viewport);
                }
            }
            Self::SecondOnly(second) => {
                if let Some(child) = tree.children.get(1) {
                    second
                        .as_widget()
                        .draw(child, renderer, theme, style, layout, cursor, viewport);
                }
            }
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::draw(
                pane, tree, renderer, theme, style, layout, cursor, viewport,
            ),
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
        match self {
            Self::FirstOnly(first) => tree.children.first().map_or(mouse::Interaction::None, |c| {
                first
                    .as_widget()
                    .mouse_interaction(c, layout, cursor, viewport, renderer)
            }),
            Self::SecondOnly(second) => {
                tree.children.get(1).map_or(mouse::Interaction::None, |c| {
                    second
                        .as_widget()
                        .mouse_interaction(c, layout, cursor, viewport, renderer)
                })
            }
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::mouse_interaction(
                pane, tree, layout, cursor, viewport, renderer,
            ),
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
        match self {
            Self::FirstOnly(first) => tree.children.get_mut(0).and_then(|child| {
                first
                    .as_widget_mut()
                    .overlay(child, layout, renderer, viewport, translation)
            }),
            Self::SecondOnly(second) => tree.children.get_mut(1).and_then(|child| {
                second
                    .as_widget_mut()
                    .overlay(child, layout, renderer, viewport, translation)
            }),
            Self::Split(pane) => Widget::<Message, Theme, Renderer>::overlay(
                pane,
                tree,
                layout,
                renderer,
                viewport,
                translation,
            ),
        }
    }
}

impl<'a, Message: 'a> From<SplitSlot<'a, Message>> for Element<'a, Message> {
    fn from(slot: SplitSlot<'a, Message>) -> Self {
        Element::new(slot)
    }
}
