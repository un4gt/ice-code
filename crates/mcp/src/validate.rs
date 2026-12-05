use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, RwLock},
};

use rmcp::ErrorData;
use serde_json::{Number, Value};

static SCHEMAS: LazyLock<BTreeMap<String, Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("arguments.json")).expect("built-in MCP input schemas")
});

enum ValidationError {
    Invalid {
        instance_path: String,
        schema_path: String,
    },
    Internal(String),
}

enum Segment<'a> {
    Root,
    Key(&'a str),
    Index(usize),
}

struct Path<'a> {
    parent: Option<&'a Path<'a>>,
    segment: Segment<'a>,
}

impl<'a> Path<'a> {
    fn root() -> Self {
        Self {
            parent: None,
            segment: Segment::Root,
        }
    }

    fn key(&'a self, name: &'a str) -> Self {
        Self {
            parent: Some(self),
            segment: Segment::Key(name),
        }
    }

    fn index(&'a self, index: usize) -> Self {
        Self {
            parent: Some(self),
            segment: Segment::Index(index),
        }
    }

    fn to_pointer(&self) -> String {
        let mut parts = Vec::new();
        let mut cursor = Some(self);
        while let Some(node) = cursor {
            match node.segment {
                Segment::Root => {}
                Segment::Key(name) => {
                    parts.push(name.replace('~', "~0").replace('/', "~1"));
                }
                Segment::Index(index) => parts.push(index.to_string()),
            }
            cursor = node.parent;
        }
        parts.reverse();
        let mut pointer = String::new();
        for part in parts {
            pointer.push('/');
            pointer.push_str(&part);
        }
        pointer
    }
}

fn invalid(instance_path: &Path<'_>, schema_path: &Path<'_>) -> ValidationError {
    ValidationError::Invalid {
        instance_path: instance_path.to_pointer(),
        schema_path: schema_path.to_pointer(),
    }
}

fn matches_type(value: &Value, expected: &str) -> bool {
    match expected {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "number" => value.is_number(),
        "integer" => match value {
            Value::Number(number) => {
                number.is_i64()
                    || number.is_u64()
                    || number
                        .as_f64()
                        .is_some_and(|float| float.is_finite() && float.fract() == 0.0)
            }
            _ => false,
        },
        _ => false,
    }
}

fn compare_numbers(left: &Number, right: &Number) -> Option<Ordering> {
    if let (Some(a), Some(b)) = (left.as_i64(), right.as_i64()) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (left.as_u64(), right.as_u64()) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (left.as_i64(), right.as_u64()) {
        return Some(if a < 0 {
            Ordering::Less
        } else {
            (a as u64).cmp(&b)
        });
    }
    if let (Some(a), Some(b)) = (left.as_u64(), right.as_i64()) {
        return Some(if b < 0 {
            Ordering::Greater
        } else {
            a.cmp(&(b as u64))
        });
    }
    left.as_f64()
        .zip(right.as_f64())
        .and_then(|(a, b)| a.partial_cmp(&b))
}

fn json_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => compare_numbers(a, b) == Some(Ordering::Equal),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| json_equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| json_equal(value, other)))
        }
        _ => left == right,
    }
}

fn matches_pattern(pattern: &str, text: &str) -> Result<bool, String> {
    static PATTERNS: LazyLock<RwLock<HashMap<String, regex::Regex>>> =
        LazyLock::new(|| RwLock::new(HashMap::new()));

    if let Ok(cache) = PATTERNS.read()
        && let Some(compiled) = cache.get(pattern)
    {
        return Ok(compiled.is_match(text));
    }
    let compiled = regex::Regex::new(pattern)
        .map_err(|error| format!("Invalid MCP schema pattern {pattern:?}: {error}"))?;
    let matched = compiled.is_match(text);
    if let Ok(mut cache) = PATTERNS.write() {
        cache.entry(pattern.to_owned()).or_insert(compiled);
    }
    Ok(matched)
}

