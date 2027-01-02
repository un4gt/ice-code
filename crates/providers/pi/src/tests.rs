use std::{fs, path::Path, time::Duration};

use ice::orchestration::{ActivityStatus, TokenUsage, TurnOptions};
use serde_json::{Value, json};

use super::*;

const INSTANCE: &str = "pi/测试";
const IMAGE_MODEL: &str = "group%2Fregion/beta";
const TEXT_MODEL: &str = "group/region/beta";

struct Fixture {
    directory: tempfile::TempDir,
    config: Config,
}

impl Fixture {
    fn new() -> io::Result<Self> {
        let directory = tempfile::Builder::new().prefix("ice Pi 中文 ").tempdir()?;
        let root = directory.path();
        let agent_dir = root.join("Pi 数据");
        fs::create_dir(&agent_dir)?;
        #[cfg(windows)]
        let binary_path = {
            let script =
                root.join("node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js");
            let parent = script
                .parent()
                .ok_or_else(|| io::Error::other("Expected a fixture parent directory"))?;
            fs::create_dir_all(parent)?;
            fs::write(script, include_str!("fixture.js"))?;
            let shim = root.join("pi.cmd");
            fs::write(
                &shim,
                br#"@ECHO off
SET "dp0=%~dp0"
"node" "%dp0%\node_modules\@earendil-works\pi-coding-agent\dist\bundle\cli.js" %*
"#,
            )?;
            shim
        };
        #[cfg(unix)]
        let binary_path = {
            use std::os::unix::fs::PermissionsExt;
            let script = root.join("pi");
            fs::write(&script, include_str!("fixture.js"))?;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
            script
        };
        let config = Config {
            binary_path,
            agent_dir: Some(agent_dir),
            env: [(
                "ICE_PI_FIXTURE_LOG".into(),
                root.join("wire.jsonl").to_string_lossy().into_owned(),
            )]
            .into(),
            ..Config::default()
        };
        Ok(Self { directory, config })
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    async fn connect(&self) -> io::Result<Pi> {
        Pi::connect(&self.config, self.root(), self.root(), INSTANCE).await
    }

    async fn fresh(&self) -> io::Result<(Pi, String)> {
        let mut pi = self.connect().await?;
        let id = pi
            .open_thread(ThreadRequest::New {
                cwd: self.root(),
                model: None,
            })
            .await?;
        Ok((pi, id))
    }

    fn wire(&self) -> io::Result<Vec<Value>> {
        fs::read_to_string(self.root().join("wire.jsonl"))?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }
}

fn full_access() -> TurnOptions {
    TurnOptions {
        permissions: Some(PermissionMode::FullAccess),
        ..TurnOptions::default()
    }
}

async fn start(pi: &mut Pi, id: &str, text: &str) -> io::Result<Turn> {
    start_with(pi, id, text, Some(PermissionMode::FullAccess)).await
}

async fn start_with(
    pi: &mut Pi,
    id: &str,
    text: &str,
    permissions: Option<PermissionMode>,
) -> io::Result<Turn> {
    let options = TurnOptions {
        permissions,
        ..Default::default()
    };
    pi.start_turn(TurnRequest {
        thread_id: id,
        text,
        model: None,
        files: &[],
        workspace: None,
        options: &options,
        output_instructions: None,
        context: &[],
    })
    .await
}

async fn next(pi: &mut Pi) -> io::Result<ProviderEvent> {
    timeout(Duration::from_secs(7), pi.next_event())
        .await
        .map_err(|_| timed_out("fixture event"))?
}

async fn terminal(pi: &mut Pi, turn: &Turn) -> io::Result<(Vec<ProviderEvent>, TurnStatus)> {
    let mut events = Vec::new();
    loop {
        let event = next(pi).await?;
        if let ProviderEvent::TurnFinished {
            turn: finished,
            status,
        } = event
        {
            assert_eq!(finished, *turn);
            return Ok((events, status));
        }
        events.push(event);
    }
}

#[tokio::test]
async fn tool_policy_checks_origin_and_scopes_decisions_to_one_turn() -> io::Result<()> {
    use PermissionMode::{AutoAcceptEdits, FullAccess, Supervised};
    let fixture = Fixture::new()?;
    let (mut pi, thread) = fixture.fresh().await?;
    let mut previous = None;
    for (mode, command, decision) in [
        (Supervised, "tool:read", None),
        (Supervised, "tool:tool_search", None),
        (Supervised, "tool:tool_search:extension", Some(false)),
        (Supervised, "tool:edit", Some(true)),
        (AutoAcceptEdits, "tool:edit", None),
        (AutoAcceptEdits, "tool:write:extension", Some(false)),
        (AutoAcceptEdits, "tool:bash", Some(false)),
        (FullAccess, "tool:bash", None),
        (Supervised, "tool:bash", Some(false)),
    ] {
        let turn = start_with(&mut pi, &thread, command, Some(mode)).await?;
        if let Some(approved) = decision {
            let ProviderEvent::ApprovalRequested { id, prompt, .. } = next(&mut pi).await? else {
                return Err(io::Error::other(format!("Missing approval for {command}")));
            };
            assert!(
                prompt
                    .reason
                    .as_deref()
                    .is_some_and(|text| text.contains("echo fixture"))
            );
            if let Some(previous) = previous.as_ref() {
                pi.respond_to_approval(previous, true).await?;
            }
            assert!(
                pi.answer_questions(&id, json!({"answer":{"answers":["Yes"]}}))
                    .await
                    .is_err()
            );
            pi.respond_to_approval(&id, approved).await?;
            previous = Some(id);
        }
        assert_eq!(terminal(&mut pi, &turn).await?.1, TurnStatus::Completed);
        let wire = fixture.wire()?;
        let event = wire
            .iter()
            .rev()
            .find(|entry| entry["type"] == "tool_decision")
            .ok_or_else(|| io::Error::other("No tool decision"))?;
        assert_eq!(event["blocked"], decision == Some(false), "{command}");
    }
    pi.shutdown().await
}

#[tokio::test]
async fn restricted_turns_do_not_send_prompts_without_the_permission_hook() -> io::Result<()> {
    let mut fixture = Fixture::new()?;
    fixture
        .config
        .env
        .insert("ICE_PI_FIXTURE_SKIP_EXTENSION".into(), "1".into());
    let (mut pi, id) = fixture.fresh().await?;
    for mode in [
        None,
        Some(PermissionMode::Supervised),
        Some(PermissionMode::AutoAcceptEdits),
    ] {
        let error = start_with(&mut pi, &id, "blocked", mode)
            .await
            .expect_err("missing hook");
        assert!(error.to_string().contains("permissions extension"));
    }
    assert!(
        !fixture
            .wire()?
            .iter()
            .any(|frame| frame["type"] == "prompt")
    );
    pi.shutdown().await
}

#[tokio::test]
async fn workspace_skill_and_compaction_use_pi_controls() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::write(
        fixture.root().join("SKILL.md"),
        "---\nname: guide\n---\nFollow this guide.",
    )?;
    let inventory = Pi::inventory(&fixture.config, fixture.root()).await?;
    assert_eq!(inventory.skills[0].name, "guide");
    assert_eq!(inventory.slash_commands.len(), 2);
    let (mut pi, id) = fixture.fresh().await?;
    let prompt = pi.skill_prompt("See $guide").await?;
    assert!(prompt.contains("Follow this guide.") && !prompt.contains("---"));
    assert_eq!(
        pi.context_usage(&id).map(|usage| usage.used_tokens),
        Some(0)
    );
    let turn = start(&mut pi, &id, "/compact retain decisions").await?;
    let (events, status) = terminal(&mut pi, &turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    assert!(pi.context_usage(&id).is_none());
    let compactions: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::Activity { item, .. }
                if item.kind == ice::orchestration::ActivityKind::Compaction =>
            {
                Some((item.id.as_str(), item.status))
            }
            _ => None,
        })
        .collect();
    assert_eq!(compactions.len(), 2);
    assert_eq!(compactions[0].0, compactions[1].0);
    assert_eq!(
        compactions[0].1,
        ice::orchestration::ActivityStatus::Running
    );
    assert_eq!(
        compactions[1].1,
        ice::orchestration::ActivityStatus::Completed
    );
    assert!(
        fixture
            .wire()?
            .iter()
            .any(|frame| frame["customInstructions"] == "retain decisions")
    );
    pi.shutdown().await
}

