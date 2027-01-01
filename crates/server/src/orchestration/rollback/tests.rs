use super::*;
use ice::orchestration::{ModelSelection, QueuedRun, RunStatus};
use std::{fs, path::Path, time::Duration};

fn seed(service: &Orchestration, root: &Path) -> io::Result<RollbackTarget> {
    let (target, _) = service.edit(|workspace| {
        workspace.add_project("p".into(), root.into(), "Test".into(), None)?;
        let model = ModelSelection {
            instance_id: CODEX_INSTANCE.into(),
            model: "test".into(),
        };
        for id in ["t", "other"] {
            workspace.open_thread(id.into(), "p".into(), id.into(), model.clone())?;
        }
        let thread = workspace.thread_mut("t")?;
        thread.native_id = Some("native".into());
        for id in ["one", "two"] {
            thread.begin(id.into(), id.into(), None)?;
            let run = thread
                .runs
                .last_mut()
                .ok_or_else(|| io::Error::other("missing run"))?;
            run.provider_thread_id = thread.native_id.clone();
            run.provider_turn_id = Some(id.into());
            run.finish(RunStatus::Completed, None);
        }
        Ok(RollbackTarget {
            before_run_id: thread.runs[0].id,
            expected_last_run_id: thread.runs[1].id,
        })
    })?;
    Ok(target)
}

#[tokio::test]
async fn rollback_requires_the_confirmed_native_suffix_and_reserves_only_its_thread()
-> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let service = Orchestration::open(temp.path())?;
    let target = seed(&service, temp.path())?;
    let mut workspace = service.read(Clone::clone)?;
    assert_eq!(plan(&workspace, "t", target)?.turns, ["one", "two"]);
    let thread = workspace.thread_mut("t")?;
    thread.metadata.inherited_runs = 1;
    assert!(plan(&workspace, "t", target).is_err());
    let thread = workspace.thread_mut("t")?;
    thread.metadata.inherited_runs = 0;
    thread.queued.push(QueuedRun {
        hold: None,
        run: thread.runs[1].clone(),
        fresh_context: false,
    });
    assert!(plan(&workspace, "t", target).is_err());
    let thread = workspace.thread_mut("t")?;
    thread.queued.clear();
    thread.runs[1].provider_thread_id = Some("different".into());
    assert!(plan(&workspace, "t", target).is_err());

    service.lock()?.native_operations.insert("t".into());
    let append = |ws: &mut Workspace| ws.thread_mut("t")?.begin("new".into(), "new".into(), None);
    assert!(service.edit(append).is_err());
    service.edit(|ws| {
        ws.thread_mut("other")?.title = "still editable".into();
        Ok(())
    })?;
    service.lock()?.native_operations.remove("t");
    service.edit(append)?;
    assert!(service.rollback("t", target).await.is_err());
    assert_eq!(service.read(|ws| ws.threads["t"].runs.len())?, 3);
    service.shutdown().await;
    Ok(())
}

fn fixture(root: &Path, mode: &str) -> io::Result<Arc<Orchestration>> {
    fs::write(root.join("mode"), mode)?;
    fs::write(root.join("history"), "one two")?;
    let command = root.join(if cfg!(windows) {
        "fixture.cmd"
    } else {
        "fixture"
    });
    fs::write(root.join("fixture.py"), include_str!("fixture.py"))?;
    #[cfg(windows)]
    fs::write(
        &command,
        "@echo off\r\npython -I -u \"%~dp0fixture.py\"\r\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &command,
            "#!/bin/sh\nexec python3 -I -u \"$(dirname \"$0\")/fixture.py\"\n",
        )?;
        fs::set_permissions(&command, fs::Permissions::from_mode(0o700))?;
    }
    fs::write(
        root.join("config.toml"),
        format!(
            "[providers.codex]\ndriver = \"codex\"\nbinary_path = {}\n",
            serde_json::to_string(&command)?
        ),
    )?;
    let service = Orchestration::open(root)?;
    assert_eq!(service.codex_executable(), command.as_os_str());
    Ok(service)
}

