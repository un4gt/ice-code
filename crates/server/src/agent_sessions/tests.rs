use super::*;
use ice::client::MigrationProbe;
use ice::orchestration::{ProviderModel, RunStatus};

fn environment(dir: &Path) -> io::Result<Session> {
    let service = Orchestration::open(dir)?;
    let root = ice::workspace::open_directory(dir, dir, false)?;
    service.edit(|ws| ws.add_project("project".into(), root, "Sample".into(), None))?;
    service.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.available = true;
            catalog.enabled = true;
            catalog.models = vec![ProviderModel {
                slug: "fixture".into(),
                name: "fixture".into(),
                is_default: true,
                reasoning_efforts: vec![],
                default_reasoning_effort: None,
                supports_fast: false,
                fast_service_tier: None,
            }];
        }
    });
    Ok(Session(service))
}

#[tokio::test]
async fn claude_subagent_opens_only_its_own_native_messages_and_tools() -> io::Result<()> {
    use ice::orchestration::{ActivityStatus, Subagent, SubagentStatus};
    use serde_json::json;
    use std::fs;

    let dir = tempfile::tempdir()?;
    let session = environment(dir.path())?;
    let native = Uuid::new_v4().to_string();
    let home = dir.path().join("claude-home");
    fs::write(
        session.0.config.path(),
        format!(
            "[providers.claude]\ndriver='claude'\nhome_path='{}'\n",
            home.display()
        ),
    )?;
    session.0.edit(|ws| {
        ws.open_thread(
            "parent".into(),
            "project".into(),
            "Review".into(),
            ModelSelection {
                instance_id: "claude".into(),
                model: "sonnet".into(),
            },
        )?;
        let thread = ws.thread_mut("parent")?;
        thread.native_id = Some(native.clone());
        thread.subagents = vec![
            Subagent {
                id: "a123".into(),
                title: Some("Altitude review".into()),
                path: None,
                parent: None,
                model: None,
                status: SubagentStatus::Running,
            },
            Subagent {
                id: "a456".into(),
                title: Some("Nested".into()),
                path: None,
                parent: Some("a123".into()),
                model: None,
                status: SubagentStatus::Pending,
            },
        ];
        Ok(())
    })?;
    let path = ["a123".to_owned()];
    let pending = session.subagent_thread("parent", &path).await?;
    assert_eq!(pending.runs[0].status, RunStatus::Running);
    assert_eq!(pending.subagents[0].id, "a456");
    let nested = session
        .subagent_thread("parent", &["a123".into(), "a456".into()])
        .await?;
    assert_eq!(nested.id, "a456");
    assert!(
        session
            .subagent_thread("parent", &["a456".into()])
            .await
            .is_err()
    );
    assert!(
        session
            .subagent_thread("parent", &["unknown".into()])
            .await
            .is_err()
    );
    let project = home.join("projects/other-spelling");
    let folder = project.join(&native).join("subagents");
    fs::create_dir_all(&folder)?;
    fs::write(project.join(format!("{native}.jsonl")), "")?;
    let file = folder.join("agent-a123.jsonl");
    let mut body = String::new();
    for (role, content) in [
        ("user", json!("Review this diff")),
        (
            "assistant",
            json!([{"type":"thinking","thinking":"hidden"},
            {"type":"tool_use","name":"Read","id":"tool","input":{"file_path":"src/main.rs"}}]),
        ),
        (
            "user",
            json!([{"type":"tool_result","tool_use_id":"tool","content":"ok"}]),
        ),
        ("assistant", json!([{"type":"text","text":"Looks good"}])),
    ] {
        body.push_str(
            &json!({"sessionId":native,"agentId":"a123","isSidechain":true,
            "uuid":Uuid::new_v4(),"type":role,"message":{"content":content}})
            .to_string(),
        );
        body.push('\n');
    }
    fs::write(&file, format!("{body}{{\"type\":"))?;
    let child = session.subagent_thread("parent", &path).await?;
    assert_eq!(child.model.instance_id, "claude");
    assert_eq!(child.runs.len(), 1);
    let run = &child.runs[0];
    assert_eq!(run.status, RunStatus::Running);
    assert_eq!(run.prompt, "Review this diff");
    assert_eq!(run.replies[0].text, "Looks good");
    assert_eq!(run.activities[0].status, ActivityStatus::Completed);
    assert_eq!(run.activities[0].read_paths, ["src/main.rs"]);
    assert!(!serde_json::to_string(&child)?.contains("hidden"));
    session.0.edit(|ws| {
        ws.thread_mut("parent")?.subagents[0].status = SubagentStatus::Completed;
        Ok(())
    })?;
    fs::write(&file, &body)?;
    let done = session.subagent_thread("parent", &path).await?;
    assert_eq!(done.runs[0].status, RunStatus::Completed);
    for invalid in [
        body.replace("a123", "a456"),
        body.replace(&native, &Uuid::new_v4().to_string()),
    ] {
        fs::write(&file, invalid)?;
        assert!(session.subagent_thread("parent", &path).await.is_err());
    }
    session
        .0
        .read(|ws| assert!(ws.threads["parent"].runs.is_empty()))?;
    session.0.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn import_origin_survives_a_context_reset_and_instance_change() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = environment(dir.path())?;
    let root = session.0.read(|ws| ws.projects["project"].root.clone())?;
    let item = Selection {
        key: "scan".into(),
        scanned: Instant::now(),
        project: "project".into(),
        project_root: root.clone(),
        cwd: root,
        instance: "codex".into(),
        config: Arc::new(ProviderInstanceConfig::builtin(ProviderDriver::Codex)),
        native: "native-session".into(),
        title: "Example".into(),
        updated_at: timestamp(),
    };
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "fixture".into(),
    };
    session.0.edit(|ws| {
        ws.open_thread(
            "original".into(),
            "project".into(),
            item.title.clone(),
            model.clone(),
        )?;
        let thread = ws.thread_mut("original")?;
        thread.native_id = Some(item.native.clone());
        thread.metadata.native_import = Some(ice::orchestration::NativeImport {
            driver: ProviderDriver::Codex,
            omitted: 3,
        });
        thread.runs = history::native_runs(
            vec![HistoryTurn {
                id: Some("one".into()),
                prompt: "prompt".into(),
                response: "reply".into(),
                created_at: timestamp(),
            }],
            &model,
            &TurnOptions::default(),
            "original",
            &item.native,
        );
        thread.metadata.inherited_runs = 1;
        Ok(())
    })?;
    session.0.session_candidates.remember(vec![item.clone()])?;
    let existing = session.import_agent_session("project", "scan").await?;
    assert!(existing.already_imported);
    session.0.edit(|ws| {
        session
            .0
            .prepare_provider_switch(ws, "original", &model, true)?;
        let thread = ws.thread_mut("original")?;
        assert!(thread.native_id.is_none());
        thread.model.instance_id = "other".into();
        thread.native_id = Some("later-session".into());
        thread.begin("local".into(), "after reset".into(), None)?;
        thread.runs[1].provider_thread_id = thread.native_id.clone();
        thread.runs[1].finish(RunStatus::Completed, None);
        Ok(())
    })?;
    session.0.shutdown().await;
    drop(session);
    let session = Session(Orchestration::open(dir.path())?);
    session.0.read(|ws| {
        assert_eq!(
            linked(ws, &item).map(|thread| thread.id.as_str()),
            Some("original")
        );
        let mut other = item.clone();
        other.instance = "different".into();
        assert!(linked(ws, &other).is_none());
    })?;
    session.0.session_candidates.remember(vec![item])?;
    let again = session.import_agent_session("project", "scan").await?;
    assert!(again.already_imported);
    assert_eq!(again.thread_id, existing.thread_id);
    assert_eq!(again.omitted, 3);
    session.0.read(|ws| {
        assert_eq!(ws.threads.len(), 1);
        assert!(!ws.threads["original"].has_original_binding());
        assert_eq!(
            ws.threads["original"].native_id.as_deref(),
            Some("later-session")
        );
    })?;
    session.0.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn moving_visible_history_preserves_the_reset_boundary_and_retries_once() -> io::Result<()> {
    let origin = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let source = environment(origin.path())?;
    let target = environment(destination.path())?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "fixture".into(),
    };
    let body = "大段内容".repeat(25_000);
    let (last, _) = source.0.edit(|ws| {
        ws.open_thread("source".into(), "project".into(), "Sample".into(), model)?;
        let thread = ws.thread_mut("source")?;
        thread.native_id = Some("source-native-id".into());
        thread.metadata.pinned_at = Some("2026-01-01T00:00:00Z".into());
        thread.metadata.pin_order_key = Some("a0".into());
        thread.metadata.active_order_key = Some("a1".into());
        thread.metadata.worktree_path = Some(origin.path().join("local-only"));
        thread.metadata.unread = true;
        thread.begin("first".into(), "before reset".into(), None)?;
        thread.runs[0].finish(RunStatus::Completed, None);
        thread.begin("second".into(), "after reset".into(), None)?;
        let run = &mut thread.runs[1];
        run.fresh_context = true;
        run.provider_turn_id = Some("real-source-turn".into());
        run.update_reply("reply".into(), &body, true);
        run.finish(RunStatus::Completed, None);
        Ok(run.id)
    })?;
    assert!(
        source
            .prepare_migration("source", Uuid::new_v4())
            .await
            .is_err()
    );
    let payload = source.prepare_migration("source", last).await?;
    assert!(!serde_json::to_string(&payload)?.contains("local-only"));
    assert_eq!(payload.metadata.pin_order_key.as_deref(), Some("a0"));
    let probe = payload.probe();
    assert!(serde_json::to_vec(&payload)?.len() > crate::rpc::MAX_MESSAGE_BYTES);
    assert!(
        source
            .accept_migration("project", payload.clone())
            .await
            .is_err()
    );
    let mut invalid = payload.clone();
    invalid.messages[0].role = "system".into();
    assert!(target.accept_migration("project", invalid).await.is_err());
    let (first, second) = tokio::try_join!(
        target.accept_migration("project", payload.clone()),
        target.accept_migration("project", payload)
    )?;
    assert_eq!(first.thread_id, second.thread_id);
    assert_ne!(first.already_imported, second.already_imported);
    target.0.read(|ws| {
        assert_eq!(ws.threads.len(), 1);
        let copy = &ws.threads[&first.thread_id];
        assert_eq!(copy.runs.len(), 2);
        assert_eq!(
            copy.metadata.pinned_at.as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert_eq!(copy.metadata.pin_order_key.as_deref(), Some("a0"));
        assert_eq!(copy.metadata.active_order_key.as_deref(), Some("a1"));
        assert!(copy.metadata.worktree_path.is_none());
        assert!(!copy.metadata.unread);
        let source = copy
            .metadata
            .imported_from
            .as_ref()
            .expect("migration source");
        assert_eq!(source.environment_id, probe.environment_id.to_string());
        assert_eq!(source.thread_id, probe.thread_id);
        assert_eq!(source.handoff_id, format!("migration:{last}"));
        assert!(copy.local_runs().is_empty());
        assert!(copy.native_id.is_none());
        assert!(copy.runs.iter().all(|r| r.provider_turn_id.is_none()
            && r.provider_thread_id.is_none()
            && r.token_usage.is_none()));
        assert_eq!(copy.runs[1].replies[0].text, body);
        assert_eq!(ws.context_transfers.len(), 1);
        let context = ws.context_transfers[0]
            .context
            .as_deref()
            .unwrap_or_default();
        assert!(!context.contains("before reset"));
        assert!(context.contains("after reset"));
        assert!(context.len() <= 64_000);
    })?;
    source.0.read(|ws| {
        assert_eq!(
            ws.threads["source"].native_id.as_deref(),
            Some("source-native-id")
        )
    })?;
    Ok(())
}

