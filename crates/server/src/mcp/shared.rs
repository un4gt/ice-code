//! Streamable HTTP endpoint on the desktop/standalone listener.
use actix_web::{HttpMessage, dev::ServiceRequest, http::header, web};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, model::*, service::RequestContext,
    transport::streamable_http_server::session::local::LocalSessionManager,
};
use rmcp_actix_web::transport::{StreamableHttpService, on_request_extensions};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

use super::{Authorized, Caller, tools};
use crate::{ServerState, orchestration::Orchestration};
use ice::orchestration::{InteractionMode, PermissionMode, TurnOptions};
use ice_code_mcp::{DEFINITIONS, Exposure, ice_definition, ice_name, ice_tool, validate_arguments};

#[derive(Clone)]
struct Access {
    service: Arc<Orchestration>,
    auth: Authorized,
    origin: String,
    mode: Exposure,
}

#[derive(Clone)]
struct WorkflowAccess {
    orchestration: Arc<Orchestration>,
    service: Arc<crate::workflows::Workflows>,
    client: crate::auth::Client,
    origin: String,
    mode_limit: Option<(PermissionMode, InteractionMode)>,
}

fn parse_mode_limit(header: Option<&str>) -> Option<(PermissionMode, InteractionMode)> {
    let raw = header?.trim();
    if raw.is_empty() {
        return None;
    }
    let Some((runtime, interaction)) = raw.split_once('/') else {
        return Some((PermissionMode::Supervised, InteractionMode::Plan));
    };
    let mode = serde_json::from_value::<PermissionMode>(Value::String(runtime.trim().to_owned()))
        .unwrap_or(PermissionMode::Supervised);
    let interaction =
        serde_json::from_value::<InteractionMode>(Value::String(interaction.trim().to_owned()))
            .unwrap_or(InteractionMode::Plan);
    Some((mode, interaction))
}

impl WorkflowAccess {
    fn peer_caller(&self) -> Caller {
        let read_only = !self.client.allows("orchestration:operate");
        let approved_mode = if read_only {
            PermissionMode::Supervised
        } else if self.client.allows("environment:maintain")
            && self.client.allows("terminal:operate")
            && self.client.allows("filesystem:write")
        {
            PermissionMode::FullAccess
        } else if self.client.allows("filesystem:write") {
            PermissionMode::AutoAcceptEdits
        } else {
            PermissionMode::Supervised
        };
        let (permissions, interaction_mode) = match self.mode_limit {
            Some((limit_mode, limit_interaction)) => {
                let effective_mode =
                    if tools::runtime_rank(limit_mode) < tools::runtime_rank(approved_mode) {
                        limit_mode
                    } else {
                        approved_mode
                    };
                (effective_mode, limit_interaction)
            }
            None => (approved_mode, InteractionMode::Default),
        };
        Caller {
            thread_id: String::new(),
            run_id: Uuid::nil(),
            options: TurnOptions {
                permissions: Some(permissions),
                interaction_mode,
                ..Default::default()
            },
            client_id: Some(self.client.id.clone()),
            peer_scopes: Some(self.client.scopes.clone()),
            read_only,
        }
    }
}

fn authenticate(req: &ServiceRequest, state: &ServerState) -> actix_web::Result<()> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|s| Uuid::parse_str(s).ok());
    let mcp = state
        .orchestration
        .mcp
        .lock()
        .map_err(|_| actix_web::error::ErrorInternalServerError("MCP unavailable"))?;
    let authorized = token.and_then(|token| {
        let endpoint = &mcp.as_ref()?.endpoint;
        let auth = endpoint.callers.lock().ok()?.get(&token)?.clone();
        Some((auth, format!("http://{}", endpoint.address)))
    });
    let Some((auth, origin)) = authorized else {
        let client = if let Some(token) = token {
            state
                .auth
                .lookup(token)
                .map_err(actix_web::error::ErrorInternalServerError)?
        } else {
            state.auth.session(req.request())?
        };
        if let Some(client) = client.filter(|c| c.allows("orchestration:read")) {
            let mode_limit = parse_mode_limit(
                req.headers()
                    .get("ice-mode-limit")
                    .and_then(|v| v.to_str().ok()),
            );
            let origin = format!("http://{}", state.address);
            req.extensions_mut().insert(WorkflowAccess {
                orchestration: state.orchestration.clone(),
                service: state.orchestration.workflows.clone(),
                client,
                origin,
                mode_limit,
            });
            return Ok(());
        }
        return Err(actix_web::error::ErrorUnauthorized(
            "MCP credential required",
        ));
    };
    let mode = Exposure::from_header(
        req.headers()
            .get("ice-tool-exposure")
            .and_then(|v| v.to_str().ok()),
    );
    req.extensions_mut().insert(Access {
        service: state.orchestration.clone(),
        auth,
        origin,
        mode,
    });
    Ok(())
}

