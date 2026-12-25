use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use ice_provider_pi::{external::ExternalSession, model_slug};
use uuid::Uuid;

use super::{
    Candidate, History, Source,
    jsonl::{self, Conversation, Transcript, invalid},
};
use crate::provider::native::pi_config;

fn project_name(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = path.strip_prefix(['/', '\\']).unwrap_or(&path);
    format!("--{}--", path.replace(['/', '\\', ':'], "-"))
}

pub(super) async fn scan(
    ctx: &Source<'_>,
    roots: &[PathBuf],
) -> io::Result<Vec<(PathBuf, Candidate)>> {
    let directory = pi_config(ctx.config)?.external_session_directory()?;
    let roots = roots.to_vec();
    tokio::task::spawn_blocking(move || {
        let preferred = roots
            .iter()
            .map(|path| project_name(path))
            .collect::<Vec<_>>();
        let paths = jsonl::files(&directory, &preferred, true, None)?;
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let directory = fs::canonicalize(directory)?;
        Ok(jsonl::scan(paths, |file| parse(file, &directory, &roots)))
    })
    .await
    .map_err(io::Error::other)?
}

pub(super) async fn read(ctx: &Source<'_>, id: &str) -> io::Result<History> {
    let reference: ExternalSession =
        serde_json::from_str(id).map_err(|_| invalid("Invalid external Pi session ID"))?;
    let directory = pi_config(ctx.config)?.external_session_directory()?;
    let root = ctx.root.to_owned();
    tokio::task::spawn_blocking(move || {
        let directory = fs::canonicalize(directory)?;
        let file = Transcript::open(reference.resolve(&directory)?)?;
        let (_, history, _) = parse(&file, &directory, &[root])?;
        if history.native_id != serde_json::to_string(&reference)? {
            return Err(invalid("Pi session changed since discovery. Scan again."));
        }
        Ok(history)
    })
    .await
    .map_err(io::Error::other)?
}

struct Entry {
    parent: Option<usize>,
    model: Option<String>,
    message: Option<(bool, String, String)>,
}

fn parse(
    file: &Transcript,
    directory: &Path,
    roots: &[PathBuf],
) -> io::Result<(PathBuf, History, Option<String>)> {
    let mut session = None;
    let mut title = None;
    let mut entries = Vec::new();
    let mut positions = HashMap::new();
    file.records(|record| {
        if session.is_none() {
            if record["type"] != "session" {
                return Err(invalid("Expected a Pi session header"));
            }
            let path = record["cwd"]
                .as_str()
                .ok_or_else(|| invalid("Missing Pi working directory"))?;
            let cwd = jsonl::checkout(path, roots)?;
            let id = record["id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| invalid("Invalid Pi session ID"))?;
            session = Some((cwd, id));
            return Ok(());
        }
        if record["type"] == "session" {
            return Err(invalid("Unexpected second Pi session header"));
        }
        let parent = if let Some(id) = record["id"].as_str() {
            let parent = match record["parentId"].as_str() {
                None => None,
                Some(parent) => Some(
                    *positions
                        .get(parent)
                        .ok_or_else(|| invalid("Pi session has a missing parent"))?,
                ),
            };
            if positions.insert(id.to_owned(), entries.len()).is_some() {
                return Err(invalid("Duplicate Pi session entry ID"));
            }
            parent
        } else {
            // Legacy linear sessions have no entry IDs.
            entries.len().checked_sub(1)
        };
        if record["type"] == "session_info" {
            title = record["name"].as_str().map(str::to_owned);
        }
        let msg = &record["message"];
        let model = if record["type"] == "model_change" {
            record["provider"].as_str().zip(record["modelId"].as_str())
        } else if record["type"] == "message" && msg["role"] == "assistant" {
            msg["provider"].as_str().zip(msg["model"].as_str())
        } else {
            None
        }
        .map(|(provider, model)| model_slug(provider, model));
        let message = if record["type"] == "message"
            && matches!(msg["role"].as_str(), Some("user" | "assistant"))
        {
            Some((
                msg["role"] == "user",
                jsonl::text(&msg["content"]),
                jsonl::timestamp(&record, &file.updated_at),
            ))
        } else {
            None
        };
        entries.push(Entry {
            parent,
            model,
            message,
        });
        Ok(())
    })?;
    let (cwd, id) = session.ok_or_else(|| invalid("Missing Pi session header"))?;
    let reference = ExternalSession {
        id,
        external: file
            .path
            .strip_prefix(directory)
            .map_err(|_| invalid("Wrong Pi session directory"))?
            .to_owned(),
    };
    // Every entry (including model changes and tool calls) can link the leaf
    // to its ancestors. Resolve that chain before filtering or truncating.
    let mut branch = Vec::new();
    let mut next = entries.len().checked_sub(1);
    let mut model = None;
    while let Some(index) = next {
        let entry = &mut entries[index];
        if model.is_none() {
            model = entry.model.take();
        }
        if let Some(message) = entry.message.take() {
            branch.push(message);
        }
        next = entry.parent;
    }
    let mut conversation = Conversation::default();
    for (user, text, at) in branch.into_iter().rev() {
        conversation.push(user, text, at);
    }
    Ok((
        cwd,
        conversation.finish(serde_json::to_string(&reference)?, model)?,
        title,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn pi_follows_the_active_leaf_through_non_message_entries() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let directory = fs::canonicalize(temp.path())?;
        let root = directory.join("workspace");
        fs::create_dir(&root)?;
        let root = ice::workspace::open_directory(&root, &directory, false)?;
        let id = Uuid::new_v4();
        let path = directory.join("sample.jsonl");
        let entries = [
            json!({"type":"session","version":3,"id":id,"cwd":root}),
            json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"hello"}}),
            json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant","content":"discarded"}}),
            json!({"type":"model_change","id":"c","parentId":"a","provider":"region/group","modelId":"chat"}),
            json!({"type":"message","id":"d","parentId":"c","message":{"role":"assistant","content":"kept"}}),
            json!({"type":"session_info","id":"e","parentId":"d","name":"Branch"}),
        ];
        fs::write(
            &path,
            entries
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )?;
        let file = Transcript::open(path.clone())?;
        let (cwd, history, title) = parse(&file, &directory, &[directory.clone(), root.clone()])?;
        assert_eq!(cwd, root);
        let reference: ExternalSession = serde_json::from_str(&history.native_id)?;
        assert_eq!(reference.id, id);
        assert_eq!(reference.resolve(&directory)?, path);
        assert_eq!(title.as_deref(), Some("Branch"));
        assert_eq!(history.model.as_deref(), Some("region%2Fgroup/chat"));
        assert_eq!(history.turns.len(), 1);
        assert_eq!(history.turns[0].prompt, "hello");
        assert_eq!(history.turns[0].response, "kept");
        assert!(parse(&file, &directory, std::slice::from_ref(&directory)).is_err());
        Ok(())
    }
}
