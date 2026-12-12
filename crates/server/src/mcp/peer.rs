//! Peer environment links, link requests, thread handoff proposals, and remote MCP forwarding.

use std::{io, net::IpAddr, path::Path, sync::Arc, time::Duration};

use ice::{
    http::{Client, Method, Options},
    orchestration::{
        InteractionMode, LinkRequest, LinkRequestStatus, PermissionMode, ThreadHandoffState,
        timestamp,
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use url::{Host, Url};
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
};
use crate::orchestration::{Orchestration, SecretStore, pending_delegated};

const NOT_LISTED_MESSAGE: &str =
    "Not listed: not linked yet. Call ice_environment_link with a hint from the user's words.";

const VALID_ACCESS_LEVELS: &[&str] = &[
    "read-only",
    "approval-required",
    "auto-accept-edits",
    "auto",
    "full-access",
];

#[derive(Clone, Debug)]
pub(crate) struct PeerLinkRecord {
    pub(crate) environment_id: String,
    pub(crate) label: String,
    pub(crate) urls: Vec<String>,
    pub(crate) access: String,
    pub(crate) token: String,
    pub(crate) linked_at: String,
    pub(crate) expires_at: String,
    pub(crate) last_reached_at: Option<String>,
    pub(crate) last_error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkInput {
    environment_id: Option<String>,
    url: Option<String>,
    hint: Option<String>,
    reason: Option<String>,
    requested_access: Option<String>,
    client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnlinkInput {
    environment_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandoffInput {
    environment_id: Option<String>,
    project_id: Option<String>,
    continuation_prompt: Option<String>,
}

fn open_db(userdata: &Path) -> io::Result<Connection> {
    let store = SecretStore::open(userdata)?;
    let db = Connection::open(store.peer_links_database()).map_err(io::Error::other)?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(io::Error::other)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS peer_links (
            environment_id TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            urls_json TEXT NOT NULL,
            access TEXT NOT NULL,
            token TEXT NOT NULL,
            linked_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            last_reached_at TEXT,
            last_error TEXT
        )",
    )
    .map_err(io::Error::other)?;
    Ok(db)
}

fn db_exists(userdata: &Path) -> bool {
    userdata.join("secrets/peer-links.sqlite").exists()
}

fn decode_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PeerLinkRecord> {
    let urls_json: String = row.get(2)?;
    let urls: Vec<String> = serde_json::from_str(&urls_json).unwrap_or_default();
    Ok(PeerLinkRecord {
        environment_id: row.get(0)?,
        label: row.get(1)?,
        urls,
        access: row.get(3)?,
        token: row.get(4)?,
        linked_at: row.get(5)?,
        expires_at: row.get(6)?,
        last_reached_at: row.get(7)?,
        last_error: row.get(8)?,
    })
}

fn load_all(userdata: &Path) -> io::Result<Vec<PeerLinkRecord>> {
    if !db_exists(userdata) {
        return Ok(Vec::new());
    }
    let db = open_db(userdata)?;
    let mut stmt = db
        .prepare(
            "SELECT environment_id, label, urls_json, access, token, linked_at, expires_at,
                    last_reached_at, last_error
             FROM peer_links
             ORDER BY label ASC, environment_id ASC",
        )
        .map_err(io::Error::other)?;
    let rows = stmt.query_map([], decode_row).map_err(io::Error::other)?;
    rows.map(|row| row.map_err(io::Error::other)).collect()
}

pub(crate) fn load_one(
    userdata: &Path,
    environment_id: &str,
) -> io::Result<Option<PeerLinkRecord>> {
    if !db_exists(userdata) {
        return Ok(None);
    }
    let db = open_db(userdata)?;
    db.query_row(
        "SELECT environment_id, label, urls_json, access, token, linked_at, expires_at,
                last_reached_at, last_error
         FROM peer_links
         WHERE environment_id = ?1",
        [environment_id],
        decode_row,
    )
    .optional()
    .map_err(io::Error::other)
}

pub(crate) fn save_link(userdata: &Path, record: &PeerLinkRecord) -> io::Result<()> {
    let db = open_db(userdata)?;
    let urls_json = serde_json::to_string(&record.urls).map_err(io::Error::other)?;
    db.execute(
        "INSERT OR REPLACE INTO peer_links
         (environment_id, label, urls_json, access, token, linked_at, expires_at, last_reached_at, last_error)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            record.environment_id,
            record.label,
            urls_json,
            record.access,
            record.token,
            record.linked_at,
            record.expires_at,
            record.last_reached_at,
            record.last_error,
        ],
    )
    .map_err(io::Error::other)?;
    Ok(())
}

fn update_outcome(
    userdata: &Path,
    environment_id: &str,
    reached_at: Option<&str>,
    last_error: Option<&str>,
) {
    if !db_exists(userdata) {
        return;
    }
    if let Ok(db) = open_db(userdata) {
        let _ = db.execute(
            "UPDATE peer_links
             SET last_reached_at = COALESCE(?2, last_reached_at), last_error = ?3
             WHERE environment_id = ?1",
            params![environment_id, reached_at, last_error],
        );
    }
}

fn is_expired(expires_at: &str) -> bool {
    OffsetDateTime::parse(expires_at, &Rfc3339)
        .map(|until| until <= OffsetDateTime::now_utc())
        .unwrap_or(true)
}

fn is_loopback_or_private_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => {
            let lower = domain.to_ascii_lowercase();
            lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".ts.net")
                || lower.ends_with(".local")
        }
        Host::Ipv4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                // Tailscale CGNAT 100.64.0.0/10
                || (ip.octets()[0] == 100 && (ip.octets()[1] & 0b1100_0000) == 64)
        }
        Host::Ipv6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
    }
}

