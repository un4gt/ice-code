use std::{fs, path::PathBuf};

use ice::orchestration::{ActivityKind, ActivityStatus, TurnOptions};

use super::*;

const SESSION: &str = "acp/mock-session";
const TEST_TIMEOUT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(100);

#[tokio::test]
async fn project_history_replays_only_visible_messages_for_the_selected_session() -> io::Result<()>
{
    let mut mock = Mock::new("resume")?;
    mock.config.env.insert(
        "ICE_ACP_MOCK_GUIDANCE".into(),
        history::guidance_block("Example guidance"),
    );
    let mut agent = mock.connect().await?;
    let list = agent.project_sessions(100).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].session_id, SESSION);
    let (_, turns) = agent.load_history(SESSION).await?;
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].prompt, "old user input");
    assert_eq!(turns[0].response, "old assistant output");
    agent.shutdown().await
}

#[tokio::test]
async fn command_update_before_session_reply_populates_both_menus() -> io::Result<()> {
    let mock = Mock::new("inventory")?;
    let items = Acp::inventory(&mock.config, &mock.cwd, mock.root.path(), "fixture").await?;
    assert_eq!(
        items.slash_commands.first().map(|c| c.name.as_str()),
        Some("plan")
    );
    assert_eq!(items.skills.first().map(|s| s.name.as_str()), Some("guide"));
    Ok(())
}

#[tokio::test]
async fn inline_command_preserves_quoted_arguments_without_repeating_saved_args() -> io::Result<()>
{
    let mut mock = Mock::new("happy")?;
    let command = mock.config.command.get_or_insert_default();
    for argument in &mock.config.args {
        command.push_str(" \"");
        command.push_str(&argument.replace('"', "\\\""));
        command.push('"');
    }
    // The fixture validates the entire argv, including its Unicode cwd and literal quotes.
    let models = mock.probe().await?;
    assert!(models.iter().any(|m| m.slug == "portable"));
    Ok(())
}

#[tokio::test]
async fn freehand_names_the_default_from_the_probed_session_only() -> io::Result<()> {
    let mut mock = Mock::new("freehand")?;
    let home = mock.root.path().join("agent");
    mock.config
        .env
        .insert("FREEHAND_HOME".into(), home.to_string_lossy().into_owned());
    let session = home.join("sessions/20261221-123456-abcdef");
    fs::create_dir_all(&session)?;
    let settings = session.join("config.json");
    let write = |cwd: &Path| {
        fs::write(
            &settings,
            json!({"workdir":cwd, "model":"gateway/selected", "reasoning_effort":"high"})
                .to_string(),
        )
    };
    write(mock.root.path())?;
    let unrelated = mock.probe().await?;
    assert_eq!(unrelated[0].name, "Agent default");
    write(&mock.cwd)?;
    let models = mock.probe().await?;
    assert!(
        matches!(models.as_slice(), [model] if model.name == "gateway/selected"
        && model.slug == "default" && model.is_default && model.reasoning_efforts.is_empty())
    );
    // When an agent version advertises an ACP selector it remains authoritative.
    mock.config
        .env
        .insert("ICE_ACP_MOCK_ADVERTISE_MODEL".into(), "1".into());
    let advertised = mock.probe().await?;
    assert!(advertised.iter().any(|m| m.slug == "portable"));
    assert!(!advertised.iter().any(|m| m.name == "gateway/selected"));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "Requires the FreeHand Python CLI. Only uses isolated sessions, without inference."]
