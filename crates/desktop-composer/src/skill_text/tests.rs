use super::*;
use iced::{
    Point, Rectangle, Renderer, Vector,
    advanced::{
        Layout, Shell, clipboard, layout::Limits, mouse, renderer::Headless, text::Paragraph as _,
        widget::Tree,
    },
    widget::text_editor,
};
use std::sync::Arc;

#[test]
fn restored_prompt_preserves_links_and_places_the_caret_after_the_last_chip() {
    let link = r"[修复 \[UI\]](ice-thread://v1/env/other)";
    let text = format!("检查 [main.rs](src/main.rs)\n`{link}` {link}");
    let mut draft = DraftText::default();
    draft.restore_prompt(text.clone());
    assert_eq!(draft.marks.len(), 2);
    assert_eq!(draft.prompt(), text);
    draft.perform(Action::Edit(Edit::Insert('!')));
    assert_eq!(draft.prompt(), format!("{text}!"));
}

fn skill() -> Result<Skill, serde_json::Error> {
    serde_json::from_value(
        serde_json::json!({"name":"git-commit","enabled":true,"path":"skills/git-commit", "scope":"user", "description":"Complete instructions for git-commit"}),
    )
}

fn long_system_skill() -> Result<Skill, serde_json::Error> {
    serde_json::from_value(serde_json::json!({
        "name": "sys-doc",
        "displayName": "System Documentation Generator Extended",
        "enabled": true,
        "path": "system/sys-doc",
        "scope": "system",
        "description": "Generates extended documentation for system APIs"
    }))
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
    assert_eq!(draft.selected_source().as_deref(), Some(expected.as_str()));
    let second = draft.marks[1].start;
    draft.move_to(Cursor {
        position: second,
        selection: None,
    });
    draft.perform(Action::Select(Motion::Right));
    assert_eq!(draft.selected_source().as_deref(), Some(other));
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
    assert_eq!(draft.prompt(), format!("{prefix}{mention} {mention} $20"));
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
    assert_eq!(draft.cursor().position, draft.marks[0].end());
    draft.perform(Action::Select(Motion::Left));
    assert_eq!(draft.selected_source().as_deref(), Some(mention));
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
    assert_eq!(draft.prompt(), format!("{prefix}\n好  $20"));
    Ok(())
}

#[test]
fn undo_restores_selection_references_and_trailing_newlines()
-> Result<(), Box<dyn std::error::Error>> {
    let mut draft = DraftText::default();
    let mut references = Vec::new();
    for c in "abc".chars() {
        draft.edit(Action::Edit(Edit::Insert(c)));
    }
    assert!(draft.restore_edit(false, &mut references));
    assert_eq!(draft.prompt(), "");
    assert!(draft.restore_edit(true, &mut references));
    assert_eq!(draft.prompt(), "abc");
    draft.append_file("src/main.rs".into());
    draft.edit(Action::Edit(Edit::Paste("$git-commit".to_owned().into())));
    draft.resolve(&[skill()?]);
    draft.edit(Action::Edit(Edit::Enter));
    let original = draft.prompt();
    assert_eq!(original, "abc [main.rs](src/main.rs) $git-commit\n");
    draft.edit(Action::SelectAll);
    let cursor = draft.cursor();
    draft.edit(Action::Edit(Edit::Paste("替换".to_owned().into())));
    assert!(draft.restore_edit(false, &mut references));
    assert_eq!(draft.prompt(), original);
    assert_eq!(draft.cursor(), cursor);
    assert_eq!(draft.selected_source(), Some(original.clone()));
    assert!(draft.restore_edit(true, &mut references));
    assert_eq!(draft.prompt(), "替换");
    assert!(draft.restore_edit(false, &mut references));
    draft.edit(Action::Edit(Edit::Insert('新')));
    assert!(!draft.restore_edit(true, &mut references));
    assert_eq!(draft.prompt(), "新");
    Ok(())
}

