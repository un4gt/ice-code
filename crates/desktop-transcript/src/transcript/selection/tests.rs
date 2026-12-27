use super::*;
use crate::style::Appearance;
use ice_ui::test_interface::Interface;
use iced::widget::{column, markdown};

#[cfg(windows)]
#[tokio::test]
async fn mist_coverage_stays_local_when_reusing_the_glyph_cache() -> Result<(), &'static str> {
    use iced::advanced::renderer::Headless;

    let mut ui = Interface::new(Size::new(160.0, 48.0)).await?;
    let viewport = Rectangle::with_size(ui.viewport);
    let mut colors = Appearance::Light.colors();
    // Keep font and foreground identical so that only the coverage can change.
    for enabled in [false, true, false] {
        colors.mist_chat = enabled;
        let document = Document::default();
        let sample = || document.plain("Reading 123", 15.0, Font::DEFAULT, None);
        let mut view: Element<'_, Message> = column![
            container(body_text(colors, sample())).height(24),
            container(sample()).height(24),
        ]
        .into();
        ui.tree.diff(view.as_widget());
        let widget = view.as_widget_mut();
        let limits = layout::Limits::new(Size::ZERO, ui.viewport);
        let node = widget.layout(&mut ui.tree, &ui.renderer, &limits);
        ui.renderer.reset(viewport);
        widget.draw(
            &ui.tree,
            &mut ui.renderer,
            &Theme::Light,
            &renderer::Style {
                text_color: Color::BLACK,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let pixels = ui
            .renderer
            .screenshot(Size::new(160, 48), 1.0, Color::WHITE);
        let (body, control) = pixels.split_at(pixels.len() / 2);
        assert_eq!(body != control, enabled);
    }
    Ok(())
}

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
async fn cite_follows_the_visible_end_of_the_selection_and_captures_clicks()
-> Result<(), Box<dyn std::error::Error>> {
    use iced::widget::Space;
    let mut ui = Interface::new(Size::new(560., 300.)).await?;
    let message = uuid::Uuid::new_v4();
    let caption = crate::i18n::composer().cite;
    let line = "A long assistant message with enough text to drag across the line.";
    let view = |action| {
        let doc = Document::default();
        let reply =
            container(doc.plain(line, 14., Font::DEFAULT, None)).id(doc.reply_id("t", message));
        let content = column![Space::new().height(140), reply, Space::new().height(420)];
        let area = doc.with_selection("t", content.into(), action);
        let timeline = shadcn_iced::scroll_area::scroll_area(area)
            .width(iced::Fill)
            .height(iced::Fill);
        container(timeline).padding([28, 16]).into()
    };
    let row = ui
        .prepare(view(None), None)
        .0
        .text_bounds(line)
        .ok_or("line")?;
    let start = Point::new(row.x + 1., row.center_y());
    let end = Point::new(row.x + 180., row.center_y());
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    ui.prepare(view(None), Some((press.clone(), start)));
    ui.prepare(
        view(None),
        Some((
            Event::Mouse(mouse::Event::CursorMoved { position: end }),
            end,
        )),
    );
    let (_, messages) = ui.prepare(view(None), Some((release.clone(), end)));
    let [Message::Selection(Some(citation))] = messages.as_slice() else {
        return Err("missing selection".into());
    };
    let selected = || {
        view(Some(Action::Cite(
            citation.clone(),
            cite_button(Appearance::Light.colors()),
        )))
    };
    let cite = ui
        .prepare(selected(), None)
        .0
        .at(caption)
        .ok_or("Cite button")?;
    assert!(cite.y > end.y && cite.y - end.y < 40. && (cite.x - end.x).abs() < 60.);
    let scroll = |y| {
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0., y },
        })
    };
    ui.prepare(selected(), Some((scroll(-65.), start)));
    let moved = ui
        .prepare(selected(), None)
        .0
        .at(caption)
        .ok_or("scrolled Cite button")?;
    assert!((cite.y - moved.y - 65.).abs() < 1.);
    let (_, messages) = ui.prepare(selected(), Some((press, moved)));
    assert!(messages.is_empty(), "{messages:?}");
    let (_, messages) = ui.prepare(selected(), Some((release, moved)));
    assert!(
        matches!(messages.as_slice(), [Message::UseSelection]),
        "{messages:?}"
    );
    let bounds = std::cell::Cell::default();
    let editing = || {
        view(Some(Action::Comment(ice_desktop_client::CitationSource {
            citation,
            bounds: &bounds,
        })))
    };
    assert!(ui.prepare(editing(), None).0.at(caption).is_none());
    let original = bounds.get().ok_or("highlight while editing")?;
    assert!(original.y < moved.y && moved.y - original.y < 44.);
    assert!(ui.prepare(editing(), Some((copy(), start))).1.is_empty());
    ui.viewport.width = 150.;
    ui.prepare(editing(), None);
    let wrapped = bounds.get().ok_or("reflowed selection")?;
    assert!(wrapped.y > original.y && wrapped.width < original.width);
    ui.prepare(editing(), Some((scroll(-180.), start)));
    ui.prepare(editing(), None);
    assert!(bounds.get().is_none());
    assert!(ui.prepare(selected(), None).0.at(caption).is_none());
    let mut unmounted = citation.clone();
    Arc::make_mut(&mut unmounted).message = uuid::Uuid::new_v4().to_string();
    let unavailable = view(Some(Action::Cite(
        unmounted,
        cite_button(Appearance::Light.colors()),
    )));
    let click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let (_, messages) = ui.prepare(unavailable, Some((click, start)));
    assert!(matches!(messages.as_slice(), [Message::Selection(None)]));
    Ok(())
}

