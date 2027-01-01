use iced::{
    Element, Event, Font, Pixels, Point, Rectangle, Renderer, Size,
    advanced::{
        Shell, clipboard,
        layout::{Layout, Limits},
        mouse,
        renderer::{self, Headless},
        widget::{Id, Tree},
    },
};

use super::*;

pub(super) use ice_ui::test_interface::{Interface, Labels};

// Iced shares a font database across renderers. Finish loading it before
// comparing frames so another test cannot change glyph metrics mid-test.
fn load_desktop_fonts() -> Result<(), &'static str> {
    static LOADED: std::sync::OnceLock<Result<(), &'static str>> = std::sync::OnceLock::new();
    *LOADED.get_or_init(|| {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .map_err(|_| "Could not load desktop fonts")?;
        for font in shadcn_iced::font::all() {
            fonts.load_font(font);
        }
        Ok(())
    })
}

#[tokio::test]
async fn handoff_shows_the_original_command_and_keeps_the_unsent_draft()
-> Result<(), Box<dyn std::error::Error>> {
    use export::Event as Handoff;
    use uuid::Uuid;

    let dir = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(dir.path());
    let mut state = Backend::default();
    state.session = Some(Session::open_with_config(
        dir.path(),
        ice::config::ConfigFile::new(dir.path().join("config.toml")),
    )?);
    state
        .workspace
        .add_project("p".into(), dir.path().into(), "Project".into(), None)?;
    state.workspace.open_thread(
        "t".into(),
        "p".into(),
        "Conversation".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let native = Uuid::new_v4();
    let handoff = Uuid::new_v4();
    let thread = state.workspace.thread_mut("t")?;
    thread.begin("a".into(), "A".into(), None)?;
    thread.runs[0].finish(ice::orchestration::RunStatus::Completed, None);
    thread.native_id = Some(native.to_string());
    let mut wb = Workbench::default();
    let _ = wb.select(
        state.workspace.projects["p"].clone(),
        Some("t".into()),
        &state,
    );
    let _ = wb.composer.seed_and_send("draft".into(), vec![], None);
    state.workspace.thread_mut("t")?.metadata.native_handoff_id = Some(handoff);
    let _ = wb.sync(&state);
    let mut ui = Interface::new(Size::new(1100.0, 720.0)).await?;
    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let wt = i18n::workbench();
    assert!(labels.at(wt.handoff_command).is_some());
    assert!(labels.at(wt.handoff_reclaim).is_some());
    let _ = wb.update(
        Message::Composer(composer::Message::Send),
        &state,
        &mut settings,
    );
    assert!(wb.composer.pending().is_none());
    let _ = wb.update_export(Handoff::ShowCommand(Uuid::new_v4()), &state);
    assert!(wb.export.is_none());
    let _ = wb.update_export(Handoff::ShowCommand(handoff), &state);
    assert!(
        matches!(wb.export, Some(export::Dialog::Ready { native_id, handoff: true, .. }) if native_id == native)
    );
    let _ = wb.update_export(Handoff::Close, &state);
    state.workspace.thread_mut("t")?.metadata.native_handoff_id = None;
    let _ = wb.sync(&state);
    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(labels.at(wt.handoff_reclaim).is_none());
    assert_eq!(wb.composer.draft_prompt(), "draft");
    state
        .session
        .take()
        .ok_or("missing session")?
        .shutdown()
        .await;
    Ok(())
}

#[tokio::test]
async fn restoring_an_unconfirmed_follow_up_never_sends_or_overwrites_new_typing()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{RunStatus, SteerReceipt, SteeredMessage};
    use iced::futures::StreamExt;
    let dir = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(dir.path());
    let mut state = Backend::default();
    state
        .workspace
        .add_project("p".into(), dir.path().into(), "P".into(), None)?;
    state.workspace.open_thread(
        "t".into(),
        "p".into(),
        "T".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("t")?;
    thread.begin("m".into(), "hello".into(), None)?;
    let run = &mut thread.runs[0];
    let run_id = run.id;
    run.record_steering(SteeredMessage {
        id: "f".into(),
        receipt: Some(SteerReceipt::Submitted),
        text: "check\nagain".into(),
        attachments: vec![],
        created_at: run.requested_at.clone(),
    });
    run.finish(RunStatus::Interrupted, None);
    let mut wb = Workbench::default();
    let _ = wb.select(
        state.workspace.projects["p"].clone(),
        Some("t".into()),
        &state,
    );
    let Action::Task(task) = wb.update(
        Message::Transcript(transcript::Message::RestoreFollowUp {
            thread_id: "t".into(),
            run_id,
            message_id: "f".into(),
        }),
        &state,
        &mut settings,
    ) else {
        return Err("expected a draft preparation task".into());
    };
    let mut actions = iced_runtime::task::into_stream(task).ok_or("no draft task")?;
    let Some(iced_runtime::Action::Output(restored)) = actions.next().await else {
        return Err("missing draft".into());
    };
    let _ = wb.composer.append_text("new typing".into());
    let _ = wb.update(restored.clone(), &state, &mut settings);
    assert_eq!(wb.composer.draft_prompt(), "new typing");
    let _ = wb.composer.seed_and_send(String::new(), vec![], None);
    let _ = wb.update(restored, &state, &mut settings);
    assert_eq!(wb.composer.draft_prompt(), "check\nagain");
    assert!(wb.composer.pending().is_none());
    Ok(())
}

#[tokio::test]
async fn worktree_draft_and_delayed_fork_stay_with_their_origin()
-> Result<(), Box<dyn std::error::Error>> {
    use checkout::Event as Choice;
    let dir = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(dir.path());
    let mut state = Backend::default();
    state.remote_access.worktree = true;
    state.remote_access.fork = true;
    state
        .workspace
        .add_project("p".into(), dir.path().into(), "Project".into(), None)?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "test".into(),
    };
    state
        .workspace
        .open_thread("source".into(), "p".into(), "Chat".into(), model.clone())?;
    let project = state.workspace.projects["p"].clone();
    let mut wb = Workbench::default();
    let _ = wb.select(project.clone(), None, &state);
    let mut ui = Interface::new(Size::new(1100.0, 720.0)).await?;
    let _ = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    for event in [
        Choice::Open,
        Choice::Independent(true),
        Choice::Base("main".into()),
        Choice::Branch(" ice/demo ".into()),
    ] {
        let _ = wb.update(Message::Checkout(event), &state, &mut settings);
    }
    let _ = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    state.remote_access.worktree = false;
    let _ = wb.update_checkout(Choice::Confirm, &state);
    assert!(wb.checkout.is_some());
    state.remote_access.worktree = true;
    let _ = wb.update_checkout(Choice::Confirm, &state);
    assert_eq!(wb.draft_checkout(&state, "p"), (true, "main", "ice/demo"));

    for (target, leave) in [("first", true), ("second", false)] {
        let _ = wb.select(project.clone(), Some("source".into()), &state);
        let _ = wb.composer.seed_and_send("kept draft".into(), vec![], None);
        let _ = wb.update(
            Message::ThreadActions(thread_actions::Message::ForkFinished {
                source: "source".into(),
                point: ice::client::ForkPoint::BeforeRun {
                    run_id: uuid::Uuid::new_v4(),
                },
                result: Ok((
                    target.into(),
                    Some(thread_actions::EditDraft {
                        project: "p".into(),
                        prompt: "first\nsecond".into(),
                        files: Vec::new(),
                    }),
                )),
            }),
            &state,
            &mut settings,
        );
        assert_eq!(wb.thread.as_deref(), Some("source"));
        assert_eq!(wb.composer.draft_prompt(), "kept draft");
        if leave {
            let _ = wb.select(project.clone(), None, &state);
            assert_eq!(wb.draft_checkout(&state, "p"), (true, "main", "ice/demo"));
        }
        state
            .workspace
            .open_thread(target.into(), "p".into(), target.into(), model.clone())?;
        let _ = wb.sync(&state);
        assert_eq!(wb.thread.as_deref(), (!leave).then_some(target));
        assert!(wb.pending_fork.is_none());
        if leave {
            let _ = wb.select(project.clone(), Some(target.into()), &state);
        }
        assert_eq!(wb.composer.draft_prompt(), "first\nsecond");
        assert!(wb.composer.pending().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn rollback_needs_a_checked_head_an_empty_draft_and_separate_confirmation()
-> Result<(), Box<dyn std::error::Error>> {
    use checkout::Event as Choice;
    use ice::client::{ForkPoint, RollbackTarget};
    use ice::orchestration::RunStatus;

    let dir = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(dir.path());
    let mut state = Backend::default();
    state.remote_access.fork = true;
    state.remote_access.edit_from_here = true;
    state.remote_access.rollback = true;
    let ws = &mut state.workspace;
    ws.add_project("p".into(), dir.path().into(), "Project".into(), None)?;
    ws.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = ws.thread_mut("t")?;
    thread.begin("first".into(), "Original".into(), None)?;
    thread.runs[0].finish(RunStatus::Completed, None);
    let run_id = thread.runs[0].id;
    let target = RollbackTarget {
        before_run_id: run_id,
        expected_last_run_id: run_id,
    };
    let mut wb = Workbench::default();
    let _ = wb.select(
        state.workspace.projects["p"].clone(),
        Some("t".into()),
        &state,
    );
    let open = Message::Transcript(transcript::Message::Fork {
        thread_id: "t".into(),
        point: ForkPoint::BeforeRun { run_id },
    });
    let _ = wb.update(open.clone(), &state, &mut settings);
    let _ = wb.update_checkout(Choice::AskRollback, &state);
    let _ = wb.update_checkout(Choice::ConfirmRollback, &state);
    assert!(wb.thread_actions.forking.is_empty());
    let checked = Choice::Checked {
        source: "t".into(),
        target,
        available: true,
    };
    let _ = wb.update_checkout(checked.clone(), &state);
    let _ = wb.update_checkout(Choice::ConfirmRollback, &state);
    assert!(wb.thread_actions.forking.is_empty());
    let _ = wb.composer.seed_and_send("existing".into(), vec![], None);
    let _ = wb.update_checkout(Choice::AskRollback, &state);
    let _ = wb.update_checkout(Choice::ConfirmRollback, &state);
    assert!(wb.thread_actions.forking.is_empty());
    assert_eq!(wb.composer.draft_prompt(), "existing");
    let _ = wb.composer.seed_and_send(String::new(), vec![], None);
    let _ = wb.update_checkout(Choice::AskRollback, &state);
    let mut ui = Interface::new(Size::new(1100.0, 720.0)).await?;
    let _ = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let mut changed = state.workspace.clone();
    let thread = changed.thread_mut("t")?;
    thread.begin("new".into(), "New prompt".into(), None)?;
    thread.runs[1].finish(RunStatus::Completed, None);
    std::mem::swap(&mut changed, &mut state.workspace);
    let _ = wb.update_checkout(Choice::ConfirmRollback, &state);
    assert!(wb.thread_actions.forking.is_empty());
    std::mem::swap(&mut changed, &mut state.workspace);
    let _ = wb.update_checkout(Choice::Cancel, &state);
    let _ = wb.update(open, &state, &mut settings);
    let _ = wb.update_checkout(checked, &state);
    let _ = wb.update_checkout(Choice::AskRollback, &state);
    assert!(wb.thread_actions.forking.is_empty());
    let _ = wb.update_checkout(Choice::ConfirmRollback, &state);
    assert!(wb.thread_actions.forking.contains("t"));
    assert!(wb.checkout.as_ref().is_some_and(|dialog| dialog.reverting));
    Ok(())
}

#[tokio::test]
async fn late_command_updates_keep_the_live_indicator_after_the_reply()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{Activity, ActivityKind, ActivityStatus, RunStatus};

    let mut workspace = Workspace::default();
    workspace.add_project(
        "project".into(),
        std::env::current_dir()?,
        "Project".into(),
        None,
    )?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Run checks".into(), None)?;
    let command = |name: &str, status| Activity {
        id: name.into(),
        kind: ActivityKind::Command,
        title: name.into(),
        status,
        detail: None,
        read_paths: Vec::new(),
    };
    let run = &mut thread.runs[0];
    run.start();
    run.record_activity(command("older", ActivityStatus::Running));
    run.update_reply("progress".into(), "Checking the next case", true);
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer: <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
            .await
            .ok_or("renderer")?,
        viewport: Size::new(800.0, 700.0),
    };
    let transcript = transcript::Transcript::default();
    let empty_ws = Workspace::default();
    let mut frame = |thread: &Thread| {
        ui.prepare(
            transcript.view(
                transcript::Conversation {
                    workspace: &empty_ws,
                    providers: None,
                    thread: Some(thread),
                    pending: None,
                    cached_skills: Vec::new(),
                    citation: None,
                    side_chat_embedded: false,
                },
                None,
                Appearance::Light.colors(),
                Default::default(),
                transcript::MessageColumn {
                    left: 0.0,
                    width: 760.0,
                },
                transcript::ForkButton::Hidden,
            ),
            None,
        )
        .0
    };

    let labels = frame(thread);
    let reply = labels.at("Checking the next case").ok_or("reply")?;
    assert!(labels.at("Ran 1 command").ok_or("historical group")?.y < reply.y);
    assert!(labels.at("Working…").ok_or("tail indicator")?.y > reply.y);
    assert!(labels.at("Running older").is_none());

    thread.runs[0].record_activity(command("newer", ActivityStatus::Running));
    for (name, status) in [
        ("newer", ActivityStatus::Running),
        ("newer", ActivityStatus::Completed),
        ("older", ActivityStatus::Completed),
    ] {
        thread.runs[0].record_activity(command(name, status));
        let labels = frame(thread);
        assert!(labels.at("Running newer").ok_or("latest command")?.y > reply.y);
        assert!(labels.at("Running older").is_none());
        assert!(labels.at("Working…").is_none());
    }
    thread.runs[0].finish(RunStatus::Completed, None);
    let labels = frame(thread);
    assert!(labels.at("Running newer").is_none());
    assert_eq!(
        labels
            .text
            .iter()
            .filter(|(s, _)| s == "Ran 1 command")
            .count(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn expanded_tool_rows_follow_the_summary_font_size() -> Result<(), Box<dyn std::error::Error>>
{
    use ice::orchestration::{Activity, ActivityKind, ActivityStatus, RunStatus};
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), std::env::current_dir()?, "Project".into(), None)?;
    workspace.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("t")?;
    thread.begin("m".into(), "Run checks".into(), None)?;
    let run = &mut thread.runs[0];
    run.record_activity(Activity {
        id: "cmd".into(),
        kind: ActivityKind::Command,
        title: "cargo check".into(),
        status: ActivityStatus::Completed,
        detail: Some("Build finished".into()),
        read_paths: vec![],
    });
    run.finish(RunStatus::Completed, None);
    let run_id = run.id;
    let thread = workspace.threads.get("t").ok_or("missing thread")?;
    let mut transcript = transcript::Transcript::default();
    for key in [
        transcript::Disclosure::Work(run_id, 0),
        transcript::Disclosure::Activity(run_id, "cmd".into()),
    ] {
        let _ = transcript.update(transcript::Message::Toggle(key), Some(thread), None);
    }
    let mut ui = Interface::new(Size::new(800.0, 700.0)).await?;
    let mut previous_output_width = 0.0;
    for size in [8, 10, 24] {
        let mut prefs = settings::Preferences::default();
        prefs.typography.chat_size = size;
        let labels = ui
            .prepare(
                transcript.view(
                    transcript::Conversation {
                        workspace: &workspace,
                        providers: None,
                        thread: Some(thread),
                        pending: None,
                        cached_skills: Vec::new(),
                        citation: None,
                        side_chat_embedded: false,
                    },
                    None,
                    Appearance::Light.colors(),
                    prefs,
                    transcript::MessageColumn {
                        left: 0.0,
                        width: 760.0,
                    },
                    transcript::ForkButton::Hidden,
                ),
                None,
            )
            .0;
        let summary = labels.text_bounds("Ran 1 command").ok_or("summary")?;
        for label in ["cargo check", "Output"] {
            assert_eq!(
                labels.text_bounds(label).ok_or("expanded row")?.height,
                summary.height
            );
        }
        let output_width = labels
            .text_bounds("Build finished")
            .ok_or("command output")?
            .width;
        assert!(output_width > previous_output_width);
        previous_output_width = output_width;
    }
    Ok(())
}

#[tokio::test]
async fn sent_image_gallery_opens_the_clicked_original_and_skips_other_files()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::{
        config::ConfigFile,
        orchestration::{Attachment, AttachmentKind},
    };
    let directory = tempfile::tempdir()?;
    let session = Session::open_with_config(
        &directory.path().join("userdata"),
        ConfigFile::new(directory.path().join("config.toml")),
    )?;
    let mut workspace = Workspace::default();
    workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    let mut attachments = Vec::new();
    for (name, kind) in [
        ("first.png", AttachmentKind::Image),
        ("notes.txt", AttachmentKind::File),
        ("second.png", AttachmentKind::Image),
        ("third.png", AttachmentKind::Image),
    ] {
        let file = Attachment {
            id: uuid::Uuid::new_v4(),
            name: name.into(),
            kind,
            bytes: 1,
            mime_type: None,
        };
        if file.kind == AttachmentKind::Image {
            let original = session.attachment_file(&file).ok_or("original")?;
            std::fs::create_dir_all(original.parent().ok_or("parent")?)?;
            image::RgbImage::from_pixel(80, 40, image::Rgb([20, 150, 90])).save(&original)?;
            if name == "first.png" {
                image::RgbImage::new(40, 20)
                    .save(session.attachment_preview(&file).ok_or("thumbnail")?)?;
            }
        }
        attachments.push(file);
    }
    thread.begin_with_attachments(
        "prompt".into(),
        String::new(),
        attachments,
        None,
        Default::default(),
    )?;
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(800.0, 700.0),
    };
    let transcript = transcript::Transcript::default();
    let empty_ws = Workspace::default();
    let view = || {
        transcript.view(
            transcript::Conversation {
                workspace: &empty_ws,
                providers: None,
                thread: Some(thread),
                pending: None,
                cached_skills: Vec::new(),
                citation: None,
                side_chat_embedded: false,
            },
            Some(session.attachment_storage()),
            Appearance::Light.colors(),
            Default::default(),
            transcript::MessageColumn {
                left: 0.0,
                width: 760.0,
            },
            transcript::ForkButton::Hidden,
        )
    };
    let (layout, _) = ui.prepare(view(), None);
    let notes = layout
        .at("notes.txt")
        .ok_or("missing non-image attachment")?;
    let mut thumbnails = layout
        .focusable
        .iter()
        .filter(|point| point.y > notes.y + 30.0)
        .copied();
    let second = thumbnails.next().ok_or("missing second thumbnail")?;
    let third = thumbnails.next().ok_or("missing third thumbnail")?;
    assert!(second.x < third.x && (second.y - third.y).abs() < 1.0);
    let clicked: Vec<_> = [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ]
    .into_iter()
    .flat_map(|event| ui.prepare(view(), Some((Event::Mouse(event), second))).1)
    .collect();
    let selection = clicked
        .into_iter()
        .find_map(|msg| match msg {
            transcript::Message::Inspect(selection) => Some(selection),
            _ => None,
        })
        .ok_or("thumbnail did not open")?;
    let mut wb = Workbench::default();
    let _ = wb.open_gallery(selection, gallery::Origin::Main);
    for (event, name) in [
        (None, "second.png"),
        (Some(true), "third.png"),
        (Some(true), "first.png"),
        (Some(false), "third.png"),
        (Some(false), "second.png"),
    ] {
        if let Some(forward) = event {
            let _ = wb.update_gallery(gallery::Event::Step(forward));
        }
        let selection = &wb.gallery.as_ref().ok_or("closed gallery")?.selection;
        assert_eq!(selection.items.len(), 3);
        let item = selection.current().ok_or("missing image")?;
        assert_eq!(item.name, name);
        assert!(matches!(&item.source, gallery::Source::Attachment(path) if path.ends_with(name)));
    }
    let active = wb.gallery.as_ref().ok_or("closed gallery")?;
    let pixels = image::RgbaImage::from_fn(800, 700, |x, _| {
        if x % 2 == 0 {
            image::Rgba([255; 4])
        } else {
            image::Rgba([0, 0, 0, 255])
        }
    });
    let backdrop = gallery::blur(iced::window::Screenshot::new(
        pixels.into_raw(),
        Size::new(800, 700),
        1.0,
    ))
    .ok_or("missing blurred backdrop")?;
    let _ = wb.update_gallery(gallery::Event::Backdrop(active.request, Some(backdrop)));
    let settings = Settings::load_for_test(directory.path());
    let state = Backend::default();
    let (layout, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(layout.at("second.png (2/3)").is_some());
    let rendered = ui
        .renderer
        .screenshot(Size::new(800, 700), 1.0, iced::Color::WHITE);
    let pixel = |x: usize, y: usize| &rendered[(y * 800 + x) * 4..(y * 800 + x) * 4 + 4];
    assert_eq!(pixel(400, 330), &[20, 150, 90, 255]);
    assert_eq!(pixel(100, 150), pixel(101, 150));
    assert!((15..90).contains(&pixel(100, 150)[0]));
    let next = layout
        .focusable
        .iter()
        .copied()
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .ok_or("missing next button")?;
    let mut settings = settings;
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let (_, messages) = ui.prepare(
            wb.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), next)),
        );
        for message in messages {
            let _ = wb.update(message, &state, &mut settings);
        }
    }
    let (layout, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(layout.at("third.png (3/3)").is_some());
    let back = layout.at("Back").ok_or("missing back button")?;
    let events: Vec<_> = [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ]
    .into_iter()
    .flat_map(|event| {
        ui.prepare(
            wb.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), back)),
        )
        .1
    })
    .collect();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Message::Gallery(gallery::Event::Close)))
    );
    for event in events {
        if let Message::Gallery(event) = event {
            let _ = wb.update_gallery(event);
        }
    }
    assert!(!wb.gallery_open());
    Ok(())
}

#[tokio::test]
async fn stop_button_paints_a_white_square_on_a_red_circle()
-> Result<(), Box<dyn std::error::Error>> {
    for backend in ["tiny-skia", "cpui"] {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some(backend))
            .await
            .ok_or_else(|| format!("missing {backend} renderer"))?;
        assert_eq!(renderer.name(), backend);
        check_stop_button_pixels(renderer)?;
    }
    Ok(())
}

fn check_stop_button_pixels(mut renderer: Renderer) -> Result<(), Box<dyn std::error::Error>> {
    use composer::primary_action::PrimaryAction;
    use iced::advanced::Renderer as _;

    let size = Size::new(32.0, 32.0);
    let viewport = Rectangle::with_size(size);
    let mut view = PrimaryAction::Stop.button("Stop generation".into(), Some(()));
    let mut tree = Tree::new(&view);
    let widget = view.as_widget_mut();
    let node = widget.layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
    renderer.reset(viewport);
    widget.draw(
        &tree,
        &mut renderer,
        &Appearance::Light.theme(),
        &renderer::Style::default(),
        Layout::new(&node),
        mouse::Cursor::Unavailable,
        &viewport,
    );
    let frame = image::RgbaImage::from_raw(
        32,
        32,
        renderer.screenshot(Size::new(32, 32), 1.0, iced::Color::WHITE),
    )
    .ok_or("invalid screenshot")?;
    assert_eq!(frame.get_pixel(0, 0).0, [255; 4]);
    assert_eq!(frame.get_pixel(16, 16).0, [255; 4]);
    for (x, y) in [(9, 16), (16, 9), (23, 16), (16, 23)] {
        let [red, green, blue, _] = frame.get_pixel(x, y).0;
        assert!(
            red.saturating_sub(green.max(blue)) > 70,
            "expected red at ({x}, {y})"
        );
    }
    Ok(())
}

