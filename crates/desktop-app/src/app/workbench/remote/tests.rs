use super::*;
use crate::app::workbench::thread_actions;
use ice_session::SessionService;

#[tokio::test]
async fn web_deletion_moves_local_and_remote_desktops_off_the_deleted_thread()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::ModelSelection;
    use ice_code_server::{local::Session, sharing::Sharing};
    use iced::futures::StreamExt;

    let temp = tempfile::tempdir()?;
    let mut ws = ice::orchestration::Workspace::default();
    ws.add_project("p".into(), temp.path().into(), "Project".into(), None)?;
    for id in ["first", "second"] {
        ws.open_thread(
            id.into(),
            "p".into(),
            id.into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
    }
    std::fs::write(temp.path().join("workspace.json"), serde_json::to_vec(&ws)?)?;
    let session = Session::open_with_config(
        temp.path(),
        ice::config::ConfigFile::new(temp.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, temp.path())?;
    let link = sharing.create("Web", &ice::sharing::standard_scopes())?;
    let remote = Remote::pair(link.url(sharing.local_address())).await?;
    let mut snapshots = Box::pin(remote.clone().watch());
    let mut env = Workspace::default();
    let mut local = Workbench::default();
    let mut state = Backend::default();
    let timeout = std::time::Duration::from_secs(10);
    let initial = tokio::time::timeout(timeout, snapshots.next())
        .await?
        .ok_or("missing shell")??;
    let _ = env.snapshot(1, &remote, &initial, false);
    state.workspace = session.snapshot()?;
    let _ = local.sync(&state);
    let _ = local.select_thread_by_id("first".into(), &state);
    let _ = env
        .workbench
        .select_thread_by_id("first".into(), &env.backend);
    let _ = env.subscribe();
    let late = Box::new(state.workspace.threads["first"].as_ref().clone());
    let watch = env.watched.as_ref().ok_or("missing subscription")?.token;
    env.pending_jump = Some(("first".into(), "message".into()));
    for (deleted, expected) in [("first", Some("second")), ("second", None)] {
        remote
            .request(
                "orchestration.dispatchCommand",
                serde_json::json!({
                    "commandId": Uuid::new_v4(), "type": "thread.delete", "threadId": deleted,
                }),
            )
            .await?;
        let snapshot = tokio::time::timeout(timeout, async {
            loop {
                let snapshot = snapshots.next().await.ok_or("missing update")??;
                if !snapshot.workspace.threads.contains_key(deleted) {
                    return Ok::<_, Box<dyn std::error::Error>>(snapshot);
                }
            }
        })
        .await??;
        let _ = env.snapshot(1, &remote, &snapshot, false);
        state.workspace = session.snapshot()?;
        let _ = local.sync_workspace(&state, false);
        for wb in [&local, &env.workbench] {
            assert_eq!(wb.thread.as_deref(), expected);
            assert_eq!(wb.is_project_draft(), expected.is_none());
            assert_ne!(wb.composer.thread_id(), Some(deleted));
            assert!(!wb.history.can_go_back(&state.workspace));
        }
        assert_eq!(
            env.watched.as_ref().map(|watch| watch.id.as_str()),
            expected
        );
        assert!(env.pending_jump.is_none());
    }
    let _ = env.detail(watch, "first".into(), Ok(late));
    assert!(env.backend.workspace.threads.is_empty());
    assert!(!env.retrying);
    assert!(state.workspace.projects.contains_key("p"));
    Ok(())
}

#[tokio::test]
async fn remote_queue_reuses_uploaded_files_and_rejects_read_only_cancellation()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::client::QueueUpdate;
    use ice::orchestration::{AttachmentKind, ModelSelection, QueuedRun, Run};
    use ice_code_server::{local::Session, sharing::Sharing};
    use iced::futures::StreamExt;
    use std::fs;

    let temp = tempfile::tempdir()?;
    let mut workspace = ice::orchestration::Workspace::default();
    workspace.add_project("p".into(), temp.path().into(), "Project".into(), None)?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "test".into(),
    };
    workspace.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
    let thread = workspace.thread_mut("t")?;
    thread.metadata.queue_held = true;
    let run = Run::new(
        model,
        Default::default(),
        "m".into(),
        "waiting".into(),
        vec![],
    );
    let id = run.id;
    thread.queued.push(QueuedRun {
        hold: None,
        run,
        fresh_context: false,
    });
    fs::write(
        temp.path().join("workspace.json"),
        serde_json::to_vec(&workspace)?,
    )?;
    let session = Session::open_with_config(
        temp.path(),
        ice::config::ConfigFile::new(temp.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, temp.path())?;
    let link = sharing.create("Desktop", &ice::sharing::standard_scopes())?;
    let remote = Remote::pair(link.url(sharing.local_address())).await?;
    let read_link = sharing.create("Viewer", &["orchestration:read".into()])?;
    let viewer = Remote::pair(read_link.url(sharing.local_address())).await?;
    assert!(viewer.resume_queue("t", id).await.is_err());
    let stale = remote
        .resume_queue("t", uuid::Uuid::new_v4())
        .await
        .expect_err("resume must match the observed queue head");
    assert!(
        stale.to_string().contains("The paused queue changed"),
        "{stale}"
    );
    assert!(
        viewer
            .update_queued("t", id, QueueUpdate::Cancel)
            .await
            .is_err()
    );

    let path = temp.path().join("note.txt");
    fs::write(&path, "note")?;
    let mut review = ice::prompt_context::Reference::review(
        "src/a.rs",
        "changes",
        "Changes",
        3..5,
        "+1 to +2",
        "+a\n+b".into(),
    );
    review.set_comment("请看这两行".into());
    let terminal = ice::prompt_context::Reference::terminal(
        "term-1",
        "shell",
        1,
        2,
        "cargo check\nerror".into(),
    );
    let references = [review, terminal];
    let prompt = ice::prompt_context::compose("note", &references);
    remote
        .update_queued(
            "t",
            id,
            QueueUpdate::Edit {
                text: prompt.clone(),
                retained: Vec::new(),
                files: vec![path.clone()],
            },
        )
        .await?;
    fs::remove_file(path)?;
    let mut projections = Box::pin(remote.clone().thread("t".into()));
    let projected = tokio::time::timeout(std::time::Duration::from_secs(5), projections.next())
        .await?
        .ok_or("missing remote thread")??;
    let retained = &projected.queued[0].run.attachments;
    assert!(projected.metadata.queue_held);
    assert_eq!(
        projected.queued[0].hold,
        Some(ice::orchestration::QueueHold::UserStopped)
    );
    assert_eq!(projected.queued[0].run.prompt, prompt);
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].name, "note.txt");
    let image = temp.path().join("picture.png");
    image::RgbImage::new(4, 3).save(&image)?;
    remote
        .update_queued(
            "t",
            id,
            QueueUpdate::Edit {
                text: ice::prompt_context::compose("note and picture", &references),
                retained: retained.clone(),
                files: vec![image],
            },
        )
        .await?;
    let saved = session.snapshot()?;
    let queued = &saved.threads["t"].queued[0].run;
    assert_eq!(
        ice::prompt_context::extract(&queued.prompt),
        ("note and picture".to_owned(), references.to_vec())
    );
    assert_eq!(queued.attachments.len(), 2);
    assert_eq!(queued.attachments[0], retained[0]);
    assert_eq!(queued.attachments[1].kind, AttachmentKind::Image);
    remote.update_queued("t", id, QueueUpdate::Cancel).await?;
    assert!(session.snapshot()?.threads["t"].queued.is_empty());
    Ok(())
}

