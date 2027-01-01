//! Browser sessions stay on the sharing host. Only an explicitly granted
//! environment may receive traffic, with a separate, scope-limited session.
use super::{PairingLink, Sharing};
use crate::{ServerState, auth};
use actix_web::{
    Error, FromRequest, HttpMessage, HttpRequest, HttpResponse,
    body::{EitherBody, MessageBody},
    dev::{ServiceRequest, ServiceResponse},
    error::{
        ErrorBadGateway, ErrorInternalServerError, ErrorServiceUnavailable, ErrorUnauthorized,
    },
    middleware::Next,
    web,
};
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use ice::{environment::EnvironmentIdentity, http, sharing::SessionLifetime};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{OnceCell, watch};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use url::Url;
use uuid::Uuid;

type OpenSession =
    dyn Fn(Vec<String>) -> BoxFuture<'static, io::Result<(Url, String, Option<i64>)>> + Send + Sync;

pub struct Destination {
    identity: EnvironmentIdentity,
    forwarded_port: Option<u16>,
    generation: u64,
    open: Box<OpenSession>,
    sessions: Mutex<HashMap<String, Arc<OnceCell<Session>>>>,
}

struct Session {
    origin: Url,
    forwarded_port: Option<u16>,
    cookie: String,
    expires_at: Option<i64>,
    client: http::Client,
}

impl Destination {
    pub fn new<F, Fut>(identity: EnvironmentIdentity, generation: u64, open: F) -> Self
    where
        F: Fn(Vec<String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = io::Result<(Url, String)>> + Send + 'static,
    {
        Self::with_expiring_sessions(identity, generation, move |scopes| {
            let session = open(scopes);
            async move {
                let (origin, cookie) = session.await?;
                Ok((origin, cookie, None))
            }
        })
    }

    pub fn with_expiring_sessions<F, Fut>(
        identity: EnvironmentIdentity,
        generation: u64,
        open: F,
    ) -> Self
    where
        F: Fn(Vec<String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = io::Result<(Url, String, Option<i64>)>> + Send + 'static,
    {
        Self {
            identity,
            forwarded_port: None,
            generation,
            open: Box::new(move |scopes| Box::pin(open(scopes))),
            sessions: Default::default(),
        }
    }

    pub fn with_forwarded_port(mut self, port: Option<u16>) -> Self {
        self.forwarded_port = port;
        self
    }

    async fn session(&self, client: &auth::Client) -> actix_web::Result<Arc<OnceCell<Session>>> {
        let slot = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| ErrorInternalServerError("Session cache unavailable"))?;
            let slot = sessions.entry(client.id.clone()).or_default();
            // A remote may issue shorter-lived cookies than the sharing host.
            // Replace only naturally expired sessions, never retry a denied request.
            if let Some(expires) = slot.get().and_then(|session| session.expires_at)
                && expires <= time::OffsetDateTime::now_utc().unix_timestamp()
            {
                *slot = Arc::default();
            }
            slot.clone()
        };
        slot.get_or_try_init(|| async {
            let (origin, cookie, expires_at) =
                (self.open)(client.scopes.clone()).await.map_err(|_| {
                    ErrorServiceUnavailable("The environment could not authorize these permissions")
                })?;
            let timeout = Duration::from_secs(60);
            let http = match self.forwarded_port {
                Some(port) => http::Client::loopback(timeout, port),
                None => http::Client::new(http::Options {
                    timeout: Some(timeout),
                    ..Default::default()
                }),
            }
            .map_err(ErrorInternalServerError)?;
            Ok::<_, Error>(Session {
                origin,
                forwarded_port: self.forwarded_port,
                cookie,
                expires_at,
                client: http,
            })
        })
        .await?;
        Ok(slot)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Destinations(watch::Sender<BTreeMap<Uuid, Arc<Destination>>>);

impl Destinations {
    pub(crate) fn online(&self, id: Uuid) -> bool {
        self.0.borrow().contains_key(&id)
    }

    pub(super) fn watch_sessions(&self, auth: &Arc<auth::BrowserAuth>) {
        let mut changes = auth.changes.subscribe();
        let auth = Arc::downgrade(auth);
        let destinations = self.0.subscribe();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let Some(auth) = auth.upgrade() else { break };
                if destinations.borrow().is_empty() {
                    continue;
                }
                let Ok(clients) = auth.clients() else {
                    continue;
                };
                let active: std::collections::HashSet<_> = clients
                    .into_iter()
                    .filter(|client| !client.pending)
                    .map(|client| client.id)
                    .collect();
                for entry in destinations.borrow().values() {
                    if let Ok(mut sessions) = entry.sessions.lock() {
                        sessions.retain(|id, _| active.contains(id));
                    }
                }
            }
        });
    }
}

