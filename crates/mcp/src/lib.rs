//! MCP wire contracts shared by the run-scoped and shared HTTP endpoints.
use rmcp::model::Tool;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

pub mod delegation;
pub mod html_osr;
pub mod preview;
mod validate;
pub use validate::validate_arguments;

pub fn tool_result(value: Value) -> rmcp::model::CallToolResult {
    use rmcp::model::{CallToolResult, ContentBlock};
    let Some(data) = value["screenshot"]["data"]
        .as_str()
        .filter(|_| value["screenshot"]["mimeType"] == "image/png")
    else {
        return CallToolResult::structured(value);
    };
    let image = ContentBlock::image(data, "image/png");
    let mut metadata = value.clone();
    if let Some(image) = metadata["screenshot"].as_object_mut() {
        image.remove("data");
    }
    let mut result = CallToolResult::success(vec![ContentBlock::text(metadata.to_string()), image]);
    result.structured_content = Some(value);
    result
}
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

fn rewrite_ice_text(text: &str) -> String {
    let text = text
        .replace("t3-thread://", "ice-thread://")
        .replace("t3_", "ice_")
        .replace("T3 Code", "Ice Code")
        .replace("T3 Connect", "Ice Code");
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if text[i..].starts_with("T3") {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let next_ok = i + 2 == bytes.len() || !bytes[i + 2].is_ascii_alphanumeric();
            if prev_ok && next_ok {
                out.push_str("Ice Code");
                i += 2;
                continue;
            }
        }
        if let Some(ch) = text[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn rewrite_ice_schema_text(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, val) in map.iter_mut() {
                if matches!(key.as_str(), "description" | "title")
                    && let Some(text) = val.as_str()
                {
                    *val = Value::String(rewrite_ice_text(text));
                } else {
                    rewrite_ice_schema_text(val);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_ice_schema_text(item);
            }
        }
        _ => {}
    }
}

pub fn ice_definition(tool: &Tool) -> Value {
    let mut value = json!(tool);
    value["name"] = json!(ice_name(&tool.name));
    rewrite_ice_schema_text(&mut value);
    value
}

pub fn ice_tool(tool: &Tool) -> Tool {
    serde_json::from_value(ice_definition(tool)).unwrap_or_else(|_| tool.clone())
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

    #[test]
    fn ice_definitions_rewrite_all_t3_names_and_branding() {
        fn check_no_t3(value: &Value, path: &str) {
            match value {
                Value::Object(map) => {
                    for (k, v) in map {
                        check_no_t3(v, &format!("{path}.{k}"));
                    }
                }
                Value::Array(items) => {
                    for (i, v) in items.iter().enumerate() {
                        check_no_t3(v, &format!("{path}[{i}]"));
                    }
                }
                Value::String(s) => {
                    assert!(
                        !s.contains("t3_") && !s.contains("t3-thread://") && !s.contains("T3"),
                        "residual T3 reference at {path}: {s}"
                    );
                }
                _ => {}
            }
        }
        for tool in DEFINITIONS.values() {
            let def = ice_definition(tool);
            let name = def["name"].as_str().unwrap_or_default();
            assert!(
                !name.starts_with("t3_"),
                "tool name kept t3_ prefix: {name}"
            );
            check_no_t3(&def, name);
            let typed = ice_tool(tool);
            assert_eq!(typed.name.as_ref(), name);
            check_no_t3(&json!(typed), name);
        }
    }
}
