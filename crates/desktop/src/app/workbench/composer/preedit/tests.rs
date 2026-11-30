use super::*;
use crate::app::style::Appearance;
use iced::{
    Color,
    advanced::{clipboard, renderer::Headless},
    widget::text_editor,
};

#[tokio::test]
async fn preedit_uses_the_field_surface_and_preserves_the_native_candidate_anchor()
-> Result<(), Box<dyn std::error::Error>> {
    let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let size = Size::new(240.0, 42.0);
    let viewport = Rectangle::with_size(size);
    let cursor = mouse::Cursor::Available(Point::new(6.0, 10.0));
    for appearance in [Appearance::Light, Appearance::Graphite] {
        let theme = appearance.theme();
        let content = text_editor::Content::new();
        let field = text_editor(&content)
            .size(16)
            .line_height(Pixels(24.0))
            .padding(4)
            .on_action(Message::Edit)
            .style(|theme, status| {
                let mut s = shadcn_iced::textarea::style(theme, status, false);
                s.background = Color::TRANSPARENT.into();
                s.border = Default::default();
                s
            });
        let mut field = editor(field.into(), Font::DEFAULT, Padding::new(4.0));
        let mut tree = Tree::new(&field);
        let widget = field.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        let layout = Layout::new(&node);
        let mut send = |tree: &mut Tree, renderer: &Renderer, event| {
            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);
            widget.update(
                tree,
                &event,
                layout,
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
            (shell.input_method().clone(), messages)
        };
        send(
            &mut tree,
            &renderer,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        );
        let redraw = || Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));
        let (anchor, _) = send(&mut tree, &renderer, redraw());
        assert!(matches!(anchor, InputMethod::Enabled { .. }));
        let reading = "ni'kan'wo";
        let (_, edits) = send(
            &mut tree,
            &renderer,
            Event::InputMethod(input_method::Event::Preedit(
                reading.to_owned(),
                Some(reading.len()..reading.len()),
            )),
        );
        assert!(edits.is_empty());
        let (composing, _) = send(&mut tree, &renderer, redraw());
        assert_eq!(composing, anchor);
        renderer.reset(viewport);
        widget.draw(
            &tree,
            &mut renderer,
            &theme,
            &renderer::Style::default(),
            layout,
            cursor,
            &viewport,
        );
        let frame = renderer.screenshot(Size::new(240, 42), 1.0, tokens(&theme).palette.card);
        let surface = &frame[(40 * 240 + 220) * 4..(40 * 240 + 220) * 4 + 4];
        // The first row of the preedit has no glyphs. Its pixels must match the field.
        for x in 8..45 {
            assert_eq!(&frame[(4 * 240 + x) * 4..(4 * 240 + x) * 4 + 4], surface);
        }
        assert!(
            (8..20)
                .any(|y| (8..44)
                    .any(|x| &frame[(240 * y + x) * 4..(240 * y + x) * 4 + 4] != surface)),
            "preedit glyphs must be visible"
        );
        assert!(content.is_empty());
    }
    Ok(())
}
