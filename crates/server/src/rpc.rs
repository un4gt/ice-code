use std::{collections::HashMap, io, path::PathBuf, time::Duration};

use actix_web::{
    Error, HttpMessage, HttpRequest, HttpResponse, error::ErrorInternalServerError, http::header,
    web,
};
use actix_ws::{AggregatedMessage, Session};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::time::sleep;

use crate::{ServerState, auth};

pub(crate) const MAX_MESSAGE_BYTES: usize = ice::client::MAX_RPC_MESSAGE_BYTES;
// Control characters can expand to six bytes in JSON. The workspace independently
// checks the size of the resulting UTF-8 file before committing.
pub(crate) const FILE_SAVE_BYTES: usize =
    6 * ice_workspace::files::PREVIEW_LIMIT + MAX_MESSAGE_BYTES;

pub(super) async fn save_file(
    request: HttpRequest,
    body: web::Json<Value>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let Some(client) = state.auth.session(&request)? else {
        return Ok(auth::unauthorized("missing_credential"));
    };
    for scope in ["filesystem:read", "filesystem:write"] {
        if !client.allows(scope) {
            return Ok(HttpResponse::Forbidden()
                .json(json!({"error":format!("Permission required: {scope}")})));
        }
    }
    if !request
        .headers()
        .get("x-t3-orchestration-protocol")
        .is_some_and(|v| v == "2")
    {
        return Ok(HttpResponse::BadRequest()
            .json(json!({"error":"Orchestration protocol version 2 is required."})));
    }
    match commands::workspace_files(&state, "workspace.saveFile", body.into_inner(), true).await {
        Ok(result) => Ok(HttpResponse::Ok()
            .insert_header((header::CACHE_CONTROL, "no-store"))
            .json(result)),
        Err(error) => {
            Ok(HttpResponse::UnprocessableEntity().json(json!({"error":error.to_string()})))
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct IncomingMigration {
    project_id: String,
    migration: ice::client::SessionMigration,
    expected_target: Option<ice::client::MigrationTarget>,
}

pub(super) async fn accept_migration(
    request: HttpRequest,
    body: web::Json<IncomingMigration>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let Some(client) = state.auth.session(&request)? else {
        return Ok(auth::unauthorized("missing_credential"));
    };
    if !client.allows("orchestration:read") || !client.allows("orchestration:operate") {
        return Ok(HttpResponse::Forbidden()
            .json(json!({"error":"Reading and operating conversations is required."})));
    }
    if !request
        .headers()
        .get("x-t3-orchestration-protocol")
        .is_some_and(|value| value == "2")
    {
        return Ok(HttpResponse::BadRequest()
            .json(json!({"error":"Orchestration protocol version 2 is required."})));
    }
    let input = body.into_inner();
    let session = crate::local::Session(state.orchestration.clone());
    match session
        .receive_migration(&input.project_id, input.migration, input.expected_target)
        .await
    {
        Ok(result) => Ok(HttpResponse::Ok()
            .insert_header((header::CACHE_CONTROL, "no-store"))
            .json(result)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            Ok(HttpResponse::ServiceUnavailable().json(json!({"error":error.to_string()})))
        }
        Err(error) => {
            Ok(HttpResponse::UnprocessableEntity().json(json!({"error":error.to_string()})))
        }
    }
}

#[cfg(test)]
mod antigravity_tests;
pub(crate) mod assets;
mod commands;
mod delta;
mod history;
mod projection;
mod providers;
mod queries;
pub(super) mod shared_access;
mod terminal;
#[cfg(test)]
mod tests;
pub(crate) mod usage;
mod vcs;

#[derive(Clone, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(untagged)]
enum RequestId {
    Text(String),
    Number(u64),
}

#[derive(Deserialize)]
#[serde(tag = "_tag", rename_all_fields = "camelCase")]
enum ClientMessage {
    Request {
        id: RequestId,
        tag: String,
        #[serde(default)]
        payload: Value,
        #[serde(default)]
        is_notification: bool,
    },
    Ping,
    Ack,
    Interrupt {
        request_id: RequestId,
    },
    Eof,
}

pub(super) async fn shell_snapshot(
    request: HttpRequest,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    if let Some(error) = snapshot_access(&state, &request)? {
        return Ok(error);
    }
    let snapshot = state
        .orchestration
        .read(|ws| projection::shell(ws, &state.orchestration.catalog.borrow()))
        .map_err(ErrorInternalServerError)?;
    Ok(snapshot_response(snapshot))
}

pub(super) async fn thread_snapshot(
    request: HttpRequest,
    thread_id: web::Path<String>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    serve_thread_snapshot(request, &thread_id, &state, false)
}

pub(super) async fn thread_markdown(
    request: HttpRequest,
    thread_id: web::Path<String>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    if let Some(error) = snapshot_access(&state, &request)? {
        return Ok(error);
    }
    let session = crate::local::Session(state.orchestration.clone());
    match session.export_thread_markdown(&thread_id).await {
        Ok(markdown) => Ok(HttpResponse::Ok()
            .insert_header((header::CACHE_CONTROL, "no-store"))
            .insert_header((
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"conversation.md\"",
            ))
            .insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
            .content_type("text/markdown; charset=utf-8")
            .body(markdown)),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => Ok(HttpResponse::NotFound().finish()),
            io::ErrorKind::Unsupported => Ok(HttpResponse::UnprocessableEntity().finish()),
            io::ErrorKind::InvalidInput => Ok(HttpResponse::Conflict().finish()),
            _ => Err(ErrorInternalServerError(error)),
        },
    }
}

pub(super) async fn bounded_thread_snapshot(
    request: HttpRequest,
    thread_id: web::Path<String>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    serve_thread_snapshot(request, &thread_id, &state, true)
}

/// Expected RPC failures have one public body, independent of transport.
/// Internal IO errors never acquire a client code from their text or kind.
#[derive(Debug, Serialize)]
pub(crate) struct ClientError {
    pub(crate) code: &'static str,
    message: &'static str,
    #[serde(skip)]
    status: actix_web::http::StatusCode,
}

impl ClientError {
    pub(crate) const INVALID_CURSOR: Self = Self {
        code: "invalid_cursor",
        message: "The history cursor is no longer valid. Reload the conversation.",
        status: actix_web::http::StatusCode::CONFLICT,
    };

    fn from_io(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for ClientError {}

#[derive(Deserialize)]
pub(super) struct HistoryQuery {
    cursor: String,
}

pub(super) async fn thread_history(
    request: HttpRequest,
    thread_id: web::Path<String>,
    query: web::Query<HistoryQuery>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    if let Some(error) = snapshot_access(&state, &request)? {
        return Ok(error);
    }
    thread_response(history::read(
        &state,
        &thread_id,
        Some(&query.cursor),
        false,
    ))
}

#[derive(Deserialize)]
pub(super) struct VisualizationQuery {
    path: String,
}

pub(super) async fn visualization_document(
    request: HttpRequest,
    ids: web::Path<(String, uuid::Uuid)>,
    query: web::Query<VisualizationQuery>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    use crate::local::visualization;
    let Some(client) = state.auth.session(&request)? else {
        return Ok(auth::unauthorized("missing_credential"));
    };
    if !client.allows("orchestration:read") || !client.allows("filesystem:read") {
        return Ok(HttpResponse::Forbidden().finish());
    }
    let (thread_id, reply_id) = ids.into_inner();
    let reply = state
        .orchestration
        .read(|ws| {
            let thread = ws.threads.get(&thread_id)?;
            let root = thread
                .metadata
                .worktree_path
                .as_ref()
                .or_else(|| ws.projects.get(&thread.project_id).map(|p| &p.root))?;
            let reply = thread
                .runs
                .iter()
                .flat_map(|r| &r.replies)
                .find(|r| r.id == reply_id)?;
            Some((root.clone(), reply.text.clone()))
        })
        .map_err(ErrorInternalServerError)?;
    let Some((root, source)) = reply else {
        return Ok(HttpResponse::NotFound().finish());
    };
    let published = visualization::published_name(&query.path);
    let root = if published {
        visualization::published_directory(state.orchestration.userdata(), &thread_id)
    } else {
        root
    };
    let document = web::block(move || {
        if !visualization::references(&source).any(|(_, path)| path == query.path) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Unknown visualization",
            ));
        }
        visualization::read(&root, std::path::Path::new(&query.path))
    })
    .await
    .map_err(ErrorInternalServerError)?;
    let Ok(document) = document else {
        return Ok(HttpResponse::NotFound().finish());
    };
    Ok(HttpResponse::Ok()
        .insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(visualization::frame_document(&document, published)))
}

fn serve_thread_snapshot(
    request: HttpRequest,
    thread_id: &str,
    state: &ServerState,
    bounded: bool,
) -> Result<HttpResponse, Error> {
    if let Some(error) = snapshot_access(state, &request)? {
        return Ok(error);
    }
    if bounded {
        let compact = request
            .query_string()
            .split('&')
            .any(|part| part == "compactTurnItems=1");
        thread_response(history::read(state, thread_id, None, compact))
    } else {
        thread_response(thread_view(state, thread_id))
    }
}

fn thread_response(result: io::Result<Value>) -> Result<HttpResponse, Error> {
    match result {
        Ok(snapshot) => Ok(snapshot_response(snapshot)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(HttpResponse::NotFound().finish())
        }
        Err(error) => match ClientError::from_io(&error) {
            Some(public) => Ok(HttpResponse::build(public.status).json(public)),
            None => Err(ErrorInternalServerError(error)),
        },
    }
}

fn known_cwd_root(state: &ServerState, cwd: &str) -> io::Result<PathBuf> {
    let requested = PathBuf::from(cwd.trim());
    let roots = state.orchestration.read(|ws| {
        ws.projects
            .values()
            .map(|p| &p.root)
            .chain(
                ws.threads
                    .summaries()
                    .filter_map(|t| t.metadata.worktree_path.as_ref()),
            )
            .cloned()
            .collect::<Vec<_>>()
    })?;
    if roots.contains(&requested) {
        return Ok(requested);
    }
    // Resolve alternative spellings outside the orchestration lock.
    let canonical_cwd = requested
        .canonicalize()
        .map_err(|_| commands::missing("Workspace"))?;
    roots
        .into_iter()
        .find(|root| root.canonicalize().is_ok_and(|path| path == canonical_cwd))
        .ok_or_else(|| commands::missing("Workspace"))
}

fn snapshot_access(
    state: &ServerState,
    request: &HttpRequest,
) -> Result<Option<HttpResponse>, Error> {
    let Some(client) = state.auth.session(request)? else {
        return Ok(Some(auth::unauthorized("missing_credential")));
    };
    if !client.allows("orchestration:read") {
        return Ok(Some(HttpResponse::Forbidden().finish()));
    }
    Ok((!request
        .headers()
        .get("x-t3-orchestration-protocol")
        .is_some_and(|value| value == "2"))
    .then(|| HttpResponse::BadRequest().body("Orchestration protocol version 2 is required")))
}

fn snapshot_response(snapshot: Value) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(snapshot)
}