async fn freehand_effort_is_selectable_on_new_and_resumed_sessions() -> io::Result<()> {
    let mut mock = Mock::new("freehand")?;
    let home = mock.root.path().join("freehand");
    fs::create_dir(&home)?;
    let settings = home.join("config.json");
    let original = json!({"model": "ice-test-model", "reasoning_effort": "high"}).to_string();
    fs::write(&settings, &original)?;
    mock.config = Config {
        command: Some("freehand acp".into()),
        env: BTreeMap::from([("FREEHAND_HOME".into(), home.to_string_lossy().into_owned())]),
        ..Config::default()
    };

    let models = mock.probe().await?;
    let [model] = models.as_slice() else {
        return Err(io::Error::other(
            "Expected the single FreeHand session model",
        ));
    };
    assert_eq!(model.name, "ice-test-model");
    assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
    assert!(model.reasoning_efforts.iter().any(|effort| effort == "low"));

    let mut agent = mock.connect().await?;
    let id = mock.open(&mut agent).await?;
    agent.configure("low", Options::effort_change).await?;
    assert!(
        agent
            .configure("unknown", Options::effort_change)
            .await
            .is_err()
    );
    agent.shutdown().await?;

    let mut agent = mock.connect().await?;
    agent
        .open_thread(ThreadRequest::Resume { thread_id: &id })
        .await?;
    agent.configure("medium", Options::effort_change).await?;
    agent.shutdown().await?;
    assert_eq!(fs::read_to_string(settings)?, original);
    Ok(())
}

struct Mock {
    root: tempfile::TempDir,
    cwd: PathBuf,
    config: Config,
}

impl Mock {
    fn new(scenario: &str) -> io::Result<Self> {
        let root = tempfile::tempdir()?;
        let cwd = root.path().join("ACP 项目 #1");
        fs::create_dir(&cwd)?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mock_agent.py");
        let config = Config {
            command: Some(if cfg!(windows) { "python" } else { "python3" }.into()),
            args: vec![
                "-I".into(),
                "-S".into(),
                "-B".into(),
                "-u".into(),
                "-X".into(),
                "utf8".into(),
                fixture.to_string_lossy().into_owned(),
                scenario.into(),
                cwd.to_string_lossy().into_owned(),
                "空格 & quoted \"argv\"".into(),
            ],
            env: BTreeMap::from([("ICE_ACP_MOCK".into(), "explicit child environment".into())]),
            ..Config::default()
        };
        Ok(Self { root, cwd, config })
    }

    async fn connect(&self) -> io::Result<Acp> {
        Acp::connect(&self.config, &self.cwd, self.root.path(), "fixture").await
    }

    async fn open(&self, acp: &mut Acp) -> io::Result<String> {
        acp.open_thread(ThreadRequest::New {
            cwd: &self.cwd,
            model: None,
        })
        .await
    }

    async fn probe(&self) -> io::Result<Vec<ProviderModel>> {
        Acp::probe(&self.config, &self.cwd, self.root.path(), "fixture").await
    }
}

async fn start(acp: &mut Acp, thread_id: &str, text: &str) -> io::Result<Turn> {
    acp.start_turn(TurnRequest {
        thread_id,
        text,
        files: &[],
        model: None,
        workspace: None,
        options: &TurnOptions::default(),
        output_instructions: None,
        context: &[],
    })
    .await
}

async fn next(acp: &mut Acp) -> io::Result<ProviderEvent> {
    timeout(TEST_TIMEOUT, acp.next_event()).await?
}

async fn permission(acp: &mut Acp, expected: &Turn) -> io::Result<RequestId> {
    match next(acp).await? {
        ProviderEvent::ApprovalRequested { id, turn, .. } if &turn == expected => Ok(id),
        other => Err(io::Error::other(format!(
            "expected permission request, got {other:?}"
        ))),
    }
}

fn finished(turn: &Turn, status: TurnStatus) -> ProviderEvent {
    ProviderEvent::TurnFinished {
        turn: turn.clone(),
        status,
    }
}

