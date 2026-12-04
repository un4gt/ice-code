use super::super::{
    Provider, ProviderEvent, ThreadRequest, TurnRequest, TurnStatus, registry::ProviderDriver,
};
use super::*;
use ice::{orchestration::TurnOptions, provider::instance::Variable};

fn fixture(root: &Path) -> io::Result<ProviderInstanceConfig> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/provider/antigravity/mock.py");
    let executable = root.join(if cfg!(windows) { "agy.cmd" } else { "agy" });
    #[cfg(windows)]
    fs::write(
        &executable,
        format!("@echo off\r\npython -I -u \"{}\" %*\r\n", script.display()),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::copy(script, &executable)?;
        let content = fs::read(&executable)?;
        fs::write(
            &executable,
            [b"#!/usr/bin/env python3\n".as_slice(), &content].concat(),
        )?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    }
    let mut config = ProviderInstanceConfig::builtin(ProviderDriver::Antigravity);
    config.set_command(executable.to_string_lossy().into_owned());
    Ok(config)
}

#[tokio::test]
async fn default_provider_uses_the_environment_login_and_quota() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let gemini = root.join(".gemini");
    let config = fixture(root)?;
    let mut runtime = ProviderRuntime::default();
    let launch = Launch::prepare_profile_launch(
        &config,
        root,
        "antigravity",
        &mut runtime,
        Some(&gemini),
        ProfileAccess::Run,
    )
    .await?;
    let error = probe_prepared(&launch, root, "antigravity", &mut runtime)
        .await
        .expect_err("missing login");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), "Sign-in required");
    let cmd = launch.acp_command()?;
    let ssh = cmd
        .as_std()
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("SSH_CONNECTION"));
    assert_eq!(
        ssh.and_then(|(_, value)| value),
        std::env::var_os("SSH_CONNECTION").as_deref()
    );
    fs::create_dir_all(gemini.join("antigravity-cli"))?;
    fs::write(
        gemini.join("antigravity-cli/antigravity-oauth-token"),
        "fixture-account",
    )?;
    let models = probe_prepared(&launch, root, "antigravity", &mut runtime).await?;
    assert!(!models.is_empty());
    assert_eq!(runtime.auth, AuthStatus::Authenticated);
    assert!(runtime.environment_auth);
    assert!(runtime.usage_limits.is_some());
    assert!(!gemini.join("antigravity-cli/settings.json").exists());
    assert!(!profile_path(root, "antigravity").exists());
    drop(launch);

    let private = profile_path(root, "antigravity").join("antigravity-acp");
    fs::create_dir_all(&private)?;
    fs::write(private.join("antigravity-oauth-token"), "fixture-account")?;
    for use_environment in [true, false] {
        if !use_environment {
            fs::remove_file(gemini.join("antigravity-cli/antigravity-oauth-token"))?;
        }
        let launch = Launch::prepare_profile_launch(
            &config,
            root,
            "antigravity",
            &mut runtime,
            Some(&gemini),
            ProfileAccess::Run,
        )
        .await?;
        probe_prepared(&launch, root, "antigravity", &mut runtime).await?;
        assert_eq!(runtime.environment_auth, use_environment);
        assert_eq!(runtime.auth, AuthStatus::Authenticated);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires an authenticated agy on PATH with subscription quota support"]
async fn installed_agy_authenticates_a_fresh_ice_profile() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let config = ProviderInstanceConfig::builtin(ProviderDriver::Antigravity);
    let mut runtime = ProviderRuntime::default();
    let models = probe(&config, temp.path(), "antigravity", &mut runtime).await?;
    assert!(!models.is_empty());
    assert_eq!(runtime.auth, AuthStatus::Authenticated);
    assert!(runtime.environment_auth);
    assert!(runtime.usage_limits.is_some(), "{:?}", runtime.usage_status);
    Ok(())
}

