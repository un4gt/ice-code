use std::time::Duration;

use iced::{
    Event, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Shell, Widget, clipboard,
        layout::{Layout, Limits},
        mouse,
        renderer::{self, Headless},
        widget::{Operation, Tree, operation::Scrollable},
    },
};

use super::*;
use crate::app::style::Appearance;

type Sidebar<'a> = dyn Widget<Message, Theme, Renderer> + 'a;

#[derive(Default)]
struct Geometry {
    viewport: Rectangle,
    content: Rectangle,
    offset: f32,
    scheduled_y: Option<f32>,
}

impl Operation for Geometry {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.viewport = bounds;
        self.content = content;
        self.offset = translation.y;
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, label: &str) {
        if label == Page::ScheduledTasks.name(Locale::En) {
            self.scheduled_y = Some(bounds.center_y());
        }
    }
}

#[tokio::test]
async fn settings_sidebar_separates_row_hover_from_scrollbar()
-> Result<(), Box<dyn std::error::Error>> {
    {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .map_err(|_| "Could not load desktop fonts")?;
        for font in shadcn_iced::font::all() {
            fonts.load_font(font);
        }
    }
    let mut renderer =
        <Renderer as Headless>::new(shadcn_iced::font::sans(), Pixels(13.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?;
    let width = (SIDEBAR_WIDTH - 1.0) as u32;
    let height = 545;
    let dimensions = Size::new(width, height);
    let size = Size::new(width as f32, height as f32);
    let viewport = Rectangle::with_size(size);

    for appearance in [Appearance::Light, Appearance::Graphite] {
        let colors = appearance.colors();
        let theme = appearance.theme();
        let mut view = sidebar(Page::General, "", colors, Locale::En);
        let mut tree = Tree::new(view.as_widget());
        let widget = view.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &Limits::new(size, size));
        let layout = Layout::new(&node);
        let geometry = |widget: &mut Sidebar<'_>, tree: &mut Tree, renderer: &Renderer| {
            let mut inspected = Geometry::default();
            widget.operate(tree, layout, renderer, &mut inspected);
            inspected
        };
        let measured = geometry(widget, &mut tree, &renderer);
        assert!(measured.content.height > measured.viewport.height);
        let right = measured.viewport.x + measured.viewport.width;
        let content_right = measured.content.x + measured.content.width;
        assert!(right - content_right >= 14.0);

        let send =
            |widget: &mut Sidebar<'_>, tree: &mut Tree, renderer: &Renderer, event, position| {
                let mut messages = Vec::new();
                widget.update(
                    tree,
                    &event,
                    layout,
                    mouse::Cursor::Available(position),
                    renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
                messages
            };
        let wheel = mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -132.0 },
        };
        assert!(
            send(
                widget,
                &mut tree,
                &renderer,
                Event::Mouse(wheel),
                measured.viewport.center()
            )
            .is_empty()
        );

        let measured = geometry(widget, &mut tree, &renderer);
        assert!(measured.offset > 0.0);
        let scheduled_y = measured.scheduled_y.ok_or("Scheduled tasks missing")? - measured.offset;
        let row = Point::new(content_right - 5.0, scheduled_y);
        assert!(measured.viewport.contains(row));
        let thumb = Point::new(
            right - 5.0,
            measured.viewport.y
                + measured.offset * measured.viewport.height / measured.content.height
                + 12.0,
        );

        let render =
            |widget: &mut Sidebar<'_>, tree: &mut Tree, renderer: &mut Renderer, cursor| {
                assert!(
                    send(
                        widget,
                        tree,
                        renderer,
                        Event::Mouse(mouse::Event::CursorMoved { position: cursor }),
                        cursor
                    )
                    .is_empty()
                );
                // The button uses a wall-clock hover transition.
                std::thread::sleep(Duration::from_millis(170));
                assert!(
                    send(
                        widget,
                        tree,
                        renderer,
                        Event::Window(iced::window::Event::RedrawRequested(
                            iced::time::Instant::now(),
                        )),
                        cursor
                    )
                    .is_empty()
                );
                iced::advanced::Renderer::reset(renderer, viewport);
                widget.draw(
                    tree,
                    renderer,
                    &theme,
                    &renderer::Style::default(),
                    layout,
                    mouse::Cursor::Available(cursor),
                    &viewport,
                );
                renderer.screenshot(dimensions, 1.0, colors.background)
            };
        let pixel = |pixels: &[u8], point: Point| {
            let index = (point.y as usize * width as usize + point.x as usize) * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let idle = render(widget, &mut tree, &mut renderer, Point::ORIGIN);
        let row_hover = render(widget, &mut tree, &mut renderer, row);
        let bar_hover = render(widget, &mut tree, &mut renderer, thumb);
        assert_ne!(pixel(&row_hover, row), pixel(&idle, row));
        assert_eq!(pixel(&row_hover, thumb), pixel(&idle, thumb));
        assert_eq!(pixel(&bar_hover, row), pixel(&idle, row));
        assert_ne!(pixel(&bar_hover, thumb), pixel(&idle, thumb));
        if appearance == Appearance::Light
            && let Some(path) = std::env::var_os("ICE_HOVER_CAPTURE")
        {
            image::save_buffer(path, &row_hover, width, height, image::ColorType::Rgba8)?;
        }

        let click = [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ];
        let clicked = click
            .into_iter()
            .flat_map(|event| send(widget, &mut tree, &renderer, Event::Mouse(event), row));
        assert!(
            clicked
                .into_iter()
                .any(|message| matches!(message, Message::Page(Page::ScheduledTasks)))
        );

        let target = Point::new(thumb.x, thumb.y + 70.0);
        for (event, point) in [
            (click[0], thumb),
            (mouse::Event::CursorMoved { position: target }, target),
            (click[1], target),
        ] {
            assert!(send(widget, &mut tree, &renderer, Event::Mouse(event), point).is_empty());
        }
        assert!(geometry(widget, &mut tree, &renderer).offset > measured.offset);

        let mut filtered = sidebar(
            Page::General,
            Page::ScheduledTasks.name(Locale::En),
            colors,
            Locale::En,
        );
        tree.diff(filtered.as_widget());
        let widget = filtered.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &Limits::new(size, size));
        let mut filtered = Geometry::default();
        widget.operate(&mut tree, Layout::new(&node), &renderer, &mut filtered);
        assert!(filtered.content.height <= filtered.viewport.height);
        assert_eq!(filtered.content.width, filtered.viewport.width);
    }
    Ok(())
}

#[test]
fn bilingual_settings_search_matches_chinese_and_english_with_stable_keys() {
    for query in ["语言", "中文", "Display language", "english"] {
        let hits: Vec<_> = search(query, Locale::ZhCn).collect();
        assert!(
            hits.iter().any(|hit| {
                hit.page == Page::General
                    && hit.key == "Display language"
                    && hit.title == "界面语言"
            }),
            "missing language hit for query {query:?}"
        );
    }
    for query in ["中文", "语言", "language"] {
        let hits: Vec<_> = search(query, Locale::En).collect();
        assert!(
            hits.iter().any(|hit| {
                hit.page == Page::General
                    && hit.key == "Display language"
                    && hit.title == "Display language"
            }),
            "missing English-mode language hit for query {query:?}"
        );
    }
    for query in ["通知", "notification"] {
        let hits: Vec<_> = search(query, Locale::ZhCn).collect();
        assert!(
            hits.iter()
                .any(|hit| { hit.page == Page::General && hit.key == "Thread notifications" }),
            "missing Thread notifications hit for query {query:?}"
        );
        assert!(
            hits.iter()
                .any(|hit| { hit.page == Page::General && hit.key == "In-app notifications" }),
            "missing In-app notifications hit for query {query:?}"
        );
    }
}
