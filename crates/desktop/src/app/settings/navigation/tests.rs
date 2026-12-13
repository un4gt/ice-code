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
        if label == Page::ScheduledTasks.name() {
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
        let mut view = sidebar(Page::General, "", colors);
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

        let mut filtered = sidebar(Page::General, Page::ScheduledTasks.name(), colors);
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
fn bilingual_settings_search_matches_both_directions_with_stable_keys() -> Result<(), &'static str>
{
    use crate::app::i18n::{Locale, LocaleGuard};

    {
        let _en = LocaleGuard::enter(Locale::En);
        let from_zh = search("界面语言")
            .find(|result| result.key == "Display language")
            .ok_or("Chinese query should match Display language in English mode")?;
        assert_eq!(from_zh.page, Page::Appearance);
        assert_eq!(from_zh.title, "Display language");

        let from_en = search("delete confirmation")
            .find(|result| result.key == "Delete confirmation")
            .ok_or("English query should match Delete confirmation")?;
        assert_eq!(from_en.page, Page::General);
        assert_eq!(from_en.title, "Delete confirmation");
    }

    {
        let _zh = LocaleGuard::enter(Locale::ZhCn);
        let from_en = search("display language")
            .find(|result| result.key == "Display language")
            .ok_or("English query should match Display language in Chinese mode")?;
        assert_eq!(from_en.page, Page::Appearance);
        assert_eq!(from_en.title, "界面语言");

        let from_zh = search("删除前确认")
            .find(|result| result.key == "Delete confirmation")
            .ok_or("Chinese query should match Delete confirmation")?;
        assert_eq!(from_zh.page, Page::General);
        assert_eq!(from_zh.title, "删除前确认");

        let ui_font_from_en = search("interface font")
            .find(|result| result.key == "Interface font")
            .ok_or("English query should match Interface font in Chinese mode")?;
        assert_eq!(ui_font_from_en.page, Page::Appearance);
        assert_eq!(ui_font_from_en.title, "界面字体");

        let ui_size_from_zh = search("界面字号")
            .find(|result| result.key == "Interface font size")
            .ok_or("Chinese query should match Interface font size")?;
        assert_eq!(ui_size_from_zh.page, Page::Appearance);
        assert_eq!(ui_size_from_zh.title, "界面字号");

        let engine = search("CPUI")
            .find(|result| result.key == "Rendering engine")
            .ok_or("CPUI should find the rendering engine setting")?;
        assert_eq!(engine.page, Page::Advanced);
        assert_eq!(engine.title, "渲染引擎");
    }
    Ok(())
}
