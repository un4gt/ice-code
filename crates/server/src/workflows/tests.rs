use super::*;
use crate::orchestration::Orchestration;
use std::fs;

async fn until(engine: &Workflows, id: &str, status: &str) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let detail = engine
                .call(&json!({"action":"read","runId":id}), "fixture")
                .await?;
            if detail["run"]["status"] == status {
                return Ok(detail);
            }
            if detail["run"]["status"] == "paused" {
                return Err(invalid(detail["run"]["detail"].to_string()));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(io::Error::other)?
}

#[actix_web::test]
#[ignore = "requires Node with effect 4 on NODE_PATH"]
async fn journal_survives_restart_and_deduplicates_start_and_signal() -> Result<()> {
    let home = tempfile::tempdir()?;
    let directory = home.path().join("workflows");
    let userdata = home.path().join("userdata");
    fs::create_dir(&directory)?;
    fs::create_dir(&userdata)?;
    fs::write(
        directory.join("release.mjs"),
        r#"
import {appendFileSync} from 'node:fs';
export default Ice.workflow("release",{version:1,payload:Schema.Struct({name:Schema.String})},Effect.fn(function*(p){
  const notes=yield* Ice.step("notes",{returns:Schema.String},Effect.gen(function* () {
    yield* Ice.store.entry("last-release", Schema.String).set(p.name);
    appendFileSync("calls","x");
    return p.name;
  }));
  const answer=yield* Ice.ask("ship",{title:notes,choices:["Ship","Hold"]});
  return Option.isSome(answer) && answer.value.choice==="Ship";
}));"#,
    )?;
    fs::write(
        directory.join("incoming.mjs"),
        r#"
export default Ice.workflow("incoming", {
  version: 1,
  payload: Ice.WebhookRequest,
  triggers: [Ice.webhook("change", {key: req => req.headers["x-change"]})],
}, req => Effect.succeed(req.body));"#,
    )?;
    let service = Orchestration::open(&userdata)?;
    let start = json!({"action":"start","workflow":"release","input":{"name":"notes"},"idempotencyKey":"1"});
    let run = service.workflows.call(&start, "fixture").await?;
    let id = field(&run["run"], "runId")?.to_owned();
    until(&service.workflows, &id, "waiting").await?;
    assert_eq!(
        service.workflows.call(&start, "fixture").await?["run"]["runId"],
        id
    );
    service.shutdown().await;
    drop(service);
    let service = Orchestration::open(&userdata)?;
    let signal = json!({"action":"signal","runId":id,"wait":"ship","value":{"choice":"Ship"},"signalId":"answer"});
    for _ in 0..2 {
        assert_eq!(
            service.workflows.call(&signal, "reader").await?["delivery"],
            "delivered"
        );
    }
    let done = until(&service.workflows, &id, "completed").await?;
    assert_eq!(done["run"]["result"], true);
    assert_eq!(fs::read_to_string(directory.join("calls"))?, "x");
    let stored = service
        .workflows
        .call(&json!({"action":"store","key":"last-release"}), "fixture")
        .await?;
    assert_eq!(stored["entries"][0]["value"], "notes");
    let hooks = service
        .workflows
        .call(&json!({"action":"hooks"}), "fixture")
        .await?;
    let path = field(&hooks["hooks"][0], "path")?;
    let token = path
        .rsplit('/')
        .next()
        .ok_or_else(|| invalid("Missing hook token"))?;
    let input = json!({"method":"POST","headers":{"x-change":"42"},"body":"arrived","query":""});
    let first = service
        .workflows
        .webhook(token, input.clone(), "one".into())
        .await?;
    let duplicate = service
        .workflows
        .webhook(token, input, "two".into())
        .await?;
    let hook_run = field(&first["run"], "runId")?;
    assert_eq!(duplicate["run"]["runId"], hook_run);
    assert_eq!(
        until(&service.workflows, hook_run, "completed").await?["run"]["result"],
        "arrived"
    );
    service.shutdown().await;
    Ok(())
}

#[test]
fn due_timer_fires_once_and_removed_hooks_are_revoked() -> Result<()> {
    let root = tempfile::tempdir()?;
    let engine = Workflows::open(root.path())?;
    engine.transaction(|db| {
        let timer = json!({"workflow":"release","name":"minute","version":1,"kind":"schedule","schedule":{"type":"interval","everyMs":60000}});
        let hook = json!({"workflow":"release","name":"incoming","kind":"webhook"});
        let registered = triggers::sync(db, &[timer.clone(), hook.clone()])?;
        assert_eq!(registered, triggers::sync(db, &[timer.clone(), hook])?);
        db.execute("UPDATE workflow_timers SET next='2025-01-01T00:00:00Z'", []).map_err(io::Error::other)?;
        triggers::fire(db)?;
        triggers::fire(db)?;
        let started = runs(db)?;
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].input["scheduledAt"], "2025-01-01T00:00:00Z");
        assert!(triggers::sync(db, &[timer])?.is_empty());
        let count: i64 = db.query_row("SELECT COUNT(*) FROM hooks", [], |r| r.get(0)).map_err(io::Error::other)?;
        assert_eq!(count, 0);
        Ok(())
    })
}