#[tokio::test]
async fn remote_fork_keeps_the_selected_turn_and_isolates_git_changes()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::client::WorkspaceStrategy;
    use ice::orchestration::{ModelSelection, RunStatus};
    use ice_code_server::{local::Session, sharing::Sharing};
    use iced::futures::StreamExt;
    use serde_json::json;
    use std::{fs, process::Command, time::Duration};

    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    fs::create_dir(&root)?;
    let git = |args: &[&str]| -> std::io::Result<()> {
        let output = Command::new("git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(std::io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        Ok(())
    };
    git(&["init", "-b", "main"])?;
    fs::write(root.join("sample"), "committed")?;
    git(&["add", "sample"])?;
    git(&["commit", "-m", "initial"])?;
    fs::write(root.join("sample"), "dirty")?;

    let mut ws = ice::orchestration::Workspace::default();
    ws.add_project("p".into(), root.clone(), "Project".into(), None)?;
    ws.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let source = ws.thread_mut("t")?;
    source.branch = Some("main".into());
    for message in ["first", "second"] {
        source.begin(message.into(), message.into(), None)?;
        let run = source.runs.last_mut().ok_or("missing run")?;
        run.update_reply(format!("reply-{message}"), message, true);
        run.finish(RunStatus::Completed, None);
    }
    let run = source.runs[0].id;
    let attachment = ice::orchestration::Attachment {
        id: Uuid::new_v4(),
        name: "原文.txt".into(),
        kind: ice::orchestration::AttachmentKind::File,
        bytes: 7,
        mime_type: None,
    };
    source.runs[0].attachments.push(attachment.clone());
    fs::write(temp.path().join("workspace.json"), serde_json::to_vec(&ws)?)?;
    let session = Session::open_with_config(
        temp.path(),
        ice::config::ConfigFile::new(temp.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, temp.path())?;
    let full = sharing.create("Owner", &ice::sharing::standard_scopes())?;
    let limited = sharing.create(
        "Chat",
        &["orchestration:read".into(), "orchestration:operate".into()],
    )?;
    let owner = Remote::pair(full.url(sharing.local_address())).await?;
    let chat = Remote::pair(limited.url(sharing.local_address())).await?;
    let mut snapshots = Box::pin(owner.clone().watch());
    let snapshot = tokio::time::timeout(Duration::from_secs(10), snapshots.next())
        .await?
        .ok_or("missing snapshot")??;
    assert!(
        snapshot.thread_fork
            && snapshot.edit_from_here
            && snapshot.worktree_launch
            && snapshot.conversation_rollback
            && snapshot.thread_export
            && snapshot.agent_sessions
            && snapshot.native_session_handoff
            && snapshot.agent_session_migration_preflight
    );
    // A background connection only has shell metadata. The server can still
    // prepare the full text, without granting access to private agent history.
    let mut background = Workspace::default();
    let _ = background.snapshot(1, &owner, &snapshot, false);
    assert!(background.backend.can_import_session());
    assert!(background.backend.can_migrate_session());
    assert!(background.backend.can_handoff_native());
    assert!(background.backend.can_create_worktree());
    let mut legacy = snapshot.clone();
    legacy.native_session_handoff = false;
    let _ = background.snapshot(1, &owner, &legacy, false);
    assert!(!background.backend.can_handoff_native());
    legacy.agent_session_migration_preflight = false;
    let _ = background.snapshot(1, &owner, &legacy, false);
    assert!(background.backend.can_import_session());
    assert!(!background.backend.can_migrate_session());
    let _ = background.snapshot(2, &chat, &snapshot, false);
    assert!(background.backend.can_fork());
    assert!(background.backend.can_edit_from_here());
    assert!(background.backend.can_rollback());
    assert!(!background.backend.can_create_worktree());
    assert!(!background.backend.can_import_session());
    assert!(!background.backend.can_handoff_native());
    assert!(background.backend.can_migrate_session());
    assert_eq!(background.backend.workspace.projects["p"].root, root);
    let latest = ws.threads["t"].runs[1].id;
    let migration = chat.prepare_migration("t", latest).await?;
    assert_eq!(migration.environment_id, session.environment().id);
    assert_eq!(migration.messages.len(), 4);
    assert_eq!(migration.messages[0].text, "first");
    assert_eq!(migration.messages[3].text, "second");
    assert!(!serde_json::to_string(&migration)?.contains(&attachment.name));
    assert!(chat.prepare_migration("t", run).await.is_err());
    assert!(chat.scan_agent_sessions("p").await.is_err());
    // Opening a remote shell row must wait for the subscribed thread. The
    // migration chooser receives the running turn, never a previous run.
    background.workbench.thread = Some("t".into());
    let _ = background.subscribe();
    let token = background
        .watched
        .as_ref()
        .ok_or("missing subscription")?
        .token;
    let _ = background.migrate_when_loaded("t");
    assert_eq!(background.pending_migration, Some(token));
    let mut live = ws.threads["t"].as_ref().clone();
    live.begin("live".into(), "live".into(), None)?;
    let running = live.runs.last().ok_or("missing active turn")?.id;
    let task = background.detail(token, "t".into(), Ok(Box::new(live)));
    let mut events = iced_runtime::task::into_stream(task).ok_or("missing navigation")?;
    let selected = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(action) = events.next().await {
            if let iced_runtime::Action::Output(Event::Workbench(Message::Sidebar(
                sidebar::Message::Navigate(sidebar::Navigation::MigrateSession(env, id, head)),
            ))) = action
            {
                return Some((env, id, head));
            }
        }
        None
    })
    .await?;
    assert_eq!(
        selected,
        Some((session.environment().id, "t".into(), running))
    );
    assert!(background.pending_migration.is_none());
    // The shell can report a successful reclaim before the new messages arrive.
    let mut handed_off = ws.threads["t"].as_ref().clone();
    let handoff = Uuid::new_v4();
    handed_off.metadata.native_handoff_id = Some(handoff);
    let _ = background.detail(token, "t".into(), Ok(Box::new(handed_off)));
    let _ = background.snapshot(2, &chat, &snapshot, false);
    assert_eq!(
        background.backend.workspace.threads["t"]
            .metadata
            .native_handoff_id,
        Some(handoff)
    );
    let _ = background.detail(
        token,
        "t".into(),
        Ok(Box::new(ws.threads["t"].as_ref().clone())),
    );
    background.backend.workspace.threads["t"].ensure_native_writable()?;
    background.offline();
    assert_eq!(background.backend.remote_access, Default::default());
    assert!(!background.backend.can_migrate_session());
    assert!(!background.backend.can_handoff_native());
    // The sidebar only has a header. Export must still read the full saved conversation.
    let markdown = chat.export_thread_markdown("t").await?;
    assert_eq!(markdown, session.export_thread_markdown("t").await?);
    assert!(markdown.contains("first") && markdown.contains("second"));
    assert!(markdown.contains(&attachment.name));
    let rollback = ice::client::RollbackTarget {
        before_run_id: run,
        expected_last_run_id: ws.threads["t"].runs[1].id,
    };
    assert!(!owner.can_rollback("t", rollback).await?);
    assert!(owner.rollback("t", rollback).await.is_err());
    let separate = WorkspaceStrategy::worktree("HEAD".into(), Some("ice/test".into()));
    assert!(
        chat.fork_thread("t", run, Some(separate.clone()))
            .await
            .is_err()
    );
    assert!(owner.fork_thread("t", Uuid::new_v4(), None).await.is_err());
    // Restore through the same path as a Desktop edit on a remote environment.
    // A missing original must fail before the server creates a thread.
    let mut state = Backend::default();
    state.remote = Some(chat.clone());
    state.workspace = ws;
    let mut actions = thread_actions::ThreadActions::default();
    let edit = |actions: &mut thread_actions::ThreadActions| {
        let task = actions.edit_or_fork(
            &state,
            "t".into(),
            ice::client::ForkPoint::BeforeRun { run_id: run },
            thread_actions::Destination::New(WorkspaceStrategy::Root { branch: None }),
        );
        iced_runtime::task::into_stream(task).ok_or("missing edit request")
    };
    let Some(iced_runtime::Action::Output(failed)) = edit(&mut actions)?.next().await else {
        return Err("missing failure".into());
    };
    assert!(
        matches!(actions.update(failed), Some(thread_actions::Action::Failed {detail,..}) if detail.contains(&attachment.name))
    );
    assert_eq!(session.snapshot()?.threads.len(), 1);
    let original = session.attachment_file(&attachment).ok_or("missing path")?;
    fs::create_dir_all(original.parent().ok_or("missing parent")?)?;
    fs::write(&original, "content")?;
    let Some(iced_runtime::Action::Output(done)) = edit(&mut actions)?.next().await else {
        return Err("missing fork".into());
    };
    let Some(thread_actions::Action::OpenFork {
        target: edit,
        draft: Some(draft),
        ..
    }) = actions.update(done)
    else {
        return Err("expected a restored draft".into());
    };
    assert_eq!(draft.prompt, "first");
    assert_eq!(draft.files.len(), 1);
    let copy = draft.files[0].path();
    assert_ne!(copy, original);
    assert_eq!(copy.file_name(), original.file_name());
    assert_eq!(fs::read_to_string(copy)?, "content");
    let same = chat.fork_thread("t", run, None).await?;
    let target = owner.fork_thread("t", run, Some(separate)).await?;
    assert!(
        owner
            .request(
                "orchestration.dispatchCommand",
                json!({
                    "type":"thread.fork", "sourceThreadId":"t", "targetThreadId":target,
                    "sourcePoint":{"type":"run","runId":run}
                })
            )
            .await
            .is_err()
    );
    let mut projections = Box::pin(owner.clone().thread(target.clone()));
    let fork = tokio::time::timeout(Duration::from_secs(10), projections.next())
        .await?
        .ok_or("missing remote fork")??;
    assert_eq!(fork.id, target);
    assert_eq!(fork.metadata.parent_thread.as_deref(), Some("t"));
    assert_eq!(fork.metadata.inherited_runs, 1);
    assert_eq!(fork.runs.len(), 1);
    assert_eq!(fork.runs[0].id, run);
    assert!(fork.local_runs().is_empty());
    assert_eq!(fork.branch.as_deref(), Some("ice/test"));
    let checkout = fork.metadata.worktree_path.ok_or("missing worktree")?;
    assert_eq!(fs::read_to_string(checkout.join("sample"))?, "committed");
    fs::write(checkout.join("sample"), "isolated")?;
    assert_eq!(fs::read_to_string(root.join("sample"))?, "dirty");
    let saved = session.snapshot()?;
    assert_eq!(saved.threads.len(), 4);
    assert!(saved.threads[&edit].runs.is_empty());
    assert_eq!(saved.threads["t"].runs.len(), 2);
    assert_eq!(saved.threads[&same].branch.as_deref(), Some("main"));
    assert!(saved.threads[&same].metadata.worktree_path.is_none());

    // Switching outside Ice leaves both thread headers pointing at old branches.
    // The menu must target each live checkout, including on the remote host.
    git(&["switch", "-c", "new-root"])?;
    let checkout_arg = checkout.to_str().ok_or("invalid checkout path")?;
    git(&["-C", checkout_arg, "switch", "-c", "new-linked"])?;
    let mut local = Backend::default();
    local.session = Some(session.clone());
    local.workspace = saved.clone();
    state.workspace = saved;
    assert!(
        iced_runtime::task::into_stream(actions.inspect_branch(&state, "p", &target)).is_none()
    );
    state.remote = Some(owner.clone());
    let mut previous = None;
    for expected in [Some("new-linked"), None] {
        if expected.is_none() {
            git(&["-C", checkout_arg, "switch", "--detach"])?;
        }
        for backend in [&local, &state] {
            let task = actions.inspect_branch(backend, "p", &target);
            assert!(actions.branches.is_empty());
            let mut updates =
                iced_runtime::task::into_stream(task).ok_or("missing branch lookup")?;
            let mut current = Vec::new();
            while let Some(event) = updates.next().await {
                if let iced_runtime::Action::Output(message) = event {
                    current.push(message.clone());
                    actions.update(message);
                }
            }
            if let Some(late) = previous.replace(current) {
                for message in late {
                    actions.update(message);
                }
            }
            assert_eq!(actions.branches[&root], "new-root");
            assert_eq!(
                actions.branches.get(&checkout).map(String::as_str),
                expected
            );
        }
    }
    drop(projections);
    drop(snapshots);
    drop(sharing);
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn remote_terminal_observes_and_resumes_the_same_checkout()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::terminal::{EventKind, Key, Size};
    use ice_code_server::{local::Session, sharing::Sharing};
    use std::{fs, path::Path, time::Duration};
    let temp = tempfile::tempdir()?;
    let root = ice::workspace::open_directory(Path::new("project"), temp.path(), true)?;
    let checkout = ice::workspace::open_directory(Path::new("checkout"), temp.path(), true)?;
    let mut ws = ice::orchestration::Workspace::default();
    ws.add_project("p".into(), root, "Project".into(), None)?;
    ws.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ice::orchestration::ModelSelection {
            instance_id: "codex".into(),
            model: "default".into(),
        },
    )?;
    ws.thread_mut("t")?.metadata.worktree_path = Some(checkout.clone());
    fs::write(temp.path().join("workspace.json"), serde_json::to_vec(&ws)?)?;
    let session = Session::open_with_config(
        temp.path(),
        ice::config::ConfigFile::new(temp.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, temp.path())?;
    let operate = sharing.create("owner", &ice::sharing::standard_scopes())?;
    let observe = sharing.create(
        "viewer",
        &["orchestration:read".into(), "terminal:read".into()],
    )?;
    let owner = Remote::pair(operate.url(sharing.local_address())).await?;
    let viewer = Remote::pair(observe.url(sharing.local_address())).await?;
    assert!(owner.allows("terminal:operate"));
    assert!(viewer.allows("terminal:read") && !viewer.allows("terminal:operate"));
    let key = Key {
        thread_id: "t".into(),
        terminal_id: "term-1".into(),
    };
    let size = Size::default();
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut terminal = owner
            .attach_terminal(&key, &checkout, size, false, false)
            .await?;
        let EventKind::Restarted(first) = terminal.next_event().await?.kind else {
            return Err(std::io::Error::other("no initial snapshot"));
        };
        assert_eq!(first.cwd.canonicalize()?, checkout.canonicalize()?);
        let mut reader = viewer
            .attach_terminal(&key, &checkout, size, false, false)
            .await?;
        assert!(matches!(
            reader.next_event().await?.kind,
            EventKind::Restarted(_)
        ));
        assert!(reader.write(b"echo forbidden\r", false).await.is_err());
        assert!(viewer.close_terminal(&key).await.is_err());
        assert!(
            viewer
                .request(
                    "review.getBranchCommits",
                    serde_json::json!({"cwd":checkout})
                )
                .await
                .is_err()
        );
        let size = Size { cols: 91, rows: 29 };
        terminal.resize(size).await?;
        terminal.write(b"echo ice_resume_test\r", false).await?;
        let mut output = String::new();
        while !output.contains("ice_resume_test") {
            if let EventKind::Output(text) = reader.next_event().await?.kind {
                output.push_str(&text)
            }
        }
        drop(terminal);
        let mut resumed = owner
            .attach_terminal(&key, &checkout, size, false, true)
            .await?;
        let EventKind::Restarted(snapshot) = resumed.next_event().await?.kind else {
            return Err(std::io::Error::other("no reconnect snapshot"));
        };
        assert_eq!(snapshot.pid, first.pid);
        assert!(snapshot.history.contains("ice_resume_test"));
        assert_eq!(snapshot.size, size);
        owner.close_terminal(&key).await?;
        let mut closed = owner
            .attach_terminal(&key, &checkout, size, false, true)
            .await?;
        assert!(matches!(closed.next_event().await?.kind, EventKind::Closed));
        Ok::<_, std::io::Error>(())
    })
    .await??;
    drop(sharing);
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn remote_sandbox_image_and_files_use_the_thread_checkout()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::workbench::right_panel::{self, Surface, SurfaceMessage};
    use ice::orchestration::{ModelSelection, RunStatus};
    use ice_code_server::{local::Session, sharing::Sharing};
    use ice_desktop_panels::files;
    use iced::futures::StreamExt;
    use std::{fs, path::Path};

    let temp = tempfile::tempdir()?;
    let root = ice::workspace::open_directory(Path::new("project"), temp.path(), true)?;
    let checkout = ice::workspace::open_directory(Path::new("checkout"), temp.path(), true)?;
    image::RgbImage::new(7, 5).save(checkout.join("pelican.png"))?;
    fs::write(checkout.join("pelican.blend"), b"BLENDER")?;
    fs::write(checkout.join("example.txt"), "from checkout")?;
    let mut ws = ice::orchestration::Workspace::default();
    ws.add_project("p".into(), root, "Project".into(), None)?;
    ws.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "freehand".into(),
            model: "default".into(),
        },
    )?;
    let thread = ws.thread_mut("t")?;
    thread.metadata.worktree_path = Some(checkout.clone());
    thread.begin("m".into(), "image".into(), None)?;
    let run = &mut thread.runs[0];
    run.diff = Some(
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-first\n+second\n"
            .into(),
    );
    run.update_reply("r".into(), "![小鹈鹕](sandbox:/mnt/data/pelican.png)\n\n[下载高清原图](sandbox:/mnt/data/pelican.png) · [下载模型](sandbox:/mnt/data/pelican.blend)", true);
    run.finish(RunStatus::Completed, None);
    fs::write(temp.path().join("workspace.json"), serde_json::to_vec(&ws)?)?;
    let session = Session::open_with_config(
        temp.path(),
        ice::config::ConfigFile::new(temp.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, temp.path())?;
    let owner = sharing.create("WSL", &ice::sharing::standard_scopes())?;
    let managed = Remote::pair(owner.url(sharing.local_address())).await?;
    let windows = tempfile::tempdir()?;
    let host = Session::open_with_config(
        windows.path(),
        ice::config::ConfigFile::new(windows.path().join("config.toml")),
    )?;
    let gateway = Sharing::start(&host, windows.path())?;
    let destination = ice_code_server::sharing::Destination::with_expiring_sessions(
        session.environment().clone(),
        1,
        move |scopes| {
            let remote = managed.clone();
            async move { remote.delegated_session_with_expiry(scopes).await }
        },
    );
    gateway.set_destinations([destination]);
    let pair = gateway.create_with_lifetime(
        "Ubuntu only",
        &["orchestration:read".into(), "filesystem:read".into()],
        false,
        &[session.environment().id],
        ice::sharing::SessionLifetime::SevenDays,
    )?;
    let link = pair.url(gateway.local_address());
    let remote = Remote::pair(link.clone()).await?;
    assert!(Remote::pair(link).await.is_err());
    let mut threads = Box::pin(remote.clone().thread("t".into()));
    let thread = threads.next().await.ok_or("missing remote thread")??;
    assert_eq!(thread.metadata.worktree_path.as_ref(), Some(&checkout));
    assert_eq!(thread.runs[0].remote_diff_turn_count, Some(1));
    let turn = remote
        .request(
            "orchestration.getTurnDiff",
            serde_json::json!({
                "threadId":"t", "fromTurnCount":0,"toTurnCount":1
            }),
        )
        .await?;
    assert_eq!(turn["iceRunId"], thread.runs[0].id.to_string());
    assert!(
        turn["diff"]
            .as_str()
            .is_some_and(|diff| diff.contains("+second"))
    );
    ws.threads.insert("t".into(), thread.into());
    let mut env = Workspace::default();
    env.backend.remote = Some(remote.clone());
    env.backend.remote_environment = Some(session.environment().clone());
    env.backend.workspace = ws;
    let mut settings = Settings::load_for_test(temp.path());
    let sync = env.workbench.sync(&env.backend);
    let available = env.workbench.right_panel_availability(&env.backend);
    assert!(
        available.git && !available.pull_request && !available.side_chat && !available.terminal
    );
    let Action::Task(toggle) = env.update(
        Message::RightPanel(right_panel::Message::Toggle),
        &mut settings,
    ) else {
        return Err("panel toggle did not start a task".into());
    };
    assert_eq!(env.workbench.right_panel.active(), Some(&Surface::Files));
    let mut actions =
        iced_runtime::task::into_stream(Task::batch([sync, toggle])).ok_or("missing task")?;
    let mut listed = false;
    while let Some(action) = actions.next().await {
        if let iced_runtime::Action::Output(message) = action {
            if let Message::RightPanel(right_panel::Message::Surface(_, event)) = &message
                && let SurfaceMessage::Files(files::Message::DirectoryLoaded(_, _, files)) =
                    event.as_ref()
            {
                listed = files
                    .as_ref()
                    .map_err(Clone::clone)?
                    .iter()
                    .any(|file| file.path.ends_with("pelican.png"));
            }
            let _ = env.update(message, &mut settings);
        }
    }
    assert!(listed);
    assert!(matches!(
        env.workbench
            .transcript
            .images
            .get("sandbox:/mnt/data/pelican.png"),
        Some(transcript::media::ImageState::Ready(_))
    ));
    use crate::app::workbench::gallery;
    let selection = gallery::Selection {
        items: std::sync::Arc::from([gallery::Item {
            name: "小鹈鹕".into(),
            source: gallery::Source::Markdown("sandbox:/mnt/data/pelican.png".into()),
        }]),
        index: 0,
    };
    let _ = env.update(
        Message::Transcript(transcript::Message::Inspect(selection)),
        &mut settings,
    );
    assert!(env.workbench.gallery_open());
    let _ = env.update(Message::Gallery(gallery::Event::Close), &mut settings);
    let link = format!("{}#L1C5", checkout.join("example.txt").display());
    let Action::Task(open) = env.update(
        Message::Transcript(transcript::Message::OpenLink(link)),
        &mut settings,
    ) else {
        return Err("file link did not open a preview".into());
    };
    assert_eq!(
        env.workbench.right_panel.active(),
        Some(&Surface::File("example.txt".into()))
    );
    let mut actions = iced_runtime::task::into_stream(open).ok_or("missing preview task")?;
    let mut previewed = false;
    while let Some(action) = actions.next().await {
        if let iced_runtime::Action::Output(message) = action {
            if let Message::RightPanel(right_panel::Message::Surface(_, event)) = &message
                && let SurfaceMessage::Files(files::Message::PreviewLoaded(_, result)) =
                    event.as_ref()
            {
                result.as_ref().map_err(Clone::clone)?;
                previewed = true;
            }
            let _ = env.update(message, &mut settings);
        }
    }
    assert!(previewed);
    let preview = remote
        .request(
            "workspace.previewFile",
            serde_json::json!({"projectId":"p","threadId":"t","path":"example.txt"}),
        )
        .await?;
    assert_eq!(preview["text"], "from checkout");
    assert!(preview.get("revision").is_none());
    let edit = gateway.create_for(
        "Editor",
        &[
            "orchestration:read".into(),
            "filesystem:read".into(),
            "filesystem:write".into(),
        ],
        false,
        &[session.environment().id],
    )?;
    let writer = Remote::pair(edit.url(gateway.local_address())).await?;
    let path = serde_json::json!({"projectId":"p","threadId":"t","path":"example.txt"});
    let editable = writer
        .request("workspace.previewFile", path.clone())
        .await?;
    let original = editable["revision"]
        .as_str()
        .ok_or("expected editable preview")?;
    let mut save = path.clone();
    save["expectedRevision"] = original.into();
    save["text"] = "edited in WSL".into();
    assert!(
        remote
            .request("workspace.saveFile", save.clone())
            .await
            .is_err()
    );
    let saved = writer.request("workspace.saveFile", save.clone()).await?;
    assert_ne!(saved["revision"], original);
    assert!(writer.request("workspace.saveFile", save).await.is_err());
    assert_eq!(
        fs::read_to_string(checkout.join("example.txt"))?,
        "edited in WSL"
    );
    assert_eq!(
        remote.workspace_download("t", "pelican.blend").await?,
        b"BLENDER"
    );
    assert!(
        remote
            .workspace_download("t", "../workspace.json")
            .await
            .is_err()
    );
    assert!(
        remote
            .request(
                "workspace.previewFile",
                serde_json::json!({"projectId":"p","threadId":"t","path":"../workspace.json"})
            )
            .await
            .is_err()
    );
    drop(threads);
    gateway.revoke(Some(&pair.id))?;
    assert!(remote.workspace_image("t", "pelican.png").await.is_err());
    drop(gateway);
    host.shutdown().await;
    drop(sharing);
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn usage_button_loads_the_remote_cache_then_scans_with_diagnostics_permission()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::ModelSelection;
    use ice_code_server::{local::Session, sharing::Sharing};
    use ice_desktop_usage::{Connection, Message as UsageMessage, Metric, Source, Usage};
    use ice_ui::{style::Appearance, test_interface::Interface};
    use iced::Size;
    use iced::futures::StreamExt;
    use std::fs;

    fn setup(home: &std::path::Path, input: u64) -> Result<Session, Box<dyn std::error::Error>> {
        let mut workspace = ice::orchestration::Workspace::default();
        workspace.add_project("p".into(), home.to_owned(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Test".into(),
            ModelSelection {
                instance_id: "pi".into(),
                model: "test".into(),
            },
        )?;
        workspace.thread_mut("t")?.native_id = Some("pi-session".into());
        fs::write(home.join("workspace.json"), serde_json::to_vec(&workspace)?)?;
        fs::write(
            home.join("usage-model-prices.json"),
            r#"{"test":{"input_cost_per_token":0.001,"output_cost_per_token":0.002}}"#,
        )?;
        let sessions = home
            .join("providers/pi")
            .join(Uuid::new_v5(&Uuid::NAMESPACE_OID, b"pi").to_string());
        fs::create_dir_all(&sessions)?;
        let entry = serde_json::json!({
            "type":"message", "id":"reply", "timestamp":ice::orchestration::timestamp(),
            "message":{"role":"assistant","provider":"test","model":"test","usage":{"input":input,"output":3}}
        });
        fs::write(
            sessions.join("session.jsonl"),
            format!("{{\"type\":\"session\",\"id\":\"pi-session\"}}\n{entry}\n"),
        )?;
        Ok(Session::open_with_config(
            home,
            ice::config::ConfigFile::new(home.join("config.toml")),
        )?)
    }

    let mut ui = Interface::new(Size::new(1400.0, 980.0)).await?;
    let windows = tempfile::tempdir()?;
    let local = setup(windows.path(), 5)?;
    let mut backend = Backend::default();
    backend.session = Some(local.clone());
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let session = setup(home, 9)?;
    let sharing = Sharing::start(&session, home)?;
    let mut settings = Settings::load_for_test(home);
    for permitted in [false, true] {
        let scope = if permitted {
            "diagnostics:read"
        } else {
            "orchestration:read"
        };
        let link = sharing.create("Usage", &[scope.to_owned()])?;
        let remote = Remote::pair(link.url(sharing.local_address())).await?;
        let mut env = Workspace::default();
        env.backend.remote = Some(remote);
        env.backend.remote_environment = Some(session.environment().clone());
        let _ = env.workbench.sync(&env.backend);
        assert!(matches!(
            env.update(Message::Sidebar(sidebar::Message::Usage), &mut settings),
            Action::OpenUsage
        ));
        let mut usage = Usage::default();
        let _ = usage.update(UsageMessage::Metric(Metric::Tokens));
        let id = session.environment().id;
        let source = Source::new(
            "WSL · Ubuntu".into(),
            Connection::Remote(env.backend.remote.clone().ok_or("missing remote")?),
            false,
            None,
        );
        let windows = Source::new("Windows".into(), Connection::Local, false, None);
        let sources = [(local.environment().id, windows), (id, source)].into();
        let open = backend.usage_task(usage.show(sources, None));
        assert!(usage.is_open());
        let mut tasks = vec![open];
        let mut phases = Vec::new();
        while let Some(task) = tasks.pop() {
            let Some(mut actions) = iced_runtime::task::into_stream(task) else {
                continue;
            };
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    if let UsageMessage::RemoteSummary {
                        id: source,
                        cached,
                        result,
                        ..
                    } = &message
                    {
                        assert_eq!(*source, id);
                        phases.push(*cached);
                        if permitted {
                            let summary = result.as_ref().map_err(Clone::clone)?;
                            if !cached {
                                assert_eq!(summary.buckets.len(), 1);
                                assert_eq!(summary.buckets[0].totals.processed(), 12);
                            }
                        } else {
                            assert!(
                                result
                                    .as_ref()
                                    .is_err_and(|error| error.contains("diagnostics:read"))
                            );
                        }
                    }
                    tasks.push(backend.usage_task(usage.update(message)));
                }
            }
        }
        assert_eq!(phases, [true, false]);
        usage.advance_motion(1.0);
        let overlay = usage.overlay(ui.viewport, 1.0, Appearance::Light.colors());
        let (labels, _) = ui.prepare(overlay, None);
        assert!(labels.at("Windows").is_some());
        assert!(labels.at("WSL · Ubuntu").is_some());
        assert!(labels.at("8").is_some());
        if permitted {
            assert!(labels.at("12").is_some());
            assert!(labels.at("20").is_some());
            let filter = usage.update(UsageMessage::Environment(Some(local.environment().id)));
            let mut actions = iced_runtime::task::into_stream(backend.usage_task(filter))
                .ok_or("missing WSL calculation")?;
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    assert!(
                        matches!(message, UsageMessage::Calculated(..)),
                        "reused WSL history"
                    );
                    let _ = usage.update(message);
                }
            }
            let overlay = usage.overlay(ui.viewport, 1.0, Appearance::Light.colors());
            let (labels, _) = ui.prepare(overlay, None);
            assert!(labels.at("WSL · Ubuntu").is_some());
            assert!(labels.at("12").is_some());
            assert!(labels.at("Windows").is_none());
            assert!(labels.at("20").is_none());
        } else {
            assert!(
                labels
                    .text
                    .iter()
                    .any(|(text, _)| text.contains("diagnostics:read"))
            );
            assert!(labels.at("20").is_none());
        }
    }
    drop(sharing);
    session.shutdown().await;
    local.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn manual_remote_survives_restart_until_disconnect_or_revocation()
