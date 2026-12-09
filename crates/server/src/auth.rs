use std::{
    io,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use actix_web::{
    Error, HttpRequest, HttpResponse,
    cookie::{Cookie, SameSite},
    error::ErrorInternalServerError,
    http::header,
    web,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::watch;
use uuid::Uuid;

use crate::ServerState;

pub(super) mod access;

const SESSION_METHOD: &str = "browser-session-cookie";
pub const SCOPES: &[(&str, &str)] = &[
    ("orchestration:read", "View environment"),
    ("orchestration:operate", "Operate tasks"),
    ("settings:write", "Change environment settings"),
    ("providers:manage", "Manage providers"),
    ("environment:maintain", "Maintain environment"),
    ("preview:operate", "Control previews"),
    ("diagnostics:read", "View diagnostics and usage"),
    ("terminal:read", "View terminals"),
    ("terminal:operate", "Use terminals"),
    ("source-control:write", "Change source control"),
    ("filesystem:read", "Read files"),
    ("filesystem:write", "Write files"),
    ("access:read", "View access"),
    ("access:write", "Manage access"),
    ("relay:read", "View relay"),
    ("relay:write", "Manage relay"),
    ("relay:configure", "Configure relay (admin)"),
];
const LINK_SECONDS: i64 = 15 * 60;
const SESSION_SECONDS: i64 = 12 * 60 * 60;

pub fn standard_scopes() -> Vec<String> {
    SCOPES
        .iter()
        .filter(|(scope, _)| *scope != "relay:configure")
        .map(|(scope, _)| (*scope).to_owned())
        .collect()
}

fn iso_time(seconds: i64) -> io::Result<String> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(io::Error::other)?
        .format(&Rfc3339)
        .map_err(io::Error::other)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    pub id: String,
    pub label: String,
    pub scopes: Vec<String>,
    pub peer: String,
    pub pending: bool,
    pub expires: i64,
}

impl Client {
    pub(crate) fn allows(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
    fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let scopes: String = row.get(2)?;
        Ok(Self {
            id: row.get(0)?,
            label: row.get(1)?,
            scopes: scopes.split_whitespace().map(String::from).collect(),
            peer: row.get(3)?,
            pending: row.get(4)?,
            expires: row.get(5)?,
        })
    }
    fn legacy_scopes(&self) -> Vec<&str> {
        self.scopes
            .iter()
            .map(String::as_str)
            .filter(|s| {
                matches!(
                    *s,
                    "orchestration:read"
                        | "orchestration:operate"
                        | "terminal:operate"
                        | "access:read"
                        | "access:write"
                        | "relay:read"
                        | "relay:write"
                )
            })
            .collect()
    }

    fn session_body(&self) -> Result<Value, Error> {
        Ok(json!({
            "authenticated": true, "permissions": self.scopes, "scopes": self.legacy_scopes(),
            "sessionMethod": SESSION_METHOD, "sessionId": self.id,
            "expiresAt": iso_time(self.expires).map_err(ErrorInternalServerError)?
        }))
    }
}

pub(super) struct BrowserAuth {
    cookie_name: String,
    db: Mutex<Connection>,
    remote_reachable: AtomicBool,
    pub(crate) changes: watch::Sender<u64>,
}

fn digest(token: Uuid) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, token.as_bytes())
        .as_ref()
        .to_vec()
}

