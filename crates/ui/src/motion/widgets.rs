use std::{f32::consts::TAU, sync::LazyLock};

use iced::{
    Color, Element, Event, Length, Padding, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        svg::{self, Renderer as _},
        widget::{Operation, Tree, tree},
    },
    border,
    time::{Duration, Instant},
    window,
};
use shadcn_iced::animation::{self, Appearance};

use super::{FIRST_FRAME_DT, MAX_FRAME_DT, Spring, SpringParams, is_enabled, lerp};

const HIDE_EPSILON: f32 = 0.001;
const WIDTH_EPSILON: f32 = 0.5;
const COLLAPSE_FADE_THRESHOLD: f32 = 0.30;
const INDICATOR_CADENCE: Duration = Duration::from_millis(33);
const DEFAULT_BREATHING_PERIOD: Duration = Duration::from_millis(1800);

static PULSE_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Clips `content` vertically from `0.0` to its natural height according to `progress`.
///
/// The child is always laid out at full natural height so wrapped text never reflows
/// mid-animation. When `open` is `false`, `operate()`, input events, and overlays skip
/// the closing child so focus, accessibility, and hit-testing update immediately.
pub fn collapse<'a, Message>(
    progress: f32,
    open: bool,
    content: impl Into<Element<'a, Message>>,
) -> Collapse<'a, Message> {
    Collapse {
        content: content.into(),
        progress: progress.clamp(0.0, 1.0),
        open,
        fade: false,
    }
}

pub struct Collapse<'a, Message> {
    content: Element<'a, Message>,
    progress: f32,
    open: bool,
    fade: bool,
}

impl<Message> Collapse<'_, Message> {
    /// Smoothly fades opacity below `0.30` progress to eliminate trailing-frame text clipping flicker.
    pub fn fade(mut self, fade: bool) -> Self {
        self.fade = fade;
        self
    }
}

fn collapsed_layout(
    limits: &layout::Limits,
    width_hint: Length,
    child: layout::Node,
    progress: f32,
) -> layout::Node {
    let child_size = child.size();
    let height = if progress >= 1.0 - HIDE_EPSILON {
        child_size.height
    } else {
        (child_size.height * progress).max(0.0)
    };
    let size = limits.resolve(
        width_hint,
        Length::Fixed(height),
        Size::new(child_size.width, height),
    );
    layout::Node::with_children(size, vec![child])
}

