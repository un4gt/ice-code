use std::{fs, io, path::Path, time::Duration};

use ice::{
    config::ConfigFile,
    orchestration::{ModelSelection, PermissionMode, RunStatus, TurnOptions},
};
use serde_json::json;
use uuid::Uuid;

use super::super::{NewThread, Orchestration, Prompt};

#[tokio::test]
async fn acp_thread_keeps_its_instance_and_live_session_across_turns() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let directory = workspace.path().join("ACP test 工作区");
    fs::create_dir(&directory)?;
    let config = ConfigFile::new(workspace.path().join("config.toml"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../providers/acp/src/mock_agent.py");
    let providers = json!({
        "codex": {"driver": "codex", "enabled": false},
        "claude": {"driver": "claude", "enabled": false},
        "opencode": {"driver": "opencode", "enabled": false},
        "pi": {"driver": "pi", "enabled": false},
        "fixture": {
            "driver": "acp",
            "command": if cfg!(windows) { "python" } else { "python3" },
            "args": ["-I", "-S", "-B", "-u", "-X", "utf8", fixture, "no-load",
                directory, "空格 & quoted \"argv\""],
            "env": {"ICE_ACP_MOCK": "explicit child environment"},
        },
    });
    config.update_section("providers", providers, |_| Ok(()))?;
    let service = Orchestration::open_with_config(&directory, config)?;
    let result = async {
        service.refresh_catalog().await;
        let model = ModelSelection {
            instance_id: "fixture".into(),
            model: "default".into(),
        };
        service.validate_model(&model, None)?;
        let project_id = Uuid::new_v4().to_string();
        let thread_id = Uuid::new_v4().to_string();
        service.edit(|workspace| {
            workspace.add_project(
                project_id.clone(),
                directory.clone(),
                "Mock ACP".into(),
                None,
            )
        })?;
        service.open_thread(
            NewThread {
                id: thread_id.clone(),
                project_id,
                title: "ACP conversation".into(),
                model,
                branch: None,
            },
            Some(prompt("First turn")),
        )?;
        let first = completed(&service, &thread_id).await?;
        assert_eq!(first, "acp/mock-session");
        let mut changes = service.subscribe();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if service
                    .read(|workspace| workspace.threads[&thread_id].context_usage())?
                    .is_some_and(|usage| usage.used_tokens == 121 && usage.max_tokens == Some(4096))
                {
                    return Ok::<_, io::Error>(());
                }
                changes.changed().await.map_err(io::Error::other)?;
            }
        })
        .await??;
        service.send(&thread_id, prompt("Second turn"))?;
        let second = completed(&service, &thread_id).await?;
        assert_eq!(first, second);
        let runs = service.read(|workspace| workspace.threads[&thread_id].runs.clone())?;
        assert_eq!(runs.len(), 2);
        assert!(runs.iter().all(|run| {
            run.context_usage
                .as_ref()
                .is_some_and(|usage| usage.used_tokens == 121)
        }));
        let model = service.read(|workspace| workspace.threads[&thread_id].model.clone())?;
        assert_eq!(model.instance_id, "fixture");
        Ok(())
    }
    .await;
    service.shutdown().await;
    result
}

async fn claude_fixture(root: &Path) -> io::Result<std::sync::Arc<Orchestration>> {
    let config = ConfigFile::new(root.join("config.toml"));
    let bridge =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../providers/claude/src/fixtures/sidecar.mjs");
    let providers = json!({
        "codex": {"driver":"codex", "enabled":false},
        "opencode": {"driver":"opencode", "enabled":false},
        "antigravity": {"driver":"antigravity", "enabled":false},
        "pi": {"driver":"pi", "enabled":false},
        "claude": {"driver":"claude", "enabled":true, "claude_path":bridge, "sidecar_path":bridge},
    });
    config.update_section("providers", providers, |_| Ok(()))?;
    let service = Orchestration::open_with_config(root, config)?;
    let result = async {
        service.refresh_catalog().await;
        service.edit(|workspace| {
            workspace.add_project("p".into(), root.into(), "Test".into(), None)?;
            workspace.open_thread(
                "t".into(),
                "p".into(),
                "Server".into(),
                ModelSelection {
                    instance_id: "claude".into(),
                    model: "custom".into(),
                },
            )?;
            Ok(())
        })?;
        Ok::<_, io::Error>(())
    }
    .await;
    if let Err(error) = result {
        service.shutdown().await;
        return Err(error);
    }
    Ok(service)
}

