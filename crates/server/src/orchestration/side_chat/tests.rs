use std::{env, fs, io, time::Duration};

use ice::{
    config::ConfigFile,
    orchestration::{ModelSelection, RunStatus},
};
use tokio::time::timeout;

use crate::{
    local::{Session, SideChatTarget},
    orchestration::{CODEX_INSTANCE, NewThread},
};

use super::*;

#[tokio::test]
#[ignore = "requires the installed Codex CLI and the Windows side chat model fixture"]
async fn windows_side_chat_sends_and_resumes_the_isolated_thread() -> io::Result<()> {
    let home =
        env::var_os("CODEX_HOME").ok_or_else(|| io::Error::other("Missing fixture CODEX_HOME"))?;
    let config = ConfigFile::new(std::path::Path::new(&home).join("config.toml"));
    let endpoint = config
        .read_section::<String>("openai_base_url")?
        .ok_or_else(|| io::Error::other("Missing fixture openai_base_url"))?;
    let endpoint = url::Url::parse(&endpoint).map_err(io::Error::other)?;
    if endpoint.host_str() != Some("127.0.0.1") {
        return Err(io::Error::other(
            "Set openai_base_url to a loopback fixture",
        ));
    }

    let fixture = tempfile::tempdir()?;
    let data = fixture.path().join("data");
    let project = fixture.path().join("Side chat 工作区");
    fs::create_dir(&data)?;
    fs::create_dir(&project)?;
    fs::write(project.join("fixture.txt"), "SIDE_CHAT_READ_OK")?;
    let config = ConfigFile::new(fixture.path().join("config.toml"));
    fs::write(
        config.path(),
        ["claude", "opencode", "pi"]
            .map(|id| format!("[providers.{id}]\ndriver = \"{id}\"\nenabled = false\n"))
            .concat(),
    )?;
    let service = Orchestration::open_with_config(&data, config)?;
    let session = Session(service.clone());
    let result = async {
        session.side_chat_availability().await?;
        service.refresh_catalog().await;
        let project = session.open_project(&project, fixture.path())?;
        let parent_id = Uuid::new_v4().to_string();
        service.open_thread(
            NewThread {
                id: parent_id.clone(),
                project_id: project.id,
                title: "Side chat parent".into(),
                model: ModelSelection {
                    instance_id: CODEX_INSTANCE.into(),
                    model: "gpt-5.5".into(),
                },
                branch: None,
            },
            None,
        )?;
        let draft = session.prepare_side_chat(&parent_id)?;
        let child = session
            .send_side_chat(
                &parent_id,
                SideChatTarget::Draft(draft),
                Uuid::new_v4().to_string(),
                "Read the side chat fixture".into(),
            )
            .await?;
        let first_id = completed(&session, &child, "SIDE_CHAT_READ_OK").await?;
        let returned = session
            .send_side_chat(
                &parent_id,
                SideChatTarget::Existing(child.clone()),
                Uuid::new_v4().to_string(),
                "Continue the side chat fixture".into(),
            )
            .await?;
        assert_eq!(returned, child);
        assert_eq!(
            completed(&session, &child, "SIDE_CHAT_RESUMED").await?,
            first_id
        );
        assert!(session.snapshot()?.threads[&parent_id].runs.is_empty());
        Ok(())
    }
    .await;
    session.shutdown().await;
    result
}

