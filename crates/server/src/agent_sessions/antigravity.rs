use super::{Candidate, History, HistoryTurn, MAX_SESSIONS, MAX_TURNS, Source};
use crate::provider::{acp::Acp, antigravity::Launch, native::antigravity_config};
use std::io;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

async fn connect(ctx: &Source<'_>) -> io::Result<Acp> {
    let launch = Launch::prepare(
        &antigravity_config(ctx.config)?,
        ctx.userdata,
        ctx.instance,
        &mut Default::default(),
    )
    .await?;
    Acp::connect(&launch.config(), ctx.root, ctx.userdata, ctx.instance).await
}

pub(super) async fn scan(ctx: &Source<'_>) -> io::Result<Vec<Candidate>> {
    let mut agent = connect(ctx).await?;
    let listed = agent.project_sessions(MAX_SESSIONS).await;
    let closed = agent.shutdown().await;
    let entries = listed?;
    closed?;
    Ok(entries
        .into_iter()
        .map(|entry| Candidate {
            id: entry.session_id,
            title: entry.title.unwrap_or_default(),
            updated_at: entry
                .updated_at
                .filter(|value| OffsetDateTime::parse(value, &Rfc3339).is_ok())
                .unwrap_or_else(ice::orchestration::timestamp),
        })
        .collect())
}

pub(super) async fn read(ctx: &Source<'_>, id: &str) -> io::Result<History> {
    let mut agent = connect(ctx).await?;
    let result = async {
        let entry = agent
            .project_sessions(MAX_SESSIONS)
            .await?
            .into_iter()
            .find(|item| item.session_id == id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Antigravity no longer lists this session in the selected folder.",
                )
            })?;
        // ACP chunks have no guaranteed turn IDs or timestamps. Never invent a native rewind point.
        let at = entry
            .updated_at
            .filter(|value| OffsetDateTime::parse(value, &Rfc3339).is_ok())
            .unwrap_or_else(ice::orchestration::timestamp);
        let (model, mut exchanges) = agent.load_history(id).await?;
        let omitted = exchanges.len().saturating_sub(MAX_TURNS);
        if omitted > 0 {
            exchanges.drain(1..=omitted);
        }
        let turns = exchanges
            .into_iter()
            .map(|turn| HistoryTurn {
                id: None,
                prompt: turn.prompt,
                response: turn.response,
                created_at: at.clone(),
            })
            .collect();
        Ok::<_, io::Error>(History {
            native_id: id.to_owned(),
            model,
            turns,
            omitted,
        })
    }
    .await;
    let closed = agent.shutdown().await;
    let history = result?;
    closed?;
    Ok(history)
}