impl Sharing {
    pub fn set_destinations(&self, entries: impl IntoIterator<Item = Destination>) {
        let local = self.state.orchestration.environment().id;
        self.state.destinations.0.send_if_modified(|current| {
            let mut next = BTreeMap::new();
            for entry in entries {
                let id = entry.identity.id;
                if id == local {
                    continue;
                }
                let destination = match current.get(&id) {
                    Some(old)
                        if old.generation == entry.generation && old.identity == entry.identity =>
                    {
                        old.clone()
                    }
                    _ => Arc::new(entry),
                };
                next.insert(id, destination);
            }
            if current.len() == next.len()
                && current
                    .iter()
                    .all(|(id, old)| next.get(id).is_some_and(|entry| Arc::ptr_eq(old, entry)))
            {
                return false;
            }
            *current = next;
            true
        });
    }

    pub fn destinations(&self) -> Vec<EnvironmentIdentity> {
        self.state
            .destinations
            .0
            .borrow()
            .values()
            .map(|entry| entry.identity.clone())
            .collect()
    }

    pub fn create_for(
        &self,
        label: &str,
        scopes: &[String],
        local: bool,
        ids: &[Uuid],
    ) -> io::Result<PairingLink> {
        self.create_with_lifetime(label, scopes, local, ids, SessionLifetime::default())
    }

    pub fn create_with_lifetime(
        &self,
        label: &str,
        scopes: &[String],
        local: bool,
        ids: &[Uuid],
        lifetime: SessionLifetime,
    ) -> io::Result<PairingLink> {
        if ids.is_empty() && !local {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select at least one environment",
            ));
        }
        let mut choices = Vec::new();
        if local && !ids.is_empty() {
            choices.push(self.state.orchestration.environment().clone());
        }
        let online = self.state.destinations.0.borrow();
        for id in ids {
            let entry = online.get(id).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotConnected,
                    "Selected environment is offline",
                )
            })?;
            if !choices.contains(&entry.identity) {
                choices.push(entry.identity.clone());
            }
        }
        let selected = if local { None } else { ids.first().copied() };
        let token = Uuid::new_v4();
        let link = self
            .state
            .auth
            .issue_for(token, label, scopes, &choices, selected, lifetime)?;
        Ok(PairingLink::new(link.id, token))
    }
}

pub(crate) fn routes(config: &mut web::ServiceConfig) {
    config
        .route("/api/auth/environments", web::get().to(environments))
        .route("/api/auth/environments/{id}/usage", web::post().to(usage))
        .route("/api/auth/environment", web::post().to(select));
}

async fn environments(
    req: HttpRequest,
    state: web::Data<ServerState>,
) -> actix_web::Result<HttpResponse> {
    let client = state
        .auth
        .browser(&req)?
        .ok_or_else(|| ErrorUnauthorized("Pairing required"))?;
    let local = state.orchestration.environment();
    let active = state
        .auth
        .selected(&client.id)
        .map_err(ErrorInternalServerError)?
        .unwrap_or(local.id);
    let choices = state
        .auth
        .environments(&client.id, local)
        .map_err(ErrorInternalServerError)?;
    let online = state.destinations.0.borrow();
    let environments: Vec<_> = choices
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "label": entry.name,
                "online": entry.id == local.id || online.contains_key(&entry.id)
            })
        })
        .collect();
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"environments":environments,"activeEnvironmentId":active})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Select {
    environment_id: Uuid,
}

