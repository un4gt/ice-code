use super::{Candidate, History, HistoryTurn, MAX_SESSIONS, MAX_TURNS, Source};
use chrono::{DateTime, SecondsFormat};
use std::io;

fn timestamp(ms: i64) -> io::Result<String> {
    DateTime::from_timestamp_millis(ms)
        .map(|date| date.to_rfc3339_opts(SecondsFormat::Millis, true))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid OpenCode timestamp."))
}

pub(super) async fn scan(ctx: &Source<'_>) -> io::Result<Vec<Candidate>> {
    let instance = ctx
        .service
        .opencode_for_sessions(ctx.config, ctx.root, ctx.instance)
        .await?;
    instance
        .project_sessions(ctx.root, MAX_SESSIONS)
        .await?
        .into_iter()
        .map(|record| {
            Ok(Candidate {
                id: record.id,
                title: record.title,
                updated_at: timestamp(record.updated_ms)?,
            })
        })
        .collect()
}

pub(super) async fn read(ctx: &Source<'_>, id: &str) -> io::Result<History> {
    let instance = ctx
        .service
        .opencode_for_sessions(ctx.config, ctx.root, ctx.instance)
        .await?;
    let history = instance.project_history(ctx.root, id, MAX_TURNS).await?;
    let turns = history
        .turns
        .into_iter()
        .map(|turn| {
            Ok(HistoryTurn {
                id: Some(turn.id),
                prompt: turn.prompt,
                response: turn.response,
                created_at: timestamp(turn.created_ms)?,
            })
        })
        .collect::<io::Result<_>>()?;
    Ok(History {
        native_id: id.to_owned(),
        model: history.model,
        turns,
        omitted: history.omitted,
    })
}
