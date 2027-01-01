//! Number the same logical lines that Iced drew, including after wrapping or scrolling.
use ice_ui::Element;
use iced::{
    Event, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        text::{self, Renderer as _},
        widget::{Operation, Tree, tree},
    },
};

use super::{Colors, Message};

pub(super) struct Numbered<'a> {
    pub content: Element<'a, Message>,
    pub width: f32,
    pub size: Pixels,
    pub line_height: f32,
    pub current: usize,
    pub offset: usize,
    pub colors: Colors,
}

impl Widget<Message, Theme, Renderer> for Numbered<'_> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }
    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }
    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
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
        self.content.as_widget_mut().layout(tree, renderer, limits)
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
            .operate(tree, layout, renderer, operation);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        self.content.as_widget_mut().update(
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
        let editor = ice_iced_text::capture_editor(|| {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        });
        let bounds = layout.bounds();
        let gutter = Rectangle {
            x: bounds.x,
            y: bounds.y + 4.0,
            width: self.width,
            height: (bounds.height - 8.0).max(0.0),
        };
        let Some(clip) = gutter.intersection(viewport) else {
            return;
        };
        let number = |renderer: &mut Renderer, line: usize, top: f32| {
            let color = if line == self.current {
                self.colors.accent
            } else {
                self.colors.muted
            };
            renderer.fill_text(
                text::Text {
                    content: (self.offset + line + 1).to_string(),
                    bounds: Size::new(self.width - 8.0, self.line_height),
                    size: self.size,
                    font: Font::MONOSPACE,
                    line_height: text::LineHeight::Absolute(Pixels(self.line_height)),
                    align_x: text::Alignment::Right,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: text::Shaping::Basic,
                    wrapping: text::Wrapping::None,
                },
                Point::new(gutter.x + self.width - 10.0, gutter.y + top),
                color,
                clip,
            );
        };
        let Some(editor) = editor else {
            // Empty editors draw only the caret, with no renderer text run.
            number(renderer, 0, 0.0);
            return;
        };
        let buffer = editor.buffer();
        let body = Rectangle {
            x: bounds.x + self.width,
            width: (bounds.width - self.width).max(0.0),
            ..gutter
        };
        let mut last = None;
        for run in buffer.layout_runs() {
            if run.line_i == self.current {
                let row = Rectangle {
                    y: body.y + run.line_top,
                    height: run.line_height,
                    ..body
                };
                if let Some(bounds) = row
                    .intersection(&body)
                    .and_then(|r| r.intersection(viewport))
                {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds,
                            ..Default::default()
                        },
                        self.colors.accent.scale_alpha(0.07),
                    );
                }
            }
            if last != Some(run.line_i) {
                last = Some(run.line_i);
                number(renderer, run.line_i, run.line_top);
            }
        }
    }
}
