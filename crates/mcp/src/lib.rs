//! MCP wire contracts shared by the run-scoped and shared HTTP endpoints.
use rmcp::{ErrorData, model::Tool};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

pub mod delegation;
mod exposure;
pub use exposure::Exposure;
mod error;
pub use error::{Error, Result};

pub const ADVERTISED: &str = include_str!("advertised.json");

pub static DEFINITIONS: LazyLock<BTreeMap<String, Tool>> =
    LazyLock::new(|| serde_json::from_str(ADVERTISED).expect("built-in MCP definitions"));
pub fn tools() -> impl Iterator<Item = &'static Tool> {
    DEFINITIONS
        .values()
        .filter(|tool| !matches!(tool.name.as_ref(), "tool_search" | "tool_call"))
}

pub fn reference_name(name: &str) -> std::borrow::Cow<'_, str> {
    match name.strip_prefix("ice_") {
        Some(suffix) => format!("t3_{suffix}").into(),
        None => name.into(),
    }
}

pub fn ice_name(name: &str) -> std::borrow::Cow<'_, str> {
    match name.strip_prefix("t3_") {
        Some(suffix) => format!("ice_{suffix}").into(),
        None => name.into(),
    }
}

pub fn ice_definition(tool: &Tool) -> Value {
    let mut value = json!(tool);
    value["name"] = json!(ice_name(&tool.name));
    if let Some(description) = &tool.description {
        value["description"] = json!(
            description
                .replace("t3_", "ice_")
                .replace("T3 Code", "Ice Code")
        );
    }
    value
}

pub fn validate_arguments(name: &str, args: &Value) -> std::result::Result<(), ErrorData> {
    static VALIDATORS: LazyLock<BTreeMap<String, jsonschema::Validator>> = LazyLock::new(|| {
        let schemas: BTreeMap<String, Value> = serde_json::from_str(include_str!("arguments.json"))
            .expect("built-in MCP input schemas");
        schemas
            .into_iter()
            .map(|(name, mut schema)| {
                schema["additionalProperties"] = Value::Bool(false);
                (
                    name,
                    jsonschema::validator_for(&schema).expect("built-in advertised schema"),
                )
            })
            .collect()
    });
    let validator = VALIDATORS
        .get(name)
        .ok_or_else(|| ErrorData::invalid_params("Unknown tool", None))?;
    validator.validate(args).map_err(|e| {
        ErrorData::invalid_params(
            format!(
                "Invalid arguments at {}: {}",
                e.instance_path, e.schema_path
            ),
            None,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_optional_tool_arguments_follow_the_reference_schema() {
        assert!(validate_arguments("t3_worktree_status", &json!({})).is_ok());
        assert!(validate_arguments("t3_project_list", &json!({"cursor": null})).is_ok());
        assert!(validate_arguments("t3_worktree_status", &json!({"cursor": null})).is_err());
    }
}