#[tokio::test]
async fn selected_reply_carries_utf16_position_and_opens_from_a_prompt()
-> Result<(), Box<dyn std::error::Error>> {
    use super::super::prose;
    let mut ui = Interface::new(Size::new(520., 250.)).await?;
    let message = uuid::Uuid::new_v4();
    let view = || {
        let doc = Document::default();
        let user = doc.plain("user", 16., Font::MONOSPACE, None);
        let first = doc.plain("🦀 same", 16., Font::MONOSPACE, None);
        let last = doc.plain("same end", 16., Font::MONOSPACE, None);
        let reply = container(column![first, last]).id(doc.reply_id("t", message));
        doc.area("t", column![user, reply].into())
    };
    let (labels, _) = ui.prepare(view(), None);
    let row = labels.text_bounds("same end").ok_or("second row")?;
    let a = Point::new(row.x + 1., row.center_y());
    let b = Point::new(row.x + 38., row.center_y());
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    ui.prepare(view(), Some((press.clone(), a)));
    ui.prepare(
        view(),
        Some((Event::Mouse(mouse::Event::CursorMoved { position: b }), b)),
    );
    let (_, messages) = ui.prepare(view(), Some((release.clone(), b)));
    let [Message::Selection(Some(quote))] = messages.as_slice() else {
        return Err(format!("missing selection {messages:?}").into());
    };
    assert_eq!(quote.start, "🦀 same\n\n".encode_utf16().count());
    assert_eq!(quote.message, message.to_string());
    assert_eq!(quote.text, "same");
    let mut quote = quote.as_ref().clone();
    quote.environment = "env".into();
    quote.comment = "review here".into();
    let md = ice::prompt_context::Reference::Reply(quote.clone()).markdown();
    let document = markdown::Content::parse(&md);
    let images = Default::default();
    let workspace = Default::default();
    let wraps = Default::default();
    let selection = Document::default();
    let view = || {
        prose::view(
            document.items(),
            uuid::Uuid::nil(),
            prose::Context {
                colors: Appearance::Light.colors(),
                typography: Default::default(),
                wrap_overrides: &wraps,
                images: &images,
                selection: &selection,
                workspace: &workspace,
                environment_id: None,
                prompt_skills: Some(Default::default()),
                formulas: &[],
                streaming_source: None,
                tables: Default::default(),
            },
        )
    };
    let (labels, _) = ui.prepare(view(), None);
    let target = labels.at("review here").ok_or("missing quote card")?;
    ui.prepare(view(), Some((press, target)));
    let (_, messages) = ui.prepare(view(), Some((release, target)));
    assert!(
        matches!(messages.as_slice(),[Message::OpenLink(link)] if link==&quote.url()),
        "{messages:?}"
    );
    Ok(())
}

