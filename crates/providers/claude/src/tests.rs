use std::time::Duration;

use ice::orchestration::{ActivityStatus, TokenUsage, TurnOptions};
use serde_json::json;
use tokio::time::{sleep, timeout};

use super::*;

const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn cache_expiry_tracks_the_latest_request_start_and_its_own_usage() {
    let mut projection = events::Projection::default();
    let turn = Turn {
        thread_id: "t".into(),
        turn_id: "r".into(),
    };
    let mut events = VecDeque::new();
    let mut check = |frame, expected_tokens, ttl: Option<i64>| {
        let before = chrono::Utc::now().timestamp();
        projection.message(&turn, frame, &mut events);
        let Some(ProviderEvent::ClaudeCache {
            used_tokens,
            expires_at,
            ..
        }) = events.pop_front()
        else {
            panic!("expected per-request cache information");
        };
        assert_eq!(used_tokens, expected_tokens);
        if let Some(ttl) = ttl {
            assert!(expires_at.is_some_and(|end| (before - 2..=before + 2).contains(&(end - ttl))));
        } else {
            assert_eq!(expires_at, None);
        }
        if let Some(event) = events.pop_front() {
            assert!(
                matches!(event, ProviderEvent::ContextUsage { turn: owner, .. } if owner == turn)
            );
        }
    };
    let start = |id, usage| json!({"type":"stream_event","event":{"type":"message_start","message":{"id":id,"usage":usage}}});
    check(
        start(
            "m",
            json!({"input_tokens":199999,"cache_creation":{"ephemeral_1h_input_tokens":10,"ephemeral_5m_input_tokens":5}}),
        ),
        199999,
        Some(3600),
    );
    check(
        json!({"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":2}}}),
        200001,
        Some(3600),
    );
    check(
        start("next", json!({"cache_read_input_tokens":210000})),
        210000,
        None,
    );
    check(
        json!({"type":"assistant","message":{"id":"unstreamed","usage":{"input_tokens":201000}}}),
        0,
        None,
    );
}

#[test]
fn launch_args_keep_windows_paths_and_empty_arguments() {
    assert_eq!(
        ice::provider::instance::launch_arguments(
            r#"--add-dir E:\Projects\ice --add-dir "C:\more files" --option ''"#
        ),
        [
            "--add-dir",
            r"E:\Projects\ice",
            "--add-dir",
            r"C:\more files",
            "--option",
            ""
        ]
    );
}

#[test]
fn model_catalog_filters_by_cli_version_and_preserves_gateway_routes() -> io::Result<()> {
    let mut runtime = ProviderRuntime {
        version: Some("2.1.279".into()),
        ..Default::default()
    };
    let wire = "us.anthropic.claude-opus-4-6-v1:0";
    let models = serde_json::from_value(json!([
        {"value":wire, "displayName":"Bedrock Opus", "backendSlug":"claude-opus-4-6"},
        {"value":"default", "displayName":"Default"},
        {"value":"custom-router", "displayName":"Gateway"}
    ]))?;
    let catalog = protocol::catalog(models, &mut runtime)?;
    assert_eq!(
        runtime
            .claude_model_routes
            .get("claude-opus-4-6")
            .map(String::as_str),
        Some(wire)
    );
    assert!(
        catalog
            .iter()
            .all(|m| !matches!(m.slug.as_str(), "default" | "claude-opus-5-5") && m.slug != wire)
    );
    assert!(catalog.iter().any(|m| m.slug == "custom-router"));
    Ok(())
}

fn fixture() -> Config {
    Config {
        claude_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/sidecar.mjs")),
        sidecar_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/sidecar.mjs")),
        ..Config::default()
    }
}

async fn connect(cwd: &Path) -> io::Result<Claude> {
    Claude::connect(&fixture(), cwd, cwd, "claude-fixture").await
}

async fn new_thread(claude: &mut Claude, cwd: &Path) -> io::Result<String> {
    claude
        .open_thread(ThreadRequest::New { cwd, model: None })
        .await
}

