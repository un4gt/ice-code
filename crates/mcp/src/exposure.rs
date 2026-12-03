use crate::ice_definition;
use rmcp::model::Tool;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Exposure {
    Direct,
    Deferred,
    Proxy,
}

impl Exposure {
    pub fn from_header(value: Option<&str>) -> Self {
        match value {
            Some("deferred") => Self::Deferred,
            Some("deferred-proxy") => Self::Proxy,
            _ => Self::Direct,
        }
    }

    pub fn lists(self, name: &str, loaded: Option<&HashSet<String>>) -> bool {
        match self {
            Self::Direct => !matches!(name, "tool_search" | "tool_call"),
            Self::Proxy => matches!(
                name,
                "orchestrator_capabilities"
                    | "delegate_task"
                    | "task_status"
                    | "tool_search"
                    | "tool_call"
            ),
            Self::Deferred => {
                matches!(
                    name,
                    "orchestrator_capabilities" | "delegate_task" | "task_status" | "tool_search"
                ) || loaded.is_some_and(|names| names.contains(name))
            }
        }
    }

    pub fn search(self, available: &[&Tool], query: &str, ice_names: bool) -> Vec<Value> {
        let query = query.to_ascii_lowercase();
        let mut terms: Vec<_> = query
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|s| !s.is_empty())
            .collect();
        if self == Self::Proxy
            && terms
                .iter()
                .any(|s| matches!(*s, "remind" | "reminder" | "reminders"))
        {
            terms.push("schedule_task");
        }
        let mut matches = Vec::new();
        for &tool in available {
            let value = if ice_names {
                ice_definition(tool)
            } else {
                json!(tool)
            };
            let name = value["name"].as_str().unwrap_or_default();
            let description = value["description"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let score: u32 = terms
                .iter()
                .map(|term| {
                    if name == *term {
                        100
                    } else if name.contains(term) {
                        3
                    } else if description.contains(term) {
                        1
                    } else {
                        0
                    }
                })
                .sum();
            if score > 0 {
                matches.push((score, value));
            }
        }
        matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let mut results = Vec::new();
        for (_, value) in matches.into_iter().take(10) {
            let mut entry = json!({"name":value["name"],"description":value["description"]});
            if self == Self::Proxy {
                entry["inputSchema"] = value["inputSchema"].clone();
            }
            results.push(entry);
            if self == Self::Proxy && json!({"tools":results}).to_string().len() > 8000 {
                if let Some(last) = results.last_mut().and_then(Value::as_object_mut) {
                    last.remove("inputSchema");
                }
                if json!({"tools":results}).to_string().len() > 8000 {
                    results.pop();
                    if results.is_empty() {
                        let description = value["description"]
                            .as_str()
                            .unwrap_or_default()
                            .chars()
                            .take(200)
                            .collect::<String>();
                        results.push(json!({"name":value["name"],"description":format!("{description} (Truncated: exceeds response budget.)")}));
                    }
                    break;
                }
            }
        }
        results
    }
}
