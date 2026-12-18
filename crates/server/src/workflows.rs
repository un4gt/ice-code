use ice::orchestration::timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Notify,
};
use uuid::Uuid;
mod actions;
mod agent;
mod store;
#[cfg(test)]
mod tests;
mod triggers;

type Result<T> = io::Result<T>;
fn invalid(s: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.into())
}
fn field<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    a[k].as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid(format!("Expected {k}")))
}
fn millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) async fn receive(
    req: actix_web::HttpRequest,
    token: actix_web::web::Path<Uuid>,
    body: actix_web::web::Bytes,
    state: actix_web::web::Data<crate::ServerState>,
) -> actix_web::HttpResponse {
    let headers: std::collections::BTreeMap<_, _> = req
        .headers()
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "authorization" | "cookie" | "proxy-authorization"
            )
        })
        .filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?)))
        .collect();
    let delivery = [
        "x-github-delivery",
        "x-gitea-delivery",
        "x-gitlab-event-uuid",
        "linear-delivery",
        "webhook-id",
        "idempotency-key",
    ]
    .iter()
    .find_map(|&name| headers.get(name).map(|id| format!("{name}:{id}")))
    .unwrap_or_else(|| Uuid::new_v4().to_string());
    let input = json!({"method":"POST","headers":headers,"query":req.query_string(),"body":String::from_utf8_lossy(&body)});
    match state
        .orchestration
        .workflows
        .webhook(&token.to_string(), input, delivery)
        .await
    {
        Ok(value) => {
            actix_web::HttpResponse::Accepted().json(json!({"runId":value["run"]["runId"]}))
        }
        Err(e) => match e.kind() {
            io::ErrorKind::NotFound => {
                actix_web::HttpResponse::NotFound().json(json!({"error":"hook_not_found"}))
            }
            io::ErrorKind::WouldBlock => actix_web::HttpResponse::TooManyRequests()
                .insert_header(("Retry-After", "60"))
                .json(json!({"error":"rate_limited"})),
            io::ErrorKind::InvalidInput => {
                actix_web::HttpResponse::BadRequest().json(json!({"error":"invalid_request"}))
            }
            _ => actix_web::HttpResponse::InternalServerError().finish(),
        },
    }
}

