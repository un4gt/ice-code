use std::sync::{Mutex, MutexGuard};

use actix_web::{
    Error, HttpRequest, HttpResponse,
    cookie::{Cookie, SameSite},
    error::ErrorInternalServerError,
    http::header,
    web,
};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use crate::ServerState;

const SESSION_METHOD: &str = "browser-session-cookie";
pub(super) const SESSION_SCOPES: [&str; 7] = [
    "orchestration:read",
    "orchestration:operate",
    "providers:manage",
    "settings:write",
    "filesystem:read",
    "terminal:read",
    "terminal:operate",
];

#[derive(Clone, Copy)]
struct Credential {
    token: Uuid,
    expires_at: OffsetDateTime,
}

impl Credential {
    fn matches(self, token: Uuid) -> bool {
        self.expires_at > OffsetDateTime::now_utc() && self.token == token
    }
}

struct Credentials {
    startup: Option<Credential>,
    session: Option<Credential>,
}

pub(super) struct BrowserAuth {
    cookie_name: String,
    credentials: Mutex<Credentials>,
}

impl BrowserAuth {
    pub(super) fn new(port: u16, startup_token: Uuid) -> Self {
        Self {
            cookie_name: format!("ice_session_{port}"),
            credentials: Mutex::new(Credentials {
                startup: Some(Credential {
                    token: startup_token,
                    expires_at: OffsetDateTime::now_utc() + Duration::minutes(15),
                }),
                session: None,
            }),
        }
    }

    pub(super) fn descriptor(&self) -> Value {
        // The scoped protocol treats the session's read scope as an exact grant.
        json!({
            "policy": "loopback-browser",
            "bootstrapMethods": ["one-time-token"],
            "sessionMethods": [SESSION_METHOD],
            "sessionCookieName": self.cookie_name,
            "serverUpdateScope": "environment:maintain"
        })
    }

    fn credentials(&self) -> Result<MutexGuard<'_, Credentials>, Error> {
        self.credentials
            .lock()
            .map_err(|_| ErrorInternalServerError("Browser credentials are unavailable"))
    }

    fn session(&self, request: &HttpRequest) -> Result<Option<Credential>, Error> {
        let Some(token) = request
            .cookie(&self.cookie_name)
            .and_then(|cookie| Uuid::parse_str(cookie.value()).ok())
        else {
            return Ok(None);
        };
        Ok(self
            .credentials()?
            .session
            .filter(|session| session.matches(token)))
    }

    pub(super) fn session_expiry(
        &self,
        request: &HttpRequest,
    ) -> Result<Option<OffsetDateTime>, Error> {
        Ok(self.session(request)?.map(|session| session.expires_at))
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
    let body = match state.auth.session(&request)? {
        None => json!({ "authenticated": false, "auth": state.auth.descriptor() }),
        Some(session) => json!({
            "authenticated": true,
            "auth": state.auth.descriptor(),
            "scopes": SESSION_SCOPES,
            "permissions": SESSION_SCOPES,
            "sessionMethod": SESSION_METHOD,
            "expiresAt": session.expires_at.format(&Rfc3339).map_err(ErrorInternalServerError)?
        }),
    };
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(body))
}

pub(super) async fn exchange(
    input: web::Json<BrowserSessionRequest>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let mut credentials = state.auth.credentials()?;
    let valid = Uuid::parse_str(input.credential.trim()).is_ok_and(|token| {
        credentials
            .startup
            .is_some_and(|startup| startup.matches(token))
    });
    if !valid {
        return Ok(unauthorized("invalid_credential"));
    }

    let session = Credential {
        token: Uuid::new_v4(),
        expires_at: OffsetDateTime::now_utc() + Duration::hours(12),
    };
    let expires_at = session
        .expires_at
        .format(&Rfc3339)
        .map_err(ErrorInternalServerError)?;
    credentials.startup = None;
    credentials.session = Some(session);
    let cookie = Cookie::build(state.auth.cookie_name.clone(), session.token.to_string())
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .expires(session.expires_at)
        .finish();
    Ok(HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .cookie(cookie)
        .json(json!({
            "authenticated": true,
            "scopes": SESSION_SCOPES,
            "permissions": SESSION_SCOPES,
            "sessionMethod": SESSION_METHOD,
            "expiresAt": expires_at
        })))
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
