use std::{io, path::PathBuf};

use ice::orchestration::ProviderModel;
use ice::provider::failure::{FailureCode, FailureStage};
use serde::Deserialize;
use serde_json::Value;

use super::connection::invalid;

const DEFAULT_MODEL: &str = "default";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Initialize {
    pub(super) protocol_version: u16,
    pub(super) agent_capabilities: Option<Capabilities>,
    pub(super) auth_methods: Option<Vec<AuthMethod>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Capabilities {
    #[serde(default)]
    pub(super) prompt_capabilities: Value,
    #[serde(default)]
    pub(super) mcp_capabilities: McpCapabilities,
    auth: Option<serde_json::Value>,
    load_session: Option<bool>,
    session_capabilities: Option<SessionCapabilities>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpCapabilities {
    #[serde(default)]
    pub(super) http: bool,
}

#[derive(Deserialize)]
struct SessionCapabilities {
    list: Option<serde_json::Map<String, Value>>,
    resume: Option<serde_json::Map<String, Value>>,
    close: Option<serde_json::Map<String, Value>>,
}

impl Capabilities {
    pub(super) fn can_import(&self) -> bool {
        self.load_session == Some(true)
            && self
                .session_capabilities
                .as_ref()
                .is_some_and(|s| s.list.is_some())
    }

    pub(super) fn can_logout(&self) -> bool {
        self.auth
            .as_ref()
            .and_then(|a| a.get("logout"))
            .is_some_and(|v| v.is_object() || v.as_bool() == Some(true))
    }
    pub(super) fn resume_method(&self) -> io::Result<&'static str> {
        if self.load_session == Some(true) {
            return Ok("session/load");
        }
        if self
            .session_capabilities
            .as_ref()
            .is_some_and(|caps| caps.resume.is_some())
        {
            return Ok("session/resume");
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "This ACP agent cannot reopen a session after disconnecting",
        ))
    }

    pub(super) fn can_close(&self) -> bool {
        self.session_capabilities
            .as_ref()
            .is_some_and(|caps| caps.close.is_some())
    }
}

#[derive(Deserialize)]
pub(super) struct AuthMethod {
    pub(super) id: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl AuthMethod {
    pub(super) fn is_agent(&self) -> bool {
        self.kind.as_deref().is_none_or(|kind| kind == "agent")
    }
}

pub(super) struct Session {
    pub(super) history: Option<super::history::Replay>,
    pub(super) id: String,
    pub(super) cwd: PathBuf,
    pub(super) options: Options,
    pub(super) options_stage: FailureStage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetupResponse {
    pub(super) session_id: Option<String>,
    pub(super) config_options: Option<Vec<Value>>,
}

#[derive(Default)]
pub(super) struct Options {
    model: Option<Select>,
    thought_level: Option<Select>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Select {
    id: String,
    current_value: String,
    options: Vec<Choices>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Choices {
    Value(Choice),
    Group { options: Vec<Choice> },
}

#[derive(Deserialize)]
struct Choice {
    value: String,
    name: String,
}

impl Select {
    fn choices(&self) -> impl Iterator<Item = &Choice> {
        self.options.iter().flat_map(|choices| match choices {
            Choices::Value(value) => std::slice::from_ref(value),
            Choices::Group { options } => options.as_slice(),
        })
    }

    fn change(
        &self,
        value: &str,
        unavailable: FailureCode,
        not_offered: FailureCode,
    ) -> Result<Option<String>, FailureCode> {
        if value == self.current_value {
            return Ok(None);
        }
        if self.choices().any(|choice| choice.value == value) {
            return Ok(Some(self.id.clone()));
        }
        if self.choices().next().is_none() {
            return Err(unavailable);
        }
        Err(not_offered)
    }
}

impl Options {
    pub(super) fn parse(config_options: Vec<Value>) -> io::Result<Self> {
        let mut options = Self::default();
        for option in config_options {
            if option["type"].as_str() != Some("select") {
                continue;
            }
            let model_id = option["id"] == "model";
            let select = match option["category"].as_str() {
                _ if model_id => &mut options.model,
                Some("model") => &mut options.model,
                Some("thought_level") => &mut options.thought_level,
                _ => continue,
            };
            if select.is_none() || model_id {
                *select = Some(
                    serde_json::from_value(option)
                        .map_err(|_| invalid("malformed session config selector"))?,
                );
            }
        }
        Ok(options)
    }

    pub(super) fn current_model(&self) -> Option<&str> {
        self.model
            .as_ref()
            .map(|selector| selector.current_value.as_str())
    }

    pub(super) fn current_effort(&self) -> Option<&str> {
        self.thought_level
            .as_ref()
            .map(|selector| selector.current_value.as_str())
    }

    pub(super) fn model_change(&self, value: &str) -> Result<Option<String>, FailureCode> {
        match &self.model {
            Some(selector) => selector.change(
                value,
                FailureCode::ModelOptionsUnavailable,
                FailureCode::ModelNotOffered,
            ),
            None if value == DEFAULT_MODEL => Ok(None),
            None => Err(FailureCode::ModelOptionsUnavailable),
        }
    }

    pub(super) fn effort_change(&self, value: &str) -> Result<Option<String>, FailureCode> {
        self.thought_level
            .as_ref()
            .ok_or(FailureCode::ReasoningOptionsUnavailable)?
            .change(
                value,
                FailureCode::ReasoningOptionsUnavailable,
                FailureCode::ReasoningNotOffered,
            )
    }

    pub(super) fn catalog(&self) -> Vec<ProviderModel> {
        let Some(model) = &self.model else {
            return vec![self.model(DEFAULT_MODEL, "Agent default", true)];
        };
        let mut models = Vec::new();
        for choice in model.choices() {
            if models
                .iter()
                .any(|entry: &ProviderModel| entry.slug == choice.value)
            {
                continue;
            }
            models.push(self.model(
                &choice.value,
                &choice.name,
                model.current_value == choice.value,
            ));
        }
        if !models.iter().any(|entry| entry.is_default) {
            models.insert(
                0,
                self.model(&model.current_value, &model.current_value, true),
            );
        }
        models
    }

    fn model(&self, slug: &str, name: &str, is_default: bool) -> ProviderModel {
        // Only the selected model's reasoning levels are known. Changing the
        // model can replace the entire set of config options.
        let effort = is_default.then_some(self.thought_level.as_ref()).flatten();
        let reasoning_efforts = effort
            .map(|option| {
                option
                    .choices()
                    .map(|choice| choice.value.clone())
                    .collect()
            })
            .unwrap_or_default();
        let default_reasoning_effort = effort.and_then(|option| {
            option
                .choices()
                .any(|choice| choice.value == option.current_value)
                .then(|| option.current_value.clone())
        });
        ProviderModel {
            slug: slug.to_owned(),
            name: name.to_owned(),
            is_default,
            reasoning_efforts,
            default_reasoning_effort,
            fast_service_tier: None,
            supports_fast: false,
        }
    }
}
