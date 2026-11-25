use std::{
    collections::{BTreeMap, HashMap},
    io,
    path::PathBuf,
    sync::Arc,
};

use actix_ws::Session;
use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::terminal::{Event, EventKind, Key, MAX_HISTORY_BYTES, Size, Snapshot, Status};

use super::{RequestId, Subscription, chunk, commands, defect, send, success};
use crate::{
    ServerState, auth,
    orchestration::CODEX_INSTANCE,
    terminal::{Launch, Lease, OpenMode},
};

pub(super) struct Stream {
    key: Key,
    sequence: u64,
    limit: usize,
    viewer: Option<Lease>,
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Open,
    Attach,
    Observe,
    Write,
    Resize,
    Clear,
    Close,
    Metadata,
}

impl Operation {
    pub(super) fn parse(tag: &str) -> Option<Self> {
        match tag {
            "terminal.open" => Some(Self::Open),
            "terminal.attach" => Some(Self::Attach),
            "terminal.observe" => Some(Self::Observe),
            "terminal.write" => Some(Self::Write),
            "terminal.resize" => Some(Self::Resize),
            "terminal.clear" => Some(Self::Clear),
            "terminal.close" => Some(Self::Close),
            "subscribeTerminalMetadata" => Some(Self::Metadata),
            _ => None,
        }
    }

