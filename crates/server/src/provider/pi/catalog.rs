use std::io;

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::ProviderModel;

use super::{
    rpc::{Reply, Rpc, invalid},
    session::State,
};

#[derive(Deserialize)]
pub(super) struct Model {
    provider: String,
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    input: Vec<String>,
}

impl Model {
    fn slug(&self) -> String {
        // Escape the provider component so e.g. ("a/b", "c") and ("a", "b/c") differ.
        format!(
            "{}/{}",
            self.provider.replace('%', "%25").replace('/', "%2F"),
            self.id
        )
    }

    pub(super) fn has_images(&self) -> bool {
        self.input.iter().any(|input| input == "image")
    }

    fn is(&self, other: &Self) -> bool {
        self.provider == other.provider && self.id == other.id
    }

    async fn select(&self, rpc: &mut Rpc) -> io::Result<Reply> {
        rpc.call(json!({"type":"set_model", "provider":self.provider, "modelId":self.id}))
            .await
    }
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
        .any(|model| model.provider.is_empty() || model.id.is_empty())
    {
        return Err(invalid(
            "Pi model directory contains an invalid model identity",
        ));
    }
    Ok(models)
}

pub(super) async fn discover(rpc: &mut Rpc) -> io::Result<Vec<ProviderModel>> {
    let mut state = State::read(rpc).await?;
    let default = state.model.as_ref().map(Model::slug);
    let models = available(rpc).await?;
    let mut catalog: Vec<ProviderModel> = Vec::with_capacity(models.len());
    for model in models {
        let slug = model.slug();
        if catalog.iter().any(|item| item.slug == slug) {
            continue;
        }
        let is_default = default.as_ref() == Some(&slug);
        if !state
            .model
            .as_ref()
            .is_some_and(|selected| model.is(selected))
        {
            if matches!(model.select(rpc).await?, Reply::Rejected) {
                continue;
            }
            state = State::read(rpc).await?;
            if !state
                .model
                .as_ref()
                .is_some_and(|selected| model.is(selected))
            {
                return Err(invalid("Pi did not select the requested model"));
            }
        }
        let levels = thinking_levels(rpc).await?;
        let default_reasoning_effort = levels
            .contains(&state.thinking_level)
            .then(|| state.thinking_level.clone());
        catalog.push(ProviderModel {
            name: if model.name.is_empty() {
                slug.clone()
            } else {
                model.name
            },
            slug,
            is_default,
            reasoning_efforts: levels,
            default_reasoning_effort,
            supports_fast: false,
        });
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
    let model = models
        .into_iter()
        .find(|model| match slug {
            Some(slug) => model.slug() == slug,
            None => state
                .model
                .as_ref()
                .is_some_and(|selected| model.is(selected)),
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "The selected or default Pi model is unavailable",
            )
        })?;
    if !state
        .model
        .as_ref()
        .is_some_and(|selected| model.is(selected))
    {
        model.select(rpc).await?.data("set_model")?;
    }
    if let Some(effort) = effort {
        if !thinking_levels(rpc)
            .await?
            .iter()
            .any(|level| level == effort)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Thinking level is unavailable for the selected Pi model",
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
