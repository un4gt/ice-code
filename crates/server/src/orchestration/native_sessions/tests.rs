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
        service.send(&thread_id, prompt("Second turn"))?;
        let second = completed(&service, &thread_id).await?;
        assert_eq!(first, second);
        let model = service.read(|workspace| workspace.threads[&thread_id].model.clone())?;
        assert_eq!(model.instance_id, "fixture");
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
                    .ok_or_else(|| io::Error::other("The ACP session ID is absent"));
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
    })
    .await
    .map_err(io::Error::other)?
}

#[tokio::test]
async fn daemon_wake_opens_a_continuation_for_approval() -> io::Result<()> {
    use crate::provider::{
        antigravity::profile_path,
        registry::{ProviderDriver, ProviderInstanceConfig},
    };
    use ice::orchestration::{ActivityStatus, ModelSelection, PermissionMode, RunStatus};
    let workspace = tempfile::tempdir()?;
    let root = workspace.path();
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