#[tokio::test]
async fn proxy_instructions_follow_http_capability_and_skip_native_commands() -> io::Result<()> {
    for scenario in ["guidance", "no-http"] {
        let mock = Mock::new(scenario)?;
        let mut agent = mock.connect().await?;
        agent.set_servers(&BTreeMap::from([(
            "ice-code".to_owned(),
            json!({"url":"http://127.0.0.1/mcp","headers":{"Authorization":"private-token"}}),
        )]));
        agent.set_orchestration_instructions("## ICE Code orchestration\nUse tool_call.".into());
        let id = mock.open(&mut agent).await?;
        for text in ["/custom", "first", "next", "/compact", "after compact"] {
            let turn = start(&mut agent, &id, text).await?;
            loop {
                let event = next(&mut agent).await?;
                if matches!(event, ProviderEvent::TurnFinished { .. }) {
                    assert_eq!(event, finished(&turn, TurnStatus::Completed));
                    break;
                }
            }
        }
        agent.shutdown().await?;
    }
    Ok(())
}

#[tokio::test]
async fn only_explicit_daemons_keep_plain_acp_alive_until_cancelled() -> io::Result<()> {
    let mock = Mock::new("daemon")?;
    let mut agent = mock.connect().await?;
    let id = mock.open(&mut agent).await?;
    let owner = start(&mut agent, &id, "watch").await?;
    assert!(matches!(
        next(&mut agent).await?,
        ProviderEvent::Activity { .. }
    ));
    assert!(!agent.has_running_background_commands());
    assert!(matches!(
        next(&mut agent).await?,
        ProviderEvent::Activity { .. }
    ));
    assert_eq!(
        next(&mut agent).await?,
        finished(&owner, TurnStatus::Completed)
    );
    assert!(agent.has_running_background_commands());
    let update = timeout(TEST_TIMEOUT, agent.idle_event()).await??;
    assert!(
        matches!(update, Some(ProviderEvent::Activity { turn, item })
        if turn == owner && item.status == ActivityStatus::Interrupted)
    );
    assert!(!agent.has_running_background_commands());
    agent.shutdown().await
}

#[tokio::test]
async fn unconfigured_and_incompatible_commands_fail() -> io::Result<()> {
    let mut mock = Mock::new("bad-version")?;
    let error = mock
        .connect()
        .await
        .err()
        .ok_or_else(|| io::Error::other("accepted ACP v2"))?;
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("protocol 2"));

    mock.config = serde_json::from_value(json!({}))?;
    let error = mock
        .connect()
        .await
        .err()
        .ok_or_else(|| io::Error::other("launched without config"))?;
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    Ok(())
}

#[tokio::test]
async fn probe_reads_config_in_the_supplied_directory() -> io::Result<()> {
    let mut mock = Mock::new("happy")?;
    let models = mock.probe().await?;
    let [portable, precise] = models.as_slice() else {
        return Err(io::Error::other("wrong model list"));
    };
    assert!(portable.is_default);
    assert_eq!(portable.slug, "portable");
    assert_eq!(portable.name, "Portable for ACP 项目 #1");
    assert_eq!(portable.reasoning_efforts, ["low", "medium"]);
    assert_eq!(portable.default_reasoning_effort.as_deref(), Some("low"));
    assert_eq!(precise.slug, "precise");
    assert!(precise.reasoning_efforts.is_empty());
    assert!(!precise.is_default);

    mock.config.default_model = Some("precise".into());
    let models = mock.probe().await?;
    let default = models
        .iter()
        .find(|model| model.is_default)
        .ok_or_else(|| io::Error::other("no default model"))?;
    assert_eq!(default.slug, "precise");
    assert_eq!(default.reasoning_efforts, ["high", "max"]);
    assert_eq!(default.default_reasoning_effort.as_deref(), Some("high"));
    Ok(())
}

