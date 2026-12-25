use super::{Candidate, History, HistoryTurn, MAX_SESSIONS, MAX_TURNS, Source};
use chrono::{DateTime, SecondsFormat};
use std::{io, path::PathBuf};

fn timestamp(seconds: i64) -> io::Result<String> {
    DateTime::from_timestamp(seconds, 0)
        .map(|date| date.to_rfc3339_opts(SecondsFormat::Millis, true))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid Codex timestamp."))
}

pub(super) async fn scan(
    ctx: &Source<'_>,
    roots: &[PathBuf],
) -> io::Result<Vec<(PathBuf, Candidate)>> {
    let mut provider = ctx.service.codex_for_project(ctx.project_id).await?;
    let result = provider.project_sessions(roots, MAX_SESSIONS).await;
    let closed = provider.shutdown().await;
    let sessions = result?;
    closed?;
    sessions
        .into_iter()
        .map(|session| {
            Ok((
                session.cwd,
                Candidate {
                    id: session.id,
                    title: session.title,
                    updated_at: timestamp(session.updated_at)?,
                },
            ))
        })
        .collect()
}

pub(super) async fn read(ctx: &Source<'_>, id: &str) -> io::Result<History> {
    let mut provider = ctx.service.codex_for_project(ctx.project_id).await?;
    let result = provider.project_history(ctx.root, id, MAX_TURNS).await;
    let closed = provider.shutdown().await;
    let history = result?;
    closed?;
    let turns = history
        .turns
        .into_iter()
        .map(|turn| {
            Ok(HistoryTurn {
                id: Some(turn.id),
                prompt: turn.prompt,
                response: turn.response,
                created_at: timestamp(turn.started_at)?,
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
