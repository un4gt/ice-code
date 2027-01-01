use std::{
    io,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use actix_web::{
    Error, HttpMessage, HttpRequest, HttpResponse,
    cookie::{Cookie, SameSite},
    error::ErrorInternalServerError,
    http::header,
    web,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::watch;
use uuid::Uuid;

use crate::ServerState;
use ice::sharing::{PublicOrigin, SessionLifetime};

pub(super) mod access;
mod environments;

const SESSION_METHOD: &str = "browser-session-cookie";
pub use ice::sharing::{Client, SCOPES, standard_scopes};
const LINK_SECONDS: i64 = 15 * 60;

fn iso_time(seconds: i64) -> io::Result<String> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(io::Error::other)?
        .format(&Rfc3339)
        .map_err(io::Error::other)
}

fn read_client(row: &rusqlite::Row<'_>) -> rusqlite::Result<Client> {
    let scopes: String = row.get(2)?;
    Ok(Client {
        id: row.get(0)?,
        label: row.get(1)?,
        scopes: scopes.split_whitespace().map(String::from).collect(),
        peer: row.get(3)?,
        pending: row.get(4)?,
        expires: row.get(5)?,
    })
}

fn session_body(client: &Client) -> Result<Value, Error> {
    Ok(json!({
        "authenticated": true, "permissions": client.scopes, "scopes": client.legacy_scopes(),
        "sessionMethod": SESSION_METHOD, "sessionId": client.id,
        "expiresAt": iso_time(client.expires).map_err(ErrorInternalServerError)?
    }))
}

/// Held by requests admitted through the configured Desktop reverse proxy.
pub(super) struct PublicAccess(pub watch::Receiver<Option<PublicOrigin>>);

pub(super) struct BrowserAuth {
    cookie_name: String,
    db: Mutex<Connection>,
    remote_reachable: AtomicBool,
    pub(super) public_origin: watch::Sender<Option<PublicOrigin>>,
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
        let mut db =
            Connection::open(directory.join("sharing.sqlite3")).map_err(io::Error::other)?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS credentials (
            id TEXT PRIMARY KEY, secret BLOB UNIQUE NOT NULL, label TEXT NOT NULL, scopes TEXT NOT NULL,
            peer TEXT NOT NULL, pending INTEGER NOT NULL, expires INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS credential_environments (
                id TEXT PRIMARY KEY REFERENCES credentials(id) ON DELETE CASCADE,
                choices TEXT NOT NULL, selected TEXT);
            DELETE FROM credentials WHERE expires <= unixepoch();
            CREATE TEMP TABLE connections (id TEXT PRIMARY KEY,sockets INTEGER NOT NULL,last_connected INTEGER NOT NULL);").map_err(io::Error::other)?;
        // Desktop and a standalone server may open the same store concurrently.
        let migration = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(io::Error::other)?;
        let has_lifetime: bool = migration
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('credentials') WHERE name='session_seconds')",
                [],
                |row| row.get(0),
            )
            .map_err(io::Error::other)?;
        if !has_lifetime {
            // Keep the original 12-hour policy for pre-upgrade links and sessions.
            // Never rewrite the absolute expiry of an existing credential.
            migration
                .execute(
                    "ALTER TABLE credentials ADD COLUMN session_seconds INTEGER NOT NULL DEFAULT 43200",
                    [],
                )
                .map_err(io::Error::other)?;
        }
        migration.commit().map_err(io::Error::other)?;
        let auth = Arc::new(Self {
            cookie_name: ice::sharing::session_cookie_name(port),
            db: Mutex::new(db),
            remote_reachable: AtomicBool::new(false),
            public_origin: watch::Sender::new(None),
            changes: watch::Sender::new(0),
        });
        if let Some(token) = startup {
            auth.issue_startup(token, SessionLifetime::default())?;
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
        let policy = if self.remote_reachable.load(Ordering::Relaxed)
            || self.public_origin.borrow().is_some()
        {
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
    pub(crate) fn issue_startup(
        &self,
        token: Uuid,
        lifetime: SessionLifetime,
    ) -> io::Result<Client> {
        let scopes = SCOPES
            .iter()
            .map(|(scope, _)| scope.to_string())
            .collect::<Vec<_>>();
        self.issue_for(token, "", &scopes, &[], None, lifetime)
    }

    pub(crate) fn issue(&self, token: Uuid, label: &str, scopes: &[String]) -> io::Result<Client> {
        self.issue_for(token, label, scopes, &[], None, SessionLifetime::default())
    }

    pub(crate) fn issue_for(
        &self,
        token: Uuid,
        label: &str,
        scopes: &[String],
        environments: &[ice::environment::EnvironmentIdentity],
        selected: Option<Uuid>,
        lifetime: SessionLifetime,
    ) -> io::Result<Client> {
        let label = label.trim();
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
        let mut connection = self.lock()?;
        let db = connection.transaction().map_err(io::Error::other)?;
        db.execute("DELETE FROM credentials WHERE expires <= unixepoch()", [])
            .map_err(io::Error::other)?;
        let link = db
            .query_row(
                "INSERT INTO credentials (id,secret,label,scopes,peer,pending,expires,session_seconds)
             VALUES (?1,?2,?3,?4,'',1,unixepoch()+?5,?6)
             RETURNING id,label,scopes,peer,pending,expires",
                params![
                    Uuid::new_v4().to_string(),
                    digest(token),
                    label.trim(),
                    scopes.join(" "),
                    LINK_SECONDS,
                    lifetime.seconds()
                ],
                read_client,
            )
            .map_err(io::Error::other)?;
        if !environments.is_empty() {
            db.execute(
                "INSERT INTO credential_environments (id,choices,selected) VALUES (?1,?2,?3)",
                params![
                    link.id,
                    serde_json::to_string(environments)?,
                    selected.map(|id| id.to_string())
                ],
            )
            .map_err(io::Error::other)?;
        }
        db.commit().map_err(io::Error::other)?;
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
        stmt.query_map([], read_client)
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
        if let Some(token) = Self::bearer(request) {
            return self.lookup(token).map_err(ErrorInternalServerError);
        }
        self.session(request)
    }

    fn bearer(request: &HttpRequest) -> Option<Uuid> {
        request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .and_then(|s| Uuid::parse_str(s.trim()).ok())
    }
    pub(crate) fn lookup(&self, token: Uuid) -> io::Result<Option<Client>> {
        self.lock()?
            .query_row(
                "SELECT id,label,scopes,peer,pending,expires FROM credentials
             WHERE secret=?1 AND pending=0 AND expires>unixepoch()
             AND NOT EXISTS (SELECT 1 FROM credential_environments e WHERE e.id=credentials.id AND e.selected IS NOT NULL)",
                [digest(token)],
                read_client,
            )
            .optional()
            .map_err(io::Error::other)
    }

    pub(crate) fn active(&self, id: &str) -> bool {
        self.active_in(id, None)
    }

    fn redeem(
        &self,
        token: Uuid,
        peer: &str,
        label: &str,
    ) -> io::Result<Option<(Uuid, Client, Duration)>> {
        let bearer = Uuid::new_v4();
        let client = self
            .lock()?
            .query_row(
                "UPDATE credentials SET pending=0,secret=?2,peer=?3,
             label=CASE WHEN label='' THEN ?4 ELSE label END,expires=unixepoch()+session_seconds
             WHERE secret=?1 AND pending=1 AND expires>unixepoch()
             RETURNING id,label,scopes,peer,pending,expires,session_seconds",
                params![digest(token), digest(bearer), peer, label],
                |row| Ok((bearer, read_client(row)?, Duration::seconds(row.get(6)?))),
            )
            .optional()
            .map_err(io::Error::other)?;
        if client.is_some() {
            self.changed();
        }
        Ok(client)
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BrowserSessionRequest {
    credential: String,
    device_name: Option<String>,
}

impl BrowserSessionRequest {
    // This is untrusted display text. redeem preserves the link owner's label.
    fn fallback_label(&self, agent: &str) -> String {
        let name = self.device_name.as_deref().map(str::trim).filter(|name| {
            !name.is_empty()
                && name.chars().count() <= 80
                && !name.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
        });
        match name {
            Some(name) => format!("{name} · {agent}").chars().take(120).collect(),
            None => agent.chars().take(120).collect(),
        }
    }
}

pub(super) async fn session_state(
    request: HttpRequest,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let mut body = match state.auth.browser(&request)? {
        Some(client) => session_body(&client)?,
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
    let label = input.fallback_label(agent);
    let Some((bearer, client, lifetime)) = state
        .auth
        .redeem(token, &peer, &label)
        .map_err(ErrorInternalServerError)?
    else {
        return Ok(unauthorized("invalid_credential"));
    };
    let cookie = Cookie::build(state.auth.cookie_name.clone(), bearer.to_string())
        .path("/")
        .secure(request.extensions().contains::<PublicAccess>())
        .http_only(true)
        .same_site(SameSite::Strict)
        .max_age(lifetime)
        .finish();
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .cookie(cookie)
        .json(session_body(&client)?))
}

pub(super) async fn logout(
    request: HttpRequest,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let credential = match BrowserAuth::bearer(&request) {
        Some(token) => state.auth.lookup(token).map_err(ErrorInternalServerError)?,
        None => state.auth.browser(&request)?,
    };
    let Some(client) = credential else {
        return Ok(unauthorized("invalid_credential"));
    };
    let revoked = state
        .auth
        .revoke(Some(&client.id), None, None)
        .map_err(ErrorInternalServerError)?
        > 0;
    let clear_cookie = Cookie::build(state.auth.cookie_name.clone(), "")
        .path("/")
        .secure(request.extensions().contains::<PublicAccess>())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lifetime_survives_restart_and_does_not_extend_legacy_credentials()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let db = Connection::open(home.path().join("sharing.sqlite3"))?;
        db.execute_batch(
            "CREATE TABLE credentials (
                id TEXT PRIMARY KEY, secret BLOB UNIQUE NOT NULL, label TEXT NOT NULL, scopes TEXT NOT NULL,
                peer TEXT NOT NULL, pending INTEGER NOT NULL, expires INTEGER NOT NULL);",
        )?;
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let old_session = Uuid::new_v4();
        let old_link = Uuid::new_v4();
        db.execute(
            "INSERT INTO credentials VALUES
             ('old',?1,'Old','access:read','',0,?3),('link',?2,'Link','access:read','',1,?4)",
            params![digest(old_session), digest(old_link), now + 3600, now + 600],
        )?;
        let auth = BrowserAuth::open(home.path(), 3820, None)?;
        let new_token = Uuid::new_v4();
        let link = auth.issue_for(
            new_token,
            "Tablet",
            &["access:read".into()],
            &[],
            None,
            SessionLifetime::SevenDays,
        )?;
        assert!(
            (now + 900..=OffsetDateTime::now_utc().unix_timestamp() + 900).contains(&link.expires)
        );
        drop(auth);
        // Simulate scanning near the end of the link window after a restart.
        db.execute(
            "UPDATE credentials SET expires=unixepoch()+60 WHERE id=?1",
            [&link.id],
        )?;
        let auth = BrowserAuth::open(home.path(), 3820, None)?;
        assert_eq!(
            auth.lookup(old_session)?
                .ok_or("legacy session lost")?
                .expires,
            now + 3600
        );
        let (_, _, lifetime) = auth.redeem(old_link, "", "")?.ok_or("legacy link lost")?;
        assert_eq!(lifetime, Duration::hours(12));
        let before = OffsetDateTime::now_utc().unix_timestamp();
        let (bearer, client, lifetime) = auth.redeem(new_token, "", "")?.ok_or("new link lost")?;
        let after = OffsetDateTime::now_utc().unix_timestamp();
        assert_eq!(lifetime, Duration::days(7));
        assert!((before..=after).contains(&(client.expires - lifetime.whole_seconds())));
        assert!(auth.redeem(new_token, "", "")?.is_none());
        assert_eq!(
            auth.lookup(bearer)?.ok_or("session lost")?.expires,
            client.expires
        );
        auth.revoke(Some(&client.id), None, None)?;
        assert!(auth.lookup(bearer)?.is_none());
        Ok(())
    }
}
