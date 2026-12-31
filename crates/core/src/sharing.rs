//! Shared permissions and network sharing descriptors.
use serde::Serialize;
use std::net::SocketAddr;
use url::{Position, Url};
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

/// The listener port namespaces device sessions on the same browser host.
pub fn session_cookie_name(port: u16) -> String {
    format!("ice_session_{port}")
}

pub fn standard_scopes() -> Vec<String> {
    SCOPES
        .iter()
        .filter(|(scope, _)| *scope != "relay:configure")
        .map(|(scope, _)| (*scope).to_owned())
        .collect()
}

/// A device's fixed authorization period, starting when it redeems a link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "u8")]
#[repr(u8)]
pub enum SessionLifetime {
    #[default]
    OneDay = 1,
    ThreeDays = 3,
    SevenDays = 7,
    ThirtyDays = 30,
}

impl SessionLifetime {
    pub const ALL: [Self; 4] = [
        Self::OneDay,
        Self::ThreeDays,
        Self::SevenDays,
        Self::ThirtyDays,
    ];

    pub const fn days(self) -> u8 {
        self as u8
    }

    pub fn seconds(self) -> i64 {
        i64::from(self.days()) * 86_400
    }
}

impl TryFrom<u8> for SessionLifetime {
    type Error = &'static str;

    fn try_from(days: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|lifetime| lifetime.days() == days)
            .ok_or("sessionDays must be 1, 3, 7 or 30")
    }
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

/// An exact HTTPS origin for a reverse proxy on the Desktop machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicOrigin(Url);

impl PublicOrigin {
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        let (scheme, authority) = input.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        // Reject credentials and paths before URL parsing can normalize them away.
        if input
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
            || authority.contains(['/', '\\', '@', '?', '#', '%'])
            || authority.ends_with(':')
        {
            return None;
        }
        let url = Url::parse(input).ok()?;
        let domain = url.domain()?;
        if url.port() == Some(0)
            || !domain.contains('.')
            || domain.ends_with(".localhost")
            || domain.len() > 253
            || !domain.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
        Some(Self(url))
    }

    pub fn as_str(&self) -> &str {
        &self.0[..Position::BeforePath]
    }

    pub fn authority(&self) -> &str {
        &self.0[Position::BeforeHost..Position::AfterPort]
    }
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

    pub fn public_url(&self, origin: &PublicOrigin) -> String {
        format!("{}/pair#token={}", origin.as_str(), self.token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_origin_requires_an_exact_https_domain() {
        let origin = PublicOrigin::parse("https://Ice.Example.org:443/");
        assert_eq!(
            origin.as_ref().map(PublicOrigin::as_str),
            Some("https://ice.example.org")
        );
        for value in [
            "http://ice.example.org",
            "https://*.example.org",
            "https://localhost",
            "https://127.0.0.1",
            "https://ice.example.org:0",
            "https://alice@ice.example.org",
            "https://ice.example.org/secret/..",
            "https://ice.example.org?redirect=elsewhere",
            "https:ice.example.org?redirect=https://other.example.org",
            "https://ice.example.org/pair#token=secret",
        ] {
            assert!(PublicOrigin::parse(value).is_none(), "{value}");
        }
    }
}