async fn start(claude: &mut Claude, id: &str, text: &str) -> io::Result<Turn> {
    claude
        .start_turn(TurnRequest {
            thread_id: id,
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

async fn collect(
    claude: &mut Claude,
    expected: &Turn,
) -> io::Result<(Vec<ProviderEvent>, TurnStatus)> {
    timeout(EVENT_TIMEOUT, async {
        let mut events = Vec::new();
        loop {
            let event = claude.next_event().await?;
            if let ProviderEvent::TurnFinished { turn, status } = event {
                assert_eq!(&turn, expected);
                return Ok((events, status));
            }
            events.push(event);
        }
    })
    .await
    .map_err(io::Error::other)?
}

#[tokio::test]
#[ignore = "requires Node and the locked SDK installed in src/sidecar"]
async fn steers_preserve_the_active_turn_and_confirm_only_consumed_inputs() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let cwd = directory.path();
    let config = Config {
        claude_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/cli.mjs")),
        ..Config::default()
    };
    let mut claude = Claude::connect(&config, cwd, cwd, "claude-fixture").await?;
    let thread = new_thread(&mut claude, cwd).await?;
    let turn = start(&mut claude, &thread, "await steer").await?;
    claude.steer_turn(&turn, "one", "hold steer", &[]).await?;
    claude.steer_turn(&turn, "two", "follow up", &[]).await?;
    let (events, status) = collect(&mut claude, &turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    let mut receipts = Vec::new();
    for event in &events {
        if let ProviderEvent::InputIncluded {
            turn: owner,
            message_id,
        } = event
        {
            assert_eq!(owner, &turn);
            receipts.push(message_id.as_str());
        }
    }
    assert_eq!(receipts, ["one", "two"]);
    assert!(events.iter().any(|event| matches!(event,
        ProviderEvent::TextCompleted { text, .. } if text == "received follow up"
    )));
    assert!(claude.steer_turn(&turn, "late", "late", &[]).await.is_err());
    claude.shutdown().await
}

#[tokio::test]
#[ignore = "requires Node and the locked SDK installed in src/sidecar"]
async fn background_reviews_reach_the_parent_in_one_ice_turn() -> io::Result<()> {
    use ice::orchestration::SubagentStatus;

    let directory = tempfile::tempdir()?;
    let cwd = directory.path();
    let config = Config {
        claude_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/cli.mjs")),
        ..Config::default()
    };
    let mut claude = Claude::connect(&config, cwd, cwd, "claude-fixture").await?;
    let thread = new_thread(&mut claude, cwd).await?;
    let turn = start(&mut claude, &thread, "parallel review").await?;
    let (events, status) = collect(&mut claude, &turn).await?;
    claude.shutdown().await?;
    assert_eq!(status, TurnStatus::Completed);
    let mut replies = Vec::new();
    let mut agents = Vec::new();
    for event in events {
        match event {
            ProviderEvent::TextCompleted { text, .. } => replies.push(text),
            event @ ProviderEvent::Subagents { .. } => {
                event.apply_subagents(&turn, "ice-thread", &mut agents);
            }
            _ => {}
        }
    }
    assert_eq!(
        replies,
        [
            "waiting for four reviews",
            "two reports received",
            "combined review"
        ]
    );
    assert_eq!(agents.len(), 4);
    for agent in agents {
        let expected = if agent.id == "efficiency" {
            SubagentStatus::Failed
        } else {
            SubagentStatus::Completed
        };
        assert_eq!(agent.status, expected);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node on PATH"]
async fn probes_runtime_status_and_only_advertises_declared_model_options() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let cwd = directory.path();
    let mut runtime = ProviderRuntime::default();
    let config = fixture();
    let models = Claude::probe(&config, cwd, &mut runtime).await?;
    assert_eq!(runtime.resolved_path, config.claude_path);
    assert!(runtime.version.is_some());
    assert!(
        models
            .iter()
            .any(|m| m.is_default && m.slug.starts_with("claude-"))
    );
    assert!(models.iter().all(|m| m.slug != "default"));
    let custom = models
        .iter()
        .filter(|m| m.slug == "custom")
        .collect::<Vec<_>>();
    assert_eq!(custom.len(), 1);
    assert!(custom[0].reasoning_efforts.is_empty() && custom[0].supports_fast);

    for (path, kind) in [
        ("no-auth", io::ErrorKind::PermissionDenied),
        ("bad-protocol", io::ErrorKind::InvalidData),
        ("bad-sdk", io::ErrorKind::Unsupported),
    ] {
        std::fs::write(cwd.join(path), b"fixture")?;
        let config = Config {
            claude_path: Some(cwd.join(path)),
            ..fixture()
        };
        let result = Claude::probe(&config, cwd, &mut ProviderRuntime::default()).await;
        assert_eq!(result.expect_err(path).kind(), kind);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node on PATH"]
async fn streams_once_and_resumes_in_the_connected_working_directory() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let cwd = directory.path().join("项目 with spaces");
    std::fs::create_dir(&cwd)?;
    let mut claude = connect(&cwd).await?;
    let thread = new_thread(&mut claude, &cwd).await?;
    let first = start(&mut claude, &thread, "first").await?;
    let (events, status) = collect(&mut claude, &first).await?;
    assert_eq!(status, TurnStatus::Completed);
    let delta = events
        .iter()
        .find_map(|event| match event {
            ProviderEvent::TextDelta { item_id, delta, .. } if delta == "fi" => Some(item_id),
            _ => None,
        })
        .expect("streaming text");
    let replies: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextCompleted { item_id, text, .. } => Some((item_id, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(replies, [(delta, "first")]);
    assert!(events.iter().any(|event| matches!(event,
        ProviderEvent::Activity { item, .. } if item.status == ActivityStatus::Completed && item.detail.as_deref() == Some("fixture")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Usage {
            last: TokenUsage {
                input_tokens: 9,
                cached_input_tokens: 2,
                output_tokens: 5,
                ..
            },
            ..
        }
    )));
    assert!(
        timeout(Duration::from_millis(100), claude.next_event())
            .await
            .is_err()
    );

    let second = start(&mut claude, &thread, "second").await?;
    let first_event = timeout(EVENT_TIMEOUT, claude.next_event())
        .await
        .map_err(io::Error::other)??;
    assert!(
        matches!(first_event, ProviderEvent::ClaudeCache { turn, used_tokens: 0, .. } if turn == second)
    );
    let delta = timeout(EVENT_TIMEOUT, claude.next_event())
        .await
        .map_err(io::Error::other)??;
    assert!(matches!(delta, ProviderEvent::TextDelta { turn, .. } if turn == second));
    // The fixture has already produced the result. A stop arriving before its
    // event is read still preserves that result.
    claude.interrupt_turn(&second).await?;
    assert_reply(&mut claude, &second, "first / second").await?;
    claude.shutdown().await?;

    let mut claude = connect(&cwd).await?;
    assert_eq!(
        claude
            .open_thread(ThreadRequest::Resume { thread_id: &thread })
            .await?,
        thread
    );
    let third = start(&mut claude, &thread, "third").await?;
    assert_reply(&mut claude, &third, "first / second / third").await?;
    claude.shutdown().await
}

async fn assert_reply(claude: &mut Claude, turn: &Turn, expected: &str) -> io::Result<()> {
    let (events, status) = collect(claude, turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    assert!(events.into_iter().any(|event| matches!(event,
        ProviderEvent::TextCompleted { text, .. } if text == expected
    )));
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node on PATH"]
async fn correlates_parallel_approvals_and_questions() -> io::Result<()> {
    let cwd = tempfile::tempdir()?;
    let mut claude = connect(cwd.path()).await?;
    let thread = new_thread(&mut claude, cwd.path()).await?;
    let turn = start(&mut claude, &thread, "interactive").await?;
    let interact = timeout(EVENT_TIMEOUT, async {
        let ProviderEvent::ApprovalRequested { id: decline, .. } = claude.next_event().await?
        else {
            return Err(io::Error::other("expected approval"));
        };
        let ProviderEvent::ApprovalRequested { id: accept, .. } = claude.next_event().await? else {
            return Err(io::Error::other("expected second approval"));
        };
        let ProviderEvent::Questions { id, questions, .. } = claude.next_event().await? else {
            return Err(io::Error::other("expected questions"));
        };
        assert_eq!(questions[0]["multiSelect"], true);
        claude
            .answer_questions(&id, json!({"0": {"answers": ["A", "B"]}}))
            .await?;
        claude.respond_to_approval(&accept, true).await?;
        claude.respond_to_approval(&accept, true).await?;
        claude.respond_to_approval(&decline, false).await
    })
    .await
    .map_err(io::Error::other)?;
    interact?;
    assert_reply(&mut claude, &turn, "decisions correlated").await?;
    claude.shutdown().await
}

#[tokio::test]
#[ignore = "requires Node on PATH"]
async fn cancelling_a_read_and_interrupting_keeps_the_transcript_reusable() -> io::Result<()> {
    let cwd = tempfile::tempdir()?;
    let mut claude = connect(cwd.path()).await?;
    let thread = new_thread(&mut claude, cwd.path()).await?;
    let turn = timeout(Duration::from_secs(1), start(&mut claude, &thread, "hold"))
        .await
        .map_err(io::Error::other)??;
    assert!(matches!(
        timeout(EVENT_TIMEOUT, claude.next_event())
            .await
            .map_err(io::Error::other)??,
        ProviderEvent::ApprovalRequested { .. }
    ));
    assert!(
        timeout(Duration::from_millis(100), claude.next_event())
            .await
            .is_err()
    );
    claude.interrupt_turn(&turn).await?;
    claude.interrupt_turn(&turn).await?;
    let (events, status) = collect(&mut claude, &turn).await?;
    assert_eq!(status, TurnStatus::Interrupted);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::ApprovalResolved(_)))
    );

    let follow_up = start(&mut claude, &thread, "follow up").await?;
    assert_reply(&mut claude, &follow_up, "hold / follow up").await?;
    claude.shutdown().await
}

#[tokio::test]
#[ignore = "requires Node on PATH"]
async fn eof_includes_stderr_tail_and_resume_failures_are_explicit() -> io::Result<()> {
    let cwd = tempfile::tempdir()?;
    let mut claude = connect(cwd.path()).await?;
    let thread = new_thread(&mut claude, cwd.path()).await?;
    let failed = start(&mut claude, &thread, "crash").await?;
    let (_, status) = collect(&mut claude, &failed).await?;
    let TurnStatus::Failed {
        message: Some(message),
    } = status
    else {
        return Err(io::Error::other("expected failure with stderr"));
    };
    assert!(message.contains("fixture died before result"));
    assert!(message.contains("23"));
    assert!(message.len() < 9 * 1024);
    assert!(claude.next_event().await.is_err());
    claude.shutdown().await?;

    let mut claude = connect(cwd.path()).await?;
    let missing = Uuid::new_v4().to_string();
    claude
        .open_thread(ThreadRequest::Resume {
            thread_id: &missing,
        })
        .await?;
    let turn = start(&mut claude, &missing, "missing resume").await?;
    assert_eq!(
        collect(&mut claude, &turn).await?.1,
        TurnStatus::Failed {
            message: Some("fixture resume transcript not found".into())
        },
    );
    claude
        .open_thread(ThreadRequest::Resume { thread_id: &thread })
        .await?;
    let recovered = start(&mut claude, &thread, "recover").await?;
    assert_reply(&mut claude, &recovered, "crash / recover").await?;

    let malformed = start(&mut claude, &thread, "malformed").await?;
    assert!(matches!(
        collect(&mut claude, &malformed).await?.1,
        TurnStatus::Failed { .. }
    ));
    claude.shutdown().await
}

#[tokio::test]
#[ignore = "requires Node on PATH"]
async fn stop_deadline_reaps_a_sidecar_and_its_descendant() -> io::Result<()> {
    let cwd = tempfile::tempdir()?;
    let mut claude = connect(cwd.path()).await?;
    let thread = new_thread(&mut claude, cwd.path()).await?;
    let turn = start(&mut claude, &thread, "hang").await?;
    let heartbeat = cwd.path().join("heartbeat");
    timeout(Duration::from_secs(3), async {
        while !heartbeat.is_file() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(io::Error::other)?;

    claude.interrupt_turn(&turn).await?;
    assert_eq!(
        collect(&mut claude, &turn).await?.1,
        TurnStatus::Interrupted
    );
    let stopped = std::fs::metadata(&heartbeat)?.len();
    sleep(Duration::from_millis(200)).await;
    assert_eq!(std::fs::metadata(heartbeat)?.len(), stopped);
    assert!(claude.next_event().await.is_err());
    claude.shutdown().await
}

#[cfg(windows)]
#[test]
fn resolves_the_native_or_legacy_entry_beside_a_windows_launcher() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let shim = dir.path().join("claude.cmd");
    let package = dir.path().join("node_modules/@anthropic-ai/claude-code");
    std::fs::create_dir_all(package.join("bin"))?;
    let script = package.join("cli.js");
    std::fs::write(&script, [])?;
    assert_eq!(sdk_executable(&shim)?, script);
    let native = package.join("bin/claude.exe");
    std::fs::write(&native, [])?;
    assert_eq!(sdk_executable(&shim)?, native);
    Ok(())
}

#[tokio::test]
async fn missing_runtime_cli_and_missing_sidecar_dependency_have_distinct_snapshots()
-> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cli = tmp.path().join("external.mjs");
    let mut runtime = ProviderRuntime::default();
    let config = Config {
        claude_path: Some(cli.clone()),
        node_path: Some(tmp.path().join("missing-node")),
        ..fixture()
    };
    let error = Claude::probe(&config, tmp.path(), &mut runtime)
        .await
        .expect_err("missing CLI");
    assert!(error.to_string().contains("external.mjs"));
    assert!(runtime.resolved_path.is_none());
    std::fs::write(&cli, [])?;
    let error = Claude::probe(&config, tmp.path(), &mut runtime)
        .await
        .expect_err("missing dependency");
    assert!(error.to_string().contains("missing-node"));
    assert_eq!(runtime.resolved_path.as_ref(), Some(&cli));
    Ok(())
}