#[tokio::test]
async fn probes_usable_models_with_exact_thinking_levels() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut runtime = ice::provider::ProviderRuntime::default();
    let models = Pi::probe(&fixture.config, fixture.root(), &mut runtime).await?;
    assert!(runtime.resolved_path.is_some_and(|path| path.is_file()));
    assert_eq!(runtime.version.as_deref(), Some("1.7.3"));
    assert_eq!(models.len(), 4);
    assert_eq!(models[0].slug, "default");
    assert!(models[0].is_default);
    assert_eq!(models[1].slug, IMAGE_MODEL);
    assert_eq!(
        models[1]
            .fast_service_tier
            .as_ref()
            .map(|tier| tier.id.as_str()),
        Some("priority")
    );
    assert_eq!(models[1].reasoning_efforts, ["low", "xhigh", "max"]);
    assert_eq!(models[2].slug, TEXT_MODEL);
    assert!(!models[2].supports_fast);
    assert!(models[2].reasoning_efforts.is_empty());
    let wire = fixture.wire()?;
    assert_eq!(
        wire.iter()
            .filter_map(|entry| entry["type"].as_str())
            .collect::<Vec<_>>(),
        ["launch", "get_state", "get_available_models"]
    );
    assert!(!fixture.root().join("providers").exists());

    let mut config = fixture.config.clone();
    config
        .env
        .insert("ICE_PI_FIXTURE_VERSION".into(), "unknown".into());
    let mut runtime = Default::default();
    assert_eq!(
        Pi::probe(&config, fixture.root(), &mut runtime)
            .await?
            .len(),
        4
    );
    assert!(runtime.version.is_none());
    config
        .env
        .insert("ICE_PI_FIXTURE_INVALID_MODELS".into(), "1".into());
    let error = Pi::probe(&config, fixture.root(), &mut Default::default())
        .await
        .expect_err("invalid model payload");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    config.env.remove("ICE_PI_FIXTURE_INVALID_MODELS");
    config.env.insert("ICE_PI_FIXTURE_EMPTY".into(), "1".into());
    assert!(
        Pi::probe(&config, fixture.root(), &mut Default::default())
            .await?
            .is_empty()
    );
    config
        .env
        .insert("ICE_PI_FIXTURE_VERSION".into(), "1.5.2".into());
    let error = Pi::probe(&config, fixture.root(), &mut Default::default())
        .await
        .expect_err("old Pi is rejected");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    config.launch_args = vec!["--session".into(), "external.jsonl".into()];
    let error = Pi::probe(&config, fixture.root(), &mut Default::default())
        .await
        .expect_err("session flags are reserved");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    Ok(())
}

