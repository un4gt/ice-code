//! Shared permissions and network sharing descriptors.
use serde::Serialize;
use std::net::SocketAddr;
use uuid::Uuid;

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

pub fn standard_scopes() -> Vec<String> {
    SCOPES
        .iter()
        .filter(|(scope, _)| *scope != "relay:configure")
        .map(|(scope, _)| (*scope).to_owned())
        .collect()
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
    pub fn allows(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
    pub fn legacy_scopes(&self) -> Vec<&str> {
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkEndpoint {
    pub label: String,
    pub address: SocketAddr,
}

pub struct PairingLink {
    pub id: String,
    token: Uuid,
}

impl PairingLink {
    pub fn new(id: String, token: Uuid) -> Self {
        Self { id, token }
    }

    pub fn url(&self, address: SocketAddr) -> String {
        format!("http://{address}/pair#token={}", self.token)
    }
}