#[tokio::test]
async fn all_provider_side_chat_fork_context_injection_and_unused_cleanup()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::{InteractionMode, PermissionMode, TurnOptions};

    let fixture = tempfile::tempdir()?;
    let data = fixture.path().join("data");
    let project_dir = fixture.path().join("workspace");
    fs::create_dir(&data)?;
    fs::create_dir(&project_dir)?;
    let config = ConfigFile::new(fixture.path().join("config.toml"));
    fs::write(
        config.path(),
        ["codex", "claude", "opencode", "pi"]
            .map(|id| format!("[providers.{id}]\ndriver = \"{id}\"\nenabled = false\n"))
            .concat(),
    )?;
    let service = Orchestration::open_with_config(&data, config)?;
    let session = Session(service.clone());
    let result = async {
        let project = session.open_project(&project_dir, fixture.path())?;
        let parent_id = Uuid::new_v4().to_string();
        service.edit(|ws| {
            ws.open_thread(
                parent_id.clone(),
                project.id.clone(),
                "Claude Main Thread".into(),
                ModelSelection {
                    instance_id: "claude".into(),
                    model: "claude-sonnet-4-6".into(),
                },
            )?;
            let parent = ws.thread_mut(&parent_id)?;
            parent.branch = Some("feat/side-chat".into());
            parent.metadata.model_options = Some(TurnOptions {
                permissions: Some(PermissionMode::AutoAcceptEdits),
                interaction_mode: InteractionMode::Plan,
                ..Default::default()
            });
            parent.begin("m1".into(), "Inspect auth middleware".into(), None)?;
            if let Some(run) = parent.runs.last_mut() {
                run.update_reply("r1".into(), "Found token validation in middleware.rs", true);
                run.finish(RunStatus::Completed, None);
            }
            Ok(())
        })?;

        // Forking on a non-Codex provider must succeed and inherit branch/model/options (resetting Plan -> Default).
        let unused_id = session.fork_side_chat(&parent_id)?;
        let snap = session.snapshot()?;
        let side = snap.threads.get(&unused_id).ok_or("missing side chat")?;
        assert!(side.is_side_chat_of(&parent_id));
        assert_eq!(side.model.instance_id, "claude");
        assert_eq!(side.branch.as_deref(), Some("feat/side-chat"));
        assert_eq!(
            side.metadata
                .model_options
                .as_ref()
                .and_then(|o| o.permissions),
            Some(PermissionMode::AutoAcceptEdits)
        );
        assert_eq!(
            side.metadata
                .model_options
                .as_ref()
                .map(|o| o.interaction_mode),
            Some(InteractionMode::Default)
        );

        // First-turn context injection attaches framing + parent excerpt + ice_thread_read guidance.
        let mut draft = snap.clone();
        inject_first_turn_context(&mut draft, &unused_id);
        let transfer = draft
            .context_transfers
            .iter()
            .find(|t| t.target_thread == unused_id)
            .ok_or("missing context transfer")?;
        assert_eq!(transfer.status, "resolved_portable");
        let summary = transfer.context.as_deref().ok_or("missing context text")?;
        assert!(summary.contains("side chat"));
        assert!(summary.contains("ice_thread_read"));
        assert!(summary.contains(&parent_id));
        assert!(summary.contains("Inspect auth middleware"));

        // Closing an unused side chat deletes it.
        assert!(session.delete_unused_side_chat(&unused_id)?);
        assert!(!session.snapshot()?.threads.contains_key(&unused_id));

        // Closing a used side chat preserves it.
        let used_id = session.fork_side_chat(&parent_id)?;
        service.edit(|ws| {
            ws.thread_mut(&used_id)?
                .begin("sm1".into(), "Quick question".into(), None)?;
            if let Some(run) = ws.thread_mut(&used_id)?.runs.last_mut() {
                run.finish(RunStatus::Completed, None);
            }
            Ok(())
        })?;
        assert!(!session.delete_unused_side_chat(&used_id)?);
        assert!(session.snapshot()?.threads.contains_key(&used_id));
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    session.shutdown().await;
    result
}

async fn completed(session: &Session, thread: &str, expected: &str) -> io::Result<String> {
    let mut changes = session.workspace_changes();
    timeout(Duration::from_secs(40), async {
        loop {
            let workspace = session.snapshot()?;
            let thread = workspace.threads.get(thread).ok_or_else(missing_thread)?;
            if let Some(run) = thread.runs.last()
                && !run.status.is_active()
            {
                if run.status != RunStatus::Completed {
                    return Err(io::Error::other(run.error.clone().unwrap_or_default()));
                }
                assert!(
                    run.replies
                        .iter()
                        .any(|reply| reply.text.trim() == expected)
                );
                return thread
                    .native_id
                    .clone()
                    .ok_or_else(|| io::Error::other("Missing native thread ID"));
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
    })
    .await
    .map_err(io::Error::other)?
}