#[tokio::test]
async fn account_login_and_quota_are_scoped_to_profile() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut config = fixture(root)?;
    config.instance_settings = Some(Settings {
        environment: vec![
            Variable {
                name: "geMini_apI_Key".into(),
                value: "wrong-key".into(),
                ..Default::default()
            },
            Variable {
                name: "GOOGLE_GEMINI_BASE_URL".into(),
                value: "https://unused.invalid".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let a = Launch::prepare_profile_launch(
        &config,
        root,
        "personal",
        &mut Default::default(),
        Some(&root.join(".gemini")),
        ProfileAccess::Run,
    )
    .await?;
    let b = Launch::prepare_profile_launch(
        &config,
        root,
        "other",
        &mut Default::default(),
        Some(&root.join(".gemini")),
        ProfileAccess::Run,
    )
    .await?;
    assert_ne!(a.profile, b.profile);
    let settings = a.profile.join("antigravity-acp/settings.json");
    fs::write(
        &settings,
        br#"{"existing":true,"auth":{"type":"gemini-api-key","other":1}}"#,
    )?;
    a.prepare_profile()?;
    let stored: Value = serde_json::from_slice(&fs::read(settings)?)?;
    assert_eq!(
        stored,
        json!({"existing":true,"auth":{"type":"oauth-personal","other":1}})
    );
    let mut signed_out = ProviderRuntime::default();
    let error = probe_prepared(&a, root, "personal", &mut signed_out)
        .await
        .expect_err("signed-out Google Account should require sign-in");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    assert_eq!(signed_out.auth, AuthStatus::Unauthenticated);
    assert_eq!(error.to_string(), "Sign-in required");
    let logins = login::Logins::default();
    let flow = logins.start("personal", &a, Some("desktop")).await?;
    assert!(
        logins
            .finish(
                "other",
                &flow.flow,
                Some("fixture-code".into()),
                Some("desktop")
            )
            .await
            .is_err()
    );
    for (owner, value) in [
        ("other-client", "fixture-code"),
        (
            "desktop",
            "https://antigravity.google/oauth-callback?state=wrong&code=fixture",
        ),
    ] {
        assert!(
            logins
                .finish("personal", &flow.flow, Some(value.into()), Some(owner))
                .await
                .is_err()
        );
    }
    logins
        .finish(
            "personal",
            &flow.flow,
            Some("fixture-code".into()),
            Some("desktop"),
        )
        .await?;
    let mut runtime = ProviderRuntime {
        version: Some("1.5.24".into()),
        ..Default::default()
    };
    let models = probe_prepared(&a, root, "personal", &mut runtime).await?;
    assert_eq!(models[0].slug, "fixture-model");
    assert_eq!(models[0].reasoning_efforts, ["low", "high"]);
    assert_eq!(models[1].reasoning_efforts, ["medium"]);
    let limits = runtime
        .usage_limits
        .ok_or_else(|| io::Error::other("Expected subscription quota"))?;
    assert_eq!(
        limits
            .windows
            .iter()
            .map(|w| (100.0 - w.used_percent).round() as u8)
            .collect::<Vec<_>>(),
        [28, 77, 100, 100]
    );
    assert!(limits.windows[2..].iter().all(|w| w.resets_at.is_none()));
    assert!(usage::read(&b).await.is_err());
    let mut acp = acp::Acp::connect(&a.config(), root, root, "personal").await?;
    acp.logout().await?;
    acp.shutdown().await?;
    assert!(usage::read(&a).await.is_err());
    Ok(())
}

#[tokio::test]
async fn gateway_is_used_only_for_prompts_in_new_and_resumed_sessions() -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let gateway = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().await?;
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\nfixture") {
                let mut bytes = [0; 4096];
                let count = socket.read(&mut bytes).await?;
                if count == 0 || request.len() > 8192 {
                    return Err(io::Error::other("Incomplete fixture request"));
                }
                request.extend_from_slice(&bytes[..count]);
            }
            assert!(request.starts_with(b"POST /generate "));
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
        }
        Ok::<_, io::Error>(())
    });
    let mut config = fixture(root)?;
    config.instance_settings = Some(Settings {
        antigravity_auth: AntigravityAuth::GeminiApiKey,
        environment: vec![
            Variable {
                name: "gEMINI_aPI_kEY".into(),
                value: "fixture-key".into(),
                sensitive: true,
                ..Default::default()
            },
            Variable {
                name: "google_gemini_base_url".into(),
                value: endpoint,
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let mut runtime = ProviderRuntime::default();
    let launch = Launch::prepare_profile_launch(
        &config,
        root,
        "gateway",
        &mut runtime,
        Some(&root.join(".gemini")),
        ProfileAccess::Run,
    )
    .await?;
    assert_eq!(
        probe_prepared(&launch, root, "gateway", &mut runtime)
            .await?
            .len(),
        2
    );
    assert!(runtime.usage_limits.is_none());
    assert_ne!(runtime.auth, AuthStatus::Authenticated);
    let mut id = String::new();
    for text in ["first", "reject", "recovered"] {
        let mut agent = acp::Acp::connect(&launch.config(), root, root, "gateway").await?;
        let request = if id.is_empty() {
            ThreadRequest::New {
                cwd: root,
                model: Some("fixture-model"),
            }
        } else {
            ThreadRequest::Resume { thread_id: &id }
        };
        id = agent.open_thread(request).await?;
        agent
            .start_turn(TurnRequest {
                thread_id: &id,
                text,
                model: Some("fixture-model"),
                files: &[],
                workspace: Some(root),
                context: &[],
                output_instructions: None,
                options: &TurnOptions::default(),
            })
            .await?;
        let event = agent.next_event().await?;
        assert!(
            matches!(&event,ProviderEvent::Usage{last,..} if last.total()==14),
            "{text}: {event:?}"
        );
        match agent.next_event().await? {
            ProviderEvent::TurnFinished {
                status: TurnStatus::UsageLimit { .. },
                ..
            } if text == "reject" => {}
            ProviderEvent::TurnFinished {
                status: TurnStatus::Completed,
                ..
            } if text != "reject" => {}
            _ => return Err(io::Error::other("Incorrect Antigravity outcome")),
        }
        agent.shutdown().await?;
    }
    gateway.await.map_err(io::Error::other)??;
    Ok(())
}

#[tokio::test]
async fn form_steer_and_late_updates_keep_their_original_turn() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let config = fixture(root)?;
    let launch = Launch::prepare_profile_launch(
        &config,
        root,
        "interactions",
        &mut Default::default(),
        Some(&root.join(".gemini")),
        ProfileAccess::Run,
    )
    .await?;
    fs::write(
        launch
            .profile
            .join("antigravity-acp/antigravity-oauth-token"),
        "fixture-account",
    )?;
    let mut agent = acp::Acp::connect(&launch.config(), root, root, "interactions").await?;
    let id = agent
        .open_thread(ThreadRequest::New {
            cwd: root,
            model: None,
        })
        .await?;
    let options = TurnOptions::default();
    let prompt = |text| TurnRequest {
        thread_id: &id,
        text,
        model: None,
        files: &[],
        workspace: Some(root),
        context: &[],
        output_instructions: None,
        options: &options,
    };
    let run = agent.start_turn(prompt("ask and wait")).await?;
    let ProviderEvent::Questions {
        id: form,
        questions,
        ..
    } = agent.next_event().await?
    else {
        return Err(io::Error::other("Expected Antigravity form"));
    };
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0]["multiSelect"], true);
    agent
        .answer_questions(&form, json!({"q1":{"answers":["a","b","custom"]}}))
        .await?;
    assert!(matches!(agent.next_event().await?,ProviderEvent::Activity{turn,..} if turn==run));
    agent.steer_turn(&run, "steer", "steer", &[]).await?;
    assert!(
        matches!(agent.next_event().await?,ProviderEvent::TurnFinished{turn,status:TurnStatus::Completed} if turn ==run)
    );
    assert!(
        matches!(agent.next_event().await?,ProviderEvent::TextDelta{turn,delta,..} if turn ==run && delta=="awake")
    );
    let next = agent.start_turn(prompt("next")).await?;
    assert!(
        matches!(agent.next_event().await?,ProviderEvent::Activity{turn,item} if turn==run && item.status == ice::orchestration::ActivityStatus::Completed)
    );
    assert!(
        matches!(agent.next_event().await?,ProviderEvent::TurnFinished{turn,..} if turn == next)
    );
    let scheduled = agent.start_turn(prompt("schedule")).await?;
    for _ in 0..2 {
        assert!(
            matches!(agent.next_event().await?, ProviderEvent::Activity{turn,..} if turn == scheduled)
        );
    }
    assert!(
        matches!(agent.next_event().await?, ProviderEvent::TextDelta{turn,delta,..}
        if turn == scheduled && delta == "scheduled reply")
    );
    assert!(
        matches!(tokio::time::timeout(Duration::from_secs(8), agent.next_event()).await??,
        ProviderEvent::TurnFinished{turn,status:TurnStatus::Completed} if turn == scheduled)
    );
    agent.shutdown().await
}

