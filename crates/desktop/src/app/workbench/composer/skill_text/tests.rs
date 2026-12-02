use super::*;
use iced::{
    Point, Rectangle, Renderer, Vector,
    advanced::{Layout, Shell, clipboard, layout::Limits, mouse, renderer::Headless, widget::Tree},
    widget::text_editor,
};
use std::sync::Arc;

fn skill() -> Result<Skill, serde_json::Error> {
    serde_json::from_value(
        serde_json::json!({"name":"git-commit","enabled":true,"path":"skills/git-commit", "scope":"user", "description":"Complete instructions for git-commit"}),
    )
}

#[test]
fn file_chips_keep_their_own_paths_through_paste_copy_and_atomic_edits()
-> Result<(), Box<dyn std::error::Error>> {
    let mut draft = DraftText::default();
    let paste = |s: &str| Action::Edit(Edit::Paste(Arc::new(s.into())));
    let legacy = "[.github/PULL_REQUEST_TEMPLATE.md](<.github/PULL_REQUEST_TEMPLATE.md>)";
    let canonical = r"[PULL\_REQUEST\_TEMPLATE.md](.github/PULL_REQUEST_TEMPLATE.md)";
    let other = r"[PULL\_REQUEST\_TEMPLATE.md](%E6%96%87%20%282%29/PULL_REQUEST_TEMPLATE.md)";
    draft.perform(paste(&format!(
        "按照 {legacy} 给我生成一份 pr 正文\n参考 {other} [说明](https://example.org)"
    )));
    assert_eq!(draft.marks.len(), 2);
    assert_eq!(
        draft.text(),
        "按照 \u{2003}PULL_REQUEST_TEMPLATE.md 给我生成一份 pr 正文\n参考 \u{2003}PULL_REQUEST_TEMPLATE.md [说明](https://example.org)"
    );
    let expected =
        format!("按照 {canonical} 给我生成一份 pr 正文\n参考 {other} [说明](https://example.org)");
    assert_eq!(draft.prompt(), expected);
    draft.perform(Action::SelectAll);
    assert_eq!(
        draft.selected_file_source().as_deref(),
        Some(expected.as_str())
    );
    let second = draft.marks[1].start;
    draft.move_to(Cursor {
        position: second,
        selection: None,
    });
    draft.perform(Action::Select(Motion::Right));
    assert_eq!(draft.selected_file_source().as_deref(), Some(other));
    draft.perform(paste("另一份"));
    assert_eq!(draft.marks.len(), 1);
    assert!(draft.prompt().contains(canonical));
    assert!(!draft.prompt().contains(other));
    draft.move_to(Cursor {
        position: draft.marks[0].end(),
        selection: None,
    });
    draft.perform(Action::Edit(Edit::Backspace));
    assert_eq!(
        draft.prompt(),
        "按照  给我生成一份 pr 正文\n参考 另一份 [说明](https://example.org)"
    );
    Ok(())
}

#[test]
fn pasted_mentions_remain_atomic_through_selection_deletion_and_multiline_edits()
-> Result<(), Box<dyn std::error::Error>> {
    let mut draft = DraftText::default();
    let prefix = "先看 ";
    let mention = "$git-commit";
    draft.perform(Action::Edit(Edit::Paste(Arc::new(format!(
        "{prefix}{mention} {mention} $20"
    )))));
    draft.resolve(&[skill()?]);
    assert_eq!(draft.marks.len(), 2);
    let start = Position {
        line: 0,
        column: prefix.len(),
    };
    draft.move_to(Cursor {
        position: start,
        selection: None,
    });
    draft.perform(Action::Edit(Edit::Enter));
    assert_eq!(draft.marks[0].start, Position { line: 1, column: 0 });
    draft.perform(Action::Move(Motion::Right));
    assert_eq!(draft.cursor().position.column, mention.len());
    draft.perform(Action::Select(Motion::Left));
    assert_eq!(draft.selection().as_deref(), Some(mention));
    draft.perform(Action::Edit(Edit::Paste(Arc::new("好".into()))));
    assert_eq!(draft.marks.len(), 1);
    assert_eq!(draft.marks[0].start.column, "好 ".len());
    draft.move_to(Cursor {
        position: draft.marks[0].end(),
        selection: None,
    });
    draft.perform(Action::Edit(Edit::Backspace));
    assert!(draft.marks.is_empty());
    assert_eq!(draft.text(), format!("{prefix}\n好  $20"));
    Ok(())
}

#[tokio::test]
async fn hovering_and_clicking_wrapped_chips_use_the_editor_glyph_bounds()
-> Result<(), Box<dyn std::error::Error>> {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(14.0), Some("tiny-skia"))
        .await
        .ok_or("missing renderer")?;
    for (source, glyph_offset) in [
        ("$git-commit", 2),
        (
            r"[PULL\_REQUEST\_TEMPLATE.md](.github/PULL_REQUEST_TEMPLATE.md)",
            ' '.len_utf8() + 1,
        ),
    ] {
        let mut draft = DraftText::default();
        draft.perform(Action::Edit(Edit::Paste(Arc::new(format!(
            "中文前缀 prefix prefix {source} 完成"
        )))));
        draft.resolve(&[skill()?]);
        for width in [300.0, 110.0] {
            let size = Size::new(width, 96.0);
            let viewport = Rectangle::with_size(size);
            let hit = {
                let field = text_editor(&draft.content)
                    .font(Font::DEFAULT)
                    .size(14)
                    .line_height(Pixels(22.0))
                    .height(Fill)
                    .padding(4)
                    .on_action(Message::Edit);
                let mut editor: Element<'_, Message> = stack![
                    field,
                    draft.chips(Font::DEFAULT, 14., 22., [4., 4.], size.height)
                ]
                .into();
                let mut tree = Tree::new(&editor);
                let widget = editor.as_widget_mut();
                let node = widget.layout(&mut tree, &renderer, &Limits::new(size, size));
                let bounds = {
                    let shaped = draft.layout.as_ref().ok_or("missing chip layout")?.borrow();
                    let mark = &draft.marks[0];
                    shaped
                        .buffer()
                        .layout_runs()
                        .find_map(|run| {
                            run.glyphs
                                .iter()
                                .find(|glyph| glyph.start == mark.start.column + glyph_offset)
                                .map(|glyph| Point::new(glyph.x + glyph.w / 2., run.line_top + 11.))
                        })
                        .ok_or("missing visible chip glyph")?
                };
                let point = Point::new(bounds.x + 4., bounds.y + 4.);
                let layout = Layout::new(&node);
                let mut messages = Vec::new();
                widget.update(
                    &mut tree,
                    &iced::Event::Mouse(mouse::Event::CursorMoved { position: point }),
                    layout,
                    mouse::Cursor::Available(point),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
                assert!(
                    widget
                        .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
                        .is_some(),
                    "chip tooltip missing at width {width}"
                );
                bounds
            };
            draft.perform(Action::Click(hit));
            assert_eq!(draft.cursor().position, draft.marks[0].start);
        }
        draft.perform(Action::Edit(Edit::Delete));
        assert_eq!(draft.text(), "中文前缀 prefix prefix  完成");
    }
    Ok(())
}
