//! Pairing links belong to the host that issued the browser cookie. Their
//! subscription must stay on that host even when the workspace is in WSL.
use super::{ClientMessage, RequestId, chunk, defect, failure};
use crate::{ServerState, auth};
use actix_ws::Session;
use ice::environment::EnvironmentIdentity;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::watch;

pub(crate) struct SharedAccess {
    auth: Arc<auth::BrowserAuth>,
    local: EnvironmentIdentity,
    client: String,
    allowed: bool,
    ids: HashSet<RequestId>,
    pub(crate) changes: watch::Receiver<u64>,
}

impl SharedAccess {
    pub(crate) fn new(state: &ServerState, client: &auth::Client) -> Self {
        Self {
            auth: state.auth.clone(),
            local: state.orchestration.environment().clone(),
            client: client.id.clone(),
            allowed: client.allows("access:read"),
            ids: HashSet::new(),
            changes: state.auth.changes.subscribe(),
        }
    }

    pub(crate) fn handle(&mut self, text: &str) -> Option<Value> {
        let message = serde_json::from_str::<ClientMessage>(text).ok()?;
        match message {
            ClientMessage::Request { id, tag, .. } if tag == "subscribeAuthAccess" => {
                if !self.allowed {
                    return Some(defect(id, "Permission required: access:read"));
                }
                match self.auth.snapshot(&self.client, &self.local) {
                    Ok(snapshot) => {
                        self.ids.insert(id.clone());
                        Some(chunk(id, [snapshot]))
                    }
                    Err(error) => Some(defect(id, error)),
                }
            }
            ClientMessage::Interrupt { request_id } if self.ids.remove(&request_id) => Some(
                failure(request_id, json!({ "_tag": "Interrupt", "fiberId": null })),
            ),
            _ => None,
        }
    }

    pub(crate) async fn refresh(&self, socket: &mut Session) -> bool {
        if self.ids.is_empty() {
            return true;
        }
        let Ok(snapshot) = self.auth.snapshot(&self.client, &self.local) else {
            return false;
        };
        for id in &self.ids {
            let update = chunk(id.clone(), [&snapshot]);
            if socket.text(update.to_string()).await.is_err() {
                return false;
            }
        }
        true
    }
}
