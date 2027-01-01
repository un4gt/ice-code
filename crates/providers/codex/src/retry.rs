use ice::orchestration::RetryReason;
use ice_provider::{ProviderEvent, Turn};
use serde_json::Value;

pub(super) fn event(params: &Value) -> Option<ProviderEvent> {
    if params["willRetry"] != true {
        return None;
    }
    let thread_id = params["threadId"].as_str()?;
    let turn_id = params["turnId"].as_str()?;
    if thread_id.trim().is_empty() || turn_id.trim().is_empty() {
        return None;
    }
    let error = &params["error"];
    let message = error["message"].as_str()?;
    let (attempt, max_attempts) = counts(message).unzip();
    Some(ProviderEvent::Retry {
        turn: Turn {
            thread_id: thread_id.into(),
            turn_id: turn_id.into(),
        },
        attempt,
        max_attempts,
        reason: reason(message, error),
    })
}

// The app-server reports "Reconnecting... 1/5" in the message, but can
// switch to "waiting for network" without a count or retry limit.
fn counts(message: &str) -> Option<(u32, u32)> {
    let (before, after) = message.split_once('/')?;
    let separator = |c: char| !c.is_ascii_digit();
    let attempt = before.trim_end().rsplit(separator).next()?.parse().ok()?;
    let limit = after.trim_start().split(separator).next()?.parse().ok()?;
    (attempt > 0 && attempt <= limit).then_some((attempt, limit))
}

fn reason(message: &str, error: &Value) -> RetryReason {
    let info = &error["codexErrorInfo"];
    let status = info["httpStatusCode"].as_u64().or_else(|| {
        info.as_object()?
            .values()
            .find_map(|v| v["httpStatusCode"].as_u64())
    });
    if let Some(code @ 400..=599) = status {
        return RetryReason::Http(code as u16);
    }
    let details = error["additionalDetails"].as_str().unwrap_or_default();
    let text = format!("{message} {details}").to_ascii_lowercase();
    if text.contains("waiting for network") {
        RetryReason::Network
    } else if text.contains("idle timeout") || text.contains("timed out waiting for") {
        RetryReason::StreamTimeout
    } else if text.contains("stream closed before") {
        RetryReason::StreamClosed
    } else if text.contains("stream disconnected")
        || info == "responseStreamDisconnected"
        || info["type"] == "responseStreamDisconnected"
        || info.get("responseStreamDisconnected").is_some()
    {
        RetryReason::StreamDisconnected
    } else {
        RetryReason::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Notification, provider_event};
    use serde_json::json;

    #[test]
    fn retry_notifications_keep_only_turn_counts_and_classified_cause() -> std::io::Result<()> {
        let mut params = json!({
            "threadId": "parent", "turnId": "turn", "willRetry": true,
            "error": {
                "message": "Reconnecting... 1/5",
                "codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": null}},
                "additionalDetails": "stream disconnected before completion: stream closed before response.completed https://gateway.invalid/?key=private"
            }
        });
        let decode = |params: &Value| {
            provider_event(Notification {
                method: "error".into(),
                params: params.clone(),
            })
        };
        let expected = |attempt, max_attempts, reason| {
            Some(ProviderEvent::Retry {
                turn: Turn {
                    thread_id: "parent".into(),
                    turn_id: "turn".into(),
                },
                attempt,
                max_attempts,
                reason,
            })
        };
        assert_eq!(
            decode(&params)?,
            expected(Some(1), Some(5), RetryReason::StreamClosed)
        );
        params["error"]["message"] = json!("Retrying provider (2 / 8)");
        params["error"]["additionalDetails"] =
            json!("stream disconnected before completion: idle timeout waiting for SSE");
        assert_eq!(
            decode(&params)?,
            expected(Some(2), Some(8), RetryReason::StreamTimeout)
        );
        params["error"]["message"] = json!("Reconnecting... waiting for network");
        assert_eq!(decode(&params)?, expected(None, None, RetryReason::Network));
        params["error"]["message"] = json!("Reconnecting... 9/0");
        params["error"]["codexErrorInfo"] =
            json!({"responseStreamDisconnected":{"httpStatusCode":503}});
        assert_eq!(
            decode(&params)?,
            expected(None, None, RetryReason::Http(503))
        );
        params["willRetry"] = json!(false);
        assert_eq!(decode(&params)?, None);
        params["willRetry"] = json!(true);
        params["turnId"] = Value::Null;
        assert_eq!(decode(&params)?, None);
        Ok(())
    }
}
