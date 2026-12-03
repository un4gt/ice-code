use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use t3coder_core::{
    orchestration::{ModelSelection, PermissionMode, ProviderModel, TurnOptions},
    provider::{
        AuthStatus, ModelConfig, ProviderCatalog, ProviderCatalogs, ProviderDriver,
        catalog_model_config,
    },
};

use crate::{Error, Result};

pub fn runtime_rank(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::Supervised => 0,
        PermissionMode::AutoAcceptEdits => 1,
        PermissionMode::Auto => 2,
        PermissionMode::FullAccess => 3,
    }
}

fn constraint(catalog: &ProviderCatalog, project: &str) -> Option<String> {
    if !catalog.enabled_for(Some(project)) {
        return Some(format!(
            "{} is disabled for this project.",
            catalog.display_name
        ));
    }
    if !catalog.available {
        return Some(
            catalog
                .error
                .clone()
                .unwrap_or_else(|| format!("{} is unavailable.", catalog.display_name)),
        );
    }
    (catalog.runtime.auth == AuthStatus::Unauthenticated)
        .then(|| format!("{} is not authenticated.", catalog.display_name))
}

fn effort_key(driver: ProviderDriver) -> &'static str {
    match driver {
        ProviderDriver::Pi => "thinking",
        ProviderDriver::Claude => "effort",
        _ => "reasoningEffort",
    }
}

pub fn model_config(
    catalogs: &ProviderCatalogs,
    selection: &ModelSelection,
    options: &TurnOptions,
) -> Value {
    let mut result = catalog_model_config(catalogs, selection, options);
    if let Some(provider) = catalogs.get(&selection.instance_id)
        && let Some(values) = result["options"].as_array_mut()
    {
        for option in values {
            if option["id"] == "reasoningEffort" {
                option["id"] = json!(effort_key(provider.driver));
            }
        }
    }
    result
}

fn describe_model(driver: ProviderDriver, model: &ProviderModel) -> Value {
    let mut options = Vec::new();
    if !model.reasoning_efforts.is_empty() {
        let mut effort = json!({"id":effort_key(driver),"values":model.reasoning_efforts});
        if let Some(default) = &model.default_reasoning_effort {
            effort["default"] = json!(default);
        }
        options.push(effort);
    }
    if let Some(tier) = &model.fast_service_tier {
        options.push(json!({"id":"serviceTier","values":["default",tier.id],"default":tier.id_for(tier.default_speed())}));
    } else if model.supports_fast {
        options.push(json!({"id":"fastMode","values":[true,false],"default":false}));
    }
    let mut output = json!({"id":model.slug});
    if model.name != model.slug {
        output["label"] = json!(model.name);
    }
    if !options.is_empty() {
        output["options"] = json!(options);
    }
    output
}

pub fn provider_capabilities(
    catalog: &ProviderCatalog,
    inherited: &ModelSelection,
    project: &str,
    parent_mode: PermissionMode,
    search: Option<&str>,
) -> Value {
    let provider = format!(
        "{} {} {}",
        catalog.instance_id,
        catalog.display_name,
        catalog.driver.driver_kind()
    )
    .to_lowercase();
    let terms: Vec<_> = search
        .unwrap_or_default()
        .split_whitespace()
        .filter(|term| !provider.split_whitespace().any(|part| part == *term))
        .collect();
    let mut models: Vec<_> = catalog
        .models
        .iter()
        .filter(|entry| {
            let text = format!("{} {}", entry.slug, entry.name).to_lowercase();
            terms.iter().all(|term| text.contains(term))
        })
        .collect();
    if search.is_none() {
        models.sort_by_key(|m| {
            (
                !(catalog.instance_id == inherited.instance_id && m.slug == inherited.model),
                !m.is_default,
            )
        });
    }
    let limit = if search.is_some() { 25 } else { 8 };
    let omitted = models.len().saturating_sub(limit);
    models.truncate(limit);
    let modes: Vec<_> = catalog
        .driver
        .permissions()
        .iter()
        .filter(|mode| runtime_rank(**mode) <= runtime_rank(parent_mode))
        .collect();
    let mut constraints: Vec<_> = constraint(catalog, project).into_iter().collect();
    if modes.is_empty() {
        constraints
            .push("No supported runtime mode is within the caller's permissions.".to_owned());
    }
    json!({"providerInstanceId":catalog.instance_id,"driverKind":catalog.driver.driver_kind(),"displayName":catalog.display_name,
        "models":models.into_iter().map(|m|describe_model(catalog.driver,m)).collect::<Vec<_>>(),"omittedModels":omitted,
        "runtimeModes":modes,"canRunChildTask":constraints.is_empty(),"canRunCrossProviderChildTask":constraints.is_empty(),"constraints":constraints})
}