#[tokio::test]
async fn migration_waits_only_for_the_requested_head_and_rejects_source_changes() -> io::Result<()>
{
    let temp = tempfile::tempdir()?;
    let source = environment(temp.path())?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "fixture".into(),
    };
    let (last_run_id, _) = source.0.edit(|ws| {
        ws.open_thread(
            "source".into(),
            "project".into(),
            "Sample".into(),
            model.clone(),
        )?;
        let thread = ws.thread_mut("source")?;
        thread.begin("first".into(), "hello".into(), None)?;
        Ok(thread.runs[0].id)
    })?;
    let probe = MigrationProbe {
        environment_id: source.environment().id,
        thread_id: "source".into(),
        last_run_id,
        model,
        driver: ProviderDriver::Codex,
    };
    assert!(!source.migration_ready(probe.clone()).await?);
    assert!(
        source
            .prepare_migration("source", last_run_id)
            .await
            .is_err()
    );
    let mut wrong = probe.clone();
    wrong.environment_id = Uuid::new_v4();
    assert!(source.migration_ready(wrong).await.is_err());
    let mut wrong = probe.clone();
    wrong.driver = ProviderDriver::Pi;
    assert!(source.migration_ready(wrong).await.is_err());
    let mut wrong = probe.clone();
    wrong.model.model = "changed".into();
    assert!(source.migration_ready(wrong).await.is_err());
    source.0.edit(|ws| {
        ws.thread_mut("source")?.runs[0].finish(RunStatus::Completed, None);
        Ok(())
    })?;
    source.0.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.available = false;
            catalog.models.clear();
        }
    });
    assert!(source.migration_ready(probe.clone()).await?);
    assert_eq!(
        source
            .prepare_migration("source", last_run_id)
            .await?
            .probe(),
        probe
    );
    source.0.edit(|ws| {
        ws.thread_mut("source")?
            .begin("second".into(), "follow up".into(), None)?;
        Ok(())
    })?;
    assert!(source.migration_ready(probe).await.is_err());
    Ok(())
}

