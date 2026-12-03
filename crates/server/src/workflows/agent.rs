use super::*;
use crate::orchestration::{NewThread, Orchestration, Prompt};
use t3coder_core::orchestration::{ModelSelection, RunStatus};

pub(super) fn advance(service: &Arc<Orchestration>, run: &mut Run) -> Result<()> {
    let wait = run.wait.as_ref().ok_or_else(|| invalid("No agent step"))?;
    let options = &wait["options"];
    let step = field(wait, "name")?;
    let attempts = run
        .steps
        .last()
        .and_then(|s| s["attempts"].as_u64())
        .unwrap_or(1);
    let key = serde_json::to_vec(&(field(&run.summary, "runId")?, step, attempts))?;
    let id = Uuid::new_v5(&Uuid::NAMESPACE_OID, &key).to_string();
    let existing = service.read(|ws| ws.threads.get(&id).and_then(|t| t.runs.last()).cloned())?;
    if let Some(turn) = existing {
        if turn.status.is_active() {
            if wait["due"].as_i64().is_some_and(|due| due <= millis()) {
                service.interrupt(&id, turn.id)?;
                return Err(invalid("Agent step timed out"));
            }
            return Ok(());
        }
        if turn.status != RunStatus::Completed {
            return Err(invalid(
                turn.error
                    .unwrap_or_else(|| "Agent turn interrupted".into()),
            ));
        }
        let said = turn
            .replies
            .last()
            .map(|r| r.text.clone())
            .unwrap_or_default();
        let value = if options["outputSchema"].is_object() {
            turn.output
                .ok_or_else(|| invalid("Agent did not submit structured output"))?
                .value
        } else {
            json!(said)
        };
        if let Some(step) = run.steps.last_mut() {
            step["said"] = json!(said);
        }
        return run.answer(value, false);
    }
    for field in ["environment", "thread", "workspace", "issue"] {
        if !options[field].is_null() {
            return Err(invalid(format!(
                "Local agent steps do not support {field} overrides"
            )));
        }
    }
    let project = service.read(|ws| {
        let selected = match options["project"].as_str() {
            Some(id) => ws.projects.get(id).or_else(|| {
                ws.projects
                    .values()
                    .find(|p| p.title == id || p.root.to_str() == Some(id))
            }),
            None if ws.projects.len() == 1 => ws.projects.values().next(),
            _ => None,
        };
        selected
            .cloned()
            .ok_or_else(|| invalid("Select a registered project for the agent step"))
    })??;
    let model: ModelSelection = if options["model"].is_null() {
        project
            .default_model
            .ok_or_else(|| invalid("Select an agent model or configure the project default"))?
    } else {
        serde_json::from_value(options["model"].clone())?
    };
    let mut modes = project.default_model_options.unwrap_or_default();
    if let Some(mode) = options["runtimeMode"].as_str() {
        modes.permissions = Some(serde_json::from_value(json!(mode))?);
    }
    if let Some(mode) = options["interactionMode"].as_str() {
        modes.interaction_mode = serde_json::from_value(json!(mode))?;
    }
    let schema = options.get("outputSchema").cloned();
    if let Some(schema) = schema.as_ref() {
        crate::orchestration::validate_output_request(schema, field(options, "brief")?, false)?;
    }
    service.open_thread(
        NewThread {
            id: id.clone(),
            project_id: project.id,
            title: options["title"].as_str().unwrap_or(step).into(),
            model,
            branch: None,
        },
        Some(Prompt {
            id: id.clone(),
            text: field(options, "brief")?.into(),
            model: None,
            options: modes,
            attachments: vec![],
            output_schema: schema,
        }),
    )?;
    if let Some(step) = run.steps.last_mut() {
        step["threadId"] = json!(id);
    }
    Ok(())
}
