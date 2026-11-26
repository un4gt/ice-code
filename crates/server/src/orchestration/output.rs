use serde_json::Value;
use t3coder_core::orchestration::{RunOutput, Thread};

use super::{Orchestration, Run, RunStatus, Uuid, Workspace, io};

pub(crate) fn validate_output_request(
    schema: &Value,
    text: &str,
    has_attachments: bool,
) -> io::Result<()> {
    let command = text.trim().to_ascii_lowercase();
    if !has_attachments
        && (matches!(command.as_str(), "/compact" | "/logout" | "/goal")
            || command.starts_with("/goal "))
    {
        return Err(invalid(
            "A command cannot be asked for a result. Ask for it in a message.",
        ));
    }
    if !schema.is_object() || schema.to_string().encode_utf16().count() > 32_000 {
        return Err(invalid(
            "outputSchema must be a JSON Schema object of at most 32000 characters.",
        ));
    }
    validator(schema)?;
    Ok(())
}

fn validator(schema: &Value) -> io::Result<jsonschema::Validator> {
    jsonschema::draft202012::options()
        .build(schema)
        .map_err(|_| invalid("The output schema is not a usable JSON Schema."))
}

fn output_run(thread: &Thread, current: Uuid) -> Option<&Run> {
    let active = thread
        .runs
        .last()
        .filter(|run| run.id == current && run.status.is_active())?;
    if active.output_schema.is_some() {
        return Some(active);
    }
    thread.runs.iter().rev().find(|candidate| {
        candidate.status == RunStatus::Completed
            && candidate.output_schema.is_some()
            && candidate.output.is_none()
    })
}

impl Orchestration {
    pub(super) fn output_instructions(
        &self,
        thread: &str,
        active: Uuid,
    ) -> io::Result<Option<String>> {
        self.read(|workspace| {
            let run = output_run(workspace.threads.get(thread)?, active)?;
            let schema = run.output_schema.as_ref()?;
            Some(format!(
                "When the work is done, call ice_submit_output once with json set to JSON text matching this JSON Schema:\n{schema}\nIf the submission is rejected, fix the reported error and submit again."
            ))
        })
    }

    pub(crate) fn submit_output(
        &self,
        thread: &str,
        active: Uuid,
        json: &str,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<Uuid> {
        if json.encode_utf16().count() > 200_000 {
            return Err(invalid("The JSON result is larger than 200000 characters."));
        }
        let value: Value =
            serde_json::from_str(json).map_err(|_| invalid("json is not valid JSON text."))?;
        let (run_id, _) = self.edit(|workspace| {
            authorize(workspace)?;
            let thread = workspace.thread_mut(thread)?;
            let run = output_run(thread, active).ok_or_else(|| {
                invalid("This turn was not asked for a result. Reply in your message instead.")
            })?;
            let schema = run.output_schema.as_ref().expect("requested output");
            if let Err(error) = validator(schema)?.validate(&value) {
                let detail = error.to_string().chars().take(2000).collect::<String>();
                return Err(invalid(format!(
                    "The result does not match the schema.\n{detail}"
                )));
            }
            let id = run.id;
            let run = thread
                .runs
                .iter_mut()
                .find(|run| run.id == id)
                .expect("output run");
            run.output = Some(RunOutput { value });
            Ok(id)
        })?;
        Ok(run_id)
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
