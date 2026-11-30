use std::{fs, io, path::Path, time::Duration};

use serde_json::json;
use t3coder_core::{
    config::ConfigFile,
    orchestration::{ModelSelection, PermissionMode, RunStatus, TurnOptions},
};
use uuid::Uuid;

use super::super::{NewThread, Orchestration, Prompt};

#[tokio::test]
async fn acp_thread_keeps_its_instance_and_live_session_across_turns() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let directory = workspace.path().join("ACP test 工作区");
    fs::create_dir(&directory)?;
    let config = ConfigFile::new(workspace.path().join("config.toml"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/provider/acp/mock_agent.py");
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