fn validate_peer_url(raw: &str) -> Result<String> {
    let trimmed = tools::text(raw, "url", 2048)?;
    let parsed = Url::parse(trimmed)
        .map_err(|_| Error::invalid("That address is not an http or https address."))?;
    if !matches!(parsed.scheme(), "https" | "http")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(Error::invalid(
            "Use an http or https address without embedded credentials.",
        ));
    }
    let Some(host) = parsed.host() else {
        return Err(Error::invalid("The peer address must include a host."));
    };
    if parsed.scheme() == "http" && !is_loopback_or_private_host(&host) {
        return Err(Error::invalid(
            "Plain http is only allowed for loopback, LAN, or Tailscale addresses. Use https otherwise.",
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}

fn probe_timeout(origin: &str) -> Duration {
    let loopback = Url::parse(origin)
        .ok()
        .and_then(|url| {
            url.host().map(|host| match host {
                Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
                Host::Ipv4(ip) => ip.is_loopback(),
                Host::Ipv6(ip) => IpAddr::V6(ip).is_loopback(),
            })
        })
        .unwrap_or(false);
    if loopback {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(3)
    }
}

async fn probe_url(origin: &str, expected_env_id: &str) -> std::result::Result<(), String> {
    let client = Client::new(Options {
        timeout: Some(probe_timeout(origin)),
        ..Options::default()
    })
    .map_err(|error| error.to_string())?;
    let endpoint = format!(
        "{}/.well-known/t3/environment",
        origin.trim_end_matches('/')
    );
    let mut response = client
        .get(&endpoint)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "{origin} answered with HTTP {}.",
            response.status().as_u16()
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if body.len().saturating_add(chunk.len()) > 64 * 1024 {
            return Err(format!(
                "{origin} returned an unexpectedly large descriptor."
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|_| format!("{origin} did not answer as a valid Ice Code environment."))?;
    let reported = payload["environmentId"].as_str().unwrap_or_default();
    if reported != expected_env_id {
        return Err(format!(
            "{origin} answered as a different environment ({reported})."
        ));
    }
    Ok(())
}

async fn resolve_verified_url(
    urls: &[String],
    expected_env_id: &str,
) -> std::result::Result<String, String> {
    let mut last_error = String::from("No reachable URL for linked environment.");
    for url in urls {
        match probe_url(url, expected_env_id).await {
            Ok(()) => return Ok(url.clone()),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

pub(super) async fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    match name {
        "ice_environment_links" => list_links(context).await,
        "ice_environment_link" => request_link(context, tools::decode(arguments)?),
        "ice_environment_unlink" => unlink(context, tools::decode(arguments)?).await,
        "ice_thread_handoff" => propose_handoff(context, tools::decode(arguments)?),
        _ => Err(Error::invalid("Unknown Ice Code peer tool.")),
    }
}

async fn list_links(context: &Context<'_>) -> Result<Value> {
    context
        .service
        .read(|workspace| context.active_caller(workspace).map(|_| ()))??;
    let userdata = context.service.userdata().to_path_buf();
    let stored = load_all(&userdata)?;
    let mut links = Vec::with_capacity(stored.len());
    for record in stored {
        if is_expired(&record.expires_at) {
            links.push(json!({
                "environmentId": record.environment_id,
                "label": record.label,
                "status": "expired",
                "access": record.access,
                "expiresAt": record.expires_at,
                "lastError": record.last_error,
            }));
            continue;
        }
        let mut reachable = false;
        let mut last_error = record.last_error.clone();
        for url in &record.urls {
            match probe_url(url, &record.environment_id).await {
                Ok(()) => {
                    reachable = true;
                    last_error = None;
                    let now = timestamp();
                    update_outcome(&userdata, &record.environment_id, Some(&now), None);
                    break;
                }
                Err(error) => {
                    last_error = Some(error);
                }
            }
        }
        if !reachable {
            update_outcome(
                &userdata,
                &record.environment_id,
                None,
                last_error.as_deref(),
            );
        }
        links.push(json!({
            "environmentId": record.environment_id,
            "label": record.label,
            "status": if reachable { "reachable" } else { "unreachable" },
            "access": record.access,
            "expiresAt": record.expires_at,
            "lastError": last_error,
        }));
    }
    Ok(json!({
        "environmentId": context.service.environment().id.to_string(),
        "links": links,
        "notListed": NOT_LISTED_MESSAGE,
    }))
}

fn link_request_result(request: &LinkRequest) -> Value {
    match request.status {
        LinkRequestStatus::Pending => json!({
            "status": "pending",
            "turnItemId": request.id,
        }),
        LinkRequestStatus::Linked => json!({
            "status": "linked",
            "environmentId": request.linked_environment_id.as_deref().unwrap_or_default(),
            "label": request.linked_label.as_deref().unwrap_or_default(),
            "access": request.linked_access.as_deref().unwrap_or("approval-required"),
        }),
        LinkRequestStatus::Declined => json!({ "status": "declined" }),
        LinkRequestStatus::Cancelled => json!({ "status": "cancelled" }),
        LinkRequestStatus::Failed => json!({
            "status": "failed",
            "message": request.failure.as_deref().unwrap_or("The link request failed."),
        }),
    }
}

fn request_link(context: &Context<'_>, input: LinkInput) -> Result<Value> {
    context.can_write_environment()?;
    if input.url.is_some() && input.environment_id.is_some() {
        return Err(Error::invalid(
            "Pass either environmentId or url, not both. Pass neither to let the user pick the machine.",
        ));
    }
    let url = input.url.as_deref().map(validate_peer_url).transpose()?;
    let environment_id = input
        .environment_id
        .as_deref()
        .map(|value| tools::text(value, "environmentId", 128).map(str::to_owned))
        .transpose()?;
    let hint = input
        .hint
        .as_deref()
        .map(|value| tools::text(value, "hint", 200).map(str::to_owned))
        .transpose()?;
    let reason = input
        .reason
        .as_deref()
        .map(|value| tools::text(value, "reason", 2000).map(str::to_owned))
        .transpose()?
        .unwrap_or_default();
    let requested_access = input
        .requested_access
        .as_deref()
        .map(|value| {
            let value = value.trim();
            if VALID_ACCESS_LEVELS.contains(&value) {
                Ok(value.to_owned())
            } else {
                Err(Error::invalid("Invalid requestedAccess level."))
            }
        })
        .transpose()?;
    if let Some(target_id) = environment_id.as_deref() {
        if target_id == context.service.environment().id.to_string() {
            return Err(Error::invalid("This environment cannot link to itself."));
        }
        if let Some(link) = load_one(context.service.userdata(), target_id)?
            && !is_expired(&link.expires_at)
        {
            if let Some(key) = input.client_request_id.as_deref() {
                let item_id = link_card_id(context, key)?;
                let _ = context.service.edit(|workspace| {
                    context.active_caller(workspace)?;
                    if let Ok(thread) = workspace.thread_mut(&context.caller.thread_id) {
                        for run in &mut thread.runs {
                            if let Some(existing) = run.link_requests.iter_mut().find(|card| {
                                card.id == item_id && card.status == LinkRequestStatus::Pending
                            }) {
                                existing.status = LinkRequestStatus::Linked;
                                existing.linked_environment_id = Some(link.environment_id.clone());
                                existing.linked_label = Some(link.label.clone());
                                existing.linked_access = Some(link.access.clone());
                            }
                        }
                    }
                    Ok(())
                });
            }
            return Ok(json!({
                "status": "linked",
                "environmentId": link.environment_id,
                "label": link.label,
                "access": link.access,
            }));
        }
    }
    let turn_item_id = match input.client_request_id.as_deref() {
        Some(key) => link_card_id(context, key)?,
        None => format!(
            "link-request:{}:{}",
            context.caller.thread_id,
            Uuid::new_v4()
        ),
    };
    let existing = context.service.read(|workspace| -> io::Result<_> {
        let caller = context.active_caller(workspace)?;
        Ok(caller
            .runs
            .iter()
            .rev()
            .flat_map(|run| run.link_requests.iter())
            .find(|card| card.id == turn_item_id)
            .cloned())
    })??;
    if let Some(card) = existing {
        return Ok(link_request_result(&card));
    }
    let card = LinkRequest {
        id: turn_item_id.clone(),
        url,
        environment_id,
        hint,
        reason,
        requested_access,
        status: LinkRequestStatus::Pending,
        linked_environment_id: None,
        linked_label: None,
        linked_access: None,
        failure: None,
        created_at: timestamp(),
    };
    context.service.edit(|workspace| {
        context.active_caller(workspace)?;
        let thread = workspace.thread_mut(&context.caller.thread_id)?;
        let run = thread
            .runs
            .last_mut()
            .filter(|run| run.id == context.caller.run_id && run.status.is_active())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Asking to link an environment requires an active run.",
                )
            })?;
        run.link_requests.push(card);
        Ok(())
    })?;
    Ok(json!({
        "status": "pending",
        "turnItemId": turn_item_id,
    }))
}

fn link_card_id(context: &Context<'_>, client_request_id: &str) -> Result<String> {
    let key = threads::command_id(context, "link", Some(client_request_id))?;
    Ok(format!("link-request:{}:{key}", context.caller.thread_id))
}

async fn unlink(context: &Context<'_>, input: UnlinkInput) -> Result<Value> {
    context.can_write_environment()?;
    context
        .service
        .read(|workspace| context.active_caller(workspace).map(|_| ()))??;
    let environment_id = tools::text(&input.environment_id, "environmentId", 128)?.to_owned();
    let userdata = context.service.userdata().to_path_buf();
    let existing = load_one(&userdata, &environment_id)?;
    let mut ended_there = false;
    if let Some(ref record) = existing
        && !record.token.is_empty()
        && let Ok(verified_url) = resolve_verified_url(&record.urls, &record.environment_id).await
        && let Ok(client) = Client::new(Options {
            timeout: Some(probe_timeout(&verified_url)),
            ..Options::default()
        })
    {
        let logout = format!("{}/api/auth/logout", verified_url.trim_end_matches('/'));
        if let Ok(response) = client
            .request(Method::POST, &logout)
            .header("Authorization", format!("Bearer {}", record.token))
            .send()
            .await
            && response.status().is_success()
        {
            ended_there = true;
        }
    }
    let removed = if existing.is_some() {
        let db = open_db(&userdata)?;
        db.execute(
            "DELETE FROM peer_links WHERE environment_id = ?1",
            [&environment_id],
        )
        .map_err(io::Error::other)?
            > 0
    } else {
        false
    };
    Ok(json!({
        "environmentId": environment_id,
        "removed": removed,
        "endedThere": ended_there,
    }))
}

fn propose_handoff(context: &Context<'_>, input: HandoffInput) -> Result<Value> {
    let environment_id = input
        .environment_id
        .as_deref()
        .map(|value| tools::text(value, "environmentId", 128).map(str::to_owned))
        .transpose()?;
    let project_id = input
        .project_id
        .as_deref()
        .map(|value| tools::text(value, "projectId", 256).map(str::to_owned))
        .transpose()?;
    let continuation_prompt = input
        .continuation_prompt
        .as_deref()
        .map(|value| tools::text(value, "continuationPrompt", 120_000).map(str::to_owned))
        .transpose()?;
    if environment_id
        .as_deref()
        .is_some_and(|id| id == context.service.environment().id.to_string())
    {
        return Err(Error::invalid(
            "This thread is already in this environment.",
        ));
    }
    let label = environment_id
        .as_deref()
        .map(|id| load_one(context.service.userdata(), id))
        .transpose()?
        .flatten()
        .map(|link| link.label);
    let proposal = ThreadHandoffState {
        state: "proposed".into(),
        environment_id: environment_id.clone(),
        label: label.clone(),
        project_id,
        continuation_prompt,
        proposed_at: timestamp(),
        destination_thread_id: None,
        destination_link: None,
        failure: None,
    };
    context.service.edit(|workspace| {
        let caller = context.active_caller(workspace)?;
        if caller.is_subagent() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Subagent threads cannot be handed off directly.",
            ));
        }
        if caller
            .metadata
            .handoff
            .as_ref()
            .is_some_and(|handoff| matches!(handoff.state.as_str(), "moving" | "departed"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This thread is already moving or has moved to another environment.",
            ));
        }
        if pending_delegated(workspace, &caller.id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Background subagents are still working in this thread. Move it once they finish, or stop them.",
            ));
        }
        workspace.thread_mut(&context.caller.thread_id)?.metadata.handoff = Some(proposal);
        Ok(())
    })?;
    let destination = label
        .as_deref()
        .map(|name| format!(" to {name}"))
        .unwrap_or_default();
    Ok(json!({
        "state": "proposed",
        "environmentId": environment_id,
        "label": label,
        "message": format!(
            "The user was asked to confirm the move{destination} in a card. End your turn: the thread moves if they accept and stays here if they decline. Do not ask again."
        ),
    }))
}

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