pub(crate) struct Workflows {
    service: std::sync::OnceLock<Weak<crate::orchestration::Orchestration>>,
    directory: PathBuf,
    db: Mutex<Connection>,
    wake: Arc<Notify>,
    cancelled: tokio::sync::broadcast::Sender<String>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[derive(Serialize, Deserialize)]
struct Run {
    summary: Value,
    input: Value,
    steps: Vec<Value>,
    wait: Option<Value>,
}
impl Run {
    fn detail(&self) -> Value {
        let mut steps = self.steps.clone();
        for step in &mut steps {
            if let Some(fields) = step.as_object_mut() {
                fields.remove("withdrawn");
            }
        }
        json!({"run":self.summary,"steps":steps})
    }
    fn status(&mut self, status: &str, detail: Value) {
        self.summary["status"] = json!(status);
        self.summary["updatedAt"] = json!(timestamp());
        self.summary["detail"] = detail;
        if matches!(status, "completed" | "cancelled" | "stopped" | "skipped") {
            self.summary["endedAt"] = self.summary["updatedAt"].clone();
        }
    }
    fn answer(&mut self, value: Value, withdraw: bool) -> Result<()> {
        let wait = self.wait.take().ok_or_else(|| invalid("No open wait"))?;
        let step = self
            .steps
            .iter_mut()
            .find(|s| s["name"] == wait["name"])
            .ok_or_else(|| invalid("Missing journal step"))?;
        step["result"] = value;
        step["withdrawn"] = json!(withdraw);
        step["endedAt"] = json!(timestamp());
        step["status"] = json!("completed");
        self.status("running", Value::Null);
        Ok(())
    }
}
fn save(db: &Connection, run: &Run) -> Result<()> {
    let id = field(&run.summary, "runId")?;
    db.execute(
        "UPDATE runs SET data=?1 WHERE id=?2",
        params![serde_json::to_string(run)?, id],
    )
    .map_err(io::Error::other)?;
    Ok(())
}
fn get(db: &Connection, id: &str) -> Result<Run> {
    let text: Option<String> = db
        .query_row("SELECT data FROM runs WHERE id=?1", [id], |r| r.get(0))
        .optional()
        .map_err(io::Error::other)?;
    serde_json::from_str(&text.ok_or_else(|| invalid("Workflow run not found"))?)
        .map_err(io::Error::other)
}
fn runs(db: &Connection) -> Result<Vec<Run>> {
    read_runs(db, "SELECT data FROM runs ORDER BY rowid DESC")
}

fn read_runs(db: &Connection, sql: &str) -> Result<Vec<Run>> {
    let mut stmt = db.prepare(sql).map_err(io::Error::other)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(io::Error::other)?;
    rows.map(|row| serde_json::from_str(&row.map_err(io::Error::other)?).map_err(io::Error::other))
        .collect()
}

impl Workflows {
    pub(crate) fn open(userdata: &Path) -> Result<Arc<Self>> {
        let directory = std::env::var_os("ICE_WORKFLOWS")
            .map(PathBuf::from)
            .unwrap_or_else(|| userdata.with_file_name("workflows"));
        let db = Connection::open(userdata.join("workflows.sqlite")).map_err(io::Error::other)?;
        db.execute_batch("PRAGMA journal_mode=WAL;
          CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY, workflow TEXT NOT NULL, request_key TEXT NOT NULL, data TEXT NOT NULL, UNIQUE(workflow,request_key));
          CREATE TABLE IF NOT EXISTS kv(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS signals(id TEXT PRIMARY KEY,workflow TEXT,channel TEXT,value TEXT NOT NULL,delivery TEXT NOT NULL,expires INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS workflow_timers(workflow TEXT NOT NULL,name TEXT NOT NULL, version INTEGER NOT NULL,schedule TEXT NOT NULL,next TEXT NOT NULL,PRIMARY KEY(workflow,name));
          CREATE TABLE IF NOT EXISTS hooks(workflow TEXT NOT NULL,name TEXT NOT NULL,token TEXT NOT NULL UNIQUE,PRIMARY KEY(workflow,name));").map_err(io::Error::other)?;
        let this = Arc::new(Self {
            service: Default::default(),
            directory,
            db: Mutex::new(db),
            wake: Default::default(),
            cancelled: tokio::sync::broadcast::channel(32).0,
            worker: Mutex::new(None),
        });
        Ok(this)
    }
    pub(crate) fn start(self: &Arc<Self>, service: &Arc<crate::orchestration::Orchestration>) {
        if self.service.set(Arc::downgrade(service)).is_ok()
            && let Ok(mut worker) = self.worker.lock()
        {
            *worker = Some(tokio::spawn(Self::worker(
                Arc::downgrade(self),
                self.wake.clone(),
            )));
        }
    }
    pub(crate) async fn shutdown(&self) {
        let worker = self.worker.lock().ok().and_then(|mut worker| worker.take());
        if let Some(worker) = worker {
            worker.abort();
            let _ = worker.await;
        }
    }
    fn transaction<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut db = self
            .db
            .lock()
            .map_err(|_| io::Error::other("Workflow database unavailable"))?;
        let tx = db.transaction().map_err(io::Error::other)?;
        let value = work(&tx)?;
        tx.commit().map_err(io::Error::other)?;
        Ok(value)
    }

    async fn invoke(&self, mut request: Value) -> Result<Value> {
        if !self.directory.is_dir() {
            return Err(invalid(format!(
                "No workflow definitions in {}",
                self.directory.display()
            )));
        }
        request["directory"] = json!(self.directory.canonicalize()?);
        let mut child = Command::new("node")
            .args([
                "--experimental-strip-types",
                "--input-type=module",
                "-e",
                include_str!("workflows/runner.mjs"),
            ])
            .current_dir(&self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Workflow stdin unavailable"))?;
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Workflow stdout unavailable"))?
            .take(4 * 1024 * 1024 + 1);
        let mut errors = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("Workflow stderr unavailable"))?
            .take(65536);
        let bytes = serde_json::to_vec(&request)?;
        let mut result = Vec::new();
        let mut diagnostic = Vec::new();
        let finished = tokio::time::timeout(Duration::from_secs(120), async {
            let (_, _, _, status) = tokio::try_join!(
                async move {
                    input.write_all(&bytes).await?;
                    input.shutdown().await
                },
                output.read_to_end(&mut result),
                errors.read_to_end(&mut diagnostic),
                child.wait()
            )?;
            Ok::<_, io::Error>(status)
        })
        .await;
        let status = match finished {
            Ok(Ok(status)) => status,
            other => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(other
                    .err()
                    .map(io::Error::other)
                    .unwrap_or_else(|| io::Error::other("Workflow bridge I/O failed")));
            }
        };
        if !status.success() {
            return Err(invalid(
                String::from_utf8_lossy(&diagnostic)
                    .chars()
                    .take(4096)
                    .collect::<String>(),
            ));
        }
        if result.len() > 4 * 1024 * 1024 {
            return Err(invalid("Step result exceeds 4 MiB"));
        }
        serde_json::from_slice(&result).map_err(io::Error::other)
    }

