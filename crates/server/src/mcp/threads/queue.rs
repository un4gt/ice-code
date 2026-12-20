use ice::orchestration::Run;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Context, Error, Result, io, tools};
use crate::orchestration::QueueChange;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Input {
    thread_id: Option<String>,
    action: Action,
    queued_run_id: Option<Uuid>,
    text: Option<String>,
    before_run_id: Option<Value>,
    target_run_id: Option<Uuid>,
    cursor: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    List,
    Read,
    Edit,
    Cancel,
    Reorder,
    PromoteToSteer,
}

pub(super) async fn call(context: &Context<'_>, input: Input) -> Result<Value> {
    let id = context.thread_id(input.thread_id.as_deref());
    if matches!(input.action, Action::List) {
        let cursor = input.cursor.unwrap_or_default();
        let limit = tools::page_limit(input.limit, 20, 100)?;
        let value = context.service.read(|workspace| -> io::Result<_> {
            let thread = tools::thread(workspace, id)?;
            let entries = thread
                .queued
                .iter()
                .filter(|item| !item.run.is_system_delivery())
                .skip(cursor)
                .take(limit)
                .map(|queued| entry(&queued.run, 1000))
                .collect::<Vec<_>>();
            let end = cursor.saturating_add(entries.len());
            let count = thread
                .queued
                .iter()
                .filter(|item| !item.run.is_system_delivery())
                .count();
            Ok(json!({"items":entries,"nextCursor":(end < count).then_some(end)}))
        })??;
        return Ok(value);
    }
    let queued_id = input
        .queued_run_id
        .ok_or_else(|| Error::invalid("queuedRunId is required"))?;
    if matches!(input.action, Action::Read) {
        let value = context.service.read(|workspace| {
            tools::thread(workspace, id)?
                .queued
                .iter()
                .find(|item| item.run.id == queued_id && !item.run.is_system_delivery())
                .map(|queued| entry(&queued.run, 16000))
                .ok_or_else(not_found)
        })??;
        return Ok(value);
    }
    if matches!(input.action, Action::PromoteToSteer) {
        let target = input
            .target_run_id
            .ok_or_else(|| Error::invalid("targetRunId is required"))?;
        let sequence = context
            .service
            .promote_to_steer(id, queued_id, target, |workspace| {
                context.write_thread(workspace, id).map(|_| ())
            })
            .await?;
        return Ok(json!({"sequence":sequence}));
    }
    let change = match input.action {
        Action::Edit => QueueChange::Edit {
            text: input.text.ok_or_else(|| invalid("text is required"))?,
            attachments: None,
        },
        Action::Cancel => QueueChange::Cancel,
        Action::Reorder => QueueChange::Reorder {
            before: match input.before_run_id {
                Some(value) if !value.is_null() => Some(tools::decode::<Uuid>(value)?),
                _ => None,
            },
        },
        Action::List | Action::Read | Action::PromoteToSteer => unreachable!(),
    };
    let sequence = context
        .service
        .change_queued(id, queued_id, change, |workspace| {
            context.write_thread(workspace, id).map(|_| ())
        })?;
    Ok(json!({"sequence":sequence}))
}

fn entry(run: &Run, limit: usize) -> Value {
    let text: String = run.prompt.chars().take(limit).collect();
    json!({"queuedRunId":run.id,"truncated":text.len() != run.prompt.len(),"text":text})
}

fn not_found() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "The queued message was not found.")
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