fn link_mode_limit(access: &str) -> Option<PermissionMode> {
    match access {
        "read-only" | "approval-required" => Some(PermissionMode::Supervised),
        "auto-accept-edits" => Some(PermissionMode::AutoAcceptEdits),
        "auto" => Some(PermissionMode::Auto),
        "full-access" => Some(PermissionMode::FullAccess),
        _ => None,
    }
}

fn min_mode(left: PermissionMode, right: PermissionMode) -> PermissionMode {
    if tools::runtime_rank(left) <= tools::runtime_rank(right) {
        left
    } else {
        right
    }
}

fn format_mode_limit_header(mode: PermissionMode, interaction: InteractionMode) -> String {
    let runtime = match mode {
        PermissionMode::Supervised => "approval-required",
        PermissionMode::AutoAcceptEdits => "auto-accept-edits",
        PermissionMode::Auto => "auto",
        PermissionMode::FullAccess => "full-access",
    };
    let interaction = match interaction {
        InteractionMode::Plan => "plan",
        InteractionMode::Default => "default",
    };
    format!("{runtime}/{interaction}")
}

fn validate_and_clamp_modes(
    object: &mut serde_json::Map<String, Value>,
    effective_mode: PermissionMode,
    effective_interaction: InteractionMode,
    link: &PeerLinkRecord,
    clamp_defaults: bool,
) -> Result<()> {
    let explicit_runtime = object
        .get("runtimeMode")
        .and_then(Value::as_str)
        .filter(|mode| *mode != "inherit")
        .and_then(|mode| {
            serde_json::from_value::<PermissionMode>(Value::String(mode.to_owned())).ok()
        });
    if let Some(requested_mode) = explicit_runtime {
        let Some(link_limit) = link_mode_limit(&link.access) else {
            return Err(Error::code(
                "runtime_mode_escalation_denied",
                "Linked environment has an unrecognized access level.",
            ));
        };
        if link.access == "read-only"
            || tools::runtime_rank(requested_mode) > tools::runtime_rank(link_limit)
        {
            return Err(Error::code(
                "runtime_mode_escalation_denied",
                format!(
                    "Linked environment \"{}\" was linked with {} access, so work cannot run in that mode.",
                    link.label, link.access
                ),
            ));
        }
        if tools::runtime_rank(requested_mode) > tools::runtime_rank(effective_mode) {
            return Err(Error::code(
                "runtime_mode_escalation_denied",
                "The requested permission mode exceeds the calling thread's mode.",
            ));
        }
    } else if clamp_defaults {
        object.insert("runtimeMode".into(), json!(effective_mode));
    }

    let explicit_interaction = object
        .get("interactionMode")
        .and_then(Value::as_str)
        .filter(|mode| *mode != "inherit")
        .and_then(|mode| {
            serde_json::from_value::<InteractionMode>(Value::String(mode.to_owned())).ok()
        });
    if let Some(requested_interaction) = explicit_interaction {
        if effective_interaction == InteractionMode::Plan
            && requested_interaction == InteractionMode::Default
        {
            return Err(Error::code(
                "interaction_mode_escalation_denied",
                "The requested interaction mode exceeds the calling thread's mode.",
            ));
        }
    } else if clamp_defaults {
        object.insert("interactionMode".into(), json!(effective_interaction));
    }
    Ok(())
}