impl BrowserAuth {
    pub(crate) fn open(
        directory: &Path,
        port: u16,
        startup: Option<Uuid>,
    ) -> io::Result<Arc<Self>> {
        let db = Connection::open(directory.join("sharing.sqlite3")).map_err(io::Error::other)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS credentials (
            id TEXT PRIMARY KEY, secret BLOB UNIQUE NOT NULL, label TEXT NOT NULL, scopes TEXT NOT NULL,
            peer TEXT NOT NULL, pending INTEGER NOT NULL, expires INTEGER NOT NULL);
            DELETE FROM credentials WHERE expires <= unixepoch();
            CREATE TEMP TABLE connections (id TEXT PRIMARY KEY,sockets INTEGER NOT NULL,last_connected INTEGER NOT NULL);").map_err(io::Error::other)?;
        let auth = Arc::new(Self {
            cookie_name: format!("ice_session_{port}"),
            db: Mutex::new(db),
            remote_reachable: AtomicBool::new(false),
            changes: watch::Sender::new(0),
        });
        if let Some(token) = startup {
            auth.issue(
                token,
                "",
                &SCOPES
                    .iter()
                    .map(|(scope, _)| scope.to_string())
                    .collect::<Vec<_>>(),
            )?;
        }
        let weak = Arc::downgrade(&auth);
        let mut changes = auth.changes.subscribe();
        tokio::spawn(async move {
            loop {
                let delay = {
                    let Some(auth) = weak.upgrade() else { break };
                    match auth.expire_credentials() {
                        Ok(Some(delay)) => std::time::Duration::from_secs(u64::from(delay)),
                        Ok(None) => {
                            drop(auth);
                            if changes.changed().await.is_err() {
                                break;
                            }
                            continue;
                        }
                        Err(_) => std::time::Duration::from_secs(60),
                    }
                };
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    result = changes.changed() => if result.is_err() { break; }
                }
            }
        });
        Ok(auth)
    }

    fn expire_credentials(&self) -> io::Result<Option<u32>> {
        let db = self.lock()?;
        if db
            .execute("DELETE FROM credentials WHERE expires<=unixepoch()", [])
            .map_err(io::Error::other)?
            > 0
        {
            self.changed();
        }
        db.query_row(
            "SELECT max(0,min(expires)-unixepoch()) FROM credentials",
            [],
            |row| row.get(0),
        )
        .map_err(io::Error::other)
    }
    pub(crate) fn set_remote_reachable(&self, remote: bool) {
        self.remote_reachable.store(remote, Ordering::Relaxed);
    }
    pub(crate) fn descriptor(&self) -> Value {
        let policy = if self.remote_reachable.load(Ordering::Relaxed) {
            "remote-reachable"
        } else {
            "loopback-browser"
        };
        json!({"policy":policy,"bootstrapMethods":["one-time-token"],"sessionMethods":[SESSION_METHOD],
        "sessionCookieName":self.cookie_name,"serverUpdateScope":"environment:maintain"})
    }
    pub(crate) fn set_lan(&self, lan: bool) -> io::Result<()> {
        self.lock()?
            .execute("UPDATE listener SET lan=?1 WHERE id=1", [lan])
            .map_err(io::Error::other)?;
        self.remote_reachable.store(lan, Ordering::Relaxed);
        self.changed();
        Ok(())
    }
    pub(crate) fn set_preference(&self, key: &str, value: &str) -> io::Result<()> {
        self.lock()?
            .execute(
                "INSERT INTO preferences (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(io::Error::other)?;
        Ok(())
    }
    fn lock(&self) -> io::Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| io::Error::other("Access store is unavailable"))
    }
    fn changed(&self) {
        self.changes
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }
    pub(crate) fn issue(&self, token: Uuid, label: &str, scopes: &[String]) -> io::Result<Client> {
        if scopes.is_empty()
            || scopes
                .iter()
                .any(|scope| !SCOPES.iter().any(|(s, _)| s == scope))
            || scopes
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != scopes.len()
            || label.chars().count() > 160
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select valid permissions and a label of up to 160 characters",
            ));
        }
        let db = self.lock()?;
        db.execute("DELETE FROM credentials WHERE expires <= unixepoch()", [])
            .map_err(io::Error::other)?;
        let link = db
            .query_row(
                "INSERT INTO credentials (id,secret,label,scopes,peer,pending,expires)
             VALUES (?1,?2,?3,?4,'',1,unixepoch()+?5)
             RETURNING id,label,scopes,peer,pending,expires",
                params![
                    Uuid::new_v4().to_string(),
                    digest(token),
                    label.trim(),
                    scopes.join(" "),
                    LINK_SECONDS
                ],
                Client::row,
            )
            .map_err(io::Error::other)?;
        self.changed();
        Ok(link)
    }
    pub(crate) fn clients(&self) -> io::Result<Vec<Client>> {
        let db = self.lock()?;
        let mut stmt = db
            .prepare(
                "SELECT id,label,scopes,peer,pending,expires FROM credentials
             WHERE expires > unixepoch() ORDER BY pending DESC,rowid DESC",
            )
            .map_err(io::Error::other)?;
        stmt.query_map([], Client::row)
            .map_err(io::Error::other)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)
    }
    pub(crate) fn revoke(
        &self,
        id: Option<&str>,
        pending: Option<bool>,
        keep: Option<&str>,
    ) -> io::Result<usize> {
        let count = self
            .lock()?
            .execute(
                "DELETE FROM credentials WHERE (?1 IS NULL OR id=?1)
             AND (?2 IS NULL OR pending=?2) AND (?3 IS NULL OR id<>?3)",
                params![id, pending, keep],
            )
            .map_err(io::Error::other)?;
        if count > 0 {
            self.changed();
        }
        Ok(count)
    }
    pub(crate) fn session(&self, request: &HttpRequest) -> Result<Option<Client>, Error> {
        let Some(token) = request
            .cookie(&self.cookie_name)
            .and_then(|c| Uuid::parse_str(c.value()).ok())
        else {
            return Ok(None);
        };
        self.lookup(token).map_err(ErrorInternalServerError)
    }
    pub(crate) fn bearer_or_session(&self, request: &HttpRequest) -> Result<Option<Client>, Error> {
        if let Some(token) = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .and_then(|s| Uuid::parse_str(s.trim()).ok())
        {
            return self.lookup(token).map_err(ErrorInternalServerError);
        }
        self.session(request)
    }
    pub(crate) fn lookup(&self, token: Uuid) -> io::Result<Option<Client>> {
        self.lock()?
            .query_row(
                "SELECT id,label,scopes,peer,pending,expires FROM credentials
             WHERE secret=?1 AND pending=0 AND expires>unixepoch()",
                [digest(token)],
                Client::row,
            )
            .optional()
            .map_err(io::Error::other)
    }

    pub(crate) fn active(&self, id: &str) -> bool {
        self.lock().and_then(|db| db.query_row(
            "SELECT EXISTS(SELECT 1 FROM credentials WHERE id=?1 AND pending=0 AND expires>unixepoch())",
            [id], |row| row.get(0),
        ).map_err(io::Error::other)).unwrap_or(false)
    }

    fn redeem(&self, token: Uuid, peer: &str, label: &str) -> io::Result<Option<(Uuid, Client)>> {
        let bearer = Uuid::new_v4();
        let client = self
            .lock()?
            .query_row(
                "UPDATE credentials SET pending=0,secret=?2,peer=?3,
             label=CASE WHEN label='' THEN ?4 ELSE label END,expires=unixepoch()+?5
             WHERE secret=?1 AND pending=1 AND expires>unixepoch()
             RETURNING id,label,scopes,peer,pending,expires",
                params![digest(token), digest(bearer), peer, label, SESSION_SECONDS],
                Client::row,
            )
            .optional()
            .map_err(io::Error::other)?;
        if client.is_some() {
            self.changed();
        }
        Ok(client.map(|client| (bearer, client)))
    }
}
#[derive(Deserialize)]
pub(super) struct BrowserSessionRequest {
    credential: String,
}