#[tokio::test]
async fn undoing_recall_restores_the_matching_references_before_sending()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{Composer, Context, Defaults, FollowUpBehavior, Service};
    use ice::orchestration::{ModelSelection, RunStatus, Workspace};
    use ice::prompt_context::{Reference, compose};

    let dir = tempfile::tempdir()?;
    let session = ice_code_server::local::Session::open_with_config(
        dir.path(),
        ice::config::ConfigFile::new(dir.path().join("config.toml")),
    )?;
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), dir.path().into(), "project".into(), None)?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
    };
    workspace.open_thread("t".into(), "p".into(), "thread".into(), model)?;
    let mut review =
        Reference::review("main.rs", "unstaged", "Changes", 2..3, "+3", "+line".into());
    review.set_comment("这一行".into());
    let terminal = Reference::terminal("term", "shell", 1, 1, "output".into());
    let thread = workspace.thread_mut("t")?;
    for (text, reference) in [("代码", &review), ("终端", &terminal)] {
        thread.begin(
            text.into(),
            compose(text, std::slice::from_ref(reference)),
            None,
        )?;
        thread
            .runs
            .last_mut()
            .ok_or("run")?
            .finish(RunStatus::Completed, None);
    }
    let catalog = serde_json::from_value(serde_json::json!({"codex":{
        "instance_id":"codex","display_name":"Codex","driver":"codex","enabled":true,
        "available":true,"installed":true,"checked_at":"",
        "models":[{"slug":"m","name":"Model","is_default":true,"reasoning_efforts":[],"supports_fast":false}]
    }}))?;
    let mut composer = Composer::default();
    composer.select(Some("p"), Some("t"));
    let context = || Context {
        service: Service::Local(&session),
        catalog: Some(&catalog),
        thread: workspace.threads.get("t").map(Arc::as_ref),
        favorites: &[],
        side_chat: false,
        follow_up_behavior: FollowUpBehavior::Steer,
        slash_skills: false,
        title_model: None,
        directory: Some(dir.path()),
        defaults: Defaults::new(&workspace, Some("p")),
    };
    let up = Message::Recall { newer: false };
    let down = Message::Recall { newer: true };
    for (message, text, reference) in [
        (up.clone(), "终端", Some(&terminal)),
        (
            Message::Edit(Action::Edit(Edit::Insert('!'))),
            "终端!",
            Some(&terminal),
        ),
        (Message::Undo, "终端", Some(&terminal)),
        (up, "代码", Some(&review)),
        (Message::Undo, "终端", Some(&terminal)),
        (Message::Undo, "", None),
        (Message::Redo, "终端", Some(&terminal)),
        (Message::Redo, "代码", Some(&review)),
        (down.clone(), "终端", Some(&terminal)),
        (down, "", None),
        (Message::Undo, "终端", Some(&terminal)),
        (Message::Redo, "", None),
        (Message::Undo, "终端", Some(&terminal)),
        (Message::Undo, "代码", Some(&review)),
        (Message::Undo, "终端", Some(&terminal)),
        (Message::Undo, "", None),
    ] {
        let _ = composer.update(message, Some(context()));
        assert_eq!(composer.text(), text);
        assert!(
            composer.current().references.iter().eq(reference),
            "references for {text:?}"
        );
    }
    let _ = composer.append_text("新问题".into());
    let _ = composer.update(Message::Redo, None);
    // Inspect the exact outgoing prompt without running the provider task.
    let _ = composer.update(Message::Send, Some(context()));
    let pending = composer.current().pending.as_ref().ok_or("submission")?;
    assert_eq!(pending.preview.prompt, "新问题");
    Ok(())
}

