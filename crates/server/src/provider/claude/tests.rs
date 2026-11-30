use std::time::Duration;

use serde_json::json;
use t3coder_core::orchestration::{ActivityStatus, TokenUsage, TurnOptions};
use tokio::time::{sleep, timeout};

use super::*;

const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

fn fixture() -> Config {
    Config {
        claude_path: Some(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/provider/claude/fixtures/sidecar.mjs"),
        ),
        sidecar_path: Some(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/provider/claude/fixtures/sidecar.mjs"),
        ),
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
#[ignore = "requires Node on PATH"]
async fn probes_runtime_status_and_only_advertises_declared_model_options() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let cwd = directory.path();
    let mut runtime = ProviderRuntime::default();
    let config = fixture();
    let models = Claude::probe(&config, cwd, &mut runtime).await?;
    assert_eq!(runtime.resolved_path, config.claude_path);
    assert!(runtime.version.is_some());
    assert_eq!(models.len(), 2);
    assert!(models[0].is_default);
    assert_eq!(models[0].reasoning_efforts, ["low", "xhigh", "max"]);
    assert_eq!(models[0].default_reasoning_effort.as_deref(), Some("xhigh"));
    assert!(models[1].reasoning_efforts.is_empty());
    assert!(models[1].supports_fast);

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
                output_tokens: 5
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
    assert!(matches!(first_event, ProviderEvent::TextDelta { .. }));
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