pub fn runtime_mode(
    driver: ProviderDriver,
    parent: PermissionMode,
    requested: Option<PermissionMode>,
) -> Result<PermissionMode> {
    if let Some(mode) = requested {
        if runtime_rank(mode) > runtime_rank(parent) {
            return Err(Error::code(
                "runtime_mode_escalation_denied",
                "Child permissions exceed the parent.",
            ));
        }
        if !driver.permissions().contains(&mode) {
            return Err(Error::invalid(format!(
                "{} does not support the requested runtime mode.",
                driver.label()
            )));
        }
        return Ok(mode);
    }
    driver
        .permissions()
        .iter()
        .copied()
        .filter(|mode| runtime_rank(*mode) <= runtime_rank(parent))
        .max_by_key(|mode| runtime_rank(*mode))
        .ok_or_else(|| {
            Error::code(
                "runtime_mode_escalation_denied",
                format!(
                    "{} has no supported mode within the caller's permissions.",
                    driver.label()
                ),
            )
        })
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTarget {
    provider_instance_id: Option<String>,
    driver_kind: Option<String>,
    model: Option<String>,
    options: Option<Options>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Options {
    List(Vec<Selection>),
    Map(BTreeMap<String, Value>),
}
#[derive(Deserialize)]
struct Selection {
    id: String,
    value: Value,
}

impl ProviderTarget {
    pub fn resolve(
        &self,
        catalogs: &ProviderCatalogs,
        inherited: &ModelSelection,
        defaults: &TurnOptions,
        project: &str,
        child_project: &str,
    ) -> Result<ModelConfig> {
        let enabled = |catalog: &ProviderCatalog| {
            constraint(catalog, project).or_else(|| constraint(catalog, child_project))
        };
        let catalog = if let Some(id) = &self.provider_instance_id {
            catalogs.get(id).ok_or_else(|| {
                Error::code(
                    "provider_unavailable",
                    format!("Provider instance {id} is not registered."),
                )
            })?
        } else if let Some(driver) = &self.driver_kind {
            catalogs
                .values()
                .filter(|c| c.driver.driver_kind() == driver && enabled(c).is_none())
                .min_by_key(|c| c.instance_id != inherited.instance_id)
                .ok_or_else(|| {
                    Error::code(
                        "provider_unavailable",
                        format!("No available instance of {driver} is enabled for this project."),
                    )
                })?
        } else {
            catalogs.get(&inherited.instance_id).ok_or_else(|| {
                Error::code(
                    "provider_unavailable",
                    "Inherited provider is no longer registered.",
                )
            })?
        };
        if self
            .driver_kind
            .as_ref()
            .is_some_and(|driver| driver != catalog.driver.driver_kind())
        {
            return Err(Error::invalid(format!(
                "{} uses driver {}.",
                catalog.instance_id,
                catalog.driver.driver_kind()
            )));
        }
        if let Some(reason) = enabled(catalog) {
            return Err(Error::code("provider_unavailable", reason));
        }
        let same_instance = catalog.instance_id == inherited.instance_id;
        let model = self
            .model
            .as_deref()
            .or_else(|| {
                if same_instance {
                    Some(inherited.model.as_str())
                } else {
                    catalog
                        .models
                        .iter()
                        .find(|m| m.is_default)
                        .or(catalog.models.first())
                        .map(|m| m.slug.as_str())
                }
            })
            .ok_or_else(|| {
                Error::code(
                    "model_unavailable",
                    "The target provider has no default model.",
                )
            })?;
        let advertised = catalog.models.iter().find(|m| m.matches_slug(model));
        if !catalog.models.is_empty() && self.model.is_some() && advertised.is_none() {
            return Err(Error::code(
                "model_unavailable",
                format!("Model {model} is unavailable on {}.", catalog.instance_id),
            ));
        }
        let selection = ModelSelection {
            instance_id: catalog.instance_id.clone(),
            model: model.to_owned(),
        };
        let mut values = BTreeMap::new();
        if selection == *inherited
            && let Some(options) = model_config(catalogs, inherited, defaults)["options"].as_array()
        {
            for item in options {
                if let Some(key) = item["id"].as_str() {
                    values.insert(key.to_owned(), item["value"].clone());
                }
            }
        }
        let requested: Option<Vec<_>> = match &self.options {
            Some(Options::List(options)) => {
                Some(options.iter().map(|s| (&s.id, &s.value)).collect())
            }
            Some(Options::Map(options)) => Some(options.iter().collect()),
            None => None,
        };
        if let Some(requested) = requested {
            if requested.is_empty() {
                values.clear();
            }
            let descriptors = advertised.map(|m| describe_model(catalog.driver, m));
            let mut seen = BTreeSet::new();
            for (key, value) in requested {
                let key = match key.as_str() {
                    "reasoningEffort" | "effort" => effort_key(catalog.driver),
                    other => other,
                };
                // Previous Ice clients sent fastMode for service-tier models.
                let fast_tier = advertised.and_then(|m| m.fast_service_tier.as_ref());
                let (key, value) = match (key, value.as_bool(), fast_tier) {
                    ("fastMode", Some(fast), Some(tier)) => (
                        "serviceTier",
                        json!(if fast { tier.id.as_str() } else { "default" }),
                    ),
                    _ => (key, value.clone()),
                };
                if !seen.insert(key) {
                    return Err(Error::invalid(format!(
                        "Option {key} was specified more than once."
                    )));
                }
                let valid = descriptors
                    .as_ref()
                    .and_then(|m| m["options"].as_array())
                    .is_none_or(|opts| {
                        opts.iter().any(|opt| {
                            opt["id"] == key
                                && opt["values"].as_array().is_some_and(|v| v.contains(&value))
                        })
                    });
                if !valid {
                    return Err(Error::invalid(format!(
                        "Model {model} on {} does not offer {key}={value}.",
                        catalog.instance_id
                    )));
                }
                values.insert(key.to_owned(), value);
            }
        }
        let options: Vec<_> = values
            .into_iter()
            .map(|(id, value)| json!({"id":id,"value":value}))
            .collect();
        serde_json::from_value(
            json!({"instanceId":selection.instance_id,"model":selection.model,"options":options}),
        )
        .map_err(|e| Error::invalid(e.to_string()))
    }
}