impl<Message> Widget<Message, Theme, Renderer> for Collapse<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(self.content.as_widget().size().width, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let width_hint = self.content.as_widget().size().width;
        if !self.open && self.progress <= HIDE_EPSILON {
            let size = limits.resolve(width_hint, Length::Fixed(0.0), Size::ZERO);
            return layout::Node::new(size);
        }
        let Some(child_tree) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let child_limits = layout::Limits::with_compression(
            Size::new(limits.min().width, 0.0),
            limits.max(),
            Size::new(limits.compression().width, true),
        );
        let child = self
            .content
            .as_widget_mut()
            .layout(child_tree, renderer, &child_limits);
        collapsed_layout(limits, width_hint, child, self.progress)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.open {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        self.content
            .as_widget_mut()
            .operate(child_tree, child_layout, renderer, operation);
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
        viewport: &iced::Rectangle,
    ) {
        if !self.open {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        let bounds = layout.bounds();
        let child_cursor = if self.progress >= 1.0 - HIDE_EPSILON || cursor.is_over(bounds) {
            cursor
        } else {
            cursor.levitate()
        };
        self.content.as_widget_mut().update(
            child_tree,
            event,
            child_layout,
            child_cursor,
            renderer,
            clipboard,
            shell,
            viewport,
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
        viewport: &iced::Rectangle,
    ) {
        if !self.open && self.progress <= HIDE_EPSILON {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return;
        };
        let bounds = layout.bounds();
        let full = self.progress >= 1.0 - HIDE_EPSILON;
        let child_cursor = if self.open && (full || cursor.is_over(bounds)) {
            cursor
        } else {
            cursor.levitate()
        };
        if full {
            self.content.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                viewport,
            );
            return;
        }
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let fade_opacity = if self.fade && self.progress < COLLAPSE_FADE_THRESHOLD {
            (self.progress / COLLAPSE_FADE_THRESHOLD).clamp(0.0, 1.0)
        } else {
            1.0
        };
        renderer.with_layer(clip, |renderer| {
            if fade_opacity < 1.0 {
                animation::draw(
                    &self.content,
                    child_tree,
                    renderer,
                    theme,
                    style,
                    child_layout,
                    child_cursor,
                    &clip,
                    Appearance {
                        opacity: fade_opacity,
                        scale: 1.0,
                        offset: Vector::ZERO,
                    },
                );
            } else {
                self.content.as_widget().draw(
                    child_tree,
                    renderer,
                    theme,
                    style,
                    child_layout,
                    child_cursor,
                    &clip,
                );
            }
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if !self.open {
            return mouse::Interaction::None;
        }
        if self.progress < 1.0 - HIDE_EPSILON && !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return mouse::Interaction::None;
        };
        self.content.as_widget().mouse_interaction(
            child_tree,
            child_layout,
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
        viewport: &iced::Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if !self.open {
            return None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return None;
        };
        self.content.as_widget_mut().overlay(
            child_tree,
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Collapse<'a, Message>> for Element<'a, Message> {
    fn from(widget: Collapse<'a, Message>) -> Self {
        Element::new(widget)
    }
}

/// Applies draw-time translation, scaling around center, and opacity fade without
/// disturbing layout geometry or `operate()` bounds.
pub fn reveal<'a, Message>(
    offset: Vector,
    scale: f32,
    opacity: f32,
    content: impl Into<Element<'a, Message>>,
) -> Reveal<'a, Message> {
    Reveal {
        content: content.into(),
        appearance: Appearance {
            opacity: opacity.clamp(0.0, 1.0),
            scale: scale.max(0.01),
            offset,
        },
        interactive: true,
    }
}

pub struct Reveal<'a, Message> {
    content: Element<'a, Message>,
    appearance: Appearance,
    interactive: bool,
}

impl<Message> Reveal<'_, Message> {
    /// Disables input events, focus/accessibility traversal, and overlays (e.g. while exiting).
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Reveal<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let Some(child_tree) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let child = self
            .content
            .as_widget_mut()
            .layout(child_tree, renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.interactive {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        self.content
            .as_widget_mut()
            .operate(child_tree, child_layout, renderer, operation);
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
        viewport: &iced::Rectangle,
    ) {
        if !self.interactive {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        self.content.as_widget_mut().update(
            child_tree,
            event,
            child_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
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
        viewport: &iced::Rectangle,
    ) {
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return;
        };
        let child_cursor = if self.interactive {
            cursor
        } else {
            cursor.levitate()
        };
        if self.appearance.is_identity() {
            self.content.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                viewport,
            );
            return;
        }
        animation::draw(
            &self.content,
            child_tree,
            renderer,
            theme,
            style,
            child_layout,
            child_cursor,
            viewport,
            self.appearance,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if !self.interactive {
            return mouse::Interaction::None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return mouse::Interaction::None;
        };
        self.content.as_widget().mouse_interaction(
            child_tree,
            child_layout,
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
        viewport: &iced::Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if !self.interactive {
            return None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return None;
        };
        self.content.as_widget_mut().overlay(
            child_tree,
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Reveal<'a, Message>> for Element<'a, Message> {
    fn from(widget: Reveal<'a, Message>) -> Self {
        Element::new(widget)
    }
}

/// Gives `content` an animated outer `visible_width` while laying it out at
/// `visible_width.max(layout_width)` and clipping overflow, avoiding text squishing
/// while side panels expand or collapse.
pub fn clipped_width<'a, Message>(
    visible_width: f32,
    layout_width: f32,
    content: impl Into<Element<'a, Message>>,
) -> ClippedWidth<'a, Message> {
    ClippedWidth {
        content: content.into(),
        visible_width: visible_width.max(0.0),
        layout_width: layout_width.max(0.0),
        height: Length::Fill,
        interactive: true,
    }
}

pub struct ClippedWidth<'a, Message> {
    content: Element<'a, Message>,
    visible_width: f32,
    layout_width: f32,
    height: Length,
    interactive: bool,
}

impl<Message> ClippedWidth<'_, Message> {
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }
}

impl<Message> Widget<Message, Theme, Renderer> for ClippedWidth<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.visible_width), self.height)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        if !self.interactive && self.visible_width <= WIDTH_EPSILON {
            let size = limits.resolve(Length::Fixed(0.0), self.height, Size::ZERO);
            return layout::Node::new(size);
        }
        let Some(child_tree) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let inner_width = self.visible_width.max(self.layout_width);
        let child_limits = layout::Limits::with_compression(
            Size::new(inner_width, limits.min().height),
            Size::new(inner_width, limits.max().height),
            Size::new(false, limits.compression().height),
        )
        .height(self.height);
        let child = self
            .content
            .as_widget_mut()
            .layout(child_tree, renderer, &child_limits);
        let size = limits.resolve(
            Length::Fixed(self.visible_width),
            self.height,
            Size::new(self.visible_width, child.size().height),
        );
        layout::Node::with_children(size, vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.interactive {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        self.content
            .as_widget_mut()
            .operate(child_tree, child_layout, renderer, operation);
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
        viewport: &iced::Rectangle,
    ) {
        if !self.interactive {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        let child_cursor = if cursor.is_over(layout.bounds()) {
            cursor
        } else {
            cursor.levitate()
        };
        self.content.as_widget_mut().update(
            child_tree,
            event,
            child_layout,
            child_cursor,
            renderer,
            clipboard,
            shell,
            viewport,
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
        viewport: &iced::Rectangle,
    ) {
        if self.visible_width <= WIDTH_EPSILON {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return;
        };
        let bounds = layout.bounds();
        let child_cursor = if self.interactive && cursor.is_over(bounds) {
            cursor
        } else {
            cursor.levitate()
        };
        if self.visible_width + WIDTH_EPSILON >= self.layout_width
            && child_layout.bounds().width <= bounds.width + WIDTH_EPSILON
        {
            self.content.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                viewport,
            );
            return;
        }
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        renderer.with_layer(clip, |renderer| {
            self.content.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                &clip,
            );
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if !self.interactive || !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return mouse::Interaction::None;
        };
        self.content.as_widget().mouse_interaction(
            child_tree,
            child_layout,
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
        viewport: &iced::Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if !self.interactive {
            return None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return None;
        };
        self.content.as_widget_mut().overlay(
            child_tree,
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<ClippedWidth<'a, Message>> for Element<'a, Message> {
    fn from(widget: ClippedWidth<'a, Message>) -> Self {
        Element::new(widget)
    }
}

/// Computes the exact modal opacity used by [`modal_reveal`] so explicit `Colors`
/// surfaces and `theme.faded` widgets attenuate along the exact same curve.
pub fn modal_opacity(progress: f32, open: bool) -> f32 {
    let p = progress.clamp(0.0, 1.0);
    if open {
        if p >= 0.995 { 1.0 } else { lerp(0.65, 1.0, p) }
    } else {
        p
    }
}

/// Computes the exact popover opacity used by [`popover_reveal`] so explicit `Colors`
/// surfaces and `theme.faded` widgets attenuate along the exact same curve.
pub fn popover_opacity(progress: f32, open: bool) -> f32 {
    let p = progress.clamp(0.0, 1.0);
    if open {
        if p >= 0.995 { 1.0 } else { lerp(0.50, 1.0, p) }
    } else {
        p
    }
}

/// Restrained modal dialog reveal:
/// - Enter: `4px` micro-rise + crisp fade from `0.65 -> 1.0` with `1.0` scale (zero text blur/ghosting).
/// - Exit: pure fast fade-out with zero vertical drop.
pub fn modal_reveal<'a, Message>(
    progress: f32,
    open: bool,
    content: impl Into<Element<'a, Message>>,
) -> Reveal<'a, Message> {
    let p = progress.clamp(0.0, 1.0);
    let offset = if open && p < 0.995 {
        Vector::new(0.0, (1.0 - p) * 4.0)
    } else {
        Vector::ZERO
    };
    let opacity = modal_opacity(p, open);
    reveal(offset, 1.0, opacity, content).interactive(open)
}

/// Restrained popover/floating-panel reveal:
/// - Enter: `3px` micro-rise + crisp fade from `0.50 -> 1.0` with `1.0` scale.
/// - Exit: pure fast fade-out.
pub fn popover_reveal<'a, Message>(
    progress: f32,
    open: bool,
    content: impl Into<Element<'a, Message>>,
) -> Reveal<'a, Message> {
    let p = progress.clamp(0.0, 1.0);
    let offset = if open && p < 0.995 {
        Vector::new(0.0, (1.0 - p) * 3.0)
    } else {
        Vector::ZERO
    };
    let opacity = popover_opacity(p, open);
    reveal(offset, 1.0, opacity, content).interactive(open)
}

/// Zero-overhead wrapper that disables input, focus/a11y traversal, and overlays when `!interactive`.
pub fn inert<'a, Message>(
    interactive: bool,
    content: impl Into<Element<'a, Message>>,
) -> Inert<'a, Message> {
    Inert {
        content: content.into(),
        interactive,
    }
}