#[tokio::test]
async fn turn_changes_appear_after_settlement_and_dispatch_controls_follow_the_active_turn()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{Activity, ActivityKind, ActivityStatus, ProviderModel};
    use ice::provider::{ProviderCatalog, ProviderDriver};
    let dir = tempfile::tempdir()?;
    let mut state = Backend::default();
    let mut settings = Settings::load_for_test(dir.path());
    settings.preferences.show_details = false;
    state
        .workspace
        .add_project("p".into(), dir.path().into(), "Console".into(), None)?;
    state.workspace.open_thread(
        "t".into(),
        "p".into(),
        "Update pricing".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "astra".into(),
        },
    )?;
    state.providers = Some(
        [(
            "codex".into(),
            ProviderCatalog {
                instance_settings: None,
                instance_id: "codex".into(),
                display_name: "Codex".into(),
                driver: ProviderDriver::Codex,
                enabled: true,
                command: None,
                project_enabled: Default::default(),
                custom_models: vec![],
                runtime: Default::default(),
                installed: true,
                available: true,
                checked_at: String::new(),
                error: None,
                models: vec![ProviderModel {
                    slug: "astra".into(),
                    name: "GPT-6.2-Astra".into(),
                    is_default: true,
                    reasoning_efforts: vec!["high".into()],
                    default_reasoning_effort: Some("high".into()),
                    fast_service_tier: None,
                    supports_fast: false,
                }],
            },
        )]
        .into(),
    );
    let thread = state.workspace.thread_mut("t")?;
    thread.begin("m".into(), "查看价格设置".into(), None)?;
    let run = thread.runs.last_mut().ok_or("run")?;
    run.update_reply(
        "r".into(),
        "关键在后端。即使是同一模型，也需要保存每次请求的价格版本。",
        true,
    );
    run.record_activity(Activity {
        id: "cmd".into(),
        kind: ActivityKind::Command,
        status: ActivityStatus::Running,
        title: r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -Command "rg pricing src""#
            .into(),
        detail: None,
        read_paths: vec![],
    });
    run.diff = Some(["docs/pricing.md", "frontend/src/components/console/Pricing.tsx"].map(|path|
        format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-old\n+new\n")
    ).concat().into());
    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let _ = wb.composer.update(
        composer::Message::Edit(iced::widget::text_editor::Action::Edit(
            iced::widget::text_editor::Edit::Paste(std::sync::Arc::new(
                "把价格版本也展示出来。".into(),
            )),
        )),
        None,
    );
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1056.0, 560.0),
    };
    for (width, size) in [(1056.0, 11), (850.0, 24), (850.0, 8)] {
        ui.viewport.width = width;
        settings.preferences.typography.input_size = size;
        let labels = ui
            .prepare(wb.view(&state, &settings, ui.viewport, false), None)
            .0;
        assert!(labels.at("Running rg pricing src").is_some());
        for label in ["Open diff", "pricing.md", "Pricing.tsx"] {
            assert!(
                labels.at(label).is_none(),
                "premature turn summary: {label}"
            );
        }
        let bounds = |id| {
            labels
                .containers
                .get(&Id::from(id))
                .ok_or("missing control")
        };
        assert!(!labels.containers.contains_key(&Id::from("composer-stop")));
        let send = bounds("composer-send")?;
        assert_eq!(send.size(), Size::new(32.0, 32.0));
        let model = bounds("composer-model")?;
        let attach = bounds("composer-attach")?;
        let shell = bounds("composer-shell")?;
        assert!(attach.x - shell.x < 20.0);
        assert!(model.x > attach.x + attach.width);
        let action_gap = send.x - (model.x + model.width);
        assert!((0.0..=8.0).contains(&action_gap));
        assert!(shell.x + shell.width - (send.x + send.width) < 20.0);
        if width == 1056.0 {
            assert!(labels.at("6.2 Astra").is_some());
        }
        assert!(send.x + send.width < width);
        let point = send.center();
        for alternate in [false, true, false] {
            wb.set_modifiers(if alternate {
                iced::keyboard::Modifiers::COMMAND
            } else {
                iced::keyboard::Modifiers::empty()
            });
            let mut emitted = Vec::new();
            for event in [
                mouse::Event::CursorMoved { position: point },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                emitted.extend(
                    ui.prepare(
                        wb.view(&state, &settings, ui.viewport, false),
                        Some((Event::Mouse(event), point)),
                    )
                    .1,
                );
            }
            assert!(emitted.iter().any(|message| matches!(
                (message, alternate),
                (Message::Composer(composer::Message::SendAlternate), true)
                    | (Message::Composer(composer::Message::Send), false)
            )));
        }
    }
    let _ = wb.composer.update(
        composer::Message::Edit(iced::widget::text_editor::Action::SelectAll),
        None,
    );
    let _ = wb.composer.update(
        composer::Message::Edit(iced::widget::text_editor::Action::Edit(
            iced::widget::text_editor::Edit::Delete,
        )),
        None,
    );
    let layout = ui
        .prepare(wb.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(layout.containers.contains_key(&Id::from("composer-stop")));
    assert!(!layout.containers.contains_key(&Id::from("composer-send")));
    let editor = layout.composer_editor.ok_or("composer editor")?;
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        ui.prepare(
            wb.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), editor.center())),
        );
    }
    let thread = state.workspace.thread_mut("t")?;
    thread.start_run()?;
    let active = thread.runs.last_mut().ok_or("run")?;
    active.provider_turn_id = Some("native".into());
    let retry = ice::orchestration::ProviderRetry {
        attempt: 2,
        max_attempts: Some(5),
        reason: ice::orchestration::RetryReason::StreamClosed,
    };
    active.record_activity(Activity {
        id: "retry".into(),
        kind: ActivityKind::ProviderRetry(retry),
        status: ActivityStatus::Running,
        title: "Provider retry".into(),
        detail: None,
        read_paths: vec![],
    });
    let _ = wb.sync(&state);
    let layout = ui
        .prepare(wb.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(
        layout
            .at("Retrying provider (2/5) · Stream closed before the response completed.")
            .is_some()
    );
    let thread = state.workspace.thread_mut("t")?;
    let active = thread.runs.last_mut().ok_or("run")?;
    active.activities.last_mut().ok_or("retry")?.status = ActivityStatus::Completed;
    active.record_activity(Activity {
        id: "compact".into(),
        kind: ActivityKind::Compaction,
        status: ActivityStatus::Running,
        title: "Compacting context".into(),
        detail: None,
        read_paths: vec![],
    });
    let target_id = active.id;
    let mut waiting = ice::orchestration::Run::new(
        active.model.clone(),
        active.options.clone(),
        "waiting".into(),
        "Price".into(),
        vec![],
    );
    waiting.steer_when_ready_run_id = Some(target_id);
    let queued_id = waiting.id;
    thread.queued.push(ice::orchestration::QueuedRun {
        hold: None,
        run: waiting,
        fresh_context: false,
    });
    let _ = wb.sync(&state);
    let layout = ui
        .prepare(wb.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(
        layout
            .at("Provider recovered (2/5) · Stream closed before the response completed.")
            .is_some()
    );
    let queued = layout
        .text_bounds("Sending after compaction · Price")
        .ok_or("queued message")?;
    let shell = layout
        .containers
        .get(&Id::from("composer-shell"))
        .ok_or("composer shell")?;
    assert!(queued.y + queued.height < shell.y);
    assert_eq!(layout.composer_editor, Some(editor));
    assert!(layout.focused.contains(&Id::from("composer-editor")));
    let mut click = |point| {
        let mut emitted = Vec::new();
        for event in [
            mouse::Event::CursorMoved { position: point },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            emitted.extend(
                ui.prepare(
                    wb.view(&state, &settings, ui.viewport, false),
                    Some((Event::Mouse(event), point)),
                )
                .1,
            );
        }
        emitted
    };
    let stop = layout
        .containers
        .get(&Id::from("composer-stop"))
        .ok_or("stop button")?;
    assert!(click(stop.center()).iter().any(|message| matches!(
        message,
        Message::Composer(composer::Message::Stop(run)) if *run == target_id
    )));
    let emitted = click(layout.at("Send now").ok_or("send queued message")?);
    assert!(emitted.iter().any(|message| matches!(
        message,
        Message::Composer(composer::Message::SendQueued { queued, target: Some(target) })
            if *queued == queued_id && *target == target_id
    )));
    // Stop wins over a pending compaction follow-up, even if the provider
    // subsequently reports completion. Keep the item for explicit sending.
    let thread = state.workspace.thread_mut("t")?;
    thread.metadata.queue_held = true;
    let run = thread.runs.last_mut().ok_or("run")?;
    run.stop_requested = true;
    run.activities.last_mut().ok_or("compaction")?.status = ActivityStatus::Completed;
    for (id, text) in [("s1", "先看桌面端"), ("s2", "再看网页端")] {
        run.record_steering(ice::orchestration::SteeredMessage {
            id: id.into(),
            text: text.into(),
            receipt: None,
            created_at: run.requested_at.clone(),
            attachments: vec![],
        });
    }
    run.update_reply("done".into(), "已检查", true);
    let _ = wb.sync(&state);
    let layout = ui
        .prepare(wb.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(layout.at("Paused 1 · Price").is_some());
    assert!(layout.at("Send now").is_none());
    assert_eq!(
        layout
            .text
            .iter()
            .filter(|(label, _)| label == "Steer")
            .count(),
        1
    );
    let first_steer = layout
        .containers
        .get(&transcript::navigation::message_id("t", "s1"))
        .ok_or("steer message")?;
    let marker = layout.at("Steer").ok_or("steer marker")?;
    assert!(first_steer.contains(marker) && marker.y < first_steer.center().y);
    assert!(layout.at("Open diff").is_none());
    assert!(layout.containers.contains_key(&Id::from("composer-stop")));
    state
        .workspace
        .thread_mut("t")?
        .runs
        .last_mut()
        .ok_or("run")?
        .finish(ice::orchestration::RunStatus::Completed, None);
    let _ = wb.sync(&state);
    let layout = ui
        .prepare(wb.view(&state, &settings, ui.viewport, false), None)
        .0;
    for label in ["Open diff", "2 changed files", "pricing.md", "Pricing.tsx"] {
        assert!(
            layout.at(label).is_some(),
            "missing final turn summary: {label}"
        );
    }
    assert!(layout.at("Paused 1 · Price").is_some());
    assert!(layout.at("Send now").is_some());
    let resume = layout
        .containers
        .get(&Id::from("composer-resume"))
        .ok_or("resume queue")?
        .center();
    assert!(!layout.containers.contains_key(&Id::from("composer-send")));
    assert!(!layout.containers.contains_key(&Id::from("composer-stop")));
    let mut emitted = Vec::new();
    for event in [
        mouse::Event::CursorMoved { position: resume },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        emitted.extend(
            ui.prepare(
                wb.view(&state, &settings, ui.viewport, false),
                Some((Event::Mouse(event), resume)),
            )
            .1,
        );
    }
    assert!(emitted.iter().any(|message| matches!(
        message, Message::Composer(composer::Message::ResumeQueue(id)) if *id == queued_id
    )));
    Ok(())
}

#[tokio::test]
async fn desktop_log_level_is_searchable_and_editable_without_a_session()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::Message as SettingsMessage;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    settings.update(SettingsMessage::Search("日志级别".into()));
    settings.update(SettingsMessage::SubmitSearch);
    let backend = Backend::default();
    let mut workbench = Workbench::default();
    let mut ui = Interface::new(Size::new(1100.0, 800.0)).await?;
    for label in ["Info (default)", "Debug"] {
        let (layout, _) = ui.prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        );
        let position = layout.at(label).ok_or(label)?;
        for event in [
            mouse::Event::CursorMoved { position },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                workbench.view(&backend, &settings, ui.viewport, false),
                Some((Event::Mouse(event), position)),
            );
            for message in messages {
                let _ = workbench.update(message, &backend, &mut settings);
            }
        }
    }
    let saved = Settings::load_for_test(directory.path());
    assert_eq!(saved.preferences.log_level, ice::logging::LogLevel::Debug);
    Ok(())
}

#[tokio::test]
async fn settings_selects_share_density_and_fit_the_available_width() -> Result<(), &'static str> {
    use crate::app::style::{TEXT_SM, rem};
    use ice_ui::select::select;
    use iced::widget::{column, text};

    let view = |disabled| -> Element<'static, &'static str> {
        column![
            text("Setting").size(TEXT_SM),
            select(Some("Off"), |value| value)
                .options(["Off", "Notifications with sound"])
                .disabled(disabled),
        ]
        .into()
    };
    for width in [rem(8.0), rem(22.0)] {
        let mut ui = Interface::new(Size::new(width, rem(20.0))).await?;
        let (labels, _) = ui.prepare(view(false), None);
        let title = labels.text_bounds("Setting").ok_or("title")?;
        let value = labels.text_bounds("Off").ok_or("selected value")?;
        assert!((value.height - title.height).abs() < 1.0);
        assert!(value.x + value.width <= width);
        for disabled in [true, false] {
            for event in [
                mouse::Event::CursorMoved {
                    position: value.center(),
                },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                ui.prepare(view(disabled), Some((Event::Mouse(event), value.center())));
            }
            let labels = ui.prepare(view(disabled), None).0;
            let item = labels.text_bounds("Notifications with sound");
            assert_eq!(item.is_some(), !disabled);
            if let Some(item) = item {
                assert!(item.x >= 0.0 && item.x + item.width <= width + 1.0);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn chat_settings_offer_queue_then_steer_below_composer()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::{FollowUpBehavior, Message as SettingsMessage, Page};
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let _ = settings.update(SettingsMessage::Page(Page::Chat));
    let backend = Backend::default();
    let mut wb = Workbench::default();
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer: <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
            .await
            .ok_or("renderer")?,
        viewport: Size::new(1100.0, 680.0),
    };
    let layout = ui
        .prepare(wb.view(&backend, &settings, ui.viewport, false), None)
        .0;
    let composer = layout.at("Composer").ok_or("composer heading")?;
    let follow = layout.at("Follow-ups").ok_or("follow-ups heading")?;
    let label = layout.at("Follow-up behavior").ok_or("follow-up label")?;
    let trigger = layout.at("Steer").ok_or("default selection")?;
    assert!(composer.y < follow.y && follow.y < label.y && label.x < trigger.x);
    let mut click = |point: Point, wb: &mut Workbench, settings: &mut Settings| {
        for event in [
            mouse::Event::CursorMoved { position: point },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            for message in ui
                .prepare(
                    wb.view(&backend, settings, ui.viewport, false),
                    Some((Event::Mouse(event), point)),
                )
                .1
            {
                let _ = wb.update(message, &backend, settings);
            }
        }
        ui.prepare(wb.view(&backend, settings, ui.viewport, false), None)
            .0
    };
    let menu = click(trigger, &mut wb, &mut settings);
    let queue = menu.at("Queue").ok_or("queue option")?;
    assert!(
        menu.text
            .iter()
            .any(|(label, bounds)| label == "Steer" && bounds.center_y() > queue.y)
    );
    let _ = click(queue, &mut wb, &mut settings);
    assert_eq!(
        settings.preferences.follow_up_behavior,
        FollowUpBehavior::Queue
    );
    Ok(())
}

#[test]
fn aggregate_jumps_use_environment_identity_even_for_matching_thread_ids()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::environment::EnvironmentIdentity;
    use ice_desktop_platform::notifications::Observation;
    use uuid::Uuid;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.group_threads = true;
    let mut local = Backend::default();
    local.remote_environment = Some(EnvironmentIdentity {
        id: Uuid::from_u128(1),
        name: "same-host".into(),
    });
    local.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "test".into(),
    };
    local.workspace.open_thread(
        "shared".into(),
        "project".into(),
        "Local".into(),
        model.clone(),
    )?;
    let mut remote = Backend::default();
    let peer_id = Uuid::from_u128(2);
    remote.remote_environment = Some(EnvironmentIdentity {
        id: peer_id,
        name: "same-host".into(),
    });
    remote.workspace = local.workspace.clone();
    remote
        .workspace
        .open_thread("child".into(), "project".into(), "Child".into(), model)?;
    let mut peer = Workbench::default();
    let nested = Observation::shell(&serde_json::json!({
        "lineage":{"relationshipToParent":"subagent", "parentThreadId":"shared"}
    }));
    peer.sidebar
        .sync_remote(&[("child".to_owned(), nested)].into());
    let mut owner = Workbench {
        thread: Some("shared".into()),
        ..Default::default()
    };
    let aggregate = |owner: &Workbench| {
        let mut view = owner.sidebar_view(&local, &settings);
        view.peers
            .push((&peer.sidebar, peer.sidebar_view(&remote, &settings)));
        (
            owner.sidebar.step_thread(true, &view),
            owner.sidebar.jump(2, &view),
            owner.sidebar.jump(0, &view),
        )
    };
    let (next, third, _) = aggregate(&owner);
    assert!(third.is_none());
    let is_peer = |event| {
        matches!(event,
            Some(sidebar::Message::Navigate(sidebar::Navigation::Scoped(id, message)))
            if id == peer_id && matches!(*message, sidebar::Message::Thread(ref thread) if thread == "shared")
        )
    };
    assert!(is_peer(next));
    owner.sidebar.search = remote
        .environment()
        .ok_or("missing remote")?
        .thread_reference("shared");
    assert!(is_peer(aggregate(&owner).2));
    Ok(())
}

#[tokio::test]
async fn sidebar_collapsing_sections_renumbers_only_visible_threads()
-> Result<(), Box<dyn std::error::Error>> {
    use iced::keyboard::{Key, Modifiers};

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.group_threads = true;
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    for index in 0..11 {
        let id = format!("thread-{index}");
        state.workspace.open_thread(
            id.clone(),
            "project".into(),
            id.clone(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        if index < 2 {
            let thread = state.workspace.thread_mut(&id)?;
            thread.begin(format!("prompt-{index}"), "work".into(), None)?;
            thread.start_run()?;
        }
    }
    let mut wb = Workbench {
        thread: Some("thread-0".into()),
        ..Default::default()
    };
    let mut ui = Interface::new(Size::new(1280.0, 1000.0)).await?;
    let frame = |ui: &mut Interface, wb: &Workbench, settings: &Settings| {
        ui.prepare(
            wb.sidebar
                .view(
                    &wb.sidebar_view(&state, settings),
                    220.0,
                    Appearance::Light.colors(),
                )
                .map(Message::Sidebar),
            None,
        )
        .0
    };
    let jump = |wb: &Workbench, slot: usize, settings: &Settings| {
        let shortcut = settings
            .keybindings
            .shortcut(&Key::Character(slot.to_string().into()), Modifiers::COMMAND)?;
        match wb.shortcut(shortcut, &state, settings)? {
            Message::Sidebar(sidebar::Message::Thread(id)) => Some(id),
            _ => None,
        }
    };
    let initial = frame(&mut ui, &wb, &settings);
    assert!(initial.at("Active").is_some() && initial.at("9").is_some());
    assert!(initial.at("Working").is_some() && initial.at("2").is_some());
    let first_hint = settings.keybindings.jump_label(1).ok_or("jump label")?;
    wb.set_modifiers(Modifiers::COMMAND);
    assert!(frame(&mut ui, &wb, &settings).at(&first_hint).is_none());
    tokio::time::sleep(std::time::Duration::from_millis(210)).await;
    let labels = frame(&mut ui, &wb, &settings);
    let mut previous_y = 0.0;
    for slot in 1..=9 {
        let label = settings.keybindings.jump_label(slot).ok_or("jump label")?;
        let point = labels.at(&label).ok_or("visible shortcut")?;
        let id = jump(&wb, slot, &settings).ok_or("jump target")?;
        assert!(point.y > previous_y);
        assert!(labels.containers[&Id::from(format!("thread-row/{id}"))].contains(point));
        previous_y = point.y;
    }
    let _ = wb.sidebar.update(sidebar::Message::ToggleActive);
    let labels = frame(&mut ui, &wb, &settings);
    assert!(labels.at(&first_hint).is_some());
    assert!(jump(&wb, 3, &settings).is_none());
    let first = jump(&wb, 1, &settings).ok_or("first working thread")?;
    assert!(first == "thread-0" || first == "thread-1");

    // Click both sides of the disclosure, including while its selected thread is hidden.
    for label in ["Working", "2 working…"] {
        let labels = frame(&mut ui, &wb, &settings);
        let point = labels.at(label).ok_or("working disclosure")?;
        if label == "2 working…" {
            assert!(jump(&wb, 1, &settings).is_none());
            assert!(
                !labels
                    .containers
                    .contains_key(&Id::from("thread-row/thread-0"))
            );
            assert!(
                !labels
                    .containers
                    .contains_key(&Id::from("thread-row/thread-1"))
            );
        }
        let mut toggled = false;
        for event in [
            mouse::Event::CursorMoved { position: point },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                wb.sidebar.view(
                    &wb.sidebar_view(&state, &settings),
                    220.0,
                    Appearance::Light.colors(),
                ),
                Some((Event::Mouse(event), point)),
            );
            for message in messages {
                toggled |= matches!(message, sidebar::Message::ToggleWorking);
                let _ = wb.sidebar.update(message);
            }
        }
        assert!(toggled);
    }
    assert_eq!(jump(&wb, 1, &settings), Some(first));
    wb.set_modifiers(Modifiers::empty());
    assert!(frame(&mut ui, &wb, &settings).at(&first_hint).is_none());
    settings.preferences.working_section = false;
    let _ = wb.sidebar.update(sidebar::Message::ToggleActive);
    let labels = frame(&mut ui, &wb, &settings);
    assert!(labels.at("Working").is_none() && labels.at("11").is_some());
    let _ = wb
        .sidebar
        .update(sidebar::Message::Search("thread-1".into()));
    assert!(jump(&wb, 2, &settings).is_some());
    assert!(jump(&wb, 3, &settings).is_none());
    Ok(())
}

#[tokio::test]
async fn collapsed_sidebar_keeps_the_icon_rail_actions() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Existing thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;

    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let mut ui = Interface::new(Size::new(1440.0, 860.0)).await?;
    let (expanded_labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let brand_bounds = expanded_labels
        .text_bounds("ICE")
        .ok_or("missing expanded ICE label")?;
    let code_bounds = expanded_labels
        .text_bounds("Code")
        .ok_or("missing expanded Code label")?;
    assert!(code_bounds.x >= brand_bounds.x + brand_bounds.width);
    assert!(
        brand_bounds.x < 90.0,
        "expanded brand must sit right after the 45px toggle slot, got x={}",
        brand_bounds.x
    );

    let _ = wb.update(
        Message::Sidebar(sidebar::Message::Toggle),
        &state,
        &mut settings,
    );
    assert_eq!(wb.sidebar.width(1440.0), 46.0);

    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(labels.at("ICE").is_none());
    assert!(labels.at("Code").is_none());

    let mut rail_buttons: Vec<Point> = labels
        .focusable
        .iter()
        .copied()
        .filter(|point| point.x < 46.0)
        .collect();
    rail_buttons.sort_by(|a, b| a.y.total_cmp(&b.y));
    assert_eq!(rail_buttons.len(), 5);
    assert!(rail_buttons[0].y < titlebar::HEIGHT);
    assert!(rail_buttons[1].y > titlebar::HEIGHT && rail_buttons[2].y < 200.0);
    assert!(rail_buttons[3].y > 600.0 && rail_buttons[4].y > rail_buttons[3].y);

    let mut click = |point: Point| -> Vec<Message> {
        let mut emitted = Vec::new();
        for event in [
            mouse::Event::CursorMoved { position: point },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            emitted.extend(
                ui.prepare(
                    wb.view(&state, &settings, ui.viewport, false),
                    Some((Event::Mouse(event), point)),
                )
                .1,
            );
        }
        emitted
    };

    assert!(
        click(rail_buttons[0])
            .iter()
            .any(|m| matches!(m, Message::Sidebar(sidebar::Message::Toggle)))
    );
    assert!(
        click(rail_buttons[1])
            .iter()
            .any(|m| matches!(m, Message::Sidebar(sidebar::Message::OpenFolder)))
    );
    assert!(
        click(rail_buttons[2])
            .iter()
            .any(|m| matches!(m, Message::Sidebar(sidebar::Message::NewThread)))
    );
    assert!(
        click(rail_buttons[3])
            .iter()
            .any(|m| matches!(m, Message::Sidebar(sidebar::Message::Settings)))
    );
    assert!(
        click(rail_buttons[4])
            .iter()
            .any(|m| matches!(m, Message::Sidebar(sidebar::Message::Usage)))
    );
    Ok(())
}

#[tokio::test]
async fn file_picker_navigates_back_opens_files_and_centers_on_the_window()
-> Result<(), Box<dyn std::error::Error>> {
    use ice_desktop_panels::files::Message as FileAction;
    use iced::keyboard::{self, Key, Modifiers, key::Named};
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("workspace");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join("src/search.rs"), "pub mod search;")?;
    std::fs::write(root.join("src/service.rs"), "pub mod service;")?;
    let session = Session::open_with_config(
        &directory.path().join("state"),
        ice::config::ConfigFile::new(directory.path().join("config.toml")),
    )?;
    let project = session.open_project(&root, directory.path())?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace = session.snapshot()?;
    state.session = Some(session.clone());
    state.workspace.open_thread(
        "file-tabs".into(),
        project.id.clone(),
        "Browse files".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1536.0, 864.0),
    };
    let shortcut = settings
        .keybindings
        .shortcut(&Key::Character("p".into()), Modifiers::CTRL)
        .ok_or("Ctrl+P")?;
    let files =
        |wb: &mut Workbench, settings: &mut Settings| -> Result<(), Box<dyn std::error::Error>> {
            let open = wb
                .shortcut(shortcut, &state, settings)
                .ok_or("file picker shortcut")?;
            let _ = wb.update(open, &state, settings);
            let search::Search::Files(picker) = &wb.search else {
                return Err("expected file picker".into());
            };
            let paths = ice::workspace::project_file_paths(&project.root)?.collect();
            let loaded = search::Event::Indexed(picker.request, Ok(std::sync::Arc::new(paths)));
            let _ = wb.update(Message::Search(loaded), &state, settings);
            Ok(())
        };
    let key_event = |named| {
        let key = Key::Named(named);
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: Modifiers::empty(),
            text: None,
            repeat: false,
        })
    };
    let press = |ui: &mut Interface, wb: &mut Workbench, settings: &mut Settings, key| {
        let (_, messages) = ui.prepare(
            wb.view(&state, settings, ui.viewport, false),
            Some((key_event(key), Point::ORIGIN)),
        );
        for m in messages {
            let _ = wb.update(m, &state, settings);
        }
    };
    files(&mut wb, &mut settings)?;
    let redraw = Event::Window(iced::window::Event::RedrawRequested(
        iced::time::Instant::now(),
    ));
    ui.prepare(
        wb.view(&state, &settings, ui.viewport, false),
        Some((redraw.clone(), Point::ORIGIN)),
    );
    for size in [Size::new(1536.0, 864.0), Size::new(540.0, 600.0)] {
        ui.viewport = size;
        let labels = ui.prepare(wb.view(&state, &settings, size, false), None).0;
        let rect = labels
            .containers
            .get(&Id::from("command-dialog"))
            .ok_or("missing dialog")?;
        assert!((rect.center().x - size.width / 2.0).abs() < 1.0, "{rect:?}");
        assert!(rect.y >= crate::app::titlebar::HEIGHT && rect.y < size.height * 0.15);
        assert!(labels.at("src/search.rs").is_some());
    }
    press(&mut ui, &mut wb, &mut settings, Named::Escape);
    assert!(matches!(wb.search, search::Search::Palette(_)));
    let _ = wb.update(
        Message::Search(search::Event::Query("Go to file".into())),
        &state,
        &mut settings,
    );
    press(&mut ui, &mut wb, &mut settings, Named::Enter);
    assert!(matches!(wb.search, search::Search::Files(_)));
    press(&mut ui, &mut wb, &mut settings, Named::Escape);
    assert!(matches!(&wb.search, search::Search::Palette(query) if query == "Go to file"));
    press(&mut ui, &mut wb, &mut settings, Named::Escape);
    assert!(matches!(wb.search, search::Search::Closed));
    ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    files(&mut wb, &mut settings)?;
    let _ = wb.update(
        Message::Search(search::Event::Query("sr".into())),
        &state,
        &mut settings,
    );
    ui.prepare(
        wb.view(&state, &settings, ui.viewport, false),
        Some((redraw, Point::ORIGIN)),
    );
    press(&mut ui, &mut wb, &mut settings, Named::ArrowDown);
    let (_, messages) = ui.prepare(
        wb.view(&state, &settings, ui.viewport, false),
        Some((key_event(Named::Enter), Point::ORIGIN)),
    );
    assert!(messages.iter().any(|message| matches!(message, Message::Search(search::Event::OpenFile(path)) if path == "src/service.rs")));
    for message in messages {
        let _ = wb.update(message, &state, &mut settings);
    }
    assert!(matches!(wb.search, search::Search::Closed));
    assert_eq!(
        wb.right_panel.active(),
        Some(&Surface::File("src/service.rs".into()))
    );
    // Browsing and opening another file keeps the first tab, without
    // accumulating standalone explorer tabs or duplicate paths.
    let scope = wb
        .saved_right_panel(&state.workspace)
        .pop()
        .ok_or("file tab")?
        .scope;
    let file_action = |action| {
        Message::RightPanel(right_panel::Message::surface(
            scope.clone(),
            right_panel::SurfaceMessage::Files(action),
        ))
    };
    for action in [
        FileAction::Browse,
        FileAction::Select("src/search.rs".into()),
        FileAction::ToggleExplorer,
        FileAction::ResizeExplorer(210),
        FileAction::Select("src/service.rs".into()),
    ] {
        let _ = wb.update(file_action(action), &state, &mut settings);
    }
    let saved = wb.saved_right_panel(&state.workspace);
    let tabs = &saved.first().ok_or("missing file tabs")?.tabs;
    let service = Surface::File("src/service.rs".into());
    let search = Surface::File("src/search.rs".into());
    assert_eq!(tabs.opened, [service.clone(), search.clone()]);
    assert_eq!(tabs.active.as_ref(), Some(&service));
    assert!(tabs.explorer_open);
    assert_eq!(tabs.explorer_width, Some(210));
    let restored: Vec<right_panel::SavedPanel> =
        serde_json::from_str(&serde_json::to_string(&saved)?)?;
    assert!(restored == saved);
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::Close(service)),
        &state,
        &mut settings,
    );
    assert_eq!(wb.right_panel.active(), Some(&search));
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::Close(search)),
        &state,
        &mut settings,
    );
    assert_eq!(wb.right_panel.layout(), right_panel::Layout::Closed);
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn settings_editors_keep_their_confirm_buttons_visible()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::{Message as SettingsMessage, Page, appearance, scheduled};

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let backend = Backend::default();
    let mut workbench = Workbench::default();
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(850.0, 545.0),
    };
    for (page, open, title, confirm) in [
        (
            Page::Appearance,
            SettingsMessage::Theme(appearance::Message::New),
            "Theme editor",
            "Save changes",
        ),
        (
            Page::ScheduledTasks,
            SettingsMessage::Scheduled(scheduled::Message::New),
            "New task",
            "Create task",
        ),
    ] {
        let _ = settings.update(SettingsMessage::Page(page));
        let _ = settings.update(open);
        let (layout, _) = ui.prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        );
        let title = layout.at(title).ok_or("Missing editor title")?;
        let button = layout.at(confirm).ok_or("Missing editor button")?;
        assert!(title.y > 0.0 && title.y < button.y);
        assert!(button.y < ui.viewport.height);
        assert!(button.x > 0.0 && button.x < ui.viewport.width);
        let cancel = layout.at("Cancel").ok_or("Missing cancel button")?;
        let mut actions = Vec::new();
        for event in [
            mouse::Event::CursorMoved { position: cancel },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                workbench.view(&backend, &settings, ui.viewport, false),
                Some((Event::Mouse(event), cancel)),
            );
            for message in messages {
                actions.push(format!("{message:?}"));
                let _ = workbench.update(message, &backend, &mut settings);
            }
        }
        let (layout, _) = ui.prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        );
        assert!(
            layout.at(confirm).is_none(),
            "{page:?} at {cancel:?}: {actions:?}"
        );
        assert!(settings.is_open());
    }
    Ok(())
}

