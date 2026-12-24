//! Safe, structured diagnostics for a failed provider operation. Never store
//! raw agent responses, environment variables or prompt text in these fields.
use std::{fmt, io};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    ModelOptionsUnavailable,
    ModelNotOffered,
    ReasoningOptionsUnavailable,
    ReasoningNotOffered,
    SettingNotApplied,
    AuthRequired,
    SessionNotFound,
    RequestTimeout,
    AgentDisconnected,
    AgentError,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
    Connect,
    New,
    Resume,
    Configure,
    Prompt,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderFailure {
    pub code: FailureCode,
    pub stage: FailureStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_code: Option<i64>,
}

impl ProviderFailure {
    pub fn new(code: FailureCode, stage: FailureStage) -> Self {
        Self {
            code,
            stage,
            rpc_code: None,
        }
    }

    pub fn from_io(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref::<Self>().copied()
    }

    pub fn retryable_before_prompt(self) -> bool {
        self.stage != FailureStage::Prompt
            && matches!(
                self.code,
                FailureCode::ModelOptionsUnavailable
                    | FailureCode::ReasoningOptionsUnavailable
                    | FailureCode::RequestTimeout
                    | FailureCode::AgentDisconnected
                    | FailureCode::AuthRequired
            )
    }
}

impl std::error::Error for ProviderFailure {}

impl fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stage = match self.stage {
            FailureStage::Connect => "Agent connection",
            FailureStage::New => "Session creation",
            FailureStage::Resume => "Session restore",
            FailureStage::Configure => "Session configuration",
            FailureStage::Prompt => "Prompt processing",
        };
        let reason = match self.code {
            FailureCode::ModelOptionsUnavailable => "Model options were unavailable. Retry later.",
            FailureCode::ModelNotOffered => {
                "The selected model is not listed for this session. Choose an available model."
            }
            FailureCode::ReasoningOptionsUnavailable => {
                "Reasoning options were unavailable. Retry or use the agent's default reasoning level."
            }
            FailureCode::ReasoningNotOffered => {
                "This model does not list the selected reasoning level. Choose an available level."
            }
            FailureCode::SettingNotApplied => {
                "The agent did not confirm the requested setting. Check the model and reasoning level."
            }
            FailureCode::AuthRequired => {
                "The agent requires authentication. Check the provider's sign-in settings."
            }
            FailureCode::SessionNotFound => {
                "The agent could not find this session. Check the selected environment and provider."
            }
            FailureCode::RequestTimeout => {
                "The agent did not respond in time. Check its status and retry."
            }
            FailureCode::AgentDisconnected => {
                "The agent disconnected. Check the provider process and its logs."
            }
            FailureCode::AgentError => match self.rpc_code {
                Some(-32002) => {
                    "The agent could not find the requested resource. Check the session and resource path."
                }
                Some(-32601) => {
                    "The agent does not support this operation. Check the agent version."
                }
                Some(-32602) => {
                    "The agent rejected the request parameters. Check the session settings."
                }
                Some(-32603) => {
                    "The agent reported an internal error. Check the provider logs for this request."
                }
                _ => {
                    "The agent could not complete the request. Check the provider logs for this request."
                }
            },
        };
        write!(f, "{stage} · {reason}")?;
        if let Some(code) = self.rpc_code {
            write!(f, " (JSON-RPC {code})")?;
        }
        Ok(())
    }
}
