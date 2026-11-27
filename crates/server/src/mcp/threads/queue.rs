use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::Run;
use uuid::Uuid;

use super::{Context, Error, Result, io, tools};

pub(super) fn definition() -> Value {
    tools::definition(
        "ice_queue",
        "List, read, edit, cancel, reorder, or steer a thread's queued messages. Omit threadId for this thread.",
        json!({"threadId":{"type":"string"},"action":{"enum":["list","read","edit","cancel","reorder","promote_to_steer"]},
            "queuedRunId":{"type":"string"},"text":{"type":"string","maxLength":100000},
            "beforeRunId":{"type":["string","null"]},"targetRunId":{"type":"string"},
            "cursor":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}}),
        &["action"],
        false,
    )
}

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
                .skip(cursor)
                .take(limit)
                .map(|queued| entry(&queued.run, 1000))
                .collect::<Vec<_>>();
            let end = cursor.saturating_add(entries.len());
            Ok(json!({"items":entries,"nextCursor":(end < thread.queued.len()).then_some(end)}))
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
                .find(|item| item.run.id == queued_id)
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
    let before = match input.before_run_id {
        Some(value) if !value.is_null() => Some(tools::decode::<Uuid>(value)?),
        _ => None,
    };
    let (_, sequence) = context.service.edit(|workspace| {
        context.write_thread(workspace, id)?;
        let thread = workspace.thread_mut(id)?;
        let index = thread
            .queued
            .iter()
            .position(|item| item.run.id == queued_id)
            .ok_or_else(not_found)?;
        match input.action {
            Action::Edit => {
                let text = input.text.ok_or_else(|| invalid("text is required"))?;
                let run = &mut thread.queued[index].run;
                if text.encode_utf16().count() > 100_000
                    || (run.attachments.is_empty()
                        && (text.trim().is_empty() || text.trim().eq_ignore_ascii_case("/logout")))
                {
                    return Err(invalid("Enter a valid queued message."));
                }
                if let Some(schema) = &run.output_schema {
                    super::validate_output_request(schema, &text, !run.attachments.is_empty())?;
                }
                run.prompt = text;
            }
            Action::Cancel => {
                let queued = thread.queued.remove(index);
                thread
                    .cancelled_queue
                    .insert(queued_id, queued.run.message_id);
            }
            Action::Reorder if before != Some(queued_id) => {
                let queued = thread.queued.remove(index);
                let destination = match before {
                    Some(id) => thread
                        .queued
                        .iter()
                        .position(|item| item.run.id == id)
                        .ok_or_else(not_found)?,
                    None => thread.queued.len(),
                };
                thread.queued.insert(destination, queued);
            }
            _ => {}
        }
        Ok(())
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
