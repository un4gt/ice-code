use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
};

use ice::http::Method;
use ice::orchestration::{ApprovalKind, ApprovalPrompt};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use ice_provider::{DETAIL_BYTES, ProviderEvent, RequestId, Turn};

use super::{api::Api, native_id};

#[derive(Default)]
pub(super) struct Pending {
    requests: HashMap<String, Request>,
    settled: HashSet<String>,
}

enum Request {
    Approval,
    Question(Vec<Field>),
    UnsupportedForm,
}

#[derive(Deserialize)]
struct Field {
    key: String,
    #[serde(rename = "type")]
    kind: String,
    title: Option<String>,
    description: Option<String>,
    #[serde(default)]
    options: Vec<Value>,
    #[serde(default)]
    custom: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    when: Vec<Value>,
}

impl Pending {
    pub(super) fn permission(&mut self, turn: &Turn, data: &Value) -> Option<ProviderEvent> {
        let id = data["id"].as_str().filter(|id| native_id(id, "per"))?;
        let action = data["action"].as_str()?;
        if self.requests.contains_key(id) || self.settled.contains(id) {
            return None;
        }
        let resources = data["resources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        let detail = match action {
            "bash" => data["metadata"]["command"].as_str(),
            "edit" => data["metadata"]["filepath"].as_str(),
            _ => None,
        };
        let detail = match detail {
            Some(detail) => bounded(detail),
            None => {
                let mut detail = bounded(action);
                for resource in resources {
                    detail.push('\n');
                    detail.push_str(resource);
                    if detail.len() >= DETAIL_BYTES {
                        detail.truncate(detail.floor_char_boundary(DETAIL_BYTES));
                        break;
                    }
                }
                detail
            }
        };
        let kind = match action {
            "bash" => ApprovalKind::Command,
            "edit" => ApprovalKind::FileChange,
            _ => ApprovalKind::McpElicitation,
        };
        self.requests.insert(id.into(), Request::Approval);
        Some(ProviderEvent::ApprovalRequested {
            turn: turn.clone(),
            id: RequestId::String(id.into()),
            prompt: ApprovalPrompt {
                kind,
                detail: Some(detail),
                directory: data["metadata"]["workdir"].as_str().map(bounded),
                reason: data["message"].as_str().map(bounded),
                can_approve: true,
            },
        })
    }

    pub(super) fn form(&mut self, turn: &Turn, data: &Value) -> Option<ProviderEvent> {
        let id = data["id"].as_str().filter(|id| native_id(id, "frm_"))?;
        if self.requests.contains_key(id) || self.settled.contains(id) {
            return None;
        }
        if data["metadata"]["kind"] == "question"
            && let Ok(fields) = serde_json::from_value::<Vec<Field>>(data["fields"].clone())
            && !fields.is_empty()
            && fields.iter().all(|field| {
                matches!(field.kind.as_str(), "string" | "multiselect")
                    && !field.hidden
                    && field.when.is_empty()
            })
        {
            let questions = fields.iter().map(|field| json!({
                "id": field.key,
                "header": field.title.as_deref().or(data["title"].as_str()).unwrap_or("Question"),
                "question": field.description.as_deref().or(field.title.as_deref()).unwrap_or("Choose an answer."),
                "options": field.options,
                "allowCustomAnswer": field.custom,
                "multiple": field.kind == "multiselect",
                "multiSelect": field.kind == "multiselect",
            })).collect();
            self.requests.insert(id.into(), Request::Question(fields));
            return Some(ProviderEvent::Questions {
                turn: turn.clone(),
                id: RequestId::String(id.into()),
                questions,
            });
        }
        self.requests.insert(id.into(), Request::UnsupportedForm);
        None
    }

    pub(super) fn resolve(&mut self, id: &str) -> Option<ProviderEvent> {
        self.settled.insert(id.to_owned());
        match self.requests.remove(id) {
            Some(Request::Approval | Request::Question(_)) => Some(
                ProviderEvent::ApprovalResolved(RequestId::String(id.to_owned())),
            ),
            _ => None,
        }
    }

