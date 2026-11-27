use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Context, Error, Result, io, tools};

pub(super) fn definition() -> Value {
    tools::definition(
        "ice_pending_request",
        "List, read, or answer pending user questions in a thread. Omit threadId for this thread.",
        json!({"action":{"enum":["list","read","respond"]},"threadId":{"type":"string"},
            "requestId":{"type":"string"},"answers":{"type":"object"}}),
        &["action"],
        false,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Input {
    action: Action,
    thread_id: Option<String>,
    request_id: Option<Uuid>,
    answers: Option<Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    List,
    Read,
    Respond,
}

pub(super) fn call(context: &Context<'_>, input: Input) -> Result<Value> {
    let thread = context.thread_id(input.thread_id.as_deref());
    if matches!(input.action, Action::List) {
        return Ok(context.service.read(|workspace| -> io::Result<_> {
            let ids = tools::thread(workspace, thread)?
                .runs
                .last()
                .into_iter()
                .flat_map(|run| run.questions.iter().map(|item| item.id))
                .collect::<Vec<_>>();
            Ok(json!({"requestIds":ids}))
        })??);
    }
    let id = input
        .request_id
        .ok_or_else(|| Error::invalid("requestId is required"))?;
    if matches!(input.action, Action::Respond) {
        let answers = input
            .answers
            .ok_or_else(|| Error::invalid("answers are required"))?;
        let sequence = context
            .service
            .answer_questions(thread, id, answers, |workspace| {
                context.write_thread(workspace, thread).map(|_| ())
            })?;
        return Ok(json!({"sequence":sequence}));
    }
    let questions = context.service.read(|workspace| -> io::Result<_> {
        tools::thread(workspace, thread)?
            .runs
            .last()
            .into_iter()
            .flat_map(|run| &run.questions)
            .find(|question| question.id == id)
            .map(|question| question.questions.clone())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "The user question was not found.")
            })
    })??;
    Ok(json!({"requestId":id,"questions":questions}))
}