fn strip_delegate_target_env(arguments: &mut Value) {
    let Some(target) = arguments.get_mut("target") else {
        return;
    };
    match target {
        Value::Object(map) => {
            map.remove("environmentId");
        }
        Value::String(raw) => {
            if let Ok(mut parsed) = serde_json::from_str::<Value>(raw)
                && let Some(map) = parsed.as_object_mut()
            {
                map.remove("environmentId");
                if let Ok(serialized) = serde_json::to_string(&parsed) {
                    *raw = serialized;
                }
            }
        }
        _ => {}
    }
}

fn parse_mcp_response_body(content_type: Option<&str>, body: &[u8]) -> Result<Value> {
    let is_sse = content_type.is_some_and(|ct| ct.contains("text/event-stream"));
    if is_sse {
        let text = std::str::from_utf8(body)
            .map_err(|_| Error::code("orchestration_error", "Invalid UTF-8 SSE from peer."))?;
        let data: String = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("");
        serde_json::from_str(&data)
            .map_err(|_| Error::code("orchestration_error", "Invalid MCP SSE response from peer."))
    } else {
        serde_json::from_slice(body)
            .map_err(|_| Error::code("orchestration_error", "Invalid MCP response from peer."))
    }
}

async fn read_body_limited(
    response: &mut ice::http::Response,
    limit: usize,
) -> std::result::Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err("Peer MCP response exceeded size limit.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(super) async fn invoke_peer_tool(
    userdata: &Path,
    environment_id: &str,
    caller_mode: PermissionMode,
    caller_interaction: InteractionMode,
    tool_name: &str,
    mut arguments: Value,
) -> Result<Value> {
    let Some(link) = load_one(userdata, environment_id)? else {
        return Err(Error::denied("The requested environment is not linked."));
    };
    if is_expired(&link.expires_at) {
        return Err(Error::code(
            "environment_link_expired",
            format!(
                "The link to \"{}\" has expired. Link it again with ice_environment_link.",
                link.label
            ),
        ));
    }
    if link.access == "read-only" && !tools::is_read_only_tool(tool_name) {
        return Err(Error::denied(format!(
            "Linked environment \"{}\" was linked with read-only access.",
            link.label
        )));
    }
    let Some(link_limit) = link_mode_limit(&link.access) else {
        return Err(Error::code(
            "runtime_mode_escalation_denied",
            "Linked environment has an unrecognized access level.",
        ));
    };
    let effective_mode = min_mode(caller_mode, link_limit);
    let effective_interaction = caller_interaction;
    let accepts_top_modes = matches!(
        tool_name,
        "delegate_task" | "ice_thread_launch" | "ice_thread_import"
    );
    if let Some(object) = arguments.as_object_mut() {
        validate_and_clamp_modes(
            object,
            effective_mode,
            effective_interaction,
            &link,
            accepts_top_modes,
        )?;
        if tool_name == "create_threads"
            && let Some(items) = object.get_mut("threads").and_then(Value::as_array_mut)
        {
            for item in items {
                if let Some(item_obj) = item.as_object_mut() {
                    validate_and_clamp_modes(
                        item_obj,
                        effective_mode,
                        effective_interaction,
                        &link,
                        true,
                    )?;
                }
            }
        }
        object.remove("environmentId");
    }
    if tool_name == "delegate_task" {
        strip_delegate_target_env(&mut arguments);
    }

    // Verify peer environmentId BEFORE sending the Bearer token to any URL.
    let verified_url = match resolve_verified_url(&link.urls, environment_id).await {
        Ok(url) => url,
        Err(error) => {
            update_outcome(userdata, environment_id, None, Some(&error));
            return Err(Error::code("orchestration_error", error));
        }
    };

    let mode_limit_header = format_mode_limit_header(effective_mode, effective_interaction);
    let auth_header = format!("Bearer {}", link.token);
    let endpoint = format!("{}/mcp", verified_url.trim_end_matches('/'));

    // 1. MCP Streamable HTTP session handshake (supports both stateful and stateless Ice Code peers).
    let handshake_client = Client::new(Options {
        timeout: Some(probe_timeout(&verified_url)),
        ..Options::default()
    })?;
    let init_payload = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "ice-code-peer", "version": env!("CARGO_PKG_VERSION") },
        }
    });
    let init_response = handshake_client
        .request(Method::POST, &endpoint)
        .header("Authorization", &auth_header)
        .header("Accept", "application/json, text/event-stream")
        .header("Ice-Mode-Limit", &mode_limit_header)
        .json(&init_payload)
        .send()
        .await
        .map_err(|error| {
            let msg = format!(
                "The linked environment did not start an MCP session ({error}). The call did not run there."
            );
            update_outcome(userdata, environment_id, None, Some(&msg));
            Error::code("orchestration_error", msg)
        })?;
    if !init_response.status().is_success() {
        let status = init_response.status().as_u16();
        let (code, msg) = if status == 401 {
            (
                "capability_denied",
                "The linked environment no longer accepts this link. It may have been revoked there; link it again."
                    .to_owned(),
            )
        } else {
            (
                "orchestration_error",
                format!(
                    "The linked environment refused to start an MCP session (HTTP {status}). The call did not run there."
                ),
            )
        };
        update_outcome(userdata, environment_id, None, Some(&msg));
        return Err(Error::code(code, msg));
    }
    let session_id = init_response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let mut notify_req = handshake_client
        .request(Method::POST, &endpoint)
        .header("Authorization", &auth_header)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION)
        .header("Ice-Mode-Limit", &mode_limit_header);
    if let Some(ref sid) = session_id {
        notify_req = notify_req.header("Mcp-Session-Id", sid);
    }
    let notify_response = notify_req
        .json(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        }))
        .send()
        .await
        .map_err(|error| {
            let msg = format!(
                "Failed to complete MCP session initialization ({error}). The call did not run there."
            );
            update_outcome(userdata, environment_id, None, Some(&msg));
            Error::code("orchestration_error", msg)
        })?;
    if notify_response.status().as_u16() >= 500 {
        let msg = format!(
            "The linked environment returned HTTP {} during MCP initialization. The call did not run there.",
            notify_response.status().as_u16()
        );
        update_outcome(userdata, environment_id, None, Some(&msg));
        return Err(Error::code("orchestration_error", msg));
    }

    // 2. Send tools/call ONCE to the verified URL; never replay across fallback URLs once sent.
    let call_client = Client::new(Options {
        timeout: Some(Duration::from_secs(60)),
        ..Options::default()
    })?;
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
        }
    });
    let mut call_req = call_client
        .request(Method::POST, &endpoint)
        .header("Authorization", &auth_header)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION)
        .header("Ice-Mode-Limit", &mode_limit_header);
    if let Some(ref sid) = session_id {
        call_req = call_req.header("Mcp-Session-Id", sid);
    }
    let mut response = call_req.json(&payload).send().await.map_err(|error| {
        let msg = format!(
            "The connection to the linked environment dropped before its reply arrived ({error}). The call may still have run there; check before repeating a write."
        );
        update_outcome(userdata, environment_id, None, Some(&msg));
        Error::code("orchestration_error", msg)
    })?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let (code, msg) = if status == 401 {
            (
                "capability_denied",
                "The linked environment no longer accepts this link. It may have been revoked there; link it again."
                    .to_owned(),
            )
        } else {
            (
                "orchestration_error",
                format!(
                    "{verified_url} returned HTTP {status}. The call may still have run there; check before repeating a write."
                ),
            )
        };
        update_outcome(userdata, environment_id, None, Some(&msg));
        return Err(Error::code(code, msg));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = read_body_limited(&mut response, 8 * 1024 * 1024)
        .await
        .map_err(|error| {
            update_outcome(userdata, environment_id, None, Some(&error));
            Error::code("orchestration_error", error)
        })?;
    let reply = parse_mcp_response_body(content_type.as_deref(), &body)?;
    if let Some(rpc_error) = reply.get("error") {
        let message = rpc_error["message"]
            .as_str()
            .unwrap_or("Linked environment rejected the MCP request.");
        return Err(Error::code("orchestration_error", message));
    }
    let result = &reply["result"];
    let now = timestamp();
    update_outcome(userdata, environment_id, Some(&now), None);
    if result["isError"] == true {
        let structured = &result["structuredContent"];
        let code = match structured["code"].as_str() {
            Some("invalid_request") => "invalid_request",
            Some("capability_denied") => "capability_denied",
            Some("runtime_mode_escalation_denied") => "runtime_mode_escalation_denied",
            Some("interaction_mode_escalation_denied") => "interaction_mode_escalation_denied",
            Some("provider_unavailable") => "provider_unavailable",
            Some("model_unavailable") => "model_unavailable",
            Some("task_not_found") => "task_not_found",
            Some("environment_link_expired") => "environment_link_expired",
            _ => "orchestration_error",
        };
        let message = structured["message"]
            .as_str()
            .or_else(|| result["content"][0]["text"].as_str())
            .unwrap_or("Linked environment tool failed.")
            .to_owned();
        return Err(Error::code(code, message));
    }
    if !result["structuredContent"].is_null() {
        return Ok(result["structuredContent"].clone());
    }
    if let Some(text) = result["content"][0]["text"].as_str()
        && let Ok(parsed) = serde_json::from_str::<Value>(text)
    {
        return Ok(parsed);
    }
    Ok(result.clone())
}

