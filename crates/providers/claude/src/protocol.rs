use std::{collections::HashSet, path::Path};

use ice::orchestration::ProviderModel;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
        launch_args: &'a [String],
        pinned_aliases: &'a [String],
        sensitive_names: Vec<&'a str>,
        auto_compact_window: Option<u32>,
        idle_compaction: ice::provider::claude::IdleCompaction,
    },
    Start {
        mcp_servers: &'a Value,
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
        system_instructions: Option<&'a str>,
        output_instructions: Option<&'a str>,
    },
    ContinueWake {
        previous_turn_id: &'a str,
        turn_id: &'a str,
    },
    Steer {
        turn_id: &'a str,
        message_id: &'a str,
        text: &'a str,
        files: Vec<File<'a>>,
    },
    Interrupt {
        turn_id: &'a str,
    },
    Background {
        turn_id: &'a str,
        request_id: uuid::Uuid,
        command: &'a ice_provider::BackgroundCommand,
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
        auth_label: Option<String>,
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
    SteerReply {
        message_id: String,
        error: Option<String>,
    },
    InputIncluded {
        message_id: String,
    },
    BackgroundReply {
        request_id: uuid::Uuid,
        result: Option<Value>,
        error: Option<String>,
    },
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
        #[serde(default)]
        background_commands: bool,
    },
    BackgroundWake,
    BackgroundFinished {
        #[serde(default)]
        failed: bool,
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
    resolved_model: Option<String>,
    backend_slug: Option<String>,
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

// Bundled fallback Claude model-manifest. Runtime gateway
// routes and explicitly configured custom models remain independently selectable.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogEntry {
    slug: String,
    name: String,
    aliases: Vec<String>,
    minimum: Option<String>,
    efforts: Vec<String>,
    default_effort: Option<String>,
    fast: bool,
    default: bool,
}
pub(super) fn catalog(
    models: Vec<Model>,
    runtime: &mut super::ProviderRuntime,
) -> std::io::Result<Vec<ProviderModel>> {
    let version = runtime
        .version
        .as_deref()
        .and_then(|v| semver::Version::parse(v).ok());
    let entries: Vec<CatalogEntry> = serde_json::from_str(include_str!("catalog.json"))?;
    let mut known = std::collections::BTreeMap::new();
    let mut catalog = Vec::new();
    for entry in entries {
        if entry
            .minimum
            .as_deref()
            .and_then(|v| semver::Version::parse(v).ok())
            .is_some_and(|min| version.as_ref().is_none_or(|v| *v < min))
        {
            continue;
        }
        known.insert(entry.slug.to_lowercase(), entry.slug.clone());
        for alias in entry.aliases {
            known.insert(alias.to_lowercase(), entry.slug.clone());
        }
        catalog.push(ProviderModel {
            slug: entry.slug,
            name: entry.name,
            is_default: entry.default,
            supports_fast: entry.fast,
            fast_service_tier: None,
            reasoning_efforts: entry.efforts,
            default_reasoning_effort: entry.default_effort,
        });
    }
    let models = models.into_iter().filter_map(|mut model| {
        if model.value == "default" {
            return None;
        }
        if let Some(slug) = model
            .backend_slug
            .as_ref()
            .and_then(|s| known.get(&s.to_lowercase()))
        {
            runtime
                .claude_model_routes
                .entry(slug.clone())
                .or_insert(model.value);
            return None;
        }
        if known.contains_key(&model.value.to_lowercase()) {
            let resolved = model.resolved_model.take()?;
            let cleaned = strip_context_suffix(&resolved);
            if cleaned.is_empty() || known.contains_key(&cleaned.to_lowercase()) {
                return None;
            }
            model.value = cleaned.to_owned();
        } else {
            let cleaned = strip_context_suffix(&model.value);
            if !cleaned.is_empty() && !known.contains_key(&cleaned.to_lowercase()) {
                model.value = cleaned.to_owned();
            }
        }
        Some(model)
    });
    catalog.extend(reported_models(models));
    Ok(catalog)
}

fn strip_context_suffix(model: &str) -> &str {
    let trimmed = model.trim();
    if let Some(open) = trimmed.rfind('[')
        && trimmed.ends_with(']')
        && open > 0
    {
        return trimmed[..open].trim();
    }
    trimmed
}

fn reported_models(models: impl Iterator<Item = Model>) -> Vec<ProviderModel> {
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