    pub(crate) async fn call(&self, a: &Value, actor: &str) -> Result<Value> {
        let action = field(a, "action")?;
        if action == "start" {
            let workflow = field(a, "workflow")?;
            let key = field(a, "idempotencyKey")?;
            if let Some(run) = self.transaction(|db| actions::existing(db, workflow, key))? {
                return Ok(run.detail());
            }
            let input = a.get("input").cloned().unwrap_or_else(|| json!({}));
            let def = self
                .invoke(json!({"mode":"validate","workflow":workflow,"input":input}))
                .await?;
            let version = def["version"]
                .as_u64()
                .ok_or_else(|| invalid("Expected a workflow version"))?;
            let result = self
                .transaction(|db| actions::start(db, workflow, key, version, input))?
                .detail();
            self.wake.notify_one();
            return Ok(result);
        }
        if action == "hooks" {
            return Ok(json!({"hooks":self.refresh_triggers().await?}));
        }
        let output = self.transaction(|db| actions::dispatch(self, db, action, a, actor))?;
        if action == "cancel" {
            let _ = self.cancelled.send(field(a, "runId")?.to_owned());
        }
        if matches!(action, "signal" | "resume" | "withdraw" | "cancel") {
            self.wake.notify_one();
        }
        Ok(output)
    }

    pub(crate) async fn webhook(&self, token: &str, request: Value, key: String) -> Result<Value> {
        let (workflow, name): (String, String) = self.transaction(|db| {
            db.query_row(
                "SELECT workflow,name FROM hooks WHERE token=?1",
                [token],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Unknown workflow hook"))
        })?;
        let definition = self
            .invoke(json!({"mode":"webhook","workflow":workflow,"hook":name,"input":request}))
            .await?;
        let key = format!(
            "hook/{token}/{}",
            definition["key"].as_str().unwrap_or(&key)
        );
        let version = definition["version"]
            .as_u64()
            .ok_or_else(|| invalid("Expected a workflow version"))?;
        let run = self.transaction(|db| {
            if let Some(run) = actions::existing(db, &workflow, &key)? {
                return Ok(run);
            }
            let recent: i64 = db.query_row(
                "SELECT COUNT(*) FROM runs WHERE workflow=?1 AND request_key GLOB ?2
                 AND julianday(json_extract(data,'$.summary.startedAt')) > julianday('now','-1 minute')",
                params![workflow, format!("hook/{token}/*")], |r| r.get(0),
            ).map_err(io::Error::other)?;
            if recent >= 60 {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "Workflow hook rate limit reached"));
            }
            actions::start(db, &workflow, &key, version, request)
        })?;
        self.wake.notify_one();
        Ok(run.detail())
    }

    async fn refresh_triggers(&self) -> Result<Vec<Value>> {
        let items = if self.directory.is_dir() {
            self.invoke(json!({"mode":"triggers"})).await?["triggers"]
                .as_array()
                .cloned()
                .ok_or_else(|| invalid("Invalid trigger list"))?
        } else {
            vec![]
        };
        self.transaction(|db| triggers::sync(db, &items))
    }

