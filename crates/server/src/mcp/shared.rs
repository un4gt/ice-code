//! Streamable HTTP endpoint on the desktop/standalone listener.
//! advertised.json contains the reference toolkits' advertisedJsonSchema and annotations.
use actix_web::{HttpMessage, dev::ServiceRequest, http::header, web};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, model::*, service::RequestContext,
    transport::streamable_http_server::session::local::LocalSessionManager,
};
use rmcp_actix_web::transport::{StreamableHttpService, on_request_extensions};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};
use uuid::Uuid;

use super::{Authorized, tools};
use crate::{ServerState, orchestration::Orchestration};

static DEFINITIONS: LazyLock<BTreeMap<String, Tool>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("advertised.json")).expect("built-in MCP definitions")
});
#[derive(Clone, Copy, PartialEq)]
enum Exposure {
    Direct,
    Deferred,
    Proxy,
}
#[derive(Clone)]
struct Access {
    service: Arc<Orchestration>,
    auth: Authorized,
    origin: String,
    mode: Exposure,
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
        return Err(actix_web::error::ErrorUnauthorized(
            "MCP credential required",
        ));
    };
    let mode = match req
        .headers()
        .get("t3-tool-exposure")
        .and_then(|v| v.to_str().ok())
    {
        Some("deferred") => Exposure::Deferred,
        Some("deferred-proxy") => Exposure::Proxy,
        _ => Exposure::Direct,
    };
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
        tools::listed(&self.service, &self.auth.caller)
            .await
            .into_iter()
            .filter_map(|tool| {
                let local = tool["name"].as_str()?;
                if let Some(suffix) = local.strip_prefix("ice_") {
                    DEFINITIONS.get(&format!("t3_{suffix}"))
                } else {
                    DEFINITIONS.get(local)
                }
            })
            .collect()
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
        let lower = query.to_ascii_lowercase();
        let mut words = lower
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if self.mode == Exposure::Proxy
            && words
                .iter()
                .any(|s| matches!(*s, "remind" | "reminder" | "reminders"))
        {
            words.push("schedule_task");
        }
        let mut matches = self
            .available()
            .await
            .into_iter()
            .filter_map(|tool| {
                let desc = tool
                    .description
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let score: u32 = words
                    .iter()
                    .map(|w| {
                        if *w == tool.name {
                            100
                        } else if tool.name.contains(w) {
                            3
                        } else if desc.contains(w) {
                            1
                        } else {
                            0
                        }
                    })
                    .sum();
                (score > 0).then_some((score, tool))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        let mut results = Vec::new();
        for (_, tool) in matches.into_iter().take(10) {
            let mut entry = json!({"name":tool.name,"description":tool.description});
            if self.mode == Exposure::Proxy {
                entry["inputSchema"] = json!(tool.input_schema);
                results.push(entry);
                if json!({"tools":results}).to_string().len() > 8000 {
                    if let Some(v) = results.last_mut().and_then(Value::as_object_mut) {
                        v.remove("inputSchema");
                    }
                    if json!({"tools":results}).to_string().len() > 8000 {
                        results.pop();
                        break;
                    }
                }
            } else {
                results.push(entry);
            }
        }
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
        let a = access(&ctx)?;
        let mut tools = a.available().await;
        if a.mode != Exposure::Direct {
            let loaded = a
                .auth
                .discovered
                .lock()
                .map_err(|_| ErrorData::internal_error("MCP discovery unavailable", None))?;
            tools.retain(|t| {
                matches!(
                    t.name.as_ref(),
                    "orchestrator_capabilities" | "delegate_task" | "task_status"
                ) || a.mode == Exposure::Deferred && loaded.contains(t.name.as_ref())
            });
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
        let local = name
            .strip_prefix("t3_")
            .map(|s| format!("ice_{s}"))
            .unwrap_or(name);
        match tools::call(&a.service, &a.auth.caller, &a.origin, &local, args).await {
            Ok(value) => Ok(CallToolResult::structured(value).into()),
            Err(e) => Ok(CallToolResult::structured_error(e.json()).into()),
        }
    }
}

fn validate_arguments(name: &str, args: &Value) -> Result<(), ErrorData> {
    static VALIDATORS: LazyLock<BTreeMap<String, jsonschema::Validator>> = LazyLock::new(|| {
        DEFINITIONS
            .iter()
            .map(|(name, tool)| {
                let mut schema = json!(tool.input_schema);
                schema["additionalProperties"] = Value::Bool(false);
                // T3's advertised schema omits the null branch of optional fields.
                let required = tool.input_schema.get("required").and_then(Value::as_array);
                if let Some(properties) =
                    schema.get_mut("properties").and_then(Value::as_object_mut)
                {
                    for (key, field) in properties {
                        if !required.is_some_and(|keys| keys.iter().any(|value| value == key)) {
                            *field = json!({"anyOf":[field.take(), {"type":"null"}]});
                        }
                    }
                }
                (
                    name.clone(),
                    jsonschema::validator_for(&schema).expect("built-in advertised schema"),
                )
            })
            .collect()
    });
    let validator = VALIDATORS
        .get(name)
        .ok_or_else(|| ErrorData::invalid_params("Unknown tool", None))?;
    validator.validate(args).map_err(|e| {
        ErrorData::invalid_params(
            format!(
                "Invalid arguments at {}: {}",
                e.instance_path, e.schema_path
            ),
            None,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_optional_tool_arguments_follow_the_reference_schema() {
        assert!(validate_arguments("t3_worktree_status", &json!({})).is_ok());
        assert!(validate_arguments("t3_project_list", &json!({"cursor": null})).is_ok());
        assert!(validate_arguments("t3_worktree_status", &json!({"cursor": null})).is_err());
    }
}