#[tokio::test]
async fn focused_editor_browses_only_its_thread_and_keeps_edited_drafts()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{Composer, Context, Defaults, FollowUpBehavior, Service, ViewSettings};
    use ice::{
        config::ConfigFile,
        orchestration::{ModelSelection, Run, RunStatus, SteeredMessage, Workspace},
    };
    use ice_code_server::local::Session;
    use ice_ui::{style::Appearance, test_interface::Interface};
    use iced::{
        Event,
        keyboard::{self, Key, Modifiers, key::Named},
    };

    let dir = tempfile::tempdir()?;
    let session =
        Session::open_with_config(dir.path(), ConfigFile::new(dir.path().join("config.toml")))?;
    let mut workspace = Workspace::default();
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
    };
    workspace.add_project("p".into(), dir.path().into(), "project".into(), None)?;
    workspace.open_thread("t".into(), "p".into(), "thread".into(), model.clone())?;
    let thread = workspace.thread_mut("t")?;
    let mut run = Run::new(
        model.clone(),
        Default::default(),
        "first".into(),
        "早先".into(),
        vec![],
    );
    run.finish(RunStatus::Completed, None);
    run.steering.push(SteeredMessage {
        id: "steer".into(),
        receipt: None,
        text: "后来\n补充".into(),
        attachments: vec![],
        created_at: String::new(),
    });
    thread.runs.push(run);
    for (id, prompt) in [
        ("duplicate", "后来\n补充"),
        ("empty", ""),
        ("auto", "自动任务"),
    ] {
        let mut run = Run::new(
            model.clone(),
            Default::default(),
            id.into(),
            prompt.into(),
            vec![],
        );
        if id == "auto" {
            run.scheduled_task = Some(uuid::Uuid::nil());
        }
        run.finish(RunStatus::Completed, None);
        thread.runs.push(run);
    }
    let file = ice::orchestration::Attachment {
        id: uuid::Uuid::new_v4(),
        name: "queued.txt".into(),
        kind: ice::orchestration::AttachmentKind::File,
        bytes: 8,
        mime_type: None,
    };
    for prompt in ["first in queue", "last in queue"] {
        thread.queued.push(ice::orchestration::QueuedRun {
            hold: None,
            run: Run::new(
                model.clone(),
                Default::default(),
                prompt.into(),
                prompt.into(),
                vec![file.clone()],
            ),
            fresh_context: false,
        });
    }
    let thread = &workspace.threads["t"];
    let mut composer = Composer::default();
    composer.select(Some("p"), Some("t"));
    let bindings = ice_desktop_client::keybindings::Keybindings::default();
    let settings = ViewSettings {
        preferences: Default::default(),
        favorite_models: &[],
        keybindings: &bindings,
    };
    let size = Size::new(600., 320.);
    let mut ui = Interface::new(size).await?;
    let mut frame = |composer: &Composer, event| {
        let view = composer.view(
            None,
            Some(thread),
            settings,
            Defaults::new(&workspace, Some("p")),
            size,
            Appearance::Light.colors(),
        );
        ui.prepare(view, event)
    };
    let point = frame(&composer, None)
        .0
        .composer_editor
        .ok_or("editor")?
        .center();
    let mut dispatch = |composer: &mut Composer, event| {
        let (_, messages) = frame(composer, Some((event, point)));
        for message in messages {
            let _ = composer.update(
                message,
                Some(Context {
                    service: Service::Local(&session),
                    catalog: None,
                    thread: Some(thread),
                    favorites: &[],
                    side_chat: false,
                    follow_up_behavior: FollowUpBehavior::Steer,
                    slash_skills: false,
                    title_model: None,
                    directory: Some(dir.path()),
                    defaults: Defaults::new(&workspace, Some("p")),
                }),
            );
        }
    };
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        dispatch(&mut composer, Event::Mouse(event));
    }
    let press = |key: Key, modifiers| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            modifiers,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            text: None,
            repeat: false,
        })
    };
    let up = || press(Key::Named(Named::ArrowUp), Modifiers::empty());
    let down = || press(Key::Named(Named::ArrowDown), Modifiers::empty());
    dispatch(&mut composer, up());
    assert_eq!(composer.text(), "后来\n补充");
    dispatch(&mut composer, up());
    assert_eq!(composer.current().text.cursor().position.line, 0);
    assert_eq!(composer.text(), "后来\n补充");
    dispatch(&mut composer, up());
    assert_eq!(composer.text(), "早先");
    dispatch(&mut composer, down());
    assert_eq!(composer.text(), "后来\n补充");
    dispatch(&mut composer, down());
    assert_eq!(composer.text(), "");
    dispatch(&mut composer, up());
    dispatch(
        &mut composer,
        Event::InputMethod(iced::advanced::input_method::Event::Commit("修改".into())),
    );
    dispatch(&mut composer, up());
    dispatch(&mut composer, up());
    assert_eq!(composer.text(), "后来\n补充修改");
    dispatch(
        &mut composer,
        press(Key::Character("z".into()), Modifiers::COMMAND),
    );
    assert_eq!(composer.text(), "后来\n补充");
    dispatch(
        &mut composer,
        press(Key::Character("y".into()), Modifiers::COMMAND),
    );
    assert_eq!(composer.text(), "后来\n补充修改");

    composer.select(Some("p"), Some("other"));
    let _ = composer.update(Message::Undo, None);
    assert_eq!(composer.text(), "");
    composer.select(Some("p"), Some("t"));
    assert_eq!(composer.text(), "后来\n补充修改");
    let draft_file = dir.path().join("draft.txt");
    composer
        .edit()
        .ok_or("draft")?
        .files
        .push(crate::DraftFile::Selected(draft_file.clone()));
    let reference =
        ice::prompt_context::Reference::terminal("term-1", "shell", 4, 5, "foo\nbar".into());
    let _ = composer.add_reference(reference.clone());
    let stash = || press(Key::Character("s".into()), Modifiers::COMMAND);
    dispatch(&mut composer, stash());
    assert_eq!(composer.stash.len(), 1);
    assert!(composer.current().files.is_empty() && composer.current().references.is_empty());
    assert_eq!(composer.text(), "");
    dispatch(&mut composer, stash());
    assert_eq!(composer.text(), "后来\n补充修改");
    assert_eq!(composer.current().files[0].path(), draft_file);
    assert_eq!(
        composer.current().references,
        std::slice::from_ref(&reference)
    );
    dispatch(&mut composer, stash());
    let _ = composer.append_text("另外一份".into());
    dispatch(&mut composer, stash());
    dispatch(&mut composer, stash());
    assert!(composer.stash_open);
    let original = composer.stash[1].id;
    let _ = composer.update(Message::RestoreStash(original), None);
    assert_eq!(composer.stash.len(), 1);
    assert_eq!(composer.current().references, [reference]);
    let edit_last = || press(Key::Named(Named::ArrowUp), Modifiers::ALT);
    dispatch(&mut composer, edit_last());
    assert_eq!(composer.text(), "last in queue");
    assert!(composer.current().references.is_empty());
    assert!(composer.current().files.is_empty());
    assert_eq!(composer.current().attachment_count(), 1);
    dispatch(
        &mut composer,
        press(Key::Named(Named::Escape), Modifiers::empty()),
    );
    assert_eq!(composer.text(), "后来\n补充修改");
    assert_eq!(composer.current().files[0].path(), draft_file);

    let target = composer.active.clone().ok_or("active thread")?;
    let queued = thread.queued[1].run.id;
    dispatch(&mut composer, edit_last());
    let _ = composer.update(Message::RemoveRetained(file.id), None);
    assert_eq!(composer.current().attachment_count(), 0);
    dispatch(
        &mut composer,
        Event::InputMethod(iced::advanced::input_method::Event::Commit("!".into())),
    );
    dispatch(
        &mut composer,
        press(Key::Named(Named::Enter), Modifiers::empty()),
    );
    assert_eq!(composer.current().queue_request, Some(queued));
    let _ = composer.update(
        Message::QueueUpdated {
            target: target.clone(),
            queued,
            result: Err("delivery started".into()),
        },
        None,
    );
    assert_eq!(composer.text(), "last in queue!");
    assert!(composer.current().queue_edit.is_some());
    dispatch(
        &mut composer,
        press(Key::Named(Named::Enter), Modifiers::empty()),
    );
    composer.select(Some("p"), Some("other"));
    let _ = composer.update(
        Message::QueueUpdated {
            target,
            queued,
            result: Ok(()),
        },
        None,
    );
    assert_eq!(composer.text(), "");
    composer.select(Some("p"), Some("t"));
    assert_eq!(composer.text(), "后来\n补充修改");
    assert_eq!(composer.current().files[0].path(), draft_file);
    Ok(())
}

