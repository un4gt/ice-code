use super::*;

pub(super) fn existing(db: &Connection, workflow: &str, key: &str) -> Result<Option<Run>> {
    let id: Option<String> = db
        .query_row(
            "SELECT id FROM runs WHERE workflow=?1 AND request_key=?2",
            [workflow, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(io::Error::other)?;
    id.map(|id| get(db, &id)).transpose()
}

pub(super) fn start(
    db: &Connection,
    workflow: &str,
    key: &str,
    version: u64,
    input: Value,
) -> Result<Run> {
    if let Some(run) = existing(db, workflow, key)? {
        return Ok(run);
    }
    let id = Uuid::new_v4().to_string();
    let now = timestamp();
    let summary = json!({
        "runId":id,"workflow":workflow,"version":version,"title":workflow,
        "status":"running","detail":null,"result":null,"pauses":0,"retired":false,
        "resumesAt":null,"parentRunId":null,"parentStep":null,
        "startedAt":now,"updatedAt":now,"endedAt":null
    });
    let run = Run {
        summary,
        input,
        steps: Vec::new(),
        wait: None,
    };
    db.execute(
        "INSERT INTO runs VALUES(?1,?2,?3,?4)",
        params![id, workflow, key, serde_json::to_string(&run)?],
    )
    .map_err(io::Error::other)?;
    Ok(run)
}

fn matches(summary: &Value, args: &Value) -> bool {
    let status = args["status"]
        .as_str()
        .map_or(summary["status"] != "skipped", |s| summary["status"] == s);
    let tag = args["tag"].as_str().is_none_or(|v| {
        summary["tags"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|t| t == v))
    });
    let subject = args["subject"].as_str().is_none_or(|v| {
        summary["subject"] == v || summary["subject"]["key"] == v || summary["subject"]["url"] == v
    });
    status && tag && subject
}

pub(super) fn dispatch(
    engine: &Workflows,
    db: &Connection,
    action: &str,
    args: &Value,
    actor: &str,
) -> Result<Value> {
    match action {
        "read" => Ok(get(db, field(args, "runId")?)?.detail()),
        "list" => {
            let runs = runs(db)?
                .into_iter()
                .map(|run| run.summary)
                .filter(|s| matches(s, args))
                .take(500)
                .collect::<Vec<_>>();
            Ok(json!({"runs":runs}))
        }
        "questions" => {
            let mut questions = Vec::new();
            for run in runs(db)?.into_iter().rev() {
                let Some(wait) = run.wait.filter(|w| w["kind"] == "ask") else {
                    continue;
                };
                if !args["kind"].is_null() && args["kind"] != wait["options"]["kind"] {
                    continue;
                }
                let mut question = json!({"runId":run.summary["runId"],"name":wait["name"],"request":wait["options"],"askedAt":wait["askedAt"],"thread":null});
                if let Some(kind) = wait["options"].get("kind") {
                    question["kind"] = kind.clone();
                }
                questions.push(question);
            }
            Ok(json!({"questions":questions}))
        }
        "store" | "store_set" | "store_delete" => store::action(db, action, args),
        "signal" => signal(db, args, actor),
        "resume" | "cancel" | "withdraw" => {
            let mut run = get(db, field(args, "runId")?)?;
            match action {
                "withdraw" => {
                    let name = field(args, "wait")?;
                    let open = run
                        .wait
                        .as_ref()
                        .is_some_and(|w| w["name"] == name && w["kind"] == "ask");
                    if open {
                        run.answer(Value::Null, true)?;
                        save(db, &run)?;
                    }
                    let mut detail = run.detail();
                    detail["withdrawal"] = json!(if open { "withdrawn" } else { "not_open" });
                    return Ok(detail);
                }
                "resume" => {
                    if run.summary["status"] != "paused" {
                        return Err(invalid("Only paused runs can resume"));
                    }
                    run.status("running", Value::Null);
                    run.summary["resumesAt"] = Value::Null;
                }
                _ if run.summary["endedAt"].is_null() => {
                    if run.wait.as_ref().is_some_and(|w| w["kind"] == "agent")
                        && let Some(id) =
                            run.steps.last().and_then(|step| step["threadId"].as_str())
                        && let Some(service) = engine.service.get().and_then(Weak::upgrade)
                        && let Some(turn) = service.read(|ws| {
                            ws.threads
                                .get(id)?
                                .runs
                                .last()
                                .filter(|r| r.status.is_active())
                                .map(|r| r.id)
                        })?
                    {
                        service.interrupt(id, turn)?;
                    }
                    run.wait = None;
                    run.status("cancelled", args["reason"].clone());
                }
                _ => {}
            }
            save(db, &run)?;
            Ok(run.detail())
        }
        _ => Err(invalid("Unknown workflow action")),
    }
}
