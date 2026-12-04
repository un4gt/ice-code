use super::*;
use crate::provider::{Provider, ProviderEvent, ThreadRequest, TurnRequest, TurnStatus};
use t3coder_core::orchestration::TurnOptions;

pub(crate) async fn generate(
    config: &ProviderInstanceConfig,
    userdata: &Path,
    id: &str,
    model: &str,
    prompt: &str,
) -> io::Result<String> {
    let launch = Launch::prepare(config, userdata, id, &mut ProviderRuntime::default()).await?;
    if !profile::helpers_allowed(&launch.profile) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Antigravity helpers require an instance without global hooks or MCP servers",
        ));
    }
    let cwd = tempfile::tempdir()?;
    let mut agent = acp::Acp::connect(&launch.config(), cwd.path(), userdata, id).await?;
    let result = tokio::time::timeout(Duration::from_secs(90), async {
        let native = agent
            .open_thread(ThreadRequest::New {
                cwd: cwd.path(),
                model: Some(model),
            })
            .await?;
        let text = format!("{prompt}\nReturn only the requested text without tool calls.");
        agent
            .start_turn(TurnRequest {
                thread_id: &native,
                model: Some(model),
                workspace: Some(cwd.path()),
                text: &text,
                context: &[],
                options: &TurnOptions::default(),
                output_instructions: None,
                files: &[],
            })
            .await?;
        let mut result = String::new();
        loop {
            match agent.next_event().await? {
                ProviderEvent::ApprovalRequested { id, .. } => {
                    agent.respond_to_approval(&id, false).await?
                }
                ProviderEvent::TextDelta { delta, .. } => result.push_str(&delta),
                ProviderEvent::TurnFinished {
                    status: TurnStatus::Completed,
                    ..
                } => return Ok(result),
                ProviderEvent::Questions { .. } | ProviderEvent::TurnFinished { .. } => {
                    return Err(io::Error::other("Antigravity could not generate text"));
                }
                _ => {}
            }
            if result.len() > 8192 {
                return Err(io::Error::other("Antigravity generated too much text"));
            }
        }
    })
    .await
    .map_err(io::Error::other);
    let closed = agent.shutdown().await;
    let text = result??;
    closed?;
    Ok(text)
}
