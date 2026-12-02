use std::{collections::HashSet, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3coder_core::orchestration::ProviderModel;

pub(super) const VERSION: u32 = 1;
pub(super) const SDK_VERSION: &str = "0.3.321";
pub(super) const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub(super) const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

#[derive(Serialize)]
pub(super) struct Request<'a> {
    pub v: u32,
    #[serde(flatten)]
    pub command: Command<'a>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Command<'a> {
    Boot {
        probe: bool,
        cwd: &'a Path,
        claude_path: &'a Path,
    },
    Start {
        turn_id: &'a str,
        session_id: &'a str,
        resume: bool,
        model: Option<&'a str>,
        effort: Option<&'a str>,
        fast: Option<bool>,
        permissions: &'a str,
        plan: bool,
        text: &'a str,
        files: Vec<File<'a>>,
        output_instructions: Option<&'a str>,
    },
    Interrupt {
        turn_id: &'a str,
    },
    Respond {
        turn_id: &'a str,
        id: &'a str,
        approved: bool,
        answers: Option<Value>,
    },
}

#[derive(Serialize)]
pub(super) struct File<'a> {
    pub path: &'a Path,
    pub image: bool,
}

#[derive(Deserialize)]
pub(super) struct Response {
    pub v: u32,
    #[serde(flatten)]
    pub frame: Frame,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Frame {
    Hello {
        sdk_version: String,
        cli_version: String,
    },
    Models {
        models: Vec<Model>,
        #[serde(default)]
        commands: Vec<serde_json::Value>,
        #[serde(default)]
        skills: Vec<serde_json::Value>,
    },
    Error {
        kind: ErrorKind,
        message: String,
    },
    Event {
        turn_id: String,
        #[serde(flatten)]
        event: Event,
    },
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(super) enum Event {
    Session {
        session_id: String,
    },
    Message {
        message: Value,
    },
    Approval {
        id: String,
        tool: String,
        detail: Option<String>,
        reason: Option<String>,
    },
    Questions {
        id: String,
        questions: Vec<Value>,
    },
    Resolved {
        id: String,
    },
    Finished {
        status: Outcome,
        message: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ErrorKind {
    Missing,
    Incompatible,
    Auth,
    Initialization,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Completed,
    Interrupted,
    Failed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Model {
    value: String,
    display_name: String,
    #[serde(default)]
    is_default: bool,
    supports_effort: Option<bool>,
    #[serde(default)]
    supported_effort_levels: Vec<String>,
    default_effort_level: Option<String>,
    #[serde(default)]
    supports_fast_mode: bool,
}

pub(super) fn catalog(models: Vec<Model>) -> Vec<ProviderModel> {
    let mut seen = HashSet::new();
    models
        .into_iter()
        .filter(|model| !model.value.trim().is_empty() && seen.insert(model.value.clone()))
        .map(|model| {
            let mut efforts = model.supported_effort_levels;
            if model.supports_effort == Some(false) {
                efforts.clear();
            }
            let mut seen = HashSet::new();
            efforts.retain(|level| EFFORTS.contains(&level.as_str()) && seen.insert(level.clone()));
            ProviderModel {
                is_default: model.is_default || model.value == "default",
                slug: model.value,
                name: model.display_name,
                default_reasoning_effort: model
                    .default_effort_level
                    .filter(|level| efforts.contains(level)),
                reasoning_efforts: efforts,
                fast_service_tier: None,
                supports_fast: model.supports_fast_mode,
            }
        })
        .collect()
}