#[tokio::test]
async fn claude_build_wake_uses_a_separate_turn_and_preserves_approval() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let service = claude_fixture(workspace.path()).await?;
    let result = tokio::time::timeout(Duration::from_secs(15), async {
        let mut changes = service.subscribe();
        service.send("t", prompt("watch build"))?;
        loop {
            let runs = service.read(|w| w.threads["t"].runs.clone())?;
            if let [first, wake] = runs.as_slice() {
                assert_eq!(first.status, RunStatus::Completed);
                assert!(first.approvals.is_empty());
                if let Some(approval) = wake.approvals.first() {
                    assert_eq!(approval.prompt.detail.as_deref(), Some("check build"));
                    service.respond_to_approval("t", wake.id, approval.id, true)?;
                    let native = completed(&service, "t").await?;
                    let runs = service.read(|w| w.threads["t"].runs.clone())?;
                    assert_eq!(runs.len(), 2);
                    assert_eq!(runs[0].provider_thread_id, runs[1].provider_thread_id);
                    assert_ne!(runs[0].provider_turn_id, runs[1].provider_turn_id);
                    assert_eq!(runs[1].replies[0].text, "build checked");
                    let transcript = workspace.path().join(format!("fixture-{native}.txt"));
                    assert_eq!(fs::read_to_string(transcript)?, "watch build\n");
                    return Ok::<_, io::Error>(());
                }
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
    })
    .await;
    service.shutdown().await;
    result.map_err(io::Error::other)?
}

#[tokio::test]
async fn claude_shell_survives_turns_but_releases_its_owner_on_archive() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path();
    let service = claude_fixture(root).await?;
    let result = async {
        for text in ["serve", "check server"] {
            service.send("t", prompt(text))?;
            completed(&service, "t").await?;
            assert!(service.lock()?.idle_native["t"].idle.is_none());
        }
        let owners = fs::read_to_string(root.join("server-owner"))?;
        let pids: Vec<_> = owners.lines().collect();
        assert_eq!(pids.len(), 2);
        assert_eq!(pids[0], pids[1]);
        assert!(!root.join("server-closed").exists());
        service.edit(|workspace| {
            workspace.thread_mut("t")?.metadata.archived_at = Some(ice::orchestration::timestamp());
            Ok(())
        })?;
        assert!(!service.lock()?.idle_native.contains_key("t"));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !fs::read_to_string(root.join("server-closed"))
                .is_ok_and(|owner| owner.trim() == pids[0])
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(io::Error::other)?;
        Ok(())
    }
    .await;
    service.shutdown().await;
    result
}

fn prompt(text: &str) -> Prompt {
    Prompt {
        id: Uuid::new_v4().to_string(),
        text: text.into(),
        attachments: Vec::new(),
        model: None,
        options: TurnOptions {
            permissions: Some(PermissionMode::Supervised),
            ..TurnOptions::default()
        },
        output_schema: None,
    }
}