pub struct Inert<'a, Message> {
    content: Element<'a, Message>,
    interactive: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for Inert<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let Some(child_tree) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let child = self
            .content
            .as_widget_mut()
            .layout(child_tree, renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.interactive {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        self.content
            .as_widget_mut()
            .operate(child_tree, child_layout, renderer, operation);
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
        if !self.interactive {
            return;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return;
        };
        self.content.as_widget_mut().update(
            child_tree,
            event,
            child_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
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
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return;
        };
        let child_cursor = if self.interactive {
            cursor
        } else {
            cursor.levitate()
        };
        self.content.as_widget().draw(
            child_tree,
            renderer,
            theme,
            style,
            child_layout,
            child_cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if !self.interactive {
            return mouse::Interaction::None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first(), layout.children().next())
        else {
            return mouse::Interaction::None;
        };
        self.content.as_widget().mouse_interaction(
            child_tree,
            child_layout,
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
        if !self.interactive {
            return None;
        }
        let (Some(child_tree), Some(child_layout)) =
            (tree.children.first_mut(), layout.children().next())
        else {
            return None;
        };
        self.content.as_widget_mut().overlay(
            child_tree,
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Inert<'a, Message>> for Element<'a, Message> {
    fn from(widget: Inert<'a, Message>) -> Self {
        Element::new(widget)
    }
}

fn request_indicator_redraw<Message>(
    event: &Event,
    layout: Layout<'_>,
    viewport: &Rectangle,
    shell: &mut Shell<'_, Message>,
) {
    if is_enabled()
        && let Event::Window(window::Event::RedrawRequested(now)) = event
        && viewport.intersects(&layout.bounds())
    {
        shell.request_redraw_at(*now + INDICATOR_CADENCE);
    }
}

/// Widget-local restrained breathing status dot (1.8s sine wave `0.36..=1.0` alpha).
///
/// Self-drives via `RedrawRequested` at 30fps only while intersecting the viewport and
/// when motion is enabled, avoiding full-application `view()` rebuilds.
pub fn breathing_dot(color: Color, size: f32) -> BreathingDot {
    BreathingDot {
        color,
        size: size.max(2.0),
        min_alpha: 0.36,
        max_alpha: 1.0,
        period: DEFAULT_BREATHING_PERIOD,
        halo: false,
    }
}

pub struct BreathingDot {
    color: Color,
    size: f32,
    min_alpha: f32,
    max_alpha: f32,
    period: Duration,
    halo: bool,
}

impl BreathingDot {
    pub fn halo(mut self, halo: bool) -> Self {
        self.halo = halo;
        self
    }

    fn alpha_now(&self) -> f32 {
        if !is_enabled() {
            return self.max_alpha * 0.9;
        }
        let period_secs = self.period.as_secs_f32().max(0.1);
        let phase = (PULSE_EPOCH.elapsed().as_secs_f32() % period_secs) / period_secs;
        let wave = 0.5 - 0.5 * (phase * TAU).cos();
        lerp(self.min_alpha, self.max_alpha, wave)
    }
}

impl<Message> Widget<Message, Theme, Renderer> for BreathingDot {
    fn size(&self) -> Size<Length> {
        let extent = if self.halo {
            self.size + 4.0
        } else {
            self.size
        };
        Size::new(Length::Fixed(extent), Length::Fixed(extent))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let extent = if self.halo {
            self.size + 4.0
        } else {
            self.size
        };
        layout::Node::new(limits.resolve(extent, extent, Size::new(extent, extent)))
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        request_indicator_redraw(event, layout, viewport, shell);
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let alpha = self.alpha_now();
        let center = bounds.center();
        if self.halo {
            let halo_size = self.size + 4.0;
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: center.x - halo_size * 0.5,
                        y: center.y - halo_size * 0.5,
                        width: halo_size,
                        height: halo_size,
                    },
                    border: border::rounded(halo_size * 0.5),
                    ..renderer::Quad::default()
                },
                self.color.scale_alpha(alpha * 0.24),
            );
        }
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: center.x - self.size * 0.5,
                    y: center.y - self.size * 0.5,
                    width: self.size,
                    height: self.size,
                },
                border: border::rounded(self.size * 0.5),
                ..renderer::Quad::default()
            },
            self.color.scale_alpha(alpha),
        );
    }
}

