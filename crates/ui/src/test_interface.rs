use iced::{
    Element, Event, Font, Pixels, Point, Rectangle, Renderer, Size, Vector,
    advanced::{
        Shell, clipboard,
        layout::{Layout, Limits},
        mouse, overlay,
        renderer::{self, Headless},
        widget::{
            Id, Operation, Tree,
            operation::{Focusable, Scrollable},
        },
    },
};
#[derive(Default)]
pub struct Labels {
    pub text: Vec<(String, Rectangle)>,
    pub focusable: Vec<Point>,
    pub composer_editor: Option<Rectangle>,
    pub containers: std::collections::HashMap<Id, Rectangle>,
    pub focused: Vec<Id>,
    pub horizontal_scroll: Vec<HorizontalScroll>,
    pub vertical_scroll: Vec<VerticalScroll>,
}

pub struct HorizontalScroll {
    pub bounds: Rectangle,
    pub offset: f32,
    pub max_offset: f32,
}

#[derive(Debug, PartialEq)]
pub struct VerticalScroll {
    pub id: Option<Id>,
    pub bounds: Rectangle,
    pub content_width: f32,
    pub offset: f32,
}

impl Operation for Labels {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(id) = id {
            self.containers.insert(id.clone(), bounds);
        }
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
        self.text.push((text.to_owned(), bounds));
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, focus: &mut dyn Focusable) {
        if id == Some(&Id::from("composer-editor")) {
            self.composer_editor = Some(bounds);
        }
        self.focusable.push(bounds.center());
        if focus.is_focused()
            && let Some(id) = id
        {
            self.focused.push(id.clone());
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if content.width > bounds.width {
            self.horizontal_scroll.push(HorizontalScroll {
                bounds,
                offset: translation.x,
                max_offset: content.width - bounds.width,
            });
        }
        if content.height > bounds.height {
            self.vertical_scroll.push(VerticalScroll {
                id: id.cloned(),
                bounds,
                content_width: content.width,
                offset: translation.y,
            });
        }
    }
}

impl Labels {
    pub fn at(&self, text: &str) -> Option<Point> {
        self.text_bounds(text).map(|bounds| bounds.center())
    }

    pub fn text_bounds(&self, text: &str) -> Option<Rectangle> {
        self.text
            .iter()
            .find_map(|(label, bounds)| (label == text).then_some(*bounds))
    }
}

pub struct Interface {
    pub tree: Tree,
    pub renderer: Renderer,
    pub viewport: Size,
}
impl Interface {
    pub async fn new(viewport: Size) -> Result<Self, &'static str> {
        crate::motion::settle_for_test();
        Ok(Self {
            tree: Tree::empty(),
            renderer: <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .await
                .ok_or("renderer")?,
            viewport,
        })
    }
    pub fn prepare<M>(
        &mut self,
        mut element: Element<'_, M>,
        input: Option<(Event, Point)>,
    ) -> (Labels, Vec<M>) {
        self.tree.diff(element.as_widget());
        let widget = element.as_widget_mut();
        let viewport = Rectangle::with_size(self.viewport);
        let node = widget.layout(
            &mut self.tree,
            &self.renderer,
            &Limits::new(Size::ZERO, self.viewport),
        );
        let layout = Layout::new(&node);
        let mut labels = Labels::default();
        widget.operate(&mut self.tree, layout, &self.renderer, &mut labels);
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        let cursor = input
            .as_ref()
            .map_or(mouse::Cursor::Unavailable, |(_, point)| {
                mouse::Cursor::Available(*point)
            });
        if let Some(layer) = widget.overlay(
            &mut self.tree,
            layout,
            &self.renderer,
            &viewport,
            Vector::ZERO,
        ) {
            let mut layer = overlay::Nested::new(layer);
            let layout = layer.layout(&self.renderer, self.viewport);
            let layout = Layout::new(&layout);
            layer.operate(layout, &self.renderer, &mut labels);
            layer.draw(
                &mut self.renderer,
                &iced::Theme::Light,
                &renderer::Style::default(),
                layout,
                cursor,
            );
            if let Some((event, _)) = &input {
                layer.update(
                    event,
                    layout,
                    cursor,
                    &self.renderer,
                    &mut clipboard::Null,
                    &mut shell,
                );
            }
        }
        if let Some((event, _)) = &input
            && shell.event_status() == iced::event::Status::Ignored
        {
            widget.update(
                &mut self.tree,
                event,
                layout,
                cursor,
                &self.renderer,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
        }
        (labels, messages)
    }
}