#[tokio::test]
async fn rollback_resolves_lost_replies_and_rejected_requests_from_durable_history()
-> io::Result<()> {
    for mode in ["lost", "rejected", "conflict"] {
        let dir = tempfile::tempdir()?;
        let service = fixture(dir.path(), mode)?;
        let target = seed(&service, dir.path())?;
        let result = service.rollback("t", target).await;
        assert_eq!(result.is_ok(), mode == "lost", "{mode}: {result:?}");
        assert_eq!(fs::read_to_string(dir.path().join("calls"))?, "revert\n");
        service.read(|workspace| {
            let thread = &workspace.threads["t"];
            assert_eq!(thread.runs.len(), if mode == "lost" { 0 } else { 2 });
            assert_eq!(thread.ensure_native_writable().is_err(), mode == "conflict");
            assert_eq!(thread.native_id.as_deref(), Some("native"));
        })?;
        service.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn stale_retained_history_or_failed_intent_never_reaches_codex_revert() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let service = fixture(root, "apply")?;
    let mut target = seed(&service, root)?;
    target.before_run_id = target.expected_last_run_id;
    fs::write(root.join("history"), "different two")?;
    assert!(service.rollback("t", target).await.is_err());
    fs::write(root.join("history"), "one two")?;
    let db =
        rusqlite::Connection::open(root.join("workspace.sqlite3")).map_err(io::Error::other)?;
    db.execute_batch(
        "CREATE TRIGGER fail_intent BEFORE UPDATE ON threads WHEN OLD.id = 't'
        BEGIN SELECT RAISE(ABORT, 'simulated intent failure'); END;",
    )
    .map_err(io::Error::other)?;
    assert!(service.rollback("t", target).await.is_err());
    assert!(!root.join("calls").exists());
    let thread = service.read(|ws| ws.threads["t"].clone())?;
    thread.ensure_native_writable()?;
    assert_eq!(thread.runs.len(), 2);
    assert!(service.lock()?.native_operations.is_empty());
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn failed_sqlite_commit_survives_restart_and_only_blocks_the_affected_thread()
-> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let service = fixture(root, "apply")?;
    let mut target = seed(&service, root)?;
    target.before_run_id = target.expected_last_run_id;
    let db =
        rusqlite::Connection::open(root.join("workspace.sqlite3")).map_err(io::Error::other)?;
    db.execute_batch(
        "CREATE TRIGGER fail_revert BEFORE DELETE ON runs WHEN OLD.thread_id = 't'
        BEGIN SELECT RAISE(ABORT, 'simulated commit failure'); END;",
    )
    .map_err(io::Error::other)?;
    assert!(service.rollback("t", target).await.is_err());
    assert_eq!(fs::read_to_string(root.join("history"))?, "one");
    db.execute_batch("DROP TRIGGER fail_revert")
        .map_err(io::Error::other)?;
    assert!(
        service
            .edit(|ws| {
                ws.thread_mut("t")?.title = "blocked".into();
                Ok(())
            })
            .is_err()
    );
    service.edit(|ws| {
        ws.thread_mut("other")?.title = "unrelated edit".into();
        Ok(())
    })?;
    let thread = service.read(|ws| ws.threads["t"].clone())?;
    assert_eq!(thread.runs.len(), 2);
    assert!(thread.ensure_native_writable().is_err());
    assert!(!thread.can_edit_history());
    service.shutdown().await;
    drop(service);

    let service = Orchestration::open(root)?;
    let mut changes = service.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !service.lock()?.pending_rollbacks.is_empty() {
            changes.changed().await.map_err(io::Error::other)?;
        }
        Ok::<_, io::Error>(())
    })
    .await
    .map_err(io::Error::other)??;
    service.shutdown().await;
    drop(service);

    let service = Orchestration::open(root)?;
    let workspace = service.read(Clone::clone)?;
    let thread = &workspace.threads["t"];
    thread.ensure_native_writable()?;
    assert_eq!(thread.runs.len(), 1);
    assert_eq!(thread.runs[0].prompt, "one");
    assert_eq!(workspace.threads["other"].title, "unrelated edit");
    let copies: Vec<_> = workspace
        .threads
        .values()
        .filter(|thread| thread.metadata.parent_thread.as_deref() == Some("t"))
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].runs.len(), 2);
    assert!(copies[0].native_id.is_none());
    assert!(copies[0].metadata.native_rollback.is_none());
    assert_eq!(fs::read_to_string(root.join("calls"))?, "revert\n");
    service.shutdown().await;
    Ok(())
}