impl<'a, Message: 'a> From<BreathingDot> for Element<'a, Message> {
    fn from(widget: BreathingDot) -> Self {
        Element::new(widget)
    }
}

/// A small antialiased loading arc, even on windows without canvas MSAA.
pub fn spinner<'a, Message: 'a>(size: f32, color: Color) -> Element<'a, Message> {
    Element::new(Indicator {
        size,
        icon: IndicatorIcon::Spinner(color),
    })
}

pub fn working_mark<'a, Message: 'a>(size: f32, dark: bool, opacity: f32) -> Element<'a, Message> {
    Element::new(Indicator {
        size,
        icon: IndicatorIcon::PageTurn { dark, opacity },
    })
}

enum IndicatorIcon {
    Spinner(Color),
    PageTurn { dark: bool, opacity: f32 },
}

struct Indicator {
    size: f32,
    icon: IndicatorIcon,
}

impl Indicator {
    fn spinner_frame() -> svg::Handle {
        // Rotate the vector before rasterization. Rotating the resulting 13px
        // texture instead would resample the thin stroke as the angle changes.
        const FRAMES: usize = 30;
        static ARCS: LazyLock<[svg::Handle; FRAMES]> = LazyLock::new(|| {
            std::array::from_fn(|index| {
                let angle = index * 360 / FRAMES;
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16">
                        <circle cx="8" cy="8" r="6" fill="none" stroke="white" stroke-width="2"
                            stroke-linecap="round" stroke-dasharray="30.16 38" transform="rotate({angle} 8 8)"/>
                    </svg>"#
                );
                svg::Handle::from_memory(svg.into_bytes())
            })
        });
        let index = if is_enabled() {
            PULSE_EPOCH.elapsed().subsec_millis() as usize * FRAMES / 1000
        } else {
            0
        };
        ARCS[index].clone()
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Indicator {
    fn size(&self) -> Size<Length> {
        Size::new(self.size.into(), self.size.into())
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.size, self.size, Size::ZERO))
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        request_indicator_redraw(event, layout, viewport, shell);
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let icon = match self.icon {
            IndicatorIcon::Spinner(color) => svg::Svg::new(Self::spinner_frame())
                .color(Color { a: 1.0, ..color })
                .opacity(color.a),
            IndicatorIcon::PageTurn { dark, opacity } => {
                let elapsed = if is_enabled() {
                    PULSE_EPOCH.elapsed()
                } else {
                    Duration::ZERO
                };
                svg::Svg::new(super::page_turn::frame(elapsed, dark)).opacity(opacity)
            }
        };
        renderer.draw_svg(icon, bounds, clip);
    }
}

/// Horizontal tab strip with a widget-local spring-animated active indicator.
///
/// Tracks the exact bounds of variable-width tab items and smoothly slides the indicator
/// (either a crisp bottom accent bar or a full-height rounded pill behind the active tab)
/// via `RedrawRequested` without rebuilding the application view tree.
pub fn tab_indicator<'a, Message>(
    tabs: Vec<Element<'a, Message>>,
    active: Option<usize>,
    indicator_color: Color,
) -> TabIndicator<'a, Message> {
    TabIndicator {
        tabs,
        active,
        indicator_color,
        spacing: 4.0,
        padding: Padding::ZERO,
        thickness: 2.0,
        radius: 1.0,
        inset: 4.0,
        pill: false,
        width: Length::Shrink,
    }
}

pub struct TabIndicator<'a, Message> {
    tabs: Vec<Element<'a, Message>>,
    active: Option<usize>,
    indicator_color: Color,
    spacing: f32,
    padding: Padding,
    thickness: f32,
    radius: f32,
    inset: f32,
    pill: bool,
    width: Length,
}

impl<Message> TabIndicator<'_, Message> {
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing.max(0.0);
        self
    }

    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius.max(0.0);
        self
    }

    /// Renders a rounded sliding pill behind the active tab instead of a bottom bar.
    pub fn pill(mut self, pill: bool) -> Self {
        self.pill = pill;
        self
    }
}

struct TabIndicatorState {
    x: Spring,
    width: Spring,
    initialized: bool,
    last_active: Option<usize>,
    last_step: Option<Instant>,
}

impl Default for TabIndicatorState {
    fn default() -> Self {
        Self {
            x: Spring::settled(0.0, SpringParams::MICRO),
            width: Spring::settled(0.0, SpringParams::MICRO),
            initialized: false,
            last_active: None,
            last_step: None,
        }
    }
}

impl TabIndicatorState {
    fn is_active(&self) -> bool {
        self.x.is_active() || self.width.is_active()
    }

    fn sync_target(&mut self, active: Option<usize>, target: Option<(f32, f32)>) {
        let Some((target_x, target_w)) = target else {
            self.initialized = false;
            self.last_active = None;
            self.last_step = None;
            self.x.snap_to(0.0);
            self.width.snap_to(0.0);
            return;
        };

        let switched = self.initialized && self.last_active != active;
        if !self.initialized || !is_enabled() {
            self.x.snap_to(target_x);
            self.width.snap_to(target_w);
            self.initialized = true;
            self.last_active = active;
            self.last_step = None;
            return;
        }

        if switched || self.is_active() {
            let was_active = self.is_active();
            self.x.animate_to(target_x);
            self.width.animate_to(target_w);
            if !was_active && self.is_active() {
                self.x.step(FIRST_FRAME_DT);
                self.width.step(FIRST_FRAME_DT);
                self.last_step = self.is_active().then(Instant::now);
            }
        } else {
            self.x.snap_to(target_x);
            self.width.snap_to(target_w);
        }
        self.last_active = active;
    }

