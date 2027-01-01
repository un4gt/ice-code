//! Machine-readable OpenAPI 3.1 + WebSocket RPC contract for `ice-code-server`.
use std::{fs, io, path::Path};

use serde_json::{Map, Value, json};

use crate::{auth::SCOPES, launch::DEFAULT_PORT};

/// Build the OpenAPI 3.1 document describing all HTTP routes and WebSocket RPC
/// operations implemented by `ice-code-server`.
pub fn openapi() -> Value {
    let scopes: Vec<&str> = SCOPES.iter().map(|(scope, _)| *scope).collect();
    let mut doc = Map::new();
    doc.insert("openapi".into(), json!("3.1.0"));
    doc.insert(
        "info".into(),
        json!({
            "title": "ICE Code Server API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "HTTP and WebSocket API implemented by ice-code-server. No account or cloud relay service is included; authentication uses local one-time pairing tokens exchanged for HttpOnly session cookies (or Bearer tokens for MCP/attachments)."
        }),
    );
    doc.insert(
        "servers".into(),
        json!([
            {
                "url": format!("http://127.0.0.1:{DEFAULT_PORT}"),
                "description": "Default local loopback listener"
            },
            {
                "url": "http://{host}:{port}",
                "description": "Local or LAN listener",
                "variables": {
                    "host": { "default": "127.0.0.1" },
                    "port": { "default": DEFAULT_PORT.to_string() }
                }
            }
        ]),
    );
    doc.insert(
        "tags".into(),
        json!([
            { "name": "Health", "description": "Liveness and environment discovery" },
            { "name": "Auth", "description": "Pairing tokens, browser session cookies, and authorized client management" },
            { "name": "Orchestration", "description": "Workspace shell, thread projections, attachments, and visualizations" },
            { "name": "Realtime", "description": "WebSocket JSON-RPC and live state subscriptions" },
            { "name": "MCP", "description": "Streamable HTTP Model Context Protocol endpoint" },
            { "name": "Workflows", "description": "Webhook triggers for local workflows" },
            { "name": "Observability", "description": "Client telemetry compatibility endpoints" }
        ]),
    );
    doc.insert("paths".into(), paths());
    doc.insert(
        "components".into(),
        json!({
            "securitySchemes": {
                "sessionCookie": {
                    "type": "apiKey",
                    "in": "cookie",
                    "name": format!("ice_session_{DEFAULT_PORT}"),
                    "description": "HttpOnly SameSite=Strict browser session cookie named `ice_session_<port>` (exact name is returned by GET /api/auth/session in `auth.sessionCookieName`)."
                },
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "bearerFormat": "UUID",
                    "description": "Redeemed client session token or internal MCP caller token."
                }
            },
            "parameters": {
                "orchestrationProtocol": {
                    "name": "x-t3-orchestration-protocol",
                    "in": "header",
                    "required": true,
                    "schema": { "type": "string", "const": "2" },
                    "description": "Required orchestration protocol version header for HTTP snapshot endpoints."
                }
            },
            "schemas": schemas(&scopes)
        }),
    );
    doc.insert("x-ice-websocket-rpc".into(), websocket_rpc(&scopes));
    doc.insert(
        "x-ice-compatibility-notes".into(),
        json!({
            "noAccounts": "ICE Code does not include user accounts, sign-in flows, or a cloud relay.",
            "originCheck": "All HTTP and WebSocket requests must use an allowed Host matching the bound listener (or localhost/127.0.0.1/::1 on loopback) and a matching same-origin Origin header when present.",
            "pairingLinkFormat": "http://<host>:<port>/pair#token=<uuid>",
            "unsupportedOrStubbed": [
                "Worktree thread launch (workspaceStrategy.type != 'root') returns an unsupported error",
                "server.discoverSourceControl returns empty versionControlSystems and sourceControlProviders",
                "subscribeDeviceState returns a disabled stub",
                "subscribeProjectClones returns an empty array"
            ]
        }),
    );
    Value::Object(doc)
}

/// Write pretty-printed OpenAPI JSON to `path` (or stdout when `path` is `"-"`).
pub fn write_openapi(path: &Path) -> io::Result<()> {
    let mut rendered = serde_json::to_string_pretty(&openapi()).map_err(io::Error::other)?;
    rendered.push('\n');
    if path == Path::new("-") {
        use io::Write;
        io::stdout().write_all(rendered.as_bytes())?;
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, rendered)
}

fn json_body(schema_ref: &str) -> Value {
    json!({
        "required": true,
        "content": {
            "application/json": {
                "schema": { "$ref": schema_ref }
            }
        }
    })
}

fn response_ref(description: &str, schema_ref: &str) -> Value {
    json!({
        "description": description,
        "content": {
            "application/json": {
                "schema": { "$ref": schema_ref }
            }
        }
    })
}