fn granted_client(
    req: &HttpRequest,
    state: &ServerState,
    id: Uuid,
) -> actix_web::Result<auth::Client> {
    let client = state
        .auth
        .browser(req)?
        .ok_or_else(|| ErrorUnauthorized("Pairing required"))?;
    let local = state.orchestration.environment();
    if !state
        .auth
        .environments(&client.id, local)
        .map_err(ErrorInternalServerError)?
        .iter()
        .any(|entry| entry.id == id)
    {
        return Err(actix_web::error::ErrorForbidden(
            "Environment is outside this link's scope",
        ));
    }
    Ok(client)
}

async fn open_destination(
    state: &ServerState,
    client: &auth::Client,
    id: Uuid,
) -> actix_web::Result<Arc<OnceCell<Session>>> {
    let destination = state
        .destinations
        .0
        .borrow()
        .get(&id)
        .cloned()
        .ok_or_else(offline)?;
    let slot = destination.session(client).await?;
    if !state
        .destinations
        .0
        .borrow()
        .get(&id)
        .is_some_and(|entry| Arc::ptr_eq(entry, &destination))
    {
        return Err(offline());
    }
    Ok(slot)
}

async fn select(
    req: HttpRequest,
    state: web::Data<ServerState>,
    input: web::Json<Select>,
) -> actix_web::Result<HttpResponse> {
    let id = input.environment_id;
    let client = granted_client(&req, &state, id)?;
    let local = state.orchestration.environment();
    if id != local.id {
        open_destination(&state, &client, id).await?;
    }
    state.auth.select_environment(&client.id, local, id)?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"activeEnvironmentId":id})))
}

// A usage query must never select a different environment for the browser's
// active WebSocket. Authorize the target independently on both hosts.
async fn usage(
    req: HttpRequest,
    state: web::Data<ServerState>,
    id: web::Path<Uuid>,
    input: web::Json<serde_json::Value>,
) -> actix_web::Result<HttpResponse> {
    let id = id.into_inner();
    let client = granted_client(&req, &state, id)?;
    if !client.allows("diagnostics:read") {
        return Err(actix_web::error::ErrorForbidden(
            "Permission required: diagnostics:read",
        ));
    }
    let response = if id == state.orchestration.environment().id {
        let summary = crate::rpc::usage::get_summary(&state, input.into_inner())
            .await
            .map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidInput {
                    actix_web::error::ErrorBadRequest(error)
                } else {
                    ErrorInternalServerError(error)
                }
            })?;
        HttpResponse::Ok()
            .insert_header(("Cache-Control", "private, no-store"))
            .json(summary)
    } else {
        let slot = open_destination(&state, &client, id).await?;
        let session = slot.get().ok_or_else(offline)?;
        let mut url = session.origin.clone();
        url.set_path(&format!("/api/auth/environments/{id}/usage"));
        url.set_query(None);
        let response = session
            .client
            .request(http::Method::POST, url)
            .header(http::header::COOKIE, &session.cookie)
            .json(&input.into_inner())
            .send()
            .await
            .map_err(|_| ErrorBadGateway("Environment usage request failed"))?;
        if !response.status().is_success() {
            let status = actix_web::http::StatusCode::from_u16(response.status().as_u16())
                .map_err(ErrorBadGateway)?;
            return Ok(HttpResponse::build(status).finish());
        }
        stream_response(
            response,
            HttpResponse::Ok().content_type("application/json"),
        )
    };
    if state.auth.browser(&req)?.is_none() {
        return Err(ErrorUnauthorized("Session expired"));
    }
    Ok(response)
}

fn offline() -> Error {
    ErrorServiceUnavailable("The selected environment is offline")
}