#[tokio::test]
async fn provider_settings_adapt_to_window_width_without_focusing_search()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::{Message as SettingsMessage, Page, providers};
    use ice::orchestration::ProviderModel;
    use ice::provider::{ProviderCatalog, ProviderDriver};

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let _ = settings.update(SettingsMessage::Page(Page::Providers));
    let mut backend = Backend::default();
    backend.providers = Some(
        [
            ProviderDriver::Codex,
            ProviderDriver::Claude,
            ProviderDriver::OpenCode,
            ProviderDriver::Pi,
        ]
        .into_iter()
        .map(|driver| {
            let name = driver.label();
            let instance_id = name.to_ascii_lowercase();
            (
                instance_id.clone(),
                ProviderCatalog {
                    instance_settings: None,
                    instance_id,
                    display_name: name.to_owned(),
                    driver,
                    enabled: true,
                    command: None,
                    project_enabled: Default::default(),
                    custom_models: Vec::new(),
                    runtime: Default::default(),
                    models: (0..10)
                        .map(|i| ProviderModel {
                            slug: format!("model-{i}"),
                            name: format!("Model {i}"),
                            is_default: i == 0,
                            reasoning_efforts: vec!["low".into(), "high".into()],
                            default_reasoning_effort: Some("low".into()),
                            fast_service_tier: None,
                            supports_fast: true,
                        })
                        .collect(),
                    installed: false,
                    available: false,
                    checked_at: String::new(),
                    error: Some("Provider executable was not found".into()),
                },
            )
        })
        .collect(),
    );
    let mut workbench = Workbench::default();
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1280.0, 784.0),
    };
    let wide = |ui: &mut Interface, settings: &Settings, input| {
        ui.prepare(workbench.view(&backend, settings, ui.viewport, true), input)
    };
    let _ = settings.update(SettingsMessage::Page(Page::General));
    let general = wide(&mut ui, &settings, None).0;
    let last_row = general
        .containers
        .get(&Id::from("settings-row/Delete confirmation"))
        .ok_or("missing last general setting")?;
    let dialog = general
        .containers
        .get(&Id::new("settings-dialog"))
        .ok_or("missing settings dialog")?;
    assert!(
        last_row.y + last_row.height <= dialog.y + dialog.height,
        "{last_row:?}, {dialog:?}"
    );
    let _ = settings.update(SettingsMessage::Page(Page::Providers));

    let redraw = Event::Window(iced::window::Event::RedrawRequested(
        iced::time::Instant::now(),
    ));
    wide(&mut ui, &settings, Some((redraw, Point::ORIGIN)));
    let (labels, _) = wide(&mut ui, &settings, None);
    let search = Id::new("settings-search");
    assert!(!labels.focused.contains(&search));
    let codex = labels.at("Codex").ok_or("missing Codex row")?;
    let runtime = labels.at("Runtime").ok_or("missing provider detail")?;
    assert!(runtime.x - codex.x > 175.0);
    let name = labels.at("Model 0").ok_or("missing model name")?;
    let slug = labels.at("model-0").ok_or("missing model ID")?;
    let next = labels.at("Model 1").ok_or("missing next model")?;
    assert!((name.y - slug.y).abs() < 4.0 && slug.x > name.x);
    assert!((23.0..=25.0).contains(&(next.y - name.y)));
    assert!(labels.at("Reasoning · low, high").is_none());
    let _ = settings.update(SettingsMessage::Provider(providers::Message::ModelFilter(
        "MODEL-3".into(),
    )));
    let (filtered, _) = wide(&mut ui, &settings, None);
    assert!(filtered.at("Model 3").is_some() && filtered.at("Model 0").is_none());
    let _ = settings.update(SettingsMessage::Provider(providers::Message::ModelFilter(
        String::new(),
    )));

    let dialog = labels
        .containers
        .get(&Id::new("settings-dialog"))
        .ok_or("missing dialog")?;
    let archive = labels
        .at("Archive")
        .ok_or("missing last Settings navigation item")?;
    assert!(
        archive.y + 10.0 < dialog.y + dialog.height,
        "{archive:?}, {dialog:?}"
    );
    let sidebar_scroll = Id::new("settings-sidebar-scroll");
    assert!(
        !labels
            .vertical_scroll
            .iter()
            .any(|scroll| scroll.id.as_ref() == Some(&sidebar_scroll)),
        "full navigation should fit at 125% display scale"
    );
    let search_field = Point::new(dialog.x + 65.0, dialog.y + 18.0);
    wide(
        &mut ui,
        &settings,
        Some((
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            search_field,
        )),
    );
    assert!(wide(&mut ui, &settings, None).0.focused.contains(&search));

    let claude = labels.at("Claude").ok_or("missing Claude row")?;
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let messages = ui
            .prepare(
                workbench.view(&backend, &settings, ui.viewport, true),
                Some((Event::Mouse(event), claude)),
            )
            .1;
        for message in messages {
            let _ = workbench.update(message, &backend, &mut settings);
        }
    }
    let (labels, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(
        labels
            .at("Path to the Claude binary used by this instance.")
            .is_some()
    );
    for field in [
        "Usage access",
        "CLAUDE_CONFIG_DIR path",
        "Auto-compact after",
        "Compact idle threads",
        "Launch arguments",
        "Variables",
    ] {
        assert!(
            labels.at(field).is_some(),
            "Missing Claude setting: {field}"
        );
    }
    let value = labels
        .text_bounds("Use default")
        .ok_or("missing idle compaction value")?;
    let title = labels
        .text_bounds("Compact idle threads")
        .ok_or("missing idle compaction label")?;
    assert!(
        (value.height - title.height).abs() < 1.0,
        "value {value:?}, label {title:?}"
    );

    ui.viewport = Size::new(850.0, 545.0);
    let (labels, _) = ui.prepare(
        workbench.view(&backend, &settings, ui.viewport, false),
        None,
    );
    let add = labels
        .at("Add provider")
        .ok_or("missing provider add row")?;
    let runtime = labels.at("Runtime").ok_or("missing provider detail")?;
    assert!(runtime.y > add.y);
    assert!(
        labels
            .vertical_scroll
            .iter()
            .any(|scroll| scroll.id.as_ref() == Some(&sidebar_scroll))
    );

    let _ = settings.update(SettingsMessage::Provider(providers::Message::AddProvider));
    let (labels, _) = ui.prepare(
        workbench.view(&backend, &settings, ui.viewport, false),
        None,
    );
    assert!(labels.at("Provider ID").is_some());
    let _ = settings.dismiss();
    let (labels, _) = ui.prepare(
        workbench.view(&backend, &settings, ui.viewport, false),
        None,
    );
    assert!(labels.at("Provider ID").is_none());
    assert!(settings.is_open());
    Ok(())
}

#[tokio::test]
async fn sharing_dialog_creates_copyable_links_and_dismisses_inside_settings()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::{
        Message as SettingsMessage, Page,
        sharing::{Message, Operation},
    };
    use ice::sharing::SessionLifetime;
    use ice_code_server::{local::Session, sharing::Sharing};

    let directory = tempfile::tempdir()?;
    let session = Session::open(directory.path())?;
    let mut backend = Backend::default();
    backend.sharing = Some(Sharing::start(&session, directory.path())?);
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let _ = settings.update(SettingsMessage::Page(Page::Access));
    let workbench = Workbench::default();
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer: <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?,
        viewport: Size::new(1040.0, 740.0),
    };
    let draw = |ui: &mut Interface, settings: &Settings, backend: &Backend| {
        ui.prepare(workbench.view(backend, settings, ui.viewport, true), None)
            .0
    };
    let _ = backend.update_sharing(&mut settings.sharing, Message::Form(true));
    let labels = draw(&mut ui, &settings, &backend);
    assert!(labels.at("Client label (optional)").is_some());
    for option in ["1 day", "3 days", "7 days", "30 days"] {
        assert!(labels.at(option).is_some(), "missing {option}");
    }
    let _ = backend.update_sharing(
        &mut settings.sharing,
        Message::Lifetime(SessionLifetime::ThirtyDays),
    );
    let _ = settings.dismiss();
    assert!(settings.is_open());
    assert!(
        draw(&mut ui, &settings, &backend)
            .at("Client label (optional)")
            .is_none()
    );
    for expected in [SessionLifetime::OneDay, SessionLifetime::SevenDays] {
        let _ = backend.update_sharing(&mut settings.sharing, Message::Form(true));
        if expected == SessionLifetime::SevenDays {
            let _ = backend.update_sharing(&mut settings.sharing, Message::Lifetime(expected));
        }
        let mut selected = None;
        let _ = settings
            .sharing
            .update(Message::Create, &mut Vec::new(), |operation, _| {
                if let Operation::Create { lifetime, .. } = operation {
                    selected = Some(lifetime);
                }
                Ok(None)
            });
        assert_eq!(selected, Some(expected));
    }
    for label in ["Phone", "Tablet"] {
        for action in [
            Message::Form(true),
            Message::Label(label.into()),
            Message::Create,
        ] {
            let _ = backend.update_sharing(&mut settings.sharing, action);
        }
        let _ = backend.update(crate::app::backend::Message::AccessChanged);
    }
    let labels = draw(&mut ui, &settings, &backend);
    assert!(labels.at("Phone").is_some() && labels.at("Tablet").is_some());
    assert!(
        labels
            .text
            .iter()
            .any(|(label, _)| label.contains("Expires "))
    );
    assert_eq!(
        labels
            .text
            .iter()
            .filter(|(label, _)| label == "Copy link")
            .count(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn network_access_row_label_click_does_not_toggle_switch_and_confirm_dialog_guards_change()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::{Message as SettingsMessage, Page, sharing::Message};
    use ice_code_server::{local::Session, sharing::Sharing};

    let directory = tempfile::tempdir()?;
    let session = Session::open(directory.path())?;
    let mut backend = Backend::default();
    let sharing = Sharing::start(&session, directory.path())?;
    let local_mcp_desc = format!(
        "Give this URL to an agent running on this machine: http://{}/mcp",
        sharing.local_address()
    );
    backend.sharing = Some(sharing);
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let _ = settings.update(SettingsMessage::Page(Page::Access));
    let workbench = Workbench::default();
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer: <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?,
        viewport: Size::new(1040.0, 740.0),
    };
    let (labels, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(labels.at(&local_mcp_desc).is_some());
    assert!(labels.at("Trusted public address").is_some());
    // Clicking the Network access title or description must not trigger the switch.
    for target in ["Network access", "Limited to this machine."] {
        let point = labels
            .at(target)
            .ok_or_else(|| format!("missing {target}"))?;
        let mut emitted = Vec::new();
        for event in [
            mouse::Event::CursorMoved { position: point },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                workbench.view(&backend, &settings, ui.viewport, true),
                Some((Event::Mouse(event), point)),
            );
            emitted.extend(messages);
        }
        assert!(
            emitted.is_empty(),
            "clicking `{target}` should not emit switch messages, got {emitted:?}"
        );
    }
    // Toggling the switch opens the confirmation dialog and Escape dismisses it without changing LAN.
    let _ = backend.update_sharing(&mut settings.sharing, Message::RequestNetwork(true));
    let (dialog_labels, _) =
        ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(dialog_labels.at("Enable network access?").is_some());
    let _ = settings.dismiss();
    assert!(settings.is_open());
    let (after_dismiss, _) =
        ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(after_dismiss.at("Enable network access?").is_none());
    assert!(
        backend
            .sharing
            .as_ref()
            .is_some_and(|sharing| !sharing.network())
    );

    let address = "https://ice.example.org:8443";
    let _ = backend.update_sharing(&mut settings.sharing, Message::PublicOriginForm(true));
    let _ = backend.update_sharing(
        &mut settings.sharing,
        Message::PublicAddress(address.into()),
    );
    let (warning, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(warning.at("Trust a public address?").is_some());
    assert!(warning.at(address).is_some());
    let _ = backend.update_sharing(
        &mut settings.sharing,
        Message::RepeatAddress(address.into()),
    );
    let _ = backend.update_sharing(&mut settings.sharing, Message::TrustPublicOrigin);
    let _ = backend.update_sharing(&mut settings.sharing, Message::AcceptPublicRisk(true));
    let _ = backend.update_sharing(
        &mut settings.sharing,
        Message::PublicAddress("https://other.example.org".into()),
    );
    let _ = backend.update_sharing(&mut settings.sharing, Message::TrustPublicOrigin);
    assert!(
        backend
            .sharing
            .as_ref()
            .and_then(Sharing::public_origin)
            .is_none()
    );
    let _ = settings.dismiss();
    for action in [
        Message::PublicOriginForm(true),
        Message::PublicAddress(address.into()),
        Message::RepeatAddress(address.into()),
        Message::AcceptPublicRisk(true),
        Message::TrustPublicOrigin,
        Message::Form(true),
        Message::Create,
    ] {
        let _ = backend.update_sharing(&mut settings.sharing, action);
    }
    let (enabled, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    let t = i18n::settings();
    assert!(enabled.at(t.scan_pairing_link).is_some());
    assert!(enabled.at("Copy public link").is_some());
    let _ = settings.dismiss();
    let (hidden, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(hidden.at(t.scan_pairing_link).is_none());
    assert!(hidden.at(t.share_pairing_link).is_some());
    assert!(hidden.at("Copy public link").is_some());
    assert!(hidden.at("Copy link").is_some());
    let _ = backend.update_sharing(&mut settings.sharing, Message::RemovePublicOrigin);
    let (disabled, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(disabled.at("Copy public link").is_none());
    assert!(disabled.at("Copy link").is_some());
    let id = backend
        .clients
        .iter()
        .find(|client| client.pending)
        .ok_or("pending link")?
        .id
        .clone();
    let _ = backend.update_sharing(&mut settings.sharing, Message::Share(id.clone(), None));
    let (local, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(local.at(t.pairing_local_only).is_some());
    assert!(local.at(t.scan_pairing_link).is_none());
    let _ = backend.update_sharing(&mut settings.sharing, Message::Revoke(Some(id)));
    let (revoked, _) = ui.prepare(workbench.view(&backend, &settings, ui.viewport, true), None);
    assert!(revoked.at(t.pairing_local_only).is_none());
    assert!(revoked.at(t.share_pairing_link).is_none());
    Ok(())
}

#[tokio::test]
async fn each_completed_turn_has_one_footer_below_its_replies()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::RunStatus;

    let mut workspace = Workspace::default();
    workspace.add_project("project".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Prompt".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    let run_id = run.id;
    let progress = "Agent progress";
    let response = "Agent response";
    run.update_reply("progress".into(), progress, true);
    run.update_reply("response".into(), response, true);
    run.finish(RunStatus::Completed, None);

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(480.0, 400.0),
    };
    let transcript = transcript::Transcript::default();
    let empty_ws = Workspace::default();
    let view = || {
        transcript.view(
            transcript::Conversation {
                workspace: &empty_ws,
                providers: None,
                thread: Some(thread),
                pending: None,
                cached_skills: Vec::new(),
                citation: None,
                side_chat_embedded: false,
            },
            None,
            Appearance::Light.colors(),
            Default::default(),
            transcript::MessageColumn {
                left: 0.0,
                width: 480.0,
            },
            transcript::ForkButton::ReadyWithEdit,
        )
    };
    let (layout, _) = ui.prepare(view(), None);
    let progress_point = layout.at(progress).ok_or("missing progress")?;
    let prompt_actions = layout
        .focusable
        .iter()
        .filter(|point| point.y < progress_point.y)
        .collect::<Vec<_>>();
    let [edit, copy_prompt] = prompt_actions.as_slice() else {
        return Err("expected edit and copy on the user message".into());
    };
    assert!(edit.x < copy_prompt.x);
    let response_point = layout.at(response).ok_or("missing response")?;
    let actions: Vec<_> = layout
        .focusable
        .iter()
        .copied()
        .filter(|point| point.y > progress_point.y)
        .collect();
    let [copy, fork] = actions.as_slice() else {
        return Err("expected one pair of actions for the turn".into());
    };
    assert!(copy.x < fork.x && fork.x < 120.0);
    assert!(copy.y > response_point.y);
    assert_eq!(copy.y, fork.y);
    assert!(layout.text.iter().any(|(time, bounds)| {
        let point = bounds.center();
        time.len() == 5 && time.as_bytes()[2] == b':' && point.x > fork.x && point.y == fork.y
    }));

    let mut click = |point| {
        [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ]
        .into_iter()
        .flat_map(|event| ui.prepare(view(), Some((Event::Mouse(event), point))).1)
        .collect::<Vec<_>>()
    };
    assert!(matches!(click(**edit).as_slice(),
        [transcript::Message::Fork { thread_id, point: ice::client::ForkPoint::BeforeRun { run_id: selected } }]
        if thread_id == "thread" && *selected == run_id));
    assert!(
        matches!(click(*copy).as_slice(), [transcript::Message::CopyTurn(id)] if *id == run_id)
    );
    assert!(matches!(
        click(*fork).as_slice(),
        [transcript::Message::Fork { thread_id, point }]
            if thread_id == "thread" && *point == ice::client::ForkPoint::from(run_id)
    ));
    Ok(())
}

#[tokio::test]
async fn message_copy_buttons_only_paint_while_hovering_their_message_region()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::RunStatus;

    load_desktop_fonts()?;

    let mut workspace = Workspace::default();
    workspace.add_project("project".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Hello".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    run.update_reply("response".into(), "Assistant reply", true);
    run.finish(RunStatus::Completed, None);

    let width: u32 = 480;
    let height: u32 = 320;
    let size = Size::new(width as f32, height as f32);
    let viewport = Rectangle::with_size(size);
    let mut renderer =
        <Renderer as Headless>::new(shadcn_iced::font::sans(), Pixels(13.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?;
    let mut tree = Tree::empty();
    let transcript = transcript::Transcript::default();
    let empty_ws = Workspace::default();
    let appearance = Appearance::Light;
    let colors = appearance.colors();
    let theme = appearance.theme();

    let step = |tree: &mut Tree, renderer: &mut Renderer, event: Event, cursor: Option<Point>| {
        let mut element = transcript.view(
            transcript::Conversation {
                workspace: &empty_ws,
                providers: None,
                thread: Some(thread),
                pending: None,
                cached_skills: Vec::new(),
                citation: None,
                side_chat_embedded: false,
            },
            None,
            colors,
            Default::default(),
            transcript::MessageColumn {
                left: 0.0,
                width: size.width,
            },
            transcript::ForkButton::Ready,
        );
        tree.diff(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(tree, renderer, &Limits::new(size, size));
        let layout = Layout::new(&node);
        let mut labels = Labels::default();
        widget.operate(tree, layout, renderer, &mut labels);
        let cursor_state = cursor.map_or(mouse::Cursor::Unavailable, mouse::Cursor::Available);
        let mut messages = Vec::new();
        widget.update(
            tree,
            &event,
            layout,
            cursor_state,
            renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        iced::advanced::Renderer::reset(renderer, viewport);
        widget.draw(
            tree,
            renderer,
            &theme,
            &renderer::Style::default(),
            layout,
            cursor_state,
            &viewport,
        );
        let pixels = renderer.screenshot(Size::new(width, height), 1.0, colors.background);
        (labels, pixels, messages)
    };
    let render = |tree: &mut Tree, renderer: &mut Renderer, cursor: Option<Point>| {
        let event = cursor.map_or(Event::Mouse(mouse::Event::CursorLeft), |position| {
            Event::Mouse(mouse::Event::CursorMoved { position })
        });
        let (labels, pixels, _) = step(tree, renderer, event, cursor);
        (labels, pixels)
    };

    let bg = [
        (colors.background.r * 255.0).round() as u8,
        (colors.background.g * 255.0).round() as u8,
        (colors.background.b * 255.0).round() as u8,
    ];
    let has_ink = |pixels: &[u8], center: Point| {
        let cx = center.x.round() as i32;
        let cy = center.y.round() as i32;
        for dy in -8..=8 {
            for dx in -8..=8 {
                let x = cx + dx;
                let y = cy + dy;
                if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                    continue;
                }
                let index = (y as usize * width as usize + x as usize) * 4;
                if pixels[index].abs_diff(bg[0]) > 8
                    || pixels[index + 1].abs_diff(bg[1]) > 8
                    || pixels[index + 2].abs_diff(bg[2]) > 8
                {
                    return true;
                }
            }
        }
        false
    };

    let (idle_labels, idle_pixels) = render(&mut tree, &mut renderer, None);
    let prompt_point = idle_labels.at("Hello").ok_or("missing prompt")?;
    let reply_point = idle_labels.at("Assistant reply").ok_or("missing reply")?;
    let user_copy = idle_labels
        .focusable
        .iter()
        .copied()
        .find(|point| point.y > prompt_point.y && point.y < reply_point.y)
        .ok_or("missing user copy button")?;
    let assistant_copy = idle_labels
        .focusable
        .iter()
        .copied()
        .filter(|point| point.y > reply_point.y)
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .ok_or("missing assistant copy button")?;

    // Neither copy button paints when idle.
    assert!(!has_ink(&idle_pixels, user_copy));
    assert!(!has_ink(&idle_pixels, assistant_copy));

    // Hovering empty whitespace to the left of the right-aligned user bubble keeps it hidden.
    let (_, blank_pixels) = render(
        &mut tree,
        &mut renderer,
        Some(Point::new(10.0, prompt_point.y)),
    );
    assert!(!has_ink(&blank_pixels, user_copy));
    assert!(!has_ink(&blank_pixels, assistant_copy));

    // Hovering the user bubble reveals only the user copy button without shifting layout.
    let (user_labels, user_pixels) = render(&mut tree, &mut renderer, Some(prompt_point));
    assert!(has_ink(&user_pixels, user_copy));
    assert!(!has_ink(&user_pixels, assistant_copy));
    assert_eq!(user_labels.at("Assistant reply"), Some(reply_point));

    // Clicking the user copy button emits Copy without pinning it visible or
    // lighting a focus ring after leaving and pressing a shortcut key.
    let _ = step(
        &mut tree,
        &mut renderer,
        Event::Mouse(mouse::Event::CursorMoved {
            position: user_copy,
        }),
        Some(user_copy),
    );
    let _ = step(
        &mut tree,
        &mut renderer,
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Some(user_copy),
    );
    let (_, _, copy_messages) = step(
        &mut tree,
        &mut renderer,
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        Some(user_copy),
    );
    assert!(
        matches!(copy_messages.as_slice(), [transcript::Message::Copy(text)] if text == "Hello")
    );

    // Leaving the message hides the copy button immediately, even after a key press.
    let (_, after_click_left_pixels) = render(&mut tree, &mut renderer, None);
    assert!(!has_ink(&after_click_left_pixels, user_copy));

    let key = iced::keyboard::Key::Character("v".into());
    let (_, after_key_pixels, _) = step(
        &mut tree,
        &mut renderer,
        Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers: iced::keyboard::Modifiers::CTRL,
            text: None,
            repeat: false,
        }),
        None,
    );
    assert!(!has_ink(&after_key_pixels, user_copy));

    // Hovering the assistant reply reveals only the assistant footer without shifting layout.
    let (assistant_labels, assistant_pixels) = render(&mut tree, &mut renderer, Some(reply_point));
    assert!(!has_ink(&assistant_pixels, user_copy));
    assert!(has_ink(&assistant_pixels, assistant_copy));
    assert_eq!(assistant_labels.at("Hello"), Some(prompt_point));

    // Leaving both regions hides both again.
    let (_, left_pixels) = render(&mut tree, &mut renderer, None);
    assert!(!has_ink(&left_pixels, user_copy));
    assert!(!has_ink(&left_pixels, assistant_copy));
    Ok(())
}

#[tokio::test]
async fn previous_agents_excludes_the_main_agent_and_leaves_its_breadcrumb_alone()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{Subagent, SubagentStatus};

    let directory = tempfile::tempdir()?;
    let settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Main conversation".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    thread.native_id = Some("native-root".into());
    thread.subagents = ["native-root", "reviewer", "tester"]
        .into_iter()
        .map(|id| Subagent {
            id: id.into(),
            title: Some(id.into()),
            path: None,
            parent: (id != "native-root").then(|| "native-root".into()),
            model: None,
            status: SubagentStatus::Completed,
        })
        .collect();

    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let render = |ui: &mut Interface, state: &Backend, workbench: &mut Workbench| {
        let _ = workbench.sync(state);
        ui.prepare(workbench.view(state, &settings, ui.viewport, false), None)
            .0
    };
    let labels = render(&mut ui, &state, &mut workbench);
    assert!(labels.at("Previous agents").is_some());
    assert!(labels.at("2").is_some());
    assert!(labels.at("3").is_none());
    assert!(labels.at("Subagents").is_none());
    assert_eq!(
        workbench
            .details
            .known_agents(
                state
                    .workspace
                    .threads
                    .get("thread")
                    .map(std::sync::Arc::as_ref),
            )
            .len(),
        2
    );
    let thread = state.workspace.thread_mut("thread")?;
    thread.subagents[1].status = SubagentStatus::Running;
    let labels = render(&mut ui, &state, &mut workbench);
    assert!(labels.at("Previous agents").is_some());
    assert!(labels.at("1").is_some());
    assert!(labels.at("Lineage · 1 running").is_some());
    assert!(labels.at("reviewer").is_some());
    state.workspace.thread_mut("thread")?.subagents.truncate(2);
    let labels = render(&mut ui, &state, &mut workbench);
    assert!(labels.at("Previous agents").is_none());
    assert!(labels.at("reviewer").is_some());
    for count in [1, 0] {
        state
            .workspace
            .thread_mut("thread")?
            .subagents
            .truncate(count);
        let labels = render(&mut ui, &state, &mut workbench);
        assert!(labels.at("Previous agents").is_none());
        assert!(labels.at("Lineage · 1 running").is_none());
        assert!(labels.at("reviewer").is_none());
        assert!(labels.at("Local environment").is_some());
        assert!(labels.at("Add project script").is_none());
    }
    Ok(())
}

#[tokio::test]
async fn delegated_history_hides_automatic_reviews_but_preserves_real_steers()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{DelegatedTask, Run, RunStatus, SteeredMessage};
    let mut workspace = Workspace::default();
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "test".into(),
    };
    workspace.add_project("p".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
    let mut main = Run::new(
        model.clone(),
        Default::default(),
        "main".into(),
        "Check the changes".into(),
        vec![],
    );
    main.start();
    main.update_reply("summary".into(), "All four checks passed.", true);
    main.finish(RunStatus::Completed, None);
    let main_reply = main.replies[0].id.to_string();
    let origin = main.id;
    workspace.thread_mut("t")?.runs.push(main);
    let mut automatic_replies = Vec::new();
    for (seconds, title) in [
        (6, "Review changes"),
        (2, "Check queue"),
        (1, "Verify history"),
        (1, "Run tests"),
    ] {
        let id = uuid::Uuid::new_v4();
        let child = id.to_string();
        workspace.open_thread(child.clone(), "p".into(), title.into(), model.clone())?;
        let worker = workspace.thread_mut(&child)?;
        worker.begin("task".into(), title.into(), None)?;
        worker.start_run()?;
        worker.runs[0].finish(RunStatus::Completed, None);
        workspace.delegated_tasks.insert(
            id,
            DelegatedTask {
                id,
                parent_run: origin,
                parent_thread: "t".into(),
                child_thread: child,
                wake_parent: true,
                cancelled: false,
                acknowledged: false,
                delivered: true,
            },
        );
        let mut wake = Run::new(
            model.clone(),
            Default::default(),
            format!("ice-task-completion:{id}"),
            "private payload".into(),
            vec![],
        );
        if seconds != 2 {
            wake.update_reply("review".into(), "Automatic review of a child task", true);
            automatic_replies.push(wake.replies[0].id.to_string());
        }
        if seconds == 6 {
            wake.record_steering(SteeredMessage {
                receipt: None,
                id: "real-message".into(),
                text: "Keep this follow-up".into(),
                attachments: vec![],
                created_at: wake.requested_at.clone(),
            });
        }
        wake.finish(
            if seconds == 1 {
                RunStatus::Completed
            } else {
                RunStatus::Interrupted
            },
            None,
        );
        wake.started_at = Some("2026-12-18T12:14:00Z".into());
        wake.completed_at = Some(format!("2026-12-18T12:14:0{seconds}Z"));
        workspace.thread_mut("t")?.runs.push(wake);
    }
    let thread = workspace.thread_mut("t")?;
    let mut ordinary = Run::new(
        model,
        Default::default(),
        "prompt".into(),
        "User turn".into(),
        vec![],
    );
    ordinary.finish(RunStatus::Interrupted, None);
    ordinary.started_at = Some("2026-12-18T12:15:00Z".into());
    ordinary.completed_at = Some("2026-12-18T12:15:09Z".into());
    thread.runs.push(ordinary);
    let mut transcript = transcript::Transcript::default();
    let _ = transcript.sync(Some(thread), None, None);
    let mut ui = Interface::new(Size::new(800., 800.)).await?;
    let view = transcript.view(
        transcript::Conversation {
            workspace: &workspace,
            providers: None,
            thread: workspace.threads.get("t").map(AsRef::as_ref),
            pending: None,
            cached_skills: Vec::new(),
            citation: None,
            side_chat_embedded: false,
        },
        None,
        Appearance::Graphite.colors(),
        Default::default(),
        transcript::MessageColumn {
            left: 0.0,
            width: 760.,
        },
        transcript::ForkButton::Hidden,
    );
    let (labels, _) = ui.prepare(view, None);
    assert!(
        labels
            .containers
            .contains_key(&transcript::navigation::message_id("t", "real-message"))
    );
    assert!(labels.at("Stopped after 9s").is_some());
    for seconds in [1, 2, 6] {
        assert!(labels.at(&format!("Stopped after {seconds}s")).is_none());
    }
    assert!(
        labels
            .containers
            .contains_key(&transcript::navigation::message_id("t", &main_reply))
    );
    for id in automatic_replies {
        assert!(
            !labels
                .containers
                .contains_key(&transcript::navigation::message_id("t", &id))
        );
    }
    assert!(labels.at("Delegated task completed").is_none());
    assert!(labels.at("Delegated task stopped").is_none());
    Ok(())
}

#[tokio::test]
async fn delegated_subagents_appear_in_thread_details_and_system_wakeups_stay_out_of_composer()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{DelegatedTask, QueuedRun, Run, RunStatus};
    use uuid::Uuid;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5.4".into(),
    };
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "parent".into(),
        "project".into(),
        "Main thread".into(),
        model.clone(),
    )?;
    state.workspace.open_thread(
        "child-running".into(),
        "project".into(),
        "Active worker".into(),
        model.clone(),
    )?;
    state.workspace.open_thread(
        "child-done".into(),
        "project".into(),
        "Finished worker".into(),
        model.clone(),
    )?;

    let parent_run_id = {
        let parent = state.workspace.thread_mut("parent")?;
        parent.begin("m1".into(), "Delegate work".into(), None)?;
        let run = parent.runs.last_mut().ok_or("missing parent run")?;
        run.start();
        run.id
    };

    let running_task = Uuid::new_v4();
    let done_task = Uuid::new_v4();
    {
        let child = state.workspace.thread_mut("child-running")?;
        child.metadata.parent_thread = Some("parent".into());
        child.metadata.delegated_task = Some(running_task);
        child.begin("c1".into(), "Run active check".into(), None)?;
        child.runs.last_mut().ok_or("missing child run")?.start();
    }
    {
        let child = state.workspace.thread_mut("child-done")?;
        child.metadata.parent_thread = Some("parent".into());
        child.metadata.delegated_task = Some(done_task);
        child.begin("c2".into(), "Run finished check".into(), None)?;
        let run = child.runs.last_mut().ok_or("missing child run")?;
        run.start();
        run.finish(RunStatus::Completed, None);
    }

    state.workspace.delegated_tasks.insert(
        running_task,
        DelegatedTask {
            id: running_task,
            parent_thread: "parent".into(),
            parent_run: parent_run_id,
            child_thread: "child-running".into(),
            wake_parent: true,
            cancelled: false,
            acknowledged: false,
            delivered: false,
        },
    );
    state.workspace.delegated_tasks.insert(
        done_task,
        DelegatedTask {
            id: done_task,
            parent_thread: "parent".into(),
            parent_run: parent_run_id,
            child_thread: "child-done".into(),
            wake_parent: true,
            cancelled: false,
            acknowledged: false,
            delivered: true,
        },
    );

    // Queue both a system delegated-task completion wakeup and a real user follow-up.
    let parent = state.workspace.thread_mut("parent")?;
    parent.queued.push(QueuedRun {
        hold: None,
        run: Run::new(
            model.clone(),
            Default::default(),
            format!("ice-task-completion:{done_task}"),
            "Your delegated task has ended.".into(),
            Vec::new(),
        ),
        fresh_context: false,
    });
    parent.queued.push(QueuedRun {
        hold: None,
        run: Run::new(
            model,
            Default::default(),
            "user-queued-1".into(),
            "Follow up question".into(),
            Vec::new(),
        ),
        fresh_context: false,
    });

    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::Thread("parent".into())),
        &state,
        &mut settings,
    );
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);

    // Delegated subagents appear in Thread Details: active directly, finished under Previous agents.
    assert!(labels.at("Lineage · 1 running").is_some());
    assert!(labels.at("Active worker").is_some());
    assert!(labels.at("Previous agents").is_some());
    assert!(labels.at("1").is_some());

    // System delivery wakeup stays out of the composer; only the user queued message shows as Queued 1.
    assert!(labels.at("Queued 1 · Delegated task completed").is_none());
    assert!(labels.at("Queued 2 · Follow up question").is_none());
    assert!(labels.at("Queued 1 · Follow up question").is_some());

    // Clicking the delegated row opens the child thread, whose Details shows the parent link.
    let active_pos = labels.at("Active worker").ok_or("missing Active worker")?;
    let mut emitted = Vec::new();
    for event in [
        mouse::Event::CursorMoved {
            position: active_pos,
        },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        emitted.extend(
            ui.prepare(
                workbench.view(&state, &settings, ui.viewport, false),
                Some((Event::Mouse(event), active_pos)),
            )
            .1,
        );
    }
    for message in emitted {
        let _ = workbench.update(message, &state, &mut settings);
    }
    assert_eq!(workbench.thread.as_deref(), Some("child-running"));
    let (child_labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    assert!(child_labels.at("Lineage").is_some());
    assert!(child_labels.at("Main thread").is_some());

    // A new conversation in the same directory has neither of the parent's workers.
    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::NewThread),
        &state,
        &mut settings,
    );
    state.workspace.open_thread(
        "other".into(),
        "project".into(),
        "Other conversation".into(),
        state.workspace.threads["parent"].model.clone(),
    )?;
    let _ = workbench.open_thread_by_id("other".into(), &state);
    let (other, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    assert!(other.at("Local environment").is_some());
    assert!(other.at("Lineage · 1 running").is_none());
    assert!(other.at("Previous agents").is_none());
    let _ = workbench.open_thread_by_id("parent".into(), &state);
    let (restored, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    assert!(restored.at("Active worker").is_some());
    assert!(restored.at("Previous agents").is_some());
    Ok(())
}

#[tokio::test]
async fn markdown_tables_wrap_long_cells_and_scroll_in_narrow_lanes()
-> Result<(), Box<dyn std::error::Error>> {
    load_desktop_fonts()?;
    let mut workspace = Workspace::default();
    workspace.add_project("project".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Prompt".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    let identifier = "long_tool_identifier".repeat(10);
    let response = format!(
        "| Tool | Status | Output |\n| --- | --- | --- |\n| `{identifier}` | Ready | Result |",
    );
    run.update_reply("response".into(), &response, true);

    let mut transcript = transcript::Transcript::default();
    let _ = transcript.sync(Some(thread), None, None);
    let empty_ws = Workspace::default();
    let view = |width| {
        transcript.view(
            transcript::Conversation {
                workspace: &empty_ws,
                providers: None,
                thread: Some(thread),
                pending: None,
                cached_skills: Vec::new(),
                citation: None,
                side_chat_embedded: false,
            },
            None,
            Appearance::Light.colors(),
            Default::default(),
            transcript::MessageColumn { left: 0.0, width },
            transcript::ForkButton::Hidden,
        )
    };
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(640.0, 480.0),
    };
    assert!(ui.prepare(view(640.0), None).0.horizontal_scroll.is_empty());

    ui.viewport.width = 260.0;
    let (layout, _) = ui.prepare(view(260.0), None);
    let [table] = layout.horizontal_scroll.as_slice() else {
        return Err("expected one horizontally scrollable table".into());
    };
    assert_eq!(table.offset, 0.0);
    assert!(table.bounds.x + table.bounds.width <= ui.viewport.width);
    let scroll = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels {
            x: -table.max_offset,
            y: 0.0,
        },
    });
    ui.prepare(view(260.0), Some((scroll, table.bounds.center())));
    let (layout, _) = ui.prepare(view(260.0), None);
    let [table] = layout.horizontal_scroll.as_slice() else {
        return Err("expected the table after scrolling".into());
    };
    // Iced rounds the painted scroll offset to a whole pixel.
    assert_eq!(table.offset, table.max_offset.round());
    Ok(())
}