pub(crate) fn configure(config: &mut web::ServiceConfig) {
    // The outer check_origin middleware validates the actual listener authority for LAN as well as loopback.
    let service = StreamableHttpService::builder()
        .service_factory(Arc::new(|| Ok(Handler)))
        .session_manager(Arc::new(LocalSessionManager::default()))
        .stateful_mode(false)
        .allowed_hosts(Vec::new())
        .max_request_body_bytes(2 * 1024 * 1024)
        .json_response(true)
        .on_request_fn(|req, ext| {
            if let Some(access) = req.extensions().get::<Access>() {
                ext.insert(access.clone());
            }
            if let Some(access) = req.extensions().get::<WorkflowAccess>() {
                ext.insert(access.clone());
            }
        })
        .build();
    config.service(
        service
            .scope_with_path("/mcp")
            .wrap(actix_web::middleware::from_fn(authorize)),
    );
}

async fn authorize(
    req: ServiceRequest,
    next: actix_web::middleware::Next<impl actix_web::body::MessageBody>,
) -> actix_web::Result<actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>> {
    let state = req
        .app_data::<web::Data<ServerState>>()
        .ok_or_else(|| actix_web::error::ErrorInternalServerError("Missing environment"))?;
    authenticate(&req, state)?;
    next.call(req).await
}

struct Handler;
fn access(ctx: &RequestContext<RoleServer>) -> Result<Access, ErrorData> {
    on_request_extensions(&ctx.extensions)
        .and_then(|ext| ext.get::<Access>())
        .cloned()
        .ok_or_else(|| ErrorData::invalid_request("MCP credential required", None))
}

