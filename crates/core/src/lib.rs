//! Shared domain types and application logic.

pub mod config;
pub mod desktop_activation;
pub mod desktop_ipc;
pub mod environment;
pub mod http;
#[cfg(feature = "logging")]
pub mod logging;
pub mod orchestration;
pub mod prompt_context;
pub mod provider;
pub mod runtime;
pub mod terminal;
pub mod update;
pub mod workspace;

pub mod client;
pub mod editors;
pub mod sharing;
pub mod usage;
pub mod visualization;