pub(crate) async fn route(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<EitherBody<impl MessageBody>>, Error> {
    let path = req.path();
    let remote_capable = path == "/ws"
        || path == "/.well-known/t3/environment"
        || path.starts_with("/api/orchestration/")
        || path.starts_with("/api/assets/");
    if !remote_capable {
        return Ok(next.call(req).await?.map_into_left_body());
    }
    let state = req
        .app_data::<web::Data<ServerState>>()
        .cloned()
        .ok_or_else(offline)?;
    let Some(client) = state.auth.browser(req.request())? else {
        return Ok(next.call(req).await?.map_into_left_body());
    };
    let Some(id) = state
        .auth
        .selected(&client.id)
        .map_err(ErrorInternalServerError)?
    else {
        return Ok(next.call(req).await?.map_into_left_body());
    };
    let destinations = state.destinations.0.subscribe();
    let destination = destinations
        .borrow()
        .get(&id)
        .cloned()
        .ok_or_else(offline)?;
    let slot = destination.session(&client).await?;
    let session = slot.get().ok_or_else(offline)?;
    let (request, body) = req.into_parts();
    let changes = state.auth.changes.subscribe();
    if !state.auth.active_in(&client.id, Some(id))
        || !destinations
            .borrow()
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, &destination))
    {
        return Err(offline());
    }
    let response = if request.path() == "/ws" {
        let guard = state
            .auth
            .connected(&client.id)
            .map_err(ErrorInternalServerError)?;
        let access = crate::rpc::shared_access::SharedAccess::new(&state, &client);
        let lease = Lease {
            auth: state.auth.clone(),
            client: client.id,
            destination,
            changes,
            destinations,
            public: request.extensions_mut().remove::<auth::PublicAccess>(),
            _connection: guard,
        };
        websocket(&request, body, session, lease, access).await?
    } else {
        forward(&request, body, session).await?
    };
    Ok(ServiceResponse::new(request, response).map_into_right_body())
}

async fn forward(
    request: &HttpRequest,
    mut body: actix_web::dev::Payload,
    session: &Session,
) -> actix_web::Result<HttpResponse> {
    let json_limit = match request.path() {
        "/api/orchestration/session-migrations" => {
            Some(crate::agent_sessions::MIGRATION_REQUEST_BYTES)
        }
        "/api/orchestration/workspace/save" => Some(crate::rpc::FILE_SAVE_BYTES),
        _ => None,
    };
    let method = match request.method().as_str() {
        "GET" => http::Method::GET,
        "POST" if json_limit.is_some() || request.path() == "/api/orchestration/attachments" => {
            http::Method::POST
        }
        _ => return Ok(HttpResponse::MethodNotAllowed().finish()),
    };
    let mut url = session.origin.clone();
    url.set_path(request.path());
    url.set_query(request.uri().query());
    if !(url.path().starts_with("/api/orchestration/")
        || url.path().starts_with("/api/assets/")
        || url.path() == "/.well-known/t3/environment")
    {
        return Ok(HttpResponse::BadRequest().finish());
    }
    // No inbound cookies, Host, Authorization, or forwarding headers reach the child.
    let upload = method == http::Method::POST;
    let mut outbound = session
        .client
        .request(method, url)
        .header(http::header::COOKIE, &session.cookie);
    if let Some(version) = request
        .headers()
        .get("x-t3-orchestration-protocol")
        .and_then(|value| value.to_str().ok())
    {
        outbound = outbound.header("x-t3-orchestration-protocol", version);
    }
    if upload {
        let limit = if let Some(limit) = json_limit {
            let json = request
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"));
            if !json {
                return Ok(HttpResponse::UnsupportedMediaType().finish());
            }
            outbound = outbound.header(http::header::CONTENT_TYPE, "application/json");
            limit as u64
        } else {
            crate::local::MAX_ATTACHMENT_BYTES
        };
        let mut bytes = Vec::new();
        while let Some(chunk) = body.next().await {
            let chunk = chunk?;
            if (bytes.len() + chunk.len()) as u64 > limit {
                return Ok(HttpResponse::PayloadTooLarge().finish());
            }
            bytes.extend_from_slice(&chunk);
        }
        outbound = outbound.body(bytes);
    }
    let response = outbound
        .send()
        .await
        .map_err(|_| ErrorBadGateway("Environment request failed"))?;
    let status = actix_web::http::StatusCode::from_u16(response.status().as_u16())
        .map_err(ErrorBadGateway)?;
    let mut result = HttpResponse::build(status);
    for name in [
        "content-type",
        "content-disposition",
        "x-content-type-options",
        "content-security-policy",
    ] {
        if let Some(value) = response.headers().get(name).and_then(|v| v.to_str().ok()) {
            result.insert_header((name, value));
        }
    }
    Ok(stream_response(response, &mut result))
}