-> Result<(), Box<dyn std::error::Error>> {
    use ice_code_server::{local::Session, sharing::Sharing};
    use ice_desktop_settings::{Action, Message, providers::Message as Provider};
    use iced::futures::StreamExt;

    async fn next(task: Task<Message>) -> Result<Message, Box<dyn std::error::Error>> {
        let mut stream = iced_runtime::task::into_stream(task).ok_or("missing connection task")?;
        let event = tokio::time::timeout(std::time::Duration::from_secs(15), stream.next()).await?;
        let Some(iced_runtime::Action::Output(message)) = event else {
            return Err("expected connection message".into());
        };
        Ok(message)
    }

    let host = tempfile::tempdir()?;
    let client = tempfile::tempdir()?;
    let session = Session::open_with_config(
        host.path(),
        ice::config::ConfigFile::new(host.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, host.path())?;
    let local = Uuid::new_v4();
    let load = || Settings::load_for_test(client.path());
    let mut settings = load();
    let restored = next(settings.restore_connections(client.path(), local)).await?;
    let _ = settings.update(restored);
    assert!(settings.connections().is_empty());

    for revoke in [false, true] {
        let link = sharing.create("Desktop", &["orchestration:read".to_owned()])?;
        let remote = Remote::pair(link.url(sharing.local_address())).await?;
        let mut wrong_host = Box::pin(remote.clone().watch_environment(Some(local)));
        let mismatch = wrong_host.next().await.ok_or("missing identity check")?;
        assert_eq!(
            mismatch.expect_err("wrong environment").kind(),
            std::io::ErrorKind::PermissionDenied
        );
        let Action::Task(task) = settings.update(Message::Provider(Provider::Paired(Ok(remote))))
        else {
            return Err("pairing did not start a subscription".into());
        };
        let _ = settings.update(next(task).await?);
        assert!(settings.active_connection().is_some());
        assert_eq!(settings.take_error(), None);
        drop(settings);
        if revoke {
            sharing.revoke(Some(&link.id))?;
        }

        settings = load();
        let restored = next(settings.restore_connections(client.path(), local)).await?;
        let Action::Task(task) = settings.update(restored) else {
            return Err("restart did not restore the saved session".into());
        };
        let task = if revoke {
            task
        } else {
            // Simulate no route at startup, then bring the network back before retry.
            drop(task);
            let id = *settings
                .connections()
                .keys()
                .next()
                .ok_or("missing retry target")?;
            let failed = Provider::RemoteSnapshot(id, Err(std::io::Error::other("offline").into()));
            let Action::Task(_delay) = settings.update(Message::Provider(failed)) else {
                return Err("offline environment was not scheduled for retry".into());
            };
            let Action::Task(retry) = settings.update(Message::Provider(Provider::Reconnect(id)))
            else {
                return Err("offline environment lost its pairing".into());
            };
            retry
        };
        let _ = settings.update(next(task).await?);
        assert!(settings.active_connection().is_none(), "restore took focus");
        if revoke {
            assert!(settings.take_error().is_some());
        } else {
            let (&id, connection) = settings
                .connections()
                .first_key_value()
                .ok_or("missing remote")?;
            assert!(connection.online);
            assert_eq!(
                connection.snapshot.as_ref().and_then(|s| s.environment_id),
                Some(session.environment().id)
            );
            assert!(connection.remote.allows("orchestration:read"));
            assert!(!connection.remote.allows("orchestration:operate"));
            let _ = settings.update(Message::Provider(Provider::Disconnect(id)));
        }
        assert!(settings.connections().is_empty());
        settings = load();
        let restored = next(settings.restore_connections(client.path(), local)).await?;
        let _ = settings.update(restored);
        assert!(settings.connections().is_empty());
    }
    drop(sharing);
    session.shutdown().await;
    Ok(())
}