fn validate_node(
    schema: &Value,
    instance: &Value,
    instance_path: &Path<'_>,
    schema_path: &Path<'_>,
    forbid_additional: bool,
) -> Result<(), ValidationError> {
    match schema {
        Value::Bool(true) => Ok(()),
        Value::Bool(false) => Err(invalid(instance_path, schema_path)),
        Value::Object(map) => {
            if let Some(expected) = map.get("type") {
                let ok = match expected {
                    Value::String(kind) => matches_type(instance, kind),
                    Value::Array(kinds) => kinds
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|kind| matches_type(instance, kind)),
                    _ => false,
                };
                if !ok {
                    return Err(invalid(instance_path, &schema_path.key("type")));
                }
            }

            if let Some(expected) = map.get("const")
                && !json_equal(instance, expected)
            {
                return Err(invalid(instance_path, &schema_path.key("const")));
            }

            if let Some(Value::Array(allowed)) = map.get("enum")
                && !allowed
                    .iter()
                    .any(|candidate| json_equal(instance, candidate))
            {
                return Err(invalid(instance_path, &schema_path.key("enum")));
            }

            if let Value::Number(number) = instance {
                if let Some(Value::Number(bound)) = map.get("minimum")
                    && compare_numbers(number, bound) == Some(Ordering::Less)
                {
                    return Err(invalid(instance_path, &schema_path.key("minimum")));
                }
                if let Some(Value::Number(bound)) = map.get("maximum")
                    && compare_numbers(number, bound) == Some(Ordering::Greater)
                {
                    return Err(invalid(instance_path, &schema_path.key("maximum")));
                }
                if let Some(Value::Number(bound)) = map.get("exclusiveMinimum")
                    && matches!(
                        compare_numbers(number, bound),
                        Some(Ordering::Less | Ordering::Equal)
                    )
                {
                    return Err(invalid(instance_path, &schema_path.key("exclusiveMinimum")));
                }
                if let Some(Value::Number(bound)) = map.get("exclusiveMaximum")
                    && matches!(
                        compare_numbers(number, bound),
                        Some(Ordering::Greater | Ordering::Equal)
                    )
                {
                    return Err(invalid(instance_path, &schema_path.key("exclusiveMaximum")));
                }
            }

            if let Value::String(text) = instance {
                if let Some(min) = map.get("minLength").and_then(Value::as_u64)
                    && (text.chars().count() as u64) < min
                {
                    return Err(invalid(instance_path, &schema_path.key("minLength")));
                }
                if let Some(max) = map.get("maxLength").and_then(Value::as_u64)
                    && (text.chars().count() as u64) > max
                {
                    return Err(invalid(instance_path, &schema_path.key("maxLength")));
                }
                if let Some(pattern) = map.get("pattern").and_then(Value::as_str)
                    && !matches_pattern(pattern, text).map_err(ValidationError::Internal)?
                {
                    return Err(invalid(instance_path, &schema_path.key("pattern")));
                }
            }

            if let Value::Array(items) = instance {
                if let Some(min) = map.get("minItems").and_then(Value::as_u64)
                    && (items.len() as u64) < min
                {
                    return Err(invalid(instance_path, &schema_path.key("minItems")));
                }
                if let Some(max) = map.get("maxItems").and_then(Value::as_u64)
                    && (items.len() as u64) > max
                {
                    return Err(invalid(instance_path, &schema_path.key("maxItems")));
                }
                if let Some(item_schema) = map.get("items") {
                    let items_schema_path = schema_path.key("items");
                    for (index, item) in items.iter().enumerate() {
                        validate_node(
                            item_schema,
                            item,
                            &instance_path.index(index),
                            &items_schema_path,
                            false,
                        )?;
                    }
                }
            }

            if let Value::Object(object) = instance {
                if let Some(Value::Array(required)) = map.get("required") {
                    let required_path = schema_path.key("required");
                    for key in required.iter().filter_map(Value::as_str) {
                        if !object.contains_key(key) {
                            return Err(invalid(instance_path, &required_path));
                        }
                    }
                }
                let properties = map.get("properties").and_then(Value::as_object);
                if let Some(properties) = properties {
                    let props_path = schema_path.key("properties");
                    for (key, prop_schema) in properties {
                        if let Some(value) = object.get(key) {
                            validate_node(
                                prop_schema,
                                value,
                                &instance_path.key(key),
                                &props_path.key(key),
                                false,
                            )?;
                        }
                    }
                }
                let additional = if forbid_additional {
                    Some(&Value::Bool(false))
                } else {
                    map.get("additionalProperties")
                };
                match additional {
                    Some(Value::Bool(false)) => {
                        let addl_path = schema_path.key("additionalProperties");
                        for key in object.keys() {
                            if !properties.is_some_and(|props| props.contains_key(key)) {
                                return Err(invalid(instance_path, &addl_path));
                            }
                        }
                    }
                    Some(Value::Bool(true)) | None => {}
                    Some(subschema) => {
                        let addl_path = schema_path.key("additionalProperties");
                        for (key, value) in object {
                            if !properties.is_some_and(|props| props.contains_key(key)) {
                                validate_node(
                                    subschema,
                                    value,
                                    &instance_path.key(key),
                                    &addl_path,
                                    false,
                                )?;
                            }
                        }
                    }
                }
            }

            if let Some(Value::Array(branches)) = map.get("anyOf") {
                let any_path = schema_path.key("anyOf");
                let mut matched = false;
                for (index, branch) in branches.iter().enumerate() {
                    match validate_node(
                        branch,
                        instance,
                        instance_path,
                        &any_path.index(index),
                        false,
                    ) {
                        Ok(()) => {
                            matched = true;
                            break;
                        }
                        Err(ValidationError::Invalid { .. }) => {}
                        Err(error @ ValidationError::Internal(_)) => return Err(error),
                    }
                }
                if !matched {
                    return Err(invalid(instance_path, &any_path));
                }
            }

            if let Some(Value::Array(branches)) = map.get("allOf") {
                let all_path = schema_path.key("allOf");
                for (index, branch) in branches.iter().enumerate() {
                    validate_node(
                        branch,
                        instance,
                        instance_path,
                        &all_path.index(index),
                        false,
                    )?;
                }
            }

            if let Some(Value::Array(branches)) = map.get("oneOf") {
                let one_path = schema_path.key("oneOf");
                let mut matches = 0usize;
                for (index, branch) in branches.iter().enumerate() {
                    match validate_node(
                        branch,
                        instance,
                        instance_path,
                        &one_path.index(index),
                        false,
                    ) {
                        Ok(()) => matches += 1,
                        Err(ValidationError::Invalid { .. }) => {}
                        Err(error @ ValidationError::Internal(_)) => return Err(error),
                    }
                }
                if matches != 1 {
                    return Err(invalid(instance_path, &one_path));
                }
            }

            Ok(())
        }
        _ => Err(ValidationError::Internal(format!(
            "Invalid MCP schema node at {}",
            schema_path.to_pointer()
        ))),
    }
}