#[tokio::test]
async fn missing_resume_options_allow_one_explicit_retry_without_duplicating_the_message()
-> io::Result<()> {
    use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let config = ConfigFile::new(dir.join("config.toml"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../providers/acp/src/mock_agent.py");
    let providers = json!({
        "codex":{"driver":"codex","enabled":false},
        "claude":{"driver":"claude","enabled":false},
        "opencode":{"driver":"opencode","enabled":false},
        "pi":{"driver":"pi","enabled":false},
        "antigravity":{"driver":"antigravity","enabled":false},
        "fixture":{
            "driver":"acp",
            "command": if cfg!(windows) { "python" } else { "python3" },
            "args":["-I","-S","-B","-u","-X","utf8",fixture,"resume-no-options",dir,"空格 & quoted \"argv\""],
            "env":{"ICE_ACP_MOCK":"explicit child environment"}
        }
    });
    config.update_section("providers", providers, |_| Ok(()))?;
    let service = Orchestration::open_with_config(dir, config)?;
    let result = async {
        service.refresh_catalog().await;
        let model = ModelSelection {
            instance_id: "fixture".into(),
            model: "precise".into(),
        };
        service.edit(|ws| {
            ws.add_project("p".into(), dir.into(), "Project".into(), None)?;
            ws.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
            ws.thread_mut("t")?.native_id = Some("acp/mock-session".into());
            Ok(())
        })?;
        let message = prompt("Keep my selection");
        let message_id = message.id.clone();
        service.send("t", message)?;
        let error = completed(&service, "t")
            .await
            .expect_err("missing selector");
        assert!(error.to_string().contains("Model options"), "{error}");
        let thread = service.read(|ws| ws.threads["t"].clone())?;
        let run = thread
            .retryable_unsent()
            .ok_or_else(|| io::Error::other("missing retry action"))?;
        assert_eq!(
            run.provider_failure,
            Some(ProviderFailure::new(
                FailureCode::ModelOptionsUnavailable,
                FailureStage::Resume
            ))
        );
        assert_eq!(run.model, model);
        assert_eq!(thread.native_id.as_deref(), Some("acp/mock-session"));
        let received = dir.join("received-prompts");
        assert!(!received.try_exists()?);
        fs::write(dir.join("models-ready"), "")?;
        service.retry_unsent("t", run.id)?;
        assert!(service.retry_unsent("t", run.id).is_err());
        assert_eq!(completed(&service, "t").await?, "acp/mock-session");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&fs::read_to_string(received)?)?,
            json!(["precise", "Keep my selection"])
        );
        let retried = service.read(|ws| ws.threads["t"].clone())?;
        assert_eq!(retried.runs.len(), 1);
        assert_ne!(retried.runs[0].id, run.id);
        assert_eq!(retried.runs[0].message_id, message_id);
        assert_eq!(retried.runs[0].model, model);
        assert_eq!(retried.runs[0].options, run.options);
        assert!(retried.runs[0].provider_failure.is_none());
        assert!(retried.retryable_unsent().is_none());
        Ok(())
    }
    .await;
    service.shutdown().await;
    result
}

async fn completed(service: &Orchestration, thread_id: &str) -> io::Result<String> {
    let mut changes = service.subscribe();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let thread = service.read(|workspace| workspace.threads[thread_id].clone())?;
            if let Some(run) = thread.runs.last()
                && !run.status.is_active()
            {
                if run.status != RunStatus::Completed {
                    return Err(io::Error::other(run.error.clone().unwrap_or_default()));
                }
                return thread
                    .native_id
                    .clone()
                    .ok_or_else(|| io::Error::other("The ACP session ID is absent"));
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
    })
    .await
    .map_err(io::Error::other)?
}

fn antigravity_fixture(root: &Path) -> io::Result<std::sync::Arc<Orchestration>> {
    use crate::provider::{
        antigravity::profile_path,
        registry::{ProviderDriver, ProviderInstanceConfig},
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../providers/antigravity/src/mock.py");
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
    let mut instance = ProviderInstanceConfig::builtin(ProviderDriver::Antigravity);
    instance.set_command(executable.to_string_lossy().into_owned());
    instance.enabled = Some(true);
    let config = ConfigFile::new(root.join("config.toml"));
    config.update_section(
        "providers",
        json!({
            "fixture": instance,
            "codex": {"driver": "codex", "enabled": false},
            "claude": {"driver": "claude", "enabled": false},
            "opencode": {"driver": "opencode", "enabled": false},
            "pi": {"driver": "pi", "enabled": false}
        }),
        |_| Ok(()),
    )?;
    let directory = profile_path(root, "fixture").join("antigravity-acp");
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("antigravity-oauth-token"), "fixture-account")?;
    Orchestration::open_with_config(root, config)
}

