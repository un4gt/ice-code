//! Conversation operations shared by provider adapters.

pub(crate) use ice_provider::discovery;
#[cfg(windows)]
pub(crate) use ice_provider::process_tree;
pub use ice_provider::{
    BackgroundCommand, BackgroundReply, DETAIL_BYTES, FileInput, Provider, ProviderEvent,
    RequestId, ThreadRequest, Turn, TurnRequest, TurnStatus,
};
pub(crate) use ice_provider_acp as acp;
pub(crate) use ice_provider_antigravity as antigravity;
pub(crate) use ice_provider_claude as claude;
pub(crate) use ice_provider_codex as codex;
pub(crate) use ice_provider_opencode as opencode;
pub(crate) use ice_provider_pi as pi;

pub(crate) mod native;
pub(crate) mod registry;

pub use codex::Codex;