pub(super) async fn forward_call(
    context: &Context<'_>,
    environment_id: &str,
    tool_name: &str,
    arguments: Value,
) -> Result<Value> {
    let caller_mode = context
        .caller
        .options
        .permissions
        .unwrap_or(PermissionMode::AutoAcceptEdits);
    let caller_interaction = context.caller.options.interaction_mode;
    invoke_peer_tool(
        context.service.userdata(),
        environment_id,
        caller_mode,
        caller_interaction,
        tool_name,
        arguments,
    )
    .await
}

/// User decision on an agent's pending `ice_environment_link` confirmation card.
#[derive(Clone, Debug)]
pub enum LinkDecision {
    Link {
        address: String,
        credential: String,
        access: Option<String>,
    },
    Decline,
}

/// User decision on an agent's pending `ice_thread_handoff` confirmation card.
#[derive(Clone, Debug)]
pub enum HandoffDecision {
    Accept {
        environment_id: Option<String>,
        project_id: Option<String>,
    },
    Decline,
}

fn parse_pairing_input(address: &str, credential: &str) -> io::Result<(String, String)> {
    let raw_addr = address.trim();
    let raw_cred = credential.trim();
    if raw_addr.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter the peer environment URL or pairing link.",
        ));
    }
    let parsed = Url::parse(raw_addr).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "That address is not a valid http or https URL.",
        )
    })?;
    let token = if !raw_cred.is_empty() {
        raw_cred.to_owned()
    } else if let Some(tok) = parsed.fragment().and_then(|frag| {
        frag.split('&')
            .find_map(|pair| pair.strip_prefix("token="))
            .map(str::to_owned)
    }) {
        tok
    } else if let Some(tok) = parsed
        .query_pairs()
        .find_map(|(k, v)| (k == "token").then(|| v.into_owned()))
    {
        tok
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter the pairing code (or paste the full pairing link including #token=...).",
        ));
    };
    let origin = validate_peer_url(&parsed.origin().ascii_serialization())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.into_message()))?;
    Ok((origin, token))
}