fn thread_view(state: &ServerState, thread_id: &str) -> io::Result<Value> {
    state
        .orchestration
        .read(|workspace| {
            workspace
                .threads
                .get(thread_id)
                .filter(|t| !t.is_side_chat() || !t.id.starts_with("side-chat-"))
                .map(|thread| {
                    json!({
                        "snapshotSequence": workspace.sequence,
                        "projection": projection::thread_projection(thread, Some(workspace), &state.orchestration.catalog.borrow()),
                    })
                })
        })?
        .ok_or_else(|| commands::missing("Thread"))
}

const WS_COALESCE_INTERVAL: Duration = Duration::from_millis(33);

struct ThreadSignature {
    thread: std::sync::Weak<ice::orchestration::Thread>,
    side_chat: Option<std::sync::Weak<ice::orchestration::Thread>>,
    children: Vec<(
        uuid::Uuid,
        bool,
        bool,
        bool,
        std::sync::Weak<ice::orchestration::Thread>,
    )>,
    transfers: usize,
}

impl ThreadSignature {
    fn capture(workspace: &ice::orchestration::Workspace, thread_id: &str) -> Option<Self> {
        let thread = workspace.threads.summary(thread_id)?;
        let side_chat = workspace
            .threads
            .summaries()
            .filter(|candidate| candidate.is_side_chat_of(thread_id))
            .max_by_key(|candidate| (&candidate.created_at, &candidate.id))
            .map(std::sync::Arc::downgrade);
        let children = workspace
            .delegated_tasks
            .values()
            .filter(|task| task.parent_thread == thread_id)
            .filter_map(|task| {
                let child = workspace.threads.summary(&task.child_thread)?;
                Some((
                    task.id,
                    task.cancelled,
                    task.acknowledged,
                    task.delivered,
                    std::sync::Arc::downgrade(child),
                ))
            })
            .collect();
        let transfers = workspace
            .context_transfers
            .iter()
            .filter(|t| t.source_thread == thread_id || t.target_thread == thread_id)
            .count();
        Some(Self {
            thread: std::sync::Arc::downgrade(thread),
            side_chat,
            children,
            transfers,
        })
    }