#[tokio::test]
async fn explicit_agent_auth_retries_setup_only() -> io::Result<()> {
    let mut mock = Mock::new("auth")?;
    for method in [None, Some("mock-terminal"), Some("missing")] {
        mock.config.auth_method_id = method.map(str::to_owned);
        let error = mock.probe().await.expect_err("authentication requirement");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!error.to_string().contains("mock credential"));
    }
    mock.config.auth_method_id = Some("mock-login".into());
    assert_eq!(mock.probe().await?.len(), 2);

    let mut mock = Mock::new("auth-on-prompt")?;
    mock.config.auth_method_id = Some("mock-login".into());
    let mut acp = mock.connect().await?;
    let session_id = mock.open(&mut acp).await?;
    let turn = start(&mut acp, &session_id, "prompt must not retry").await?;
    assert!(matches!(
        next(&mut acp).await?,
        ProviderEvent::TurnFinished { turn: actual, status: TurnStatus::ProviderFailed(failure) }
            if actual == turn && failure.stage == FailureStage::Prompt
                && failure.code == FailureCode::AuthRequired
                && failure.rpc_code == Some(-32000) && !failure.retryable_before_prompt()
    ));
    acp.shutdown().await
}

#[tokio::test]
async fn resume_without_options_does_not_send_or_silently_switch_model() -> io::Result<()> {
    let mock = Mock::new("resume-no-options")?;
    let mut agent = mock.connect().await?;
    agent
        .open_thread(ThreadRequest::Resume { thread_id: SESSION })
        .await?;
    let error = agent
        .start_turn(TurnRequest {
            thread_id: SESSION,
            text: "must not reach the agent",
            files: &[],
            model: Some("precise"),
            workspace: None,
            options: &TurnOptions::default(),
            output_instructions: None,
            context: &[],
        })
        .await
        .expect_err("missing model options");
    assert_eq!(
        ProviderFailure::from_io(&error),
        Some(ProviderFailure::new(
            FailureCode::ModelOptionsUnavailable,
            FailureStage::Resume
        ))
    );
    assert!(agent.active.is_none());
    agent.shutdown().await
}

#[test]
fn selector_missing_empty_and_unlisted_are_distinct() -> io::Result<()> {
    let missing = Options::default();
    assert_eq!(missing.model_change("default"), Ok(None));
    assert_eq!(
        missing.effort_change("high"),
        Err(FailureCode::ReasoningOptionsUnavailable)
    );
    let empty = Options::parse(vec![json!({
        "type":"select", "id":"model", "currentValue":"x", "options":[]
    })])?;
    assert_eq!(
        empty.model_change("y"),
        Err(FailureCode::ModelOptionsUnavailable)
    );
    let options = Options::parse(vec![
        json!({"type":"select","id":"model","currentValue":"x","options":[{"value":"x","name":"X"}]}),
        json!({"type":"select","id":"effort","category":"thought_level","currentValue":"low","options":[{"value":"low","name":"Low"}]}),
    ])?;
    assert_eq!(options.model_change("y"), Err(FailureCode::ModelNotOffered));
    assert_eq!(
        options.effort_change("high"),
        Err(FailureCode::ReasoningNotOffered)
    );
    Ok(())
}

