use super::connection::invalid;
use serde_json::{Value, json};
use std::io;

pub(super) enum Question {
    Choice { id: String, choices: Vec<Value> },
    Form { schema: Value, legacy: bool },
}
impl Question {
    pub(super) fn choice(tool: &Value, options: &[super::PermissionOption]) -> io::Result<Self> {
        let id = tool["toolCallId"]
            .as_str()
            .ok_or_else(|| invalid("Missing interaction ID"))?;
        let mut choices = Vec::new();
        for option in options {
            if option.option_id.is_empty()
                || choices
                    .iter()
                    .any(|v: &Value| v["value"] == option.option_id)
            {
                return Err(invalid("Invalid interaction choices"));
            }
            let label = option.name.as_deref().unwrap_or(&option.option_id);
            choices.push(json!({"label":label,"value":option.option_id}));
        }
        if choices.is_empty() {
            return Err(invalid("Empty interaction choices"));
        }
        Ok(Self::Choice {
            id: id.into(),
            choices,
        })
    }
    pub(super) fn questions(&self, title: &str) -> io::Result<Vec<Value>> {
        match self {
            Self::Choice { id, choices } => Ok(vec![
                json!({"id":id,"header":"Question","question":title,"options":choices,"allowCustomAnswer":false}),
            ]),
            Self::Form { schema, .. } => {
                let properties = schema["properties"]
                    .as_object()
                    .filter(|p| !p.is_empty() && p.len() <= 64)
                    .ok_or_else(|| invalid("Invalid elicitation form"))?;
                let mut fields: Vec<_> = properties.iter().collect();
                fields.sort_by_key(|(key, _)| {
                    let (id, other) = key
                        .strip_suffix("_other")
                        .map_or((key.as_str(), false), |s| (s, true));
                    (
                        id.strip_prefix('q')
                            .and_then(|s| s.parse::<u32>().ok())
                            .unwrap_or(u32::MAX),
                        other,
                    )
                });
                let mut questions = Vec::new();
                for (id, field) in fields {
                    if id
                        .strip_suffix("_other")
                        .is_some_and(|base| properties.contains_key(base))
                    {
                        continue;
                    }
                    let options = choices(field);
                    let multiple = field["type"] == "array";
                    let custom =
                        properties.contains_key(&format!("{id}_other")) || options.is_empty();
                    let optional = !schema["required"]
                        .as_array()
                        .is_some_and(|keys| keys.iter().any(|key| key == id));
                    questions.push(json!({
                        "id":id, "header":format!("Question {}", questions.len()+1),
                        "question": field["title"].as_str().or_else(||field["description"].as_str()).unwrap_or(id),
                        "options":options, "multiSelect":multiple, "allowCustomAnswer":custom, "optional":optional
                    }));
                }
                Ok(questions)
            }
        }
    }
    pub(super) fn cancel(&self) -> Value {
        match self {
            Self::Choice { .. } => super::permission_outcome(None),
            Self::Form { legacy: true, .. } => json!({"action":{"action":"cancel"}}),
            Self::Form { .. } => json!({"action":"cancel"}),
        }
    }
    pub(super) fn reply(&self, answers: &Value) -> io::Result<Value> {
        let values = |id: &str| answers[id]["answers"].as_array();
        match self {
            Self::Choice { id, choices } => {
                let value = values(id)
                    .and_then(|v| v.first())
                    .and_then(Value::as_str)
                    .filter(|s| choices.iter().any(|o| o["value"] == *s))
                    .ok_or_else(|| invalid("Unknown interaction choice"))?;
                Ok(super::permission_outcome(Some(value)))
            }
            Self::Form { schema, legacy } => {
                let mut content = json!({});
                for (key, field) in schema["properties"]
                    .as_object()
                    .ok_or_else(|| invalid("Invalid elicitation form"))?
                {
                    let Some(items) = values(key) else {
                        continue;
                    };
                    let other = format!("{key}_other");
                    let options = choices(field);
                    let mut items = items.clone();
                    if schema["properties"].get(&other).is_some() && !options.is_empty() {
                        let (selected, free): (Vec<_>, Vec<_>) = items
                            .into_iter()
                            .partition(|v| options.iter().any(|choice| choice["value"] == *v));
                        items = selected;
                        if !free.is_empty() {
                            content[other] = json!(
                                free.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            );
                        }
                        if items.is_empty() {
                            continue;
                        }
                    }
                    if field["type"] == "array" {
                        content[key] = json!(items);
                    } else if let Some(s) = items.first().and_then(Value::as_str) {
                        content[key] = if matches!(
                            field["type"].as_str(),
                            Some("number" | "integer" | "boolean")
                        ) {
                            serde_json::from_str(s).map_err(|_| invalid("Invalid form value"))?
                        } else {
                            json!(s)
                        };
                    }
                }
                if !jsonschema::is_valid(schema, &content) {
                    return Err(invalid("Invalid elicitation form answer"));
                }
                let reply = json!({"action":"accept","content":content});
                Ok(if *legacy {
                    json!({"action":reply})
                } else {
                    reply
                })
            }
        }
    }
}

fn choices(field: &Value) -> Vec<Value> {
    let items = if field["type"] == "array" {
        &field["items"]
    } else {
        field
    };
    items["oneOf"]
        .as_array()
        .or_else(|| items["anyOf"].as_array())
        .or_else(|| items["enum"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let value = option.as_str().or_else(|| option["const"].as_str())?;
            Some(json!({"value":value,"label":option["title"].as_str().unwrap_or(value)}))
        })
        .collect()
}