impl Access {
    async fn available(&self) -> Vec<&'static Tool> {
        tools::available(&self.service, &self.auth.caller).await
    }
    async fn search(
        &self,
        query: &str,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<Value, ErrorData> {
        if query.trim().is_empty() || query.encode_utf16().count() > 500 {
            return Err(ErrorData::invalid_params(
                "Expected a query of 1–500 characters",
                None,
            ));
        }
        let results = self.mode.search(&self.available().await, query, true);
        if self.mode == Exposure::Deferred && !results.is_empty() {
            {
                let mut discovered =
                    self.auth.discovered.lock().map_err(|_| {
                        ErrorData::internal_error("MCP discovery unavailable", None)
                    })?;
                discovered.extend(
                    results
                        .iter()
                        .filter_map(|v| v["name"].as_str().map(str::to_owned)),
                );
            }
            let _ = ctx.peer.notify_tool_list_changed().await;
        }
        Ok(json!({"tools":results}))
    }
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
        )
        .with_server_info(Implementation::new("ice-code", env!("CARGO_PKG_VERSION")))
        .with_instructions(tools::INSTRUCTIONS)
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if let Some(a) = on_request_extensions(&ctx.extensions)
            .and_then(|e| e.get::<WorkflowAccess>())
            .cloned()
        {
            if a.mode_limit.is_none() {
                return Ok(ListToolsResult::with_all_items(vec![ice_tool(
                    &DEFINITIONS["t3_workflow"],
                )]));
            }
            let caller = a.peer_caller();
            let tools = tools::available(&a.orchestration, &caller).await;
            return Ok(ListToolsResult::with_all_items(
                tools.into_iter().map(ice_tool).collect(),
            ));
        }
        let a = access(&ctx)?;
        let mut tools = a.available().await;
        if a.mode != Exposure::Direct {
            let loaded = a
                .auth
                .discovered
                .lock()
                .map_err(|_| ErrorData::internal_error("MCP discovery unavailable", None))?;
            tools.retain(|tool| a.mode.lists(&ice_name(&tool.name), Some(&loaded)));
            tools.push(&DEFINITIONS["tool_search"]);
            if a.mode == Exposure::Proxy {
                tools.push(&DEFINITIONS["tool_call"]);
            }
        }
        Ok(ListToolsResult::with_all_items(
            tools.into_iter().map(ice_tool).collect(),
        ))
    }
    async fn call_tool(
        &self,
        req: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if let Some(a) = on_request_extensions(&ctx.extensions)
            .and_then(|e| e.get::<WorkflowAccess>())
            .cloned()
        {
            let args = Value::Object(req.arguments.unwrap_or_default());
            if req.name == "t3_workflow" || req.name == "ice_workflow" {
                validate_arguments("t3_workflow", &args)?;
                if !matches!(
                    args["action"].as_str(),
                    Some("list" | "read" | "questions" | "store")
                ) && !(a.client.allows("environment:maintain")
                    && a.client.allows("terminal:operate"))
                {
                    return Ok(CallToolResult::structured_error(ice_code_mcp::Error::denied("Changing workflows requires environment maintenance and terminal permissions").json()).into());
                }
                return Ok(match a.service.call(&args, &a.client.label).await {
                    Ok(value) => CallToolResult::structured(value),
                    Err(e) => CallToolResult::structured_error(ice_code_mcp::Error::from(e).json()),
                }
                .into());
            }
            let caller = a.peer_caller();
            let name = ice_code_mcp::reference_name(&req.name).into_owned();
            if !tools::available(&a.orchestration, &caller)
                .await
                .iter()
                .any(|t| t.name == name)
            {
                return Err(ErrorData::invalid_params(
                    "Unknown or unavailable tool",
                    None,
                ));
            }
            if let Err(error) = validate_arguments(&name, &args) {
                let schema = &ice_definition(&DEFINITIONS[&name])["inputSchema"];
                let message = format!("{}\nExpected inputSchema: {}", error.message, schema);
                return Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into());
            }
            return Ok(
                match tools::call(&a.orchestration, &caller, &a.origin, &name, args).await {
                    Ok(value) => ice_code_mcp::tool_result(value).into(),
                    Err(e) => CallToolResult::structured_error(e.json()).into(),
                },
            );
        }
        let a = access(&ctx)?;
        let mut name = req.name.into_owned();
        let mut args = Value::Object(req.arguments.unwrap_or_default());
        if name == "tool_search" && a.mode != Exposure::Direct {
            validate_arguments(&name, &args)?;
            let query = args["query"]
                .as_str()
                .ok_or_else(|| ErrorData::invalid_params("Missing query", None))?;
            return Ok(CallToolResult::structured(a.search(query, &ctx).await?).into());
        }
        if name == "tool_call" && a.mode == Exposure::Proxy {
            validate_arguments(&name, &args)?;
            name = args["name"]
                .as_str()
                .ok_or_else(|| ErrorData::invalid_params("Missing tool name", None))?
                .into();
            args = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
        }
        let name = ice_code_mcp::reference_name(&name).into_owned();
        if !a.available().await.iter().any(|t| t.name == name) {
            return Err(ErrorData::invalid_params(
                "Unknown or unavailable tool",
                None,
            ));
        }
        if let Err(error) = validate_arguments(&name, &args) {
            let schema = &ice_definition(&DEFINITIONS[&name])["inputSchema"];
            let message = format!("{}\nExpected inputSchema: {}", error.message, schema);
            return Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into());
        }
        match tools::call(&a.service, &a.auth.caller, &a.origin, &name, args).await {
            Ok(value) => Ok(ice_code_mcp::tool_result(value).into()),
            Err(e) => Ok(CallToolResult::structured_error(e.json()).into()),
        }
    }
}