    fn matches(&self, other: &Self) -> bool {
        fn weak_eq(
            a: &std::sync::Weak<ice::orchestration::Thread>,
            b: &std::sync::Weak<ice::orchestration::Thread>,
        ) -> bool {
            a.upgrade()
                .zip(b.upgrade())
                .is_some_and(|(lhs, rhs)| std::sync::Arc::ptr_eq(&lhs, &rhs))
        }
        weak_eq(&self.thread, &other.thread)
            && self.transfers == other.transfers
            && match (&self.side_chat, &other.side_chat) {
                (None, None) => true,
                (Some(a), Some(b)) => weak_eq(a, b),
                _ => false,
            }
            && self.children.len() == other.children.len()
            && self.children.iter().zip(&other.children).all(
                |((id_a, c_a, a_a, d_a, w_a), (id_b, c_b, a_b, d_b, w_b))| {
                    id_a == id_b && c_a == c_b && a_a == a_b && d_a == d_b && weak_eq(w_a, w_b)
                },
            )
    }
}

pub(super) async fn upgrade(
    request: HttpRequest,
    body: web::Payload,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let mut access_changes = state.auth.changes.subscribe();
    let Some(client) = state.auth.session(&request)? else {
        return Ok(auth::unauthorized("missing_credential"));
    };
    let (response, mut session, input) = actix_ws::handle(&request, body)?;
    let mut public_access = request.extensions_mut().remove::<auth::PublicAccess>();
    let connection = state
        .auth
        .connected(&client.id)
        .map_err(ErrorInternalServerError)?;
    let mut messages = input
        .max_frame_size(MAX_MESSAGE_BYTES)
        .aggregate_continuations()
        .max_continuation_size(MAX_MESSAGE_BYTES);
    actix_web::rt::spawn(async move {
        let _connection = connection;
        let mut subscriptions: HashMap<RequestId, Subscription> = HashMap::new();
        let mut cursors: HashMap<RequestId, delta::Cursor> = HashMap::new();
        let mut changes = state.orchestration.subscribe();
        let mut settings = state
            .orchestration
            .read(|workspace| workspace.settings_revision)
            .ok();
        let mut catalog = state.orchestration.catalog.subscribe();
        let mut terminal_events = state.orchestration.terminals.events();
        let mut terminal_metadata = state.orchestration.terminals.metadata();
        let mut last_workspace_push = tokio::time::Instant::now()
            .checked_sub(WS_COALESCE_INTERVAL)
            .unwrap_or_else(tokio::time::Instant::now);
        let mut workspace_dirty = false;
        let workspace_flush = tokio::time::sleep_until(tokio::time::Instant::now());
        tokio::pin!(workspace_flush);
        let expiry = sleep(Duration::from_secs(
            (client.expires - OffsetDateTime::now_utc().unix_timestamp()).max(0) as u64,
        ));
        tokio::pin!(expiry);
        loop {
            let message = tokio::select! {
                biased;
                _ = &mut expiry => break,
                _ = async {
                    if let Some(access) = &mut public_access {
                        let _ = access.0.changed().await;
                    }
                }, if public_access.is_some() => break,
                _ = access_changes.changed() => {
                    if !state.auth.active(&client.id) { break; }
                    for (id, subscription) in &subscriptions {
                        if matches!(subscription, Subscription::Access(_)) {
                            let Ok(update) = snapshot(&state, subscription) else { return };
                            if !send(&mut session, &state, chunk(id.clone(), [update])).await { return; }
                        }
                    }
                    continue;
                }
                Ok(()) = changes.changed() => {
                    // Snapshot-only viewers pay for a full transcript on every push.
                    // Keep the trailing flush so a final fragment is never stranded.
                    let interval = if cursors.values().any(delta::Cursor::legacy_thread) {
                        Duration::from_millis(200)
                    } else {
                        WS_COALESCE_INTERVAL
                    };
                    if last_workspace_push.elapsed() >= interval {
                        workspace_dirty = false;
                        last_workspace_push = tokio::time::Instant::now();
                        if !flush_workspace_changes(
                            &mut session,
                            &state,
                            &subscriptions,
                            &mut cursors,
                            &mut settings,
                        ).await {
                            return;
                        }
                    } else if !workspace_dirty {
                        workspace_dirty = true;
                        workspace_flush
                            .as_mut()
                            .reset(last_workspace_push + interval);
                    }
                    continue;
                }
                _ = &mut workspace_flush, if workspace_dirty => {
                    workspace_dirty = false;
                    let _ = *changes.borrow_and_update();
                    last_workspace_push = tokio::time::Instant::now();
                    if !flush_workspace_changes(
                        &mut session,
                        &state,
                        &subscriptions,
                        &mut cursors,
                        &mut settings,
                    ).await {
                        return;
                    }
                    continue;
                }
                Ok(()) = catalog.changed() => {
                    if !push_changes(&mut session, &state, &subscriptions, &mut cursors, true).await { return; }
                    continue;
                }
                event = terminal_events.recv() => {
                    let sent = match event {
                        Ok(event) => terminal::push_event(&mut session, &state, &mut subscriptions, &event).await,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =>
                            terminal::resync(&mut session, &state, &mut subscriptions).await,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    };
                    if !sent { return; }
                    continue;
                }
                Ok(()) = terminal_metadata.changed() => {
                    if !terminal::push_metadata(&mut session, &state, &subscriptions).await { return; }
                    continue;
                }
                update = vcs::next(&mut subscriptions) => {
                    if !send(&mut session, &state, update).await { return; }
                    continue;
                }
                message = messages.next() => match message {
                    Some(Ok(message)) => message,
                    _ => break,
                },
            };
            match message {
                AggregatedMessage::Text(text) => {
                    let Ok(frame) = serde_json::from_str::<ClientMessage>(&text) else {
                        break;
                    };
                    if matches!(frame, ClientMessage::Eof) {
                        break;
                    }
                    if !state.auth.active(&client.id) {
                        break;
                    }
                    if let Some(reply) =
                        reply(frame, &client, &state, &mut subscriptions, &mut cursors).await
                        && !send(&mut session, &state, reply).await
                    {
                        return;
                    }
                }
                AggregatedMessage::Ping(bytes) => {
                    if session.pong(&bytes).await.is_err() {
                        return;
                    }
                }
                AggregatedMessage::Pong(_) => {}
                AggregatedMessage::Close(reason) => {
                    let _ = session.close(reason).await;
                    return;
                }
                AggregatedMessage::Binary(_) => break,
            }
        }
        let _ = session.close(None).await;
    });
    Ok(response)
}

