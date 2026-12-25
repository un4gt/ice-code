//! Read the selected instance's native sessions through its existing v2 server.
use std::{collections::HashSet, io, path::Path};

use serde::Deserialize;

use super::{
    Instance, SessionInfo, api::protocol, canonical_directory, invalid, native_id, session_running,
    verify_location, wire_path,
};

const MAX_PAGES: usize = 128;
const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;

pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated_ms: i64,
}

pub struct SessionHistory {
    pub model: Option<String>,
    pub turns: Vec<SessionTurn>,
    pub omitted: usize,
}

pub struct SessionTurn {
    pub id: String,
    pub prompt: String,
    pub response: String,
    pub created_ms: i64,
}

#[derive(Deserialize)]
struct Record {
    #[serde(flatten)]
    info: SessionInfo,
    title: Option<String>,
    #[serde(rename = "parentID")]
    parent: Option<String>,
    time: SessionTime,
}

#[derive(Deserialize)]
struct SessionTime {
    updated: i64,
    archived: Option<i64>,
}

impl Record {
    fn is_root(&self) -> bool {
        self.parent.is_none() && self.time.archived.is_none() && native_id(&self.info.id, "ses_")
    }
}

fn changed() -> io::Error {
    protocol("OpenCode session changed or returned an invalid transcript. Scan this project again.")
}

impl Instance {
    pub async fn project_sessions(
        &self,
        cwd: &Path,
        limit: usize,
    ) -> io::Result<Vec<SessionSummary>> {
        let directory = wire_path(&canonical_directory(cwd).await?)?;
        let limit_arg = limit.to_string();
        let request = self.api.get(&["session"]).query(&[
            ("directory", directory.as_str()),
            ("parentID", "null"),
            ("archived", "false"),
            ("order", "desc"),
            ("limit", limit_arg.as_str()),
        ]);
        let (records, active) = tokio::try_join!(
            self.api.data::<Vec<Record>>(request),
            self.api.active_sessions(),
        )?;
        Ok(records
            .into_iter()
            .filter(|record| {
                record.is_root()
                    && record.info.location.directory == Path::new(&directory)
                    && !active.contains_key(&record.info.id)
            })
            .take(limit)
            .map(|record| SessionSummary {
                title: record.title.unwrap_or_else(|| record.info.id.clone()),
                id: record.info.id,
                updated_ms: record.time.updated,
            })
            .collect())
    }

    async fn idle_record(&self, directory: &Path, id: &str) -> io::Result<Record> {
        let (record, running, inbox) = tokio::try_join!(
            self.api.data::<Record>(self.api.get(&["session", id])),
            session_running(&self.api, id),
            self.api
                .data::<Vec<serde::de::IgnoredAny>>(self.api.get(&["session", id, "inbox"])),
        )?;
        if !record.is_root() || record.info.id != id {
            return Err(changed());
        }
        verify_location(directory, &record.info.location).await?;
        if running || !inbox.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Finish the active OpenCode turn or clear its pending input before importing.",
            ));
        }
        Ok(record)
    }

    pub async fn project_history(
        &self,
        cwd: &Path,
        id: &str,
        limit: usize,
    ) -> io::Result<SessionHistory> {
        if limit < 2 || !native_id(id, "ses_") {
            return Err(invalid("Invalid OpenCode session request."));
        }
        let directory = canonical_directory(cwd).await?;
        let _lease = self.bind(id.to_owned())?;
        let record = self.idle_record(&directory, id).await?;
        let mut turns = Vec::new();
        let mut replies = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = None;
        let mut bytes = 0;
        // Read newest first. A response can span multiple pages or contain
        // multiple assistant messages separated by tool invocations.
        for _ in 0..MAX_PAGES {
            let (messages, next) = self.api.message_page(id, cursor.as_deref()).await?;
            for message in messages {
                match message["type"].as_str() {
                    Some("assistant") => {
                        let content = message["content"].as_array().ok_or_else(changed)?;
                        for part in content.iter().rev().filter(|p| p["type"] == "text") {
                            let text = part["text"].as_str().ok_or_else(changed)?;
                            if !text.is_empty() {
                                bytes += text.len();
                                replies.push(text.to_owned());
                            }
                        }
                    }
                    Some("user") => {
                        let id = message["id"].as_str().ok_or_else(changed)?;
                        if !native_id(id, "msg_") || !seen.insert(id.to_owned()) {
                            return Err(changed());
                        }
                        let mut prompt = message["text"].as_str().ok_or_else(changed)?.to_owned();
                        if prompt.is_empty()
                            && message["files"]
                                .as_array()
                                .is_some_and(|files| !files.is_empty())
                        {
                            prompt.push_str("[File attachment]");
                        }
                        bytes += prompt.len();
                        replies.reverse();
                        let turn = SessionTurn {
                            id: id.to_owned(),
                            prompt,
                            response: replies.join("\n\n"),
                            created_ms: message["time"]["created"].as_i64().ok_or_else(changed)?,
                        };
                        replies.clear();
                        // Keep the most recent limit - 1 turns plus the first.
                        if turns.len() == limit {
                            turns.pop();
                        }
                        turns.push(turn);
                    }
                    _ => continue,
                }
                if bytes > MAX_TEXT_BYTES {
                    return Err(protocol(
                        "OpenCode transcript exceeds the 32 MiB text limit.",
                    ));
                }
            }
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        if cursor.is_some() {
            return Err(protocol(
                "OpenCode transcript exceeded the history page limit.",
            ));
        }
        if turns.is_empty() {
            return Err(invalid(
                "This OpenCode session has no user messages to import.",
            ));
        }
        if self.idle_record(&directory, id).await?.time.updated != record.time.updated {
            return Err(changed());
        }
        turns.reverse();
        Ok(SessionHistory {
            model: record.info.model.map(|model| model.slug()),
            omitted: seen.len() - turns.len(),
            turns,
        })
    }
}
