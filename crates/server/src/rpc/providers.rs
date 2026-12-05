use crate::ServerState;
use serde_json::{Value, json};
use std::io;

pub(super) async fn refresh(state: &ServerState, payload: &Value) -> io::Result<Value> {
    if let (Some(id), Some(cwd)) = (payload["instanceId"].as_str(), payload["cwd"].as_str()) {
        let inventory = state
            .orchestration
            .composer_inventory(
                id,
                std::path::Path::new(cwd),
                payload["fresh"].as_bool() == Some(true),
            )
            .await?;
        let mut providers = super::projection::providers(&state.orchestration.catalog.borrow());
        if let Some(provider) = providers
            .as_array_mut()
            .and_then(|rows| rows.iter_mut().find(|p| p["instanceId"] == id))
        {
            let mut snapshot = serde_json::to_value(inventory)?;
            snapshot["cwd"] = json!(cwd);
            snapshot["checkedAt"] = json!(ice::orchestration::timestamp());
            provider["workspaceSnapshots"] = json!([snapshot]);
        }
        Ok(json!({"providers":providers}))
    } else {
        state.orchestration.reload_catalog().await;
        let providers = super::projection::providers(&state.orchestration.catalog.borrow());
        Ok(json!({"providers":providers}))
    }
}

pub(super) fn instances(state: &ServerState) -> io::Result<Value> {
    let mut values = serde_json::Map::new();
    for (id, instance) in crate::provider::registry::instances(&state.orchestration.config)? {
        let mut config =
            json!({"enabled": instance.enabled(), "customModels":instance.custom_models});
        if let Some(program) = instance.command() {
            config["binaryPath"] = json!(program);
        }
        let mut entry = json!({
            "driver":instance.driver.driver_kind(),
            "displayName":instance.display_name.as_deref().unwrap_or(instance.driver.label()),
            "enabled":instance.enabled(), "config":config
        });
        if instance.driver.has_launch_settings() {
            instance.instance_settings().write_instance(&mut entry);
        }
        values.insert(id, entry);
    }
    Ok(values.into())
}

pub(super) async fn antigravity_action(
    state: &ServerState,
    payload: Value,
    owner: &str,
) -> io::Result<Value> {
    let id = payload["instanceId"]
        .as_str()
        .ok_or_else(|| super::commands::missing("Provider instance"))?;
    let action = serde_json::from_value(payload["action"].clone())?;
    Ok(json!(
        state
            .orchestration
            .antigravity_action(id, action, Some(owner))
            .await?
    ))
}

pub(super) async fn update(state: &ServerState, payload: Value) -> io::Result<Value> {
    let patch = payload["patch"]
        .as_object()
        .ok_or_else(|| super::commands::missing("Settings patch"))?;
    if let Some(mutation) = payload.get("providerInstanceMutation") {
        if patch.is_empty() && mutation["operation"] == "installClaudeRuntime" {
            let id = mutation["instanceId"]
                .as_str()
                .ok_or_else(|| super::commands::missing("Provider ID"))?;
            state.orchestration.install_claude_runtime(id).await?;
            return super::environment_config(state).map(|(settings, _)| settings);
        }
        if patch.is_empty() && mutation["operation"] == "remove" {
            let id = mutation["instanceId"]
                .as_str()
                .ok_or_else(|| super::commands::missing("Provider ID"))?;
            state.orchestration.remove_provider(id).await?;
            return super::environment_config(state).map(|(settings, _)| settings);
        }
        let operation = mutation["operation"].as_str();
        if !patch.is_empty() || !matches!(operation, Some("upsert" | "create")) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Expected an update to an existing provider",
            ));
        }
        let id = mutation["instanceId"]
            .as_str()
            .ok_or_else(|| super::commands::missing("Provider ID"))?;
        let create = operation == Some("create") || mutation["create"].as_bool() == Some(true);
        let catalog = state
            .orchestration
            .catalog
            .borrow()
            .get(id)
            .cloned()
            .or_else(|| {
                if !create {
                    return None;
                }
                let driver = serde_json::from_value(mutation["instance"]["driver"].clone()).ok()?;
                Some(crate::provider::registry::catalog(
                    id,
                    &crate::provider::registry::ProviderInstanceConfig::builtin(driver),
                ))
            })
            .ok_or_else(|| super::commands::missing("Provider"))?;
        let instance = &mutation["instance"];
        if instance["driver"] != catalog.driver.driver_kind() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Provider driver differs",
            ));
        }
        let config = &instance["config"];
        let enabled = instance["enabled"]
            .as_bool()
            .or(config["enabled"].as_bool())
            .unwrap_or(catalog.enabled);
        let name = instance["displayName"]
            .as_str()
            .unwrap_or(&catalog.display_name);
        let command = config["binaryPath"]
            .as_str()
            .or(catalog.command.as_deref())
            .unwrap_or_default();
        let custom = config
            .get("customModels")
            .map(|value| serde_json::from_value::<Vec<ice::provider::CustomModel>>(value.clone()))
            .transpose()?;
        state
            .orchestration
            .configure_provider(
                id,
                crate::provider::registry::InstanceEdit {
                    driver: catalog.driver,
                    display_name: name.into(),
                    command: command.into(),
                    enabled,
                    create,
                    custom_models: custom,
                    instance_settings: catalog
                        .instance_settings
                        .map(|c| c.read_instance(instance))
                        .transpose()?,
                },
            )
            .await?;
    } else if let Some(mutation) = payload.get("projectProviderMutation") {
        if !patch.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unexpected project settings patch",
            ));
        }
        let project = mutation["projectId"]
            .as_str()
            .ok_or_else(|| super::commands::missing("Project ID"))?;
        let id = mutation["instanceId"]
            .as_str()
            .ok_or_else(|| super::commands::missing("Provider ID"))?;
        let enabled = serde_json::from_value(
            mutation
                .get("enabled")
                .ok_or_else(|| super::commands::missing("Enabled"))?
                .clone(),
        )?;
        state
            .orchestration
            .set_project_provider(&[project.to_owned()], id, enabled)
            .await?;
    } else if patch.len() == 1
        && let Some(projects) = patch.get("projectSettingsOverrides")
    {
        state
            .orchestration
            .patch_project_providers(serde_json::from_value(projects.clone())?)
            .await?;
    } else {
        let mut patch = patch.clone();
        let idle = patch
            .remove("idleCompaction")
            .map(serde_json::from_value)
            .transpose()?;
        let guides: Option<bool> = patch
            .remove("reviewGuidesEnabled")
            .map(serde_json::from_value)
            .transpose()?;
        let prefs: ice::provider::ModelPreferencesPatch =
            serde_json::from_value(Value::Object(patch))?;
        state.orchestration.update_environment(|_, settings| {
            if let Some(mode) = idle {
                settings.preferences.idle_compaction = mode;
            }
            if let Some(enabled) = guides {
                settings.review_guides_enabled = enabled;
            }
            prefs.apply(&mut settings.preferences);
            Ok(())
        })?;
    }
    super::environment_config(state).map(|(settings, _)| settings)
}
