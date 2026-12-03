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
        .session(request)?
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
    let caller = manage(&request, &state)?;
    if let Some(scope) = input.scopes.iter().find(|scope| !caller.allows(scope)) {
        return Err(actix_web::error::ErrorForbidden(format!(
            "Permission required: {scope}"
        )));
    }
    let token = Uuid::new_v4();
    let link = state
        .auth
        .issue(token, &input.label, &input.scopes)
        .map_err(|err| {
            if err.kind() == io::ErrorKind::InvalidInput {
                actix_web::error::ErrorBadRequest(err)
            } else {
                ErrorInternalServerError(err)
            }
        })?;
    let mut body = json!({"id":link.id, "credential":token.to_string(), "expiresAt":iso_time(link.expires).map_err(ErrorInternalServerError)?});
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
    manage(&req, &state)?;
    let count = state
        .auth
        .revoke(Some(&input.id), Some(true), None)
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
        .revoke(Some(&input.session_id), Some(false), Some(&caller.id))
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
        .revoke(None, Some(false), Some(&caller.id))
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

    pub(crate) fn snapshot(&self, current: &str) -> io::Result<Value> {
        let db = self.lock()?;
        let mut rows = db
            .prepare(
                "SELECT c.id,label,scopes,peer,pending,expires,COALESCE(sockets,0)>0,last_connected
             FROM credentials c LEFT JOIN connections ON c.id=connections.id
             WHERE expires>unixepoch() ORDER BY c.rowid DESC",
            )
            .map_err(io::Error::other)?;
        let rows = rows
            .query_map([], |row| {
                Ok((
                    Client::row(row)?,
                    row.get::<_, bool>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                ))
            })
            .map_err(io::Error::other)?;
        let mut links = Vec::new();
        let mut clients = Vec::new();
        for row in rows {
            let (client, connected, last_connected) = row.map_err(io::Error::other)?;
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
                item["issuedAt"] = json!(iso_time(client.expires - SESSION_SECONDS)?);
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
