use std::io;

use ice::orchestration::{FastServiceTier, ProviderModel};
use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    rpc::{Reply, Rpc, invalid},
    session::State,
};

#[derive(Deserialize, PartialEq, Eq)]
pub(super) struct ModelId {
    provider: String,
    id: String,
}

#[derive(Deserialize)]
pub(super) struct Model {
    #[serde(flatten)]
    pub(super) identity: ModelId,
    #[serde(default)]
    name: String,
    #[serde(default)]
    input: Vec<String>,
    #[serde(default)]
    api: String,
    #[serde(default, rename = "serviceTiers")]
    service_tiers: Value,
    #[serde(default)]
    reasoning: bool,
    #[serde(default, rename = "thinkingLevelMap")]
    thinking_levels: Value,
}

impl Model {
    pub(super) fn fast_tier(&self) -> Option<FastServiceTier> {
        FastServiceTier::from_catalog(
            self.service_tiers
                .as_array()?
                .iter()
                .filter_map(|tier| tier["id"].as_str())
                .filter(|id| self.api != "anthropic-messages" || *id == "fast"),
            None,
        )
    }

    pub(super) fn has_images(&self) -> bool {
        self.input.iter().any(|input| input == "image")
    }
}

impl ModelId {
    pub(super) fn slug(&self) -> String {
        model_slug(&self.provider, &self.id)
    }

    async fn select(&self, rpc: &mut Rpc) -> io::Result<Reply> {
        rpc.call(json!({"type":"set_model", "provider":self.provider, "modelId":self.id}))
            .await
    }
}

pub fn model_slug(provider: &str, id: &str) -> String {
    // Escape the provider component so e.g. ("a/b", "c") and ("a", "b/c") differ.
    format!("{}/{id}", provider.replace('%', "%25").replace('/', "%2F"))
}

pub(super) async fn available(rpc: &mut Rpc) -> io::Result<Vec<Model>> {
    let mut data = rpc
        .call(json!({"type":"get_available_models"}))
        .await?
        .data("get_available_models")?;
    let models = data
        .get_mut("models")
        .map(Value::take)
        .ok_or_else(|| invalid("Pi model directory is missing its models"))?;
    let models: Vec<Model> =
        serde_json::from_value(models).map_err(|_| invalid("Invalid Pi model directory"))?;
    if models
        .iter()
        .any(|model| model.identity.provider.is_empty() || model.identity.id.is_empty())
    {
        return Err(invalid(
            "Pi model directory contains an invalid model identity",
        ));
    }
    Ok(models)
}

pub(super) async fn discover(rpc: &mut Rpc) -> io::Result<Vec<ProviderModel>> {
    let state = rpc
        .call(json!({"type":"get_state"}))
        .await?
        .data("get_state")?;
    let current: Option<ModelId> = serde_json::from_value(state["model"].clone()).ok();
    let mut catalog = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for model in available(rpc).await? {
        let slug = model.identity.slug();
        if !seen.insert(slug.clone()) {
            continue;
        }
        let levels: Vec<String> = ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
            .into_iter()
            .filter(|level| {
                model.reasoning
                    && match model.thinking_levels.get(*level) {
                        Some(value) => !value.is_null(),
                        None => !matches!(*level, "xhigh" | "max"),
                    }
            })
            .map(str::to_owned)
            .collect();
        let is_active = current.as_ref() == Some(&model.identity);
        let default_reasoning_effort = state["thinkingLevel"]
            .as_str()
            .filter(|v| is_active && levels.iter().any(|e| e == v))
            .map(str::to_owned);
        let fast_service_tier = model.fast_tier();
        catalog.push(ProviderModel {
            name: if model.name.is_empty() {
                slug.clone()
            } else {
                model.name
            },
            slug,
            is_default: false,
            reasoning_efforts: levels,
            default_reasoning_effort,
            supports_fast: fast_service_tier.is_some(),
            fast_service_tier,
        });
    }
    if !catalog.is_empty() {
        catalog.insert(
            0,
            ProviderModel {
                slug: "default".into(),
                name: "Pi default".into(),
                is_default: true,
                reasoning_efforts: Vec::new(),
                default_reasoning_effort: None,
                supports_fast: false,
                fast_service_tier: None,
            },
        );
    }
    Ok(catalog)
}

pub(super) async fn configure(
    rpc: &mut Rpc,
    state: &State,
    slug: Option<&str>,
    effort: Option<&str>,
) -> io::Result<Model> {
    let models = available(rpc).await?;
    if models.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            ProviderFailure::new(
                FailureCode::ModelOptionsUnavailable,
                FailureStage::Configure,
            ),
        ));
    }
    let selected = slug.filter(|v| *v != "default");
    let model = models
        .into_iter()
        .find(|model| match selected {
            Some(slug) => model.identity.slug() == slug,
            None => state.model.as_ref() == Some(&model.identity),
        })
        .ok_or_else(|| {
            if selected.is_some() {
                return io::Error::new(
                    io::ErrorKind::NotFound,
                    ProviderFailure::new(FailureCode::ModelNotOffered, FailureStage::Configure),
                );
            }
            let reason = if state.model.is_none() {
                "Pi did not report a current model. Select a model before sending."
            } else {
                "Pi's current model is not in its available model list. Select another model."
            };
            io::Error::new(io::ErrorKind::NotFound, reason)
        })?;
    if state.model.as_ref() != Some(&model.identity) {
        model.identity.select(rpc).await?.data("set_model")?;
    }
    if let Some(effort) = effort {
        let levels = thinking_levels(rpc).await?;
        if !levels.iter().any(|level| level == effort) {
            let code = if levels.is_empty() {
                FailureCode::ReasoningOptionsUnavailable
            } else {
                FailureCode::ReasoningNotOffered
            };
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                ProviderFailure::new(code, FailureStage::Configure),
            ));
        }
        rpc.call(json!({"type":"set_thinking_level", "level":effort}))
            .await?
            .data("set_thinking_level")?;
    }
    Ok(model)
}

async fn thinking_levels(rpc: &mut Rpc) -> io::Result<Vec<String>> {
    let mut data = rpc
        .call(json!({"type":"get_available_thinking_levels"}))
        .await?
        .data("get_available_thinking_levels")?;
    let levels = data
        .get_mut("levels")
        .map(Value::take)
        .ok_or_else(|| invalid("Pi thinking response is missing its levels"))?;
    serde_json::from_value(levels).map_err(|_| invalid("Invalid Pi thinking level list"))
}