pub(super) async fn session_state(
    request: HttpRequest,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let mut body = match state.auth.session(&request)? {
        Some(client) => client.session_body()?,
        None => json!({"authenticated":false}),
    };
    body["auth"] = state.auth.descriptor();
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(body))
}

pub(super) async fn exchange(
    request: HttpRequest,
    input: web::Json<BrowserSessionRequest>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let Some(token) = Uuid::parse_str(input.credential.trim()).ok() else {
        return Ok(unauthorized("invalid_credential"));
    };
    let peer = request
        .peer_addr()
        .map(|p| p.ip().to_string())
        .unwrap_or_default();
    let agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|s| s.to_str().ok())
        .unwrap_or("Desktop client");
    let label = agent.chars().take(120).collect::<String>();
    let Some((bearer, client)) = state
        .auth
        .redeem(token, &peer, &label)
        .map_err(ErrorInternalServerError)?
    else {
        return Ok(unauthorized("invalid_credential"));
    };
    let cookie = Cookie::build(state.auth.cookie_name.clone(), bearer.to_string())
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .max_age(Duration::hours(12))
        .finish();
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .cookie(cookie)
        .json(client.session_body()?))
}

pub(super) async fn logout(
    request: HttpRequest,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let Some(client) = state.auth.bearer_or_session(&request)? else {
        return Ok(unauthorized("invalid_credential"));
    };
    let revoked = state
        .auth
        .revoke(Some(&client.id), None, None)
        .map_err(ErrorInternalServerError)?
        > 0;
    let clear_cookie = Cookie::build(state.auth.cookie_name.clone(), "")
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .max_age(Duration::ZERO)
        .finish();
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .cookie(clear_cookie)
        .json(json!({ "revoked": revoked })))
}

pub(super) fn unauthorized(reason: &str) -> HttpResponse {
    HttpResponse::Unauthorized()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(json!({
            "_tag": "EnvironmentAuthInvalidError",
            "code": "auth_invalid",
            "reason": reason,
            "traceId": Uuid::new_v4().to_string()
        }))
}