async fn fetch_descriptor(origin: &str) -> io::Result<(String, String)> {
    let client = Client::new(Options {
        timeout: Some(probe_timeout(origin)),
        ..Options::default()
    })?;
    let endpoint = format!(
        "{}/.well-known/t3/environment",
        origin.trim_end_matches('/')
    );
    let mut response = client.get(&endpoint).send().await?;
    if !response.status().is_success() {
        return Err(io::Error::other(format!(
            "{origin} answered with HTTP {}.",
            response.status().as_u16()
        )));
    }
    let body = read_body_limited(&mut response, 64 * 1024)
        .await
        .map_err(io::Error::other)?;
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|_| io::Error::other(format!("{origin} is not a valid Ice Code environment.")))?;
    let env_id = payload["environmentId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::other("Peer descriptor did not include environmentId."))?
        .to_owned();
    let label = payload["label"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&env_id)
        .to_owned();
    Ok((env_id, label))
}

fn access_for_permissions(permissions: &[String], requested: Option<&str>) -> String {
    let has = |scope: &str| permissions.iter().any(|s| s == scope);
    let max_access = if !has("orchestration:operate") {
        "read-only"
    } else if has("environment:maintain") && has("terminal:operate") && has("filesystem:write") {
        "full-access"
    } else if has("filesystem:write") {
        "auto-accept-edits"
    } else {
        "approval-required"
    };
    let rank = |access: &str| match access {
        "read-only" => 0,
        "approval-required" => 1,
        "auto-accept-edits" => 2,
        "auto" => 3,
        "full-access" => 4,
        _ => 1,
    };
    match requested.filter(|r| VALID_ACCESS_LEVELS.contains(r)) {
        Some(req) if rank(req) <= rank(max_access) => req.to_owned(),
        _ => max_access.to_owned(),
    }
}

async fn notify_thread_message(
    service: &Arc<Orchestration>,
    thread_id: &str,
    message_id: String,
    text: String,
) {
    let options = service
        .read(|ws| {
            ws.threads
                .get(thread_id)
                .map(|thread| crate::orchestration::transfer::thread_options(thread))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let prompt = crate::orchestration::Prompt {
        id: message_id,
        text,
        attachments: Vec::new(),
        model: None,
        options,
        output_schema: None,
    };
    let _ = service
        .deliver(
            thread_id,
            prompt,
            crate::orchestration::DeliveryMode::Queue,
            false,
            |_| Ok(()),
        )
        .await;
}

pub(crate) async fn resolve_link_request(
    service: &Arc<Orchestration>,
    thread_id: &str,
    request_id: &str,
    decision: LinkDecision,
) -> io::Result<()> {
    let card = service.read(|workspace| -> io::Result<LinkRequest> {
        let thread = workspace
            .threads
            .get(thread_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The thread was not found."))?;
        thread
            .runs
            .iter()
            .rev()
            .flat_map(|run| run.link_requests.iter())
            .find(|card| card.id == request_id && card.status == LinkRequestStatus::Pending)
            .cloned()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The link request is no longer pending.",
                )
            })
    })??;

    match decision {
        LinkDecision::Decline => {
            service.edit(|workspace| {
                let thread = workspace.thread_mut(thread_id)?;
                for run in thread.runs.iter_mut().rev() {
                    if let Some(existing) = run
                        .link_requests
                        .iter_mut()
                        .find(|r| r.id == request_id && r.status == LinkRequestStatus::Pending)
                    {
                        existing.status = LinkRequestStatus::Declined;
                        return Ok(());
                    }
                }
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The link request is no longer pending.",
                ))
            })?;
            notify_thread_message(
                service,
                thread_id,
                format!("link-result:{request_id}:declined"),
                "The user declined the environment link request.".into(),
            )
            .await;
            Ok(())
        }
        LinkDecision::Link {
            address,
            credential,
            access,
        } => {
            let (origin, token) = parse_pairing_input(&address, &credential)?;
            let (env_id, label) = fetch_descriptor(&origin).await?;
            if env_id == service.environment().id.to_string() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "This environment cannot link to itself.",
                ));
            }
            if let Some(expected_id) = card.environment_id.as_deref()
                && expected_id != env_id
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{origin} belongs to environment {env_id}, not the requested {expected_id}."
                    ),
                ));
            }

            let client = Client::new(Options {
                timeout: Some(probe_timeout(&origin)),
                ..Options::default()
            })?;
            let exchange_url = format!("{}/api/auth/browser-session", origin.trim_end_matches('/'));
            let mut response = client
                .request(Method::POST, &exchange_url)
                .json(&json!({ "credential": token }))
                .send()
                .await?;
            if !response.status().is_success() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Peer rejected the pairing code (HTTP {}).",
                        response.status().as_u16()
                    ),
                ));
            }
            let bearer = response
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|val| val.to_str().ok())
                .find_map(|cookie| {
                    let pair = cookie.split(';').next()?.trim();
                    let (name, value) = pair.split_once('=')?;
                    name.starts_with("ice_session_")
                        .then(|| value.trim().to_owned())
                })
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    io::Error::other("Peer did not return a session credential cookie.")
                })?;
            let body = read_body_limited(&mut response, 64 * 1024)
                .await
                .map_err(io::Error::other)?;
            let session_info: Value = serde_json::from_slice(&body)
                .map_err(|_| io::Error::other("Invalid session response from peer."))?;
            let permissions: Vec<String> = session_info["permissions"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let expires_at = session_info["expiresAt"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    (OffsetDateTime::now_utc() + time::Duration::hours(12))
                        .format(&Rfc3339)
                        .unwrap_or_else(|_| timestamp())
                });
            let requested = access.as_deref().or(card.requested_access.as_deref());
            let granted_access = access_for_permissions(&permissions, requested);
            let now = timestamp();
            save_link(
                service.userdata(),
                &PeerLinkRecord {
                    environment_id: env_id.clone(),
                    label: label.clone(),
                    urls: vec![origin],
                    access: granted_access.clone(),
                    token: bearer,
                    linked_at: now.clone(),
                    expires_at,
                    last_reached_at: Some(now),
                    last_error: None,
                },
            )?;
            service.edit(|workspace| {
                let thread = workspace.thread_mut(thread_id)?;
                for run in thread.runs.iter_mut().rev() {
                    if let Some(existing) = run
                        .link_requests
                        .iter_mut()
                        .find(|r| r.id == request_id && r.status == LinkRequestStatus::Pending)
                    {
                        existing.status = LinkRequestStatus::Linked;
                        existing.linked_environment_id = Some(env_id.clone());
                        existing.linked_label = Some(label.clone());
                        existing.linked_access = Some(granted_access.clone());
                        return Ok(());
                    }
                }
                Ok(())
            })?;
            notify_thread_message(
                service,
                thread_id,
                format!("link-result:{request_id}:linked"),
                format!(
                    "Linked environment \"{label}\" (environmentId: {env_id}) with {granted_access} access. You can continue using Ice Code tools with this environmentId."
                ),
            )
            .await;
            Ok(())
        }
    }
}