#[tokio::test]
async fn streaming_and_approval_preserve_order_and_cancellable_waits() -> io::Result<()> {
    let mock = Mock::new("happy")?;
    let mut acp = mock.connect().await?;
    let session_id = mock.open(&mut acp).await?;
    let file = FileInput {
        path: mock.cwd.join("资料 #1.txt"),
        image: false,
    };
    fs::write(&file.path, "test attachment")?;
    let options = TurnOptions {
        reasoning_effort: Some("max".into()),
        ..TurnOptions::default()
    };
    let turn = timeout(
        TEST_TIMEOUT,
        acp.start_turn(TurnRequest {
            thread_id: &session_id,
            text: "show protocol order",
            files: &[file],
            model: Some("precise"),
            workspace: Some(&mock.cwd),
            options: &options,
            output_instructions: None,
            context: &[],
        }),
    )
    .await??;
    assert_eq!(turn.thread_id, SESSION);

    let ProviderEvent::Activity { item: thought, .. } = next(&mut acp).await? else {
        return Err(io::Error::other("missing reasoning activity"));
    };
    assert_eq!(thought.kind, ActivityKind::Reasoning);
    assert_eq!(thought.detail.as_deref(), Some("Thinking step"));
    assert_eq!(
        next(&mut acp).await?,
        ProviderEvent::ActivityDelta {
            turn: turn.clone(),
            item_id: thought.id,
            delta: " by step".into(),
        }
    );
    assert!(
        matches!(next(&mut acp).await?, ProviderEvent::Activity { item, .. } if item.kind == ActivityKind::Plan)
    );
    let ProviderEvent::TextDelta { item_id, delta, .. } = next(&mut acp).await? else {
        return Err(io::Error::other("missing first text chunk"));
    };
    assert_eq!(delta, "first");
    let ProviderEvent::Activity { item: tool, .. } = next(&mut acp).await? else {
        return Err(io::Error::other("missing tool activity"));
    };
    assert_eq!(tool.kind, ActivityKind::Command);
    assert_eq!(tool.status, ActivityStatus::Running);
    assert!(
        tool.detail
            .as_deref()
            .is_some_and(|detail| detail.ends_with("main.rs:5"))
    );

    let id = permission(&mut acp, &turn).await?;
    assert!(timeout(QUIET, acp.next_event()).await.is_err());
    acp.respond_to_approval(&id, true).await?;
    assert_eq!(next(&mut acp).await?, ProviderEvent::ApprovalResolved(id));
    assert!(matches!(
        next(&mut acp).await?,
        ProviderEvent::Activity { item, .. }
            if item.id == tool.id && item.status == ActivityStatus::Completed
                && item.title == tool.title && item.detail == tool.detail
    ));
    assert_eq!(
        next(&mut acp).await?,
        ProviderEvent::TextDelta {
            turn: turn.clone(),
            item_id,
            delta: " second".into(),
        }
    );
    assert_eq!(
        next(&mut acp).await?,
        finished(&turn, TurnStatus::Completed)
    );
    assert!(timeout(QUIET, acp.next_event()).await.is_err());
    acp.shutdown().await?;
    acp.shutdown().await
}

#[tokio::test]
async fn permissions_use_exact_once_options_and_can_be_withdrawn() -> io::Result<()> {
    let mock = Mock::new("permissions")?;
    let mut acp = mock.connect().await?;
    let session_id = mock.open(&mut acp).await?;
    let mut previous = None;
    for text in ["reject", "ambiguous", "withdraw", "complete"] {
        let turn = start(&mut acp, &session_id, text).await?;
        let ProviderEvent::ApprovalRequested { id, prompt, .. } = next(&mut acp).await? else {
            return Err(io::Error::other("missing permission request"));
        };
        assert_eq!(prompt.can_approve, text != "ambiguous");
        if let Some(old_id) = previous {
            assert_ne!(id, old_id);
            acp.respond_to_approval(&old_id, true).await?;
        }
        if matches!(text, "reject" | "ambiguous") {
            acp.respond_to_approval(&id, text == "ambiguous").await?;
        }
        assert_eq!(
            next(&mut acp).await?,
            ProviderEvent::ApprovalResolved(id.clone())
        );
        if text == "complete" {
            acp.interrupt_turn(&turn).await?;
        }
        assert_eq!(
            next(&mut acp).await?,
            finished(&turn, TurnStatus::Completed)
        );
        previous = Some(id);
    }
    acp.shutdown().await
}