#[tokio::test]
async fn switches_service_tier_without_changing_pi_thinking() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let (mut pi, thread) = fixture.fresh().await?;
    for speed in [ModelSpeed::Fast, ModelSpeed::Standard] {
        let options = TurnOptions {
            speed: Some(speed),
            // The fixture resets thinking to xhigh when switching models.
            reasoning_effort: Some("low".into()),
            ..full_access()
        };
        let turn = pi
            .start_turn(TurnRequest {
                thread_id: &thread,
                text: "handled",
                files: &[],
                model: Some(IMAGE_MODEL),
                workspace: None,
                options: &options,
                output_instructions: None,
                context: &[],
            })
            .await?;
        terminal(&mut pi, &turn).await?;
    }
    let bodies: Vec<_> = fixture
        .wire()?
        .into_iter()
        .filter(|entry| entry["type"] == "provider_request")
        .map(|entry| entry["body"].clone())
        .collect();
    assert_eq!(
        bodies,
        [
            json!({"reasoning":"low", "service_tier":"priority"}),
            json!({"reasoning":"low"})
        ]
    );
    pi.shutdown().await
}

#[tokio::test]
async fn delivers_questions_before_prompt_ack_and_reconciles_streamed_items() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let (mut pi, id) = fixture.fresh().await?;
    let image = fixture.root().join("图片.png");
    image::RgbImage::new(1, 1)
        .save(&image)
        .map_err(io::Error::other)?;
    let files = [FileInput {
        path: image,
        image: true,
    }];
    let mut options = full_access();
    options.reasoning_effort = Some("max".into());
    let request = TurnRequest {
        thread_id: &id,
        text: "interact",
        files: &files,
        model: Some(IMAGE_MODEL),
        workspace: Some(fixture.root()),
        options: &options,
        output_instructions: None,
        context: &[],
    };
    let denied = TurnRequest {
        options: &TurnOptions {
            permissions: Some(PermissionMode::Auto),
            ..TurnOptions::default()
        },
        ..request
    };
    assert_eq!(
        pi.start_turn(denied)
            .await
            .expect_err("unsupported permission")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let text_only = TurnRequest {
        model: Some(TEXT_MODEL),
        options: &full_access(),
        ..request
    };
    assert_eq!(
        pi.start_turn(text_only)
            .await
            .expect_err("text model only")
            .kind(),
        io::ErrorKind::Unsupported
    );
    let turn = timeout(Duration::from_secs(3), pi.start_turn(request))
        .await
        .map_err(io::Error::other)??;
    for (native, answer) in [
        ("input", ""),
        ("select", "乙"),
        ("editor", "第一行\n第二行"),
    ] {
        let ProviderEvent::Questions {
            turn: current,
            id,
            questions,
        } = next(&mut pi).await?
        else {
            return Err(io::Error::other(
                "Expected an extension question before prompt ACK",
            ));
        };
        assert_eq!(turn, current);
        assert_eq!(id, ui::scoped_id(&turn, native));
        assert_eq!(questions[0]["id"], "answer");
        let answers = json!({"answer":{"answers":[answer]}});
        pi.answer_questions(&id, answers.clone()).await?;
        pi.answer_questions(&id, answers).await?;
        if native == "input" {
            let ProviderEvent::ApprovalRequested { id, prompt, .. } = next(&mut pi).await? else {
                return Err(io::Error::other("Expected a Pi extension confirmation"));
            };
            assert_eq!(id, ui::scoped_id(&turn, "confirm"));
            assert_eq!(prompt.reason.as_deref(), Some("确认回答"));
            pi.respond_to_approval(&id, false).await?;
        }
    }
    assert!(
        matches!(next(&mut pi).await?, ProviderEvent::Questions { id, .. } if id == ui::scoped_id(&turn, "timeout"))
    );
    assert!(
        timeout(Duration::from_millis(20), pi.next_event())
            .await
            .is_err()
    );
    assert_eq!(
        next(&mut pi).await?,
        ProviderEvent::ApprovalResolved(ui::scoped_id(&turn, "timeout"))
    );
    let (events, status) = terminal(&mut pi, &turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    let usage = pi.context_usage(&id).expect("Pi session stats");
    assert_eq!(
        (usage.used_tokens, usage.max_tokens),
        (321, Some(1_000_000))
    );
    assert!(pi.context_usage("other-session").is_none());
    let deltas: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta { item_id, delta, .. } => Some((item_id, delta.as_str())),
            _ => None,
        })
        .collect();
    let completed: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextCompleted { item_id, text, .. } => Some((item_id, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, [(completed[0].0, "片\u{2028}段\u{2029}")]);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].1, "最终答复");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ProviderEvent::Usage { .. }))
            .count(),
        1
    );
    let expected_usage = TokenUsage {
        input_tokens: 10,
        cached_input_tokens: 2,
        cache_creation_tokens: 1,
        output_tokens: 3,
        reasoning_tokens: 0,
    };
    assert!(events.iter().any(
        |event| matches!(event, ProviderEvent::Usage { last, .. } if *last == expected_usage)
    ));
    assert!(events.iter().any(|event| matches!(event, ProviderEvent::Activity { item, .. } if item.status == ActivityStatus::Completed && item.detail.as_deref() == Some("-旧\n+新"))));
    assert!(events.iter().any(|event| matches!(event, ProviderEvent::Activity { item, .. } if item.status == ActivityStatus::Completed && item.detail.as_deref() == Some("完整思考"))));
    assert!(
        timeout(Duration::from_millis(80), pi.next_event())
            .await
            .is_err()
    );
    let wire = fixture.wire()?;
    assert_eq!(
        wire.iter()
            .filter(|message| message["type"] == "extension_ui_response")
            .count(),
        5
    );
    pi.shutdown().await
}

