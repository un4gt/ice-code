use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{ContextTransfer, Thread};
use uuid::Uuid;

use super::{Context, Error, Result, io, tools};
use crate::orchestration::transfer::{portable_context, stable_runs};

pub(super) fn definition() -> Value {
    tools::definition(
        "ice_thread_transfer",
        "Fork a thread's context, merge it back into a related thread, or read its context transfers.",
        json!({"action":{"enum":["fork","merge_back","status"]},"threadId":{"type":"string"},
            "sourcePoint":{"type":"object","properties":{"type":{"enum":["latest_stable","run","checkpoint"]},
                "runId":{"type":"string"},"checkpointId":{"type":"string"}},"required":["type"]},
            "targetThreadId":{"type":"string"},"title":{"type":"string"}}),
        &["action"],
        false,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Input {
    action: Action,
    thread_id: Option<String>,
    source_point: Option<Point>,
    target_thread_id: Option<String>,
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Fork,
    MergeBack,
    Status,
}

#[derive(Deserialize, Default)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Point {
    #[default]
    LatestStable,
    Run {
        run_id: Uuid,
    },
    Checkpoint {
        checkpoint_id: String,
    },
}

pub(super) async fn call(context: &Context<'_>, input: Input) -> Result<Value> {
    let id = context.thread_id(input.thread_id.as_deref());
    if matches!(input.action, Action::Status) {
        return Ok(context.service.read(|workspace| -> io::Result<_> {
            tools::thread(workspace, id)?;
            let transfers = workspace
                .context_transfers
                .iter()
                .filter(|transfer| transfer.source_thread == id || transfer.target_thread == id)
                .map(|transfer| {
                    json!({"id":transfer.id,"sourceThreadId":transfer.source_thread,
                    "targetThreadId":transfer.target_thread,"status":transfer.status})
                })
                .collect::<Vec<_>>();
            Ok(json!({"transfers":transfers}))
        })??);
    }
    let run_id = match input.source_point.unwrap_or_default() {
        Point::LatestStable => None,
        Point::Run { run_id } => Some(run_id),
        Point::Checkpoint { checkpoint_id } => {
            return Err(Error::invalid(format!(
                "Checkpoint {checkpoint_id} was not found."
            )));
        }
    };
    if matches!(input.action, Action::Fork) {
        let (target, sequence) = context
            .service
            .fork_thread(id, run_id, input.title, true, |workspace| {
                context.write_thread(workspace, id).map(|_| ())
            })
            .await?;
        return Ok(json!({"sequence":sequence,"targetThreadId":target}));
    }

    let source = context
        .service
        .read(|workspace| context.write_thread(workspace, id).cloned())??;
    let snapshot = stable_runs(&source, run_id)?;
    let target = input
        .target_thread_id
        .ok_or_else(|| Error::invalid("targetThreadId is required"))?;
    let delta = snapshot
        .get(source.metadata.inherited_runs..)
        .unwrap_or_default();
    let text = portable_context(&source, delta);
    let (_, sequence) = context.service.edit(|workspace| {
        context.write_thread(workspace, id)?;
        let target_thread = context.write_thread(workspace, &target)?;
        if target == id
            || target_thread.project_id != source.project_id
            || !related(workspace, &source, target_thread)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a related target thread in the same project.",
            ));
        }
        workspace.context_transfers.push(ContextTransfer {
            id: Uuid::new_v4(),
            source_thread: id.to_owned(),
            target_thread: target.clone(),
            status: "resolved_portable".into(),
            context: Some(text),
        });
        Ok(())
    })?;
    Ok(json!({"sequence":sequence,"targetThreadId":target}))
}

fn related(
    workspace: &t3coder_core::orchestration::Workspace,
    left: &Thread,
    right: &Thread,
) -> bool {
    fn ancestor(
        workspace: &t3coder_core::orchestration::Workspace,
        thread: &Thread,
        id: &str,
    ) -> bool {
        let mut parent = thread.metadata.parent_thread.as_deref();
        while let Some(current) = parent {
            if current == id {
                return true;
            }
            parent = workspace
                .threads
                .get(current)
                .and_then(|thread| thread.metadata.parent_thread.as_deref());
        }
        false
    }
    ancestor(workspace, left, &right.id) || ancestor(workspace, right, &left.id)
}