    pub(super) fn reconcile(
        &mut self,
        turn: &Turn,
        permissions: Vec<Value>,
        forms: Vec<Value>,
        events: &mut VecDeque<ProviderEvent>,
    ) {
        let permissions: Vec<_> = permissions
            .into_iter()
            .filter(|data| data["sessionID"] == turn.thread_id)
            .collect();
        let forms: Vec<_> = forms
            .into_iter()
            .filter(|data| data["sessionID"] == turn.thread_id)
            .collect();
        let live: HashSet<_> = permissions
            .iter()
            .chain(&forms)
            .filter_map(|data| data["id"].as_str())
            .collect();
        let stale: Vec<_> = self
            .requests
            .keys()
            .filter(|id| !live.contains(id.as_str()))
            .cloned()
            .collect();
        for id in stale {
            events.extend(self.resolve(&id));
        }
        for request in &permissions {
            events.extend(self.permission(turn, request));
        }
        for form in &forms {
            events.extend(self.form(turn, form));
        }
    }

    pub(super) fn clear(&mut self, events: &mut VecDeque<ProviderEvent>) {
        let ids: Vec<_> = self.requests.keys().cloned().collect();
        for id in ids {
            events.extend(self.resolve(&id));
        }
    }

    pub(super) fn unsupported_form(&self) -> Option<&str> {
        self.requests
            .iter()
            .find_map(|(id, kind)| matches!(kind, Request::UnsupportedForm).then_some(id.as_str()))
    }

    pub(super) async fn approve(
        &self,
        api: &Api,
        session: &str,
        id: &RequestId,
        approved: bool,
    ) -> io::Result<String> {
        let id = string_id(id)?;
        if self.settled.contains(id) {
            return Ok(id.into());
        }
        if !matches!(self.requests.get(id), Some(Request::Approval)) {
            return Err(missing_request());
        }
        let decision = if approved { "once" } else { "reject" };
        let request = api
            .request(
                Method::POST,
                &["session", session, "permission", id, "reply"],
            )
            .json(&json!({ "decision": decision }));
        match Api::empty(request).await {
            Ok(()) => Ok(id.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(id.into()),
            Err(error) => Err(error),
        }
    }

    pub(super) async fn answer(
        &self,
        api: &Api,
        session: &str,
        id: &RequestId,
        answers: Value,
    ) -> io::Result<String> {
        let id = string_id(id)?;
        if self.settled.contains(id) {
            return Ok(id.into());
        }
        let Some(Request::Question(fields)) = self.requests.get(id) else {
            return Err(missing_request());
        };
        let answers = answers.as_object().ok_or_else(invalid_answers)?;
        let mut answer = Map::new();
        for (key, input) in answers {
            let field = fields
                .iter()
                .find(|field| &field.key == key)
                .ok_or_else(invalid_answers)?;
            let values = input["answers"].as_array().ok_or_else(invalid_answers)?;
            if values.is_empty() {
                continue;
            }
            if values.iter().any(|value| !value.is_string()) {
                return Err(invalid_answers());
            }
            let value = if field.kind == "multiselect" {
                Value::Array(values.clone())
            } else if values.len() == 1 {
                values[0].clone()
            } else {
                return Err(invalid_answers());
            };
            answer.insert(key.clone(), value);
        }
        if answer.is_empty() {
            cancel_form(api, session, id, None).await?;
        } else {
            let request = api
                .request(Method::POST, &["session", session, "form", id, "reply"])
                .json(&json!({ "answer": answer }));
            form_result(Api::empty(request).await)?;
        }
        Ok(id.into())
    }
}

pub(super) async fn cancel_form(
    api: &Api,
    session: &str,
    id: &str,
    message: Option<&str>,
) -> io::Result<()> {
    let mut request = api.request(Method::DELETE, &["session", session, "form", id]);
    if let Some(message) = message {
        request = request.query(&[("message", message)]);
    }
    form_result(Api::empty(request).await)
}

fn form_result(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

fn string_id(id: &RequestId) -> io::Result<&str> {
    match id {
        RequestId::String(id) => Ok(id),
        RequestId::Number(_) => Err(missing_request()),
    }
}

fn missing_request() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "OpenCode request is not pending in this turn",
    )
}

fn invalid_answers() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid OpenCode question answers",
    )
}

fn bounded(value: &str) -> String {
    value[..value.floor_char_boundary(DETAIL_BYTES.min(value.len()))].to_owned()
}