    fn scope(self) -> &'static str {
        match self {
            Self::Observe | Self::Metadata => "terminal:read",
            _ => "terminal:operate",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Open {
    #[serde(flatten)]
    key: Key,
    cwd: Option<PathBuf>,
    worktree_path: Option<PathBuf>,
    cols: Option<u16>,
    rows: Option<u16>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    provider_instance_id: Option<String>,
    #[serde(default)]
    stop_on_settle: bool,
    #[serde(default)]
    resume: bool,
    #[serde(default)]
    restart_if_not_running: bool,
    max_history_bytes: Option<usize>,
}

#[derive(Deserialize)]
struct Write {
    #[serde(flatten)]
    key: Key,
    data: String,
    #[serde(default)]
    binary: bool,
    #[serde(default)]
    reply: bool,
}

#[derive(Deserialize)]
struct Resize {
    #[serde(flatten)]
    key: Key,
    #[serde(flatten)]
    size: Size,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Close {
    thread_id: String,
    terminal_id: Option<String>,
    #[serde(default)]
    delete_history: bool,
}

pub(super) async fn reply(
    operation: Operation,
    id: RequestId,
    payload: Value,
    state: &ServerState,
    subscriptions: &mut HashMap<RequestId, Subscription>,
) -> Value {
    match handle(operation, &id, payload, state, subscriptions).await {
        Ok(value) => value,
        Err(error) => defect(id, error),
    }
}

async fn handle(
    operation: Operation,
    id: &RequestId,
    payload: Value,
    state: &ServerState,
    subscriptions: &mut HashMap<RequestId, Subscription>,
) -> io::Result<Value> {
    // This dispatch runs inside a paired browser WebSocket, with the grants
    // advertised by the same browser-session exchange.
    if !auth::SESSION_SCOPES.contains(&operation.scope()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Terminal access is required",
        ));
    }
    let service = &state.orchestration;
    match operation {
        Operation::Open | Operation::Attach | Operation::Observe => {
            let input: Open = commands::decode(payload)?;
            validate_environment(&input)?;
            let mode = match operation {
                Operation::Open => OpenMode::Open,
                Operation::Observe => OpenMode::Observe,
                _ => OpenMode::Attach {
                    resume: input.resume,
                    restart: input.restart_if_not_running,
                },
            };
            let key = input.key;
            let limit = input
                .max_history_bytes
                .unwrap_or(MAX_HISTORY_BYTES)
                .min(MAX_HISTORY_BYTES);
            let launch = Launch {
                cwd: input.worktree_path.or(input.cwd),
                cols: input.cols,
                rows: input.rows,
                env: input.env,
                stop_on_settle: input.stop_on_settle,
            };
            let service = Arc::clone(service);
            let Some(opened) =
                blocking(move || service.open_terminal(key, launch, mode, limit)).await?
            else {
                return Ok(success(id.clone(), Value::Null));
            };
            let value = snapshot(&opened.snapshot);
            if matches!(operation, Operation::Open) {
                Ok(success(id.clone(), value))
            } else {
                subscriptions.insert(
                    id.clone(),
                    Subscription::Terminal(Stream {
                        key: opened.snapshot.key,
                        sequence: opened.snapshot.sequence,
                        limit,
                        viewer: opened.lease,
                    }),
                );
                Ok(chunk(
                    id.clone(),
                    [json!({ "type": "snapshot", "snapshot": value })],
                ))
            }
        }
        Operation::Write => {
            let input: Write = commands::decode(payload)?;
            input.key.validate()?;
            if input.data.is_empty() || input.data.encode_utf16().count() > 65_536 {
                return Err(invalid("Invalid terminal input length"));
            }
            let bytes = if input.binary {
                input
                    .data
                    .chars()
                    .map(|ch| {
                        u8::try_from(u32::from(ch))
                            .map_err(|_| invalid("Invalid binary terminal input"))
                    })
                    .collect::<io::Result<Vec<_>>>()?
            } else {
                input.data.into_bytes()
            };
            let viewer = viewer(subscriptions, &input.key);
            let service = Arc::clone(service);
            blocking(move || {
                service
                    .terminals
                    .write(&input.key, bytes, input.reply, viewer)
            })
            .await?;
            Ok(success(id.clone(), Value::Null))
        }
        Operation::Resize => {
            let input: Resize = commands::decode(payload)?;
            input.key.validate()?;
            let viewer = viewer(subscriptions, &input.key);
            let service = Arc::clone(service);
            blocking(move || service.terminals.resize(&input.key, input.size, viewer)).await?;
            Ok(success(id.clone(), Value::Null))
        }
        Operation::Clear => {
            let key: Key = commands::decode(payload)?;
            key.validate()?;
            service.terminals.clear(&key)?;
            Ok(success(id.clone(), Value::Null))
        }
        Operation::Close => {
            let input: Close = commands::decode(payload)?;
            if input.thread_id.trim().is_empty() {
                return Err(invalid("A terminal thread ID is required"));
            }
            let service = Arc::clone(service);
            blocking(move || {
                service.terminals.close(
                    &input.thread_id,
                    input.terminal_id.as_deref(),
                    input.delete_history,
                )
            })
            .await?;
            Ok(success(id.clone(), Value::Null))
        }
        Operation::Metadata => {
            let value = metadata(state)?;
            subscriptions.insert(id.clone(), Subscription::TerminalMetadata);
            Ok(chunk(id.clone(), [value]))
        }
    }
}

fn viewer(subscriptions: &HashMap<RequestId, Subscription>, key: &Key) -> Option<u64> {
    subscriptions
        .values()
        .filter_map(|subscription| match subscription {
            Subscription::Terminal(stream) if &stream.key == key => {
                stream.viewer.as_ref().map(Lease::id)
            }
            _ => None,
        })
        .min()
}

fn validate_environment(input: &Open) -> io::Result<()> {
    if input
        .provider_instance_id
        .as_deref()
        .is_some_and(|id| id != CODEX_INSTANCE)
    {
        return Err(invalid("The terminal provider instance is unavailable"));
    }
    if input.env.len() > 128
        || input.env.iter().any(|(key, value)| {
            let mut name = key.bytes();
            !name
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                || name.any(|byte| !byte.is_ascii_alphanumeric() && byte != b'_')
                || key.len() > 128
                || value.encode_utf16().count() > 8192
                || value.contains('\0')
        })
    {
        return Err(invalid("Invalid terminal environment"));
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    actix_web::web::block(work)
        .await
        .map_err(io::Error::other)?
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn status(status: Status) -> &'static str {
    match status {
        Status::Starting => "starting",
        Status::Running => "running",
        Status::Exited => "exited",
        Status::Error => "error",
    }
}

fn summary(view: &Snapshot) -> Value {
    json!({
        "threadId": view.key.thread_id, "terminalId": view.key.terminal_id, "cwd": view.cwd.to_string_lossy(),
        "worktreePath": null, "status": status(view.status), "pid": view.pid, "exitCode": view.exit_code,
        "exitSignal": null, "hasRunningSubprocess": false, "label": view.label, "updatedAt": view.updated_at,
    })
}

fn snapshot(view: &Snapshot) -> Value {
    let mut value = summary(view);
    value
        .as_object_mut()
        .expect("terminal summary object")
        .remove("hasRunningSubprocess");
    value["history"] = json!(view.history);
    value["sequence"] = json!(view.sequence);
    value["cols"] = json!(view.size.cols);
    value["rows"] = json!(view.size.rows);
    if let Some(error) = &view.error {
        value["error"] = json!(error);
    }
    value
}

fn metadata(state: &ServerState) -> io::Result<Value> {
    let terminals = state
        .orchestration
        .terminals
        .summaries()?
        .iter()
        .map(summary)
        .collect::<Vec<_>>();
    Ok(json!({ "type": "snapshot", "terminals": terminals }))
}

fn project_event(event: &Event, limit: usize) -> Value {
    let mut value = match &event.kind {
        EventKind::Output(text) => json!({ "type": "output", "data": text.as_ref() }),
        EventKind::Resized { size, label } => json!({
            "type": "activity", "cols": size.cols, "rows": size.rows,
            "hasRunningSubprocess": false, "label": label,
        }),
        EventKind::Restarted(view) => {
            let mut view = view.as_ref().clone();
            view.history = crate::terminal::bounded_history(&view.history, limit).to_owned();
            json!({ "type": "restarted", "snapshot": snapshot(&view) })
        }
        EventKind::Exited(code) => {
            json!({ "type": "exited", "exitCode": code, "exitSignal": null })
        }
        EventKind::Cleared => json!({ "type": "cleared" }),
        EventKind::Closed => json!({ "type": "closed" }),
        EventKind::Error(error) => json!({ "type": "error", "message": error }),
    };
    value["threadId"] = json!(event.key.thread_id);
    value["terminalId"] = json!(event.key.terminal_id);
    value["sequence"] = json!(event.sequence);
    value
}

pub(super) async fn push_event(
    session: &mut Session,
    state: &ServerState,
    subscriptions: &mut HashMap<RequestId, Subscription>,
    event: &Event,
) -> bool {
    let closed = matches!(event.kind, EventKind::Closed);
    let mut finished = Vec::new();
    for (id, subscription) in &mut *subscriptions {
        if let Subscription::Terminal(stream) = subscription
            && stream.key == event.key
            && event.sequence > stream.sequence
        {
            stream.sequence = event.sequence;
            if !send(
                session,
                state,
                chunk(id.clone(), [project_event(event, stream.limit)]),
            )
            .await
            {
                return false;
            }
            if closed {
                finished.push(id.clone());
            }
        }
    }
    for id in finished {
        subscriptions.remove(&id);
        if !send(session, state, success(id, Value::Null)).await {
            return false;
        }
    }
    true
}

pub(super) async fn resync(
    session: &mut Session,
    state: &ServerState,
    subscriptions: &mut HashMap<RequestId, Subscription>,
) -> bool {
    let mut finished = Vec::new();
    for (id, subscription) in &mut *subscriptions {
        if let Subscription::Terminal(stream) = subscription {
            let view = if stream.viewer.as_ref().is_none_or(Lease::is_active) {
                state
                    .orchestration
                    .terminals
                    .snapshot(&stream.key, stream.limit)
                    .ok()
            } else {
                None
            };
            let value = match view {
                Some(view) => {
                    if view.sequence == stream.sequence {
                        continue;
                    }
                    stream.sequence = view.sequence;
                    json!({ "type": "snapshot", "snapshot": snapshot(&view) })
                }
                None => {
                    finished.push(id.clone());
                    json!({ "type": "closed", "threadId": stream.key.thread_id, "terminalId": stream.key.terminal_id })
                }
            };
            if !send(session, state, chunk(id.clone(), [value])).await {
                return false;
            }
        }
    }
    for id in finished {
        subscriptions.remove(&id);
        if !send(session, state, success(id, Value::Null)).await {
            return false;
        }
    }
    true
}

pub(super) async fn push_metadata(
    session: &mut Session,
    state: &ServerState,
    subscriptions: &HashMap<RequestId, Subscription>,
) -> bool {
    let mut ids = subscriptions
        .iter()
        .filter_map(|(id, subscription)| {
            matches!(subscription, Subscription::TerminalMetadata).then_some(id)
        })
        .peekable();
    if ids.peek().is_none() {
        return true;
    }
    if let Ok(value) = metadata(state) {
        for id in ids {
            if !send(session, state, chunk(id.clone(), [&value])).await {
                return false;
            }
        }
    }
    true
}