enum Subscription {
    Access(String),
    Config,
    Shell { guide_notifications: bool },
    Thread(String),
    Terminal(terminal::Stream),
    TerminalMetadata,
    Vcs(vcs::Updates),
}

fn config(state: &ServerState) -> Value {
    let mut config = state.config.clone();
    config["threadSnapshotPagination"] = json!(true);
    config["workspaceEpoch"] = json!(state.orchestration.workspace_epoch);
    for capability in ["shellDeltaV1", "threadDeltaV1", "threadTextDeltaV1"] {
        config["capabilities"][capability] = json!(true);
    }
    config["auth"] = state.auth.descriptor();
    config["providers"] = projection::providers(&state.orchestration.catalog.borrow());
    if let Ok((settings, themes)) = environment_config(state) {
        config["settings"] = settings;
        config["environmentThemes"] = themes;
        config["environment"]["capabilities"]["environmentThemes"] = json!(true);
        config["environment"]["capabilities"]["projectProviderMutation"] = json!(true);
    }
    config
}

fn environment_config(state: &ServerState) -> io::Result<(Value, Value)> {
    let instances = providers::instances(state)?;
    state.orchestration.read(|workspace| {
        let theme = &workspace.themes;
        let mut settings = json!(workspace.environment_preferences);
        settings["favorites"] = json!(workspace.environment_preferences.favorites.as_ref().map(
            |items| {
                items
                    .iter()
                    .map(ice::provider::ModelFavorite::from)
                    .collect::<Vec<_>>()
            }
        ));
        settings["providerInstances"] = instances;
        settings["reviewGuidesEnabled"] = json!(workspace.review_guides_enabled);
        settings["defaultTheme"] = json!(ice::environment::migrate_theme_id(&theme.default_theme));
        settings["defaultThemeSetAt"] = json!(theme.default_theme_set_at);
        settings["defaultAppearance"] = theme
            .default_appearance
            .map_or(json!(""), |appearance| json!(appearance));
        settings["defaultAppearanceSetAt"] = json!(theme.default_appearance_set_at);
        let published = theme
            .environment_themes()
            .map(|(id, theme)| {
                let mut theme = json!(theme);
                theme["id"] = json!(id);
                theme
            })
            .collect::<Vec<_>>();
        (settings, json!(published))
    })
}

