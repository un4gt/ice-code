//! Run-scoped HTTP MCP endpoint for the local provider.

use std::{
    collections::{HashMap, HashSet},
    io,
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
    sync::{Arc, Mutex, Weak},
};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, dev::ServerHandle, http::header, web};
use ice::orchestration::TurnOptions;
use ice_code_mcp::{DEFINITIONS, Exposure, ice_definition};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{runtime::Handle, sync::watch};
use uuid::Uuid;

use crate::orchestration::Orchestration;

pub(crate) mod attachments;
pub(crate) mod configuration;
mod environment;
mod forge;
mod issues;
mod orchestrator;
pub(crate) mod peer;
mod preview;
pub(crate) mod projects;
pub(super) mod pull_requests;
mod scheduled;
pub(crate) mod secrets;
pub(super) mod shared;
#[cfg(test)]
mod tests;
mod theme;
pub mod thread_cli;
mod threads;
mod tools;
pub(crate) mod worktrees;
pub(super) use attachments::Uploads;
pub(crate) use threads::ThreadPages;

const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
const AUTH_SCHEME: &str = "Bearer ";
const DEFERRED_HEADER: &str = "ice-tool-exposure";

pub(super) fn instructions() -> &'static str {
    tools::INSTRUCTIONS
}

#[derive(Clone)]
pub(super) struct Caller {
    pub(super) thread_id: String,
    pub(super) run_id: Uuid,
    pub(super) options: TurnOptions,
    pub(super) client_id: Option<String>,
    pub(super) peer_scopes: Option<Vec<String>>,
    pub(super) read_only: bool,
}

impl Caller {
    pub(super) fn is_peer(&self) -> bool {
        self.client_id.is_some()
    }
}

struct Endpoint {
    address: SocketAddrV4,
    service: Weak<Orchestration>,
    callers: Mutex<HashMap<Uuid, Authorized>>,
    loaded_tools: Mutex<HashMap<Uuid, HashSet<String>>>,
    #[cfg(test)]
    calls: Mutex<Vec<(String, bool)>>,
}

#[derive(Clone)]
struct Authorized {
    caller: Caller,
    initialized: watch::Sender<bool>,
    discovered: Arc<Mutex<HashSet<String>>>,
}

pub(super) struct Server {
    endpoint: Arc<Endpoint>,
    handle: ServerHandle,
}

impl Server {
    pub(super) fn start(service: Weak<Orchestration>, runtime: &Handle) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = match listener.local_addr()? {
            std::net::SocketAddr::V4(address) => address,
            std::net::SocketAddr::V6(_) => unreachable!("bound an IPv4 socket"),
        };
        let endpoint = Arc::new(Endpoint {
            address,
            service,
            callers: Mutex::new(HashMap::new()),
            loaded_tools: Mutex::new(HashMap::new()),
            #[cfg(test)]
            calls: Mutex::new(Vec::new()),
        });
        let data = web::Data::from(Arc::clone(&endpoint));
        let server = HttpServer::new(move || App::new().app_data(data.clone()).configure(routes))
            .workers(1)
            .disable_signals()
            .shutdown_timeout(2)
            .listen(listener)?
            .run();
        let handle = server.handle();
        runtime.spawn(server);
        Ok(Self { endpoint, handle })
    }

    pub(super) fn grant(&self, caller: Caller) -> io::Result<Grant> {
        let token = Uuid::new_v4();
        let (initialized, ready) = watch::channel(false);
        self.endpoint
            .callers
            .lock()
            .map_err(|_| io::Error::other("MCP caller lock was poisoned"))?
            .insert(
                token,
                Authorized {
                    caller,
                    initialized,
                    discovered: Default::default(),
                },
            );
        Ok(Grant {
            endpoint: Arc::clone(&self.endpoint),
            token,
            ready,
        })
    }

    #[cfg(test)]
    pub(super) fn calls(&self) -> Vec<(String, bool)> {
        self.endpoint.calls.lock().expect("MCP audit lock").clone()
    }
}

fn routes(config: &mut web::ServiceConfig) {
    config
        .app_data(web::PayloadConfig::new(2 * 1024 * 1024))
        .route("/mcp", web::post().to(post))
        .route(
            "/api/attachments/upload/{token}",
            web::post().to(attachments::upload),
        );
}

impl Drop for Server {
    fn drop(&mut self) {
        // Constructing stop queues the command immediately.
        drop(self.handle.stop(false));
    }
}

pub(super) struct Grant {
    endpoint: Arc<Endpoint>,
    token: Uuid,
    ready: watch::Receiver<bool>,
}

impl Grant {
    pub(super) fn url(&self) -> String {
        format!("http://{}/mcp", self.endpoint.address)
    }

    pub(super) fn authorization(&self) -> String {
        format!("{AUTH_SCHEME}{}", self.token)
    }

    pub(super) fn update_caller(&self, caller: Caller) -> io::Result<()> {
        let mut callers = self
            .endpoint
            .callers
            .lock()
            .map_err(|_| io::Error::other("MCP caller lock was poisoned"))?;
        if let Some(entry) = callers.get_mut(&self.token) {
            entry.caller = caller;
        }
        Ok(())
    }