#[tokio::test]
async fn vertical_arrows_reach_the_edges_only_after_the_last_visual_step()
-> Result<(), Box<dyn std::error::Error>> {
    let mut ui = ice_ui::test_interface::Interface::new(Size::new(640.0, 160.0)).await?;
    let mut draft = DraftText::default();
    let text = "正常来说按向上的方向键跳到最前面";
    draft.perform(Action::Edit(Edit::Paste(Arc::new(text.into()))));
    ui.prepare(
        text_editor(&draft.content).on_action(Message::Edit).into(),
        None,
    );
    let end = draft.cursor().position;
    draft.perform(Action::Move(Motion::Up));
    assert_eq!(draft.cursor().position, Position { line: 0, column: 0 });
    draft.perform(Action::Move(Motion::Down));
    assert_eq!(draft.cursor().position, end);
    draft.perform(Action::Select(Motion::Up));
    assert_eq!(draft.selection().as_deref(), Some(text));
    draft.perform(Action::Select(Motion::Down));
    assert_eq!(draft.cursor().position, end);
    assert!(draft.selection().is_none());

    ui.viewport.width = 100.0;
    ui.prepare(
        text_editor(&draft.content).on_action(Message::Edit).into(),
        None,
    );
    draft.perform(Action::Move(Motion::Up));
    let wrapped = draft.cursor().position;
    assert_eq!(wrapped.line, 0);
    assert!(
        wrapped.column > 0 && wrapped.column < end.column,
        "{wrapped:?}"
    );
    assert_eq!(draft.prompt(), text);

    draft.perform(Action::SelectAll);
    draft.perform(Action::Edit(Edit::Paste(Arc::new("abcd\nxy".into()))));
    ui.prepare(
        text_editor(&draft.content).on_action(Message::Edit).into(),
        None,
    );
    draft.perform(Action::Move(Motion::Up));
    assert_eq!(draft.cursor().position, Position { line: 0, column: 2 });
    draft.perform(Action::Move(Motion::Up));
    assert_eq!(draft.cursor().position, Position { line: 0, column: 0 });
    Ok(())
}