fn snapshot(state: &ServerState, subscription: &Subscription) -> io::Result<Value> {
    match subscription {
        Subscription::Access(current) => state
            .auth
            .snapshot(current, state.orchestration.environment()),
        Subscription::Config => {
            Ok(json!({ "version": 1, "type": "snapshot", "config": config(state) }))
        }
        Subscription::Shell { .. }
        | Subscription::Thread(_)
        | Subscription::Terminal(_)
        | Subscription::TerminalMetadata
        | Subscription::Vcs(_) => {
            unreachable!("this stream manages its own snapshots")
        }
    }
}

async fn send(session: &mut Session, state: &ServerState, reply: Value) -> bool {
    let text = reply.to_string();
    let first = &reply["values"][0];
    if first["projection"].is_object() {
        tracing::debug!(
            bytes = text.len(),
            visible_items = first["projection"]["visibleTurnItems"]
                .as_array()
                .map_or(0, Vec::len),
            bounded = first["hasMoreHistory"].is_boolean(),
            has_more = first["hasMoreHistory"] == true,
            compact = first["turnItemsOmitLocalVisible"] == true,
            "outbound thread snapshot"
        );
    }
    if state.log_websocket_events {
        tracing::info!(target: "ice_code_server::rpc::ws", bytes = text.len(), "outbound WebSocket text frame");
    }
    session.text(text).await.is_ok()
}

async fn flush_workspace_changes(
    session: &mut Session,
    state: &ServerState,
    subscriptions: &HashMap<RequestId, Subscription>,
    cursors: &mut HashMap<RequestId, delta::Cursor>,
    settings: &mut Option<u64>,
) -> bool {
    if !push_changes(session, state, subscriptions, cursors, false).await {
        return false;
    }
    let next = state
        .orchestration
        .read(|workspace| workspace.settings_revision)
        .ok();
    if *settings != next {
        *settings = next;
        for (id, subscription) in subscriptions {
            if matches!(subscription, Subscription::Config)
                && let Ok(update) = snapshot(state, subscription)
                && !send(session, state, chunk(id.clone(), [update])).await
            {
                return false;
            }
        }
    }
    true
}

async fn push_changes(
    session: &mut Session,
    state: &ServerState,
    subscriptions: &HashMap<RequestId, Subscription>,
    cursors: &mut HashMap<RequestId, delta::Cursor>,
    catalog: bool,
) -> bool {
    for (id, subscription) in subscriptions {
        let eligible = if catalog {
            matches!(subscription, Subscription::Config)
        } else {
            matches!(
                subscription,
                Subscription::Shell { .. } | Subscription::Thread(_)
            )
        };
        if eligible {
            let update = if catalog {
                json!({
                    "version": 1, "type": "providerStatuses",
                    "payload": { "providers": projection::providers(&state.orchestration.catalog.borrow()) },
                })
            } else {
                let Some(cursor) = cursors.get_mut(id) else {
                    continue;
                };
                match cursor.advance(state, subscription) {
                    Ok(Some(update)) => update,
                    Ok(None) => continue,
                    Err(error) => {
                        // End the subscription rather than silently skipping a revision.
                        cursors.remove(id);
                        if !send(session, state, defect(id.clone(), error)).await {
                            return false;
                        }
                        continue;
                    }
                }
            };
            if !send(session, state, chunk(id.clone(), [update])).await {
                return false;
            }
        }
    }
    true
}