    fn advance(&mut self, now: Instant) -> bool {
        if !self.is_active() {
            self.last_step = None;
            return false;
        }
        let dt = self.last_step.map_or(FIRST_FRAME_DT, |previous| {
            now.saturating_duration_since(previous)
                .as_secs_f32()
                .min(MAX_FRAME_DT)
        });
        if dt > 0.0 {
            self.last_step = Some(now);
            self.x.step(dt);
            self.width.step(dt);
        } else if self.last_step.is_none() {
            self.last_step = Some(now);
        }
        if !self.is_active() {
            self.last_step = None;
            return false;
        }
        true
    }
}

impl<Message> Widget<Message, Theme, Renderer> for TabIndicator<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TabIndicatorState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(TabIndicatorState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        self.tabs.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.tabs);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let padding = self.padding;
        let inner_max = Size::new(
            (limits.max().width - padding.x()).max(0.0),
            (limits.max().height - padding.y()).max(0.0),
        );
        let child_limits = layout::Limits::new(Size::ZERO, inner_max);

        let mut nodes = Vec::with_capacity(self.tabs.len());
        let mut cursor_x = padding.left;
        let mut max_height: f32 = 0.0;

        for (index, (tab, child_tree)) in self.tabs.iter_mut().zip(&mut tree.children).enumerate() {
            if index > 0 {
                cursor_x += self.spacing;
            }
            let node = tab
                .as_widget_mut()
                .layout(child_tree, renderer, &child_limits);
            let child_size = node.size();
            max_height = max_height.max(child_size.height);
            nodes.push(node.move_to(Point::new(cursor_x, padding.top)));
            cursor_x += child_size.width;
        }

        // Vertically center each tab inside the row's content height.
        for node in &mut nodes {
            let offset_y = (max_height - node.size().height).max(0.0) * 0.5;
            if offset_y > 0.0 {
                let bounds = node.bounds();
                node.move_to_mut(Point::new(bounds.x, padding.top + offset_y));
            }
        }

        let target = self.active.and_then(|idx| {
            nodes
                .get(idx)
                .map(|node| (node.bounds().x, node.bounds().width))
        });
        tree.state
            .downcast_mut::<TabIndicatorState>()
            .sync_target(self.active, target);

        let content_width = cursor_x + padding.right;
        let content_height = max_height + padding.y();
        let size = limits.resolve(
            self.width,
            Length::Shrink,
            Size::new(content_width, content_height),
        );
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((tab, child_tree), child_layout) in self
            .tabs
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            tab.as_widget_mut()
                .operate(child_tree, child_layout, renderer, operation);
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
        let origin_x = layout.bounds().x;
        let target = self.active.and_then(|idx| {
            layout
                .children()
                .nth(idx)
                .map(|child| (child.bounds().x - origin_x, child.bounds().width))
        });
        let state = tree.state.downcast_mut::<TabIndicatorState>();
        state.sync_target(self.active, target);

        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && state.is_active()
            && state.advance(*now)
        {
            shell.request_redraw();
        }

        for ((tab, child_tree), child_layout) in self
            .tabs
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            tab.as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<TabIndicatorState>();
        let indicator_rect = if let Some(idx) = self.active
            && let Some(active_layout) = layout.children().nth(idx)
        {
            let active_bounds = active_layout.bounds();
            let rel_x = state.x.effective(active_bounds.x - bounds.x);
            let w = state.width.effective(active_bounds.width).max(0.0);
            if self.pill {
                Some(Rectangle {
                    x: bounds.x + rel_x,
                    y: active_bounds.y,
                    width: w,
                    height: active_bounds.height,
                })
            } else {
                let inset = self.inset.min(w * 0.25);
                let bar_w = (w - inset * 2.0).max(2.0);
                Some(Rectangle {
                    x: bounds.x + rel_x + inset,
                    y: bounds.y + bounds.height - self.thickness,
                    width: bar_w,
                    height: self.thickness,
                })
            }
        } else {
            None
        };

        if self.pill
            && let Some(rect) = indicator_rect
        {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: rect,
                    border: border::rounded(self.radius),
                    ..renderer::Quad::default()
                },
                self.indicator_color,
            );
        }

        for ((tab, child_tree), child_layout) in
            self.tabs.iter().zip(&tree.children).zip(layout.children())
        {
            tab.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
        }

        if !self.pill
            && let Some(rect) = indicator_rect
        {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: rect,
                    border: border::rounded(self.radius),
                    ..renderer::Quad::default()
                },
                self.indicator_color,
            );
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
        self.tabs
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((tab, child_tree), child_layout)| {
                tab.as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .max()
            .unwrap_or(mouse::Interaction::None)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        overlay::from_children(
            &mut self.tabs,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<TabIndicator<'a, Message>> for Element<'a, Message> {
    fn from(widget: TabIndicator<'a, Message>) -> Self {
        Element::new(widget)
    }
}

const SLOT_COMPOSER: usize = 0;
const SLOT_TIMELINE: usize = 1;
const SLOT_HERO: usize = 2;
const SLOT_STARTERS: usize = 3;

/// Configuration for [`DraftDockStage`], orchestrating the exact FLIP glide of the
/// composer between the centered 9:11 draft home and the bottom-docked conversation view.
#[derive(Clone, Copy, Debug)]
pub struct DraftDockConfig {
    /// Normalized transition progress: `0.0` = centered draft, `1.0` = bottom-docked conversation.
    pub progress: f32,
    /// Logical target mode (`true` = draft, `false` = conversation).
    pub is_draft: bool,
    /// Left X offset of the draft column (`hero`, `starters`, and draft-state composer).
    pub draft_left: f32,
    /// Width of the draft column (`hero`, `starters`, and draft-state composer).
    pub draft_width: f32,
    /// Width of the conversation dock.
    pub dock_width: f32,
    /// Left X offset of the conversation dock inside the stage.
    pub dock_left: f32,
    /// Top padding above the docked composer in conversation mode.
    pub dock_top_pad: f32,
    /// Bottom padding below the docked composer in conversation mode.
    pub dock_bottom_pad: f32,
    /// Whether draft hero/starters geometry should be laid out.
    pub show_draft: bool,
    /// Whether conversation timeline should be laid out.
    pub show_timeline: bool,
    pub hero_alpha: f32,
    pub hero_offset_y: f32,
    pub hero_interactive: bool,
    pub starters_alpha: f32,
    pub starters_offset_y: f32,
    pub starters_interactive: bool,
    pub timeline_alpha: f32,
    pub timeline_offset_y: f32,
    pub timeline_interactive: bool,
}

/// Builds a [`DraftDockStage`] with fixed child slots so widget `Tree` state (such as
/// composer `text_editor` focus and scroll state) stays stable across draft ↔ conversation
/// transitions.
pub fn draft_dock_stage<'a, Message>(
    config: DraftDockConfig,
    composer: impl Into<Element<'a, Message>>,
    timeline: impl Into<Element<'a, Message>>,
    hero: impl Into<Element<'a, Message>>,
    starters: impl Into<Element<'a, Message>>,
) -> DraftDockStage<'a, Message> {
    DraftDockStage {
        config,
        children: [
            composer.into(),
            timeline.into(),
            hero.into(),
            starters.into(),
        ],
    }
}