#[tokio::test]
async fn attachments_follow_capabilities_and_preserve_path_fallback() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let mut total = 0;
    let text = super::super::FileInput {
        path: "notes.txt".into(),
        image: false,
    };
    fs::write(root.join(&text.path), [0xff, 0xfe, b'A', 0])?;
    let caps = json!({"embeddedContext":true});
    assert_eq!(
        prompt::attachment(&text, root, &caps, &mut total).await?["resource"]["text"],
        "A"
    );
    fs::write(root.join(&text.path), [0xfe, 0])?;
    assert_eq!(
        prompt::attachment(&text, root, &caps, &mut total).await?["type"],
        "text"
    );
    let pdf = super::super::FileInput {
        path: "file.pdf".into(),
        image: false,
    };
    fs::write(root.join(&pdf.path), b"%PDF-")?;
    assert_eq!(
        prompt::attachment(&pdf, root, &caps, &mut total).await?["type"],
        "resource_link"
    );
    assert_eq!(
        prompt::attachment(&pdf, root, &json!({}), &mut total).await?["type"],
        "text"
    );
    assert_eq!(total, 9);
    let image = super::super::FileInput {
        path: "large.png".into(),
        image: true,
    };
    assert!(
        prompt::attachment(&image, root, &caps, &mut total)
            .await
            .is_err()
    );
    fs::File::create(root.join(&image.path))?.set_len(10 * 1024 * 1024 + 1)?;
    assert!(
        prompt::attachment(&image, root, &json!({"image":true}), &mut total)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn daemon_wake_opens_a_continuation_for_approval() -> io::Result<()> {
    use crate::orchestration::{NewThread, Orchestration, Prompt};
    use ice::orchestration::{ActivityStatus, ModelSelection, PermissionMode, RunStatus};
    let workspace = tempfile::tempdir()?;
    let root = workspace.path();
    let mut instance = fixture(root)?;
    instance.enabled = Some(true);
    let config = ice::config::ConfigFile::new(root.join("config.toml"));
    config.update_section("providers", json!({
        "fixture":instance,
        "codex":{"driver":"codex","enabled":false}, "claude":{"driver":"claude","enabled":false},
        "opencode":{"driver":"opencode","enabled":false}, "pi":{"driver":"pi","enabled":false}
    }), |_| Ok(()))?;
    let directory = profile_path(root, "fixture").join("antigravity-acp");
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("antigravity-oauth-token"), "fixture-account")?;
    let service = Orchestration::open_with_config(root, config)?;
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        service.refresh_catalog().await;
        service.edit(|workspace| {
            workspace.add_project("project".into(), root.into(), "Fixture".into(), None)
        })?;
        let model = ModelSelection {
            instance_id: "fixture".into(),
            model: "fixture-model".into(),
        };
        let mut changes = service.subscribe();
        service.open_thread(
            NewThread {
                id: "wake".into(),
                project_id: "project".into(),
                title: "Background approval".into(),
                model,
                branch: None,
            },
            Some(Prompt {
                id: "message".into(),
                text: "wake for permission".into(),
                attachments: vec![],
                model: None,
                options: TurnOptions {
                    permissions: Some(PermissionMode::Supervised),
                    ..Default::default()
                },
                output_schema: None,
            }),
        )?;
        loop {
            let runs = service.read(|workspace| workspace.threads["wake"].runs.clone())?;
            if let [first, second] = runs.as_slice() {
                assert_eq!(first.status, RunStatus::Completed);
                if let Some(approval) = second.approvals.first() {
                    assert_eq!(approval.prompt.directory.as_deref(), Some("fixture-dir"));
                    assert!(
                        approval
                            .prompt
                            .detail
                            .as_deref()
                            .is_some_and(|d| d.contains("echo ready"))
                    );
                    service.respond_to_approval("wake", second.id, approval.id, true)?;
                }
                if second.status == RunStatus::Completed {
                    assert_eq!(first.activities.len(), 1);
                    assert_eq!(first.activities[0].status, ActivityStatus::Completed);
                    assert!(first.activities[0].detail.as_deref().is_some_and(|d| {
                        d.contains("worker finished") && d.contains("Exit code: 0")
                    }));
                    assert_eq!(second.replies[0].text, "continued");
                    assert!(second.activities.is_empty());
                    break;
                }
            }
            if let Some(error) = runs.last().and_then(|r| r.error.as_ref()) {
                return Err(io::Error::other(error.clone()));
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
        Ok(())
    })
    .await;
    service.shutdown().await;
    result.map_err(io::Error::other)?
}

