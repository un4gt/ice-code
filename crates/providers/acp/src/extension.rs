use std::{
    io,
    path::Path,
    time::{Duration, SystemTime},
};

use futures_util::future::BoxFuture;
use ice::{orchestration::Subagent, provider::inventory::Inventory};
use ice_provider::{FileInput, TurnStatus};
use serde_json::Value;
use tokio::process::Command;

use crate::{INIT_TIMEOUT, RpcError, connection::FRAME_BYTES};

/// Protocol and lifecycle knobs customizable by an ACP-based provider extension.
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub init_timeout: Duration,
    pub outgoing_limit: usize,
    pub elicitation: bool,
    pub pre_authenticate: bool,
    pub resume_method: Option<&'static str>,
    pub probe_model_efforts: bool,
    pub allow_permission_modes: bool,
    pub allow_plan_mode: bool,
    pub allow_context: bool,
    pub allow_steering: bool,
    pub settle_background_work: bool,
    pub rich_tool_fields: bool,
    pub ignored_stdout_prefix: Option<&'static [u8]>,
    pub logout_unsupported_message: &'static str,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            init_timeout: INIT_TIMEOUT,
            outgoing_limit: FRAME_BYTES,
            elicitation: false,
            pre_authenticate: false,
            resume_method: None,
            probe_model_efforts: false,
            allow_permission_modes: false,
            allow_plan_mode: false,
            allow_context: true,
            allow_steering: false,
            settle_background_work: false,
            rich_tool_fields: false,
            ignored_stdout_prefix: None,
            logout_unsupported_message: "This ACP agent does not support sign-out",
        }
    }
}

/// Inspects agent-side state after a prompt finishes to surface failures or
/// background context compactions that were not reported in JSON-RPC updates.
pub trait TurnOutcome: Send {
    fn failure(&self) -> Option<TurnStatus>;

    fn compacted(&self) -> Option<Option<String>> {
        None
    }
}

/// Provider-specific hooks layered onto the generic ACP v1 transport.
pub trait Extension: Send + Sync {
    fn profile(&self) -> Profile {
        Profile::default()
    }

    fn spawn_command(&self) -> io::Result<Command>;

    /// Build session request metadata from the agent's advertised capability metadata.
    fn session_meta(&self, _capability_meta: &Value) -> Option<Value> {
        None
    }

    /// Return true if the agent accepts the guidance through its system channel.
    fn append_instructions(&self, _meta: &mut Value, _instructions: &str) -> bool {
        false
    }

    fn auth_error(&self, error: RpcError, _auth_method_id: Option<&str>) -> io::Error {
        error.for_method("authenticate")
    }

    fn validate_command(&self, _text: &str, _inventory: Option<&Inventory>) -> io::Result<()> {
        Ok(())
    }

    fn attachment<'a>(
        &'a self,
        _file: &'a FileInput,
        _cwd: &'a Path,
        _prompt_capabilities: &'a Value,
        _attached_bytes: &'a mut u64,
    ) -> BoxFuture<'a, io::Result<Option<Value>>> {
        Box::pin(async { Ok(None) })
    }

    fn wait_for_ready(&self, _started: SystemTime) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn start_outcome(&self, _thread_id: &str) -> Option<Box<dyn TurnOutcome>> {
        None
    }

    fn subagents(&self, _thread_id: &str) -> io::Result<Vec<Subagent>> {
        Ok(Vec::new())
    }
}
