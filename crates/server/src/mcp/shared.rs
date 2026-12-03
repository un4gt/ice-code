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

use super::{Authorized, tools};
use crate::{ServerState, orchestration::Orchestration};
use ice_code_mcp::{DEFINITIONS, Exposure, validate_arguments};

#[derive(Clone)]
struct Access {
    service: Arc<Orchestration>,
    auth: Authorized,
    origin: String,
    mode: Exposure,
}

#[derive(Clone)]
struct WorkflowAccess {
    service: Arc<crate::workflows::Workflows>,
    client: crate::auth::Client,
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
            req.extensions_mut().insert(WorkflowAccess {
                service: state.orchestration.workflows.clone(),
                client,
            });
            return Ok(());
        }
        return Err(actix_web::error::ErrorUnauthorized(
            "MCP credential required",
        ));
    };
    let mode = Exposure::from_header(
        req.headers()
            .get("t3-tool-exposure")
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
        let results = self.mode.search(&self.available().await, query, false);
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
        .with_instructions(tools::INSTRUCTIONS.replace("ice_thread_read", "t3_thread_read"))
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if on_request_extensions(&ctx.extensions)
            .is_some_and(|e| e.get::<WorkflowAccess>().is_some())
        {
            return Ok(ListToolsResult::with_all_items(vec![
                DEFINITIONS["t3_workflow"].clone(),
            ]));
        }
        let a = access(&ctx)?;
        let mut tools = a.available().await;
        if a.mode != Exposure::Direct {
            let loaded = a
                .auth
                .discovered
                .lock()
                .map_err(|_| ErrorData::internal_error("MCP discovery unavailable", None))?;
            tools.retain(|tool| a.mode.lists(&tool.name, Some(&loaded)));
            tools.push(&DEFINITIONS["tool_search"]);
            if a.mode == Exposure::Proxy {
                tools.push(&DEFINITIONS["tool_call"]);
            }
        }
        Ok(ListToolsResult::with_all_items(
            tools.into_iter().cloned().collect(),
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
            if req.name != "t3_workflow" {
                return Err(ErrorData::invalid_params("Unknown tool", None));
            }
            let args = Value::Object(req.arguments.unwrap_or_default());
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
        if !a.available().await.iter().any(|t| t.name == name) {
            return Err(ErrorData::invalid_params(
                "Unknown or unavailable tool",
                None,
            ));
        }
        let schema = &DEFINITIONS[&name].input_schema;
        if let Err(error) = validate_arguments(&name, &args) {
            let message = format!("{}\nExpected inputSchema: {}", error.message, json!(schema));
            return Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into());
        }
        match tools::call(&a.service, &a.auth.caller, &a.origin, &name, args).await {
            Ok(value) => Ok(ice_code_mcp::tool_result(value).into()),
            Err(e) => Ok(CallToolResult::structured_error(e.json()).into()),
        }
    }
}