#[test]
fn detached_children_and_tool_results_are_read_from_the_parent_profile() -> io::Result<()> {
    use ice::orchestration::{ActivityStatus, ModelSelection, SubagentStatus};
    let dir = tempfile::tempdir()?;
    let brain = dir.path().join("brain");
    let parent = brain.join("native/.system_generated");
    fs::create_dir_all(parent.join("subagents"))?;
    fs::write(
        parent.join("subagents/child.json"),
        br#"{"conversationId":"child","subagentDescriptor":{"role":"Worker"}}"#,
    )?;
    let logs = brain.join("child/.system_generated/logs");
    fs::create_dir_all(&logs)?;
    fs::write(
        logs.join("transcript.jsonl"),
        concat!(
            r#"{"step_index":1,"type":"USER_INPUT","content":"Task"}"#,
            "\n",
            r#"{"step_index":2,"type":"PLANNER_RESPONSE","tool_calls":[{"name":"run_command"},{"name":"search_web"}]}"#,
            "\n",
            r#"{"step_index":3,"type":"RUN_COMMAND","status":"DONE","content":"Result"}"#,
            "\n"
        ),
    )?;
    let model = ModelSelection {
        instance_id: "test".into(),
        model: "fixture".into(),
    };
    assert_eq!(
        children::list(dir.path(), "native")?[0].status,
        SubagentStatus::Running
    );
    let history = children::history(dir.path(), "native", &["child".into()], &model)?;
    let activities = &history.runs[0].activities;
    assert_eq!(activities[0].detail.as_deref(), Some("Result"));
    assert_eq!(activities[0].status, ActivityStatus::Completed);
    assert_eq!(activities[1].status, ActivityStatus::Running);
    fs::create_dir(parent.join("messages"))?;
    fs::write(
        parent.join("messages/done.json"),
        br#"{"sender":"system","sourceMetadata":{"conversationId":"child"}}"#,
    )?;
    assert_eq!(
        children::list(dir.path(), "native")?[0].status,
        SubagentStatus::Completed
    );
    assert!(children::history(dir.path(), "other", &["child".into()], &model).is_err());
    fs::create_dir(parent.join("swarm"))?;
    fs::write(
        parent.join("swarm/members.json"),
        serde_json::to_vec(&json!({"members":{
            "leader":{"role":"coordinator","conversation_id":"native"},
            "working":{"conversation_id":"child","wake_mode":"working"},
            "waiting":{"conversation_id":"second","wake_mode":"mentions"}
        }}))?,
    )?;
    let swarm = children::list(dir.path(), "native")?;
    assert_eq!(swarm.len(), 2);
    assert!(
        swarm
            .iter()
            .any(|agent| agent.id == "child" && agent.status == SubagentStatus::Running)
    );
    assert!(
        swarm
            .iter()
            .any(|agent| agent.id == "second" && agent.status == SubagentStatus::Completed)
    );
    Ok(())
}

#[test]
fn internal_auth_errors_only_prompt_for_login_for_a_signed_out_google_instance() {
    for (error, google, expected) in [
        (
            acp::RpcError::NoBrowser,
            true,
            io::ErrorKind::PermissionDenied,
        ),
        (acp::RpcError::NoBrowser, false, io::ErrorKind::Other),
        (acp::RpcError::Code(-32603), true, io::ErrorKind::Other),
    ] {
        assert_eq!(auth_error(error, google).kind(), expected);
    }
}