#[tokio::test]
async fn inline_html_uses_the_same_column_as_other_replies()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::visualization::{END, PREFIX};
    use settings::ChatWidth;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    let mut add_reply = |id: &str, text: &str| -> Result<Id, Box<dyn std::error::Error>> {
        thread.begin(id.into(), "Prompt".into(), None)?;
        let run = thread.runs.last_mut().ok_or("missing run")?;
        run.update_reply("reply".into(), text, true);
        run.finish(ice::orchestration::RunStatus::Completed, None);
        let reply = run.replies.first().ok_or("missing reply")?;
        Ok(transcript::navigation::message_id(
            "thread",
            &reply.id.to_string(),
        ))
    };
    let prose_id = add_reply("first", "Regular reply")?;
    let marker = format!(r#"{PREFIX}{{"path":"diagram.html","height":751}}{END}"#);
    let html_id = add_reply("second", &marker)?;
    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let mut ui = Interface::new(Size::new(1440.0, 1200.0)).await?;
    for (width, mode, details) in [
        (1440.0, ChatWidth::Comfortable, true),
        (2000.0, ChatWidth::Comfortable, false),
        (2000.0, ChatWidth::Wide, true),
        (1440.0, ChatWidth::Full, false),
        (850.0, ChatWidth::Comfortable, false),
    ] {
        ui.viewport.width = width;
        settings.preferences.chat_width = mode;
        settings.preferences.show_details = details;
        let view = workbench.view(&state, &settings, ui.viewport, false);
        let (labels, _) = ui.prepare(view, None);
        let prose = labels.containers.get(&prose_id).ok_or("missing prose")?;
        let html = labels.containers.get(&html_id).ok_or("missing preview")?;
        assert_eq!(html.height, 751.0);
        assert_eq!((html.x, html.width), (prose.x, prose.width));
    }
    Ok(())
}

#[tokio::test]
async fn transcript_scrollbar_reaches_the_right_edge_with_details_open()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::RunStatus;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = true;
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    for index in 0..12 {
        thread.begin(format!("prompt-{index}"), format!("Prompt {index}"), None)?;
        let run = thread.runs.last_mut().ok_or("missing run")?;
        run.update_reply("response".into(), "Agent response", true);
        run.finish(RunStatus::Completed, None);
    }

    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let frame = |ui: &mut Interface, settings: &Settings, input| {
        ui.prepare(workbench.view(&state, settings, ui.viewport, false), input)
    };
    let (labels, _) = frame(&mut ui, &settings, None);
    let details = labels
        .at("Local environment")
        .ok_or("missing details card")?;
    let [timeline] = labels.vertical_scroll.as_slice() else {
        return Err("expected one scrollable transcript".into());
    };
    let timeline_right = timeline.bounds.x + timeline.bounds.width;
    let window_right = ui.viewport.width - titlebar::RESIZE_BORDER;
    assert!(
        (timeline_right - window_right).abs() <= 2.0,
        "transcript scrollbar should reach the right edge of the window ({timeline_right} vs {window_right})"
    );

    let thumb = Point::new(timeline_right - 5.0, timeline.bounds.y + 6.0);
    assert!(
        thumb.x > details.x,
        "scrollbar thumb should stay clear to the right of the floating details card ({} vs {})",
        thumb.x,
        details.x
    );
    let drag_to = Point::new(thumb.x, thumb.y + 100.0);
    for (event, point) in [
        (mouse::Event::ButtonPressed(mouse::Button::Left), thumb),
        (mouse::Event::CursorMoved { position: drag_to }, drag_to),
        (mouse::Event::ButtonReleased(mouse::Button::Left), drag_to),
    ] {
        frame(&mut ui, &settings, Some((Event::Mouse(event), point)));
    }
    let (dragged, _) = frame(&mut ui, &settings, None);
    let [dragged] = dragged.vertical_scroll.as_slice() else {
        return Err("missing transcript after dragging".into());
    };
    assert!(dragged.offset > timeline.offset);

    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
    });
    let (_, messages) = frame(&mut ui, &settings, Some((wheel, drag_to)));
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::Transcript(transcript::Message::Scrolled { position, .. }) if *position < dragged.offset
    )));

    let (labels, _) = frame(&mut ui, &settings, None);
    settings.preferences.show_details = false;
    let (without_details, _) = frame(&mut ui, &settings, None);
    assert_eq!(without_details.vertical_scroll, labels.vertical_scroll);
    assert!(without_details.at("Local environment").is_none());
    Ok(())
}

#[tokio::test]
async fn right_panel_motion_keeps_multi_environment_chat_state()
-> Result<(), Box<dyn std::error::Error>> {
    use ice_desktop_environments::{Item, Kind, Overview, State};

    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = false;
    let mut state = active_prompt_backend(directory.path())?;
    state.session = Some(Session::open_with_config(
        &directory.path().join("state"),
        ice::config::ConfigFile::new(directory.path().join("config.toml")),
    )?);
    let run = &mut state.workspace.thread_mut("thread")?.runs[0];
    run.update_reply(
        "response".into(),
        &"A paragraph of **markdown** in the transcript.\n\n".repeat(45),
        true,
    );
    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    wb.sidebar.environment_width = Some(304.0);
    let switcher = State::default();
    let item = |kind, name: &str| Item {
        id: uuid::Uuid::new_v4(),
        kind,
        name: name.into(),
        host: String::new(),
        last_thread: String::new(),
        running: 0,
        waiting: 0,
        online: true,
    };
    let local = item(Kind::Local, "Windows");
    let wsl = item(Kind::Wsl, "Ubuntu");
    let mut ui = Interface::new(Size::new(1440.0, 860.0)).await?;
    let mut frame = |wb: &Workbench, settings: &Settings, event| {
        let mut sidebar = wb.sidebar_view(&state, settings);
        sidebar.environments = Some(Overview {
            items: vec![local.clone(), wsl.clone()],
            active: local.id,
            pins: &[],
            state: &switcher,
        });
        ui.prepare(
            wb.view_with_sidebar(&state, settings, ui.viewport, false, sidebar),
            event,
        )
        .0
    };
    let initial = frame(&wb, &settings, None);
    let editor = initial.composer_editor.ok_or("editor")?.center();
    let timeline = initial.vertical_scroll.first().ok_or("transcript")?.bounds;
    let thumb = Point::new(timeline.x + timeline.width - 5.0, timeline.y + 6.0);
    let drag = Point::new(thumb.x, thumb.y + 90.0);
    for (event, point) in [
        (mouse::Event::ButtonPressed(mouse::Button::Left), thumb),
        (mouse::Event::CursorMoved { position: drag }, drag),
        (mouse::Event::ButtonReleased(mouse::Button::Left), drag),
        (mouse::Event::ButtonPressed(mouse::Button::Left), editor),
        (mouse::Event::ButtonReleased(mouse::Button::Left), editor),
    ] {
        frame(&wb, &settings, Some((Event::Mouse(event), point)));
    }
    let before = frame(&wb, &settings, None);
    let focused = Id::from("composer-editor");
    assert!(before.focused.contains(&focused));
    let offset = before.vertical_scroll[0].offset;
    assert!(offset > 0.0);
    motion::with_enabled_for_test(true, || {
        for _ in 0..2 {
            let _ = wb.update(
                Message::RightPanel(right_panel::Message::Toggle),
                &state,
                &mut settings,
            );
            assert!(wb.right_panel.is_layout_animating());
            for _ in 0..30 {
                let labels = frame(&wb, &settings, None);
                assert!(labels.focused.contains(&focused));
                assert_eq!(labels.vertical_scroll[0].offset, offset);
                if !wb.right_panel.is_layout_animating() {
                    break;
                }
                assert_eq!(labels.vertical_scroll[0].bounds.width, timeline.width);
                let _ = wb.advance_motion(1.0 / 60.0);
            }
            assert!(!wb.right_panel.is_layout_animating());
        }
    });
    Ok(())
}

