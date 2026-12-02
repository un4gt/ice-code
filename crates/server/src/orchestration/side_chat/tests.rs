use std::{env, fs, io, time::Duration};

use t3coder_core::{
    config::ConfigFile,
    orchestration::{ModelSelection, RunStatus},
};
use tokio::time::timeout;

use crate::{
    local::{Session, SideChatTarget},
    orchestration::NewThread,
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
