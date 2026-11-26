use std::{fs, io, path::PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{Schedule, ScheduledRunStatus, ScheduledTask, Workspace};
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
};
use crate::orchestration::{SecretStore, next_scheduled_run};

pub(super) fn definitions() -> Vec<Value> {
    let field = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    vec![
        tools::definition(
            "schedule_task",
            "Create or update a scheduled prompt. Triggers include interval, fixed_time, once, and webhook.",
            json!({"projectId":field,"scheduledTaskId":field,"prompt":field,"title":field,"enabled":flag,
                "bindToCurrentThread":flag,"freshSession":flag,"clientRequestId":field,
                "schedule":{"type":"object","properties":{"type":{"enum":["interval","fixed_time","once","webhook"]},
                    "everyMs":{"type":"integer","minimum":60000},"timeOfDay":field,"weekdays":{"type":"array","items":{"type":"integer","minimum":0,"maximum":6}},
                    "runAt":field,"signature":{"type":["object","null"],"properties":{
                        "header":field,"encoding":{"enum":["hex","base64"]},"prefix":field,"secretRef":field,"secret":field
                    },"required":["header","encoding","prefix"]}},"required":["type"]}}),
            &[],
            false,
        ),
        tools::definition(
            "list_scheduled_tasks",
            "Read scheduled tasks for the project.",
            json!({"projectId":field,"scheduledTaskId":field}),
            &[],
            true,
        ),
        tools::definition(
            "delete_scheduled_task",
            "Delete a scheduled task.",
            json!({"scheduledTaskId":field}),
            &["scheduledTaskId"],
            false,
        ),
        tools::definition(
            "run_scheduled_task_now",
            "Run a saved scheduled task now.",
            json!({"taskId":field}),
            &["taskId"],
            false,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Save {
    project_id: Option<String>,
    scheduled_task_id: Option<Uuid>,
    prompt: Option<String>,
    title: Option<String>,
    enabled: Option<bool>,
    bind_to_current_thread: Option<bool>,
    fresh_session: Option<bool>,
    client_request_id: Option<String>,
    schedule: Option<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Filter {
    project_id: Option<String>,
    scheduled_task_id: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delete {
    scheduled_task_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunNow {
    task_id: Uuid,
}

pub(super) fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    match name {
        "schedule_task" => save(context, tools::decode(args)?),
        "list_scheduled_tasks" => {
            let input: Filter = tools::decode(args)?;
            Ok(context.service.read(|workspace| -> io::Result<_> {
                let caller = context.active_caller(workspace)?;
                let project = input.project_id.as_deref().unwrap_or(&caller.project_id);
                let tasks = workspace
                    .scheduled_tasks
                    .values()
                    .filter(|task| {
                        task.project_id == project
                            && input.scheduled_task_id.is_none_or(|id| task.id == id)
                    })
                    .map(project_task)
                    .collect::<Vec<_>>();
                Ok(json!({"tasks":tasks}))
            })??)
        }
        "delete_scheduled_task" => {
            let input: Delete = tools::decode(args)?;
            let (deleted, _) = context.service.edit(|workspace| {
                context.active_caller(workspace)?;
                if let Some(task) = workspace.scheduled_tasks.get(&input.scheduled_task_id) {
                    check_mode(context, workspace, task)?;
                }
                Ok(workspace
                    .scheduled_tasks
                    .remove(&input.scheduled_task_id)
                    .is_some())
            })?;
            Ok(json!({"scheduledTaskId":input.scheduled_task_id,"deleted":deleted}))
        }
        "run_scheduled_task_now" => {
            context.can_write_environment()?;
            let input: RunNow = tools::decode(args)?;
            let task = context.service.run_scheduled(input.task_id, |workspace| {
                context.active_caller(workspace)?;
                if let Some(task) = workspace.scheduled_tasks.get(&input.task_id) {
                    check_mode(context, workspace, task)?;
                }
                Ok(())
            })?;
            let mut result = json!({"taskId":task.id,"threadId":task.last_thread,
                "lastRunStatus":task.last_run_status,"lastRunError":task.last_run_error,
                "runCount":task.run_count,"nextRunAt":task.next_run_at});
            if let Some(id) = task.last_thread {
                result["link"] = json!(context.link(&id));
            }
            Ok(result)
        }
        _ => Err(Error::invalid("Unknown scheduled task tool.")),
    }
}

fn save(context: &Context<'_>, input: Save) -> Result<Value> {
    let schedule = input
        .schedule
        .map(|value| -> Result<Schedule> {
            let value = match value {
                Value::String(value) => serde_json::from_str(&value)
                    .map_err(|error| Error::invalid(error.to_string()))?,
                value => value,
            };
            let schedule: Schedule = tools::decode(value)?;
            if matches!(schedule,Schedule::Interval{every_ms} if every_ms<60_000) {
                return Err(Error::invalid("The minimum interval is 60000 ms."));
            }
            Ok(schedule)
        })
        .transpose()?;
    let title = input
        .title
        .as_deref()
        .map(|title| tools::text(title, "title", 512))
        .transpose()?
        .map(str::to_owned);
    let prompt = input
        .prompt
        .as_deref()
        .map(|prompt| tools::text(prompt, "prompt", 120_000))
        .transpose()?
        .map(str::to_owned);
    let key = threads::command_id(context, "schedule", input.client_request_id.as_deref())?;
    let generated = Uuid::parse_str(&key).map_err(io::Error::other)?;
    let mut changes = SigningKeyChange::default();
    let outcome = context.service.edit(|workspace| {
        let caller = context.active_caller(workspace)?;
        if input.scheduled_task_id.is_none()
            && let Some(existing) = workspace.scheduled_tasks.get(&generated)
        {
            return Ok(project_task(existing));
        }
        let existing = input
            .scheduled_task_id
            .map(|id| {
                workspace
                    .scheduled_tasks
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| invalid("The scheduled task was not found."))
            })
            .transpose()?;
        if let Some(task) = &existing {
            check_mode(context, workspace, task)?;
            if task.last_save_request == Some(generated) {
                return Ok(project_task(task));
            }
        }
        let project = existing
            .as_ref()
            .map(|task| task.project_id.clone())
            .or(input.project_id.clone())
            .unwrap_or_else(|| caller.project_id.clone());
        if !workspace.projects.contains_key(&project) {
            return Err(invalid("The project was not found."));
        }
        let mut task = if let Some(task) = existing.clone() {
            task
        } else {
            let prompt = prompt
                .clone()
                .ok_or_else(|| invalid("prompt is required"))?;
            let schedule = schedule
                .clone()
                .ok_or_else(|| invalid("schedule is required"))?;
            let bound = (input
                .bind_to_current_thread
                .unwrap_or(project == caller.project_id))
            .then(|| caller.id.clone());
            ScheduledTask {
                id: generated,
                title: prompt
                    .lines()
                    .next()
                    .unwrap_or("Scheduled task")
                    .chars()
                    .take(80)
                    .collect(),
                prompt,
                project_id: project.clone(),
                thread_id: bound,
                fresh_session: false,
                enabled: true,
                schedule,
                webhook_signing_key: None,
                last_save_request: None,
                next_run_at: None,
                model: caller.model.clone(),
                options: threads::defaults(caller),
                last_run_id: None,
                last_thread: None,
                last_run_status: ScheduledRunStatus::Never,
                last_run_error: None,
                run_count: 0,
            }
        };
        if let Some(bind) = input.bind_to_current_thread {
            task.thread_id = bind.then(|| caller.id.clone());
            if !bind && input.fresh_session.is_none() {
                task.fresh_session = false;
            }
        }
        if task.thread_id.as_deref() == Some(caller.id.as_str()) && caller.project_id != project {
            return Err(invalid(
                "bindToCurrentThread binds only within the current project.",
            ));
        }
        if let Some(enabled) = input.enabled {
            task.enabled = enabled;
        }
        if let Some(fresh) = input.fresh_session {
            task.fresh_session = fresh;
        }
        if let Some(title) = title {
            task.title = title;
        }
        if let Some(prompt) = prompt {
            task.prompt = prompt;
        }
        if let Some(schedule) = schedule {
            task.schedule = schedule;
            changes.apply(context, &mut task)?;
        }
        let unchanged = existing.as_ref().is_some_and(|previous| {
            previous.schedule == task.schedule && previous.enabled == task.enabled
        });
        if !task.enabled {
            task.next_run_at = None;
        } else if !unchanged {
            let now = chrono::Utc::now();
            let next = next_scheduled_run(&task.schedule, now, false)?;
            if matches!(&task.schedule, Schedule::Once { .. })
                && next
                    .as_deref()
                    .and_then(|at| at.parse::<chrono::DateTime<chrono::Utc>>().ok())
                    .is_some_and(|at| at <= now)
            {
                return Err(invalid("An enabled one-time task needs a future runAt."));
            }
            task.next_run_at = next;
        }
        task.last_save_request = Some(generated);
        let result = project_task(&task);
        workspace.scheduled_tasks.insert(task.id, task);
        Ok(result)
    });
    let (result, _) = outcome?;
    changes.commit();
    Ok(result)
}

fn check_mode(
    context: &Context<'_>,
    workspace: &Workspace,
    task: &ScheduledTask,
) -> io::Result<()> {
    let bound = task
        .thread_id
        .as_ref()
        .and_then(|thread| workspace.threads.get(thread))
        .map(threads::defaults);
    for options in std::iter::once(&task.options).chain(bound.as_ref()) {
        threads::target_mode(context, options.permissions)
            .and_then(|_| threads::target_interaction(context, Some(options.interaction_mode)))
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "The scheduled task's modes exceed this thread's modes.",
                )
            })?;
    }
    Ok(())
}

fn project_task(task: &ScheduledTask) -> Value {
    let mut result = json!({"scheduledTaskId":task.id,"title":task.title,"prompt":task.prompt,"enabled":task.enabled,
        "projectId":task.project_id,"boundThreadId":task.thread_id,"freshSession":task.fresh_session,"schedule":task.schedule,
        "nextRunAt":task.next_run_at,"lastRunStatus":task.last_run_status});
    if matches!(task.schedule, Schedule::Webhook { .. }) {
        result["webhookSignature"] = json!(if task.webhook_signing_key.is_some() {
            "set"
        } else {
            "none"
        });
    }
    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignatureInput {
    header: String,
    encoding: String,
    prefix: String,
    secret: Option<String>,
    secret_ref: Option<String>,
}

#[derive(Default)]
struct SigningKeyChange {
    created: Option<PathBuf>,
    lease: Option<(PathBuf, PathBuf)>,
}

impl SigningKeyChange {
    fn apply(&mut self, context: &Context<'_>, task: &mut ScheduledTask) -> io::Result<()> {
        let Schedule::Webhook {
            signature: Some(config),
        } = &mut task.schedule
        else {
            task.webhook_signing_key = None;
            return Ok(());
        };
        let input: SignatureInput = serde_json::from_value(std::mem::take(config))
            .map_err(|_| invalid("Pass a webhook signature header, encoding and prefix."))?;
        let header =
            actix_web::http::header::HeaderName::from_bytes(input.header.trim().as_bytes())
                .map_err(|_| invalid("Pass a valid webhook signature header."))?;
        if !matches!(input.encoding.as_str(), "hex" | "base64") {
            return Err(invalid("The signature encoding must be hex or base64."));
        }
        let store = SecretStore::open(context.service.userdata())?;
        let id = Uuid::new_v4();
        if let Some(reference) = input.secret_ref {
            let (value, reference) = store.read_reference(&reference, &task.project_id)?;
            self.created = Some(store.save_signing_key(id, &value)?);
            let leased = reference.with_file_name(format!("lease-{id}"));
            fs::rename(&reference, &leased)?;
            self.lease = Some((reference, leased));
            task.webhook_signing_key = Some(id);
        } else if let Some(secret) = input.secret {
            let secret = secret.trim();
            if secret.is_empty() || secret.len() > 256 * 1024 {
                return Err(invalid(
                    "The signing secret must be nonempty and at most 256 KiB.",
                ));
            }
            self.created = Some(store.save_signing_key(id, secret)?);
            task.webhook_signing_key = Some(id);
        } else if task
            .webhook_signing_key
            .is_none_or(|id| !store.signing_key(id).is_file())
        {
            return Err(invalid("A webhook signature check needs a signing secret."));
        }
        *config = json!({"header":header.as_str(),"encoding":input.encoding,"prefix":input.prefix});
        Ok(())
    }

    fn commit(&mut self) {
        self.created = None;
        if let Some((_, leased)) = self.lease.take() {
            let _ = fs::remove_file(leased);
        }
    }
}

impl Drop for SigningKeyChange {
    fn drop(&mut self) {
        if let Some(created) = self.created.take() {
            let _ = fs::remove_file(created);
        }
        if let Some((reference, leased)) = self.lease.take() {
            let _ = fs::rename(leased, reference);
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