#[tokio::test]
async fn daemons_survive_idle_expiry_and_cache_pressure_until_the_last_command_ends()
-> io::Result<()> {
    use ice::orchestration::ActivityStatus;
    let workspace = tempfile::tempdir()?;
    let root = workspace.path();
    let service = antigravity_fixture(root)?;
    let result = async {
        service.refresh_catalog().await;
        service.edit(|ws| ws.add_project("p".into(), root.into(), "Fixture".into(), None))?;
        let open = |id: &str, text| {
            service.open_thread(
                NewThread {
                    id: id.into(),
                    project_id: "p".into(),
                    title: id.into(),
                    model: ModelSelection {
                        instance_id: "fixture".into(),
                        model: "fixture-model".into(),
                    },
                    branch: None,
                },
                Some(prompt(text)),
            )
        };
        open("preview", "start daemons")?;
        completed(&service, "preview").await?;
        let ordinary: Vec<_> = (0..=super::MAX_IDLE_ACP)
            .map(|i| format!("ordinary-{i}"))
            .collect();
        for id in &ordinary {
            open(id, "ordinary")?;
        }
        for id in &ordinary {
            completed(&service, id).await?;
        }
        {
            let store = service.lock()?;
            assert_eq!(store.idle_native.len(), super::MAX_IDLE_ACP + 1);
            assert!(store.idle_native["preview"].idle.is_none());
        }
        let expire = async || {
            tokio::time::pause();
            tokio::time::advance(super::IDLE_ACP_TIMEOUT + Duration::from_secs(1)).await;
            tokio::time::resume();
            tokio::task::yield_now().await;
        };
        expire().await;
        assert_eq!(service.lock()?.idle_native.len(), 1);
        service.send("preview", prompt("stop watcher"))?;
        completed(&service, "preview").await?;
        assert!(service.lock()?.idle_native["preview"].idle.is_none());

        let mut changes = service.subscribe();
        service.send("preview", prompt("finish after reply"))?;
        completed(&service, "preview").await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let finished = service.read(|ws| {
                    let runs = &ws.threads["preview"].runs;
                    runs[0].activities[0].status == ActivityStatus::Failed
                        && runs[0].activities[1].status == ActivityStatus::Completed
                })?;
                if finished {
                    return Ok::<_, io::Error>(());
                }
                changes.changed().await.map_err(io::Error::other)?;
            }
        })
        .await??;
        assert!(service.lock()?.idle_native["preview"].idle.is_some());
        expire().await;
        assert!(service.lock()?.idle_native.is_empty());

        open("gone", "start daemons")?;
        completed(&service, "gone").await?;
        service.send("gone", prompt("disconnect"))?;
        completed(&service, "gone").await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while service.lock()?.idle_native.contains_key("gone") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, io::Error>(())
        })
        .await??;
        Ok(())
    }
    .await;
    service.shutdown().await;
    result
}