async fn reply(
    frame: ClientMessage,
    client: &auth::Client,
    state: &ServerState,
    subscriptions: &mut HashMap<RequestId, Subscription>,
    cursors: &mut HashMap<RequestId, delta::Cursor>,
) -> Option<Value> {
    match frame {
        ClientMessage::Ping => Some(json!({ "_tag": "Pong" })),
        ClientMessage::Ack | ClientMessage::Eof => None,
        ClientMessage::Interrupt { request_id } => {
            subscriptions.remove(&request_id);
            cursors.remove(&request_id);
            Some(failure(
                request_id,
                json!({ "_tag": "Interrupt", "fiberId": null }),
            ))
        }
        ClientMessage::Request {
            id,
            tag,
            payload,
            is_notification,
        } => {
            if is_notification {
                return None;
            }
            if let Some(operation) = terminal::Operation::parse(&tag) {
                if !client.allows(operation.scope()) {
                    return Some(defect(id, "Terminal access is required"));
                }
                return Some(terminal::reply(operation, id, payload, state, subscriptions).await);
            }
            if tag == "secrets.answerRequest"
                && payload["answer"]["type"] == "reference"
                && !client.allows("providers:manage")
            {
                return Some(defect(id, "Permission required: providers:manage"));
            }
            let required = match tag.as_str() {
                "server.getUsageSummary" | "server.refreshUsageRates" => "diagnostics:read",
                "server.probe"
                | "server.reportClientActivity"
                | "subscribeServerLifecycle"
                | "server.refreshProviders" => "orchestration:read",
                "server.antigravityAction" => "providers:manage",
                "server.updateSettings" if payload.get("providerInstanceMutation").is_some() => {
                    "providers:manage"
                }
                "server.updateSettings" => "settings:write",
                "workspace.saveFile" if !client.allows("filesystem:read") => "filesystem:read",
                "workspace.saveFile" => "filesystem:write",
                "filesystem.browse"
                | "workspace.listDirectory"
                | "workspace.previewFile"
                | "workspace.referenceFiles"
                | "subscribeVcsStatus"
                | "subscribeVcsBranch"
                | "vcs.refreshStatus"
                | "vcs.refreshBranch"
                | "vcs.listRefs"
                | "review.getBranchCommits"
                | "review.getDiffPreview" => "filesystem:read",
                "subscribeAuthAccess" => "access:read",
                "provider.uploadFeedback" => "orchestration:operate",
                "orchestration.dispatchCommand"
                | "orchestration.launchThread"
                | "orchestration.exportCodexCopy"
                | "agentSessions.releaseNative"
                | "agentSessions.reclaimNative"
                | "agentSessions.scan"
                | "agentSessions.import"
                | "agentSessions.prepareMigration"
                | "agentSessions.migrationReady"
                | "agentSessions.preflightMigration"
                | "projects.mutate"
                | "secrets.answerRequest"
                | "pullRequests.generateReviewGuide" => "orchestration:operate",
                "subscribeServerConfig"
                | "orchestration.subscribeShell"
                | "orchestration.subscribeThread"
                | "server.getConfig"
                | "server.getSettings"
                | "pullRequests.reviewGuide"
                | "server.discoverSourceControl"
                | "subscribeProjectClones"
                | "assets.createUrl"
                | "orchestration.searchMessages"
                | "orchestration.searchThreads"
                | "orchestration.getTurnDiff"
                | "orchestration.getFullThreadDiff"
                | "orchestration.getTurnItem"
                | "orchestration.getThreadHistory"
                | "orchestration.getThreadFamily"
                | "orchestration.getOlderSettledThreads"
                | "orchestration.getThreadProjection"
                | "orchestration.getSubagentThread"
                | "orchestration.getArchivedShellSnapshot"
                | "subscribeDeviceState" => "orchestration:read",
                _ => return Some(defect(id, format!("Unsupported operation: {tag}"))),
            };
            if !client.allows(required) {
                return Some(defect(id, format!("Permission required: {required}")));
            }
            if (tag == "orchestration.exportCodexCopy" || tag.starts_with("agentSessions."))
                && !client.allows("orchestration:read")
            {
                return Some(defect(id, "Permission required: orchestration:read"));
            }
            if matches!(
                tag.as_str(),
                "agentSessions.scan"
                    | "agentSessions.import"
                    | "agentSessions.releaseNative"
                    | "agentSessions.reclaimNative"
            ) {
                for scope in ["providers:manage", "filesystem:read"] {
                    if !client.allows(scope) {
                        return Some(defect(id, format!("Permission required: {scope}")));
                    }
                }
            }
            if (tag == "orchestration.launchThread"
                || (tag == "orchestration.dispatchCommand" && payload["type"] == "thread.fork"))
                && payload["workspaceStrategy"]["type"] == "worktree"
                && !client.allows("source-control:write")
            {
                return Some(defect(id, "Permission required: source-control:write"));
            }
            let subscription = match tag.as_str() {
                "subscribeVcsStatus" | "subscribeVcsBranch" => {
                    match vcs::subscribe(state, payload, tag == "subscribeVcsBranch") {
                        Ok(stream) => {
                            subscriptions.insert(id, Subscription::Vcs(stream));
                            return None;
                        }
                        Err(error) => return Some(defect(id, error)),
                    }
                }
                "subscribeAuthAccess" => Some(Subscription::Access(client.id.clone())),
                "subscribeServerConfig" => Some(Subscription::Config),
                "orchestration.subscribeShell" => Some(Subscription::Shell {
                    guide_notifications: payload["includeReviewGuideStatuses"] == true,
                }),
                "orchestration.subscribeThread" => match payload["threadId"].as_str() {
                    Some(thread_id) => Some(Subscription::Thread(thread_id.to_owned())),
                    None => return Some(defect(id, "A thread ID is required")),
                },
                _ => None,
            };
            if let Some(subscription) = subscription {
                cursors.remove(&id);
                let mut values = match &subscription {
                    Subscription::Shell { .. } | Subscription::Thread(_) => {
                        let http_fallback = matches!(subscription, Subscription::Shell { .. })
                            && payload["httpSnapshotFallback"] == true
                            && payload["afterSequence"].is_u64();
                        let (cursor, initial) =
                            match delta::Cursor::start(state, &subscription, &payload) {
                                Ok(value) => value,
                                Err(error) => return Some(defect(id, error)),
                            };
                        // Only resume a directory when its complete baseline is still current.
                        // Thread text revisions are subscription-local and reset on snapshot.
                        let current = matches!(subscription, Subscription::Shell { .. })
                            && payload["acceptDeltaV1"] == true
                            && payload["requestCompletionMarker"] == true
                            && payload["epoch"] == initial["epoch"]
                            && payload["afterSequence"] == initial["snapshot"]["snapshotSequence"];
                        if http_fallback && !current {
                            subscriptions.remove(&id);
                            return Some(chunk(id, [json!({"kind":"snapshot-required"})]));
                        }
                        cursors.insert(id.clone(), cursor);
                        if current { Vec::new() } else { vec![initial] }
                    }
                    _ => match snapshot(state, &subscription) {
                        Ok(view) => vec![view],
                        Err(error) => return Some(defect(id, error)),
                    },
                };
                subscriptions.insert(id.clone(), subscription);
                if payload["requestCompletionMarker"].as_bool() == Some(true) {
                    values.push(json!({ "kind": "synchronized" }));
                }
                return Some(chunk(id, values));
            }
            let started = std::time::Instant::now();
            tracing::debug!(operation = %tag, "RPC accepted");
            let result = match tag.as_str() {
                "vcs.refreshStatus"
                | "vcs.refreshBranch"
                | "vcs.listRefs"
                | "review.getBranchCommits"
                | "review.getDiffPreview" => vcs::query(state, &tag, payload).await,
                "server.probe" => Ok(json!({})),
                "orchestration.exportCodexCopy" => match (
                    payload["threadId"].as_str(),
                    payload["expectedLastRunId"]
                        .as_str()
                        .and_then(|id| uuid::Uuid::parse_str(id).ok()),
                ) {
                    (Some(thread_id), Some(last_run)) => {
                        crate::local::Session(state.orchestration.clone())
                            .export_codex_copy(thread_id, last_run)
                            .await
                            .and_then(|copy| serde_json::to_value(copy).map_err(io::Error::other))
                    }
                    _ => Err(commands::missing("Thread ID and expected last run ID")),
                },
                "server.getUsageSummary" => usage::get_summary(state, payload).await,
                "server.refreshUsageRates" => usage::refresh_rates(state).await,
                "pullRequests.reviewGuide" | "pullRequests.generateReviewGuide" => {
                    crate::mcp::pull_requests::guide_for_client(
                        state,
                        payload,
                        tag == "pullRequests.generateReviewGuide",
                    )
                    .await
                }
                "server.getConfig" => Ok(config(state)),
                "server.getSettings" => environment_config(state).map(|(settings, _)| settings),
                "server.updateSettings" => providers::update(state, payload).await,
                "server.antigravityAction" => {
                    providers::antigravity_action(state, payload, &client.id).await
                }
                "server.refreshProviders" => providers::refresh(state, &payload).await,
                "provider.uploadFeedback" => match payload["threadId"].as_str() {
                    Some(id) => state
                        .orchestration
                        .upload_feedback(id, payload["reason"].as_str())
                        .await
                        .map(|id| json!({"feedbackId":id})),
                    None => Err(commands::missing("Thread ID")),
                },
                "server.reportClientActivity" => Ok(Value::Null),
                "agentSessions.scan"
                | "agentSessions.import"
                | "agentSessions.releaseNative"
                | "agentSessions.reclaimNative"
                | "agentSessions.migrationReady"
                | "agentSessions.preflightMigration"
                | "agentSessions.prepareMigration" => session_request(state, &tag, payload).await,
                "server.discoverSourceControl" => Ok(json!({
                    "versionControlSystems": [], "sourceControlProviders": [],
                })),
                "subscribeProjectClones" => return Some(chunk(id, [json!([])])),
                "assets.createUrl" => assets::create_url(state, client, payload).await,
                "orchestration.searchMessages" => commands::search_messages(state, payload),
                "orchestration.searchThreads" => queries::search_threads(state, payload),
                "orchestration.getTurnDiff" => queries::get_turn_diff(state, payload),
                "orchestration.getFullThreadDiff" => queries::get_full_thread_diff(state, payload),
                "orchestration.getTurnItem" => queries::get_turn_item(state, payload),
                "orchestration.getThreadHistory" => {
                    match (payload["threadId"].as_str(), payload["cursor"].as_str()) {
                        (Some(id), Some(cursor)) => history::read(state, id, Some(cursor), false),
                        _ => Err(commands::missing("Thread ID and history cursor")),
                    }
                }
                "orchestration.getThreadFamily" => queries::get_thread_family(state, payload),
                "orchestration.getOlderSettledThreads" => {
                    queries::get_older_settled_threads(state, payload)
                }
                "workspace.referenceFiles" => commands::reference_files(state, payload).await,
                "workspace.listDirectory" | "workspace.previewFile" | "workspace.saveFile" => {
                    commands::workspace_files(
                        state,
                        &tag,
                        payload,
                        client.allows("filesystem:write"),
                    )
                    .await
                }
                "filesystem.browse" => commands::browse(state, payload).await,
                "projects.mutate" => commands::project(state, payload).await,
                "orchestration.launchThread" => commands::launch(state, payload, &client.id).await,
                "orchestration.dispatchCommand" => {
                    commands::dispatch(state, payload, &client.id).await
                }
                "secrets.answerRequest" => {
                    serde_json::from_value::<crate::mcp::secrets::Answer>(payload)
                        .map_err(|_| commands::missing("Secret request answer"))
                        .and_then(|answer| answer.apply(&state.orchestration))
                        .map(|()| Value::Null)
                }
                "orchestration.getSubagentThread" => match (
                    payload["threadId"].as_str(),
                    serde_json::from_value::<Vec<String>>(payload["path"].clone()),
                ) {
                    (Some(id), Ok(path)) => state
                        .orchestration
                        .subagent_thread(id, &path)
                        .await
                        .and_then(|thread| serde_json::to_value(thread).map_err(io::Error::other)),
                    _ => Err(commands::missing("Thread and subagent path")),
                },
                "orchestration.getThreadProjection" => payload["threadId"]
                    .as_str()
                    .ok_or_else(|| commands::missing("Thread ID"))
                    .and_then(|id| thread_view(state, id))
                    .map(|mut view| view["projection"].take()),
                "orchestration.getArchivedShellSnapshot" => queries::archived_shell_snapshot(state),
                "subscribeServerLifecycle" => return Some(chunk(id, &state.lifecycle)),
                "subscribeDeviceState" => {
                    return Some(chunk(
                        id,
                        [json!({
                            "hostStatus": "disabled", "hostStatuses": {}, "hosts": [],
                            "devices": [], "sessions": [], "onboardingCompleted": false,
                            "agentAccessEnabled": false, "hubBasePath": "/api/device-hub", "revision": 0
                        })],
                    ));
                }
                _ => Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("This operation is not available on ice-server: {tag}"),
                )),
            };
            let elapsed_ms = started.elapsed().as_millis();
            Some(match result {
                Ok(value) => {
                    tracing::debug!(operation = %tag, elapsed_ms, "RPC completed");
                    success(id, value)
                }
                Err(error) => {
                    tracing::warn!(operation = %tag, elapsed_ms, kind = ?error.kind(), "RPC failed");
                    if let Some(public) = ClientError::from_io(&error) {
                        failure(id, json!({"_tag":"Fail","error":public}))
                    } else if tag == "agentSessions.preflightMigration"
                        && error.kind() == io::ErrorKind::WouldBlock
                    {
                        failure(
                            id,
                            // Effect strips custom fields on defects. Keep retryability in the typed error.
                            json!({"_tag":"Fail","error":{"message":error.to_string(),"retryable":true}}),
                        )
                    } else {
                        defect(id, error)
                    }
                }
            })
        }
    }
}

