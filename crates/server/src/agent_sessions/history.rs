use super::HistoryTurn;
use ice::{
    client::SessionMessage,
    orchestration::{ModelSelection, Run, RunStatus, ThreadImportSource, TurnOptions},
};
use ring::digest;

pub(crate) fn imported_thread_id(source: &ThreadImportSource) -> String {
    let payload = format!(
        "{}\n{}\n{}",
        source.environment_id, source.thread_id, source.handoff_id
    );
    let hash = digest::digest(&digest::SHA256, payload.as_bytes());
    let hex: String = hash
        .as_ref()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("thread:import:{hex}")
}

fn saved_run(
    model: &ModelSelection,
    options: &TurnOptions,
    id: String,
    prompt: &str,
    at: &str,
) -> Run {
    let mut run = Run::new(
        model.clone(),
        options.clone(),
        id,
        prompt.to_owned(),
        Vec::new(),
    );
    run.requested_at = at.to_owned();
    run.started_at = Some(at.to_owned());
    run.completed_at = Some(at.to_owned());
    run.status = RunStatus::Completed;
    run
}

fn append_reply(run: &mut Run, id: String, text: &str, at: &str) {
    run.update_reply(id, text, true);
    if let Some(reply) = run.replies.last_mut() {
        reply.created_at = at.to_owned();
        reply.updated_at = at.to_owned();
    }
    run.completed_at = Some(at.to_owned());
}

pub(crate) fn build_history_runs(
    messages: &[SessionMessage],
    model: &ModelSelection,
    options: &TurnOptions,
    thread_id: &str,
) -> Vec<Run> {
    let mut runs = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let at = &message.created_at;
        match message.role.as_str() {
            "user" => {
                let mut run = saved_run(
                    model,
                    options,
                    format!("{thread_id}:imported:{index}"),
                    &message.text,
                    at,
                );
                run.fresh_context = message.fresh_context;
                runs.push(run);
            }
            "assistant" => {
                if runs.is_empty() {
                    runs.push(saved_run(
                        model,
                        options,
                        format!("{thread_id}:imported:seed-{index}"),
                        "",
                        at,
                    ));
                }
                if let Some(run) = runs.last_mut() {
                    append_reply(
                        run,
                        format!("{thread_id}:imported:reply:{index}"),
                        &message.text,
                        at,
                    );
                }
            }
            _ => {}
        }
    }
    runs
}

pub(super) fn native_runs(
    turns: Vec<HistoryTurn>,
    model: &ModelSelection,
    options: &TurnOptions,
    thread_id: &str,
    native_id: &str,
) -> Vec<Run> {
    turns
        .into_iter()
        .enumerate()
        .map(|(index, turn)| {
            let mut run = saved_run(
                model,
                options,
                format!("{thread_id}:native:{index}"),
                &turn.prompt,
                &turn.created_at,
            );
            run.provider_thread_id = Some(native_id.to_owned());
            run.provider_turn_id = turn.id;
            if !turn.response.is_empty() {
                append_reply(
                    &mut run,
                    format!("{thread_id}:native:reply:{index}"),
                    &turn.response,
                    &turn.created_at,
                );
            }
            run
        })
        .collect()
}
