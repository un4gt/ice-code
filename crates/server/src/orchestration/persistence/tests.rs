use std::{fs, io, sync::Arc};

use ice::orchestration::{ModelSelection, Run, RunStatus, Workspace};

use super::{WorkspaceDb, load};

#[test]
fn usage_survives_restart_and_tracks_edits_without_loading_transcripts() -> io::Result<()> {
    use ice::orchestration::TokenUsage;

    let home = tempfile::tempdir()?;
    let (mut db, _) = WorkspaceDb::open(home.path())?;
    let mut workspace = fixture()?;
    let first = &mut workspace.thread_mut("a")?.runs[0];
    first.model.instance_id = "previous-provider".into();
    first.provider_turn_id = Some("turn".into());
    first.prompt = "private prompt".repeat(1000);
    first.token_usage = Some(TokenUsage {
        input_tokens: 42,
        ..Default::default()
    });
    db.save(&workspace)?;
    let old = load(&db.connection)?;
    let usage = old.threads.usage_runs("a")?;
    assert_eq!(usage[0].model.instance_id, "previous-provider");
    assert_eq!(
        usage[0].token_usage.map(|sample| sample.input_tokens),
        Some(42)
    );
    assert_eq!(old.threads.cached_history_stats(), (0, 0));
    let data: Vec<u8> = db
        .connection
        .query_row(
            "SELECT data FROM thread_usage WHERE thread_id='a'",
            [],
            |row| row.get(0),
        )
        .map_err(io::Error::other)?;
    assert!(!String::from_utf8_lossy(&data).contains("private prompt"));
    drop(db);

    let (mut db, mut live) = WorkspaceDb::open(home.path())?;
    let before = live.clone();
    assert_eq!(
        live.threads.usage_runs("a")?[0].model.instance_id,
        "previous-provider"
    );
    assert_eq!(live.threads.cached_history_stats(), (0, 0));
    live.thread_mut("a")?.runs[0].model.instance_id = "new-provider".into();
    db.save_live(&mut live)?;
    assert_eq!(
        live.threads.usage_runs("a")?[0].model.instance_id,
        "new-provider"
    );
    assert_eq!(
        before.threads.usage_runs("a")?[0].model.instance_id,
        "previous-provider"
    );
    live.threads.remove("a");
    db.save_live(&mut live)?;
    let count: i64 = db
        .connection
        .query_row(
            "SELECT count(*) FROM thread_usage WHERE thread_id='a'",
            [],
            |row| row.get(0),
        )
        .map_err(io::Error::other)?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
fn cold_history_survives_eviction_changes_and_older_snapshots() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (mut db, _) = WorkspaceDb::open(home.path())?;
    db.save(&fixture()?)?;
    drop(db);
    let (mut db, mut live) = WorkspaceDb::open(home.path())?;
    let summary = live
        .threads
        .summary("a")
        .ok_or_else(|| io::Error::other("missing summary"))?;
    assert_eq!(summary.runs.len(), 1);
    assert!(live.threads.search_messages("one")?.contains_key("a"));
    let old = live.clone();
    let first = live.threads["a"].clone();
    let weak = Arc::downgrade(&first);
    assert_eq!(first.runs.len(), 2);
    drop(first);
    live.threads.trim(0, None);
    assert!(weak.upgrade().is_none());
    live.thread_mut("a")?.title = "changed".into();
    db.save_live(&mut live)?;
    live.threads.trim(0, None);
    assert_eq!(live.threads["a"].runs[0].prompt, "one");
    live.thread_mut("a")?.runs.truncate(1);
    db.save_live(&mut live)?;
    assert_eq!(old.threads["a"].title, "First");
    assert_eq!(old.threads["a"].runs[1].prompt, "two");
    let restored = load(&db.connection)?;
    assert_eq!(restored.threads["a"].runs.len(), 1);
    assert_eq!(restored.threads["b"].runs.len(), 2);
    Ok(())
}

#[test]
fn a_failed_cold_read_must_not_replace_or_truncate_history() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (mut db, _) = WorkspaceDb::open(home.path())?;
    db.save(&fixture()?)?;
    let mut workspace = load(&db.connection)?;
    db.connection
        .execute(
            "UPDATE runs SET payload='{' WHERE thread_id='a' AND ordinal=0",
            [],
        )
        .map_err(io::Error::other)?;
    assert!(workspace.thread_mut("a").is_err());
    assert!(serde_json::to_string(&workspace).is_err());
    let count: i64 = db
        .connection
        .query_row("SELECT count(*) FROM runs WHERE thread_id='a'", [], |row| {
            row.get(0)
        })
        .map_err(io::Error::other)?;
    assert_eq!(count, 2);
    Ok(())
}