#[tokio::test]
async fn migration_confirms_the_actual_model_and_recovers_a_lost_reply_without_overwriting()
-> io::Result<()> {
    use ice_session::{Attempt, Intent, Progress};

    let origin = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let source = environment(origin.path())?;
    let target = environment(destination.path())?;
    let (last, _) = source.0.edit(|ws| {
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "source-only".into(),
        };
        ws.open_thread("source".into(), "project".into(), "Sample".into(), model)?;
        let thread = ws.thread_mut("source")?;
        thread.begin("first".into(), "hello".into(), None)?;
        thread.runs[0].finish(RunStatus::Completed, None);
        thread.metadata.settled_at = Some("2026-02-01T00:00:00Z".into());
        Ok(thread.runs[0].id)
    })?;
    let payload = source.prepare_migration("source", last).await?;
    let probe = payload.probe();
    let first = target.preflight_migration("project", probe.clone()).await?;
    assert!(first.existing.is_none());
    assert_eq!(first.target.model.model, "fixture");
    assert_eq!(first.target.environment_id, target.environment().id);
    let mut wrong_driver = probe.clone();
    wrong_driver.driver = ProviderDriver::Pi;
    assert!(
        target
            .preflight_migration("project", wrong_driver)
            .await
            .is_err()
    );
    target.0.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.available = false;
            catalog.error = None;
        }
    });
    let pending = target
        .preflight_migration("project", probe.clone())
        .await
        .expect_err("not yet probed");
    assert_eq!(pending.kind(), io::ErrorKind::WouldBlock);
    target.0.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.available = true;
        }
    });
    let mut stale = first.target.clone();
    stale.project_root.push("changed");
    assert!(
        target
            .accept_checked_migration("project", payload.clone(), stale)
            .await
            .is_err()
    );
    target.0.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.models[0].slug = "replacement".into();
        }
    });
    assert!(
        target
            .accept_checked_migration("project", payload.clone(), first.target)
            .await
            .is_err()
    );
    target.0.read(|ws| assert!(ws.threads.is_empty()))?;
    let confirmed = target
        .preflight_migration("project", probe.clone())
        .await?
        .target;
    assert_eq!(confirmed.model.model, "replacement");
    let intent = Intent {
        probe: probe.clone(),
        target: confirmed.clone(),
    };
    // A readiness poll must return control before the first write, so it can be cancelled.
    assert!(matches!(
        intent.attempt(&source, &target, Attempt::CheckTurn).await,
        Progress::Ready
    ));
    target.0.read(|ws| assert!(ws.threads.is_empty()))?;
    let progress = intent.attempt(&source, &target, Attempt::Deliver).await;
    let Progress::Finished(Ok(copy)) = progress else {
        return Err(io::Error::other(format!(
            "expected a new copy, got {progress:?}"
        )));
    };
    assert!(!copy.already_imported);
    target.0.edit(|ws| {
        let thread = ws.thread_mut(&copy.thread_id)?;
        assert_eq!(thread.metadata.settled_at, payload.metadata.settled_at);
        thread.title = "Renamed at destination".into();
        Ok(())
    })?;
    target.0.catalog.send_modify(|catalogs| catalogs.clear());
    let recovered = target.preflight_migration("project", probe).await?;
    let existing = recovered.existing.expect("committed copy");
    assert!(existing.already_imported);
    assert_eq!(existing.thread_id, copy.thread_id);
    assert!(matches!(
        intent.attempt(&source, &target, Attempt::Deliver).await,
        Progress::Finished(Ok(recovered)) if recovered == existing
    ));
    assert_eq!(
        target
            .accept_checked_migration("project", payload, confirmed)
            .await?,
        existing
    );
    target.0.read(|ws| {
        assert_eq!(ws.threads.len(), 1);
        assert_eq!(ws.threads[&copy.thread_id].title, "Renamed at destination");
        assert_eq!(ws.context_transfers.len(), 1);
    })?;
    Ok(())
}