#[tokio::test]
async fn long_system_skill_display_name_fits_within_pill_bounds_without_clipping()
-> Result<(), Box<dyn std::error::Error>> {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(14.0), Some("tiny-skia"))
        .await
        .ok_or("missing renderer")?;
    let skill = long_system_skill()?;
    let label = format_skill_display_name(&skill);
    let mut draft = DraftText::default();
    draft.insert_skill(Position { line: 0, column: 0 }, skill);
    assert_eq!(draft.prompt(), "$sys-doc ");

    let size = Size::new(600.0, 96.0);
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
    let _ = editor
        .as_widget_mut()
        .layout(&mut tree, &renderer, &Limits::new(size, size));

    let shaped = draft.layout.as_ref().ok_or("missing chip layout")?.borrow();
    let mark = &draft.marks[0];
    let run = shaped
        .buffer()
        .layout_runs()
        .next()
        .ok_or("missing layout run")?;
    let (_, mark_width) = run
        .highlight(
            cosmic_text::Cursor::new(0, mark.start.column),
            cosmic_text::Cursor::new(0, mark.end().column),
        )
        .ok_or("missing skill highlight")?;
    let pill_width = mark_width + 2.0;

    let label_paragraph = <Renderer as iced::advanced::text::Renderer>::Paragraph::with_text(
        iced::advanced::text::Text {
            content: &label,
            bounds: Size::INFINITE,
            size: Pixels(14.0),
            line_height: Pixels(22.0).into(),
            font: Font::DEFAULT,
            align_x: iced::alignment::Horizontal::Left.into(),
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        },
    );
    let required_width = (14.0 * 0.84) + 3.0 + label_paragraph.min_width() + 6.0;
    assert!(
        pill_width >= required_width,
        "skill pill width {pill_width:.2}px is narrower than required {required_width:.2}px for label `{label}`"
    );
    Ok(())
}

#[tokio::test]
async fn hovering_and_clicking_wrapped_chips_use_the_editor_glyph_bounds()
-> Result<(), Box<dyn std::error::Error>> {
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(14.0), Some("tiny-skia"))
        .await
        .ok_or("missing renderer")?;
    for (source, glyph_offset) in [
        ("$git-commit", SKILL_PREFIX.len() + 1),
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
