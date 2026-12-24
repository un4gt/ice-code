use std::collections::{BTreeMap, VecDeque};

use ice::orchestration::{Activity, ActivityKind, ActivityStatus, TokenUsage};
use serde_json::Value;

use ice_provider::{DETAIL_BYTES, ProviderEvent, Turn, TurnStatus};

#[derive(Default)]
pub(super) struct Transcript {
    assistant: u64,
    message_ended: bool,
    activities: BTreeMap<String, Activity>,
    compactions: u64,
    active_compaction: Option<String>,
    notices: u64,
    usage: TokenUsage,
    status: Option<TurnStatus>,
}

impl Transcript {
    pub(super) fn observe(
        &mut self,
        turn: &Turn,
        frame: &Value,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        match frame["type"].as_str() {
            Some("agent_start") => self.status = None,
            Some("message_start") if frame["message"]["role"] == "assistant" => {
                self.assistant += 1;
                self.message_ended = false;
            }
            Some("message_update") => self.delta(turn, &frame["assistantMessageEvent"], pending),
            Some("message_end") if frame["message"]["role"] == "assistant" => {
                self.message_end(turn, &frame["message"], pending);
            }
            Some("agent_end") => {
                if let Some(message) = frame["messages"].as_array().and_then(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "assistant")
                }) {
                    self.stop_reason(message);
                }
            }
            Some("tool_execution_start" | "tool_execution_update" | "tool_execution_end") => {
                self.tool(turn, frame, pending);
            }
            Some("auto_compaction_start") => self.compaction_started(turn, pending),
            Some("auto_compaction_end") => {
                let status = if frame["aborted"] == true {
                    ActivityStatus::Interrupted
                } else if frame["errorMessage"].as_str().is_some() {
                    ActivityStatus::Failed
                } else {
                    ActivityStatus::Completed
                };
                let summary = frame["result"]["summary"]
                    .as_str()
                    .or_else(|| frame["errorMessage"].as_str());
                self.compaction_finished(turn, status, summary, pending);
            }
            Some("auto_retry_end") if frame["success"] == false => {
                let message = frame["finalError"]
                    .as_str()
                    .and_then(safe_upstream_error)
                    .unwrap_or_else(|| "Pi model retries were exhausted".into());
                self.status = Some(failure(&message));
            }
            Some("extension_error") | Some("extension_ui_request")
                if frame["type"] == "extension_error"
                    || frame["method"] == "notify" && frame["notifyType"] == "error" =>
            {
                self.notice(turn, "Pi extension reported an error", pending);
            }
            _ => {}
        }
    }

    pub(super) fn outcome(&mut self) -> TurnStatus {
        self.status.take().unwrap_or(TurnStatus::Completed)
    }

    pub(super) fn finish(
        mut self,
        turn: &Turn,
        status: &TurnStatus,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        for (_, mut item) in std::mem::take(&mut self.activities) {
            if item.status != ActivityStatus::Running {
                continue;
            }
            item.status = if matches!(status, TurnStatus::Interrupted) {
                ActivityStatus::Interrupted
            } else {
                ActivityStatus::Failed
            };
            pending.push_back(ProviderEvent::Activity {
                turn: turn.clone(),
                item,
            });
        }
    }

    pub(super) fn compaction_started(
        &mut self,
        turn: &Turn,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        if self.active_compaction.is_some() {
            return;
        }
        self.compactions += 1;
        let id = format!("{}-compaction-{}", turn.turn_id, self.compactions);
        let item = Activity {
            read_paths: Vec::new(),
            id: id.clone(),
            kind: ActivityKind::Compaction,
            status: ActivityStatus::Running,
            title: "Context compaction".into(),
            detail: None,
        };
        self.active_compaction = Some(id.clone());
        self.activities.insert(id, item.clone());
        pending.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item,
        });
    }

    pub(super) fn compaction_finished(
        &mut self,
        turn: &Turn,
        status: ActivityStatus,
        summary: Option<&str>,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        let id = self.active_compaction.take().unwrap_or_else(|| {
            self.compactions += 1;
            format!("{}-compaction-{}", turn.turn_id, self.compactions)
        });
        self.activities.remove(&id);
        pending.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status,
                title: "Context compaction".into(),
                detail: summary
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(limit),
            },
        });
    }

    pub(super) fn notice(
        &mut self,
        turn: &Turn,
        title: &str,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        self.notices += 1;
        pending.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id: format!("{}-notice-{}", turn.turn_id, self.notices),
                kind: ActivityKind::Tool,
                status: ActivityStatus::Failed,
                title: title.to_owned(),
                detail: None,
            },
        });
    }

    fn delta(&mut self, turn: &Turn, event: &Value, pending: &mut VecDeque<ProviderEvent>) {
        if self.message_ended {
            return;
        }
        let Some(index) = event["contentIndex"].as_u64() else {
            return;
        };
        let id = self.content_id(turn, index);
        match event["type"].as_str() {
            Some("text_delta") => {
                if let Some(delta) = event["delta"].as_str().filter(|delta| !delta.is_empty()) {
                    pending.push_back(ProviderEvent::TextDelta {
                        turn: turn.clone(),
                        item_id: id,
                        delta: delta.to_owned(),
                    });
                }
            }
            Some("thinking_start" | "thinking_delta") => {
                let item = self.activities.entry(id.clone()).or_insert_with(|| {
                    let item = reasoning(id.clone());
                    pending.push_back(ProviderEvent::Activity {
                        turn: turn.clone(),
                        item: item.clone(),
                    });
                    item
                });
                if let Some(delta) = event["delta"].as_str() {
                    let detail = item.detail.get_or_insert_with(String::new);
                    let available = DETAIL_BYTES.saturating_sub(detail.len());
                    let delta = &delta[..delta.floor_char_boundary(delta.len().min(available))];
                    if !delta.is_empty() {
                        detail.push_str(delta);
                        pending.push_back(ProviderEvent::ActivityDelta {
                            turn: turn.clone(),
                            item_id: id,
                            delta: delta.to_owned(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn message_end(&mut self, turn: &Turn, message: &Value, pending: &mut VecDeque<ProviderEvent>) {
        if self.message_ended {
            return;
        }
        self.message_ended = true;
        self.stop_reason(message);
        if let Some(blocks) = message["content"].as_array() {
            for (index, block) in blocks.iter().enumerate() {
                let id = self.content_id(turn, index as u64);
                match block["type"].as_str() {
                    Some("text") => {
                        if let Some(text) = block["text"].as_str() {
                            pending.push_back(ProviderEvent::TextCompleted {
                                turn: turn.clone(),
                                item_id: id,
                                text: text.to_owned(),
                            });
                        }
                    }
                    Some("thinking") => {
                        self.activities.remove(&id);
                        let mut item = reasoning(id);
                        item.status = ActivityStatus::Completed;
                        item.detail = block["thinking"].as_str().map(limit);
                        pending.push_back(ProviderEvent::Activity {
                            turn: turn.clone(),
                            item,
                        });
                    }
                    _ => {}
                }
            }
        }
        let usage = &message["usage"];
        let cached = usage["cacheRead"].as_u64().unwrap_or_default();
        let last = TokenUsage {
            input_tokens: usage["input"]
                .as_u64()
                .unwrap_or_default()
                .saturating_add(cached)
                .saturating_add(usage["cacheWrite"].as_u64().unwrap_or_default()),
            cached_input_tokens: cached,
            cache_creation_tokens: usage["cacheWrite"].as_u64().unwrap_or_default(),
            output_tokens: usage["output"].as_u64().unwrap_or_default(),
            reasoning_tokens: 0,
        };
        if last != TokenUsage::default() {
            self.usage.add(last);
            pending.push_back(ProviderEvent::Usage {
                turn: turn.clone(),
                total: self.usage,
                last,
            });
        }
    }

    fn content_id(&self, turn: &Turn, index: u64) -> String {
        format!("{}-assistant-{}-{index}", turn.turn_id, self.assistant)
    }

    fn stop_reason(&mut self, message: &Value) {
        match message["stopReason"].as_str() {
            Some("aborted") => self.status = Some(TurnStatus::Interrupted),
            Some("error") => {
                let detail = message["errorMessage"]
                    .as_str()
                    .and_then(safe_upstream_error);
                if let Some(detail) = detail {
                    self.status = Some(failure(&detail));
                } else if !matches!(self.status, Some(TurnStatus::Failed { message: Some(_) })) {
                    self.status = Some(failure(
                        "Pi stopped generation without a shareable error detail. Check the Pi provider logs for this turn.",
                    ));
                }
            }
            Some("length") => self.status = Some(failure("Pi reached the model output limit")),
            _ => {}
        }
    }

    fn tool(&mut self, turn: &Turn, frame: &Value, pending: &mut VecDeque<ProviderEvent>) {
        let Some(call) = frame["toolCallId"].as_str() else {
            return;
        };
        let name = frame["toolName"].as_str().unwrap_or("Pi tool");
        let id = format!("{}-tool-{call}", turn.turn_id);
        let item = self
            .activities
            .entry(id.clone())
            .or_insert_with(|| Activity {
                read_paths: Vec::new(),
                id,
                kind: match name {
                    "bash" => ActivityKind::Command,
                    "edit" | "write" => ActivityKind::Edit,
                    "grep" | "find" | "ls" => ActivityKind::Search,
                    _ => ActivityKind::Tool,
                },
                title: limit(name),
                status: ActivityStatus::Running,
                detail: None,
            });
        if item.status != ActivityStatus::Running {
            return;
        }
        match frame["type"].as_str() {
            Some("tool_execution_start") => {
                if name == "bash"
                    && let Some(command) = frame["args"]["command"].as_str()
                {
                    item.title = command.chars().take(512).collect();
                }
                if name == "read"
                    && let Some(path) = frame["args"]["path"].as_str()
                {
                    item.read_paths = vec![path.to_owned()];
                }
                item.detail = frame["args"]["path"]
                    .as_str()
                    .or_else(|| frame["args"]["command"].as_str())
                    .map(limit);
            }
            Some("tool_execution_update") => {
                item.detail = tool_result(&frame["partialResult"]);
            }
            Some("tool_execution_end") => {
                item.status = if frame["isError"] == true {
                    ActivityStatus::Failed
                } else {
                    ActivityStatus::Completed
                };
                if let Some(detail) = tool_result(&frame["result"]) {
                    item.detail = Some(detail);
                }
            }
            _ => return,
        }
        pending.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item: item.clone(),
        });
    }
}

pub(super) fn failure(message: &str) -> TurnStatus {
    TurnStatus::Failed {
        message: Some(message.to_owned()),
    }
}

const MAX_ERROR_BYTES: usize = 600;

/// Preserve actionable upstream HTTP/API errors (e.g. `503 {"code":"model_not_found",...}`)
/// while extracting public fields when JSON is present and redacting credentials linearly.
fn safe_upstream_error(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let http_status = parse_http_status(trimmed);
    let json_summary = extract_public_json_error(trimmed, http_status);
    if let Some(summary) = json_summary {
        return Some(redact_secrets(&summary, MAX_ERROR_BYTES));
    }

    let prefix = &trimmed[..trimmed.floor_char_boundary(trimmed.len().min(2_048))];
    let has_known_network_error = [
        "rate_limit",
        "rate limit",
        "model_not_found",
        "overloaded",
        "context_length",
        "context window",
        "timed out",
        "econnrefused",
        "etimedout",
        "enotfound",
        "fetch failed",
        "service unavailable",
        "bad gateway",
        "gateway timeout",
    ]
    .iter()
    .any(|needle| contains_ignore_ascii_case(prefix, needle));

    if http_status.is_none() && !has_known_network_error {
        return None;
    }
    Some(redact_secrets(trimmed, MAX_ERROR_BYTES))
}

fn parse_http_status(text: &str) -> Option<u16> {
    let rest = if starts_with_ignore_ascii_case(text, "http ") {
        &text[5..]
    } else {
        text
    };
    let bytes = rest.as_bytes();
    let code = std::str::from_utf8(bytes.get(..3)?)
        .ok()?
        .parse::<u16>()
        .ok()?;
    let sep = bytes.get(3).copied();
    ((400..=599).contains(&code) && matches!(sep, Some(b' ' | b':' | b'{' | b'-'))).then_some(code)
}

fn extract_public_json_error(trimmed: &str, http_status: Option<u16>) -> Option<String> {
    let start = trimmed.find('{')?;
    let val = serde_json::from_str::<Value>(&trimmed[start..]).ok()?;
    let source = val
        .get("error")
        .and_then(Value::as_object)
        .or_else(|| val.as_object())?;
    let mut public = serde_json::Map::new();
    for key in ["code", "type", "status", "message"] {
        if let Some(field) = source.get(key)
            && (field.is_string() || field.is_number())
        {
            public.insert(key.to_owned(), field.clone());
        }
    }
    if public.is_empty() {
        return None;
    }
    if !public.contains_key("message") && !public.contains_key("code") {
        return None;
    }
    let body = serde_json::to_string(&Value::Object(public)).ok()?;
    Some(match http_status {
        Some(status) => format!("{status} {body}"),
        None => body,
    })
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len())
        .any(|window| window.eq_ignore_ascii_case(n))
}

fn is_token_boundary(prev: Option<char>) -> bool {
    prev.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
}

fn token_end(rest: &str) -> usize {
    rest.find(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']' | ')' | ';' | '&')
    })
    .unwrap_or(rest.len())
}

fn push_capped(out: &mut String, text: &str, max_bytes: usize) -> bool {
    let remaining = max_bytes.saturating_sub(out.len());
    if remaining == 0 {
        return false;
    }
    if text.len() <= remaining {
        out.push_str(text);
        out.len() < max_bytes
    } else {
        let end = text.floor_char_boundary(remaining);
        out.push_str(&text[..end]);
        false
    }
}

fn redact_secrets(text: &str, max_bytes: usize) -> String {
    const AUTH_SCHEMES: &[(&str, &str)] = &[
        ("bearer ", "Bearer [REDACTED]"),
        ("basic ", "Basic [REDACTED]"),
        ("token ", "Token [REDACTED]"),
    ];
    const SECRET_KEYS: &[&str] = &[
        "authorization",
        "x-api-key",
        "x-auth-token",
        "api-key",
        "api_key",
        "apikey",
        "access_token",
        "refresh_token",
        "client_secret",
    ];
    const KEY_PREFIXES: &[&str] = &[
        "sk-",
        "pk-",
        "aiza",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
    ];

    let mut out = String::with_capacity(text.len().min(max_bytes));
    let mut rest = text;
    let mut prev: Option<char> = None;

    while !rest.is_empty() && out.len() < max_bytes {
        // 1. URL userinfo: scheme://user:pass@host
        if rest.starts_with("://") {
            let after_scheme = &rest[3..];
            let authority_end = after_scheme
                .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\''))
                .unwrap_or(after_scheme.len());
            let authority = &after_scheme[..authority_end];
            if let Some(at) = authority.rfind('@') {
                if !push_capped(&mut out, "://[REDACTED]@", max_bytes) {
                    break;
                }
                rest = &after_scheme[at + 1..];
                prev = Some('@');
                continue;
            }
        }

        // 2. Authorization schemes: Bearer / Basic / Token
        if is_token_boundary(prev)
            && let Some((scheme, replacement)) = AUTH_SCHEMES
                .iter()
                .find(|(scheme, _)| starts_with_ignore_ascii_case(rest, scheme))
        {
            if !push_capped(&mut out, replacement, max_bytes) {
                break;
            }
            rest = &rest[scheme.len()..];
            let len = token_end(rest);
            rest = &rest[len..];
            prev = Some(']');
            continue;
        }

        // 3. Key-value secrets: x-api-key: ..., api_key=..., "apiKey":"..."
        if is_token_boundary(prev)
            && let Some(key) = SECRET_KEYS
                .iter()
                .find(|key| starts_with_ignore_ascii_case(rest, key))
        {
            let after_key = &rest[key.len()..];
            let after_quote = after_key
                .strip_prefix('"')
                .or_else(|| after_key.strip_prefix('\''))
                .unwrap_or(after_key);
            let ws_trimmed = after_quote.trim_start_matches([' ', '\t']);
            if let Some(sep_char) = ws_trimmed.chars().next().filter(|c| matches!(c, ':' | '=')) {
                let after_sep = &ws_trimmed[sep_char.len_utf8()..];
                let after_sep_ws = after_sep.trim_start_matches([' ', '\t']);
                let quote = after_sep_ws
                    .chars()
                    .next()
                    .filter(|c| matches!(c, '"' | '\''));
                let val_start = match quote {
                    Some(q) => &after_sep_ws[q.len_utf8()..],
                    None => after_sep_ws,
                };
                let val_len = match quote {
                    Some(q) => val_start.find(q).unwrap_or(val_start.len()),
                    None => {
                        // Also consume "Bearer <token>" as a single redacted value for authorization headers.
                        if starts_with_ignore_ascii_case(val_start, "bearer ")
                            || starts_with_ignore_ascii_case(val_start, "basic ")
                            || starts_with_ignore_ascii_case(val_start, "token ")
                        {
                            let first_space = val_start.find(' ').unwrap_or(0);
                            let after = &val_start[first_space + 1..];
                            first_space + 1 + token_end(after)
                        } else {
                            token_end(val_start)
                        }
                    }
                };
                let prefix_len = rest.len() - val_start.len();
                if !push_capped(&mut out, &rest[..prefix_len], max_bytes)
                    || !push_capped(&mut out, "[REDACTED]", max_bytes)
                {
                    break;
                }
                rest = &val_start[val_len..];
                prev = Some(']');
                continue;
            }
        }

        // 4. Recognizable standalone API key prefixes (e.g. sk-..., AIza..., ghp_...)
        if is_token_boundary(prev)
            && KEY_PREFIXES
                .iter()
                .any(|prefix| starts_with_ignore_ascii_case(rest, prefix))
        {
            let len = token_end(rest);
            if len >= 12 {
                if !push_capped(&mut out, "[REDACTED]", max_bytes) {
                    break;
                }
                rest = &rest[len..];
                prev = Some(']');
                continue;
            }
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        let char_len = ch.len_utf8();
        if out.len() + char_len > max_bytes {
            break;
        }
        out.push(ch);
        rest = &rest[char_len..];
        prev = Some(ch);
    }
    out
}

fn reasoning(id: String) -> Activity {
    Activity {
        read_paths: Vec::new(),
        id,
        kind: ActivityKind::Reasoning,
        status: ActivityStatus::Running,
        title: "Reasoning".into(),
        detail: None,
    }
}

fn limit(text: &str) -> String {
    text[..text.floor_char_boundary(text.len().min(DETAIL_BYTES))].to_owned()
}

fn tool_result(result: &Value) -> Option<String> {
    if let Some(diff) = result["details"]["diff"]
        .as_str()
        .or_else(|| result["details"]["patch"].as_str())
    {
        return Some(limit(diff));
    }
    let mut detail = String::new();
    for block in result["content"].as_array()?.iter() {
        let text = match block["type"].as_str() {
            Some("text") => block["text"].as_str().unwrap_or_default(),
            Some("image") => "[Image]",
            _ => continue,
        };
        if !detail.is_empty() && detail.len() < DETAIL_BYTES {
            detail.push('\n');
        }
        let remaining = DETAIL_BYTES.saturating_sub(detail.len());
        detail.push_str(&text[..text.floor_char_boundary(text.len().min(remaining))]);
        if detail.len() >= DETAIL_BYTES {
            break;
        }
    }
    (!detail.is_empty()).then_some(detail)
}