fn stream_response(
    response: http::Response,
    result: &mut actix_web::HttpResponseBuilder,
) -> HttpResponse {
    result.insert_header(("Cache-Control", "private, no-store"));
    result.streaming(futures_util::stream::try_unfold(
        response,
        |mut response| async move {
            Ok::<_, io::Error>(response.chunk().await?.map(|chunk| (chunk, response)))
        },
    ))
}

struct Lease {
    auth: Arc<auth::BrowserAuth>,
    client: String,
    destination: Arc<Destination>,
    changes: watch::Receiver<u64>,
    destinations: watch::Receiver<BTreeMap<Uuid, Arc<Destination>>>,
    public: Option<auth::PublicAccess>,
    _connection: auth::access::ConnectionGuard,
}

impl Lease {
    async fn ended(&mut self) {
        let id = self.destination.identity.id;
        loop {
            tokio::select! {
                _ = async {
                    if let Some(public) = &mut self.public {
                        let _ = public.0.changed().await;
                    }
                }, if self.public.is_some() => return,
                result = self.changes.changed() => {
                    if result.is_err() || !self.auth.active_in(&self.client, Some(id)) {
                        return;
                    }
                }
                result = self.destinations.changed() => {
                    let entries = self.destinations.borrow();
                    if result.is_err() || !entries.get(&id).is_some_and(|entry| Arc::ptr_eq(entry, &self.destination)) {
                        return;
                    }
                }
            }
        }
    }
}

async fn websocket(
    request: &HttpRequest,
    body: actix_web::dev::Payload,
    session: &Session,
    mut lease: Lease,
    mut access: crate::rpc::shared_access::SharedAccess,
) -> actix_web::Result<HttpResponse> {
    let mut url = session.origin.join("/ws").map_err(ErrorBadGateway)?;
    url.set_scheme(if session.origin.scheme() == "https" {
        "wss"
    } else {
        "ws"
    })
    .map_err(|_| offline())?;
    let mut upstream = url.as_str().into_client_request().map_err(|_| offline())?;
    if let Some(port) = session.forwarded_port {
        upstream.headers_mut().insert(
            "host",
            format!("127.0.0.1:{port}").parse().map_err(|_| offline())?,
        );
    }
    upstream
        .headers_mut()
        .insert("cookie", session.cookie.parse().map_err(|_| offline())?);
    let (mut remote, _) = tokio::time::timeout(
        Duration::from_secs(12),
        tokio_tungstenite::connect_async(upstream),
    )
    .await
    .map_err(|_| offline())?
    .map_err(|_| offline())?;
    let mut payload = body;
    let body = web::Payload::from_request(request, &mut payload).await?;
    let (response, mut client, input) = actix_ws::handle(request, body)?;
    let mut input = input
        .max_frame_size(crate::rpc::MAX_MESSAGE_BYTES)
        .aggregate_continuations()
        .max_continuation_size(crate::rpc::MAX_MESSAGE_BYTES);
    actix_web::rt::spawn(async move {
        let relay = async {
            loop {
                tokio::select! {
                    result = access.changes.changed() => {
                        if result.is_err() || !access.refresh(&mut client).await {
                            break;
                        }
                    }
                    frame = input.next() => match frame {
                        Some(Ok(actix_ws::AggregatedMessage::Text(text))) => {
                            if let Some(reply) = access.handle(&text) {
                                if client.text(reply.to_string()).await.is_err() {
                                    break;
                                }
                            } else if remote.send(Message::text(text.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(actix_ws::AggregatedMessage::Ping(bytes))) => {
                            if client.pong(&bytes).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(actix_ws::AggregatedMessage::Pong(_))) => {}
                        _ => break,
                    },
                    frame = remote.next() => match frame {
                        Some(Ok(Message::Text(text))) => {
                            if client.text(text.to_string()).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Ping(_))) => {
                            if remote.flush().await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Pong(_))) => {}
                        _ => break,
                    },
                }
            }
        };
        tokio::select! {
            biased;
            _ = lease.ended() => {}
            _ = relay => {}
        }
        let _ = client.close(None).await;
    });
    Ok(response)
}
