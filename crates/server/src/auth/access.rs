use super::*;
use std::sync::Arc;

pub(crate) fn routes(config: &mut web::ServiceConfig) {
    config
        .route("/api/auth/pairing-token", web::post().to(create))
        .route(
            "/api/auth/pairing-links/revoke",
            web::post().to(revoke_link),
        )
        .route("/api/auth/clients/revoke", web::post().to(revoke_client))
        .route(
            "/api/auth/clients/revoke-others",
            web::post().to(revoke_others),
        );
}

fn manage(request: &HttpRequest, state: &ServerState) -> actix_web::Result<Client> {
    let client = state
        .auth
        .browser(request)?
        .ok_or_else(|| actix_web::error::ErrorUnauthorized("Session credential required"))?;
    if !client.allows("access:write") {
        return Err(actix_web::error::ErrorForbidden(
            "Permission required: access:write",
        ));
    }
    Ok(client)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkRequest {
    #[serde(rename = "environmentIds")]
    environment_ids: Option<Vec<Uuid>>,
    #[serde(default, rename = "sessionDays")]
    session_days: SessionLifetime,
    #[serde(default)]
    label: String,
    #[serde(default = "standard_scopes")]
    scopes: Vec<String>,
}

async fn create(
    request: HttpRequest,
    state: web::Data<ServerState>,
    input: web::Json<LinkRequest>,
) -> actix_web::Result<HttpResponse> {
    let caller = state
        .auth
        .browser(&request)?
        .ok_or_else(|| actix_web::error::ErrorUnauthorized("Pairing required"))?;
    if !caller.allows("access:write") {
        return Err(actix_web::error::ErrorForbidden(
            "Permission required: access:write",
        ));
    }
    if let Some(scope) = input.scopes.iter().find(|scope| !caller.allows(scope)) {
        return Err(actix_web::error::ErrorForbidden(format!(
            "Permission required: {scope}"
        )));
    }
    let local = state.orchestration.environment();
    let selected = state
        .auth
        .selected(&caller.id)
        .map_err(ErrorInternalServerError)?
        .unwrap_or(local.id);
    let allowed = state
        .auth
        .environments(&caller.id, local)
        .map_err(ErrorInternalServerError)?;
    let ids = input
        .environment_ids
        .as_deref()
        .unwrap_or(std::slice::from_ref(&selected));
    if ids.is_empty() || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len() {
        return Err(actix_web::error::ErrorBadRequest(
            "Select one or more distinct environments",
        ));
    }
    let mut choices = Vec::new();
    for id in ids {
        let env = allowed.iter().find(|env| env.id == *id).ok_or_else(|| {
            actix_web::error::ErrorForbidden("Environment is outside this link's scope")
        })?;
        if *id != local.id && !state.destinations.online(*id) {
            return Err(actix_web::error::ErrorServiceUnavailable(
                "Selected environment is offline",
            ));
        }
        choices.push(env.clone());
    }
    let first = choices[0].id;
    let token = Uuid::new_v4();
    let link = state
        .auth
        .issue_for(
            token,
            &input.label,
            &input.scopes,
            &choices,
            (first != local.id).then_some(first),
            input.session_days,
        )
        .map_err(|err| {
            if err.kind() == io::ErrorKind::InvalidInput {
                actix_web::error::ErrorBadRequest(err)
            } else {
                ErrorInternalServerError(err)
            }
        })?;
    let mut body = json!({
        "id": link.id,
        "credential": token.to_string(),
        "expiresAt": iso_time(link.expires).map_err(ErrorInternalServerError)?
    });
    if !link.label.is_empty() {
        body["label"] = json!(link.label);
    }
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(body))
}

#[derive(Deserialize)]
struct LinkId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionId {
    session_id: String,
}

async fn revoke_link(
    req: HttpRequest,
    state: web::Data<ServerState>,
    input: web::Json<LinkId>,
) -> actix_web::Result<HttpResponse> {
    let caller = manage(&req, &state)?;
    let count = state
        .auth
        .revoke_managed(
            &caller.id,
            state.orchestration.environment(),
            Some(&input.id),
            true,
        )
        .map_err(ErrorInternalServerError)?;
    Ok(HttpResponse::Ok().json(json!({"revoked": count != 0})))
}

async fn revoke_client(
    req: HttpRequest,
    state: web::Data<ServerState>,
    input: web::Json<SessionId>,
) -> actix_web::Result<HttpResponse> {
    let caller = manage(&req, &state)?;
    if caller.id == input.session_id {
        return Err(actix_web::error::ErrorForbidden(
            "Cannot revoke the current session",
        ));
    }
    let count = state
        .auth
        .revoke_managed(
            &caller.id,
            state.orchestration.environment(),
            Some(&input.session_id),
            false,
        )
        .map_err(ErrorInternalServerError)?;
    Ok(HttpResponse::Ok().json(json!({"revoked": count != 0})))
}