pub fn validate_arguments(name: &str, args: &Value) -> std::result::Result<(), ErrorData> {
    let Some(schema) = SCHEMAS.get(name) else {
        return Err(ErrorData::invalid_params("Unknown tool", None));
    };
    let root = Path::root();
    validate_node(schema, args, &root, &root, true).map_err(|error| match error {
        ValidationError::Invalid {
            instance_path,
            schema_path,
        } => ErrorData::invalid_params(
            format!("Invalid arguments at {instance_path}: {schema_path}"),
            None,
        ),
        ValidationError::Internal(message) => ErrorData::internal_error(message, None),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SUPPORTED_KEYWORDS: &[&str] = &[
        "$schema",
        "additionalProperties",
        "allOf",
        "anyOf",
        "const",
        "contentMediaType",
        "contentSchema",
        "default",
        "description",
        "enum",
        "examples",
        "exclusiveMaximum",
        "exclusiveMinimum",
        "items",
        "maxItems",
        "maxLength",
        "maximum",
        "minItems",
        "minLength",
        "minimum",
        "oneOf",
        "pattern",
        "properties",
        "required",
        "title",
        "type",
    ];

    fn assert_supported_schema(node: &Value, path: &str) {
        let Some(map) = node.as_object() else {
            return;
        };
        for (keyword, value) in map {
            assert!(
                SUPPORTED_KEYWORDS.contains(&keyword.as_str()),
                "unsupported JSON Schema keyword `{keyword}` at {path}"
            );
            match keyword.as_str() {
                "properties" => {
                    if let Some(props) = value.as_object() {
                        for (prop, sub) in props {
                            assert_supported_schema(sub, &format!("{path}.properties.{prop}"));
                        }
                    }
                }
                "additionalProperties" | "items" | "contentSchema" => {
                    assert_supported_schema(value, &format!("{path}.{keyword}"));
                }
                "anyOf" | "allOf" | "oneOf" => {
                    if let Some(branches) = value.as_array() {
                        for (index, branch) in branches.iter().enumerate() {
                            assert_supported_schema(branch, &format!("{path}.{keyword}[{index}]"));
                        }
                    }
                }
                "pattern" => {
                    if let Some(pattern) = value.as_str() {
                        assert!(
                            matches_pattern(pattern, "").is_ok(),
                            "pattern `{pattern}` failed to compile at {path}"
                        );
                    }
                }
                _ => {}
            }
        }
    }

    #[test]
    fn all_builtin_argument_schemas_only_use_supported_keywords() {
        assert!(!SCHEMAS.is_empty());
        for (tool, schema) in SCHEMAS.iter() {
            assert_supported_schema(schema, tool);
        }
    }

    #[test]
    fn validates_nested_objects_bounds_and_patterns() {
        assert!(
            validate_arguments(
                "delegate_task",
                &json!({
                    "task": "ping",
                    "target": {
                        "driverKind": "pi",
                        "model": "v4.1-flash",
                        "options": {"thinking": "xhigh"}
                    }
                })
            )
            .is_ok()
        );
        assert!(
            validate_arguments(
                "delegate_task",
                &json!({
                    "task": "ping",
                    "target": {
                        "options": {"thinking": 123}
                    }
                })
            )
            .is_err()
        );
        assert!(
            validate_arguments(
                "schedule_task",
                &json!({
                    "schedule": {
                        "type": "interval",
                        "everyMs": 60000
                    }
                })
            )
            .is_ok()
        );
        assert!(
            validate_arguments(
                "schedule_task",
                &json!({
                    "schedule": {
                        "type": "interval",
                        "everyMs": 1000
                    }
                })
            )
            .is_err()
        );
        assert!(validate_arguments("preview_open", &json!({"url": "https://example.com"})).is_ok());
        assert!(
            validate_arguments("preview_open", &json!({"url": " https://example.com"})).is_err()
        );
        assert!(validate_arguments("preview_open", &json!({"url": ""})).is_err());
        assert!(
            validate_arguments(
                "preview_open",
                &json!({"target": {"kind": "environment-port", "port": 3000}})
            )
            .is_ok()
        );
        assert!(
            validate_arguments(
                "preview_open",
                &json!({"target": {"kind": "environment-port", "port": 0}})
            )
            .is_err()
        );
        assert!(
            validate_arguments(
                "preview_open",
                &json!({"target": {"kind": "environment-port", "port": 65536}})
            )
            .is_err()
        );
    }
}