struct PreparedBundle {
    bytes: Vec<u8>,
    branch: Option<String>,
    tip: String,
    snapshot: String,
}

fn build_handoff_bundle(checkout: &Path, handoff_id: &str) -> io::Result<Option<PreparedBundle>> {
    use crate::local::repository;

    let Ok(tip_bytes) = repository::checked(checkout, &["rev-parse", "--verify", "HEAD"]) else {
        return Ok(None);
    };
    let tip = String::from_utf8(tip_bytes)
        .map_err(io::Error::other)?
        .trim()
        .to_owned();
    let branch = repository::current_branch(checkout);
    let status = String::from_utf8(repository::checked(checkout, &["status", "--porcelain"])?)
        .map_err(io::Error::other)?;
    let snapshot = if status.trim().is_empty() {
        tip.clone()
    } else {
        let temp_dir = tempfile::tempdir()?;
        let index_path = temp_dir.path().join("index");
        let run_with_index = |args: &[&str]| -> io::Result<String> {
            let output = std::process::Command::new("git")
                .current_dir(checkout)
                .env("GIT_INDEX_FILE", &index_path)
                .args(args)
                .output()?;
            if !output.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                ));
            }
            String::from_utf8(output.stdout).map_err(io::Error::other)
        };
        run_with_index(&["read-tree", &tip])?;
        run_with_index(&["add", "-A"])?;
        let tree = run_with_index(&["write-tree"])?.trim().to_owned();
        let commit_output = std::process::Command::new("git")
            .current_dir(checkout)
            .env("GIT_AUTHOR_NAME", "Ice Code")
            .env("GIT_AUTHOR_EMAIL", "handoff@icecode.local")
            .env("GIT_COMMITTER_NAME", "Ice Code")
            .env("GIT_COMMITTER_EMAIL", "handoff@icecode.local")
            .args([
                "commit-tree",
                &tree,
                "-p",
                &tip,
                "-m",
                "Ice Code handoff snapshot",
            ])
            .output()?;
        if !commit_output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&commit_output.stderr)
                    .trim()
                    .to_owned(),
            ));
        }
        String::from_utf8(commit_output.stdout)
            .map_err(io::Error::other)?
            .trim()
            .to_owned()
    };

    let temp_dir = tempfile::tempdir()?;
    let bundle_file = temp_dir.path().join("handoff.bundle");
    let bundle_str = bundle_file
        .to_str()
        .ok_or_else(|| io::Error::other("Temporary bundle path must be UTF-8."))?;
    let temp_ref = format!("refs/ice-handoff/{handoff_id}");
    repository::checked(checkout, &["update-ref", &temp_ref, &snapshot])?;
    let created = repository::checked(checkout, &["bundle", "create", bundle_str, &temp_ref]);
    let _ = repository::checked(checkout, &["update-ref", "-d", &temp_ref]);
    created?;
    let bytes = std::fs::read(&bundle_file)?;
    Ok(Some(PreparedBundle {
        bytes,
        branch,
        tip,
        snapshot,
    }))
}

async fn upload_bundle_to_peer(origin: &str, token: &str, bytes: Vec<u8>) -> io::Result<Uuid> {
    let client = Client::new(Options {
        timeout: Some(Duration::from_secs(60)),
        ..Options::default()
    })?;
    let url = format!(
        "{}/api/orchestration/attachments?name=handoff.bundle&mimeType=application%2Foctet-stream&type=file&sizeBytes={}",
        origin.trim_end_matches('/'),
        bytes.len()
    );
    let mut response = client
        .request(Method::POST, &url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/octet-stream")
        .body(bytes)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(io::Error::other(format!(
            "Peer rejected handoff bundle upload (HTTP {}).",
            response.status().as_u16()
        )));
    }
    let body = read_body_limited(&mut response, 64 * 1024)
        .await
        .map_err(io::Error::other)?;
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|_| io::Error::other("Invalid bundle upload response from peer."))?;
    payload["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| io::Error::other("Peer upload response did not include an attachment id."))
}