#[tokio::test]
async fn same_connection_reuse_and_resume_after_reconnect() -> io::Result<()> {
    let mock = Mock::new("no-load")?;
    let models = mock.probe().await?;
    assert!(matches!(models.as_slice(), [model] if model.slug == "default" && model.is_default));
    let mut acp = mock.connect().await?;
    let id = mock.open(&mut acp).await?;
    assert_eq!(
        acp.open_thread(ThreadRequest::Resume { thread_id: &id })
            .await?,
        id
    );
    acp.shutdown().await?;
    let mut acp = mock.connect().await?;
    let error = acp
        .open_thread(ThreadRequest::Resume { thread_id: &id })
        .await
        .expect_err("no resume capability");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    acp.shutdown().await?;

    for scenario in ["resume", "resume-only"] {
        let mock = Mock::new(scenario)?;
        let mut acp = mock.connect().await?;
        let id = mock.open(&mut acp).await?;
        assert_eq!(acp.context_usage(&id).map(|u| u.used_tokens), Some(11));
        assert!(acp.context_usage("different-session").is_none());
        acp.shutdown().await?;
        let mut acp = mock.connect().await?;
        assert_eq!(
            acp.open_thread(ThreadRequest::Resume { thread_id: &id })
                .await?,
            id
        );
        assert_eq!(acp.context_usage(&id).map(|u| u.used_tokens), Some(22));
        let turn = acp
            .start_turn(TurnRequest {
                thread_id: &id,
                text: "after reconnect",
                files: &[],
                model: Some("precise"),
                workspace: None,
                options: &TurnOptions {
                    reasoning_effort: Some("max".into()),
                    ..TurnOptions::default()
                },
                output_instructions: None,
                context: &[],
            })
            .await?;
        assert_eq!(acp.context_usage(&id).map(|u| u.used_tokens), Some(33));
        assert!(matches!(next(&mut acp).await?,
            ProviderEvent::ContextUsage { turn: owner, usage } if owner == turn && usage.used_tokens == 44));
        assert_eq!(acp.context_usage(&id).map(|u| u.used_tokens), Some(44));
        assert!(matches!(
            next(&mut acp).await?,
            ProviderEvent::TextDelta { turn: actual, delta, .. } if actual == turn && delta == "new turn"
        ));
        assert!(matches!(
            next(&mut acp).await?,
            ProviderEvent::Usage { turn: owner, total, last }
                if owner == turn && total == last && last.input_tokens == 71 &&
                    last.output_tokens == 9 && last.cached_input_tokens == 25 &&
                    last.cache_creation_tokens == 4 && last.reasoning_tokens == 3
        ));
        assert_eq!(
            next(&mut acp).await?,
            finished(&turn, TurnStatus::Completed)
        );
        for advertised in [false, true] {
            assert!(matches!(timeout(TEST_TIMEOUT, acp.idle_event()).await??,
                Some(ProviderEvent::SessionContextUsage { thread_id, model, usage }) if thread_id == id && model.as_deref() == Some("precise")
                    && usage.used_tokens == 55 && usage.max_tokens == Some(2000)
                    && usage.compact_advertised == advertised));
        }
        acp.shutdown().await?;
    }
    let mock = Mock::new("resume")?;
    let mut acp = mock.connect().await?;
    let error = acp
        .open_thread(ThreadRequest::Resume {
            thread_id: "missing",
        })
        .await
        .expect_err("must keep the missing session binding");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    acp.shutdown().await
}

#[tokio::test]
async fn stop_cancels_every_permission_and_delivers_the_last_update() -> io::Result<()> {
    let mock = Mock::new("cancel")?;
    let mut acp = mock.connect().await?;
    let session_id = mock.open(&mut acp).await?;
    let turn = start(&mut acp, &session_id, "cancel me").await?;
    let first = permission(&mut acp, &turn).await?;
    let second = permission(&mut acp, &turn).await?;
    acp.interrupt_turn(&turn).await?;
    acp.interrupt_turn(&turn).await?;
    assert_eq!(
        next(&mut acp).await?,
        ProviderEvent::ApprovalResolved(first)
    );
    assert_eq!(
        next(&mut acp).await?,
        ProviderEvent::ApprovalResolved(second)
    );
    assert!(
        matches!(next(&mut acp).await?, ProviderEvent::TextDelta { delta, .. } if delta == "last update")
    );
    assert_eq!(
        next(&mut acp).await?,
        finished(&turn, TurnStatus::Interrupted)
    );
    assert!(timeout(QUIET, acp.next_event()).await.is_err());
    acp.shutdown().await
}

