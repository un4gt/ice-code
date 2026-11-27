use std::{collections::HashSet, io, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{
    SecretDelivery, SecretField, SecretRequest, SecretStatus, timestamp,
};
use url::Url;
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
};

pub(super) fn definition() -> Value {
    tools::local_definition(
        "request_secret",
        "Open a private card for user secrets. Returns a one-use secretRef by default. Use delivery file for shell use and read the returned file only inside the command. Each field is a single input. Pass an HTTP(S) setup page in url. Use value only for a secret already pasted by the user in this thread.",
        json!({
            "label":{"type":"string"},"reason":{"type":"string"},"url":{"type":"string"},
            "placeholder":{"type":"string"},"delivery":{"enum":["secretRef","file"]},
            "fields":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"object","properties":{
                "name":{"type":"string"},"label":{"type":"string"},"placeholder":{"type":"string"},
                "secret":{"type":"boolean"}
            },"required":["name","label"]}},
            "value":{"type":"string"},"timeoutMs":{"type":"integer","minimum":1000,"maximum":3600000},
            "clientRequestId":{"type":"string"}
        }),
        &["label", "reason"],
        false,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    label: String,
    reason: String,
    url: Option<String>,
    placeholder: Option<String>,
    delivery: Option<SecretDelivery>,
    fields: Option<Vec<SecretField>>,
    value: Option<String>,
    timeout_ms: Option<u64>,
    client_request_id: Option<String>,
}

pub(super) async fn call(context: &Context<'_>, args: Value) -> Result<Value> {
    let mut input: Input = tools::decode(args)?;
    let label = tools::text(&input.label, "label", 512)?.to_owned();
    let reason = tools::text(&input.reason, "reason", 4000)?.to_owned();
    let placeholder = input.placeholder.as_deref().map(placeholder).transpose()?;
    let url = input
        .url
        .map(|url| {
            Url::parse(url.trim())
                .ok()
                .filter(|url| matches!(url.scheme(), "https" | "http") && url.host_str().is_some())
                .map(String::from)
                .ok_or_else(|| Error::invalid("url must be an HTTP or HTTPS page."))
        })
        .transpose()?;
    let wait = input.timeout_ms.unwrap_or(600_000);
    if !(1_000..=3_600_000).contains(&wait) {
        return Err(Error::invalid(
            "timeoutMs must be between 1000 and 3600000.",
        ));
    }
    if let Some(fields) = &mut input.fields {
        if input.value.is_some()
            || input.delivery == Some(SecretDelivery::SecretRef)
            || !(1..=8).contains(&fields.len())
        {
            return Err(Error::invalid(
                "Pass 1–8 file fields without value or secretRef delivery.",
            ));
        }
        let mut names = HashSet::new();
        for field in fields {
            field.name = field.name.trim().to_owned();
            if field.name.len() > 32
                || !field
                    .name
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
                || !field
                    .name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
                || !names.insert(field.name.clone())
            {
                return Err(Error::invalid(
                    "Field names must be unique identifiers of 1–32 characters.",
                ));
            }
            field.label = tools::text(&field.label, "field label", 512)?.to_owned();
            field.placeholder = field
                .placeholder
                .as_deref()
                .map(self::placeholder)
                .transpose()?;
        }
        input.delivery = Some(SecretDelivery::File);
    }
    let id = threads::command_id(context, "secret", input.client_request_id.as_deref())?;
    let id = Uuid::new_v5(&context.caller.run_id, id.as_bytes());
    if let Some(value) = input.value {
        if input.delivery == Some(SecretDelivery::SecretRef) {
            return Err(Error::invalid("A pasted value is saved as a file."));
        }
        let file = context
            .service
            .save_pasted_secret(id, &value, |workspace| {
                context.active_caller(workspace).map(|_| ())
            })?;
        return Ok(json!({"status":"saved","file":file}));
    }
    let request = SecretRequest {
        id,
        label,
        reason,
        url,
        placeholder,
        fields: input.fields,
        delivery: input.delivery.unwrap_or_default(),
        status: SecretStatus::Pending,
        created_at: timestamp(),
    };
    context
        .service
        .request_secret(
            &context.caller.thread_id,
            context.caller.run_id,
            request,
            Duration::from_millis(wait),
            |workspace| context.active_caller(workspace).map(|_| ()),
        )
        .await
        .map_err(Error::from)
}

fn placeholder(value: &str) -> Result<String> {
    Ok(tools::text(value, "placeholder", 512)?.to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Answer {
    thread_id: String,
    turn_item_id: Uuid,
    answer: AnswerPayload,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnswerPayload {
    Decline,
    Save {
        secret: Option<String>,
        values: Option<std::collections::BTreeMap<String, String>>,
    },
}

impl Answer {
    pub(crate) fn apply(self, service: &crate::orchestration::Orchestration) -> io::Result<()> {
        use crate::orchestration::SecretAnswer;
        let answer = match self.answer {
            AnswerPayload::Decline => SecretAnswer::Decline,
            AnswerPayload::Save {
                secret: Some(value),
                values: None,
            } => SecretAnswer::Save([(String::new(), value)].into()),
            AnswerPayload::Save {
                secret: None,
                values: Some(values),
            } => SecretAnswer::Save(values),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Provide the requested secret fields.",
                ));
            }
        };
        service.answer_secret(&self.thread_id, self.turn_item_id, answer)
    }
}
