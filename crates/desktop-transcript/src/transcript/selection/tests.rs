use super::*;
use crate::style::Appearance;
use ice_ui::test_interface::Interface;
use iced::widget::{column, markdown};

fn copy() -> Event {
    let key = keyboard::Key::Character("c".into());
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::CTRL,
        text: None,
        repeat: false,
    })
}

#[tokio::test]
async fn copy_drag_across_wrapped_markdown_and_code_in_both_directions()
-> Result<(), Box<dyn std::error::Error>> {
    let mut ui = Interface::new(Size::new(180.0, 430.0)).await?;
    let source = "中文段落和一些会换行的文字 mixed with English, **bold** and [a link](https://example.org).";
    let content = markdown::Content::parse(&format!(
        "{source}\n\n```rust\nlet n = 1;\n\nprintln!(\"中\");\n```"
    ));
    let images = Default::default();
    let wraps = Default::default();
    let workspace = ice::orchestration::Workspace::default();
    let view = |thread| {
        let document = Document::default();
        let start = document.plain("begin", 16.0, Font::MONOSPACE, None);
        let md = super::super::prose::view(
            content.items(),
            uuid::Uuid::nil(),
            super::super::prose::Context {
                colors: Appearance::Light.colors(),
                typography: Default::default(),
                wrap_overrides: &wraps,
                images: &images,
                selection: &document,
                workspace: &workspace,
                environment_id: None,
                prompt_skills: None,
                streaming_source: None,
            },
        );
        let end = document.plain("end", 16.0, Font::MONOSPACE, None);
        document.area(thread, column![start, md, end].spacing(8).into())
    };
    let (labels, _) = ui.prepare(view("a"), None);
    let begin = Point::new(10.0, labels.at("begin").ok_or("begin")?.y);
    let end = Point::new(19.0, labels.at("end").ok_or("end")?.y);
    for (from, to) in [(begin, end), (end, begin)] {
        ui.prepare(
            view("a"),
            Some((
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                from,
            )),
        );
        ui.prepare(
            view("a"),
            Some((Event::Mouse(mouse::Event::CursorMoved { position: to }), to)),
        );
        let (_, release) = ui.prepare(
            view("a"),
            Some((
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                to,
            )),
        );
        assert!(release.is_empty());
        let (_, messages) = ui.prepare(view("a"), Some((copy(), to)));
        let [Message::Copy(value)] = messages.as_slice() else {
            panic!("selection did not copy: {messages:?}")
        };
        assert_eq!(
            value,
            "egin\n\n中文段落和一些会换行的文字 mixed with English, bold and a link.\n\nlet n = 1;\n\nprintln!(\"中\");\n\nen"
        );
        assert!(ui.prepare(view("b"), Some((copy(), to))).1.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn dragging_inside_links_and_code_copies_the_selected_characters()
-> Result<(), Box<dyn std::error::Error>> {
    use iced::widget::rich_text;
    use shadcn_iced::code_block::code_block;
    let mut ui = Interface::new(Size::new(300.0, 220.0)).await?;
    let view = || {
        let doc = Document::default();
        let spans: Arc<[_]> = [span("example")
            .font(Font::MONOSPACE)
            .link("link".to_owned())]
        .into();
        let link = rich_text(spans.clone())
            .size(16)
            .on_link_click(Message::OpenLink);
        let link = doc.rich(
            spans,
            Pixels(16.0),
            Default::default(),
            Default::default(),
            link.into(),
        );
        let code = doc.code(
            "abcdef",
            shadcn_iced::style::text::SM,
            code_block("abcdef")
                .title("Example")
                .max_height(100.0)
                .into(),
        );
        doc.area("thread", column![link, code].into())
    };
    let (labels, _) = ui.prepare(view(), None);
    let code = labels.at("abcdef").ok_or("missing code line")?;
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let drag = |ui: &mut Interface, from, to| {
        ui.prepare(view(), Some((press.clone(), from)));
        ui.prepare(
            view(),
            Some((Event::Mouse(mouse::Event::CursorMoved { position: to }), to)),
        );
        assert!(ui.prepare(view(), Some((release.clone(), to))).1.is_empty());
        ui.prepare(view(), Some((copy(), to))).1
    };
    let link_start = Point::new(10.0, 8.0);
    let selected = drag(&mut ui, link_start, Point::new(39.0, 8.0));
    assert!(
        matches!(selected.as_slice(),[Message::Copy(s)] if s=="xam"),
        "{selected:?}"
    );
    let selected = drag(
        &mut ui,
        Point::new(code.x - 8.0, code.y),
        Point::new(code.x + 8.0, code.y),
    );
    assert!(
        matches!(selected.as_slice(),[Message::Copy(s)] if s=="cd"),
        "{selected:?}"
    );
    ui.prepare(view(), Some((press, link_start)));
    assert!(
        matches!(ui.prepare(view(),Some((release,link_start))).1.as_slice(),[Message::OpenLink(url)] if url=="link")
    );
    Ok(())
}