#[tokio::test]
async fn reopening_right_terminal_only_reports_settled_grid_sizes()
-> Result<(), Box<dyn std::error::Error>> {
    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let session = Session::open_with_config(
        &directory.path().join("state"),
        ice::config::ConfigFile::new(directory.path().join("config.toml")),
    )?;
    let root = directory.path().join("workspace");
    std::fs::create_dir_all(&root)?;
    session.open_project(&root, directory.path())?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace = session.snapshot()?;
    state.session = Some(session.clone());
    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let mut ui = Interface::new(Size::new(1440.0, 860.0)).await?;
    let mut redraw = |wb: &mut Workbench, settings: &mut Settings| {
        let event = Event::Window(iced::window::Event::RedrawRequested(
            iced::time::Instant::now(),
        ));
        let (_, messages) = ui.prepare(
            wb.view(&state, settings, ui.viewport, false),
            Some((event, Point::ORIGIN)),
        );
        let mut sizes = Vec::new();
        for message in messages {
            if let Message::Terminal(terminal::Message::Viewport(ref viewport)) = message {
                sizes.push(viewport.clone());
            }
            let _ = wb.update(message, &state, settings);
        }
        sizes
    };

    let _ = wb.update(
        Message::RightPanel(right_panel::Message::Open(Surface::Files)),
        &state,
        &mut settings,
    );
    // Keep the driver receiver alive while exercising subsequent tab opens.
    let _terminal_driver = wb.update(
        Message::RightPanel(right_panel::Message::Open(Surface::Terminal)),
        &state,
        &mut settings,
    );
    assert_eq!(wb.terminal.dock(), Some(terminal::Dock::Right));
    assert_eq!(redraw(&mut wb, &mut settings).len(), 1);
    motion::with_enabled_for_test(true, || {
        for (action, expected_resizes) in [
            (right_panel::Message::Toggle, 0),
            (right_panel::Message::Toggle, 0),
            (right_panel::Message::Expand, 1),
            (right_panel::Message::Expand, 1),
        ] {
            let _ = wb.update(Message::RightPanel(action), &state, &mut settings);
            assert!(wb.right_panel.is_layout_animating());
            for _ in 0..30 {
                if !wb.right_panel.is_layout_animating() {
                    break;
                }
                let sizes = redraw(&mut wb, &mut settings);
                assert!(sizes.is_empty(), "transient terminal resize: {sizes:?}");
                let _ = wb.advance_motion(1.0 / 60.0);
            }
            assert!(!wb.right_panel.is_layout_animating());
            assert_eq!(redraw(&mut wb, &mut settings).len(), expected_resizes);
            assert!(redraw(&mut wb, &mut settings).is_empty());
        }
    });
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::Resize(0.55)),
        &state,
        &mut settings,
    );
    assert_eq!(redraw(&mut wb, &mut settings).len(), 1);
    assert!(redraw(&mut wb, &mut settings).is_empty());

    let _ = wb.update(
        Message::RightPanel(right_panel::Message::NewTerminal),
        &state,
        &mut settings,
    );
    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let locale = i18n::current();
    assert!(labels.at(locale.panels().terminal_starting).is_some());
    let files = labels
        .at(locale.panels().surface_files)
        .ok_or("files tab")?;
    let first = labels.at(&locale.terminal_tab(1)).ok_or("terminal 1 tab")?;
    let second = labels.at(&locale.terminal_tab(2)).ok_or("terminal 2 tab")?;
    assert!(files.x < first.x && first.x < second.x);
    for point in [files, first, second] {
        assert!(
            point.y < titlebar::HEIGHT,
            "tab outside title bar: {point:?}"
        );
    }
    assert!(!labels.text.iter().any(|(text, bounds)| {
        text == locale.panels().surface_terminal && bounds.y < titlebar::HEIGHT
    }));
    for (point, expected) in [(files, Surface::Files), (first, Surface::Terminal)] {
        for event in [
            mouse::Event::CursorMoved { position: point },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                wb.view(&state, &settings, ui.viewport, false),
                Some((Event::Mouse(event), point)),
            );
            for message in messages {
                let _ = wb.update(message, &state, &mut settings);
            }
        }
        assert_eq!(wb.right_panel.active(), Some(&expected));
    }
    assert_eq!(
        wb.terminal.right_tabs().map(|(_, selected)| selected),
        Some(1)
    );
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn opening_and_closing_right_panel_preserves_transcript_scroll_position()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("workspace");
    std::fs::create_dir_all(&root)?;
    let session = Session::open_with_config(
        &directory.path().join("state"),
        ice::config::ConfigFile::new(directory.path().join("config.toml")),
    )?;
    let project = session.open_project(&root, directory.path())?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace = session.snapshot()?;
    state.session = Some(session);
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5.4".into(),
    };
    state
        .workspace
        .open_thread("thread".into(), project.id, "Long thread".into(), model)?;
    let thread = state.workspace.thread_mut("thread")?;
    for index in 0..24 {
        thread.begin(
            format!("m-{index}"),
            format!("Prompt {index}: keep the conversation scrollable across panel transitions."),
            None,
        )?;
        let run = thread.runs.last_mut().ok_or("missing run")?;
        run.update_reply(
            format!("r-{index}"),
            &format!(
                "Response {index}: line one of a longer reply that wraps cleanly when the right panel opens.\n\nSecond paragraph for turn {index}."
            ),
            true,
        );
        run.finish(ice::orchestration::RunStatus::Completed, None);
    }

    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let mut ui = Interface::new(Size::new(1440.0, 860.0)).await?;
    let transcript_id = transcript::navigation::transcript_id("thread");
    let scroll_offset = |labels: &Labels| -> Option<f32> {
        labels
            .vertical_scroll
            .iter()
            .find(|scroll| scroll.id.as_ref() == Some(&transcript_id))
            .map(|scroll| scroll.offset)
    };

    let (initial, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let timeline = initial
        .vertical_scroll
        .iter()
        .find(|scroll| scroll.id.as_ref() == Some(&transcript_id))
        .ok_or("missing transcript scroll area")?;
    let center = timeline.bounds.center();

    // Scroll down to the bottom of the transcript.
    let wheel_down = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels {
            x: 0.0,
            y: -20_000.0,
        },
    });
    let (_, messages) = ui.prepare(
        wb.view(&state, &settings, ui.viewport, false),
        Some((wheel_down, center)),
    );
    for message in messages {
        let _ = wb.update(message, &state, &mut settings);
    }
    let (at_bottom, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let bottom_offset = scroll_offset(&at_bottom).ok_or("missing transcript at bottom")?;
    assert!(
        bottom_offset > 400.0,
        "expected transcript scrolled near bottom, got {bottom_offset}"
    );

    motion::with_enabled_for_test(true, || -> Result<(), Box<dyn std::error::Error>> {
        // Open right panel (Closed -> Split) and animate to settled.
        let _ = wb.update(
            Message::RightPanel(right_panel::Message::Toggle),
            &state,
            &mut settings,
        );
        assert_eq!(wb.right_panel.layout(), right_panel::Layout::Split);
        let (mid_open, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
        assert!(
            scroll_offset(&mid_open).unwrap_or(0.0) > 400.0,
            "opening right panel must not reset transcript scroll to top on frame 0"
        );
        for _ in 0..40 {
            let _ = wb.advance_motion(1.0 / 60.0);
        }
        let (opened, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
        assert!(
            scroll_offset(&opened).unwrap_or(0.0) > 400.0,
            "settled split right panel must preserve transcript scroll"
        );

        // Expand right panel (Split -> Expanded) then restore (Expanded -> Split).
        let _ = wb.update(
            Message::RightPanel(right_panel::Message::Expand),
            &state,
            &mut settings,
        );
        for _ in 0..40 {
            let _ = wb.advance_motion(1.0 / 60.0);
        }
        let _ = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
        let _ = wb.update(
            Message::RightPanel(right_panel::Message::Expand),
            &state,
            &mut settings,
        );
        for _ in 0..40 {
            let _ = wb.advance_motion(1.0 / 60.0);
        }
        let (restored, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
        assert!(
            scroll_offset(&restored).unwrap_or(0.0) > 400.0,
            "restoring from expanded right panel must preserve transcript scroll"
        );

        // Close right panel (Split -> Closed) and animate all the way to settled.
        let _ = wb.update(
            Message::RightPanel(right_panel::Message::Toggle),
            &state,
            &mut settings,
        );
        assert_eq!(wb.right_panel.layout(), right_panel::Layout::Closed);
        for _ in 0..40 {
            let _ = wb.advance_motion(1.0 / 60.0);
        }
        assert!(!wb.right_panel.is_animating());
        let (closed, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
        assert!(
            scroll_offset(&closed).unwrap_or(0.0) > 400.0,
            "closing right panel after animation settles must not jump transcript to top"
        );
        Ok(())
    })?;

    // Reflow while pinned to bottom keeps following instead of flipping follow off.
    let thread = state
        .workspace
        .threads
        .get("thread")
        .map(std::sync::Arc::as_ref);
    let _ = wb.transcript.update(
        transcript::Message::Scrolled {
            thread: "thread".into(),
            remaining: 0.0,
            position: 1400.0,
            content_height: 2000.0,
            viewport_height: 600.0,
        },
        thread,
        None,
    );
    let _ = wb.transcript.update(
        transcript::Message::Scrolled {
            thread: "thread".into(),
            remaining: 800.0,
            position: 1400.0,
            content_height: 2800.0,
            viewport_height: 600.0,
        },
        thread,
        None,
    );
    let (after_reflow, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(
        after_reflow.at("Jump to latest").is_none(),
        "content reflow while at bottom must keep bottom-follow active"
    );

    // Manual upward scroll breaks out of bottom-follow.
    let _ = wb.transcript.update(
        transcript::Message::Scrolled {
            thread: "thread".into(),
            remaining: 1000.0,
            position: 1200.0,
            content_height: 2800.0,
            viewport_height: 600.0,
        },
        thread,
        None,
    );
    let (after_scroll_up, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(
        after_scroll_up.at("Jump to latest").is_some(),
        "manual upward scroll must disengage bottom-follow"
    );
    Ok(())
}

#[tokio::test]
async fn overflowing_thread_and_model_lists_keep_controls_clear_of_scrollbars()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::provider::{ProviderCatalog, ProviderDriver};
    use ice::{config::ConfigFile, orchestration::ProviderModel};

    let folder = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(folder.path());
    let config = ConfigFile::new(folder.path().join("config.toml"));
    let disabled = ["codex", "claude", "opencode", "pi"]
        .map(|driver| format!("[providers.{driver}]\ndriver = \"{driver}\"\nenabled = false\n"))
        .concat();
    std::fs::write(config.path(), disabled)?;
    let session = Session::open_with_config(&folder.path().join("userdata"), config)?;
    let mut state = Backend::default();
    state.session = Some(session.clone());
    state.workspace.add_project(
        "project".into(),
        folder.path().into(),
        "Project".into(),
        None,
    )?;
    let model = ModelSelection {
        instance_id: "codex-00".into(),
        model: "model-00".into(),
    };
    for number in 0..24 {
        state.workspace.open_thread(
            format!("thread-{number}"),
            "project".into(),
            format!("Thread {number}"),
            model.clone(),
        )?;
    }
    state.providers = Some(
        (0..10)
            .map(|provider| {
                let instance_id = format!("codex-{provider:02}");
                let models = (0..16)
                    .map(|number| ProviderModel {
                        slug: format!("model-{number:02}"),
                        name: format!("Model {number:02}"),
                        is_default: number == 0,
                        reasoning_efforts: vec!["high".into()],
                        default_reasoning_effort: Some("high".into()),
                        fast_service_tier: None,
                        supports_fast: false,
                    })
                    .collect();
                (
                    instance_id.clone(),
                    ProviderCatalog {
                        instance_settings: None,
                        instance_id,
                        display_name: format!("Codex {provider:02}"),
                        driver: ProviderDriver::Codex,
                        enabled: true,
                        command: None,
                        project_enabled: Default::default(),
                        custom_models: Vec::new(),
                        runtime: Default::default(),
                        models,
                        installed: true,
                        available: true,
                        checked_at: String::new(),
                        error: None,
                    },
                )
            })
            .collect(),
    );
    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(850.0, 545.0),
    };
    let frame = |ui: &mut Interface, workbench: &Workbench, settings: &Settings, input| {
        ui.prepare(workbench.view(&state, settings, ui.viewport, false), input)
    };
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(
        labels
            .vertical_scroll
            .iter()
            .any(|list| list.bounds.x < 20.0 && list.bounds.width - list.content_width >= 14.0)
    );

    let open = workbench
        .composer
        .shortcut(Shortcut::ModelPicker)
        .ok_or("Missing model picker shortcut")?;
    let _ = workbench.update(Message::Composer(open), &state, &mut settings);
    let (open, _) = frame(&mut ui, &workbench, &settings, None);
    let model_list = Id::new("model-picker:models");
    let models = open
        .vertical_scroll
        .iter()
        .find(|list| list.id.as_ref() == Some(&model_list))
        .ok_or("Missing scrollable models")?;
    assert!(models.bounds.width - models.content_width >= 14.0);
    assert!(
        open.vertical_scroll.iter().any(
            |list| list.content_width == 37.0 && list.bounds.width - list.content_width >= 14.0
        )
    );
    let bar = Point::new(
        models.bounds.x + models.bounds.width - 5.0,
        models.bounds.y + 5.0,
    );
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        assert!(
            frame(
                &mut ui,
                &workbench,
                &settings,
                Some((Event::Mouse(event), bar))
            )
            .1
            .is_empty()
        );
    }
    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
    });
    frame(&mut ui, &workbench, &settings, Some((wheel, bar)));
    let (scrolled, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(
        scrolled
            .vertical_scroll
            .iter()
            .any(|list| list.id.as_ref() == Some(&model_list) && list.offset > models.offset)
    );
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires ICE_TEST_SSH_INSTALL_TARGET with an empty, disposable Linux home and a bundled server"]
async fn ssh_installation_waits_for_consent_then_connects() -> Result<(), Box<dyn std::error::Error>>
{
    use ice_desktop_settings::{
        Action, Message as SettingsMessage, Page, providers::Message as Provider,
    };
    use iced::futures::StreamExt;

    async fn next(action: Action) -> Result<SettingsMessage, Box<dyn std::error::Error>> {
        let Action::Task(task) = action else {
            return Err("missing SSH task".into());
        };
        let mut stream = iced_runtime::task::into_stream(task).ok_or("missing SSH stream")?;
        let event = tokio::time::timeout(std::time::Duration::from_secs(90), stream.next()).await?;
        let Some(iced_runtime::Action::Output(message)) = event else {
            return Err("missing SSH result".into());
        };
        Ok(message)
    }

    let target = std::env::var("ICE_TEST_SSH_INSTALL_TARGET")?;
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let state = Backend::default();
    let workbench = Workbench::default();
    let mut ui = Interface::new(Size::new(1100.0, 720.0)).await?;
    settings.show(None);
    settings.update(SettingsMessage::Page(Page::Environments));
    let provider = SettingsMessage::Provider;
    settings.update(provider(Provider::ToggleSsh));
    settings.update(provider(Provider::SshTarget(target)));
    for cancel in [true, false] {
        let event = next(settings.update(provider(Provider::ConnectSsh))).await?;
        let SettingsMessage::Provider(Provider::SshPaired(attempt, _)) = &event else {
            return Err("expected SSH response".into());
        };
        let confirm = provider(Provider::InstallSsh(*attempt));
        assert!(matches!(settings.update(event), Action::None));
        assert_eq!(settings.take_error(), None);
        let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
        assert!(labels.at(i18n::providers().ssh_install_connect).is_some());
        assert!(settings.connections().is_empty());
        if cancel {
            settings.dismiss();
            assert!(settings.is_open());
            assert!(matches!(settings.update(confirm), Action::None));
            continue;
        }
        let install = settings.update(confirm.clone());
        assert!(matches!(settings.update(confirm), Action::None));
        let paired = next(install).await?;
        let subscribe = settings.update(paired);
        assert_eq!(settings.take_error(), None);
        settings.update(next(subscribe).await?);
        assert_eq!(settings.take_error(), None);
        assert!(settings.active_connection().is_some());
    }
    Ok(())
}

#[tokio::test]
async fn information_notification_fits_its_text_below_the_titlebar()
-> Result<(), Box<dyn std::error::Error>> {
    load_desktop_fonts()?;
    let mut ui = Interface::new(Size::new(1100.0, 720.0)).await?;
    let mut wb = Workbench::default();
    let handoff = uuid::Uuid::new_v4();
    wb.reclaiming.insert(handoff);
    let _ = wb.update_export(
        export::Event::Reclaimed(handoff, Ok(0)),
        &Backend::default(),
    );
    let title = i18n::current().handoff_synced(0);
    let (labels, _) = ui.prepare(wb.notifications.overlay(Space::new().into()), None);
    let text = labels
        .text_bounds(&title)
        .ok_or("missing notification title")?;
    let close = *labels.focusable.first().ok_or("missing close button")?;
    assert!(
        text.y >= titlebar::HEIGHT && text.y < titlebar::HEIGHT + 48.0,
        "{text:?}"
    );
    assert!((text.center_x() - ui.viewport.width / 2.0).abs() < 1.0);
    assert!((close.y - text.center_y()).abs() < 1.0);
    assert!((12.0..32.0).contains(&(close.x - text.x - text.width)));

    ui.viewport.width = 240.0;
    let (labels, _) = ui.prepare(wb.notifications.overlay(Space::new().into()), None);
    let wrapped = labels.text_bounds(&title).ok_or("missing wrapped title")?;
    let close = *labels.focusable.first().ok_or("missing close button")?;
    assert!(wrapped.height > text.height);
    assert!(wrapped.x + wrapped.width < close.x - 10.0);
    assert!(close.x < ui.viewport.width - 12.0);
    Ok(())
}

#[tokio::test]
async fn settings_error_is_visible_and_dismissible_above_the_dialog()
-> Result<(), Box<dyn std::error::Error>> {
    use iced::advanced::Renderer as _;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let state = Backend::default();
    let mut workbench = Workbench::default();
    let mut ui = Interface::new(Size::new(1350.0, 720.0)).await?;
    settings.show(None);
    settings.update(crate::app::settings::Message::Page(
        crate::app::settings::Page::Environments,
    ));
    let frame = |ui: &mut Interface, workbench: &Workbench| {
        ui.renderer.reset(Rectangle::with_size(ui.viewport));
        let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
        let pixels = ui.renderer.screenshot(
            Size::new(ui.viewport.width as u32, ui.viewport.height as u32),
            1.0,
            settings.app_theme.colors().background,
        );
        (labels, pixels)
    };
    let (_, before) = frame(&mut ui, &workbench);
    let detail = "Could not connect to the Linux server";
    workbench.show_settings_error(detail.into());
    ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;
    let (labels, after) = frame(&mut ui, &workbench);
    let dialog = labels.containers[&Id::from("settings-dialog")];
    let text = labels.text_bounds(detail).ok_or("missing error details")?;
    let overlap = dialog
        .intersection(&text)
        .ok_or("expected overlap with settings")?;
    let changed = (overlap.y as usize..(overlap.y + overlap.height) as usize).any(|y| {
        let offset = (y * ui.viewport.width as usize + overlap.x as usize) * 4;
        let row = offset..offset + overlap.width as usize * 4;
        before[row.clone()] != after[row]
    });
    assert!(changed, "settings obscured the notification text");
    let close = labels
        .focusable
        .into_iter()
        .find(|point| point.x > ui.viewport.width - 85.0 && point.y > ui.viewport.height - 150.0)
        .ok_or("missing notification close button")?;
    assert!(!dialog.contains(close));
    for event in [
        mouse::Event::CursorMoved { position: close },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let (_, messages) = ui.prepare(
            workbench.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), close)),
        );
        for message in messages {
            assert!(!matches!(
                message,
                Message::Settings(crate::app::settings::Message::Dismiss)
            ));
            let _ = workbench.update(message, &state, &mut settings);
        }
    }
    let redraw = Event::Window(iced::window::Event::RedrawRequested(
        iced::time::Instant::now() + std::time::Duration::from_millis(250),
    ));
    let (_, messages) = ui.prepare(
        workbench.view(&state, &settings, ui.viewport, false),
        Some((redraw, close)),
    );
    for message in messages {
        let _ = workbench.update(message, &state, &mut settings);
    }
    assert!(settings.is_open());
    assert!(workbench.notifications.last_toast().is_none());
    Ok(())
}

#[tokio::test]
async fn a_title_generation_error_appears_as_a_dismissible_bottom_right_notification()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let state = Backend::default();
    let mut workbench = Workbench::default();
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1100.0, 720.0),
    };
    let initial = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    let heading = initial
        .at("Open a workspace")
        .ok_or("missing workspace heading")?;
    let _ = workbench.update(
        Message::ThreadActions(thread_actions::Message::TitleFinished {
            thread_id: "thread".into(),
            result: Err("Fixture error".into()),
        }),
        &state,
        &mut settings,
    );
    let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    let toast = labels
        .at("Could not regenerate title")
        .ok_or("missing title error notification")?;
    assert!(toast.x > ui.viewport.width - 400.0 && toast.y > ui.viewport.height - 150.0);
    assert_eq!(labels.at("Open a workspace"), Some(heading));
    let close = labels
        .focusable
        .into_iter()
        .find(|point| point.x > ui.viewport.width - 85.0 && point.y > ui.viewport.height - 150.0)
        .ok_or("missing notification close button")?;
    // Focus bounds are measured before the toasts finish sliding into place.
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;
    for event in [
        mouse::Event::CursorMoved { position: close },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let (_, messages) = ui.prepare(
            workbench.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), close)),
        );
        for message in messages {
            let _ = workbench.update(message, &state, &mut settings);
        }
    }
    let redraw = Event::Window(iced::window::Event::RedrawRequested(
        iced::time::Instant::now() + std::time::Duration::from_millis(250),
    ));
    let (_, messages) = ui.prepare(
        workbench.view(&state, &settings, ui.viewport, false),
        Some((redraw, close)),
    );
    for message in messages {
        let _ = workbench.update(message, &state, &mut settings);
    }
    let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    assert!(labels.at("Could not regenerate title").is_none());
    Ok(())
}

#[tokio::test]
async fn draft_menu_and_settings_keep_their_layout_when_resized()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Work".into(),
        None,
    )?;
    state.workspace.open_thread(
        "last".into(),
        "project".into(),
        "Last conversation".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    assert_eq!(workbench.thread.as_deref(), Some("last"));
    state.workspace.threads.remove("last");
    let _ = workbench.update(
        Message::ThreadActions(thread_actions::Message::MutationFinished {
            thread_id: "last".into(),
            leave_thread: true,
            result: Ok(()),
        }),
        &state,
        &mut settings,
    );
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let frame = |ui: &mut Interface, workbench: &Workbench, settings: &Settings, input| {
        ui.prepare(workbench.view(&state, settings, ui.viewport, false), input)
    };
    let click = |ui: &mut Interface, workbench: &mut Workbench, settings: &mut Settings, point| {
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = frame(ui, workbench, settings, Some((Event::Mouse(event), point)));
            for message in messages {
                let _ = workbench.update(message, &state, settings);
            }
        }
    };
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Unsent draft").is_none());
    assert!(labels.at("Drafts").is_none());
    let sidebar_width = workbench.sidebar.width(ui.viewport.width);
    assert!(
        !labels
            .text
            .iter()
            .any(|(label, bounds)| label == "Work" && bounds.x < sidebar_width),
        "default thread list should be empty"
    );
    assert!(labels.at("What should we build in").is_some());
    // Freeze the current draft's row until the user leaves the composer.
    let edit = iced::widget::text_editor::Edit::Paste(std::sync::Arc::new("Remember this".into()));
    let _ = workbench.composer.update(
        composer::Message::Edit(iced::widget::text_editor::Action::Edit(edit)),
        None,
    );
    assert!(
        workbench
            .composer
            .draft_rows(|id| workbench.terminal.has_tabs(id))
            .is_empty()
    );
    workbench.composer.select(None, None);
    let _ = workbench.sync(&state);
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Remember this").is_some());
    let draft = labels.at("Unsent draft").ok_or("draft invisible")?;
    let access = labels
        .at("Workspace access")
        .ok_or("workspace access invisible")?;
    click(&mut ui, &mut workbench, &mut settings, access);
    assert!(
        frame(&mut ui, &workbench, &settings, None)
            .0
            .at("Permissions")
            .is_some()
    );
    let _ = workbench.update(Message::Dismiss, &state, &mut settings);
    let right_click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right));
    let (_, messages) = frame(&mut ui, &workbench, &settings, Some((right_click, draft)));
    assert!(!messages.is_empty(), "right click needs an open event");
    for message in messages {
        let _ = workbench.update(message, &state, &mut settings);
    }
    ui.viewport = Size::new(850.0, 545.0);
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Discard draft").is_some());
    let project_settings = labels
        .at("Project settings")
        .ok_or("missing project settings")?;
    click(&mut ui, &mut workbench, &mut settings, project_settings);
    assert!(settings.is_open());
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Project details").is_some());
    let appearance = labels
        .at("Appearance")
        .ok_or("missing settings navigation")?;
    click(&mut ui, &mut workbench, &mut settings, appearance);
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Color mode").is_some());
    assert!(labels.at("Light").is_some());
    assert!(labels.at("Dark").is_some());
    assert!(labels.at("System").is_some());
    assert!(labels.at("Grove").is_some());
    let heading = labels.at("Settings").ok_or("missing settings heading")?;
    click(&mut ui, &mut workbench, &mut settings, heading);
    assert!(settings.is_open());
    click(
        &mut ui,
        &mut workbench,
        &mut settings,
        Point::new(12.0, 12.0),
    );
    assert!(!settings.is_open());
    Ok(())
}

#[tokio::test]
async fn composer_adapts_to_type_size_available_space_and_multiline_input()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = true;
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Example".into(),
        None,
    )?;
    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(style::TEXT_SIZE as f32),
        Some("tiny-skia"),
    )
    .await
    .ok_or("missing renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 784.0),
    };
    let frame = |ui: &mut Interface, wb: &Workbench, settings: &Settings| {
        ui.prepare(wb.view(&state, settings, ui.viewport, false), None)
            .0
    };
    let wide = frame(&mut ui, &workbench, &settings);
    let compact = wide.composer_editor.ok_or("missing input")?;
    assert!((40.0..=85.0).contains(&compact.height), "{compact:?}");
    // Draft page defaults Details closed so the hero and composer stay optically centered.
    assert!(wide.at("Local environment").is_none());
    let shell = wide
        .containers
        .get(&Id::from("composer-shell"))
        .ok_or("missing shell")?;
    let expected_width = super::chat_max_width(
        settings.preferences.chat_width,
        ui.viewport.width - workbench.sidebar.width(ui.viewport.width),
        settings.preferences.typography.input_size(),
        true,
    );
    assert!((shell.width - expected_width).abs() < 2.0, "{shell:?}");
    let cursor = compact.center();
    for event in [
        mouse::Event::CursorMoved { position: cursor },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let (_, messages) = ui.prepare(
            workbench.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), cursor)),
        );
        for message in messages {
            let _ = workbench.update(message, &state, &mut settings);
        }
    }
    for (trigger, notice) in [
        ('/', "Loading provider commands and skills…"),
        ('$', "Loading provider commands and skills…"),
        ('@', "Searching files…"),
    ] {
        use iced::keyboard::{self, Key, key::Named};
        use iced::widget::text_editor::{Action, Edit};
        for action in [Action::SelectAll, Action::Edit(Edit::Insert(trigger))] {
            let _ = workbench
                .composer
                .update(composer::Message::Edit(action), None);
        }
        let opened = frame(&mut ui, &workbench, &settings);
        assert_eq!(opened.composer_editor, Some(compact));
        assert_eq!(
            opened.containers.get(&Id::from("composer-shell")),
            Some(shell)
        );
        let suggestion = opened
            .at(notice)
            .ok_or_else(|| format!("missing suggestions for {trigger}"))?;
        assert!(suggestion.y < shell.y);
        assert!(opened.focused.contains(&Id::from("composer-editor")));
        let key = Key::Named(if trigger == '/' {
            Named::Tab
        } else {
            Named::Escape
        });
        let (_, messages) = ui.prepare(
            workbench.view(&state, &settings, ui.viewport, false),
            Some((
                Event::Keyboard(keyboard::Event::KeyPressed {
                    modified_key: key.clone(),
                    key,
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::empty(),
                    text: None,
                    repeat: false,
                }),
                cursor,
            )),
        );
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::Composer(composer::Message::Suggest(_))))
        );
        assert!(!messages.iter().any(|m| matches!(
            m,
            Message::Composer(composer::Message::Send | composer::Message::SendAlternate)
        )));
        for message in messages {
            let _ = workbench.update(message, &state, &mut settings);
        }
        assert!(frame(&mut ui, &workbench, &settings).at(notice).is_none());
    }
    settings.preferences.typography.input_size = 20;
    let large = frame(&mut ui, &workbench, &settings)
        .composer_editor
        .ok_or("missing input")?;
    assert!(large.height > compact.height && large.width > compact.width);
    // Explicitly opening Details on a wide draft reveals the docked Inspector,
    // which still collapses cleanly when the window narrows.
    let _ = workbench.update(
        Message::Details(details::Message::Toggle),
        &state,
        &mut settings,
    );
    let with_details = frame(&mut ui, &workbench, &settings);
    assert!(with_details.at("Local environment").is_some());
    ui.viewport = Size::new(850.0, 545.0);
    let narrow = frame(&mut ui, &workbench, &settings);
    let field = narrow.composer_editor.ok_or("missing input")?;
    assert!(narrow.at("Local environment").is_none());
    assert!(field.x + field.width <= ui.viewport.width && field.width < large.width);
    let paste =
        iced::widget::text_editor::Edit::Paste(std::sync::Arc::new("multiple lines\n".repeat(40)));
    let _ = workbench.composer.update(
        composer::Message::Edit(iced::widget::text_editor::Action::Edit(paste)),
        None,
    );
    let multiline = frame(&mut ui, &workbench, &settings)
        .composer_editor
        .ok_or("missing input")?;
    assert!(multiline.height > field.height && multiline.height < ui.viewport.height / 3.0);
    Ok(())
}

#[tokio::test]
async fn chat_and_input_font_limits_reflow_independently() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Example".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Read".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    let message = "请读一下这句 ICE Code。";
    thread.begin("prompt".into(), message.into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    for id in ["steer", "continued-steer"] {
        run.record_steering(ice::orchestration::SteeredMessage {
            id: id.into(),
            text: message.into(),
            receipt: None,
            attachments: Vec::new(),
            created_at: run.requested_at.clone(),
        });
    }
    run.update_reply("reply".into(), "短回复。", true);
    run.finish(ice::orchestration::RunStatus::Completed, None);
    let id = run.replies.first().ok_or("missing reply")?.id;
    let reply_id = transcript::navigation::message_id("thread", &id.to_string());
    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(style::TEXT_SIZE as f32),
        Some("tiny-skia"),
    )
    .await
    .ok_or("missing renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::ZERO,
    };

    for viewport in [
        Size::new(850.0, 545.0),
        Size::new(1100.0, 700.0),
        Size::new(1440.0, 784.0),
    ] {
        ui.viewport = viewport;
        let mut measured = Vec::new();
        for (chat, input) in [(8, 8), (24, 8), (24, 24), (8, 24), (8, 8)] {
            let _ = settings.update(settings::Message::ChatFontSize(chat));
            let _ = settings.update(settings::Message::InputFontSize(input));
            assert_eq!(settings.preferences.typography.chat_size(), f32::from(chat));
            assert_eq!(
                settings.preferences.typography.input_size(),
                f32::from(input)
            );
            let labels = ui
                .prepare(workbench.view(&state, &settings, viewport, false), None)
                .0;
            let editor = labels.composer_editor.ok_or("missing input")?;
            let send = labels
                .containers
                .get(&Id::from("composer-send"))
                .ok_or("missing send button")?;
            let reply = labels
                .containers
                .get(&reply_id)
                .ok_or("missing rendered reply")?;
            let message_height = |id| {
                labels
                    .containers
                    .get(&transcript::navigation::message_id("thread", id))
                    .map(|bounds| bounds.height)
                    .ok_or("missing user message")
            };
            // Prompts and steers share their text layout. Only the first
            // message in the steer group has an extra row for its marker.
            assert_eq!(
                message_height("prompt")?,
                message_height("continued-steer")?
            );
            assert!(message_height("steer")? > message_height("continued-steer")?);
            assert!(editor.width > 0.0 && reply.width > 0.0);
            assert!(send.y >= editor.y + editor.height && send.y + send.height <= viewport.height);
            assert!(send.x >= editor.x && send.x + send.width <= viewport.width);
            if viewport.width == 1100.0 {
                assert_eq!(
                    labels.at("Local environment").is_some(),
                    chat == 8 && input == 8
                );
            }
            measured.push((reply.height, editor.height));
        }
        assert!(measured[1].0 > measured[0].0);
        assert_eq!(measured[0].1, measured[1].1);
        assert!(measured[2].1 > measured[1].1);
        assert_eq!(measured[2].0, measured[1].0);
        assert_eq!(measured[3], (measured[0].0, measured[2].1));
        assert_eq!(measured[4], measured[0]);
    }
    let saved = Settings::load_for_test(directory.path());
    assert_eq!(saved.preferences.typography.chat_size(), 8.0);
    assert_eq!(saved.preferences.typography.input_size(), 8.0);
    Ok(())
}