#[tokio::test]
async fn dropped_thread_is_only_a_clickable_chip_above_the_prompt()
-> Result<(), Box<dyn std::error::Error>> {
    use super::super::prose;

    let mut ui = Interface::new(Size::new(480.0, 160.0)).await?;
    let environment = ice::environment::EnvironmentIdentity {
        id: uuid::Uuid::nil(),
        name: "local".into(),
    };
    let link = environment.thread_markdown_link("original", "原对话");
    let content = markdown::Content::parse(&format!(
        "先看这里。\n\n{link} 这个 thread 做了哪些？\n\n{link}"
    ));
    let document = Document::default();
    let images = Default::default();
    let workspace = Default::default();
    let wraps = Default::default();
    let view = || {
        prose::view(
            content.items(),
            uuid::Uuid::nil(),
            prose::Context {
                colors: Appearance::Light.colors(),
                typography: Default::default(),
                wrap_overrides: &wraps,
                images: &images,
                selection: &document,
                workspace: &workspace,
                environment_id: Some(environment.id),
                prompt_skills: Some(Default::default()),
                formulas: &[],
                streaming_source: None,
                tables: Default::default(),
            },
        )
    };
    let (labels, _) = ui.prepare(view(), None);
    let body = document.0.borrow();
    let title = labels.text_bounds("原对话").ok_or("missing thread chip")?;
    assert_eq!(body.len(), 2);
    for (id, source) in body.iter() {
        let Source::Rich { spans, .. } = source else {
            return Err("missing prompt text".into());
        };
        assert_eq!(spans.len(), 1);
        assert!(matches!(
            spans[0].text.as_ref(),
            "先看这里。" | "这个 thread 做了哪些？"
        ));
        let paragraph = labels
            .containers
            .get(id)
            .ok_or("missing paragraph bounds")?;
        assert!(
            title.y + title.height <= paragraph.y,
            "{title:?} {paragraph:?}"
        );
    }
    drop(body);
    assert_eq!(
        labels.text.iter().filter(|(text, _)| text == "ICE").count(),
        1
    );
    let chip = title.center();
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    ui.prepare(view(), Some((press, chip)));
    let (_, messages) = ui.prepare(view(), Some((release, chip)));
    assert!(
        matches!(messages.as_slice(), [Message::OpenLink(uri)] if uri == &environment.thread_reference("original"))
    );
    Ok(())
}