    pub(super) async fn wait_for_initialize(&self) -> bool {
        let mut ready = self.ready.clone();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            ready.wait_for(|ready| *ready),
        )
        .await
        .is_ok_and(|result| result.is_ok())
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        if let Ok(mut callers) = self.endpoint.callers.lock() {
            callers.remove(&self.token);
        }
        if let Ok(mut loaded) = self.endpoint.loaded_tools.lock() {
            loaded.remove(&self.token);
        }
    }
}

#[derive(Deserialize)]
struct Request {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

async fn post(request: HttpRequest, body: web::Bytes, state: web::Data<Endpoint>) -> HttpResponse {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if headers.contains_key(header::ORIGIN) || host != Some(state.address.to_string().as_str()) {
        return HttpResponse::Forbidden().finish();
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix(AUTH_SCHEME))
        .and_then(|value| Uuid::parse_str(value).ok());
    let Some((
        token,
        Authorized {
            caller,
            initialized,
            ..
        },
    )) = token.and_then(|token| {
        state
            .callers
            .lock()
            .ok()?
            .get(&token)
            .cloned()
            .map(|caller| (token, caller))
    })
    else {
        return HttpResponse::Unauthorized().finish();
    };
    let mode = Exposure::from_header(
        headers
            .get(DEFERRED_HEADER)
            .and_then(|value| value.to_str().ok()),
    );
    let deferred = mode != Exposure::Direct;
    let can_stream = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|value| value.trim().starts_with("text/event-stream"))
        });
    let Some(service) = state.service.upgrade() else {
        return HttpResponse::ServiceUnavailable().finish();
    };
    let request: Request = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return rpc_error(Value::Null, -32700, "Invalid JSON-RPC request"),
    };
    if request.jsonrpc != "2.0" {
        return rpc_error(
            request.id.unwrap_or(Value::Null),
            -32600,
            "Invalid JSON-RPC version",
        );
    }
    let Some(id) = request.id else {
        return HttpResponse::Accepted().finish();
    };
    let mut list_changed = false;
    let result = match request.method.as_str() {
        "initialize" => {
            initialized.send_replace(true);
            let requested = request.params["protocolVersion"].as_str();
            let version = requested
                .filter(|version| PROTOCOL_VERSIONS.contains(version))
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": deferred && can_stream } },
                "serverInfo": { "name": "ice-code", "version": env!("CARGO_PKG_VERSION") },
                "instructions": tools::INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            let available = tools::available(&service, &caller).await;
            let loaded = state.loaded_tools.lock().ok();
            let loaded = loaded.as_ref().and_then(|sessions| sessions.get(&token));
            let mut definitions: Vec<_> = available
                .into_iter()
                .filter(|tool| mode.lists(&ice_code_mcp::ice_name(&tool.name), loaded))
                .map(ice_definition)
                .collect();
            if deferred {
                definitions.push(ice_definition(&DEFINITIONS["tool_search"]));
            }
            if mode == Exposure::Proxy {
                definitions.push(ice_definition(&DEFINITIONS["tool_call"]));
            }
            json!({ "tools": definitions })
        }
        "tools/call" => {
            let Some(name) = request.params["name"].as_str() else {
                return rpc_error(id, -32602, "A tool name is required");
            };
            let arguments = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let outcome = if name == "tool_search" && deferred {
                tools::search(&service, &caller, arguments, mode)
                    .await
                    .map(|results| {
                        if mode == Exposure::Deferred
                            && let Ok(mut loaded) = state.loaded_tools.lock()
                        {
                            let loaded = loaded.entry(token).or_default();
                            let count = loaded.len();
                            loaded.extend(
                                results
                                    .iter()
                                    .filter_map(|tool| tool["name"].as_str().map(str::to_owned)),
                            );
                            list_changed = loaded.len() != count;
                        }
                        json!({ "tools": results })
                    })
            } else {
                let origin = format!("http://{}", state.address);
                if name == "tool_call" && mode == Exposure::Proxy {
                    match ice_code_mcp::validate_arguments(name, &arguments) {
                        Ok(()) => {
                            let target = arguments["name"].as_str().unwrap_or_default();
                            let args = arguments
                                .get("arguments")
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            tools::call(&service, &caller, &origin, target, args).await
                        }
                        Err(error) => Err(tools::Error::invalid(error.message)),
                    }
                } else {
                    tools::call(&service, &caller, &origin, name, arguments).await
                }
            };
            #[cfg(test)]
            state
                .calls
                .lock()
                .expect("MCP audit lock")
                .push((name.to_owned(), outcome.is_ok()));
            match outcome {
                Ok(output) => json!(ice_code_mcp::tool_result(output)),
                Err(error) => {
                    let output = error.json();
                    json!({
                        "content": [{ "type": "text", "text": output.to_string() }],
                        "structuredContent": output,
                        "isError": true,
                    })
                }
            }
        }
        _ => return rpc_error(id, -32601, "Method not found"),
    };
    let response = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    if deferred && can_stream && list_changed {
        let signal = json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"});
        return HttpResponse::Ok()
            .content_type("text/event-stream")
            .body(format!(
                "event: message\ndata: {signal}\n\nevent: message\ndata: {response}\n\n"
            ));
    }
    HttpResponse::Ok().json(response)
}

fn rpc_error(id: Value, code: i64, message: &str) -> HttpResponse {
    HttpResponse::Ok().json(json!({
        "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message },
    }))
}