async fn session_request(state: &ServerState, tag: &str, payload: Value) -> io::Result<Value> {
    let session = crate::local::Session(state.orchestration.clone());
    let field = |key: &str| {
        payload[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| commands::missing(key))
    };
    match tag {
        "agentSessions.releaseNative" => {
            let expected = uuid::Uuid::parse_str(field("expectedLastRunId")?)
                .map_err(|_| commands::missing("expectedLastRunId"))?;
            Ok(serde_json::to_value(
                session.release_native(field("threadId")?, expected).await?,
            )?)
        }
        "agentSessions.reclaimNative" => {
            let handoff = uuid::Uuid::parse_str(field("handoffId")?)
                .map_err(|_| commands::missing("handoffId"))?;
            let added = session.reclaim_native(field("threadId")?, handoff).await?;
            Ok(json!({"addedTurns": added}))
        }
        "agentSessions.scan" => Ok(serde_json::to_value(
            session.scan_agent_sessions(field("projectId")?).await?,
        )?),
        "agentSessions.import" => Ok(serde_json::to_value(
            session
                .import_agent_session(field("projectId")?, field("candidateId")?)
                .await?,
        )?),
        "agentSessions.prepareMigration" => {
            let expected = uuid::Uuid::parse_str(field("expectedLastRunId")?)
                .map_err(|_| commands::missing("expectedLastRunId"))?;
            let mut migration = session
                .prepare_migration(field("threadId")?, expected)
                .await?;
            // Older peers reject any unknown field on the transfer envelope.
            if payload["includeMetadata"] != true {
                migration.metadata = Default::default();
            }
            Ok(serde_json::to_value(migration)?)
        }
        "agentSessions.migrationReady" => {
            let probe = serde_json::from_value(payload["probe"].clone())?;
            Ok(json!({"ready": session.migration_ready(probe).await?}))
        }
        "agentSessions.preflightMigration" => {
            let probe = serde_json::from_value(payload["probe"].clone())?;
            Ok(serde_json::to_value(
                session
                    .preflight_migration(field("projectId")?, probe)
                    .await?,
            )?)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unknown session request.",
        )),
    }
}

fn success(request_id: RequestId, value: Value) -> Value {
    json!({
        "_tag": "Exit", "requestId": request_id,
        "exit": { "_tag": "Success", "value": value }
    })
}

fn chunk(request_id: RequestId, values: impl Serialize) -> Value {
    json!({ "_tag": "Chunk", "requestId": request_id, "values": values })
}

fn failure(request_id: RequestId, cause: Value) -> Value {
    json!({
        "_tag": "Exit", "requestId": request_id,
        "exit": { "_tag": "Failure", "cause": [cause] }
    })
}

fn defect(request_id: RequestId, error: impl std::fmt::Display) -> Value {
    failure(
        request_id,
        json!({ "_tag": "Die", "defect": error.to_string() }),
    )
}
