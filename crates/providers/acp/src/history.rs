//! Read-only ACP session listing and replay for built-in adapters that opt in.
use super::{Acp, Options, REQUEST_TIMEOUT, Session, cwd_text, invalid};
use ice::provider::failure::FailureStage;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io, path::PathBuf};

const GUIDANCE_START: &str = "\n\n<ice-code-instructions>\n";
const GUIDANCE_END: &str = "\n</ice-code-instructions>";

fn guidance_marker(instructions: &str) -> String {
    let digest = blake3::hash(instructions.as_bytes()).to_hex();
    format!("[ICE Code {}]", &digest[..16])
}

pub(super) fn guidance_block(instructions: &str) -> String {
    let marker = guidance_marker(instructions);
    format!("{GUIDANCE_START}{instructions}\n{marker}{GUIDANCE_END}")
}

// Reassemble split text blocks first. Keep quoted or edited examples in the user's history.
fn remove_guidance(prompt: &mut String) {
    let Some((before, rest)) = prompt.rsplit_once(GUIDANCE_START) else {
        return;
    };
    let Some((block, after)) = rest.split_once(GUIDANCE_END) else {
        return;
    };
    if !after.trim_end_matches("[attachment]").is_empty() {
        return;
    }
    if let Some((instructions, marker)) = block.rsplit_once('\n')
        && marker == guidance_marker(instructions)
    {
        *prompt = format!("{before}{after}");
    }
}

#[cfg(test)]
#[test]
fn replay_keeps_user_edits_and_attachments_around_guidance() {
    let block = guidance_block("Use tool_search.");
    for original in [
        format!("Review this{block}\nWhat does this mean?"),
        format!("Review this{}", block.replace("tool_search", "example")),
    ] {
        let mut prompt = original.clone();
        remove_guidance(&mut prompt);
        assert_eq!(prompt, original);
    }
    let mut prompt = format!("See this{block}[attachment]");
    remove_guidance(&mut prompt);
    assert_eq!(prompt, "See this[attachment]");
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub session_id: String,
    cwd: PathBuf,
    pub title: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    sessions: Vec<Entry>,
    next_cursor: Option<String>,
}

#[derive(Default)]
pub struct Exchange {
    pub prompt: String,
    pub response: String,
}

#[derive(Default)]
pub(super) struct Replay {
    turns: Vec<Exchange>,
    bytes: usize,
}

impl Replay {
    pub(super) fn record(&mut self, update: &Value) -> io::Result<()> {
        let user = match update["sessionUpdate"].as_str() {
            Some("user_message_chunk") => true,
            Some("agent_message_chunk") => false,
            _ => return Ok(()),
        };
        let content = &update["content"];
        let text = match content["type"].as_str() {
            Some("text") => content["text"].as_str().unwrap_or_default(),
            Some("image" | "audio" | "resource" | "resource_link") => "[attachment]",
            _ => return Ok(()),
        };
        if text.is_empty() {
            return Ok(());
        }
        self.bytes += text.len();
        if self.bytes > 4 * 1024 * 1024 || self.turns.len() > 10_000 {
            return Err(invalid(
                "session/load returned too much conversation history",
            ));
        }
        if self.turns.is_empty()
            || (user
                && self
                    .turns
                    .last()
                    .is_some_and(|turn| !turn.response.is_empty()))
        {
            self.turns.push(Exchange::default());
        }
        if let Some(turn) = self.turns.last_mut() {
            if user {
                turn.prompt.push_str(text);
            } else {
                turn.response.push_str(text);
            }
        }
        Ok(())
    }
}

impl Acp {
    pub async fn project_sessions(&mut self, limit: usize) -> io::Result<Vec<Entry>> {
        if !self.capabilities.can_import() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This agent must support both session/list and session/load to import history.",
            ));
        }
        let root = self.cwd.canonicalize()?;
        let mut params = json!({"cwd":cwd_text(&self.cwd)?});
        let mut entries = Vec::new();
        for _ in 0..8 {
            let response = self
                .request("session/list", params.clone(), REQUEST_TIMEOUT, None)
                .await?
                .map_err(|e| e.for_method("session/list"))?;
            let page: Page = serde_json::from_value(response)
                .map_err(|_| invalid("malformed session/list response"))?;
            for entry in page.sessions.into_iter().take(500) {
                if !entry.session_id.is_empty()
                    && entry.session_id.len() <= 512
                    && entry.cwd.is_absolute()
                    && entry.cwd.canonicalize().is_ok_and(|cwd| cwd == root)
                {
                    entries.push(entry);
                    if entries.len() >= limit {
                        return Ok(entries);
                    }
                }
            }
            let Some(cursor) = page.next_cursor.filter(|c| !c.is_empty()) else {
                break;
            };
            if params["cursor"] == cursor {
                break;
            }
            params["cursor"] = Value::String(cursor);
        }
        Ok(entries)
    }

    /// Use a dedicated process without MCP configuration. Normal resume does not capture history.
    pub async fn load_history(&mut self, id: &str) -> io::Result<(Option<String>, Vec<Exchange>)> {
        if !self.capabilities.can_import()
            || self.session.is_some()
            || !self.servers.is_empty()
            || id.is_empty()
        {
            return Err(invalid("session/load needs an unused history connection"));
        }
        let mut session = Session {
            id: id.to_owned(),
            cwd: self.cwd.clone(),
            options: Options::default(),
            options_stage: FailureStage::Resume,
            history: Some(Replay::default()),
        };
        self.setup("session/load", &mut session).await?;
        let mut turns = session.history.take().map(|r| r.turns).unwrap_or_default();
        for turn in &mut turns {
            remove_guidance(&mut turn.prompt);
        }
        let model = session.options.current_model().map(str::to_owned);
        self.session = Some(session);
        Ok((model, turns))
    }
}