#[tokio::test]
async fn steer_with_code_uses_the_message_column_instead_of_the_marker_width()
-> Result<(), Box<dyn std::error::Error>> {
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("t")?;
    let intro = "请在目标电脑上运行下面的命令，然后把终端输出粘贴回来，检查目录和版本信息。";
    let message = format!("{intro}\n```powershell\nGet-Location\n```\nPath\n----\nC:\\example");
    thread.begin("prompt".into(), message.clone(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    run.record_steering(ice::orchestration::SteeredMessage {
        id: "steer".into(),
        receipt: None,
        text: message,
        attachments: Vec::new(),
        created_at: run.requested_at.clone(),
    });
    let mut transcript = transcript::Transcript::default();
    let _ = transcript.sync(Some(thread), None, None);
    let mut ui = Interface::new(Size::new(800.0, 900.0)).await?;
    for width in [760.0, 320.0] {
        let view = transcript.view(
            transcript::Conversation {
                workspace: &workspace,
                providers: None,
                thread: workspace.threads.get("t").map(AsRef::as_ref),
                pending: None,
                cached_skills: Vec::new(),
                citation: None,
                side_chat_embedded: false,
            },
            None,
            Appearance::Light.colors(),
            Default::default(),
            transcript::MessageColumn { left: 0.0, width },
            transcript::ForkButton::Hidden,
        );
        let labels = ui.prepare(view, None).0;
        let commands: Vec<_> = labels
            .text
            .iter()
            .filter(|(text, _)| text == "Get-Location")
            .map(|(_, bounds)| bounds)
            .collect();
        let [prompt, steer] = commands.as_slice() else {
            return Err("expected a code block in both the prompt and the steer".into());
        };
        assert!(prompt.width > width * 0.5 && prompt.width <= width * 0.8);
        assert_eq!(steer.width, prompt.width);
        assert_eq!(steer.x, prompt.x);
    }
    Ok(())
}

#[tokio::test]
async fn multiline_command_stays_single_line_until_expanded()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{Activity, ActivityKind, ActivityStatus, RunStatus};
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), std::env::current_dir()?, "Project".into(), None)?;
    workspace.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("t")?;
    thread.begin("m".into(), "Run build".into(), None)?;
    let run = &mut thread.runs[0];
    run.start();
    run.record_activity(Activity {
        id: "cmd-multi".into(),
        kind: ActivityKind::Command,
        title: "pwsh.exe -Command \"$root=(Get-Location).Path\r\n. ./scripts/_common.ps1\nImport-VisualStudioEnvironment\"".into(),
        status: ActivityStatus::Running,
        detail: None,
        read_paths: Vec::new(),
    });
    let run_id = run.id;
    let prefs = settings::Preferences::default();
    let mut transcript = transcript::Transcript::default();
    let mut ui = Interface::new(Size::new(600.0, 500.0)).await?;
    let empty_ws = Workspace::default();
    let render = |ui: &mut Interface, transcript: &transcript::Transcript, thread: &Thread| {
        ui.prepare(
            transcript.view(
                transcript::Conversation {
                    workspace: &empty_ws,
                    providers: None,
                    thread: Some(thread),
                    pending: None,
                    cached_skills: Vec::new(),
                    citation: None,
                    side_chat_embedded: false,
                },
                None,
                Appearance::Light.colors(),
                prefs,
                transcript::MessageColumn {
                    left: 0.0,
                    width: 480.0,
                },
                transcript::ForkButton::Hidden,
            ),
            None,
        )
        .0
    };

    // Live indicator stays a single line even when the underlying command has newlines.
    let live_labels = render(&mut ui, &transcript, thread);
    let live_text = live_labels
        .text
        .iter()
        .find(|(s, _)| s.starts_with("Running $root="))
        .ok_or("live multiline command label")?;
    assert!(!live_text.0.contains('\n') && !live_text.0.contains('\r'));
    assert!(
        live_text.1.height < 26.0,
        "live command row wrapped to multiple lines: {:?}",
        live_text.1
    );

    // Completed work group expanded: command row is single-line, and expanding it reveals full Command.
    thread.runs[0].finish(RunStatus::Completed, None);
    let _ = transcript.update(
        transcript::Message::Toggle(transcript::Disclosure::Work(run_id, 0)),
        Some(thread),
        None,
    );
    let collapsed_labels = render(&mut ui, &transcript, thread);
    let summary_bounds = collapsed_labels
        .text_bounds("Ran 1 command")
        .ok_or("summary")?;
    let collapsed_row = collapsed_labels
        .text
        .iter()
        .find(|(s, _)| s.starts_with("$root=(Get-Location).Path"))
        .ok_or("collapsed command row")?;
    assert!(!collapsed_row.0.contains('\n'));
    assert_eq!(collapsed_row.1.height, summary_bounds.height);
    assert!(collapsed_labels.at("Command").is_none());

    let _ = transcript.update(
        transcript::Message::Toggle(transcript::Disclosure::Activity(run_id, "cmd-multi".into())),
        Some(thread),
        None,
    );
    let expanded_labels = render(&mut ui, &transcript, thread);
    assert!(expanded_labels.at("Command").is_some());
    assert!(
        expanded_labels
            .text
            .iter()
            .any(|(s, _)| s.contains("Import-VisualStudioEnvironment"))
    );
    Ok(())
}

#[tokio::test]
async fn delegated_subagent_turn_folds_work_renders_card_and_hides_child_from_sidebar()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{Activity, ActivityKind, ActivityStatus, DelegatedTask, RunStatus};
    use uuid::Uuid;

    let mut workspace = Workspace::default();
    workspace.add_project(
        "project".into(),
        std::env::current_dir()?,
        "Project".into(),
        None,
    )?;
    let codex = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5.4".into(),
    };
    let pi = ModelSelection {
        instance_id: "pi".into(),
        model: "modal/deepseek-ai/DeepSeek-V4.1-Flash-1017".into(),
    };
    workspace.open_thread("main".into(), "project".into(), "Main thread".into(), codex)?;
    workspace.open_thread(
        "child".into(),
        "project".into(),
        "测试 Pi DeepSeek V4.1 Flash 委派".into(),
        pi,
    )?;

    let main_run_id = {
        let main = workspace.thread_mut("main")?;
        main.begin("prompt".into(), "测试委派".into(), None)?;
        let run = main.runs.last_mut().ok_or("main run")?;
        run.start();
        let run_id = run.id;
        run.update_reply("commentary-1".into(), "我会先查询 Pi 的可用模型。", true);
        run.record_activity(Activity {
            id: "caps".into(),
            kind: ActivityKind::Tool,
            title: "mcp__ice-code-direct__orchestrator_capabilities".into(),
            status: ActivityStatus::Completed,
            detail: None,
            read_paths: Vec::new(),
        });
        run.record_activity(Activity {
            id: "del".into(),
            kind: ActivityKind::Tool,
            title: "mcp__ice-code-direct__delegate_task".into(),
            status: ActivityStatus::Completed,
            detail: Some(r#"{"childThreadId":"child"}"#.into()),
            read_paths: Vec::new(),
        });
        run.record_activity(Activity {
            id: "read".into(),
            kind: ActivityKind::Tool,
            title: "mcp__ice-code__ice_thread_read".into(),
            status: ActivityStatus::Completed,
            detail: Some(r#"{"thread":{"title":"测试 Pi DeepSeek V4.1 Flash 委派"}}"#.into()),
            read_paths: Vec::new(),
        });
        run.update_reply(
            "final".into(),
            "委派测试失败。[查看子代理线程](ice-thread://v1/env-1/child)",
            true,
        );
        run.finish(RunStatus::Completed, None);
        run_id
    };

    let task_id = Uuid::new_v4();
    {
        let child = workspace.thread_mut("child")?;
        child.metadata.parent_thread = Some("main".into());
        child.metadata.delegated_task = Some(task_id);
        child.begin("child-prompt".into(), "hello".into(), None)?;
        let child_run = child.runs.last_mut().ok_or("child run")?;
        child_run.start();
        child_run.finish(
            RunStatus::Failed,
            Some(r#"503 {"code":"model_not_found"}"#.into()),
        );
    }
    workspace.delegated_tasks.insert(
        task_id,
        DelegatedTask {
            id: task_id,
            parent_thread: "main".into(),
            parent_run: main_run_id,
            child_thread: "child".into(),
            wake_parent: true,
            cancelled: false,
            acknowledged: true,
            delivered: true,
        },
    );

    // Subagent thread must stay hidden in the left sidebar thread list.
    let sidebar_state = sidebar::Sidebar::default();
    let test_dir = tempfile::tempdir()?;
    let settings = settings::Settings::load_for_test(test_dir.path());
    let empty_branches = std::collections::BTreeMap::new();
    let empty_regen = std::collections::BTreeSet::new();
    let sidebar_view = sidebar::View {
        environments: None,
        peers: Vec::new(),
        pressed_thread: &Default::default(),
        updates: &settings.desktop_updates,
        window_scale_factor: settings.window_scale_factor,
        jump_enabled: false,
        keybindings: &settings.keybindings,
        workspace: &workspace,
        providers: None,
        project_icons: &Default::default(),
        export_access: Default::default(),
        can_handoff_native: false,
        can_import_session: false,
        can_migrate_session: false,
        remote: false,
        project: Some("project"),
        thread: Some("main"),
        drafts: Vec::new(),
        group_threads: false,
        project_order: settings::ProjectOrder::RecentActivity,
        working_section: false,
        confirm_unpin: false,
        confirm_archive: false,
        confirm_delete: false,
        environment: None,
        auto_settle: false,
        branches: &empty_branches,
        regenerating: &empty_regen,
    };
    let mut ui = Interface::new(Size::new(760.0, 640.0)).await?;
    let (sidebar_labels, _) = ui.prepare(
        sidebar_state.view(&sidebar_view, 260.0, Appearance::Light.colors()),
        None,
    );
    assert!(sidebar_labels.at("Main thread").is_some());
    assert!(
        sidebar_labels
            .at("测试 Pi DeepSeek V4.1 Flash 委派")
            .is_none()
    );

    // Transcript folds intermediate work by default and reveals semantic tools + subagent card on expand.
    let main_thread = workspace.threads.get("main").ok_or("main thread")?;
    let mut transcript = transcript::Transcript::default();
    let _ = transcript.sync(Some(main_thread), None, None);
    let render = |ui: &mut Interface, transcript: &transcript::Transcript| {
        ui.prepare(
            transcript.view(
                transcript::Conversation {
                    workspace: &workspace,
                    providers: None,
                    thread: Some(main_thread),
                    pending: None,
                    cached_skills: Vec::new(),
                    citation: None,
                    side_chat_embedded: false,
                },
                None,
                Appearance::Light.colors(),
                Default::default(),
                transcript::MessageColumn {
                    left: 0.0,
                    width: 680.0,
                },
                transcript::ForkButton::Hidden,
            ),
            None,
        )
        .0
    };

    let commentary_id =
        transcript::navigation::message_id("main", &main_thread.runs[0].replies[0].id.to_string());
    let final_id =
        transcript::navigation::message_id("main", &main_thread.runs[0].replies[1].id.to_string());

    let collapsed = render(&mut ui, &transcript);
    assert!(
        collapsed
            .text
            .iter()
            .any(|(s, _)| s.starts_with("Worked for "))
    );
    assert!(collapsed.containers.contains_key(&final_id));
    assert!(!collapsed.containers.contains_key(&commentary_id));
    assert!(collapsed.at("ICE").is_some());
    assert!(collapsed.at("测试 Pi DeepSeek V4.1 Flash 委派").is_some());

    let _ = transcript.update(
        transcript::Message::Toggle(transcript::Disclosure::TurnWork(main_run_id)),
        Some(main_thread),
        None,
    );
    let expanded = render(&mut ui, &transcript);
    assert!(expanded.containers.contains_key(&commentary_id));
    assert!(expanded.containers.contains_key(&final_id));
    assert!(
        expanded
            .at("Checked orchestration capabilities 1 time")
            .is_some()
    );
    assert!(
        expanded
            .text
            .iter()
            .any(|(s, _)| s.contains("Read thread “测试 Pi DeepSeek V4.1 Flash 委派”"))
    );
    assert!(expanded.at("Failed").is_some());
    assert!(
        expanded
            .text
            .iter()
            .any(|(s, _)| s.contains("model_not_found"))
    );
    assert!(
        !expanded
            .text
            .iter()
            .any(|(s, _)| s.contains("ice-code integration"))
    );
    Ok(())
}

#[tokio::test]
async fn switching_display_language_updates_settings_workbench_and_command_palette_live()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::{
        i18n::{Language, Locale, LocaleGuard},
        settings::{Message as SettingsMessage, Page},
    };

    let _guard = LocaleGuard::enter(Locale::En);
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let _ = settings.update(SettingsMessage::Page(Page::Appearance));
    let backend = Backend::default();
    let mut workbench = Workbench::default();
    let mut ui = Interface::new(Size::new(1100.0, 740.0)).await?;

    let en_appearance = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(en_appearance.at("Display language").is_some());
    assert!(en_appearance.at("Interface").is_some());
    assert!(
        en_appearance
            .containers
            .contains_key(&Id::from("settings-row/Display language"))
    );

    let _ = settings.update(SettingsMessage::DisplayLanguage(Language::ZhCn));
    let zh_appearance = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(zh_appearance.at("界面语言").is_some());
    assert!(zh_appearance.at("界面").is_some());
    assert!(zh_appearance.at("Display language").is_none());
    assert!(
        zh_appearance
            .containers
            .contains_key(&Id::from("settings-row/Display language"))
    );

    let _ = settings.update(SettingsMessage::Page(Page::General));
    let zh_general = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(zh_general.at("通知").is_some());
    assert!(
        zh_general
            .containers
            .contains_key(&Id::from("settings-row/Delete confirmation"))
    );

    let _ = settings.update(SettingsMessage::Close);
    let zh_empty = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(zh_empty.at("打开工作区").is_some());
    assert!(zh_empty.at("添加项目").is_some());

    // Bilingual command palette: English query in Chinese mode
    let _ = workbench.update(
        Message::Search(search::Event::Palette),
        &backend,
        &mut settings,
    );
    let _ = workbench.update(
        Message::Search(search::Event::Query("Settings".into())),
        &backend,
        &mut settings,
    );
    let zh_palette = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(zh_palette.at("设置").is_some());
    let _ = workbench.update(
        Message::Search(search::Event::Close),
        &backend,
        &mut settings,
    );

    // Switch back to English and verify Chinese query also matches command palette
    let _ = settings.update(SettingsMessage::DisplayLanguage(Language::En));
    let en_empty = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(en_empty.at("Open a workspace").is_some());
    assert!(en_empty.at("Add project").is_some());

    let _ = workbench.update(
        Message::Search(search::Event::Palette),
        &backend,
        &mut settings,
    );
    let _ = workbench.update(
        Message::Search(search::Event::Query("设置".into())),
        &backend,
        &mut settings,
    );
    let en_palette = ui
        .prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(en_palette.at("Settings").is_some());
    Ok(())
}

#[tokio::test]
async fn model_change_and_compaction_dividers_render_across_locales()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::i18n::{Locale, LocaleGuard};
    use ice::orchestration::{
        Activity, ActivityKind, ActivityStatus, MessagePhase, ProviderModel, Run, RunStatus,
        TurnOptions,
    };
    use ice::provider::{ProviderCatalog, ProviderCatalogs, ProviderDriver};

    let _guard = LocaleGuard::enter(Locale::En);
    let mut providers = ProviderCatalogs::new();
    providers.insert(
        "codex".into(),
        ProviderCatalog {
            instance_settings: None,
            instance_id: "codex".into(),
            display_name: "Codex".into(),
            driver: ProviderDriver::Codex,
            enabled: true,
            command: None,
            project_enabled: Default::default(),
            custom_models: Vec::new(),
            runtime: Default::default(),
            models: vec![
                ProviderModel {
                    slug: "sol-6.2".into(),
                    name: "6.2 Sol".into(),
                    is_default: true,
                    reasoning_efforts: vec!["max".into()],
                    default_reasoning_effort: Some("max".into()),
                    fast_service_tier: None,
                    supports_fast: false,
                },
                ProviderModel {
                    slug: "astra-6.2".into(),
                    name: "6.2 Astra".into(),
                    is_default: false,
                    reasoning_efforts: vec!["high".into()],
                    default_reasoning_effort: Some("high".into()),
                    fast_service_tier: None,
                    supports_fast: false,
                },
            ],
            installed: true,
            available: true,
            checked_at: String::new(),
            error: None,
        },
    );

    let mut workspace = Workspace::default();
    workspace.add_project(
        "p-1".into(),
        std::env::current_dir()?,
        "Project".into(),
        None,
    )?;
    let sol = ModelSelection {
        instance_id: "codex".into(),
        model: "sol-6.2".into(),
    };
    let astra = ModelSelection {
        instance_id: "codex".into(),
        model: "astra-6.2".into(),
    };
    workspace.open_thread(
        "t-dividers".into(),
        "p-1".into(),
        "Dividers".into(),
        astra.clone(),
    )?;

    let mut run1 = Run::new(
        sol,
        TurnOptions {
            reasoning_effort: Some("max".into()),
            ..Default::default()
        },
        "m-1".into(),
        "First turn".into(),
        Vec::new(),
    );
    run1.record_activity(Activity {
        read_paths: Vec::new(),
        id: "cmd-1".into(),
        kind: ActivityKind::Command,
        status: ActivityStatus::Completed,
        title: "git status".into(),
        detail: None,
    });
    run1.record_activity(Activity {
        read_paths: Vec::new(),
        id: "cmp-1".into(),
        kind: ActivityKind::Compaction,
        status: ActivityStatus::Completed,
        title: "Context compaction".into(),
        detail: None,
    });
    run1.update_reply("reply-1".into(), "Done with first turn.", false);
    if let Some(reply) = run1.replies.last_mut() {
        reply.phase = Some(MessagePhase::FinalAnswer);
    }
    run1.finish(RunStatus::Completed, None);

    let mut run2 = Run::new(
        astra,
        TurnOptions {
            reasoning_effort: Some("high".into()),
            ..Default::default()
        },
        "m-2".into(),
        "Check upstream updates".into(),
        Vec::new(),
    );
    run2.status = RunStatus::Running;
    run2.record_activity(Activity {
        read_paths: Vec::new(),
        id: "cmp-2".into(),
        kind: ActivityKind::Compaction,
        status: ActivityStatus::Running,
        title: "Context compaction".into(),
        detail: None,
    });

    {
        let thread = workspace.thread_mut("t-dividers")?;
        thread.runs.push(run1);
        thread.runs.push(run2);
    }
    let thread = workspace
        .threads
        .get("t-dividers")
        .ok_or("dividers thread")?;
    let mut transcript = transcript::Transcript::default();
    let _ = transcript.sync(Some(thread), None, None);
    let mut ui = Interface::new(Size::new(720.0, 900.0)).await?;
    let render = |ui: &mut Interface| {
        ui.prepare(
            transcript.view(
                transcript::Conversation {
                    workspace: &workspace,
                    providers: Some(&providers),
                    thread: Some(thread),
                    pending: None,
                    cached_skills: Vec::new(),
                    citation: None,
                    side_chat_embedded: false,
                },
                None,
                Appearance::Light.colors(),
                Default::default(),
                transcript::MessageColumn {
                    left: 0.0,
                    width: 680.0,
                },
                transcript::ForkButton::Hidden,
            ),
            None,
        )
        .0
    };

    let en = render(&mut ui);
    let divider = en
        .at("6.2 Sol Max → 6.2 Astra High")
        .ok_or("missing English model change divider")?;
    let second_prompt = en
        .containers
        .get(&transcript::navigation::message_id("t-dividers", "m-2"))
        .ok_or("missing second prompt")?;
    assert!(
        divider.y < second_prompt.y,
        "model change divider should appear above the switched turn prompt"
    );
    assert!(
        en.at("Context compacted").is_some(),
        "completed compaction divider should stay visible even when turn work is collapsed"
    );
    assert!(
        en.at("Compacting context").is_some(),
        "active compaction divider should render"
    );

    let _zh = LocaleGuard::enter(Locale::ZhCn);
    let zh = render(&mut ui);
    assert!(zh.at("6.2 Sol 最高 → 6.2 Astra 高").is_some());
    assert!(zh.at("上下文已压缩").is_some());
    assert!(zh.at("正在压缩上下文").is_some());
    Ok(())
}

#[tokio::test]
async fn cold_start_sync_restores_recent_thread_and_empty_workspace_shows_minimal_prompt()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::i18n::{Locale, LocaleGuard};

    let _en = LocaleGuard::enter(Locale::En);
    let directory = tempfile::tempdir()?;
    let mut workspace = Workspace::default();
    workspace.add_project(
        "p1".into(),
        std::env::current_dir()?,
        "Glacier App".into(),
        None,
    )?;
    workspace.open_thread(
        "t1".into(),
        "p1".into(),
        "Polish home screen".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    workspace.add_project(
        "p_removed".into(),
        directory.path().to_path_buf(),
        "Removed".into(),
        None,
    )?;
    workspace.open_thread(
        "orphan".into(),
        "p_removed".into(),
        "Orphaned thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    workspace.projects.remove("p_removed");

    let mut state = Backend::default();
    state.workspace = workspace;
    let mut settings = Settings::load_for_test(directory.path());
    let mut workbench = Workbench::default();

    let _ = workbench.sync(&state);
    assert_eq!(
        workbench.project.as_ref().map(|p| p.id.as_str()),
        Some("p1")
    );
    assert_eq!(workbench.thread.as_deref(), Some("t1"));

    // Navigating to a new draft and stepping Back/Forward restores thread and draft.
    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::NewThread),
        &state,
        &mut settings,
    );
    assert_eq!(
        workbench.project.as_ref().map(|p| p.id.as_str()),
        Some("p1")
    );
    assert!(workbench.thread.is_none());

    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::Back),
        &state,
        &mut settings,
    );
    assert_eq!(workbench.thread.as_deref(), Some("t1"));

    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::Forward),
        &state,
        &mut settings,
    );
    assert!(workbench.thread.is_none());

    // An empty workspace shows only the minimal prompt with an Add project button.
    let empty_state = Backend::default();
    let empty_workbench = Workbench::default();
    let mut ui = Interface::new(Size::new(1200.0, 760.0)).await?;
    let empty_view = ui
        .prepare(
            empty_workbench.view(&empty_state, &settings, ui.viewport, false),
            None,
        )
        .0;
    assert!(empty_view.at("Open a workspace").is_some());
    assert!(empty_view.at("Add project").is_some());
    assert!(empty_view.at("Recent workspaces").is_none());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn add_project_modal_flows_and_default_projects_directory()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::i18n::{Locale, LocaleGuard};

    let _en = LocaleGuard::enter(Locale::En);
    let dir = tempfile::tempdir()?;
    let custom_root = dir.path().join("projects");
    let visible_dir = custom_root.join("alpha-app");
    let hidden_dir = custom_root.join(".hidden-app");
    std::fs::create_dir_all(&visible_dir)?;
    std::fs::create_dir_all(&hidden_dir)?;

    let mut settings = Settings::load_for_test(dir.path());
    let state = Backend::default();
    let mut workbench = Workbench::default();

    // Persist and verify default projects directory setting.
    let _ = settings.update(settings::Message::DefaultProjectsDirChosen(Ok(Some(
        custom_root.clone(),
    ))));
    assert_eq!(
        settings.default_projects_dir.as_deref(),
        Some(custom_root.to_string_lossy().as_ref())
    );
    let reloaded = Settings::load_for_test(dir.path());
    assert_eq!(reloaded.default_projects_dir, settings.default_projects_dir);

    // Open Add project modal from sidebar -> shows Sources command palette overlay.
    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::OpenFolder),
        &state,
        &mut settings,
    );
    assert!(workbench.picker.is_some());
    assert!(
        workbench
            .shortcut(Shortcut::Terminal, &state, &settings)
            .is_none(),
        "global shortcuts should not leak while picker modal is open"
    );
    assert!(matches!(
        workbench.shortcut(Shortcut::Escape, &state, &settings),
        Some(Message::Picker(picker::Message::Cancel))
    ));

    let mut ui = Interface::new(Size::new(1200.0, 760.0)).await?;
    let sources_view = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(sources_view.at("Sources").is_some());
    assert!(sources_view.at("New project").is_some());
    assert!(sources_view.at("Local folder").is_some());
    assert!(sources_view.at("Git URL").is_some());
    assert!(sources_view.at("GitHub repository").is_some());

    // Choose Local folder -> loads custom default projects directory and hides dotfiles by default.
    let _ = workbench.update(
        Message::Picker(picker::Message::ChooseSource(picker::Source::Local)),
        &state,
        &mut settings,
    );
    let expected_root = format!(
        "{}{}",
        custom_root.to_string_lossy(),
        std::path::MAIN_SEPARATOR
    );
    let listing = ice::workspace::browse(&expected_root, dir.path())?;
    let _ = workbench.update(
        Message::Picker(picker::Message::Listed {
            request: expected_root.clone(),
            result: Ok(Some(listing)),
        }),
        &state,
        &mut settings,
    );
    let local_view = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(local_view.at("alpha-app").is_some());
    assert!(local_view.at(".hidden-app").is_none());

    // Typing a dot reveals hidden directories.
    let _ = workbench.update(
        Message::Picker(picker::Message::Edit(format!("{expected_root}."))),
        &state,
        &mut settings,
    );
    let dot_view = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(dot_view.at(".hidden-app").is_some());

    // Typing a non-existent folder switches the action to Create & Add and submits with create=true.
    let fresh_path = format!("{expected_root}brand-new-folder");
    let _ = workbench.update(
        Message::Picker(picker::Message::Edit(fresh_path.clone())),
        &state,
        &mut settings,
    );
    let create_view = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(create_view.at("Create & Add").is_some());
    let _ = workbench.update(
        Message::Picker(picker::Message::Submit),
        &state,
        &mut settings,
    );
    assert!(workbench.picker.is_none());
    assert_eq!(
        workbench.requested.as_deref(),
        Some(std::path::Path::new(&fresh_path))
    );
    assert!(workbench.requested_create);

    // GitHub flow normalizes owner/repo and advances to destination step.
    let _ = workbench.update(
        Message::Sidebar(sidebar::Message::OpenFolder),
        &state,
        &mut settings,
    );
    let _ = workbench.update(
        Message::Picker(picker::Message::ChooseSource(picker::Source::Github)),
        &state,
        &mut settings,
    );
    let _ = workbench.update(
        Message::Picker(picker::Message::Edit("openai/codex".into())),
        &state,
        &mut settings,
    );
    let _ = workbench.update(
        Message::Picker(picker::Message::Submit),
        &state,
        &mut settings,
    );
    let clone_view = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(clone_view.at("Repository").is_some());
    assert!(
        clone_view
            .at("https://github.com/openai/codex.git")
            .is_some()
    );
    assert!(clone_view.at("Clone").is_some());

    // Resetting default projects directory returns to None (~/).
    let _ = settings.update(settings::Message::ResetDefaultProjectsDir);
    assert!(settings.default_projects_dir.is_none());
    Ok(())
}

fn render_workbench_frame(
    ui: &mut Interface,
    workbench: &Workbench,
    state: &Backend,
    settings: &Settings,
) -> Result<image::RgbaImage, Box<dyn std::error::Error>> {
    let element = workbench.view(state, settings, ui.viewport, false);
    render_frame(ui, settings, element, mouse::Cursor::Unavailable)
}

fn render_frame<M>(
    ui: &mut Interface,
    settings: &Settings,
    mut element: Element<'_, M>,
    cursor: mouse::Cursor,
) -> Result<image::RgbaImage, Box<dyn std::error::Error>> {
    use iced::advanced::Renderer as _;

    let cs = settings.app_theme.colors();
    let theme = settings.app_theme.theme();
    ui.tree.diff(element.as_widget());
    let widget = element.as_widget_mut();
    let viewport = Rectangle::with_size(ui.viewport);
    let node = widget.layout(
        &mut ui.tree,
        &ui.renderer,
        &Limits::new(Size::ZERO, ui.viewport),
    );
    let layout = Layout::new(&node);
    ui.renderer.reset(viewport);
    widget.draw(
        &ui.tree,
        &mut ui.renderer,
        &theme,
        &renderer::Style {
            text_color: cs.text,
        },
        layout,
        cursor,
        &viewport,
    );
    let width = ui.viewport.width.round() as u32;
    let height = ui.viewport.height.round() as u32;
    let pixels = ui
        .renderer
        .screenshot(Size::new(width, height), 1.0, cs.background);
    image::RgbaImage::from_raw(width, height, pixels).ok_or_else(|| "invalid screenshot".into())
}