#[tokio::test]
async fn protocol_failure_and_disconnect_settle_once_with_partial_output() -> io::Result<()> {
    for (scenario, diagnostic) in [
        ("failure", "invalid JSON"),
        ("exit", "7"),
        ("oversized", "exceeds 4 MiB"),
    ] {
        let mock = Mock::new(scenario)?;
        let mut acp = mock.connect().await?;
        let session_id = mock.open(&mut acp).await?;
        let turn = start(&mut acp, &session_id, "report failure").await?;
        if scenario != "oversized" {
            assert!(
                matches!(next(&mut acp).await?, ProviderEvent::TextDelta { delta, .. } if delta == "partial")
            );
        }
        assert!(matches!(
            next(&mut acp).await?,
            ProviderEvent::TurnFinished { turn: actual, status: TurnStatus::Failed { message: Some(message) } }
                if actual == turn && message.contains(diagnostic) && !message.contains("mock credential")
        ));
        assert!(next(&mut acp).await.is_err());
        acp.shutdown().await?;
    }
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn stop_deadline_reaps_the_windows_process_tree() -> io::Result<()> {
    let mock = Mock::new("stalled")?;
    let mut acp = mock.connect().await?;
    let session_id = mock.open(&mut acp).await?;
    let turn = start(&mut acp, &session_id, "stall cancellation").await?;
    let processes = mock_processes(&mut acp).await?;

    acp.interrupt_turn(&turn).await?;
    let terminal = timeout(CANCEL_TIMEOUT + Duration::from_secs(2), async {
        loop {
            if let ProviderEvent::TurnFinished { status, .. } = acp.next_event().await? {
                return Ok::<_, io::Error>(status);
            }
        }
    })
    .await??;
    assert!(matches!(
        terminal,
        TurnStatus::Failed { message: Some(message) } if message.contains("before the deadline")
    ));
    let error = acp
        .shutdown()
        .await
        .expect_err("ignored EOF requires termination");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_exited(processes);
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn launcher_exit_closes_descendant_pipes() -> io::Result<()> {
    let mock = Mock::new("child-holds-pipes")?;
    let mut acp = mock.connect().await?;
    let session_id = mock.open(&mut acp).await?;
    let turn = start(&mut acp, &session_id, "exit launcher").await?;
    let processes = mock_processes(&mut acp).await?;
    let id = permission(&mut acp, &turn).await?;
    acp.respond_to_approval(&id, false).await?;
    assert_eq!(next(&mut acp).await?, ProviderEvent::ApprovalResolved(id));
    assert!(matches!(
        next(&mut acp).await?,
        ProviderEvent::TurnFinished { turn: actual, status: TurnStatus::Failed { message: Some(message) } }
            if actual == turn && message.contains("exit code: 7")
    ));
    acp.shutdown().await?;
    assert_exited(processes);
    Ok(())
}

#[cfg(windows)]
async fn mock_processes(acp: &mut Acp) -> io::Result<Vec<std::os::windows::io::OwnedHandle>> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::OpenProcess;

    let ProviderEvent::TextDelta { delta, .. } = next(acp).await? else {
        return Err(io::Error::other("missing process ids"));
    };
    let mut processes = Vec::new();
    for pid in delta.split_whitespace() {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let pid = pid.parse().map_err(io::Error::other)?;
        let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // OpenProcess returned an owned handle for the mock process.
        processes.push(unsafe { OwnedHandle::from_raw_handle(handle) });
    }
    assert_eq!(processes.len(), 2);
    Ok(processes)
}

#[cfg(windows)]
fn assert_exited(processes: Vec<std::os::windows::io::OwnedHandle>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};

    for handle in processes {
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 500) },
            WAIT_OBJECT_0
        );
    }
}
