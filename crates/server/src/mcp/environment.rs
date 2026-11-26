use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::environment::{BackgroundActivity, Preferences, WritingStyleMode};

use super::tools::{self, Context, Result};

pub(super) fn definitions() -> Vec<Value> {
    vec![
        tools::definition(
            "ice_environment_read",
            "Read the environment's identity and preferences.",
            json!({}),
            &[],
            true,
        ),
        tools::definition(
            "ice_environment_preferences_update",
            "Update environment-wide preferences. Omitted fields are unchanged.",
            json!({"defaultThreadEnvMode":{"enum":["local","worktree",null]},
                "newWorktreesStartFromOrigin":{"type":"boolean"},"enableProviderUpdateChecks":{"type":"boolean"},
                "backgroundActivity":{"type":"object","properties":{"profile":{"enum":["balanced","performance","battery-saver"]}},"required":["profile"]},
                "sourceControlWritingStyle":{"type":"object","properties":{"mode":{"enum":["repo_conventions","conventional_commits","custom"]},
                    "customInstructions":{"type":"string"},"followChangeRequestTemplates":{"type":"boolean"}}}}),
            &[],
            false,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Patch {
    new_worktrees_start_from_origin: Option<bool>,
    enable_provider_update_checks: Option<bool>,
    background_activity: Option<BackgroundActivity>,
    source_control_writing_style: Option<WritingPatch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WritingPatch {
    mode: Option<WritingStyleMode>,
    custom_instructions: Option<String>,
    follow_change_request_templates: Option<bool>,
}

pub(super) fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    if name == "ice_environment_read" {
        let identity = context.service.environment();
        let os = match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "windows",
            "linux" => "linux",
            _ => "unknown",
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            _ => "other",
        };
        return Ok(json!({"environmentId":identity.id,"label":identity.name,
            "serverVersion":env!("CARGO_PKG_VERSION"),"platform":{"os":os,"arch":arch},
            "preferences":context.service.read(|workspace| projection(&workspace.environment_preferences))?}));
    }
    context.can_write_environment()?;
    let mode = arguments
        .get("defaultThreadEnvMode")
        .cloned()
        .map(tools::decode)
        .transpose()?;
    let input: Patch = tools::decode(arguments)?;
    let (result, _) = context.service.edit(|workspace| {
        context.active_caller(workspace)?;
        let preferences = &mut workspace.environment_preferences;
        if let Some(mode) = mode {
            preferences.default_thread_env_mode = mode;
        }
        if let Some(value) = input.new_worktrees_start_from_origin {
            preferences.new_worktrees_start_from_origin = value;
        }
        if let Some(value) = input.enable_provider_update_checks {
            preferences.enable_provider_update_checks = value;
        }
        if let Some(profile) = input.background_activity {
            preferences.background_activity = profile;
        }
        if let Some(writing) = input.source_control_writing_style {
            let style = &mut preferences.source_control_writing_style;
            if let Some(mode) = writing.mode {
                style.mode = mode;
            }
            if let Some(value) = writing.follow_change_request_templates {
                style.follow_change_request_templates = value;
            }
            if let Some(value) = writing.custom_instructions {
                style.custom_instructions = value.trim().to_owned();
            }
        }
        let value = projection(preferences);
        workspace.settings_revision = workspace.settings_revision.saturating_add(1);
        Ok(value)
    })?;
    Ok(result)
}

fn projection(preferences: &Preferences) -> Value {
    let mut value = json!(preferences);
    let instructions = &preferences.source_control_writing_style.custom_instructions;
    let mut preview = instructions.chars();
    value["sourceControlWritingStyle"]["customInstructions"] =
        json!(preview.by_ref().take(4000).collect::<String>());
    value["sourceControlWritingStyle"]["truncated"] = json!(preview.next().is_some());
    value
}