async fn revoke_others(
    req: HttpRequest,
    state: web::Data<ServerState>,
) -> actix_web::Result<HttpResponse> {
    let caller = manage(&req, &state)?;
    let count = state
        .auth
        .revoke_managed(&caller.id, state.orchestration.environment(), None, false)
        .map_err(ErrorInternalServerError)?;
    Ok(HttpResponse::Ok().json(json!({"revokedCount":count})))
}

pub(crate) struct ConnectionGuard {
    auth: Arc<BrowserAuth>,
    id: String,
}

impl BrowserAuth {
    pub(crate) fn connected(self: &Arc<Self>, id: &str) -> io::Result<ConnectionGuard> {
        self.lock()?
            .execute(
                "INSERT INTO connections VALUES (?1,1,unixepoch())
             ON CONFLICT(id) DO UPDATE SET sockets=sockets+1,last_connected=unixepoch()",
                [id],
            )
            .map_err(io::Error::other)?;
        self.changed();
        Ok(ConnectionGuard {
            auth: self.clone(),
            id: id.to_owned(),
        })
    }

    fn revoke_managed(
        &self,
        current: &str,
        local: &ice::environment::EnvironmentIdentity,
        target: Option<&str>,
        pending: bool,
    ) -> io::Result<usize> {
        let ids = self.managed_ids(current, local)?;
        let mut db = self.lock()?;
        let transaction = db.transaction().map_err(io::Error::other)?;
        let mut removed = 0;
        for id in ids {
            if id == current || target.is_some_and(|target| target != id) {
                continue;
            }
            removed += transaction
                .execute(
                    "DELETE FROM credentials WHERE id = ?1 AND pending = ?2",
                    params![id, pending],
                )
                .map_err(io::Error::other)?;
        }
        transaction.commit().map_err(io::Error::other)?;
        if removed > 0 {
            self.changed();
        }
        Ok(removed)
    }

    pub(crate) fn snapshot(
        &self,
        current: &str,
        local: &ice::environment::EnvironmentIdentity,
    ) -> io::Result<Value> {
        let visible = self.managed_ids(current, local)?;
        let db = self.lock()?;
        let mut rows = db
            .prepare(
                "SELECT c.id,label,scopes,peer,pending,expires,COALESCE(sockets,0)>0,last_connected,session_seconds
             FROM credentials c LEFT JOIN connections ON c.id=connections.id
             WHERE expires>unixepoch() ORDER BY c.rowid DESC",
            )
            .map_err(io::Error::other)?;
        let rows = rows
            .query_map([], |row| {
                Ok((
                    read_client(row)?,
                    row.get::<_, bool>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })
            .map_err(io::Error::other)?;
        let mut links = Vec::new();
        let mut clients = Vec::new();
        for row in rows {
            let (client, connected, last_connected, session_seconds) =
                row.map_err(io::Error::other)?;
            if !visible.contains(&client.id) {
                continue;
            }
            let mut item = json!({"subject":"one-time-token","permissions":client.scopes,
                "scopes":client.legacy_scopes(),"expiresAt":iso_time(client.expires)?});
            if client.pending {
                item["id"] = json!(client.id);
                item["createdAt"] = json!(iso_time(client.expires - LINK_SECONDS)?);
                if !client.label.is_empty() {
                    item["label"] = json!(client.label);
                }
                links.push(item);
            } else {
                item["sessionId"] = json!(client.id);
                item["current"] = json!(client.id == current);
                item["method"] = json!(SESSION_METHOD);
                item["client"] = json!({"label":client.label, "deviceType":"unknown"});
                if !client.peer.is_empty() {
                    item["client"]["ipAddress"] = json!(client.peer);
                }
                item["issuedAt"] = json!(iso_time(client.expires - session_seconds)?);
                item["lastConnectedAt"] = json!(last_connected.map(iso_time).transpose()?);
                item["connected"] = json!(connected);
                clients.push(item);
            }
        }
        Ok(
            json!({"version":1,"revision":*self.changes.borrow(),"type":"snapshot",
            "payload":{"pairingLinks":links,"clientSessions":clients}}),
        )
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if let Ok(db) = self.auth.lock() {
            let _ = db.execute(
                "UPDATE connections SET sockets=sockets-1 WHERE id=?1",
                [&self.id],
            );
            self.auth.changed();
        }
    }
}