#[tokio::test]
async fn hyphenated_filename_is_one_link_alongside_inline_code()
-> Result<(), Box<dyn std::error::Error>> {
    use super::super::prose;

    let mut ui = Interface::new(Size::new(480.0, 100.0)).await?;
    let content = markdown::Content::parse("打开 [my-image-preview.png](preview.png) 和 `code`");
    let document = Document::default();
    let images = Default::default();
    let workspace = Default::default();
    let wraps = Default::default();
    let view = || {
        document.0.borrow_mut().clear();
        prose::view(
            content.items(),
            uuid::Uuid::nil(),
            prose::Context {
                colors: Appearance::Light.colors(),
                typography: Default::default(),
                wrap_overrides: &wraps,
                images: &images,
                selection: &document,
                workspace: &workspace,
                environment_id: None,
                prompt_skills: None,
                formulas: &[],
                streaming_source: None,
                tables: Default::default(),
            },
        )
    };
    let (labels, _) = ui.prepare(view(), None);
    let bounds = document
        .0
        .borrow()
        .iter()
        .find_map(|(id, source)| {
            let Source::Rich { spans, .. } = source else {
                return None;
            };
            let [span] = spans.as_ref() else { return None };
            if span.link.as_deref() == Some("preview.png") && span.text == "my-image-preview.png" {
                labels.containers.get(id).copied()
            } else {
                None
            }
        })
        .ok_or("one complete link expected")?;
    for x in [
        bounds.x + 1.0,
        bounds.center_x(),
        bounds.x + bounds.width - 1.0,
    ] {
        let position = Point::new(x, bounds.center_y());
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        ui.prepare(view(), Some((press, position)));
        let (_, messages) = ui.prepare(view(), Some((release, position)));
        assert!(
            matches!(messages.as_slice(), [Message::Inspect(selection)]
            if selection.current().is_some_and(|item| item.name == "preview.png")),
            "{bounds:?} {position:?} {messages:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn inline_code_reserves_width_without_changing_selection_offsets()
-> Result<(), Box<dyn std::error::Error>> {
    use super::super::prose;

    let ui = Interface::new(Size::new(320.0, 160.0)).await?;
    let content = markdown::Content::parse("用`visualize`技能");
    let document = Document::default();
    let images = Default::default();
    let workspace = Default::default();
    let wraps = Default::default();
    let mut view = prose::view(
        content.items(),
        uuid::Uuid::nil(),
        prose::Context {
            colors: Appearance::Light.colors(),
            typography: Default::default(),
            wrap_overrides: &wraps,
            images: &images,
            selection: &document,
            workspace: &workspace,
            environment_id: None,
            prompt_skills: None,
            formulas: &[],
            streaming_source: None,
            tables: Default::default(),
        },
    );
    let font = ui.renderer.default_font();
    let mut tree = Tree::new(view.as_widget());
    let mut layout_at = |width| {
        let limits = layout::Limits::new(Size::ZERO, Size::new(width, ui.viewport.height));
        let widget = view.as_widget_mut();
        let node = widget.layout(&mut tree, &ui.renderer, &limits);
        let sources = document.0.borrow();
        let mut collect = Collect::new(&sources, node.bounds());
        widget.operate(&mut tree, Layout::new(&node), &ui.renderer, &mut collect);
        collect.geometry
    };
    let bounds = |geometry: &Geometry, range| {
        let mut rect = None;
        geometry.highlights(range, Rectangle::with_size(ui.viewport), font, |b| {
            rect = Some(b)
        });
        rect.ok_or("missing selection")
    };
    let wide = layout_at(ui.viewport.width);
    assert_eq!(wide.text, "用visualize技能");
    let start = "用".len();
    let end = start + "visualize".len();
    let left = bounds(&wide, 0..start)?;
    let code = bounds(&wide, start..end)?;
    let right = bounds(&wide, end..end + "技".len())?;
    let gap = code.x - (left.x + left.width);
    assert!(gap > 4.0);
    assert!((right.x - (code.x + code.width) - gap).abs() < 0.01);
    assert_eq!(
        wide.hit(Point::new(code.x + 0.1, code.center_y()), false, font),
        Some(start)
    );
    assert_eq!(
        wide.hit(Point::new(right.x + 0.1, right.center_y()), false, font),
        Some(end)
    );

    // The letters fit next to the prefix, but the right padding would not.
    let narrow = layout_at(code.x + code.width + gap * 0.5);
    assert_eq!(narrow.text, wide.text);
    let wrapped = bounds(&narrow, start..end)?;
    assert!(wrapped.y > left.center_y());
    assert!((wrapped.x - gap).abs() < 0.01);
    Ok(())
}

#[tokio::test]
async fn copy_drag_across_wrapped_markdown_and_code_in_both_directions()
-> Result<(), Box<dyn std::error::Error>> {
    let mut ui = Interface::new(Size::new(180.0, 430.0)).await?;
    let source = "中文段落和一些会换行的文字 mixed with English, **bold** and [a link](https://example.org).  \n用 `visualize` 和`code`测试。";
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
                formulas: &[],
                streaming_source: None,
                tables: Default::default(),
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
            "egin\n\n中文段落和一些会换行的文字 mixed with English, bold and a link.\n用 visualize 和code测试。\n\nlet n = 1;\n\nprintln!(\"中\");\n\nen"
        );
        assert!(ui.prepare(view("b"), Some((copy(), to))).1.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn copy_mixed_text_and_math_preserves_latex_and_hard_breaks()
-> Result<(), Box<dyn std::error::Error>> {
    use super::super::{Transcript, math, prose};
    use iced::futures::StreamExt;

    let source = "能量$E=mc^2$是 **energy**。  \n再看 \\(x_i\\)。";
    let content = math::Document::parse(source);
    let workspace = Default::default();
    let mut transcript = Transcript::default();
    let mut ui = Interface::new(Size::new(160.0, 360.0)).await?;
    let wraps = Default::default();
    let view = |images| {
        let document = Document::default();
        let start = document.plain("begin", 16.0, Font::MONOSPACE, None);
        let md = prose::view(
            content.content.items(),
            uuid::Uuid::nil(),
            prose::Context {
                colors: Appearance::Light.colors(),
                typography: Default::default(),
                wrap_overrides: &wraps,
                images,
                selection: &document,
                workspace: &workspace,
                environment_id: None,
                prompt_skills: None,
                formulas: &content.formulas,
                streaming_source: None,
                tables: Default::default(),
            },
        );
        let end = document.plain("end", 16.0, Font::MONOSPACE, None);
        document.area("math", column![start, md, end].into())
    };
    let redraw = Event::Window(iced::window::Event::RedrawRequested(
        iced::time::Instant::now(),
    ));
    let initial = Default::default();
    let (_, requests) = ui.prepare(view(&initial), Some((redraw, Point::ORIGIN)));
    assert_eq!(requests.len(), 2);
    for request in requests {
        let mut stream = iced_runtime::task::into_stream(transcript.update(request, None, None))
            .ok_or("missing render task")?;
        let Some(iced_runtime::Action::Output(
            result @ Message::FormulaLoaded { image: Some(_), .. },
        )) = stream.next().await
        else {
            return Err("missing rendered formula".into());
        };
        let _ = transcript.update(result, None, None);
    }
    let ready = || view(&transcript.images);
    let (labels, _) = ui.prepare(ready(), None);
    let from = Point::new(10.0, labels.at("begin").ok_or("begin")?.y);
    let to = Point::new(19.0, labels.at("end").ok_or("end")?.y);
    ui.prepare(
        ready(),
        Some((
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            from,
        )),
    );
    ui.prepare(
        ready(),
        Some((Event::Mouse(mouse::Event::CursorMoved { position: to }), to)),
    );
    ui.prepare(
        ready(),
        Some((
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            to,
        )),
    );
    let (_, messages) = ui.prepare(ready(), Some((copy(), to)));
    let [Message::Copy(text)] = messages.as_slice() else {
        return Err("missing selection".into());
    };
    assert_eq!(
        text,
        "egin\n\n能量$E=mc^2$是 energy。\n再看 \\(x_i\\)。\n\nen"
    );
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