#[tokio::test]
async fn remote_workspace_uses_the_local_desktop_theme_across_snapshot_and_mode_changes()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::environment::{Appearance as ThemeMode, ThemePreferences};

    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut local = Backend::default();
    local.workspace.themes = ThemePreferences {
        default_theme: "ice-mist".into(),
        default_appearance: Some(ThemeMode::System),
        ..Default::default()
    };
    let mut remote = remote::Workspace::default();
    let backend = &mut remote.backend;
    backend.remote_environment = Some(ice::environment::EnvironmentIdentity {
        id: uuid::Uuid::new_v4(),
        name: "WSL · Ubuntu".into(),
    });
    backend
        .workspace
        .add_project("p".into(), directory.path().into(), "Project".into(), None)?;
    backend.workspace.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = backend.workspace.thread_mut("t")?;
    thread.begin("prompt".into(), "Theme check".into(), None)?;
    thread
        .runs
        .last_mut()
        .ok_or("missing run")?
        .finish(ice::orchestration::RunStatus::Completed, None);
    let wb = &mut remote.workbench;
    wb.restore(&settings);
    let _ = wb.sync(backend);
    let _ = wb.select_thread_by_id("t".into(), backend);

    let mut ui = Interface::new(Size::new(900.0, 550.0)).await?;
    settings.system_theme = iced::theme::Mode::Light;
    settings.sync_theme(&local.workspace.themes);
    let light = render_workbench_frame(&mut ui, wb, backend, &settings)?;
    backend.workspace.themes = ThemePreferences {
        default_theme: "grove".into(),
        default_appearance: Some(ThemeMode::Dark),
        ..Default::default()
    };
    let refreshed = render_workbench_frame(&mut ui, wb, backend, &settings)?;
    assert!(
        light == refreshed,
        "remote preferences changed the desktop palette"
    );

    settings.system_theme = iced::theme::Mode::Dark;
    settings.sync_theme(&local.workspace.themes);
    let dark = render_workbench_frame(&mut ui, wb, backend, &settings)?;
    assert!(
        light != dark,
        "a local system theme change should repaint WSL"
    );
    assert_eq!(backend.workspace.themes.default_theme, "grove");
    Ok(())
}

#[test]
fn draft_dock_transition_triggers_and_guards_correctly() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = true;
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "videos".into(),
        None,
    )?;
    for (id, title) in [("t1", "Thread 1"), ("t2", "Thread 2")] {
        state.workspace.open_thread(
            id.into(),
            "project".into(),
            title.into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
    }

    // 1. Default test mode (motion disabled): all transitions snap immediately.
    let mut wb_static = Workbench::default();
    wb_static.restore(&settings);
    let _ = wb_static.sync(&state);
    assert!(!wb_static.is_animating());
    assert_eq!(wb_static.draft_dock.progress(false), 1.0);
    let _ = wb_static.update(
        Message::Sidebar(sidebar::Message::NewThread),
        &state,
        &mut settings,
    );
    assert!(!wb_static.is_animating());
    assert_eq!(wb_static.draft_dock.progress(true), 0.0);

    // 2. Motion enabled: verify startup snap, draft <-> conversation transitions,
    // thread A -> thread B guard, Details lockstep, and mid-flight reversal.
    motion::with_enabled_for_test(true, || -> Result<(), Box<dyn std::error::Error>> {
        // Startup into existing thread snaps cleanly without animation.
        let mut wb = Workbench::default();
        wb.restore(&settings);
        let _ = wb.sync(&state);
        assert!(wb.thread.is_some());
        assert!(!wb.draft_dock.is_animating());
        assert_eq!(wb.draft_dock.progress(false), 1.0);

        // Switching between two existing threads (thread A -> thread B) must NOT animate.
        let other = if wb.thread.as_deref() == Some("t1") {
            "t2"
        } else {
            "t1"
        };
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::Thread(other.into())),
            &state,
            &mut settings,
        );
        assert!(!wb.draft_dock.is_animating());
        assert_eq!(wb.draft_dock.progress(false), 1.0);

        // Conversation -> Draft (+ New thread): smoothly animates 1.0 -> 0.0 in ~200ms
        // while keeping exiting_thread populated until settled.
        let expected_exiting_thread = wb.thread.clone();
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::NewThread),
            &state,
            &mut settings,
        );
        assert!(wb.is_project_draft());
        assert!(wb.draft_dock.is_animating());
        assert!(wb.is_animating());
        assert_eq!(wb.draft_dock.progress(true), 1.0);
        assert_eq!(wb.draft_dock.exiting_thread, expected_exiting_thread);
        // Details also animates out in lockstep from 1.0 -> 0.0.
        assert!(wb.details.is_animating());

        let mut prev = wb.draft_dock.progress(true);
        let dt = 1.0 / 60.0;
        let mut elapsed = 0.0_f32;
        while wb.draft_dock.is_animating() && elapsed < 0.5 {
            let _ = wb.advance_motion(dt);
            elapsed += dt;
            let cur = wb.draft_dock.progress(true);
            assert!(
                cur <= prev + 1e-5,
                "reverse progress must decrease: {prev} -> {cur}"
            );
            prev = cur;
        }
        assert!(!wb.draft_dock.is_animating());
        assert_eq!(wb.draft_dock.progress(true), 0.0);
        assert!(wb.draft_dock.exiting_thread.is_none());
        assert!(elapsed <= 0.25, "reverse transition took {elapsed:.3}s");

        // Draft -> Conversation: smoothly animates 0.0 -> 1.0 in ~220ms.
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::Thread("t1".into())),
            &state,
            &mut settings,
        );
        assert!(!wb.is_project_draft());
        assert!(wb.draft_dock.is_animating());
        assert_eq!(wb.draft_dock.progress(false), 0.0);
        assert!(wb.details.is_animating());

        // Mid-flight reversal: advance 60ms then immediately click + New thread.
        let _ = wb.advance_motion(0.060);
        let mid = wb.draft_dock.progress(false);
        assert!(mid > 0.35 && mid < 0.85, "mid progress={mid}");
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::NewThread),
            &state,
            &mut settings,
        );
        assert!(wb.is_project_draft());
        assert!(wb.draft_dock.is_animating());
        assert!(
            (wb.draft_dock.progress(true) - mid).abs() < 1e-4,
            "mid-flight reversal must preserve position without jump"
        );
        let _ = wb.advance_motion(0.30);
        assert!(!wb.draft_dock.is_animating());
        assert_eq!(wb.draft_dock.progress(true), 0.0);

        // Full forward run settles cleanly at 1.0 and clears exiting_project.
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::Thread("t1".into())),
            &state,
            &mut settings,
        );
        let mut prev = wb.draft_dock.progress(false);
        let mut elapsed = 0.0_f32;
        while wb.draft_dock.is_animating() && elapsed < 0.5 {
            let _ = wb.advance_motion(dt);
            elapsed += dt;
            let cur = wb.draft_dock.progress(false);
            assert!(
                cur >= prev - 1e-5,
                "forward progress must increase: {prev} -> {cur}"
            );
            prev = cur;
        }
        assert!(!wb.draft_dock.is_animating());
        assert_eq!(wb.draft_dock.progress(false), 1.0);
        assert!(wb.draft_dock.exiting_project.is_none());
        assert!(elapsed <= 0.27, "forward transition took {elapsed:.3}s");

        // Startup directly into a draft project (no threads) must also snap without animation.
        let mut empty_threads = Backend::default();
        empty_threads.workspace.add_project(
            "fresh".into(),
            directory.path().into(),
            "Fresh".into(),
            None,
        )?;
        let mut wb_fresh = Workbench::default();
        let _ = wb_fresh.sync(&empty_threads);
        assert!(wb_fresh.is_project_draft());
        assert!(!wb_fresh.draft_dock.is_animating());
        assert_eq!(wb_fresh.draft_dock.progress(true), 0.0);
        Ok(())
    })
}

#[tokio::test]
async fn draft_dock_endpoints_align_pixel_for_pixel_without_jump()
-> Result<(), Box<dyn std::error::Error>> {
    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = false;
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "videos".into(),
        None,
    )?;
    state.workspace.open_thread(
        "t1".into(),
        "project".into(),
        "Greeting".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("t1")?;
    thread.begin("m1".into(), "Hello".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    run.update_reply("r1".into(), "Hi there!", true);
    run.finish(ice::orchestration::RunStatus::Completed, None);

    let mut ui = Interface {
        tree: Tree::empty(),
        renderer: <Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(style::TEXT_SIZE as f32),
            Some("tiny-skia"),
        )
        .await
        .ok_or("tiny-skia renderer")?,
        viewport: Size::new(1280.0, 800.0),
    };

    let mut wb = Workbench::default();
    wb.restore(&settings);
    let _ = wb.sync(&state);
    let _ = wb.update(
        Message::Sidebar(sidebar::Message::NewThread),
        &state,
        &mut settings,
    );
    let settled_draft = render_workbench_frame(&mut ui, &wb, &state, &settings)?;

    let project = wb.project.clone();
    let (forward_t0, forward_t50, forward_t100) =
        motion::with_enabled_for_test(true, || -> Result<_, Box<dyn std::error::Error>> {
            let _ = wb.update(
                Message::Sidebar(sidebar::Message::Thread("t1".into())),
                &state,
                &mut settings,
            );
            wb.draft_dock
                .set_progress_for_test(false, 0.0, project.clone(), None);
            let f0 = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            wb.draft_dock
                .set_progress_for_test(false, 0.50, project.clone(), None);
            let f50 = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            wb.draft_dock.set_progress_for_test(false, 1.0, None, None);
            let f100 = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            Ok((f0, f50, f100))
        })?;

    // Compare the main paper stage area (below titlebar y>=50, right of sidebar x>=280):
    // at t=0.0, the forward transition frame must match settled draft pixel-for-pixel!
    let mut mismatch_t0 = 0usize;
    let mut diff_t50 = 0usize;
    for y in 50..790u32 {
        for x in 280..1270u32 {
            if settled_draft.get_pixel(x, y) != forward_t0.get_pixel(x, y) {
                mismatch_t0 += 1;
            }
            if forward_t0.get_pixel(x, y) != forward_t50.get_pixel(x, y) {
                diff_t50 += 1;
            }
        }
    }
    assert_eq!(
        mismatch_t0, 0,
        "t=0.0 first frame must match settled draft with zero jump"
    );
    assert!(
        diff_t50 > 5000,
        "t=0.50 mid-flight frame must visibly animate across the stage (diff={diff_t50})"
    );

    let settled_conv = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
    let mut mismatch_t100 = 0usize;
    for y in 50..790u32 {
        for x in 280..1270u32 {
            if settled_conv.get_pixel(x, y) != forward_t100.get_pixel(x, y) {
                mismatch_t100 += 1;
            }
        }
    }
    assert_eq!(
        mismatch_t100, 0,
        "t=1.0 final frame must match settled conversation pixel-for-pixel"
    );

    // Reverse (+ New thread): t=1.0 first frame must match settled conversation
    // pixel-for-pixel (exiting timeline preserved without evaporating), and t=0.0
    // final frame must match settled draft pixel-for-pixel.
    let (reverse_t100, reverse_t0) =
        motion::with_enabled_for_test(true, || -> Result<_, Box<dyn std::error::Error>> {
            let _ = wb.update(
                Message::Sidebar(sidebar::Message::NewThread),
                &state,
                &mut settings,
            );
            assert_eq!(wb.draft_dock.exiting_thread.as_deref(), Some("t1"));
            let r100 = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            wb.draft_dock.set_progress_for_test(true, 0.0, None, None);
            let r0 = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            Ok((r100, r0))
        })?;
    let mut mismatch_rev_t100 = 0usize;
    let mut mismatch_rev_t0 = 0usize;
    for y in 50..790u32 {
        for x in 280..1270u32 {
            if settled_conv.get_pixel(x, y) != reverse_t100.get_pixel(x, y) {
                mismatch_rev_t100 += 1;
            }
            if settled_draft.get_pixel(x, y) != reverse_t0.get_pixel(x, y) {
                mismatch_rev_t0 += 1;
            }
        }
    }
    assert_eq!(
        mismatch_rev_t100, 0,
        "reverse t=1.0 first frame must match settled conversation with zero jump"
    );
    assert_eq!(
        mismatch_rev_t0, 0,
        "reverse t=0.0 final frame must match settled draft with zero jump"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "writes draft-to-dock transition frames to ICE_CAPTURE_DIR for visual inspection"]
async fn capture_draft_dock_transition() -> Result<(), Box<dyn std::error::Error>> {
    use crate::app::i18n::{Language, Locale, LocaleGuard};

    load_desktop_fonts()?;

    let out_dir = std::env::var("ICE_CAPTURE_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("icecode-draft-dock-frames"));
    std::fs::create_dir_all(&out_dir)?;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let _zh = LocaleGuard::enter(Locale::ZhCn);
    let _ = settings.update(settings::Message::DisplayLanguage(Language::ZhCn));
    settings.preferences.show_details = false;

    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().join("videos"),
        "videos".into(),
        None,
    )?;
    state.workspace.open_thread(
        "t1".into(),
        "project".into(),
        "打个招呼开启对话".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("t1")?;
    thread.begin("m1".into(), "你好".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    run.update_reply("r1".into(), "你好呀，今天想聊什么？", true);
    run.finish(ice::orchestration::RunStatus::Completed, None);

    let mut ui = Interface {
        tree: Tree::empty(),
        renderer: <Renderer as Headless>::new(
            style::default_font(Locale::ZhCn),
            Pixels(style::TEXT_SIZE as f32),
            Some("tiny-skia"),
        )
        .await
        .ok_or("tiny-skia renderer")?,
        viewport: Size::new(1440.0, 900.0),
    };

    let mut wb = Workbench::default();
    wb.restore(&settings);
    let _ = wb.sync(&state);
    let _ = wb.update(
        Message::Sidebar(sidebar::Message::NewThread),
        &state,
        &mut settings,
    );
    let settled_draft = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
    let settled_draft_path = out_dir.join("settled_draft.png");
    settled_draft.save(&settled_draft_path)?;
    println!("captured {}", settled_draft_path.display());
    let project = wb.project.clone();

    let steps: [(f32, &str); 5] = [
        (0.00, "t000"),
        (0.20, "t020"),
        (0.45, "t045"),
        (0.70, "t070"),
        (1.00, "t100"),
    ];

    motion::with_enabled_for_test(true, || -> Result<(), Box<dyn std::error::Error>> {
        // Forward: Draft -> Conversation (t = 0.00 -> 0.20 -> 0.45 -> 0.70 -> 1.00, 1440x900)
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::Thread("t1".into())),
            &state,
            &mut settings,
        );
        for (progress, tag) in steps {
            wb.draft_dock
                .set_progress_for_test(false, progress, project.clone(), None);
            let img = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            let path = out_dir.join(format!("forward_{tag}.png"));
            img.save(&path)?;
            println!("captured {}", path.display());
        }

        // Reverse: Conversation -> Draft (+ 新会话, t = 1.00 -> 0.70 -> 0.45 -> 0.20 -> 0.00)
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::NewThread),
            &state,
            &mut settings,
        );
        let exiting_thread = wb.draft_dock.exiting_thread.clone();
        for (progress, tag) in steps.into_iter().rev() {
            wb.draft_dock
                .set_progress_for_test(true, progress, None, exiting_thread.clone());
            let img = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            let path = out_dir.join(format!("reverse_{tag}.png"));
            img.save(&path)?;
            println!("captured {}", path.display());
        }

        // Forward with Details panel expanding in lockstep (1440x900)
        settings.preferences.show_details = true;
        ui.viewport = Size::new(1440.0, 900.0);
        let _ = wb.update(
            Message::Sidebar(sidebar::Message::Thread("t1".into())),
            &state,
            &mut settings,
        );
        for (progress, tag) in [(0.00, "t000"), (0.45, "t045"), (1.00, "t100")] {
            wb.draft_dock
                .set_progress_for_test(false, progress, project.clone(), None);
            wb.details.set_progress_for_test(true, progress);
            let img = render_workbench_frame(&mut ui, &wb, &state, &settings)?;
            let path = out_dir.join(format!("details_{tag}.png"));
            img.save(&path)?;
            println!("captured {}", path.display());
        }
        Ok(())
    })?;

    println!("all frames saved to {}", out_dir.display());
    Ok(())
}

fn active_prompt_backend(directory: &Path) -> Result<Backend, Box<dyn std::error::Error>> {
    let mut state = Backend::default();
    state
        .workspace
        .add_project("project".into(), directory.into(), "Project".into(), None)?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Run tool".into(), None)?;
    Ok(state)
}

#[tokio::test]
async fn approving_the_parent_leaves_a_distinct_action_for_a_waiting_subagent()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{ApprovalKind, ApprovalPrompt, PendingApproval};

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = active_prompt_backend(directory.path())?;
    state.workspace.open_thread(
        "child".into(),
        "project".into(),
        "Review edits".into(),
        state.workspace.threads["thread"].model.clone(),
    )?;
    let child = state.workspace.thread_mut("child")?;
    child.metadata.parent_thread = Some("thread".into());
    child.metadata.delegated_task = Some(uuid::Uuid::new_v4());
    child.begin("child-prompt".into(), "Check patch".into(), None)?;
    for id in ["child", "thread"] {
        let run = &mut state.workspace.thread_mut(id)?.runs[0];
        run.start();
        run.approvals.push(PendingApproval {
            id: uuid::Uuid::new_v4(),
            created_at: String::new(),
            prompt: ApprovalPrompt {
                kind: ApprovalKind::Command,
                detail: Some("git status".into()),
                directory: None,
                reason: None,
                can_approve: true,
            },
        });
    }
    let mut wb = Workbench::default();
    let mut ui = Interface::new(Size::new(1100.0, 560.0)).await?;
    let render = |ui: &mut Interface, wb: &mut Workbench, state: &Backend, settings: &Settings| {
        let _ = wb.sync(state);
        ui.prepare(wb.view(state, settings, ui.viewport, false), None)
            .0
    };
    let both = render(&mut ui, &mut wb, &state, &settings);
    assert!(both.at("Pending Approval").is_some());
    state.workspace.thread_mut("thread")?.runs[0]
        .approvals
        .clear();
    let child_only = render(&mut ui, &mut wb, &state, &settings);
    assert!(child_only.at("Pending Approval").is_none());
    let row = &child_only.containers[&Id::from("thread-row/thread")];
    assert!(
        child_only.text.iter().any(|(label, bounds)| {
            label == "Subagent Approval" && row.contains(bounds.center())
        })
    );
    assert!(child_only.at("Review edits").is_some());
    let point = child_only
        .at("Open approval")
        .ok_or("missing approval action")?;
    for event in [
        mouse::Event::CursorMoved { position: point },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let (_, messages) = ui.prepare(
            wb.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), point)),
        );
        for message in messages {
            let _ = wb.update(message, &state, &mut settings);
        }
    }
    assert_eq!(wb.thread.as_deref(), Some("child"));
    let child = render(&mut ui, &mut wb, &state, &settings);
    assert!(child.at("Allow once").is_some());
    let _ = wb.open_thread_by_id("thread".into(), &state);
    state.workspace.thread_mut("child")?.runs[0]
        .approvals
        .clear();
    let running = render(&mut ui, &mut wb, &state, &settings);
    assert!(running.at("Subagent Approval").is_none());
    assert!(running.at("Open approval").is_none());
    assert!(
        running
            .text
            .iter()
            .any(|(label, _)| label.starts_with("Working "))
    );
    Ok(())
}

#[tokio::test]
async fn approval_and_question_cards_float_above_composer_without_compressing_buttons()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{ApprovalKind, ApprovalPrompt, PendingApproval, PendingQuestion};

    let directory = tempfile::tempdir()?;
    let settings = Settings::load_for_test(directory.path());
    let mut state = active_prompt_backend(directory.path())?;
    let thread = state.workspace.thread_mut("thread")?;
    let run = thread.runs.last_mut().ok_or("missing active run")?;
    run.approvals.push(PendingApproval {
        id: uuid::Uuid::new_v4(),
        created_at: String::new(),
        prompt: ApprovalPrompt {
            kind: ApprovalKind::McpElicitation,
            detail: Some("moor".into()),
            directory: None,
            reason: Some(
                "Allow the moor MCP server to run tool \"openaideveloperdocs__list_openai_docs\"?"
                    .into(),
            ),
            can_approve: true,
        },
    });

    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let mut ui = Interface::new(Size::new(1100.0, 560.0)).await?;
    let (approval_labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let row_id = Id::from("thread-row/thread");
    assert!(approval_labels.at("Active").is_some());
    assert!(approval_labels.at("Working").is_none());
    let row = approval_labels
        .containers
        .get(&row_id)
        .ok_or("thread row")?;
    assert!(
        row.contains(
            approval_labels
                .at("Pending Approval")
                .ok_or("approval status")?
        )
    );

    let shell = approval_labels
        .containers
        .get(&Id::from("composer-shell"))
        .copied()
        .ok_or("missing composer-shell")?;
    let approval_card = approval_labels
        .containers
        .get(&Id::from("composer-approval"))
        .copied()
        .ok_or("missing composer-approval")?;
    assert!(
        approval_card.y + approval_card.height < shell.y,
        "approval card {approval_card:?} must sit independently above composer-shell {shell:?}"
    );
    assert!((approval_card.width - shell.width).abs() < 2.0);
    let allow = approval_labels
        .text_bounds("Allow once")
        .ok_or("missing Allow once label")?;
    let decline = approval_labels
        .text_bounds("Decline")
        .ok_or("missing Decline label")?;
    assert!(allow.y >= approval_card.y);
    assert!(allow.y + allow.height <= approval_card.y + approval_card.height);
    assert!((allow.y - decline.y).abs() < 2.0);

    // Switch to a multi-option user selection question on the same compact viewport.
    let thread = state.workspace.thread_mut("thread")?;
    let run = thread.runs.last_mut().ok_or("missing active run")?;
    run.approvals.clear();
    run.questions.push(PendingQuestion {
        id: uuid::Uuid::new_v4(),
        created_at: String::new(),
        message_response: true,
        questions: vec![serde_json::json!({
            "id": "choice",
            "header": "Architecture",
            "question": "Pick one",
            "options": [
                {
                    "label": "Option A — Standalone prompt card",
                    "description": "Keeps the approval and question UI cleanly above the composer with full width and readable typography."
                },
                {
                    "label": "Option B — Compact list item",
                    "description": "Long description text that wraps smoothly inside the scrollable body without shrinking action buttons."
                },
                {
                    "label": "Option C — Third choice",
                    "description": "Extra option to force vertical scrolling on a 560px viewport."
                },
                {
                    "label": "Option D — Fourth choice",
                    "description": "Extra option to ensure bottom Submit/Dismiss controls stay completely visible."
                },
                {
                    "label": "Option E — Fifth choice",
                    "description": "Additional overflowing option inside the vertical scroll area."
                }
            ]
        })],
    });
    let _ = wb.sync(&state);
    let (question_labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(question_labels.at("Active").is_some());
    assert!(question_labels.at("Working").is_none());
    let row = question_labels
        .containers
        .get(&row_id)
        .ok_or("thread row")?;
    assert!(row.contains(question_labels.at("Awaiting Input").ok_or("input status")?));

    let shell = question_labels
        .containers
        .get(&Id::from("composer-shell"))
        .copied()
        .ok_or("missing composer-shell with question")?;
    let question_card = question_labels
        .containers
        .get(&Id::from("composer-question"))
        .copied()
        .ok_or("missing composer-question")?;
    assert!(
        question_card.y + question_card.height < shell.y,
        "question card {question_card:?} must sit independently above composer-shell {shell:?}"
    );
    assert!((question_card.width - shell.width).abs() < 2.0);

    let option_a = question_labels
        .text_bounds("Option A — Standalone prompt card")
        .ok_or("missing option A label")?;
    assert!(
        option_a.width > 180.0,
        "option label must not be horizontally compressed to prompt width: {option_a:?}"
    );

    let submit = question_labels
        .text_bounds("Submit answers")
        .ok_or("missing Submit answers button")?;
    let dismiss = question_labels
        .text_bounds("Dismiss")
        .ok_or("missing Dismiss button")?;
    assert!(
        submit.y + submit.height <= question_card.y + question_card.height,
        "Submit button {submit:?} must stay unclipped inside question card {question_card:?}"
    );
    assert!((submit.y - dismiss.y).abs() < 2.0);
    assert!(
        question_card.y + question_card.height - submit.y >= 16.0,
        "Submit button row must retain vertical breathing room"
    );

    state.workspace.thread_mut("thread")?.runs[0]
        .questions
        .clear();
    let _ = wb.sync(&state);
    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let row = labels.containers.get(&row_id).ok_or("thread row")?;
    assert!(
        labels.text.iter().any(|(label, bounds)| {
            label.starts_with("Working ") && row.contains(bounds.center())
        })
    );
    Ok(())
}

#[tokio::test]
async fn question_answer_ime_isolated_from_draft() -> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::PendingQuestion;
    use iced::advanced::input_method::Event as Ime;

    let directory = tempfile::tempdir()?;
    let settings = Settings::load_for_test(directory.path());
    let mut state = active_prompt_backend(directory.path())?;
    let run = state
        .workspace
        .thread_mut("thread")?
        .runs
        .last_mut()
        .ok_or("run")?;
    run.questions.push(PendingQuestion {
        id: uuid::Uuid::new_v4(),
        created_at: String::new(),
        message_response: true,
        questions: vec![serde_json::json!({
            "id": "choice", "question": "Choose or type",
            "options": [{"label": "Option A"}], "allowCustomAnswer": true
        })],
    });
    let mut wb = Workbench::default();
    let mut ui = Interface::new(Size::new(1100.0, 560.0)).await?;
    let _ = wb.sync(&state);
    let frame = |ui: &mut Interface, event| {
        ui.prepare(wb.view(&state, &settings, ui.viewport, false), event)
    };
    let labels = frame(&mut ui, None).0;
    let bounds = labels.composer_editor.ok_or("editor")?;
    let editor = bounds.center();
    let option = labels.at("Option A").ok_or("option")?;
    let submit = labels.at("Submit answers").ok_or("submit")?;
    let answer = labels
        .focusable
        .iter()
        .copied()
        .find(|point| point.x > bounds.x && point.y > option.y + 5.0 && point.y < submit.y - 5.0)
        .ok_or("custom answer field")?;
    let click = |point| {
        [
            (
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                point,
            ),
            (
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                point,
            ),
        ]
    };
    for event in click(editor) {
        frame(&mut ui, Some(event));
    }
    assert!(
        frame(&mut ui, None)
            .0
            .focused
            .contains(&Id::from("composer-editor"))
    );
    for event in click(answer) {
        frame(&mut ui, Some(event));
    }
    let draft_pixels = |ui: &mut Interface| -> Result<_, Box<dyn std::error::Error>> {
        let redraw = Event::Window(iced::window::Event::RedrawRequested(
            iced::time::Instant::now(),
        ));
        frame(ui, Some((redraw, answer)));
        let pixels = render_workbench_frame(ui, &wb, &state, &settings)?;
        Ok(image::imageops::crop_imm(
            &pixels,
            bounds.x as u32,
            bounds.y as u32,
            bounds.width as u32,
            bounds.height as u32,
        )
        .to_image())
    };
    let before = draft_pixels(&mut ui)?;
    let (labels, messages) = frame(
        &mut ui,
        Some((Event::InputMethod(Ime::Preedit("ni".into(), None)), answer)),
    );
    assert!(
        !labels.focused.contains(&Id::from("composer-editor")),
        "draft still focused after clicking the answer"
    );
    assert!(messages.is_empty());
    assert!(
        before == draft_pixels(&mut ui)?,
        "answer preedit changed the draft pixels"
    );
    let (_, messages) = frame(
        &mut ui,
        Some((Event::InputMethod(Ime::Commit("你".into())), answer)),
    );
    assert!(matches!(
        messages.as_slice(),
        [Message::Composer(composer::Message::Question(_))]
    ));
    for event in click(editor) {
        frame(&mut ui, Some(event));
    }
    let (_, messages) = frame(
        &mut ui,
        Some((Event::InputMethod(Ime::Commit("好".into())), editor)),
    );
    assert!(matches!(
        messages.as_slice(),
        [Message::Composer(composer::Message::Edit(_))]
    ));
    Ok(())
}