    async fn worker(weak: Weak<Self>, wake: Arc<Notify>) {
        let mut last_scan = None;
        loop {
            let Some(engine) = weak.upgrade() else { return };
            let Some(service) = engine.service.get().and_then(Weak::upgrade) else {
                return;
            };
            if last_scan
                .is_none_or(|at: std::time::Instant| at.elapsed() >= Duration::from_secs(60))
            {
                if let Err(e) = engine.refresh_triggers().await {
                    tracing::warn!(kind = ?e.kind(), "workflow definition refresh failed");
                }
                last_scan = Some(std::time::Instant::now());
            }
            let ids = engine.transaction(|db| {
                triggers::fire(db)?;
                let mut ready = Vec::new();
                let active = read_runs(db, "SELECT data FROM runs WHERE json_extract(data,'$.summary.status') IN ('running','waiting') ORDER BY rowid")?;
                for mut r in active {
                    if r.wait.as_ref().is_some_and(|w| w["kind"] == "agent") {
                        if let Err(e) = agent::advance(&service, &mut r) {
                            r.status("paused", json!(e.to_string()));
                            r.wait = None;
                            if let Some(step) = r.steps.last_mut() {
                                step["status"] = json!("failed");
                                step["detail"] = json!(e.to_string());
                            }
                        }
                        save(db, &r)?;
                    } else if r
                        .wait
                        .as_ref()
                        .and_then(|w| w["due"].as_i64())
                        .is_some_and(|due| due <= millis())
                    {
                        r.answer(Value::Null, true)?;
                        save(db, &r)?;
                    }
                    if r.summary["status"] == "running" {
                        ready.push(field(&r.summary, "runId")?.to_owned());
                    }
                }
                Ok(ready)
            });
            match ids {
                Ok(ids) if !ids.is_empty() => {
                    for id in ids {
                        if let Err(e) = engine.advance(&id).await {
                            tracing::warn!(kind = ?e.kind(), "workflow advance failed");
                        }
                    }
                    continue;
                }
                Err(e) => tracing::warn!(kind = ?e.kind(), "workflow recovery failed"),
                _ => {}
            }
            drop(engine);
            drop(service);
            tokio::select! {_=wake.notified()=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
        }
    }
    async fn advance(&self, id: &str) -> Result<()> {
        let mut cancelled = self.cancelled.subscribe();
        let run = self.transaction(|db| get(db, id))?;
        if run.summary["status"] != "running" {
            return Ok(());
        }
        let kv = self.transaction(|db| store::entries(db, ""))?;
        let request = json!({
            "workflow":run.summary["workflow"],"input":run.input,"version":run.summary["version"],
            "steps":run.steps,"store":kv,"runId":id
        });
        let event = tokio::select! {
            event = self.invoke(request) => event,
            result = async {
                loop {
                    match cancelled.recv().await {
                        Ok(stopped) if stopped == id => return Ok(()),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
                            if self.transaction(|db| get(db, id))?.summary["status"] != "running" => return Ok(()),
                        _ => {}
                    }
                }
            } => return result,
        };
        self.transaction(|db| {
            let mut run = get(db, id)?;
            if run.summary["status"] != "running" {
                return Ok(());
            }
            db.execute_batch("SAVEPOINT checkpoint")
                .map_err(io::Error::other)?;
            let advance = event.and_then(|event| {
                let writes = event["writes"].as_array().filter(|v| !v.is_empty());
                if writes.is_some() && store::entries(db, "")? != kv {
                    return Err(invalid(
                        "The workflow store changed during this step. Resume to retry.",
                    ));
                }
                apply(db, &mut run, &event)?;
                for entry in writes.into_iter().flatten() {
                    store::set(db, field(entry, "key")?, entry.get("value"))?;
                }
                Ok(())
            });
            match advance {
                Ok(()) => {}
                Err(e) => {
                    db.execute_batch("ROLLBACK TO checkpoint")
                        .map_err(io::Error::other)?;
                    run = get(db, id)?;
                    run.status("paused", json!(e.to_string()));
                    run.summary["pauses"] = json!(run.summary["pauses"].as_u64().unwrap_or(0) + 1);
                }
            }
            db.execute_batch("RELEASE checkpoint")
                .map_err(io::Error::other)?;
            save(db, &run)
        })
    }
}

fn apply(db: &Connection, run: &mut Run, event: &Value) -> Result<()> {
    for key in ["title", "tags", "subject"] {
        if let Some(v) = event["metadata"].get(key) {
            run.summary[key] = v.clone();
        }
    }
    let kind = field(event, "type")?;
    match kind {
        "completed" | "stopped" | "skipped" => {
            run.status(kind, event["reason"].clone());
            run.summary["result"] = event["value"].clone();
        }
        "step" | "waiting" => {
            let name = field(event, "name")?;
            let finished = kind == "step";
            let now = timestamp();
            let attempts = run
                .steps
                .iter()
                .find(|s| s["name"] == name)
                .and_then(|s| s["attempts"].as_u64())
                .unwrap_or(0)
                + 1;
            run.steps.retain(|s| s["name"] != name);
            run.steps.push(json!({"name":name,"kind":event["kind"],"status":if finished{"completed"}else{"running"},"attempts":attempts,"startedAt":now,"endedAt":finished.then_some(&now),"detail":null,"threadId":null,"environmentId":null,"said":null,"result":event["value"]}));
            if !finished {
                run.wait = Some(
                    json!({"name":name,"kind":event["kind"],"options":event["options"],"askedAt":now,"due":event["timeoutMs"].as_i64().map(|t|millis().saturating_add(t))}),
                );
                run.status("waiting", json!(name));
                if let Some(channel) = event["options"]["channel"].as_str() {
                    let mail:Option<(String,String)>=db.query_row("SELECT id,value FROM signals WHERE workflow=?1 AND channel=?2 AND delivery='buffered' AND expires>?3 ORDER BY rowid LIMIT 1",params![run.summary["workflow"].as_str(),channel,millis()],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(io::Error::other)?;
                    if let Some((id, value)) = mail {
                        run.answer(serde_json::from_str(&value)?, false)?;
                        db.execute("UPDATE signals SET delivery='delivered' WHERE id=?1", [id])
                            .map_err(io::Error::other)?;
                    }
                }
            }
        }
        _ => return Err(invalid("Unexpected workflow boundary")),
    }
    Ok(())
}
fn signal(db: &Connection, a: &Value, actor: &str) -> Result<Value> {
    let id = a["signalId"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let previous: Option<String> = db
        .query_row("SELECT delivery FROM signals WHERE id=?1", [&id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(io::Error::other)?;
    if let Some(delivery) = previous {
        return Ok(json!({"delivery":delivery}));
    }
    let mut value = a
        .get("value")
        .ok_or_else(|| invalid("Missing signal value"))?
        .clone();
    let by_run = !a["runId"].is_null() || !a["wait"].is_null();
    let by_channel = !a["workflow"].is_null() || !a["channel"].is_null();
    if by_run == by_channel {
        return Err(invalid(
            "Address by runId and wait, or workflow and channel",
        ));
    }
    let run = if by_run {
        let r = get(db, field(a, "runId")?)?;
        let name = field(a, "wait")?;
        if !r.wait.as_ref().is_some_and(|w| w["name"] == name) {
            return Err(invalid("Wait is not open"));
        }
        Some(r)
    } else {
        let workflow = field(a, "workflow")?;
        let channel = field(a, "channel")?;
        runs(db)?.into_iter().rev().find(|r| {
            r.summary["workflow"] == workflow
                && r.wait
                    .as_ref()
                    .is_some_and(|w| w["options"]["channel"] == channel)
        })
    };
    let delivery = if let Some(mut r) = run {
        if let Some(w) = &r.wait
            && w["kind"] == "ask"
        {
            let choice = field(&value, "choice")?;
            let entry = w["options"]["choices"]
                .as_array()
                .and_then(|opts| opts.iter().find(|o| *o == choice || o["value"] == choice))
                .ok_or_else(|| invalid("Invalid answer choice"))?;
            if entry["requireReason"] == true {
                field(&value, "reason")?;
            }
            value["answeredAt"] = json!(timestamp());
            value["answeredBy"] = json!(actor);
        }
        r.answer(value.clone(), false)?;
        save(db, &r)?;
        "delivered"
    } else {
        "buffered"
    };
    db.execute(
        "INSERT INTO signals VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            id,
            a["workflow"].as_str(),
            a["channel"].as_str(),
            value.to_string(),
            delivery,
            millis() + 604800000
        ],
    )
    .map_err(io::Error::other)?;
    Ok(json!({"delivery":delivery}))
}