#[tokio::test]
async fn settles_handled_failed_and_steered_turns_in_order() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let (mut pi, id) = fixture.fresh().await?;
    let turn = start(&mut pi, &id, "handled").await?;
    let (events, status) = terminal(&mut pi, &turn).await?;
    assert!(events.is_empty());
    assert_eq!(status, TurnStatus::Completed);

    for text in ["reject", "error"] {
        let turn = start(&mut pi, &id, text).await?;
        let (_, status) = terminal(&mut pi, &turn).await?;
        assert!(
            matches!(status, TurnStatus::Failed { message: Some(ref message) } if !message.contains("private-fixture-token"))
        );
    }

    let turn = start(&mut pi, &id, "retry").await?;
    let (events, status) = terminal(&mut pi, &turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    assert!(events.iter().any(
        |event| matches!(event, ProviderEvent::TextCompleted { text, .. } if text == "重试完成")
    ));

    let turn = start(&mut pi, &id, "steering").await?;
    assert!(matches!(
        next(&mut pi).await?,
        ProviderEvent::Activity { .. }
    ));
    pi.steer_turn(&turn, "first", "重复消息", &[]).await?;
    pi.steer_turn(&turn, "second", "重复消息", &[]).await?;
    let (events, status) = terminal(&mut pi, &turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    assert!(events.iter().any(|event| matches!(event, ProviderEvent::TextCompleted { text, .. } if text == "已收到两次转向")));
    pi.shutdown().await
}

#[actix_web::test]
#[ignore = "需要通过 ICE_TEST_PI_BIN 指定隔离的 Pi 1.6.1"]
async fn real_pi_rpc_discovers_models_and_restores_context() -> io::Result<()> {
    use actix_web::{App, HttpResponse, HttpServer, web};
    use std::net::TcpListener;

    let binary_path = std::env::var_os("ICE_TEST_PI_BIN").ok_or_else(|| {
        io::Error::other("Set ICE_TEST_PI_BIN to the Pi 1.6.1 executable or npm shim")
    })?;
    let root = tempfile::Builder::new().prefix("ice 原生 Pi ").tempdir()?;
    let agent_dir = root.path().join("代理配置");
    fs::create_dir(&agent_dir)?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let base_url = format!("http://{}/v1", listener.local_addr()?);
    let server = HttpServer::new(|| {
        App::new().route("/v1/chat/completions", web::post().to(|body: web::Json<Value>| async move {
            let messages = body["messages"].to_string();
            let expected_tier = if messages.contains("native-next") { Value::Null } else { json!("priority") };
            if body["service_tier"] != expected_tier {
                return HttpResponse::BadRequest().body("Unexpected service tier at the local model endpoint");
            }
            let text = if messages.contains("native-first") && messages.contains("native-next") {
                "真正恢复"
            } else {
                "原生首轮"
            };
            let chunk = |delta: Value, stop: Value| json!({
                "id":"pi-fixture", "object":"chat.completion.chunk", "created":0, "model":"smoke",
                "choices":[{"index":0, "delta":delta, "finish_reason":stop}],
            });
            let last = body["messages"].as_array().and_then(|messages| messages.last());
            let prompt = last.filter(|m| m["role"] == "user").map(|m| m["content"].to_string()).unwrap_or_default();
            let (delta, stop) = if prompt.contains("native-write") {
                let args = json!({"path":"approval.txt", "content":"approved"});
                (json!({"role":"assistant","tool_calls":[{"index":0,"id":"call_write","type":"function",
                    "function":{"name":"write","arguments":args.to_string()}}]}), "tool_calls")
            } else {
                (json!({"role":"assistant","content":text}), "stop")
            };
            HttpResponse::Ok().content_type("text/event-stream").body(format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                chunk(delta, Value::Null),
                chunk(json!({}), json!(stop)),
            ))
        }))
    }).workers(1).listen(listener)?.run();
    let handle = server.handle();
    let serving = tokio::spawn(server);

    let catalog_extension = root.path().join("fixture-catalog.ts");
    let catalog = json!({
        "baseUrl":base_url, "api":"openai-completions", "apiKey":"local-fixture",
        "models":[{"id":"smoke", "name":"Local fixture", "reasoning":false, "input":["text"], "contextWindow":16384, "maxTokens":1024,
                   "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}, "serviceTiers":[{"id":"priority"}]}]
    });
    fs::write(
        &catalog_extension,
        format!(r#"export default (pi) => {{ pi.registerProvider("ice-fixture", {catalog}); }};"#),
    )?;
    let mut config = Config {
        binary_path: binary_path.into(),
        agent_dir: Some(agent_dir),
        launch_args: [
            "--provider",
            "ice-fixture",
            "--model",
            "smoke",
            "--no-extensions",
            "--no-mcp",
            "--tools",
            "write",
            "--no-approve",
            "--offline",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        ..Config::default()
    };
    config.launch_args.extend([
        "-e".into(),
        catalog_extension.to_string_lossy().into_owned(),
    ]);
    let cwd = root.path();
    let result = async {
        let models = Pi::probe(&config, cwd, &mut Default::default()).await?;
        assert!(models.iter().any(|model| model.slug == "ice-fixture/smoke"
            && model.supports_fast
            && model.reasoning_efforts.is_empty()));
        let mut pi = Pi::connect(&config, cwd, cwd, INSTANCE).await?;
        let thread = pi
            .open_thread(ThreadRequest::New { cwd, model: None })
            .await?;
        let initial = pi.context_usage(&thread).expect("initial native Pi stats");
        assert_eq!((initial.used_tokens, initial.max_tokens), (0, Some(16384)));
        let options = TurnOptions {
            speed: Some(ModelSpeed::Fast),
            ..full_access()
        };
        let turn = pi
            .start_turn(TurnRequest {
                thread_id: &thread,
                text: "native-first",
                model: None,
                files: &[],
                workspace: None,
                options: &options,
                output_instructions: None,
                context: &[],
            })
            .await?;
        let (events, status) = terminal(&mut pi, &turn).await?;
        assert_eq!(status, TurnStatus::Completed);
        assert!(events.iter().any(
            |event| matches!(event, ProviderEvent::TextCompleted { text, .. } if text == "原生首轮")
        ));
        let usage = pi.context_usage(&thread).cloned().expect("native Pi stats");
        assert_eq!(usage.max_tokens, Some(16384));
        pi.shutdown().await?;

        let mut resumed = Pi::connect(&config, cwd, cwd, INSTANCE).await?;
        assert_eq!(
            resumed
                .open_thread(ThreadRequest::Resume { thread_id: &thread })
                .await?,
            thread
        );
        assert_eq!(resumed.context_usage(&thread), Some(&usage));
        let turn = start(&mut resumed, &thread, "native-next").await?;
        let (events, status) = terminal(&mut resumed, &turn).await?;
        assert_eq!(status, TurnStatus::Completed);
        assert!(events.iter().any(
            |event| matches!(event, ProviderEvent::TextCompleted { text, .. } if text == "真正恢复")
        ));
        let file = cwd.join("approval.txt");
        for (mode, decision) in [
            (None, Some(false)),
            (Some(PermissionMode::AutoAcceptEdits), None),
            (Some(PermissionMode::FullAccess), None),
            (Some(PermissionMode::Supervised), Some(true)),
        ] {
            let turn = start_with(&mut resumed, &thread, "native-write", mode).await?;
            let mut asked = false;
            loop {
                match next(&mut resumed).await? {
                    ProviderEvent::ApprovalRequested { id, prompt, .. } => {
                        assert!(!asked && !file.exists());
                        assert_eq!(prompt.kind, ice::orchestration::ApprovalKind::FileChange);
                        assert!(
                            prompt
                                .reason
                                .as_deref()
                                .is_some_and(|reason| reason.contains("approval.txt"))
                        );
                        let approved = decision
                            .ok_or_else(|| io::Error::other("Unexpected write approval"))?;
                        resumed.respond_to_approval(&id, approved).await?;
                        asked = true;
                    }
                    ProviderEvent::TurnFinished {
                        turn: current,
                        status,
                    } => {
                        assert_eq!(current, turn);
                        assert_eq!(status, TurnStatus::Completed);
                        break;
                    }
                    _ => {}
                }
            }
            assert_eq!(asked, decision.is_some());
            if decision == Some(false) {
                assert!(!file.exists());
            } else {
                assert_eq!(fs::read_to_string(&file)?, "approved");
                fs::remove_file(&file)?;
            }
        }
        resumed.shutdown().await
    }
    .await;
    handle.stop(false).await;
    serving.await.map_err(io::Error::other)??;
    result
}

#[tokio::test]
async fn cancels_a_hung_process_tree_and_recovers_the_native_file() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let (mut pi, id) = fixture.fresh().await?;
    let turn = start(&mut pi, &id, "persist").await?;
    assert_eq!(terminal(&mut pi, &turn).await?.1, TurnStatus::Completed);

    let mut contender = fixture.connect().await?;
    let error = contender
        .open_thread(ThreadRequest::Resume { thread_id: &id })
        .await
        .expect_err("active session lease");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    contender.shutdown().await?;

    let turn = start(&mut pi, &id, "hang").await?;
    assert!(matches!(
        next(&mut pi).await?,
        ProviderEvent::ApprovalRequested { .. }
    ));
    assert!(
        timeout(Duration::from_millis(30), pi.next_event())
            .await
            .is_err()
    );
    pi.interrupt_turn(&turn).await?;
    let (events, status) = terminal(&mut pi, &turn).await?;
    assert_eq!(status, TurnStatus::Interrupted);
    assert!(
        events.contains(&ProviderEvent::ApprovalResolved(ui::scoped_id(
            &turn, "stop"
        )))
    );
    assert_eq!(
        pi.next_event().await.expect_err("closed transport").kind(),
        io::ErrorKind::BrokenPipe
    );
    let wire = fixture.wire()?;
    let kinds: Vec<_> = wire
        .iter()
        .filter_map(|line| line["type"].as_str())
        .collect();
    assert!(kinds.ends_with(&["clear_queue", "abort", "extension_ui_response"]));
    #[cfg(windows)]
    {
        let ids = wire
            .iter()
            .find(|line| line["type"] == "pids")
            .ok_or_else(|| io::Error::other("Fixture did not report its process tree"))?;
        for id in ids["ids"].as_array().into_iter().flatten() {
            wait_for_process_exit(serde_json::from_value(id.clone())?).await?;
        }
    }
    pi.shutdown().await?;

    let mut recovered = fixture.connect().await?;
    assert_eq!(
        recovered
            .open_thread(ThreadRequest::Resume { thread_id: &id })
            .await?,
        id
    );
    let turn = start(&mut recovered, &id, "resumed").await?;
    let (events, status) = terminal(&mut recovered, &turn).await?;
    assert_eq!(status, TurnStatus::Completed);
    assert!(events.iter().any(|event| matches!(event, ProviderEvent::TextCompleted { text, .. } if text == "从原生会话恢复")));
    recovered.shutdown().await
}

#[tokio::test]
async fn resumes_an_external_session_in_place_but_rejects_escape_and_replacement() -> io::Result<()>
{
    let mut fixture = Fixture::new()?;
    let directory = fixture.root().join("external-store");
    fixture.config.env.insert(
        "PI_CODING_AGENT_SESSION_DIR".into(),
        directory.to_string_lossy().into_owned(),
    );
    let relative = PathBuf::from("--project--/record.jsonl");
    let file = directory.join(&relative);
    fs::create_dir_all(directory.join("--project--"))?;
    let native = Uuid::new_v4();
    let header = json!({"type":"session", "id":native, "cwd":fixture.root()});
    fs::write(&file, format!("{header}\n"))?;
    let mut pi = fixture.connect().await?;
    let id = serde_json::to_string(&external::ExternalSession {
        id: native,
        external: relative.clone(),
    })?;
    for reference in [
        external::ExternalSession {
            id: native,
            external: PathBuf::from("../record.jsonl"),
        },
        external::ExternalSession {
            id: native,
            external: file.clone(),
        },
        external::ExternalSession {
            id: Uuid::new_v4(),
            external: relative.clone(),
        },
    ] {
        let thread_id = serde_json::to_string(&reference)?;
        assert!(
            pi.open_thread(ThreadRequest::Resume {
                thread_id: &thread_id
            })
            .await
            .is_err()
        );
    }
    assert_eq!(
        pi.open_thread(ThreadRequest::Resume { thread_id: &id })
            .await?,
        id
    );
    let turn = start(&mut pi, &id, "persist").await?;
    assert_eq!(terminal(&mut pi, &turn).await?.1, TurnStatus::Completed);
    pi.shutdown().await?;
    assert!(fs::read_to_string(file)?.lines().count() > 1);
    assert_eq!(
        fixture
            .wire()?
            .iter()
            .filter(|request| request["type"] == "switch_session")
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn rejects_invalid_native_sessions_and_reports_transport_failure_once() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let (mut pi, id) = fixture.fresh().await?;
    let file: PathBuf = serde_json::from_str::<Value>(&id)?["path"]
        .as_str()
        .ok_or_else(|| invalid("No fixture session path"))?
        .into();
    let turn = start(&mut pi, &id, "persist").await?;
    assert_eq!(terminal(&mut pi, &turn).await?.1, TurnStatus::Completed);
    pi.shutdown().await?;

    let other_cwd = fixture.root().join("其他目录");
    fs::create_dir(&other_cwd)?;
    let mut wrong = Pi::connect(&fixture.config, &other_cwd, fixture.root(), INSTANCE).await?;
    let error = wrong
        .open_thread(ThreadRequest::Resume { thread_id: &id })
        .await
        .expect_err("cwd mismatch");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    wrong.shutdown().await?;

    let mut wrong_instance =
        Pi::connect(&fixture.config, fixture.root(), fixture.root(), "pi/other").await?;
    assert_eq!(
        wrong_instance
            .open_thread(ThreadRequest::Resume { thread_id: &id })
            .await
            .expect_err("instance mismatch")
            .kind(),
        io::ErrorKind::InvalidData
    );
    wrong_instance.shutdown().await?;

    let mut invalid_file = fixture.connect().await?;
    fs::write(&file, "not a session")?;
    assert_eq!(
        invalid_file
            .open_thread(ThreadRequest::Resume { thread_id: &id })
            .await
            .expect_err("corrupt header")
            .kind(),
        io::ErrorKind::InvalidData
    );
    fs::remove_file(file)?;
    assert_eq!(
        invalid_file
            .open_thread(ThreadRequest::Resume { thread_id: &id })
            .await
            .expect_err("missing file")
            .kind(),
        io::ErrorKind::NotFound
    );
    invalid_file.shutdown().await?;

    for mode in ["crash", "oversize"] {
        let (mut pi, id) = fixture.fresh().await?;
        let turn = start(&mut pi, &id, mode).await?;
        assert!(matches!(
            terminal(&mut pi, &turn).await?.1,
            TurnStatus::Failed { .. }
        ));
        assert_eq!(
            pi.next_event().await.expect_err("closed transport").kind(),
            io::ErrorKind::BrokenPipe
        );
    }
    Ok(())
}

#[test]
fn preserves_upstream_error_from_auto_retry_and_message_end() {
    let turn = Turn {
        thread_id: "t".into(),
        turn_id: "r".into(),
    };
    let mut pending = VecDeque::new();
    let mut transcript = events::Transcript::default();
    let upstream = r#"503 {"code":"model_not_found","message":"No available channel for model deepseek-ai/DeepSeek-V4.1-Flash"}"#;
    transcript.observe(
        &turn,
        &json!({
            "type": "auto_retry_end",
            "success": false,
            "attempt": 3,
            "finalError": upstream,
        }),
        &mut pending,
    );
    transcript.observe(
        &turn,
        &json!({
            "type": "agent_end",
            "messages": [{
                "role": "assistant",
                "stopReason": "error",
            }],
        }),
        &mut pending,
    );
    assert_eq!(
        transcript.outcome(),
        TurnStatus::Failed {
            message: Some(upstream.into()),
        }
    );

    let mut second = events::Transcript::default();
    second.observe(
        &turn,
        &json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "stopReason": "error",
                "errorMessage": "429 rate_limit_exceeded",
                "content": [],
            },
        }),
        &mut pending,
    );
    assert_eq!(
        second.outcome(),
        TurnStatus::Failed {
            message: Some("429 rate_limit_exceeded".into()),
        }
    );

    // Structured JSON strips echoed credential fields and redacts secrets inside messages.
    let mut third = events::Transcript::default();
    third.observe(
        &turn,
        &json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "stopReason": "error",
                "errorMessage": r#"401 {"error":{"code":"invalid_api_key","message":"Rejected sk-live-secret123456 at https://alice:hunter2@api.example.com/v1"},"headers":{"x-api-key":"topsecret999"}}"#,
                "content": [],
            },
        }),
        &mut pending,
    );
    let TurnStatus::Failed {
        message: Some(sanitized),
    } = third.outcome()
    else {
        panic!("expected sanitized failure");
    };
    assert!(sanitized.contains("invalid_api_key"), "{sanitized}");
    assert!(!sanitized.contains("sk-live-secret123456"), "{sanitized}");
    assert!(!sanitized.contains("hunter2"), "{sanitized}");
    assert!(!sanitized.contains("topsecret999"), "{sanitized}");

    // Very long plain HTTP error redacts credentials in linear time and caps at 600 bytes.
    let mut fourth = events::Transcript::default();
    let long = format!(
        "502 x-api-key: secret_header_val api_key=secret_query_val {}",
        "a".repeat(200_000)
    );
    fourth.observe(
        &turn,
        &json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "stopReason": "error",
                "errorMessage": long,
                "content": [],
            },
        }),
        &mut pending,
    );
    let TurnStatus::Failed {
        message: Some(capped),
    } = fourth.outcome()
    else {
        panic!("expected capped failure");
    };
    assert!(capped.len() <= 600);
    assert!(!capped.contains("secret_header_val"), "{capped}");
    assert!(!capped.contains("secret_query_val"), "{capped}");
}

#[cfg(windows)]
async fn wait_for_process_exit(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    timeout(Duration::from_secs(2), async {
        loop {
            // OpenProcess returns a non-inherited handle owned by this check.
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if process.is_null() {
                return Ok(());
            }
            let mut code = 0;
            let result = unsafe { GetExitCodeProcess(process, &mut code) };
            unsafe { CloseHandle(process) };
            if result == 0 {
                return Err(io::Error::last_os_error());
            }
            if code != 259 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| timed_out("fixture process tree exit"))?
}