#[tokio::test]
async fn sidebar_thread_drag_inserts_one_reference_and_keeps_the_current_draft()
-> Result<(), Box<dyn std::error::Error>> {
    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let mut state = Backend::default();
    let session = Session::open_with_config(
        &directory.path().join("state"),
        ice::config::ConfigFile::new(directory.path().join("config.toml")),
    )?;
    let link = session
        .environment()
        .thread_markdown_link("source", "排查 [UI]");
    state.session = Some(session);
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Demo".into(),
        None,
    )?;
    for (id, title) in [("source", "排查 [UI]"), ("current", "Current")] {
        state.workspace.open_thread(
            id.into(),
            "project".into(),
            title.into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
    }
    let mut settings = Settings::load_for_test(directory.path());
    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let _ = wb.open_thread_by_id("current".into(), &state);
    let _ = wb.composer.append_text("参考 这里".into());
    for _ in 0..3 {
        let _ = wb.update(
            Message::Composer(composer::Message::Edit(
                iced::widget::text_editor::Action::Move(iced::widget::text_editor::Motion::Left),
            )),
            &state,
            &mut settings,
        );
    }
    let mut ui = Interface::new(Size::new(1320.0, 800.0)).await?;
    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let start = labels
        .containers
        .get(&Id::from("thread-row/source"))
        .ok_or("row")?
        .center();
    let end = labels.composer_editor.ok_or("editor")?.center();
    let viewport = ui.viewport;
    let idle = render_frame(
        &mut ui,
        &settings,
        wb.view(&state, &settings, viewport, false),
        mouse::Cursor::Available(end),
    )?;
    let mut preview = None;
    let mut gesture = |wb: &mut Workbench, to: Point, release: Point| {
        for (event, point) in [
            (mouse::Event::CursorMoved { position: start }, start),
            (mouse::Event::ButtonPressed(mouse::Button::Left), start),
            (mouse::Event::CursorMoved { position: to }, to),
            (mouse::Event::ButtonReleased(mouse::Button::Left), release),
        ] {
            let (_, messages) = ui.prepare(
                wb.view(&state, &settings, ui.viewport, false),
                Some((Event::Mouse(event), point)),
            );
            for message in messages {
                let _ = wb.update(message, &state, &mut settings);
            }
            if preview.is_none()
                && matches!(event, mouse::Event::CursorMoved { position } if position == end)
            {
                preview = Some(render_frame(
                    &mut ui,
                    &settings,
                    wb.view(&state, &settings, viewport, false),
                    mouse::Cursor::Available(end),
                ));
            }
        }
    };
    let outside = Point::new(end.x, end.y - 180.0);
    gesture(&mut wb, outside, outside);
    gesture(&mut wb, end, start);
    assert_eq!(wb.thread.as_deref(), Some("current"));
    assert_eq!(wb.composer.draft_prompt(), "参考 这里");
    gesture(&mut wb, end, end);
    gesture(&mut wb, end, end);
    assert_eq!(wb.thread.as_deref(), Some("current"));
    assert_eq!(wb.composer.draft_prompt(), format!("参考 {link} 这里"));
    assert!(!wb.composer.text().contains("ice-thread://"));
    gesture(&mut wb, start, start);
    assert_eq!(wb.thread.as_deref(), Some("source"));
    assert!(wb.composer.draft_prompt().is_empty());

    // The drop tint alone must not pass for the floating title. Sample the
    // empty center of the editor, clear of both draft text and toolbar icons.
    let preview = preview.ok_or("missing drag frame")??;
    let (x, y) = (end.x as u32, end.y as u32);
    let tint = preview.get_pixel(x, y);
    assert_ne!(tint, idle.get_pixel(x, y), "missing drop highlight");
    let title_visible = (y + 12..y + 48).any(|row| {
        (x + 44..x + 110).any(|col| preview.get_pixel(col, row)[1].abs_diff(tint[1]) > 80)
    });
    assert!(title_visible, "thread title hidden behind composer");
    Ok(())
}

#[tokio::test]
async fn environment_popup_follows_sidebar_and_highlights_through_pin()
-> Result<(), Box<dyn std::error::Error>> {
    use ice_desktop_environments::{Event as Env, Item, Kind, Mode, Overview, State};
    use uuid::Uuid;

    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.appearance = style::Appearance::Forest;
    settings.sync_theme(&Default::default());
    let mut state = State::default();
    state.open(Mode::More);
    let item = |kind, name: &str, host: &str, thread: &str| Item {
        id: Uuid::new_v4(),
        kind,
        name: name.into(),
        host: host.into(),
        last_thread: thread.into(),
        running: 0,
        waiting: 0,
        online: true,
    };
    let wsl = item(Kind::Wsl, "WSL", "Ubuntu-24.04", "测试环境切换");
    let active = wsl.id;
    let overview = Overview {
        items: vec![
            item(Kind::Local, "Windows", "WORKSTATION", "整理本地变更"),
            wsl,
            item(
                Kind::Remote,
                "Build server",
                "SSH · linux",
                "Review changes",
            ),
        ],
        active,
        pins: &[],
        state: &state,
    };
    let viewport = Size::new(980.0, 470.0);
    let mut ui = Interface::new(viewport).await?;
    let mut wb = Workbench::default();
    for width in [244.0, 304.0, 420.0] {
        wb.sidebar.environment_width = Some(width);
        let span = wb.sidebar.thread_list_span(viewport.width);
        let picker = || {
            overview
                .picker(viewport, span.clone(), settings.app_theme.colors())
                .ok_or("missing picker")
        };
        let (layout, _) = ui.prepare(picker()?, None);
        let position = layout.at("WSL").ok_or("missing WSL")?;
        let pin = layout
            .focusable
            .iter()
            .copied()
            .filter(|point| (point.y - position.y).abs() < 15.0)
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .ok_or("missing pin")?;
        ui.prepare(
            picker()?,
            Some((
                Event::Mouse(mouse::Event::CursorMoved { position }),
                position,
            )),
        );
        let image = render_frame(
            &mut ui,
            &settings,
            picker()?,
            mouse::Cursor::Available(position),
        )?;
        // Sample the top padding of the hovered row, clear of text and icons.
        let y = (pin.y - style::scaled(16.0)) as u32;
        let margin = image.get_pixel(span.start as u32 + 2, y);
        assert_eq!(margin, image.get_pixel(span.end as u32 - 3, y));
        let row = image.get_pixel(position.x as u32, y);
        assert_ne!(row, margin);
        assert_eq!(row, image.get_pixel(pin.x as u32, y));
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        ui.prepare(picker()?, Some((press, pin)));
        let (_, events) = ui.prepare(picker()?, Some((release, pin)));
        assert!(matches!(events.as_slice(), [Env::Pin(id)] if *id == active));
    }
    Ok(())
}

#[tokio::test]
async fn sidebar_thread_rows_keep_project_space_across_environments_and_hover()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::environment::EnvironmentIdentity;
    use ice_desktop_environments::{Item, Kind, Overview, State};
    use uuid::Uuid;

    load_desktop_fonts()?;
    let directory = tempfile::tempdir()?;
    let settings = Settings::load_for_test(directory.path());
    let source = |kind, name: &str, projects: &[&str]| -> Result<_, Box<dyn std::error::Error>> {
        let id = Uuid::new_v4();
        let item = Item {
            id,
            kind,
            name: name.into(),
            host: String::new(),
            last_thread: String::new(),
            running: 0,
            waiting: 0,
            online: true,
        };
        let mut state = Backend::default();
        state.remote_environment = Some(EnvironmentIdentity {
            id,
            name: name.into(),
        });
        for &project in projects {
            state.workspace.add_project(
                project.into(),
                directory.path().join(project),
                project.into(),
                None,
            )?;
            state.workspace.open_thread(
                project.into(),
                project.into(),
                "Conversation".into(),
                ModelSelection {
                    instance_id: "codex".into(),
                    model: "test".into(),
                },
            )?;
        }
        Ok((state, item))
    };
    let long_project = "long-project-name-that-requires-truncation";
    let long_environment = "remote-environment-with-a-very-long-name";
    let (local, windows) = source(Kind::Local, "Windows", &["app", long_project])?;
    let (remote, wsl) = source(Kind::Wsl, "WSL", &["tools"])?;
    let (server, linux) = source(Kind::Remote, long_environment, &["server"])?;
    let owner = Workbench::default();
    let peer = Workbench::default();
    let host = Workbench::default();
    let switcher = State::default();
    let mut view = owner.sidebar_view(&local, &settings);
    view.peers
        .push((&peer.sidebar, peer.sidebar_view(&remote, &settings)));
    view.peers
        .push((&host.sidebar, host.sidebar_view(&server, &settings)));
    view.environments = Some(Overview {
        active: windows.id,
        items: vec![windows, wsl, linux],
        pins: &[],
        state: &switcher,
    });
    let cs = settings.app_theme.colors();
    let mut ui = Interface::new(Size::new(570.0, 760.0)).await?;
    for (width, scale) in [
        (205.0, 1.0),
        (244.0, 1.0),
        (285.0, 1.0),
        (304.0, 1.0),
        (480.0, 1.0),
        (288.0, 16.0 / 14.0),
    ] {
        ice_ui::set_thread_ui_typography(ice_ui::FontFamily::Default, scale);
        let label = |labels: &Labels, id: &str, name: &str| {
            let row = labels.containers[&Id::from(format!("thread-row/{id}"))];
            labels
                .text
                .iter()
                .find(|(text, rect)| text == name && row.contains(rect.center()))
                .map(|(_, rect)| *rect)
        };
        let check_projects = |labels: &Labels| {
            for (project, environment) in [
                ("app", "Windows"),
                (long_project, "Windows"),
                ("tools", "WSL"),
                ("server", long_environment),
            ] {
                assert!(
                    label(labels, project, project).is_some(),
                    "missing {project}"
                );
                assert!(label(labels, project, environment).is_none());
            }
        };
        let single = owner.sidebar_view(&local, &settings);
        let (single_labels, _) = ui.prepare(owner.sidebar.view(&single, width, cs), None);
        let sidebar = || owner.sidebar.view(&view, width, cs);
        let (labels, _) = ui.prepare(sidebar(), None);
        check_projects(&labels);
        let first = label(&labels, "app", "app").ok_or("missing project")?;
        let long = label(&labels, long_project, long_project).ok_or("missing long project")?;
        assert_eq!(
            label(&single_labels, long_project, long_project).map(|r| r.width),
            Some(long.width)
        );
        let position = first.center();
        ui.prepare(
            sidebar(),
            Some((
                Event::Mouse(mouse::Event::CursorMoved { position }),
                position,
            )),
        );
        let (hovered, _) = ui.prepare(sidebar(), None);
        let settle = hovered.containers[&Id::from("thread-settle/app")];
        check_projects(&hovered);
        let project = label(&hovered, "app", "app").ok_or("missing hovered project")?;
        assert_eq!(project.x, first.x);
        assert!(project.x + project.width < settle.x);
        assert_eq!(label(&hovered, long_project, long_project), Some(long));
        ui.prepare(
            sidebar(),
            Some((Event::Mouse(mouse::Event::CursorLeft), position)),
        );

        // Cached rows stay in All when Windows is the only online environment.
        for online in [false, true] {
            let overview = view.environments.as_mut().ok_or("missing overview")?;
            for item in &mut overview.items {
                item.online = item.kind == Kind::Local || online;
            }
            let (updated, _) = ui.prepare(owner.sidebar.view(&view, width, cs), None);
            check_projects(&updated);
            assert_eq!(label(&updated, long_project, long_project), Some(long));
        }
    }
    Ok(())
}

#[tokio::test]
async fn sidebar_thread_card_keeps_title_above_metadata_and_reveals_actions_on_hover()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let project_root = directory.path().join("network-check");
    std::fs::create_dir_all(&project_root)?;
    let session = Session::open_with_config(
        &directory.path().join("state"),
        ice::config::ConfigFile::new(directory.path().join("config.toml")),
    )?;
    let expected_host = session.environment().name.clone();
    let project = session.open_project(&project_root, directory.path())?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = false;
    let mut state = Backend::default();
    state.workspace = session.snapshot()?;
    state.session = Some(session);
    state.workspace.open_thread(
        "thread-1".into(),
        project.id,
        "Inspect local bandwidth usage".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;

    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let mut ui = Interface::new(Size::new(1440.0, 860.0)).await?;
    let (labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);

    let row_bounds = *labels
        .containers
        .get(&Id::from("thread-row/thread-1"))
        .ok_or("missing thread-row/thread-1")?;
    let in_row = |needle: &str| {
        labels
            .text
            .iter()
            .find(|(text, bounds)| text == needle && row_bounds.contains(bounds.center()))
            .map(|(_, bounds)| *bounds)
    };

    let project_bounds = in_row("network-check").ok_or("missing project directory on line 2")?;
    let title_bounds =
        in_row("Inspect local bandwidth usage").ok_or("missing thread title on line 1")?;
    let badge_bounds = in_row("NC").ok_or("missing project initials badge")?;
    assert!(
        in_row(&expected_host).is_none(),
        "a single source needs no hostname"
    );
    assert!(title_bounds.y + title_bounds.height <= project_bounds.y);
    assert!((project_bounds.center_y() - badge_bounds.center_y()).abs() < 1.0);
    assert!(
        (title_bounds.x - badge_bounds.x).abs() < 8.0,
        "thread title ({title_bounds:?}) must align with card left edge ({badge_bounds:?}) without badge indent"
    );
    assert!(
        row_bounds.height <= 54.0,
        "two-line thread card grew to {} logical pixels",
        row_bounds.height
    );
    assert!(
        title_bounds.height < settings.preferences.typography.chat_size() * 1.35,
        "sidebar thread title height ({}) must stay smaller than chat body line height",
        title_bounds.height
    );

    let settle_id = Id::from("thread-settle/thread-1");
    assert!(!labels.containers.contains_key(&settle_id));
    let position = title_bounds.center();
    ui.prepare(
        wb.view(&state, &settings, ui.viewport, false),
        Some((
            Event::Mouse(mouse::Event::CursorMoved { position }),
            position,
        )),
    );
    let (hovered, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    let settle_point = hovered
        .containers
        .get(&settle_id)
        .ok_or("missing inline Settle button after hover")?
        .center();
    assert!((settle_point.y - project_bounds.center_y()).abs() < 1.0);
    assert!(hovered.text.iter().any(|(text, bounds)| {
        text == "Inspect local bandwidth usage" && *bounds == title_bounds
    }));
    let mut emitted = Vec::new();
    for event in [
        mouse::Event::CursorMoved {
            position: settle_point,
        },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        emitted.extend(
            ui.prepare(
                wb.view(&state, &settings, ui.viewport, false),
                Some((Event::Mouse(event), settle_point)),
            )
            .1,
        );
    }
    let mut settled = false;
    let mut selected_thread = false;
    for message in emitted {
        if let Message::Sidebar(sidebar_msg) = message {
            match wb.sidebar.update(sidebar_msg) {
                sidebar::Action::ThreadMutation {
                    thread_id,
                    mutation: ice::orchestration::ThreadMutation::Settle,
                } if thread_id == "thread-1" => settled = true,
                sidebar::Action::Thread(_) => selected_thread = true,
                _ => {}
            }
        }
    }
    assert!(
        settled,
        "inline Settle action must emit ThreadMutation::Settle"
    );
    assert!(
        !selected_thread,
        "clicking inline Settle must not also fire outer row selection"
    );
    Ok(())
}

#[tokio::test]
async fn side_chat_multi_tab_details_promotion_and_waiting_banner()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{ApprovalKind, ApprovalPrompt, PendingApproval, RunStatus, SideChat};

    let directory = tempfile::tempdir()?;
    let project_root = directory.path().join("demo");
    let state_dir = directory.path().join("state");
    std::fs::create_dir_all(&project_root)?;
    std::fs::create_dir_all(&state_dir)?;
    let config = ice::config::ConfigFile::new(directory.path().join("config.toml"));
    std::fs::write(
        config.path(),
        ["codex", "claude", "opencode", "pi"]
            .map(|id| format!("[providers.{id}]\ndriver = \"{id}\"\nenabled = false\n"))
            .concat(),
    )?;

    // Pre-seed workspace.json with a Claude main thread + one existing used side chat.
    let mut seed = Workspace::default();
    seed.add_project(
        "project-1".into(),
        project_root.clone(),
        "demo".into(),
        None,
    )?;
    let claude_model = ModelSelection {
        instance_id: "claude".into(),
        model: "claude-sonnet-4-6".into(),
    };
    seed.open_thread(
        "parent-1".into(),
        "project-1".into(),
        "Parent Claude Thread".into(),
        claude_model.clone(),
    )?;
    seed.open_thread(
        "side-used".into(),
        "project-1".into(),
        "Inspect retry bug".into(),
        claude_model,
    )?;
    let parent_capture = SideChat::capture(seed.threads.get("parent-1").ok_or("parent-1")?);
    {
        let side = seed.thread_mut("side-used")?;
        side.side_chat = Some(parent_capture);
        side.metadata.parent_thread = Some("parent-1".into());
        side.begin("sm1".into(), "Why did retry loop?".into(), None)?;
        if let Some(run) = side.runs.last_mut() {
            run.update_reply("sr1".into(), "Backoff was reset on timeout.", true);
            run.finish(RunStatus::Completed, None);
        }
    }
    std::fs::write(state_dir.join("workspace.json"), serde_json::to_vec(&seed)?)?;

    let session = Session::open_with_config(&state_dir, config)?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = true;

    // Legacy SavedPanel with unit `"side-chat"` must deserialize cleanly alongside keyed side chats.
    let saved_legacy: SavedPanel = serde_json::from_value(serde_json::json!({
        "scope": {
            "environment": session.environment().id,
            "project": "project-1",
            "thread": "parent-1"
        },
        "tabs": {
            "layout": "split",
            "opened": ["files", "side-chat", "side-chat:kept-1"],
            "active": "side-chat:kept-1"
        }
    }))?;
    let saved_json = serde_json::to_value(&saved_legacy)?;
    assert_eq!(
        saved_json["tabs"]["opened"],
        serde_json::json!(["files", "side-chat:kept-1"])
    );
    assert_eq!(
        saved_json["tabs"]["active"],
        serde_json::json!("side-chat:kept-1")
    );

    let mut state = Backend::default();
    state.session = Some(session.clone());
    state.workspace = session.snapshot()?;
    state.providers = Some(serde_json::from_value(serde_json::json!({
        "claude": {
            "instance_id": "claude",
            "display_name": "Claude",
            "driver": "claude",
            "enabled": true,
            "available": true,
            "installed": true,
            "checked_at": "",
            "models": [{
                "slug": "claude-sonnet-4-6",
                "name": "Claude Sonnet 4.6",
                "is_default": true,
                "reasoning_efforts": [],
                "supports_fast": false
            }]
        }
    }))?);

    let mut wb = Workbench::default();
    wb.restore(&settings);
    let _ = wb.sync(&state);
    assert_eq!(wb.thread.as_deref(), Some("parent-1"));
    assert!(
        wb.right_panel_availability(&state).side_chat,
        "non-Codex main thread must allow Side chat"
    );

    // Open two fresh side chats in Right Panel -> two independent SideChat tabs.
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::NewSideChat),
        &state,
        &mut settings,
    );
    state.workspace = session.snapshot()?;
    let _ = wb.sync(&state);
    let Some(Surface::SideChat(first_side)) = wb.right_panel.active().cloned() else {
        return Err("expected first SideChat tab active".into());
    };

    let _ = wb.update(
        Message::RightPanel(right_panel::Message::NewSideChat),
        &state,
        &mut settings,
    );
    state.workspace = session.snapshot()?;
    let _ = wb.sync(&state);
    let Some(Surface::SideChat(second_side)) = wb.right_panel.active().cloned() else {
        return Err("expected second SideChat tab active".into());
    };
    assert_ne!(first_side, second_side);

    let mut ui = Interface::new(Size::new(1440.0, 860.0)).await?;
    let (pane_labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(
        pane_labels.at("Context from").is_some(),
        "side chat transcript must show Context from divider"
    );
    assert!(
        pane_labels.at("Add to chat").is_some(),
        "side chat header must show Add to chat button"
    );

    let start = pane_labels
        .containers
        .get(&Id::from("thread-row/parent-1"))
        .ok_or("parent row")?
        .center();
    let end = pane_labels
        .containers
        .get(&Id::from(format!("side-chat-{second_side}-composer-shell")))
        .ok_or("side chat composer")?
        .center();
    let mut dropped = false;
    for (event, point) in [
        (mouse::Event::CursorMoved { position: start }, start),
        (mouse::Event::ButtonPressed(mouse::Button::Left), start),
        (mouse::Event::CursorMoved { position: end }, end),
        (mouse::Event::ButtonReleased(mouse::Button::Left), end),
    ] {
        let (_, messages) = ui.prepare(
            wb.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), point)),
        );
        for msg in messages {
            if let Message::ThreadDropped { source, side_chat } = &msg {
                assert_eq!(source, "parent-1");
                assert_eq!(side_chat.as_ref(), Some(&second_side));
                dropped = true;
            }
            let _ = wb.update(msg, &state, &mut settings);
        }
    }
    assert!(dropped);
    assert!(wb.composer.draft_prompt().is_empty());

    // Closing unused side chat tabs auto-deletes them from the persisted Session.
    for unused in [&second_side, &first_side] {
        let _ = wb.update(
            Message::RightPanel(right_panel::Message::Close(Surface::SideChat(
                unused.clone(),
            ))),
            &state,
            &mut settings,
        );
    }
    state.workspace = session.snapshot()?;
    let _ = wb.sync(&state);
    assert!(
        !state.workspace.threads.contains_key(&second_side)
            && !state.workspace.threads.contains_key(&first_side),
        "closing unused side chats must auto-delete them"
    );

    // Open the persisted used side chat, then close its tab -> must be preserved!
    let _ = wb.update(
        Message::OpenSideChatInPanel("side-used".into()),
        &state,
        &mut settings,
    );
    assert_eq!(
        wb.right_panel.active(),
        Some(&Surface::SideChat("side-used".into()))
    );
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::Close(Surface::SideChat(
            "side-used".into(),
        ))),
        &state,
        &mut settings,
    );
    state.workspace = session.snapshot()?;
    let _ = wb.sync(&state);
    assert!(
        state.workspace.threads.contains_key("side-used"),
        "closing a used side chat must preserve it"
    );

    // Close right panel so Details is visible and test waiting banner when side-used has an active approval.
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::Toggle),
        &state,
        &mut settings,
    );
    {
        let side = state.workspace.thread_mut("side-used")?;
        side.begin("sm2".into(), "Run status".into(), None)?;
        let run = side.runs.last_mut().ok_or("missing active run")?;
        run.approvals.push(PendingApproval {
            id: uuid::Uuid::new_v4(),
            created_at: String::new(),
            prompt: ApprovalPrompt {
                kind: ApprovalKind::Command,
                detail: Some("git status".into()),
                directory: None,
                reason: None,
                can_approve: true,
            },
        });
    }
    let _ = wb.sync(&state);
    let (main_labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(main_labels.at("Side Chat Approval").is_some());
    assert!(
        main_labels.at("Side chat waiting").is_some(),
        "main thread must show waiting banner when hidden side chat needs approval"
    );
    assert!(
        main_labels.at("Open approval").is_some(),
        "waiting banner must offer Open approval button"
    );
    assert!(
        main_labels.at("Inspect retry bug").is_some(),
        "Thread Details Side chats section must list the preserved side chat"
    );

    // Clicking Open approval opens the side chat tab in Right Panel and hides the waiting banner.
    let _ = wb.update(
        Message::OpenSideChatInPanel("side-used".into()),
        &state,
        &mut settings,
    );
    assert_eq!(
        wb.right_panel.active(),
        Some(&Surface::SideChat("side-used".into()))
    );

    // Add to chat inserts the side chat markdown link into parent composer.
    let link = session
        .environment()
        .thread_markdown_link("side-used", "Inspect retry bug");
    let _ = wb.composer.append_text(link);
    assert!(wb.composer.draft_prompt().contains("side-used"));

    // Promote side chat to main view: closes right panel tab without deleting, opens in main view, highlights parent in sidebar.
    let _ = wb.update(
        Message::RightPanel(right_panel::Message::PromoteSideChat("side-used".into())),
        &state,
        &mut settings,
    );
    assert_eq!(wb.thread.as_deref(), Some("side-used"));
    assert_eq!(
        listed_ancestor(&state.workspace, "side-used"),
        "parent-1",
        "promoted side chat must keep parent highlighted in sidebar"
    );
    assert!(
        session.snapshot()?.threads.contains_key("side-used"),
        "promoting a side chat must never delete it"
    );
    let (promoted_labels, _) = ui.prepare(wb.view(&state, &settings, ui.viewport, false), None);
    assert!(
        promoted_labels.at("Context from").is_some(),
        "promoted side chat in main view must display Context from parent divider"
    );

    // Clicking ice-thread:// reference to the side chat returns to parent main view + opens SideChat tab in Right Panel.
    let ref_uri = session.environment().thread_reference("side-used");
    let _ = wb.open_transcript_link(&ref_uri, &state, false);
    assert_eq!(wb.thread.as_deref(), Some("parent-1"));
    assert_eq!(
        wb.right_panel.active(),
        Some(&Surface::SideChat("side-used".into()))
    );

    session.shutdown().await;
    Ok(())
}
