//! Application components for the ICE Code Server.

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use serde_json::Value;
use url::Url;

mod agent_sessions;
mod auth;
mod environment;
mod mcp;
mod orchestration;
mod rpc;
mod terminal;
mod web_app;
mod workflows;

pub mod api_schema;
pub mod launch;
pub mod local;
pub mod provider;
pub mod sharing;
pub mod usage;
pub use mcp::thread_cli;

#[derive(Clone)]
struct ServerState {
    address: SocketAddr,
    web_dir: Option<PathBuf>,
    dev_url: Option<Url>,
    auth: Arc<auth::BrowserAuth>,
    destinations: sharing::gateway::Destinations,
    assets: Arc<rpc::assets::AssetRegistry>,
    environment: Value,
    config: Value,
    lifecycle: Vec<Value>,
    cwd: PathBuf,
    orchestration: Arc<orchestration::Orchestration>,
    log_websocket_events: bool,
}