pub(crate) async fn resolve_thread_handoff(
    service: &Arc<Orchestration>,
    thread_id: &str,
    decision: HandoffDecision,
) -> io::Result<()> {
    match decision {
        HandoffDecision::Decline => {
            service.edit(|workspace| {
                let thread = workspace.thread_mut(thread_id)?;
                if thread
                    .metadata
                    .handoff
                    .as_ref()
                    .is_some_and(|h| h.state == "proposed")
                {
                    thread.metadata.handoff = None;
                }
                Ok(())
            })?;
            Ok(())
        }
        HandoffDecision::Accept {
            environment_id,
            project_id,
        } => {
            let userdata = service.userdata().to_path_buf();
            let ((thread, checkout_dir, project_title, proposal), _) =
                service.edit(|workspace| {
                    let thread = workspace.threads.get(thread_id).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::NotFound, "The thread was not found.")
                    })?;
                    let proposal = thread
                        .metadata
                        .handoff
                        .clone()
                        .filter(|h| h.state == "proposed")
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "This thread does not have a pending handoff proposal.",
                            )
                        })?;
                    if thread.runs.last().is_some_and(|run| run.status.is_active()) {
                        return Err(io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "Wait for the active turn to finish before moving this thread.",
                        ));
                    }
                    if pending_delegated(workspace, thread_id) {
                        return Err(io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "Background subagents are still working in this thread.",
                        ));
                    }
                    let project = workspace.projects.get(&thread.project_id).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::NotFound, "The project was not found.")
                    })?;
                    let checkout_dir = thread
                        .metadata
                        .worktree_path
                        .clone()
                        .unwrap_or_else(|| project.root.clone());
                    let project_title = project.title.clone();
                    let snapshot = thread.clone();
                    if let Some(h) = workspace.thread_mut(thread_id)?.metadata.handoff.as_mut() {
                        h.state = "moving".into();
                        h.failure = None;
                    }
                    Ok((snapshot, checkout_dir, project_title, proposal))
                })?;

            let result: io::Result<(String, String, String)> = async {
                let target_env_id = environment_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| proposal.environment_id.clone())
                    .or_else(|| {
                        let valid: Vec<_> = load_all(&userdata)
                            .ok()?
                            .into_iter()
                            .filter(|l| !is_expired(&l.expires_at))
                            .collect();
                        (valid.len() == 1).then(|| valid[0].environment_id.clone())
                    })
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "Specify the target linked environment ID to move this thread.",
                        )
                    })?;
                let link = load_one(&userdata, &target_env_id)?.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "The target environment is not linked.",
                    )
                })?;
                if is_expired(&link.expires_at) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("The link to \"{}\" has expired.", link.label),
                    ));
                }
                let verified_url = resolve_verified_url(&link.urls, &target_env_id)
                    .await
                    .map_err(io::Error::other)?;
                let options = crate::orchestration::transfer::thread_options(&thread);
                let caller_mode = options.permissions.unwrap_or(PermissionMode::AutoAcceptEdits);
                let caller_interaction = options.interaction_mode;

                // Resolve target projectId on peer.
                let target_project_id = if let Some(pid) = project_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| proposal.project_id.clone())
                {
                    pid
                } else {
                    let listed = invoke_peer_tool(
                        &userdata,
                        &target_env_id,
                        caller_mode,
                        caller_interaction,
                        "ice_project_list",
                        json!({}),
                    )
                    .await
                    .map_err(|e| io::Error::other(e.into_message()))?;
                    let projects = listed["projects"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    projects
                        .iter()
                        .find(|p| {
                            p["title"]
                                .as_str()
                                .is_some_and(|t| t.eq_ignore_ascii_case(&project_title))
                        })
                        .or_else(|| (projects.len() == 1).then(|| &projects[0]))
                        .and_then(|p| {
                            p["id"]
                                .as_str()
                                .or_else(|| p["projectId"].as_str())
                                .map(str::to_owned)
                        })
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "Specify the destination projectId on the target environment.",
                            )
                        })?
                };

                // Resolve an available model on the peer.
                let caps = invoke_peer_tool(
                    &userdata,
                    &target_env_id,
                    caller_mode,
                    caller_interaction,
                    "orchestrator_capabilities",
                    json!({}),
                )
                .await
                .map_err(|e| io::Error::other(e.into_message()))?;
                let model_selection = caps["providers"]
                    .as_array()
                    .and_then(|providers| {
                        // Prefer matching instance+model if available there.
                        let exact = providers.iter().find_map(|p| {
                            if p["available"] != true {
                                return None;
                            }
                            let inst = p["providerInstanceId"].as_str()?;
                            let has_model = p["models"]
                                .as_array()?
                                .iter()
                                .any(|m| m["slug"].as_str() == Some(thread.model.model.as_str()));
                            (inst == thread.model.instance_id && has_model).then(|| {
                                json!({
                                    "instanceId": inst,
                                    "model": thread.model.model,
                                })
                            })
                        });
                        exact.or_else(|| {
                            providers.iter().find_map(|p| {
                                if p["available"] != true {
                                    return None;
                                }
                                let inst = p["providerInstanceId"].as_str()?;
                                let slug = p["models"].as_array()?.first()?["slug"].as_str()?;
                                Some(json!({
                                    "instanceId": inst,
                                    "model": slug,
                                }))
                            })
                        })
                    })
                    .unwrap_or_else(|| {
                        json!({
                            "instanceId": thread.model.instance_id,
                            "model": thread.model.model,
                        })
                    });

                let handoff_id = Uuid::new_v4().to_string();
                let bundle_payload = {
                    let dir = checkout_dir.clone();
                    let hid = handoff_id.clone();
                    let prepared = tokio::task::spawn_blocking(move || {
                        build_handoff_bundle(&dir, &hid)
                    })
                    .await
                    .map_err(io::Error::other)??;
                    if let Some(prepared) = prepared {
                        let attachment_id =
                            upload_bundle_to_peer(&verified_url, &link.token, prepared.bytes)
                                .await?;
                        Some(json!({
                            "attachmentId": attachment_id,
                            "branch": prepared.branch,
                            "tip": prepared.tip,
                            "snapshot": prepared.snapshot,
                        }))
                    } else {
                        None
                    }
                };

                let mut messages = Vec::new();
                for run in thread.local_runs() {
                    if !run.prompt.is_empty() {
                        messages.push(json!({
                            "role": "user",
                            "text": run.prompt,
                            "createdAt": run.requested_at,
                        }));
                    }
                    for reply in &run.replies {
                        if !reply.text.is_empty() {
                            messages.push(json!({
                                "role": "assistant",
                                "text": reply.text,
                                "createdAt": reply.created_at,
                            }));
                        }
                    }
                }
                let continuation = proposal.continuation_prompt.clone().unwrap_or_else(|| {
                    "This thread was just moved here from another machine, with its conversation and its uncommitted work. Continue where it left off.".into()
                });
                let mut import_args = json!({
                    "source": {
                        "environmentId": service.environment().id.to_string(),
                        "threadId": thread.id,
                        "handoffId": handoff_id,
                    },
                    "projectId": target_project_id,
                    "title": thread.title,
                    "modelSelection": model_selection,
                    "messages": messages,
                    "continuationPrompt": continuation,
                });
                if let Some(bundle) = bundle_payload {
                    import_args["bundle"] = bundle;
                }
                let imported = invoke_peer_tool(
                    &userdata,
                    &target_env_id,
                    caller_mode,
                    caller_interaction,
                    "ice_thread_import",
                    import_args,
                )
                .await
                .map_err(|e| io::Error::other(e.into_message()))?;
                let dest_thread_id = imported["threadId"]
                    .as_str()
                    .ok_or_else(|| io::Error::other("Peer import did not return threadId."))?
                    .to_owned();
                Ok((target_env_id, link.label, dest_thread_id))
            }
            .await;

            match result {
                Ok((target_env_id, target_label, dest_thread_id)) => {
                    let dest_link = format!("ice-thread://v1/{target_env_id}/{dest_thread_id}");
                    service.edit(|workspace| {
                        if let Some(h) = workspace.thread_mut(thread_id)?.metadata.handoff.as_mut()
                        {
                            h.state = "departed".into();
                            h.environment_id = Some(target_env_id.clone());
                            h.label = Some(target_label.clone());
                            h.destination_thread_id = Some(dest_thread_id.clone());
                            h.destination_link = Some(dest_link.clone());
                            h.failure = None;
                        }
                        Ok(())
                    })?;
                    Ok(())
                }
                Err(error) => {
                    let message = error.to_string();
                    let _ = service.edit(|workspace| {
                        if let Some(h) = workspace.thread_mut(thread_id)?.metadata.handoff.as_mut()
                        {
                            h.state = "proposed".into();
                            h.failure = Some(message.clone());
                        }
                        Ok(())
                    });
                    Err(error)
                }
            }
        }
    }
}