fn fixture() -> io::Result<Workspace> {
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), "repo".into(), "Project".into(), None)?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "test".into(),
    };
    workspace.open_thread("a".into(), "p".into(), "First".into(), model.clone())?;
    let thread = workspace.thread_mut("a")?;
    for text in ["one", "two"] {
        let mut run = Run::new(
            model.clone(),
            Default::default(),
            text.into(),
            text.into(),
            vec![],
        );
        run.finish(RunStatus::Completed, None);
        thread.runs.push(run);
    }
    let mut fork = thread.clone();
    fork.id = "b".to_owned();
    fork.metadata.inherited_runs = fork.runs.len();
    workspace.threads.insert(fork.id.clone(), Arc::new(fork));
    workspace.sequence = 17;
    workspace.settings_revision = 5;
    Ok(workspace)
}

#[test]
fn imports_once_and_round_trips_forks_truncation_and_deletion() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let legacy = home.path().join("workspace.json");
    let original = serde_json::to_vec(&fixture()?)?;
    fs::write(&legacy, &original)?;

    let (db, workspace) = WorkspaceDb::open(home.path())?;
    assert_eq!(serde_json::to_vec(&workspace)?, original);
    drop(db);
    let (mut db, mut workspace) = WorkspaceDb::open(home.path())?;
    assert_eq!(serde_json::to_vec(&workspace)?, original);
    workspace.thread_mut("a")?.runs.truncate(1);
    workspace.thread_mut("b")?.runs.swap(0, 1);
    workspace.sequence += 1;
    db.save(&workspace)?;
    drop(db);

    let (mut db, restored) = WorkspaceDb::open(home.path())?;
    assert_eq!(
        serde_json::to_vec(&restored)?,
        serde_json::to_vec(&workspace)?
    );
    workspace.threads.clear();
    workspace.projects.clear();
    workspace.sequence += 1;
    db.save(&workspace)?;
    drop(db);
    let (_, restored) = WorkspaceDb::open(home.path())?;
    assert_eq!(
        serde_json::to_vec(&restored)?,
        serde_json::to_vec(&workspace)?
    );
    assert_eq!(fs::read(legacy)?, original);
    Ok(())
}

#[test]
fn failed_import_can_retry_and_a_broken_database_never_falls_back_to_json() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let legacy = home.path().join("workspace.json");
    fs::write(&legacy, b"{")?;
    assert!(WorkspaceDb::open(home.path()).is_err());
    assert_eq!(fs::read(&legacy)?, b"{");
    fs::write(&legacy, serde_json::to_vec(&fixture()?)?)?;
    let (db, workspace) = WorkspaceDb::open(home.path())?;
    assert_eq!(workspace.sequence, 17);
    db.connection
        .execute("DELETE FROM state WHERE key = 'metadata'", [])
        .map_err(io::Error::other)?;
    drop(db);
    assert!(WorkspaceDb::open(home.path()).is_err());
    Ok(())
}

#[test]
fn failed_commit_rolls_back_all_rows_and_keeps_the_previous_baseline() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (mut db, _) = WorkspaceDb::open(home.path())?;
    let mut live = fixture()?;
    db.save(&live)?;
    let before = serde_json::to_vec(&live)?;

    // Provider events mutate the live workspace before the next command clones it.
    live.thread_mut("a")?.runs[1].update_reply("answer".into(), "streamed", false);
    let mut draft = live.clone();
    draft.thread_mut("a")?.title = "Updated".into();
    draft.sequence += 1;
    db.connection
        .execute_batch(
            "CREATE TEMP TRIGGER fail_run BEFORE UPDATE ON runs
             BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
        )
        .map_err(io::Error::other)?;
    assert!(db.save(&draft).is_err());
    assert_eq!(serde_json::to_vec(&load(&db.connection)?)?, before);

    db.connection
        .execute_batch("DROP TRIGGER fail_run")
        .map_err(io::Error::other)?;
    db.save(&draft)?;
    drop(db);
    let (_, restored) = WorkspaceDb::open(home.path())?;
    assert_eq!(serde_json::to_vec(&restored)?, serde_json::to_vec(&draft)?);
    Ok(())
}

#[test]
fn small_edits_do_not_rewrite_history() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (mut db, _) = WorkspaceDb::open(home.path())?;
    let mut workspace = fixture()?;
    workspace.thread_mut("a")?.runs[0].prompt = "x".repeat(1024 * 1024);
    workspace.thread_mut("b")?.runs[1].prompt = "y".repeat(1024 * 1024);
    db.save(&workspace)?;

    let changes = db.connection.total_changes();
    workspace.thread_mut("a")?.title = "Renamed".into();
    workspace.sequence += 1;
    db.save(&workspace)?;
    assert_eq!(
        db.connection.total_changes() - changes,
        2,
        "sequence and thread only"
    );

    let changes = db.connection.total_changes();
    workspace.thread_mut("a")?.runs[1].error = Some("changed".into());
    workspace.sequence += 1;
    db.save(&workspace)?;
    assert_eq!(
        db.connection.total_changes() - changes,
        2,
        "sequence and one run only"
    );
    let changes = db.connection.total_changes();
    db.save(&workspace)?;
    assert_eq!(db.connection.total_changes(), changes);
    Ok(())
}