pub struct DraftDockStage<'a, Message> {
    config: DraftDockConfig,
    children: [Element<'a, Message>; 4],
}

#[derive(Default)]
struct DraftDockStageState {
    starters_offset_y: f32,
}

fn shift_cursor(cursor: mouse::Cursor, offset: Vector) -> mouse::Cursor {
    if offset == Vector::ZERO {
        return cursor;
    }
    match cursor {
        mouse::Cursor::Available(point) => {
            mouse::Cursor::Available(Point::new(point.x - offset.x, point.y - offset.y))
        }
        mouse::Cursor::Levitating(point) => {
            mouse::Cursor::Levitating(Point::new(point.x - offset.x, point.y - offset.y))
        }
        mouse::Cursor::Unavailable => mouse::Cursor::Unavailable,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_with_appearance<Message>(
    element: &Element<'_, Message>,
    tree: &Tree,
    renderer: &mut Renderer,
    theme: &Theme,
    style: &renderer::Style,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    viewport: &Rectangle,
    appearance: Appearance,
) {
    if appearance.opacity <= HIDE_EPSILON {
        return;
    }
    if appearance.is_identity() {
        element
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    } else {
        animation::draw(
            element, tree, renderer, theme, style, layout, cursor, viewport, appearance,
        );
    }
}

impl<Message> Widget<Message, Theme, Renderer> for DraftDockStage<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<DraftDockStageState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(DraftDockStageState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let stage_size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        let stage_w = stage_size.width;
        let stage_h = stage_size.height;
        let t = self.config.progress.clamp(0.0, 1.0);

        let composer_w =
            lerp(self.config.draft_width, self.config.dock_width, t).clamp(1.0, stage_w.max(1.0));
        let composer_limits = layout::Limits::new(
            Size::new(composer_w, 0.0),
            Size::new(composer_w, stage_h.max(0.0)),
        );
        let Some(composer_tree) = tree.children.get_mut(SLOT_COMPOSER) else {
            return layout::Node::new(stage_size);
        };
        let composer_node = self.children[SLOT_COMPOSER].as_widget_mut().layout(
            composer_tree,
            renderer,
            &composer_limits,
        );
        let composer_size = composer_node.size();

        let (hero_node, starters_node, draft_x, hero_y, draft_composer_y, starters_y) =
            if self.config.show_draft {
                let draft_w = self.config.draft_width.clamp(1.0, stage_w.max(1.0));
                let draft_limits = layout::Limits::new(
                    Size::new(draft_w, 0.0),
                    Size::new(draft_w, stage_h.max(0.0)),
                );
                let hero_node = match tree.children.get_mut(SLOT_HERO) {
                    Some(child_tree) => self.children[SLOT_HERO].as_widget_mut().layout(
                        child_tree,
                        renderer,
                        &draft_limits,
                    ),
                    None => layout::Node::new(Size::ZERO),
                };
                let starters_node = match tree.children.get_mut(SLOT_STARTERS) {
                    Some(child_tree) => self.children[SLOT_STARTERS].as_widget_mut().layout(
                        child_tree,
                        renderer,
                        &draft_limits,
                    ),
                    None => layout::Node::new(Size::ZERO),
                };
                let hero_h = hero_node.size().height;
                let starters_h = starters_node.size().height;
                let draft_inner_h = hero_h + composer_size.height + starters_h;
                let free_y = (stage_h - draft_inner_h).max(0.0);
                let top_space = free_y * (9.0 / 20.0);
                let draft_composer_y = top_space + hero_h;
                let starters_y = draft_composer_y + composer_size.height;
                let draft_x = self.config.draft_left;
                (
                    hero_node,
                    starters_node,
                    draft_x,
                    top_space,
                    draft_composer_y,
                    starters_y,
                )
            } else {
                (
                    layout::Node::new(Size::ZERO),
                    layout::Node::new(Size::ZERO),
                    self.config.dock_left,
                    0.0,
                    0.0,
                    0.0,
                )
            };

        let dock_outer_h =
            self.config.dock_top_pad + composer_size.height + self.config.dock_bottom_pad;
        let timeline_h = (stage_h - dock_outer_h).max(0.0);
        let dock_composer_y = timeline_h + self.config.dock_top_pad;

        let timeline_node = if self.config.show_timeline {
            let timeline_limits = layout::Limits::new(
                Size::new(stage_w.max(0.0), timeline_h),
                Size::new(stage_w.max(0.0), timeline_h),
            );
            match tree.children.get_mut(SLOT_TIMELINE) {
                Some(child_tree) => self.children[SLOT_TIMELINE].as_widget_mut().layout(
                    child_tree,
                    renderer,
                    &timeline_limits,
                ),
                None => layout::Node::new(Size::ZERO),
            }
        } else {
            layout::Node::new(Size::ZERO)
        };

        let draft_center_x = draft_x + self.config.draft_width * 0.5;
        let dock_center_x = self.config.dock_left + self.config.dock_width * 0.5;
        let visual_x = if self.config.show_draft {
            lerp(draft_center_x, dock_center_x, t) - composer_size.width * 0.5
        } else {
            self.config.dock_left
        };
        let visual_y = if self.config.show_draft {
            lerp(draft_composer_y, dock_composer_y, t)
        } else {
            dock_composer_y
        };

        // Keep starter cards strictly below the moving composer's bottom edge (preserving
        // at least the full natural 14px gap) so they never get crushed or peek awkwardly
        // beneath the composer at any t in [0.0, 1.0].
        let composer_drop = if self.config.show_draft {
            (visual_y - draft_composer_y).max(0.0)
        } else {
            0.0
        };
        let starters_offset_y = composer_drop + self.config.starters_offset_y;
        let state = tree.state.downcast_mut::<DraftDockStageState>();
        state.starters_offset_y = starters_offset_y;

        layout::Node::with_children(
            stage_size,
            vec![
                composer_node.move_to(Point::new(visual_x, visual_y)),
                timeline_node.move_to(Point::ORIGIN),
                hero_node.move_to(Point::new(draft_x, hero_y)),
                starters_node.move_to(Point::new(draft_x, starters_y)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let mut child_layouts = layout.children();
        let composer_layout = child_layouts.next();
        let timeline_layout = child_layouts.next();
        let hero_layout = child_layouts.next();
        let starters_layout = child_layouts.next();

        if self.config.is_draft {
            if self.config.show_draft
                && let (Some(child_tree), Some(child_layout)) =
                    (tree.children.get_mut(SLOT_HERO), hero_layout)
            {
                self.children[SLOT_HERO].as_widget_mut().operate(
                    child_tree,
                    child_layout,
                    renderer,
                    operation,
                );
            }
            if let (Some(child_tree), Some(child_layout)) =
                (tree.children.get_mut(SLOT_COMPOSER), composer_layout)
            {
                self.children[SLOT_COMPOSER].as_widget_mut().operate(
                    child_tree,
                    child_layout,
                    renderer,
                    operation,
                );
            }
            if self.config.show_draft
                && let (Some(child_tree), Some(child_layout)) =
                    (tree.children.get_mut(SLOT_STARTERS), starters_layout)
            {
                self.children[SLOT_STARTERS].as_widget_mut().operate(
                    child_tree,
                    child_layout,
                    renderer,
                    operation,
                );
            }
        } else {
            if self.config.show_timeline
                && let (Some(child_tree), Some(child_layout)) =
                    (tree.children.get_mut(SLOT_TIMELINE), timeline_layout)
            {
                self.children[SLOT_TIMELINE].as_widget_mut().operate(
                    child_tree,
                    child_layout,
                    renderer,
                    operation,
                );
            }
            if let (Some(child_tree), Some(child_layout)) =
                (tree.children.get_mut(SLOT_COMPOSER), composer_layout)
            {
                self.children[SLOT_COMPOSER].as_widget_mut().operate(
                    child_tree,
                    child_layout,
                    renderer,
                    operation,
                );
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
        let state = tree.state.downcast_ref::<DraftDockStageState>();
        let starters_offset_y = state.starters_offset_y;
        let mut child_layouts = layout.children();
        let composer_layout = child_layouts.next();
        let timeline_layout = child_layouts.next();
        let hero_layout = child_layouts.next();
        let starters_layout = child_layouts.next();

        if let (Some(child_tree), Some(child_layout)) =
            (tree.children.get_mut(SLOT_COMPOSER), composer_layout)
        {
            self.children[SLOT_COMPOSER].as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if self.config.show_timeline
            && self.config.timeline_interactive
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get_mut(SLOT_TIMELINE), timeline_layout)
        {
            self.children[SLOT_TIMELINE].as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                shift_cursor(cursor, Vector::new(0.0, self.config.timeline_offset_y)),
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if self.config.show_draft
            && self.config.hero_interactive
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get_mut(SLOT_HERO), hero_layout)
        {
            self.children[SLOT_HERO].as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                shift_cursor(cursor, Vector::new(0.0, self.config.hero_offset_y)),
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if self.config.show_draft
            && self.config.starters_interactive
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get_mut(SLOT_STARTERS), starters_layout)
        {
            self.children[SLOT_STARTERS].as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                shift_cursor(cursor, Vector::new(0.0, starters_offset_y)),
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        let state = tree.state.downcast_ref::<DraftDockStageState>();
        let starters_offset_y = state.starters_offset_y;
        let mut child_layouts = layout.children();
        let composer_layout = child_layouts.next();
        let timeline_layout = child_layouts.next();
        let hero_layout = child_layouts.next();
        let starters_layout = child_layouts.next();

        if self.config.show_timeline
            && self.config.timeline_alpha > HIDE_EPSILON
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get(SLOT_TIMELINE), timeline_layout)
        {
            let offset = Vector::new(0.0, self.config.timeline_offset_y);
            let child_cursor = if self.config.timeline_interactive {
                shift_cursor(cursor, offset)
            } else {
                cursor.levitate()
            };
            draw_with_appearance(
                &self.children[SLOT_TIMELINE],
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                viewport,
                Appearance {
                    opacity: self.config.timeline_alpha.clamp(0.0, 1.0),
                    scale: 1.0,
                    offset,
                },
            );
        }

        if self.config.show_draft
            && self.config.hero_alpha > HIDE_EPSILON
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get(SLOT_HERO), hero_layout)
        {
            let offset = Vector::new(0.0, self.config.hero_offset_y);
            let child_cursor = if self.config.hero_interactive {
                shift_cursor(cursor, offset)
            } else {
                cursor.levitate()
            };
            draw_with_appearance(
                &self.children[SLOT_HERO],
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                viewport,
                Appearance {
                    opacity: self.config.hero_alpha.clamp(0.0, 1.0),
                    scale: 1.0,
                    offset,
                },
            );
        }

        if self.config.show_draft
            && self.config.starters_alpha > HIDE_EPSILON
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get(SLOT_STARTERS), starters_layout)
        {
            let offset = Vector::new(0.0, starters_offset_y);
            let child_cursor = if self.config.starters_interactive {
                shift_cursor(cursor, offset)
            } else {
                cursor.levitate()
            };
            draw_with_appearance(
                &self.children[SLOT_STARTERS],
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                child_cursor,
                viewport,
                Appearance {
                    opacity: self.config.starters_alpha.clamp(0.0, 1.0),
                    scale: 1.0,
                    offset,
                },
            );
        }

        if let (Some(child_tree), Some(child_layout)) =
            (tree.children.get(SLOT_COMPOSER), composer_layout)
        {
            self.children[SLOT_COMPOSER].as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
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
        let state = tree.state.downcast_ref::<DraftDockStageState>();
        let starters_offset_y = state.starters_offset_y;
        let mut child_layouts = layout.children();
        let composer_layout = child_layouts.next();
        let timeline_layout = child_layouts.next();
        let hero_layout = child_layouts.next();
        let starters_layout = child_layouts.next();

        let mut interaction = mouse::Interaction::None;
        if let (Some(child_tree), Some(child_layout)) =
            (tree.children.get(SLOT_COMPOSER), composer_layout)
        {
            interaction =
                interaction.max(self.children[SLOT_COMPOSER].as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                ));
        }
        if self.config.show_timeline
            && self.config.timeline_interactive
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get(SLOT_TIMELINE), timeline_layout)
        {
            interaction =
                interaction.max(self.children[SLOT_TIMELINE].as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    shift_cursor(cursor, Vector::new(0.0, self.config.timeline_offset_y)),
                    viewport,
                    renderer,
                ));
        }
        if self.config.show_draft
            && self.config.hero_interactive
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get(SLOT_HERO), hero_layout)
        {
            interaction = interaction.max(self.children[SLOT_HERO].as_widget().mouse_interaction(
                child_tree,
                child_layout,
                shift_cursor(cursor, Vector::new(0.0, self.config.hero_offset_y)),
                viewport,
                renderer,
            ));
        }
        if self.config.show_draft
            && self.config.starters_interactive
            && let (Some(child_tree), Some(child_layout)) =
                (tree.children.get(SLOT_STARTERS), starters_layout)
        {
            interaction =
                interaction.max(self.children[SLOT_STARTERS].as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    shift_cursor(cursor, Vector::new(0.0, starters_offset_y)),
                    viewport,
                    renderer,
                ));
        }
        interaction
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_ref::<DraftDockStageState>();
        let starters_offset_y = state.starters_offset_y;
        let [composer, timeline, hero, starters] = &mut self.children;
        let mut child_trees = tree.children.iter_mut();
        let composer_tree = child_trees.next();
        let timeline_tree = child_trees.next();
        let hero_tree = child_trees.next();
        let starters_tree = child_trees.next();
        let mut child_layouts = layout.children();
        let composer_layout = child_layouts.next();
        let timeline_layout = child_layouts.next();
        let hero_layout = child_layouts.next();
        let starters_layout = child_layouts.next();

        let mut overlays = Vec::new();
        if self.config.show_timeline
            && self.config.timeline_interactive
            && let (Some(child_tree), Some(child_layout)) = (timeline_tree, timeline_layout)
            && let Some(overlay) = timeline.as_widget_mut().overlay(
                child_tree,
                child_layout,
                renderer,
                viewport,
                translation + Vector::new(0.0, self.config.timeline_offset_y),
            )
        {
            overlays.push(overlay);
        }
        if self.config.show_draft
            && self.config.hero_interactive
            && let (Some(child_tree), Some(child_layout)) = (hero_tree, hero_layout)
            && let Some(overlay) = hero.as_widget_mut().overlay(
                child_tree,
                child_layout,
                renderer,
                viewport,
                translation + Vector::new(0.0, self.config.hero_offset_y),
            )
        {
            overlays.push(overlay);
        }
        if self.config.show_draft
            && self.config.starters_interactive
            && let (Some(child_tree), Some(child_layout)) = (starters_tree, starters_layout)
            && let Some(overlay) = starters.as_widget_mut().overlay(
                child_tree,
                child_layout,
                renderer,
                viewport,
                translation + Vector::new(0.0, starters_offset_y),
            )
        {
            overlays.push(overlay);
        }
        if let (Some(child_tree), Some(child_layout)) = (composer_tree, composer_layout)
            && let Some(overlay) = composer.as_widget_mut().overlay(
                child_tree,
                child_layout,
                renderer,
                viewport,
                translation,
            )
        {
            overlays.push(overlay);
        }
        match overlays.len() {
            0 => None,
            1 => overlays.pop(),
            _ => Some(overlay::Group::with_children(overlays).overlay()),
        }
    }
}

impl<'a, Message: 'a> From<DraftDockStage<'a, Message>> for Element<'a, Message> {
    fn from(widget: DraftDockStage<'a, Message>) -> Self {
        Element::new(widget)
    }
}