#[tokio::test]
async fn daemon_wake_opens_a_continuation_for_approval() -> io::Result<()> {
    use ice::orchestration::ActivityStatus;
    let workspace = tempfile::tempdir()?;
    let root = workspace.path();
    let service = antigravity_fixture(root)?;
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

const PI_IMAGE_MODEL: &str = "group%2Fregion/beta";

struct PiFixture {
    directory: tempfile::TempDir,
    binary_path: std::path::PathBuf,
    env: std::collections::BTreeMap<String, String>,
}

impl PiFixture {
    fn new() -> io::Result<Self> {
        let directory = tempfile::Builder::new().prefix("ice Pi 中文 ").tempdir()?;
        let root = directory.path();
        let source = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../providers/pi/src/fixture.js"),
        )?;
        #[cfg(windows)]
        let binary_path = {
            let script =
                root.join("node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js");
            let parent = script
                .parent()
                .ok_or_else(|| io::Error::other("Expected a fixture parent directory"))?;
            fs::create_dir_all(parent)?;
            fs::write(script, source)?;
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
            fs::write(&script, source)?;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
            script
        };
        let env = [(
            "ICE_PI_FIXTURE_LOG".into(),
            root.join("wire.jsonl").to_string_lossy().into_owned(),
        )]
        .into();
        Ok(Self {
            directory,
            binary_path,
            env,
        })
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn wire(&self) -> io::Result<Vec<serde_json::Value>> {
        fs::read_to_string(self.root().join("wire.jsonl"))?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }
}

#[tokio::test]
#[ignore = "requires a local Pi installation with configured models"]
async fn installed_pi_catalog() -> io::Result<()> {
    let cwd = tempfile::tempdir()?;
    let mut runtime = Default::default();
    let config = crate::provider::registry::ProviderInstanceConfig::builtin(
        ice::provider::ProviderDriver::Pi,
    );
    let providers = crate::provider::native::NativeProviders::default();
    let models = providers
        .probe(&config, cwd.path(), cwd.path(), "pi", &mut runtime)
        .await?;
    let version = runtime
        .version
        .ok_or_else(|| io::Error::other("Missing installed Pi version"))?;
    assert!(models.len() > 1 && models[0].is_default);
    if let Some(path) = std::env::var_os("ICE_TEST_PI_MODELS") {
        let config: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        let providers = config["providers"]
            .as_object()
            .ok_or_else(|| io::Error::other("Invalid Pi models.json"))?;
        let mut count = 0;
        for (provider, config) in providers {
            for model in config["models"].as_array().into_iter().flatten() {
                let id = model["id"]
                    .as_str()
                    .ok_or_else(|| io::Error::other("Missing model ID"))?;
                let slug = format!("{}/{id}", provider.replace('%', "%25").replace('/', "%2F"));
                assert!(
                    models.iter().any(|model| model.slug == slug),
                    "Configured model missing from RPC catalog"
                );
                count += 1;
            }
        }
        eprintln!("Matched {count} configured model entries");
    }
    eprintln!(
        "Installed Pi {version}: {} discovered models + Pi default",
        models.len() - 1
    );
    Ok(())
}

#[tokio::test]
async fn pi_permission_changes_queue_a_new_turn_and_require_new_approvals() -> io::Result<()> {
    use super::super::delivery::DeliveryMode;
    use ice::orchestration::{ApprovalKind, MessageDelivery};
    let fixture = PiFixture::new()?;
    let config = ConfigFile::new(fixture.root().join("config.toml"));
    config.update_section("providers", json!({
        "pi":{"driver":"pi", "enabled":false, "binary_path":fixture.binary_path, "env":fixture.env}
    }), |_| Ok(()))?;
    let service = Orchestration::open_with_config(fixture.root(), config)?;
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        service.set_provider_enabled("pi", true).await?;
        service.edit(|ws| ws.add_project("p".into(), fixture.root().into(), "Pi".into(), None))?;
        let mut changes = service.subscribe();
        let mut first = prompt("tool:bash");
        first.options.permissions = Some(PermissionMode::AutoAcceptEdits);
        service.open_thread(
            NewThread {
                id: "t".into(),
                project_id: "p".into(),
                title: "Tool approval".into(),
                model: ModelSelection {
                    instance_id: "pi".into(),
                    model: PI_IMAGE_MODEL.into(),
                },
                branch: None,
            },
            Some(first),
        )?;
        loop {
            let runs = service.read(|ws| ws.threads["t"].runs.clone())?;
            let run = runs
                .last()
                .ok_or_else(|| io::Error::other("Missing Pi turn"))?;
            if let Some(error) = &run.error {
                return Err(io::Error::other(error.clone()));
            }
            if let Some(approval) = run.approvals.first() {
                if runs.len() == 1 {
                    assert_eq!(approval.prompt.kind, ApprovalKind::Command);
                    let queued = service
                        .deliver("t", prompt("tool:edit"), DeliveryMode::Steer, false, |_| {
                            Ok(())
                        })
                        .await?;
                    assert_eq!(queued.delivery, MessageDelivery::Queued);
                    assert!(
                        service
                            .promote_to_steer("t", queued.run_id, run.id, |_| Ok(()))
                            .await
                            .is_err()
                    );
                    service.respond_to_approval("t", run.id, approval.id, false)?;
                } else {
                    assert_eq!(approval.prompt.kind, ApprovalKind::FileChange);
                    service.respond_to_approval("t", run.id, approval.id, true)?;
                }
            }
            if runs.len() == 2 && run.status == RunStatus::Completed {
                let decisions = fixture
                    .wire()?
                    .into_iter()
                    .filter(|entry| entry["type"] == "tool_decision")
                    .map(|entry| entry["blocked"].clone())
                    .collect::<Vec<_>>();
                assert_eq!(decisions, [true, false]);
                break;
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
        Ok(())
    })
    .await;
    service.shutdown().await;
    result.map_err(io::Error::other)?
}

#[tokio::test]
async fn saved_pi_launch_settings_reach_the_rpc_process() -> io::Result<()> {
    use crate::provider::{native::NativeProviders, registry};
    use ice::provider::{
        ProviderDriver,
        instance::{Settings, Variable},
    };
    let fixture = PiFixture::new()?;
    let file = ConfigFile::new(fixture.root().join("config.toml"));
    let log = fixture
        .root()
        .join("wire.jsonl")
        .to_string_lossy()
        .into_owned();
    registry::update_instance(
        &file,
        "pi",
        registry::InstanceEdit {
            driver: ProviderDriver::Pi,
            display_name: "Pi".into(),
            command: fixture.binary_path.to_string_lossy().into_owned(),
            enabled: true,
            create: false,
            custom_models: None,
            instance_settings: Some(Settings {
                launch_args: "--no-tools --model 'fixture model'".into(),
                environment: vec![Variable {
                    name: "ICE_PI_FIXTURE_LOG".into(),
                    value: log,
                    sensitive: true,
                    ..Default::default()
                }],
                ..Default::default()
            }),
        },
    )?;
    let config = &registry::instances(&file)?["pi"];
    assert!(config.instance_settings().environment[0].value_redacted);
    let providers = NativeProviders::default();
    assert!(
        !providers
            .probe(
                config,
                fixture.root(),
                fixture.root(),
                "pi",
                &mut Default::default()
            )
            .await?
            .is_empty()
    );
    assert_eq!(
        fixture.wire()?[0]["args"]
            .as_array()
            .and_then(|args| args.get(..3)),
        Some(
            &[
                json!("--no-tools"),
                json!("--model"),
                json!("fixture model")
            ][..]
        )
    );
    Ok(())
}

#[tokio::test]
async fn switching_instances_during_a_slow_probe_discards_only_the_stale_result() -> io::Result<()>
{
    let slow = PiFixture::new()?;
    let other = PiFixture::new()?;
    let gate = slow.root().join("release");
    let mut env = slow.env.clone();
    env.insert(
        "ICE_PI_FIXTURE_GATE".into(),
        gate.to_string_lossy().into_owned(),
    );
    let config = ConfigFile::new(slow.root().join("config.toml"));
    config.update_section("providers", json!({
        "pi":{"driver":"pi", "enabled":false, "binary_path":slow.binary_path, "env":env},
        "other":{"driver":"pi", "enabled":false, "binary_path":other.binary_path, "env":other.env}
    }), |_| Ok(()))?;
    let service = Orchestration::open_with_config(slow.root(), config)?;
    let enabling = {
        let service = service.clone();
        tokio::spawn(async move { service.set_provider_enabled("pi", true).await })
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while !slow
            .wire()
            .is_ok_and(|wire| wire.iter().any(|f| f["type"] == "get_state"))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "Pi timed out waiting for fixture probe",
        )
    })?;
    service.set_provider_enabled("other", true).await?;
    assert!(service.catalog.borrow()["other"].available);
    service.set_provider_enabled("pi", false).await?;
    fs::write(gate, [])?;
    enabling.await.map_err(io::Error::other)??;
    let catalog = service.catalog.borrow();
    assert!(!catalog["pi"].enabled && !catalog["pi"].available);
    assert!(catalog["other"].enabled && catalog["other"].available);
    assert_eq!(
        other
            .wire()?
            .iter()
            .filter(|f| f["type"] == "launch")
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn project_override_probes_pi_and_only_enables_the_selected_project() -> io::Result<()> {
    let fixture = PiFixture::new()?;
    let config = ConfigFile::new(fixture.root().join("config.toml"));
    config.update_section("providers", json!({
        "codex":{"driver":"codex","enabled":false}, "claude":{"driver":"claude","enabled":false},
        "pi":{"driver":"pi", "enabled":false, "binary_path":fixture.binary_path, "env":fixture.env}
    }), |_| Ok(()))?;
    let service = Orchestration::open_with_config(fixture.root(), config)?;
    service.edit(|workspace| {
        for id in ["a", "b"] {
            workspace.add_project(id.into(), fixture.root().join(id), id.into(), None)?;
        }
        Ok(())
    })?;
    service
        .set_project_provider(&["a".into()], "pi", Some(true))
        .await?;
    let model = ModelSelection {
        instance_id: "pi".into(),
        model: PI_IMAGE_MODEL.into(),
    };
    service.validate_model(&model, Some("a"))?;
    assert!(service.validate_model(&model, Some("b")).is_err());
    assert!(service.catalog.borrow()["pi"].runtime.version.is_some());
    service
        .set_project_provider(&["a".into()], "pi", None)
        .await?;
    assert!(service.validate_model(&model, Some("a")).is_err());
    assert!(service.catalog.borrow()["pi"].project_enabled.is_empty());
    Ok(())
}