fn paths() -> Value {
    let mut map = Map::new();
    map.insert(
        "/health".into(),
        json!({
            "get": {
                "tags": ["Health"],
                "operationId": "getHealth",
                "summary": "Check server health",
                "responses": {
                    "200": response_ref("Service is healthy", "#/components/schemas/HealthResponse"),
                    "403": { "description": "Forbidden origin or host" }
                }
            }
        }),
    );
    map.insert(
        "/.well-known/t3/environment".into(),
        json!({
            "get": {
                "tags": ["Health"],
                "operationId": "getEnvironmentDescriptor",
                "summary": "Get environment identity and capabilities",
                "responses": {
                    "200": response_ref("Environment descriptor (Cache-Control: no-store)", "#/components/schemas/EnvironmentDescriptor")
                }
            }
        }),
    );
    map.insert(
        "/api/auth/session".into(),
        json!({
            "get": {
                "tags": ["Auth"],
                "operationId": "getAuthSession",
                "summary": "Inspect current browser authentication state and auth policy",
                "responses": {
                    "200": response_ref("Session state with auth descriptor", "#/components/schemas/AuthSessionResponse")
                }
            }
        }),
    );
    map.insert(
        "/api/auth/browser-session".into(),
        json!({
            "post": {
                "tags": ["Auth"],
                "operationId": "createBrowserSession",
                "summary": "Redeem a one-time pairing token for a browser session cookie",
                "requestBody": json_body("#/components/schemas/BrowserSessionRequest"),
                "responses": {
                    "200": {
                        "description": "Browser session created and HttpOnly session cookie set",
                        "headers": {
                            "Set-Cookie": {
                                "description": "HttpOnly SameSite=Strict session cookie (`ice_session_<port>`)",
                                "schema": { "type": "string" }
                            }
                        },
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/AuthenticatedSession" }
                            }
                        }
                    },
                    "401": response_ref("Invalid, expired, or already-used pairing credential", "#/components/schemas/AuthError")
                }
            }
        }),
    );
    map.insert(
        "/api/auth/environments".into(),
        json!({"get":{
            "tags":["Auth"], "operationId":"listSessionEnvironments",
            "summary":"List only the environments granted to this browser session",
            "security":[{"sessionCookie":[]}],
            "responses":{
                "200":{"description":"Authorized environments and the selected environment","content":{"application/json":{"schema":{
                    "type":"object","required":["activeEnvironmentId","environments"],
                    "properties":{
                        "activeEnvironmentId":{"type":"string","format":"uuid"},
                        "environments":{"type":"array","items":{"type":"object","required":["id","label","online"],"properties":{
                            "id":{"type":"string","format":"uuid"},"label":{"type":"string"},"online":{"type":"boolean"}
                        }}}
                    }
                }}}},
                "401":{"description":"Pairing required"}
            }
        }}),
    );
    map.insert(
        "/api/auth/environments/{id}/usage".into(),
        json!({"post":{
            "tags":["Auth"],"operationId":"getSessionEnvironmentUsage",
            "summary":"Read a granted environment's usage without switching the session",
            "description":"Requires diagnostics:read. The request and result match server.getUsageSummary.",
            "security":[{"sessionCookie":[]}],
            "parameters":[{"in":"path","name":"id","required":true,"schema":{"type":"string","format":"uuid"}}],
            "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["sinceDay","untilDay","timeZone"]}}}},
            "responses":{
                "200":{"description":"UsageSummary","content":{"application/json":{"schema":{"type":"object"}}}},
                "400":{"description":"Invalid usage query"},
                "401":{"description":"Pairing required"},
                "403":{"description":"Missing diagnostics:read or environment outside the link's scope"},
                "503":{"description":"Environment offline or permissions unavailable"}
            }
        }}),
    );
    map.insert(
        "/api/auth/environment".into(),
        json!({"post":{
            "tags":["Auth"], "operationId":"selectSessionEnvironment",
            "summary":"Select an authorized environment for this session and reconnect its clients",
            "security":[{"sessionCookie":[]}],
            "requestBody":{"required":true,"content":{"application/json":{"schema":{
                "type":"object","additionalProperties":false,"required":["environmentId"],
                "properties":{"environmentId":{"type":"string","format":"uuid"}}
            }}}},
            "responses":{
                "200":{"description":"Selected environment","content":{"application/json":{"schema":{
                    "type":"object","required":["activeEnvironmentId"],"properties":{"activeEnvironmentId":{"type":"string","format":"uuid"}}
                }}}},
                "401":{"description":"Pairing required"},
                "403":{"description":"Environment is outside the link's scope"},
                "503":{"description":"Selected environment is offline or could not grant the requested permissions"}
            }
        }}),
    );
    map.insert(
        "/api/auth/logout".into(),
        json!({
            "post": {
                "tags": ["Auth"],
                "operationId": "logoutSession",
                "summary": "Revoke the active session and clear the session cookie",
                "security": [{ "sessionCookie": [] }, { "bearerAuth": [] }],
                "responses": {
                    "200": response_ref("Session revoked", "#/components/schemas/RevokedResponse"),
                    "401": response_ref("Not authenticated", "#/components/schemas/AuthError")
                }
            }
        }),
    );
    map.insert(
        "/api/auth/pairing-token".into(),
        json!({
            "post": {
                "tags": ["Auth"],
                "operationId": "createPairingToken",
                "summary": "Issue a one-time pairing token",
                "description": "Requires access:write. Permissions and environments must be subsets of the caller's grants. Omitting environmentIds shares only the selected environment.",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["access:write"],
                "requestBody": json_body("#/components/schemas/CreatePairingTokenRequest"),
                "responses": {
                    "200": response_ref("One-time pairing token issued (15 minute TTL)", "#/components/schemas/CreatePairingTokenResponse"),
                    "400": { "description": "Invalid permissions or label exceeding 160 characters" },
                    "401": { "description": "Session credential required" },
                    "403": { "description": "Missing access:write or requested scope" }
                }
            }
        }),
    );
    map.insert(
        "/api/auth/pairing-links/revoke".into(),
        json!({
            "post": {
                "tags": ["Auth"],
                "operationId": "revokePairingLink",
                "summary": "Revoke a pending pairing link",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["access:write"],
                "requestBody": json_body("#/components/schemas/RevokePairingLinkRequest"),
                "responses": {
                    "200": response_ref("Revocation result", "#/components/schemas/RevokedResponse"),
                    "401": { "description": "Session credential required" },
                    "403": { "description": "Permission required: access:write" }
                }
            }
        }),
    );
    map.insert(
        "/api/auth/clients/revoke".into(),
        json!({
            "post": {
                "tags": ["Auth"],
                "operationId": "revokeClientSession",
                "summary": "Revoke another authorized client session",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["access:write"],
                "requestBody": json_body("#/components/schemas/RevokeClientRequest"),
                "responses": {
                    "200": response_ref("Revocation result", "#/components/schemas/RevokedResponse"),
                    "401": { "description": "Session credential required" },
                    "403": { "description": "Missing access:write or attempted to revoke current session" }
                }
            }
        }),
    );
    map.insert(
        "/api/auth/clients/revoke-others".into(),
        json!({
            "post": {
                "tags": ["Auth"],
                "operationId": "revokeOtherClientSessions",
                "summary": "Revoke all authorized client sessions except the current caller",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["access:write"],
                "responses": {
                    "200": response_ref("Number of revoked client sessions", "#/components/schemas/RevokeOthersResponse"),
                    "401": { "description": "Session credential required" },
                    "403": { "description": "Permission required: access:write" }
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/shell".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "getOrchestrationShell",
                "summary": "Get workspace projects and thread shell summaries",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read"],
                "parameters": [{ "$ref": "#/components/parameters/orchestrationProtocol" }],
                "responses": {
                    "200": response_ref("Workspace shell snapshot", "#/components/schemas/ShellSnapshot"),
                    "400": { "description": "Missing or unsupported x-t3-orchestration-protocol header" },
                    "401": response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403": { "description": "Missing orchestration:read permission" }
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/threads/{thread_id}".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "getThreadSnapshot",
                "summary": "Get full thread projection snapshot",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read"],
                "parameters": [
                    { "$ref": "#/components/parameters/orchestrationProtocol" },
                    { "name": "thread_id", "in": "path", "required": true, "schema": { "type": "string" } }
                ],
                "responses": {
                    "200": response_ref("Thread projection snapshot", "#/components/schemas/ThreadSnapshot"),
                    "400": { "description": "Missing or unsupported protocol header" },
                    "401": response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403": { "description": "Missing orchestration:read permission" },
                    "404": { "description": "Thread not found" }
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/session-migrations".into(),
        json!({
            "post": {
                "tags": ["Orchestration"],
                "operationId": "acceptSessionMigration",
                "summary": "Create or reopen an independent conversation from another environment",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read","orchestration:operate"],
                "parameters":[{"$ref":"#/components/parameters/orchestrationProtocol"}],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{
                    "type":"object","required":["projectId","migration"],
                    "properties":{
                        "projectId":{"type":"string"},
                        "migration":{"$ref":"#/components/schemas/SessionMigration"},
                        "expectedTarget":{"$ref":"#/components/schemas/MigrationTarget"}
                    }
                }}}},
                "responses":{
                    "200":response_ref("Created or already imported","#/components/schemas/ImportedSession"),
                    "400":{"description":"Invalid payload or protocol header"},
                    "401":response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403":{"description":"Both read and operate permissions are required"},
                    "413":{"description":"Request body exceeds the migration limit"},
                    "422":{"description":"Invalid history or destination, or the target provider is unavailable"},
                    "503":{"description":"The destination is still checking its provider. Retry shortly."}
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/threads/{thread_id}/export.md".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "exportThreadMarkdown",
                "summary": "Download visible messages from finished turns on the current branch",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read"],
                "parameters": [
                    { "$ref": "#/components/parameters/orchestrationProtocol" },
                    { "name": "thread_id", "in": "path", "required": true, "schema": { "type": "string" } }
                ],
                "responses": {
                    "200": { "description": "UTF-8 Markdown without attachment contents", "content": { "text/markdown": { "schema": { "type": "string" } } } },
                    "400": { "description": "Missing or unsupported protocol header" },
                    "401": response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403": { "description": "Missing orchestration:read permission" },
                    "404": { "description": "Thread not found" },
                    "409": { "description": "No saved messages from finished turns" },
                    "422": { "description": "Provider does not support export" }
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/threads/{thread_id}/bounded".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "getBoundedThreadSnapshot",
                "summary": "Get bounded thread projection snapshot with history cursor metadata",
                "description": "Recent timeline window. Fetch older items with historyCursor. A turn item marked iceTruncated is a preview. Fetch its full body with orchestration.getTurnItem.",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read"],
                "parameters": [
                    { "$ref": "#/components/parameters/orchestrationProtocol" },
                    { "name": "thread_id", "in": "path", "required": true, "schema": { "type": "string" } },
                    { "name": "compactTurnItems", "in": "query", "schema": { "type": "string", "enum": ["1"] }, "description": "Omit duplicate local items from turnItems. Prepend visibleTurnItems[].item when turnItemsOmitLocalVisible is true." }
                ],
                "responses": {
                    "200": response_ref("Bounded thread projection snapshot", "#/components/schemas/BoundedThreadSnapshot"),
                    "400": { "description": "Missing or unsupported protocol header" },
                    "401": response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403": { "description": "Missing orchestration:read permission" },
                    "404": { "description": "Thread not found" }
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/threads/{thread_id}/history".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "getThreadHistory",
                "summary": "Read the preceding timeline page in chronological order",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read"],
                "parameters": [
                    { "$ref": "#/components/parameters/orchestrationProtocol" },
                    { "name": "thread_id", "in": "path", "required": true, "schema": { "type": "string" } },
                    { "name": "cursor", "in": "query", "required": true, "schema": { "type": "string" } }
                ],
                "responses": {
                    "200": response_ref("Previous timeline page", "#/components/schemas/ThreadHistoryPage"),
                    "400": { "description": "Missing cursor or unsupported protocol header" },
                    "401": response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403": { "description": "Missing orchestration:read permission" },
                    "404": { "description": "Thread not found" },
                    "409": response_ref("Stale or invalid cursor. Fetch a new bounded snapshot for this thread only.", "#/components/schemas/InvalidHistoryCursor")
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/attachments".into(),
        json!({
            "post": {
                "tags": ["Orchestration"],
                "operationId": "uploadAttachment",
                "summary": "Upload raw binary attachment bytes for a subsequent message dispatch",
                "security": [{ "sessionCookie": [] }, { "bearerAuth": [] }],
                "x-ice-required-scopes": ["orchestration:operate"],
                "parameters": [
                    { "name": "name", "in": "query", "required": true, "schema": { "type": "string" } },
                    { "name": "mimeType", "in": "query", "required": true, "schema": { "type": "string" } },
                    { "name": "sizeBytes", "in": "query", "required": true, "schema": { "type": "integer", "minimum": 1, "maximum": crate::local::MAX_ATTACHMENT_BYTES } },
                    { "name": "type", "in": "query", "required": true, "schema": { "type": "string", "enum": ["image", "file"] } }
                ],
                "requestBody": {
                    "required": true,
                    "content": {
                        "application/octet-stream": {
                            "schema": { "type": "string", "format": "binary" }
                        }
                    }
                },
                "responses": {
                    "200": response_ref("Uploaded attachment reference", "#/components/schemas/AttachmentReference"),
                    "400": { "description": "Invalid attachment metadata, body length mismatch, or invalid image" },
                    "401": { "description": "Authentication required" },
                    "403": { "description": "Missing orchestration:operate permission" },
                    "413": { "description": "Attachment exceeds maximum allowed size" }
                }
            }
        }),
    );
    map.insert(
        "/api/assets/{token}/{name}".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "getSignedAsset",
                "summary": "Download or preview a short-lived signed attachment, favicon, or workspace media asset",
                "parameters": [
                    { "name": "token", "in": "path", "required": true, "schema": { "type": "string" } },
                    { "name": "name", "in": "path", "required": true, "schema": { "type": "string" } }
                ],
                "responses": {
                    "200": {
                        "description": "Raw asset bytes with Content-Type, Content-Disposition, and X-Content-Type-Options: nosniff",
                        "content": {
                            "application/octet-stream": {
                                "schema": { "type": "string", "format": "binary" }
                            }
                        }
                    },
                    "404": { "description": "Asset token expired, unknown, or file missing" }
                }
            }
        }),
    );
    map.insert(
        "/api/orchestration/threads/{thread}/visualizations/{reply}".into(),
        json!({
            "get": {
                "tags": ["Orchestration"],
                "operationId": "getVisualizationDocument",
                "summary": "Read a sandboxed HTML visualization referenced by an assistant reply",
                "security": [{ "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read", "filesystem:read"],
                "parameters": [
                    { "name": "thread", "in": "path", "required": true, "schema": { "type": "string" } },
                    { "name": "reply", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                    { "name": "path", "in": "query", "required": true, "schema": { "type": "string" } }
                ],
                "responses": {
                    "200": {
                        "description": "JSON-encoded CSP-wrapped HTML string for sandboxed iframe srcdoc",
                        "content": {
                            "application/json": {
                                "schema": { "type": "string" }
                            }
                        }
                    },
                    "401": response_ref("Missing session credential", "#/components/schemas/AuthError"),
                    "403": { "description": "Missing orchestration:read or filesystem:read permission" },
                    "404": { "description": "Reply or visualization file not found" }
                }
            }
        }),
    );
    map.insert(
        "/api/observability/v1/traces".into(),
        json!({
            "post": {
                "tags": ["Observability"],
                "operationId": "postTraces",
                "summary": "No-op local trace sink",
                "responses": {
                    "204": { "description": "Accepted and discarded" }
                }
            }
        }),
    );
    map.insert(
        "/api/workflow-hooks/{token}".into(),
        json!({
            "post": {
                "tags": ["Workflows"],
                "operationId": "triggerWorkflowHook",
                "summary": "Deliver a webhook event to a registered local workflow hook",
                "parameters": [
                    { "name": "token", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }
                ],
                "requestBody": {
                    "required": false,
                    "content": {
                        "application/json": { "schema": {} },
                        "text/plain": { "schema": { "type": "string" } }
                    }
                },
                "responses": {
                    "202": response_ref("Workflow run accepted", "#/components/schemas/WorkflowHookAccepted"),
                    "400": response_ref("Invalid request", "#/components/schemas/SimpleError"),
                    "404": response_ref("Hook token not found", "#/components/schemas/SimpleError"),
                    "429": response_ref("Rate limited (Retry-After: 60)", "#/components/schemas/SimpleError")
                }
            }
        }),
    );
    map.insert(
        "/mcp".into(),
        json!({
            "post": {
                "tags": ["MCP"],
                "operationId": "postMcp",
                "summary": "Streamable HTTP MCP endpoint (JSON-RPC 2.0)",
                "description": "Requires a Bearer token (internal MCP caller token or redeemed client token) or browser session cookie with `orchestration:read`.",
                "security": [{ "bearerAuth": [] }, { "sessionCookie": [] }],
                "x-ice-required-scopes": ["orchestration:read"],
                "parameters": [
                    {
                        "name": "ice-mode-limit",
                        "in": "header",
                        "required": false,
                        "schema": { "type": "string" },
                        "description": "Optional `<permissionMode>/<interactionMode>` ceiling for peer MCP callers."
                    },
                    {
                        "name": "ice-tool-exposure",
                        "in": "header",
                        "required": false,
                        "schema": { "type": "string" },
                        "description": "Optional tool exposure profile for internal callers."
                    }
                ],
                "requestBody": json_body("#/components/schemas/JsonRpcMessage"),
                "responses": {
                    "200": response_ref("MCP JSON-RPC response", "#/components/schemas/JsonRpcMessage"),
                    "401": { "description": "MCP credential required" }
                }
            }
        }),
    );
    map.insert(
        "/ws".into(),
        json!({
            "get": {
                "tags": ["Realtime"],
                "operationId": "connectWebSocket",
                "summary": "Upgrade to the bidirectional JSON-RPC and subscription WebSocket",
                "description": "Requires a valid browser session cookie. See top-level `x-ice-websocket-rpc` for all supported frame types, request tags, payloads, and subscriptions.",
                "security": [{ "sessionCookie": [] }],
                "responses": {
                    "101": { "description": "Switching Protocols (WebSocket)" },
                    "401": response_ref("Missing or invalid session cookie", "#/components/schemas/AuthError"),
                    "403": { "description": "Forbidden origin or host" }
                }
            }
        }),
    );
    Value::Object(map)
}

fn schemas(scopes: &[&str]) -> Value {
    let mut map = Map::new();
    map.insert(
        "AuthScope".into(),
        json!({ "type": "string", "enum": scopes }),
    );
    map.insert(
        "HealthResponse".into(),
        json!({
            "type": "object",
            "required": ["status"],
            "properties": { "status": { "type": "string", "const": "ok" } }
        }),
    );
    map.insert(
        "SimpleError".into(),
        json!({
            "type": "object",
            "required": ["error"],
            "properties": { "error": { "type": "string" } }
        }),
    );
    map.insert(
        "AuthError".into(),
        json!({
            "type": "object",
            "required": ["_tag", "code", "reason", "traceId"],
            "properties": {
                "_tag": { "type": "string", "const": "EnvironmentAuthInvalidError" },
                "code": { "type": "string", "const": "auth_invalid" },
                "reason": { "type": "string", "enum": ["missing_credential", "invalid_credential"] },
                "traceId": { "type": "string", "format": "uuid" }
            }
        }),
    );
    map.insert("ImportedSession".into(),json!({
        "type":"object","required":["threadId","alreadyImported","omitted"],
        "properties":{"threadId":{"type":"string"},"alreadyImported":{"type":"boolean"},"omitted":{"type":"integer","minimum":0}}
    }));
    let model = json!({
        "type":"object","required":["instanceId","model"],"properties":{
            "instanceId":{"type":"string"},"model":{"type":"string"}
        }
    });
    let driver = json!({"enum":["codex","claude","pi","opencode","antigravity"]});
    map.insert(
        "MigrationProbe".into(),
        json!({
            "type":"object","additionalProperties":false,
            "required":["environmentId","threadId","lastRunId","model","driver"],
            "properties":{
                "environmentId":{"type":"string","format":"uuid"},"threadId":{"type":"string"},
                "lastRunId":{"type":"string","format":"uuid"},"model":model,"driver":driver
            }
        }),
    );
    map.insert("MigrationTarget".into(), json!({
        "type":"object","additionalProperties":false,
        "description":"Echo the preview target unchanged on acceptance to prevent silent changes.",
        "required":["environmentId","projectId","projectRoot","model","driver"],
        "properties":{
            "environmentId":{"type":"string","format":"uuid"},"projectId":{"type":"string"},
            "projectRoot":{"type":"string"},"model":model,"driver":driver
        }
    }));
    map.insert("MigrationPreview".into(), json!({
        "type":"object","required":["target","existing"],
        "properties":{
            "target":{"$ref":"#/components/schemas/MigrationTarget"},
            "existing":{"oneOf":[{"$ref":"#/components/schemas/ImportedSession"},{"type":"null"}]}
        }
    }));
    map.insert("SessionMigration".into(),json!({
        "type":"object","additionalProperties":false,
        "description":"Visible text and optional sidebar organization, at most 4 MiB. Pass the object from agentSessions.prepareMigration unchanged.",
        "required":["environmentId","threadId","lastRunId","title","model","driver","messages"],
        "properties":{
            "environmentId":{"type":"string","format":"uuid"},"threadId":{"type":"string"},
            "lastRunId":{"type":"string","format":"uuid"},"title":{"type":"string"},
            "model":model,"driver":driver,
            "metadata":{"type":"object","additionalProperties":false,"properties":{
                "pinnedAt":{"type":"string","format":"date-time"},
                "pinOrderKey":{"type":"string"},"activeOrderKey":{"type":"string"},
                "settledAt":{"type":"string","format":"date-time"},
                "activatedAt":{"type":"string","format":"date-time"}
            }},
            "messages":{"type":"array","minItems":1,"maxItems":2000,"items":{
                "type":"object","required":["role","text","createdAt"],"properties":{
                    "role":{"enum":["user","assistant"]},"text":{"type":"string","maxLength":200000},
                    "createdAt":{"type":"string","format":"date-time"},"freshContext":{"type":"boolean"}
                }
            }}
        }
    }));
    map.insert(
        "EnvironmentDescriptor".into(),
        json!({
            "type": "object",
            "required": ["environmentId", "label", "platform", "serverVersion", "orchestrationProtocolVersion", "capabilities"],
            "properties": {
                "environmentId": { "type": "string", "format": "uuid" },
                "label": { "type": "string" },
                "platform": {
                    "type": "object",
                    "required": ["os", "arch", "machine"],
                    "properties": {
                        "os": { "type": "string", "enum": ["windows", "linux", "darwin", "unknown"] },
                        "arch": { "type": "string", "enum": ["x64", "arm64", "other"] },
                        "machine": { "type": "string", "const": "desktop" }
                    }
                },
                "serverVersion": { "type": "string" },
                "orchestrationProtocolVersion": { "type": "integer", "const": 2 },
                "capabilities": {
                    "type": "object",
                    "properties": {
                        "repositoryIdentity": { "type": "boolean" },
                        "connectionProbe": { "type": "boolean" },
                        "fileAttachments": {
                            "type": "object",
                            "required": ["maxUploadBytes"],
                            "properties": {
                                "maxUploadBytes": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "description": "Maximum size in bytes of one ordinary file. Uploads require orchestration:operate."
                                }
                            }
                        },
                        "freshContext": { "type": "boolean" },
                        "threadFork": { "type": "boolean" },
                        "editFromHere": { "type": "boolean" },
                        "conversationRollback": { "type": "boolean" },
                        "threadExport": { "type": "boolean" },
                        "agentSessions": { "type": "boolean" },
                        "agentSessionMigrationPreflight": { "type": "boolean" },
                        "worktreeLaunch": { "type": "boolean" },
                        "sideChats": { "type": "boolean" },
                        "providerWorkspaceSnapshotsOnDemand": { "type": "boolean" },
                        "environmentThemes": { "type": "boolean" },
                        "projectProviderMutation": { "type": "boolean" }
                    }
                }
            }
        }),
    );
    map.insert(
        "AuthDescriptor".into(),
        json!({
            "type": "object",
            "required": ["policy", "bootstrapMethods", "sessionMethods", "sessionCookieName", "serverUpdateScope"],
            "properties": {
                "policy": { "type": "string", "enum": ["loopback-browser", "remote-reachable"] },
                "bootstrapMethods": { "type": "array", "items": { "type": "string", "const": "one-time-token" } },
                "sessionMethods": { "type": "array", "items": { "type": "string", "const": "browser-session-cookie" } },
                "sessionCookieName": { "type": "string", "examples": [format!("ice_session_{DEFAULT_PORT}")] },
                "serverUpdateScope": { "type": "string", "const": "environment:maintain" }
            }
        }),
    );
    map.insert(
        "AuthenticatedSession".into(),
        json!({
            "type": "object",
            "required": ["authenticated", "permissions", "scopes", "sessionMethod", "sessionId", "expiresAt"],
            "properties": {
                "authenticated": { "type": "boolean", "const": true },
                "permissions": { "type": "array", "items": { "$ref": "#/components/schemas/AuthScope" } },
                "scopes": { "type": "array", "items": { "$ref": "#/components/schemas/AuthScope" } },
                "sessionMethod": { "type": "string", "const": "browser-session-cookie" },
                "sessionId": { "type": "string", "format": "uuid" },
                "expiresAt": { "type": "string", "format": "date-time" }
            }
        }),
    );
    map.insert(
        "AuthSessionResponse".into(),
        json!({
            "type": "object",
            "required": ["authenticated", "auth"],
            "properties": {
                "authenticated": { "type": "boolean" },
                "auth": { "$ref": "#/components/schemas/AuthDescriptor" },
                "permissions": { "type": "array", "items": { "$ref": "#/components/schemas/AuthScope" } },
                "scopes": { "type": "array", "items": { "$ref": "#/components/schemas/AuthScope" } },
                "sessionMethod": { "type": "string", "const": "browser-session-cookie" },
                "sessionId": { "type": "string", "format": "uuid" },
                "expiresAt": { "type": "string", "format": "date-time" }
            }
        }),
    );
    map.insert(
        "BrowserSessionRequest".into(),
        json!({
            "type": "object",
            "required": ["credential"],
            "properties": {
                "credential": { "type": "string", "format": "uuid" },
                "deviceName": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Optional client-reported device name for the authorized clients list. Used only when the link has no label. It is not a verified identity."
                }
            }
        }),
    );
    map.insert(
        "CreatePairingTokenRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "label": { "type": "string", "maxLength": 160, "default": "" },
                "environmentIds": { "type":"array", "minItems":1, "uniqueItems":true, "items":{"type":"string","format":"uuid"} },
                "sessionDays": {
                    "type": "integer",
                    "enum": ice::sharing::SessionLifetime::ALL.map(ice::sharing::SessionLifetime::days),
                    "default": ice::sharing::SessionLifetime::default().days(),
                    "description": "Fixed device access period starting at redemption. The single-use pairing link expires after 15 minutes."
                },
                "scopes": {
                    "type": "array",
                    "minItems": 1,
                    "uniqueItems": true,
                    "items": { "$ref": "#/components/schemas/AuthScope" },
                    "description": "Defaults to all standard scopes (all AuthScope values except `relay:configure`)."
                }
            }
        }),
    );
    map.insert(
        "CreatePairingTokenResponse".into(),
        json!({
            "type": "object",
            "required": ["id", "credential", "expiresAt"],
            "properties": {
                "id": { "type": "string", "format": "uuid" },
                "credential": { "type": "string", "format": "uuid" },
                "expiresAt": { "type": "string", "format": "date-time" },
                "label": { "type": "string" }
            }
        }),
    );
    map.insert(
        "RevokePairingLinkRequest".into(),
        json!({
            "type": "object",
            "required": ["id"],
            "properties": { "id": { "type": "string", "format": "uuid" } }
        }),
    );
    map.insert(
        "RevokeClientRequest".into(),
        json!({
            "type": "object",
            "required": ["sessionId"],
            "properties": { "sessionId": { "type": "string", "format": "uuid" } }
        }),
    );
    map.insert(
        "RevokedResponse".into(),
        json!({
            "type": "object",
            "required": ["revoked"],
            "properties": { "revoked": { "type": "boolean" } }
        }),
    );
    map.insert(
        "RevokeOthersResponse".into(),
        json!({
            "type": "object",
            "required": ["revokedCount"],
            "properties": { "revokedCount": { "type": "integer", "minimum": 0 } }
        }),
    );
    map.insert(
        "AttachmentReference".into(),
        json!({
            "type": "object",
            "required": ["id", "type", "name", "mimeType", "sizeBytes"],
            "properties": {
                "id": { "type": "string", "format": "uuid" },
                "type": { "type": "string", "enum": ["image", "file"] },
                "name": { "type": "string" },
                "mimeType": { "type": "string" },
                "sizeBytes": { "type": "integer", "minimum": 1 }
            }
        }),
    );
    map.insert(
        "ProjectSummary".into(),
        json!({
            "type": "object",
            "required": ["id", "title", "workspaceRoot", "scripts", "trackedFolders"],
            "properties": {
                "id": { "type": "string" },
                "title": { "type": "string" },
                "workspaceRoot": { "type": "string" },
                "defaultModelSelection": { "type": ["object", "null"] },
                "scripts": { "type": "array", "items": { "type": "object" } },
                "trackedFolders": { "type": "array", "items": { "type": "object" } },
                "pinned": { "type": "boolean" },
                "archivedAt": { "type": ["string", "null"], "format": "date-time" },
                "createdAt": { "type": "string", "format": "date-time" },
                "updatedAt": { "type": "string", "format": "date-time" }
            }
        }),
    );
    map.insert(
        "ProviderFailure".into(),
        json!({
            "type": "object",
            "description": "Safe provider diagnostics. Fall back to error or lastError for unknown codes or stages.",
            "required": ["code", "stage"],
            "properties": {
                "code": { "type": "string", "enum": [
                    "model_options_unavailable", "model_not_offered", "reasoning_options_unavailable",
                    "reasoning_not_offered", "setting_not_applied", "auth_required", "session_not_found",
                    "request_timeout", "agent_disconnected", "agent_error"
                ] },
                "stage": { "type": "string", "enum": ["connect", "new", "resume", "configure", "prompt"] },
                "rpcCode": { "type": "integer" }
            }
        }),
    );
    map.insert(
        "ThreadShell".into(),
        json!({
            "type": "object",
            "required": ["id", "projectId", "title", "providerInstanceId", "modelSelection", "runtimeMode", "interactionMode", "status", "itemCount", "visibleItemCount", "createdAt", "updatedAt"],
            "properties": {
                "id": { "type": "string" },
                "projectId": { "type": "string" },
                "title": { "type": "string" },
                "createdBy": { "type": "string", "enum": ["user", "agent"] },
                "creationSource": { "type": "string", "enum": ["web", "mcp"] },
                "providerInstanceId": { "type": "string" },
                "modelSelection": { "type": "object" },
                "runtimeMode": { "type": "string" },
                "interactionMode": { "type": "string" },
                "branch": { "type": ["string", "null"] },
                "worktreePath": { "type": ["string", "null"] },
                "lineage": { "type": "object" },
                "status": { "type": "string" },
                "activeRunId": { "type": ["string", "null"], "format": "uuid" },
                "latestRunId": { "type": ["string", "null"], "format": "uuid" },
                "latestRunStopRequested": { "type": "boolean" },
                "lastError": { "type": ["string", "null"] },
                "iceLastProviderFailure": { "$ref": "#/components/schemas/ProviderFailure" },
                "lastErrorClass": { "type": ["string", "null"], "enum": ["usage_limit", null] },
                "pendingRuntimeRequest": { "type": ["object", "null"] },
                "latestVisibleMessage": { "type": ["object", "null"] },
                "itemCount": { "type": "integer" },
                "visibleItemCount": { "type": "integer" },
                "createdAt": { "type": "string", "format": "date-time" },
                "updatedAt": { "type": "string", "format": "date-time" },
                "archivedAt": { "type": ["string", "null"], "format": "date-time" },
                "settledOverride": { "type": ["string", "null"], "enum": ["settled", "active", null] },
                "settledAt": { "type": ["string", "null"], "format": "date-time" },
                "unsettledAt": { "type": ["string", "null"], "format": "date-time" },
                "snoozedUntil": { "type": ["string", "null"], "format": "date-time" },
                "snoozedAt": { "type": ["string", "null"], "format": "date-time" },
                "pinnedAt": { "type": ["string", "null"], "format": "date-time" },
                "pinOrderKey": { "type": ["string", "null"] },
                "activeOrderKey": { "type": ["string", "null"] },
                "lastVisitedAt": { "type": ["string", "null"], "format": "date-time" }
            }
        }),
    );
    map.insert(
        "TurnItem".into(),
        json!({
            "type": "object",
            "required": ["id", "threadId", "runId", "ordinal", "status", "type", "updatedAt"],
            "properties": {
                "id": { "type": "string" },
                "threadId": { "type": "string" },
                "runId": { "type": ["string", "null"], "format": "uuid" },
                "nodeId": { "type": ["string", "null"] },
                "providerThreadId": { "type": ["string", "null"] },
                "providerTurnId": { "type": ["string", "null"] },
                "nativeItemRef": { "type": ["object", "null"] },
                "parentItemId": { "type": ["string", "null"] },
                "ordinal": { "type": "integer", "minimum": 0 },
                "status": {
                    "type": "string",
                    "enum": ["idle", "pending", "running", "waiting", "completed", "failed", "cancelled", "interrupted"]
                },
                "title": { "type": ["string", "null"] },
                "type": {
                    "type": "string",
                    "enum": [
                        "user_message",
                        "assistant_message",
                        "reasoning",
                        "command_execution",
                        "file_change",
                        "web_search",
                        "file_search",
                        "compaction",
                        "dynamic_tool",
                        "subagent",
                        "secret_request",
                        "link_request"
                    ]
                },
                "startedAt": { "type": ["string", "null"], "format": "date-time" },
                "completedAt": { "type": ["string", "null"], "format": "date-time" },
                "updatedAt": { "type": "string", "format": "date-time" },
                "subagentId": { "type": "string", "description": "Required when type == 'subagent'" },
                "origin": { "type": "string", "enum": ["provider_native", "app_owned"], "description": "Required when type == 'subagent'" },
                "driver": { "type": ["string", "null"], "description": "ProviderDriverKind; required when type == 'subagent' or 'compaction'" },
                "providerInstanceId": { "type": "string", "description": "Required when type == 'subagent'" },
                "childThreadId": { "type": ["string", "null"], "description": "Required when type == 'subagent'" },
                "prompt": { "type": "string", "description": "Required when type == 'subagent'" },
                "result": { "type": ["string", "null"], "description": "Required when type == 'subagent'" }
            }
        }),
    );
    map.insert(
        "SubagentRecord".into(),
        json!({
            "type": "object",
            "required": [
                "id", "threadId", "runId", "parentNodeId", "origin", "createdBy",
                "driver", "providerInstanceId", "providerThreadId", "childThreadId",
                "nativeTaskRef", "prompt", "title", "model", "status", "result",
                "startedAt", "completedAt", "updatedAt"
            ],
            "properties": {
                "id": { "type": "string" },
                "threadId": { "type": "string" },
                "runId": { "type": ["string", "null"], "format": "uuid" },
                "parentNodeId": { "type": "string" },
                "origin": { "type": "string", "enum": ["provider_native", "app_owned"] },
                "createdBy": { "type": "string", "enum": ["user", "agent", "system"] },
                "driver": { "type": "string" },
                "providerInstanceId": { "type": "string" },
                "providerThreadId": { "type": ["string", "null"] },
                "childThreadId": { "type": ["string", "null"] },
                "nativeTaskRef": { "type": ["object", "null"] },
                "prompt": { "type": "string" },
                "title": { "type": ["string", "null"] },
                "model": { "type": ["string", "null"] },
                "modelSelection": { "type": "object" },
                "status": {
                    "type": "string",
                    "enum": ["idle", "pending", "running", "waiting", "completed", "failed", "cancelled", "interrupted"]
                },
                "result": { "type": ["string", "null"] },
                "startedAt": { "type": ["string", "null"], "format": "date-time" },
                "completedAt": { "type": ["string", "null"], "format": "date-time" },
                "updatedAt": { "type": "string", "format": "date-time" }
            }
        }),
    );
    map.insert(
        "AssetCreateUrlResult".into(),
        json!({
            "type": "object",
            "required": ["relativeUrl", "expiresAt"],
            "properties": {
                "relativeUrl": { "type": "string" },
                "expiresAt": { "type": "integer", "description": "Unix epoch milliseconds" },
                "sourcePath": { "type": "string" },
                "imageDimensions": {
                    "type": "object",
                    "required": ["width", "height"],
                    "properties": {
                        "width": { "type": "integer", "minimum": 1 },
                        "height": { "type": "integer", "minimum": 1 }
                    }
                },
                "fileRevision": { "type": "string" }
            }
        }),
    );
    map.insert(
        "UsagePricing".into(),
        json!({
            "type": "object",
            "required": ["status", "source", "fetchedAt", "knownModels"],
            "properties": {
                "status": { "type": "string", "enum": ["fresh", "cached", "unavailable"] },
                "source": { "type": "string" },
                "fetchedAt": { "type": ["string", "null"], "format": "date-time" },
                "knownModels": { "type": "integer", "minimum": 0 }
            }
        }),
    );
    map.insert(
        "UsageSummary".into(),
        json!({
            "type": "object",
            "required": ["contractVersion", "readAt", "timeZone", "sinceDay", "untilDay", "buckets", "sources", "pricing", "scanDurationMs"],
            "properties": {
                "contractVersion": { "type": "integer", "const": 6 },
                "readAt": { "type": "string", "format": "date-time" },
                "timeZone": { "type": "string" },
                "sinceDay": { "type": "string", "pattern": "^\\d{4}-\\d{2}-\\d{2}$" },
                "untilDay": { "type": "string", "pattern": "^\\d{4}-\\d{2}-\\d{2}$" },
                "buckets": { "type": "array", "items": { "type": "object" } },
                "sources": { "type": "array", "items": { "type": "object" } },
                "pricing": { "$ref": "#/components/schemas/UsagePricing" },
                "scanDurationMs": { "type": "integer", "minimum": 0 },
                "modelFilter": { "type": "object" }
            }
        }),
    );
    map.insert(
        "ThreadTurnDiff".into(),
        json!({
            "type": "object",
            "required": ["threadId", "fromTurnCount", "toTurnCount", "diff"],
            "properties": {
                "threadId": { "type": "string" },
                "fromTurnCount": { "type": "integer", "minimum": 0 },
                "toTurnCount": { "type": "integer", "minimum": 0 },
                "diff": { "type": "string" }
            }
        }),
    );
    map.insert(
        "ShellSnapshot".into(),
        json!({
            "type": "object",
            "required": ["schemaVersion", "snapshotSequence", "projects", "threads", "archivedThreads"],
            "properties": {
                "schemaVersion": { "type": "integer", "const": 1 },
                "snapshotSequence": { "type": "integer", "minimum": 0 },
                "projects": { "type": "array", "items": { "$ref": "#/components/schemas/ProjectSummary" } },
                "threads": { "type": "array", "items": { "$ref": "#/components/schemas/ThreadShell" } },
                "archivedThreads": { "type": "array", "items": { "$ref": "#/components/schemas/ThreadShell" } }
            }
        }),
    );
    map.insert(
        "ThreadProjection".into(),
        json!({
            "type": "object",
            "required": ["thread", "runs", "messages", "turnItems", "visibleTurnItems", "subagents", "updatedAt"],
            "properties": {
                "thread": { "type": "object" },
                "iceSubagents": { "type": "array", "items": { "type": "object" } },
                "subagents": { "type": "array", "items": { "$ref": "#/components/schemas/SubagentRecord" } },
                "runs": { "type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "error": { "type": ["string", "null"] },
                        "iceProviderFailure": { "$ref": "#/components/schemas/ProviderFailure" },
                        "iceCanRetryUnsent": {
                            "type": "boolean",
                            "description": "Offer message.retry-unsent only when true. Never retry automatically."
                        }
                    }
                } },
                "messages": { "type": "array", "items": { "type": "object" } },
                "turnItems": { "type": "array", "items": { "$ref": "#/components/schemas/TurnItem" } },
                "visibleTurnItems": { "type": "array", "items": { "type": "object" } },
                "updatedAt": { "type": "string", "format": "date-time" }
            }
        }),
    );
    map.insert(
        "ThreadSnapshot".into(),
        json!({
            "type": "object",
            "required": ["snapshotSequence", "projection"],
            "properties": {
                "snapshotSequence": { "type": "integer", "minimum": 0 },
                "projection": { "$ref": "#/components/schemas/ThreadProjection" }
            }
        }),
    );
    map.insert(
        "BoundedThreadSnapshot".into(),
        json!({
            "type": "object",
            "required": ["snapshotSequence", "projection", "historyCursor", "hasMoreHistory", "latestLocalTurnOrdinal"],
            "properties": {
                "snapshotSequence": { "type": "integer", "minimum": 0 },
                "projection": { "$ref": "#/components/schemas/ThreadProjection" },
                "historyCursor": { "type": ["string", "null"] },
                "turnItemsOmitLocalVisible": { "type": "boolean" },
                "hasMoreHistory": { "type": "boolean" },
                "latestLocalTurnOrdinal": { "type": ["integer", "null"] }
            }
        }),
    );
    map.insert(
        "InvalidHistoryCursor".into(),
        json!({
            "type":"object", "required":["code","message"],
            "properties":{
                "code":{"type":"string","const":crate::rpc::ClientError::INVALID_CURSOR.code},
                "message":{"type":"string","description":"For display only. Use code for recovery."}
            }
        }),
    );
    map.insert(
        "ThreadHistoryPage".into(),
        json!({
            "type": "object",
            "required": ["snapshotSequence", "items", "runs", "messages", "subagents", "nextCursor", "hasMoreHistory"],
            "properties": {
                "snapshotSequence": { "type": "integer", "minimum": 0 },
                "items": { "type": "array", "items": { "type": "object" }, "description": "Visible rows including item. Merge by sourceThreadId and sourceItemId." },
                "runs": { "type": "array", "items": { "type": "object" } },
                "messages": { "type": "array", "items": { "type": "object" } },
                "subagents": { "type": "array", "items": { "type": "object" } },
                "nextCursor": { "type": ["string", "null"] },
                "hasMoreHistory": { "type": "boolean" }
            }
        }),
    );
    map.insert(
        "WorkflowHookAccepted".into(),
        json!({
            "type": "object",
            "required": ["runId"],
            "properties": { "runId": { "type": "string" } }
        }),
    );
    map.insert(
        "JsonRpcMessage".into(),
        json!({
            "type": "object",
            "properties": {
                "jsonrpc": { "type": "string", "const": "2.0" },
                "id": {},
                "method": { "type": "string" },
                "params": {},
                "result": {},
                "error": { "type": "object" }
            }
        }),
    );
    Value::Object(map)
}

fn websocket_rpc(scopes: &[&str]) -> Value {
    let mut ops = Map::new();
    ops.insert(
        "server.probe".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": {}, "response": {} }),
    );
    ops.insert(
        "server.getUsageSummary".into(),
        json!({
            "kind": "request",
            "scope": "diagnostics:read",
            "payload": {
                "sinceDay": "string (YYYY-MM-DD)",
                "untilDay": "string (YYYY-MM-DD)",
                "timeZone": "string (IANA time zone)",
                "resolution": "optional 'day' | 'hour'",
                "sinceTime": "optional date-time",
                "untilTime": "optional date-time",
                "awaitRefresh": "optional boolean",
                "provisional": "optional boolean",
                "modelFilter": "optional { include?: Array<{ provider?, model }>, exclude?: Array<{ provider?, model }> }",
                "priceOverrides": "optional per-request model prices or mappings, keyed by model (map_to, input, cache_read, cache_write, output)"
            },
            "response": "UsageSummary"
        }),
    );
    ops.insert(
        "server.refreshUsageRates".into(),
        json!({
            "kind": "request",
            "scope": "diagnostics:read",
            "payload": {},
            "response": "UsagePricing"
        }),
    );
    ops.insert(
        "server.getConfig".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": {},
            "response": "ServerConfig (environment, auth, cwd, keybindings, providers, settings, environmentThemes, observability)"
        }),
    );
    ops.insert(
        "server.getSettings".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": {}, "response": "EnvironmentSettings" }),
    );
    ops.insert(
        "server.updateSettings".into(),
        json!({
            "kind": "request",
            "scope": "settings:write (or providers:manage when providerInstanceMutation is present)",
            "payload": {
                "patch": "object (required; empty object when using providerInstanceMutation or projectProviderMutation)",
                "providerInstanceMutation": "optional { operation: 'upsert' | 'create' | 'remove' | 'installClaudeRuntime', instanceId, create?, instance? }",
                "projectProviderMutation": "optional { projectId, instanceId, enabled }"
            },
            "response": "EnvironmentSettings"
        }),
    );
    ops.insert(
        "server.refreshProviders".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": { "instanceId": "optional string", "cwd": "optional string", "fresh": "optional boolean" },
            "response": { "providers": "ProviderCatalog[]" }
        }),
    );
    ops.insert(
        "server.antigravityAction".into(),
        json!({
            "kind": "request",
            "scope": "providers:manage",
            "payload": { "instanceId": "string", "action": "object" },
            "response": "ActionResult"
        }),
    );
    ops.insert(
        "server.reportClientActivity".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": {}, "response": null }),
    );
    ops.insert(
        "server.discoverSourceControl".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "status": "stub",
            "payload": {},
            "response": { "versionControlSystems": [], "sourceControlProviders": [] }
        }),
    );
    ops.insert(
        "agentSessions.releaseNative".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read + orchestration:operate + providers:manage + filesystem:read",
            "payload": {"threadId": "string", "expectedLastRunId": "uuid"},
            "response": {"nativeId": "string", "cwd": "string", "handoffId": "uuid"}
        }),
    );
    ops.insert(
        "agentSessions.reclaimNative".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read + orchestration:operate + providers:manage + filesystem:read",
            "payload": {"threadId": "string", "handoffId": "uuid"},
            "response": {"addedTurns": "number"}
        }),
    );
    ops.insert(
        "agentSessions.scan".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read + orchestration:operate + providers:manage + filesystem:read",
            "payload": {"projectId":"string"},
            "response": { "candidates": [{"id":"opaque selection","instanceId":"string","cwd":"string","title":"string","updatedAt":"date-time","threadId":"string|null"}], "scannedAt": "date-time", "warnings":"string[]" }
        }),
    );
    ops.insert("agentSessions.import".into(),json!({
        "kind":"request","scope":"orchestration:read + orchestration:operate + providers:manage + filesystem:read",
        "payload":{"projectId":"string","candidateId":"opaque selection"},"response":"ImportedSession"
    }));
    ops.insert(
        "agentSessions.migrationReady".into(),
        json!({
            "kind":"request","scope":"orchestration:read + orchestration:operate",
            "payload":{"probe":"MigrationProbe"},"response":{"ready":"boolean"}
        }),
    );
    ops.insert(
        "agentSessions.preflightMigration".into(),
        json!({
            "kind":"request","scope":"orchestration:read + orchestration:operate",
            "payload":{"projectId":"string","probe":"MigrationProbe"},"response":"MigrationPreview"
        }),
    );
    ops.insert(
        "agentSessions.prepareMigration".into(),
        json!({
            "kind":"request","scope":"orchestration:read + orchestration:operate",
            "payload":{"threadId":"string","expectedLastRunId":"uuid","includeMetadata":"optional boolean"},"response":"SessionMigration"
        }),
    );
    ops.insert(
        "subscribeServerLifecycle".into(),
        json!({ "kind": "subscription", "scope": "orchestration:read", "payload": {}, "events": ["welcome", "ready"] }),
    );
    ops.insert(
        "subscribeServerConfig".into(),
        json!({
            "kind": "subscription",
            "scope": "orchestration:read",
            "payload": { "requestCompletionMarker": "optional boolean" },
            "events": ["snapshot ({ version: 1, type: 'snapshot', config })", "providerStatuses ({ version: 1, type: 'providerStatuses', payload: { providers } })"]
        }),
    );
    ops.insert(
        "subscribeAuthAccess".into(),
        json!({
            "kind": "subscription",
            "scope": "access:read",
            "payload": { "requestCompletionMarker": "optional boolean" },
            "events": ["snapshot ({ version: 1, revision, type: 'snapshot', payload: { pairingLinks, clientSessions } })"]
        }),
    );
    ops.insert(
        "subscribeProjectClones".into(),
        json!({ "kind": "subscription", "scope": "orchestration:read", "status": "stub", "payload": {}, "events": ["[]"] }),
    );
    ops.insert(
        "subscribeDeviceState".into(),
        json!({ "kind": "subscription", "scope": "orchestration:read", "status": "stub", "payload": {}, "events": ["disabled device hub snapshot"] }),
    );
    ops.insert(
        "orchestration.subscribeShell".into(),
        json!({
            "kind": "subscription",
            "scope": "orchestration:read",
            "payload": { "includeReviewGuideStatuses": "optional boolean", "requestCompletionMarker": "optional boolean" },
            "events": ["{ kind: 'snapshot', snapshot: ShellSnapshot, reviewGuideStatuses? }", "{ kind: 'synchronized' }"]
        }),
    );
    ops.insert(
        "orchestration.subscribeThread".into(),
        json!({
            "kind": "subscription",
            "scope": "orchestration:read",
            "description": "When config.threadSnapshotPagination is true, request acceptBoundedSnapshot to page history. Each snapshot resets text revisions and replaces the window. Without opt-in the full projection remains available.",
            "payload": { "threadId": "string", "requestCompletionMarker": "optional boolean", "acceptBoundedSnapshot": "optional boolean", "acceptCompactTurnItems": "optional boolean", "acceptDeltaV1": "optional boolean", "acceptTextDeltaV1": "optional boolean" },
            "events": ["{ kind: 'snapshot', epoch, snapshotSequence, projection, historyCursor?, hasMoreHistory?, latestLocalTurnOrdinal?, turnItemsOmitLocalVisible? }", "{ kind: 'delta', epoch, threadId, prevSequence, sequence, changes }", "{ kind: 'synchronized' }"]
        }),
    );
    ops.insert(
        "orchestration.getThreadHistory".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": { "threadId": "string", "cursor": "string" }, "response": "ThreadHistoryPage", "errors": ["InvalidHistoryCursor"] }),
    );
    ops.insert(
        "orchestration.exportCodexCopy".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate (also requires orchestration:read)",
            "payload": { "threadId": "string", "expectedLastRunId": "uuid" },
            "response": { "nativeId": "string", "cwd": "string" }
        }),
    );
    ops.insert(
        "orchestration.getThreadProjection".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": { "threadId": "string" }, "response": "ThreadProjection" }),
    );
    ops.insert(
        "orchestration.getSubagentThread".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": { "threadId": "string", "path": "string[]" }, "response": "SubagentThread" }),
    );
    ops.insert(
        "assets.createUrl".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read (plus filesystem:read for project-favicon, workspace-file, workspace-download, media-file, and draft-workspace-file)",
            "payload": {
                "resource": {
                    "discriminator": "_tag",
                    "variants": {
                        "attachment": { "attachmentId": "uuid", "fileName": "optional string", "mimeType": "optional string", "disposition": "optional 'inline' | 'attachment'" },
                        "project-favicon": { "cwd": "string", "path": "optional string" },
                        "workspace-file": { "threadId": "string", "path": "string" },
                        "workspace-download": { "threadId": "string", "path": "workspace file, always served as attachment" },
                        "media-file": { "threadId": "string", "path": "string", "disposition": "optional 'attachment'" },
                        "draft-workspace-file": { "cwd": "string", "path": "string" }
                    }
                }
            },
            "response": "AssetCreateUrlResult"
        }),
    );
    ops.insert(
        "orchestration.getArchivedShellSnapshot".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": {},
            "response": { "schemaVersion": 1, "snapshotSequence": "integer", "projects": "ProjectSummary[]", "threads": "ThreadShell[]" }
        }),
    );
    ops.insert(
        "orchestration.getTurnDiff".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": { "threadId": "string", "fromTurnCount": "integer >= 0", "toTurnCount": "integer >= fromTurnCount", "ignoreWhitespace": "optional boolean" },
            "response": "ThreadTurnDiff with iceRunId for a single local turn (runs[].iceDiffTurnCount is its one-based end position)"
        }),
    );
    ops.insert(
        "orchestration.getFullThreadDiff".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": { "threadId": "string", "toTurnCount": "integer >= 0", "ignoreWhitespace": "optional boolean" },
            "response": "ThreadTurnDiff"
        }),
    );
    ops.insert(
        "orchestration.getTurnItem".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": { "threadId": "string", "itemId": "string", "revision": "optional string" },
            "response": { "item": "TurnItem | null" }
        }),
    );
    ops.insert(
        "orchestration.getThreadFamily".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": { "threadId": "string" },
            "response": { "snapshotSequence": "integer", "threads": "ThreadShell[]" }
        }),
    );
    ops.insert(
        "orchestration.getOlderSettledThreads".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": {
                "before": { "settledAt": "date-time", "threadId": "optional string" },
                "projectIds": "optional string[]",
                "limit": "integer (0..=50; 0 returns per-project counts)"
            },
            "response": {
                "snapshotSequence": "integer",
                "threads": "ThreadShell[]",
                "counts": "Array<{ projectId: string, count: integer }>"
            }
        }),
    );
    ops.insert(
        "orchestration.searchThreads".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": {
                "query": "string (2..=200 chars)",
                "limit": "optional integer (1..=50)",
                "olderSettledBefore": "optional date-time",
                "projectIds": "optional string[]",
                "environmentLabel": "optional string",
                "titlesOnly": "optional boolean"
            },
            "response": {
                "matches": "Array<{ threadId, projectId, source: 'user' | 'assistant', snippet, messageCreatedAt, quality?, hits?, messageId? }>",
                "snapshotSequence": "integer",
                "threads": "optional ThreadShell[] (included when olderSettledBefore is provided)"
            }
        }),
    );
    ops.insert(
        "orchestration.searchMessages".into(),
        json!({ "kind": "request", "scope": "orchestration:read", "payload": { "query": "string" }, "response": "Record<threadId, MessageMatch>" }),
    );
    ops.insert(
        "orchestration.launchThread".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate",
            "payload": {
                "threadId": "optional string",
                "projectId": "string",
                "title": "string",
                "generateTitle": "optional boolean",
                "modelSelection": "ModelConfig",
                "runtimeMode": "optional PermissionMode",
                "interactionMode": "optional InteractionMode",
                "workspaceStrategy": "{ type: 'root' } (only 'root' is supported)",
                "initialMessage": "optional { messageId?, text, attachments?: AttachmentReference[] }"
            },
            "response": { "threadId": "string", "projection": "ThreadProjection", "resumed": false, "sequence": "integer" }
        }),
    );
    ops.insert(
        "orchestration.dispatchCommand".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate",
            "payload": {
                "discriminator": "type",
                "variants": {
                    "thread.create": { "threadId": "string", "projectId": "string", "title": "string", "modelSelection": "ModelSelection" },
                    "thread.metadata.update": {
                        "threadId": "string", "commandId": "string", "title": "optional string", "regenerateTitle": "optional boolean",
                        "branch": "optional non-empty string | null (record or clear branch separately from title)",
                        "worktreePath": "optional string | null (must match current checkout)",
                        "expectedBranch": "optional string | null",
                        "expectedWorktreePath": "optional string | null",
                        "expectedEmpty": "optional boolean (require no runs or queued messages)"
                    },
                    "thread.fork": { "sourceThreadId": "string", "targetThreadId": "uuid", "sideChat": true, "sourcePoint": "{ type: 'latest_stable' }" },
                    "thread.runtime-mode.set": { "threadId": "string", "runtimeMode": "PermissionMode (required for normal threads; optional no-op for side chats)" },
                    "thread.interaction-mode.set": { "threadId": "string", "interactionMode": "InteractionMode ('default' | 'plan')" },
                    "thread.archive": { "threadId": "string" },
                    "thread.unarchive": { "threadId": "string" },
                    "thread.delete": { "threadId": "string", "onlyIfUnused": "optional boolean (default false; when true only deletes threads with no runs/queue)" },
                    "thread.pin": { "threadId": "string", "orderKey": "optional string" },
                    "thread.unpin": { "threadId": "string" },
                    "thread.pin.reorder": { "threadId": "string", "orderKey": "string" },
                    "thread.active.reorder": { "threadId": "string", "orderKey": "string" },
                    "thread.settle": { "threadId": "string", "expectedLatestRunId": "optional uuid", "settledAt": "optional date-time" },
                    "thread.unsettle": { "threadId": "string", "reason": "optional 'user'", "restoreUnsettledAt": "optional date-time | null" },
                    "thread.snooze": { "threadId": "string", "snoozedUntil": "date-time (future RFC 3339)" },
                    "thread.unsnooze": { "threadId": "string", "reason": "optional 'user'" },
                    "thread.mark-unread": { "threadId": "string" },
                    "message.dispatch": {
                        "threadId": "string",
                        "text": "string",
                        "messageId": "optional string",
                        "attachments": "optional AttachmentReference[]",
                        "modelSelection": "optional ModelConfig",
                        "runtimeMode": "optional PermissionMode",
                        "interactionMode": "optional InteractionMode",
                        "dispatchMode": "optional DispatchMode",
                        "deliveryIntent": "optional 'auto' | 'steer' | 'restart'",
                        "freshContext": "optional boolean"
                    },
                    "message.retry-unsent": { "threadId": "string", "runId": "uuid (latest failed run with iceCanRetryUnsent)" },
                    "queued-run.edit": { "threadId": "string", "runId": "uuid", "text": "string", "attachments": "optional Attachment[]" },
                    "queued-run.cancel": { "threadId": "string", "runId": "uuid" },
                    "queued-run.start": { "threadId": "string", "runId": "uuid" },
                    "queue.resume": { "threadId": "string", "expectedRunId": "uuid (observed first queued run)" },
                    "queued-message.promote-to-steer": { "threadId": "string", "queuedRunId": "uuid", "targetRunId": "uuid" },
                    "run.interrupt": { "threadId": "string", "runId": "uuid" },
                    "runtime-request.respond": { "threadId": "string", "requestId": "uuid", "answers": "optional Record<string, any>", "decision": "optional 'accept' | 'decline' | 'cancel'" },
                    "thread.model-selection.set": { "threadId": "string", "modelSelection": "ModelConfig" },
                    "thread.visit": { "threadId": "string", "visitedAt": "optional date-time" }
                }
            },
            "response": { "sequence": "integer" }
        }),
    );
    ops.insert(
        "projects.mutate".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate",
            "payload": {
                "discriminator": "type",
                "variants": {
                    "project.create": { "projectId": "string", "title": "string", "workspaceRoot": "string", "createWorkspaceRootIfMissing": "optional boolean", "defaultModelSelection": "optional ModelSelection" },
                    "project.update": {
                        "projectId": "string",
                        "title": "optional string",
                        "workspaceRoot": "optional string",
                        "defaultModelSelection": "optional ModelSelection | null",
                        "autoPull": "optional boolean",
                        "projectIcon": "optional object | null",
                        "faviconPath": "optional string | null",
                        "defaultThreadEnvMode": "optional 'local' | 'worktree' | null",
                        "scripts": "optional ProjectScript[]",
                        "pinned": "optional boolean",
                        "archived": "optional boolean"
                    },
                    "project.delete": { "projectId": "string", "force": "optional boolean (default false; required when project has threads)" }
                }
            },
            "response": "ProjectSummary"
        }),
    );
    ops.insert(
        "filesystem.browse".into(),
        json!({
            "kind": "request",
            "scope": "filesystem:read",
            "payload": { "partialPath": "string", "cwd": "optional string" },
            "response": { "parentPath": "string", "entries": "Array<{ name: string, fullPath: string }>" }
        }),
    );
    for (method, response) in [
        (
            "workspace.listDirectory",
            "Array<{ path: string, kind: 'directory' | 'file' }>",
        ),
        (
            "workspace.previewFile",
            "{ text: string | null, byteLen: number, truncated: boolean, revision?: string (only for writable complete UTF-8 text) }",
        ),
    ] {
        ops.insert(method.into(), json!({
            "kind": "request",
            "scope": "filesystem:read",
            "payload": { "projectId": "string", "threadId": "optional string", "path": "relative path in project or thread worktree" },
            "response": response
        }));
    }
    ops.insert(
        "workspace.saveFile".into(),
        json!({
            "kind": "request",
            "scope": "filesystem:write",
            "x-ice-required-scopes": ["filesystem:read", "filesystem:write"],
            "payload": { "projectId": "string", "threadId": "optional string", "path": "relative path in project or thread worktree", "expectedRevision": "string from workspace.previewFile", "text": "complete UTF-8 text up to 1 MiB" },
            "response": { "revision": "new string revision" }
        }),
    );
    ops.insert(
        "workspace.referenceFiles".into(),
        json!({
            "kind": "request",
            "scope": "filesystem:read",
            "payload": { "projectId": "string", "threadId": "optional string", "query": "string" },
            "response": "ReferenceFile[]"
        }),
    );
    ops.insert(
        "secrets.answerRequest".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate (plus providers:manage when answer.type == 'reference')",
            "payload": "SecretAnswer",
            "response": null
        }),
    );
    ops.insert(
        "provider.uploadFeedback".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate",
            "payload": { "threadId": "string", "reason": "optional string" },
            "response": { "feedbackId": "string" }
        }),
    );
    ops.insert(
        "review.getBranchCommits".into(),
        json!({
            "kind": "request",
            "scope": "filesystem:read",
            "payload": { "cwd": "known project or worktree root", "baseRef": "optional branch to exclude" },
            "response": { "commits": "up to 100 entries { sha, subject, committedAt } reachable from HEAD", "truncated": "boolean" }
        }),
    );
    ops.insert(
        "review.getDiffPreview".into(),
        json!({
            "kind": "request",
            "scope": "filesystem:read",
            "payload": {
                "cwd": "known project or worktree root",
                "sourceKind": "optional 'branch-range' | 'working-tree'",
                "baseRef": "optional branch",
                "commitSha": "optional commit to compare with its first parent or the empty tree",
                "file": "optional { path, previousPath?, sourceKind? }",
                "mergeBase": "optional expected merge base",
                "ignoreWhitespace": "optional boolean",
                "metadataOnly": "optional boolean",
                "iceFilePatches": "optional boolean requesting bounded per-file patches instead of a combined patch"
            },
            "response": "{ cwd, generatedAt, sources, iceReview?: { base, files, truncated } }"
        }),
    );
    ops.insert(
        "pullRequests.reviewGuide".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:read",
            "payload": { "projectId": "string", "branch": "optional string" },
            "response": "ReviewGuideState"
        }),
    );
    ops.insert(
        "pullRequests.generateReviewGuide".into(),
        json!({
            "kind": "request",
            "scope": "orchestration:operate",
            "payload": { "projectId": "string", "branch": "optional string" },
            "response": "ReviewGuideState"
        }),
    );
    ops.insert(
        "terminal.open".into(),
        json!({
            "kind": "request",
            "scope": "terminal:operate",
            "payload": { "threadId": "string", "terminalId": "optional string", "cwd": "optional string", "worktreePath": "optional string", "cols": "optional integer", "rows": "optional integer", "env": "optional Record<string, string>" },
            "response": "TerminalSnapshot"
        }),
    );
    ops.insert(
        "terminal.attach".into(),
        json!({
            "kind": "subscription",
            "scope": "terminal:operate",
            "payload": { "threadId": "string", "terminalId": "string", "cwd": "optional absolute workspace directory", "cols": "optional integer", "rows": "optional integer", "resume": "optional boolean", "restartIfNotRunning": "optional boolean", "maxHistoryBytes": "optional integer" },
            "events": ["{ type: 'snapshot', snapshot }", "terminal output/exit events"]
        }),
    );
    ops.insert(
        "terminal.observe".into(),
        json!({
            "kind": "subscription",
            "scope": "terminal:read",
            "payload": { "threadId": "string", "terminalId": "optional string", "maxHistoryBytes": "optional integer" },
            "events": ["{ type: 'snapshot', snapshot }", "terminal output/exit events"]
        }),
    );
    ops.insert(
        "terminal.write".into(),
        json!({
            "kind": "request",
            "scope": "terminal:operate",
            "payload": { "threadId": "string", "terminalId": "optional string", "data": "string", "binary": "optional boolean", "reply": "optional boolean" },
            "response": null
        }),
    );
    ops.insert(
        "terminal.resize".into(),
        json!({
            "kind": "request",
            "scope": "terminal:operate",
            "payload": { "threadId": "string", "terminalId": "optional string", "cols": "integer", "rows": "integer" },
            "response": null
        }),
    );
    ops.insert(
        "terminal.clear".into(),
        json!({
            "kind": "request",
            "scope": "terminal:operate",
            "payload": { "threadId": "string", "terminalId": "optional string" },
            "response": null
        }),
    );
    ops.insert(
        "terminal.close".into(),
        json!({
            "kind": "request",
            "scope": "terminal:operate",
            "payload": { "threadId": "string", "terminalId": "optional string", "deleteHistory": "optional boolean" },
            "response": null
        }),
    );
    ops.insert(
        "subscribeTerminalMetadata".into(),
        json!({
            "kind": "subscription",
            "scope": "terminal:read",
            "payload": {},
            "events": ["TerminalMetadataSnapshot"]
        }),
    );

    json!({
        "endpoint": "/ws",
        "maxFrameBytes": 262_144,
        "auth": "sessionCookie",
        "scopes": scopes,
        "clientFrames": [
            {
                "_tag": "Request",
                "fields": {
                    "id": "string | number",
                    "tag": "string (operation name)",
                    "payload": "object (optional, defaults to null)",
                    "isNotification": "boolean (optional, defaults to false)"
                }
            },
            { "_tag": "Ping" },
            { "_tag": "Ack" },
            { "_tag": "Interrupt", "fields": { "requestId": "string | number" } },
            { "_tag": "Eof" }
        ],
        "serverFrames": [
            {
                "_tag": "Exit",
                "fields": {
                    "requestId": "string | number",
                    "exit": "{ _tag: 'Success', value } | { _tag: 'Failure', cause: [{ _tag: 'Die', defect } | { _tag: 'Interrupt', fiberId: null }] }"
                }
            },
            {
                "_tag": "Chunk",
                "fields": {
                    "requestId": "string | number",
                    "values": "array of subscription event items"
                }
            },
            { "_tag": "Pong" }
        ],
        "operations": Value::Object(ops)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openapi_document_covers_all_scopes_and_matches_exported_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let doc = openapi();
        assert_eq!(doc["openapi"], "3.1.0");
        let scopes = doc["components"]["schemas"]["AuthScope"]["enum"]
            .as_array()
            .ok_or("missing AuthScope enum")?;
        assert_eq!(scopes.len(), SCOPES.len());
        for (scope, _) in SCOPES {
            assert!(
                scopes.iter().any(|entry| entry.as_str() == Some(*scope)),
                "missing scope {scope}"
            );
        }
        let exported_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/openapi.json");
        let exported: Value = serde_json::from_str(&fs::read_to_string(&exported_path)?)?;
        assert_eq!(
            exported, doc,
            "docs/openapi.json is out of date; run `cargo run -p ice-code-server --bin ice-server -- --export-openapi docs/openapi.json`"
        );
        Ok(())
    }
}
