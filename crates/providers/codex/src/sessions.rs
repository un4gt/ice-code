//! Read external Codex sessions without resuming them or starting their tools.
use super::Codex;
use ice::orchestration::RunStatus;
pub use ice_provider::handoff::NativeTurn as SessionTurn;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const SOURCES: [&str; 4] = ["cli", "vscode", "exec", "appServer"];
const MAX_HISTORY_BYTES: usize = 32 * 1024 * 1024;
const MAX_HISTORY_PAGES: usize = 60;

pub struct SessionSummary {
    pub cwd: PathBuf,
    pub id: String,
    pub title: String,
    pub updated_at: i64,
}

pub struct SessionHistory {
    pub model: Option<String>,
    pub turns: Vec<SessionTurn>,
    pub omitted: usize,
}

fn belongs_to_project(thread: &Value, cwd: &Path) -> bool {
    thread["cwd"].as_str().map(Path::new) == Some(cwd)
        && thread["ephemeral"] == false
        && thread["canAcceptDirectInput"] != false
        && thread["parentThreadId"].is_null()
        && thread["attachedToThreadId"].is_null()
        && thread["source"]
            .as_str()
            .is_some_and(|s| SOURCES.contains(&s))
        && matches!(
            thread["status"]["type"].as_str(),
            Some("idle" | "notLoaded")
        )
}

fn summary(thread: &Value, roots: &[PathBuf]) -> Option<SessionSummary> {
    let cwd = roots.iter().find(|root| belongs_to_project(thread, root))?;
    let id = thread["id"].as_str()?;
    Uuid::parse_str(id).ok()?;
    let title = [thread["name"].as_str(), thread["preview"].as_str()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())?
        .lines()
        .next()?
        .chars()
        .take(180)
        .collect();
    Some(SessionSummary {
        cwd: cwd.clone(),
        id: id.into(),
        title,
        updated_at: thread["updatedAt"].as_i64()?,
    })
}

fn invalid_history() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Codex history is incomplete or has changed. Refresh the session list and try again.",
    )
}

pub(super) fn visible_turn(turn: &Value, fallback_time: i64) -> io::Result<SessionTurn> {
    let mut prompts = Vec::new();
    let mut replies = Vec::new();
    for item in turn["items"].as_array().ok_or_else(invalid_history)? {
        match item["type"].as_str() {
            Some("userMessage") => {
                for part in item["content"].as_array().ok_or_else(invalid_history)? {
                    match part["type"].as_str() {
                        Some("text") => {
                            prompts.push(part["text"].as_str().ok_or_else(invalid_history)?)
                        }
                        Some("localImage" | "image") => prompts.push("[Image attachment]"),
                        Some("localAudio" | "audio") => prompts.push("[Audio attachment]"),
                        _ => {}
                    }
                }
            }
            Some("agentMessage") => {
                replies.push(item["text"].as_str().ok_or_else(invalid_history)?);
            }
            _ => {}
        }
    }
    Ok(SessionTurn {
        id: turn["id"].as_str().ok_or_else(invalid_history)?.into(),
        prompt: prompts.join("\n"),
        response: replies.join("\n\n"),
        started_at: turn["startedAt"].as_i64().unwrap_or(fallback_time),
        status: match turn["status"].as_str() {
            Some("completed") => RunStatus::Completed,
            Some("interrupted") => RunStatus::Interrupted,
            Some("failed") => RunStatus::Failed,
            _ => return Err(invalid_history()),
        },
    })
}

impl Codex {
    /// Use Codex's index, explicitly including noninteractive `codex exec` sessions.
    /// Never fall back to repairing or walking every rollout when the index is empty.
    pub async fn project_sessions(
        &mut self,
        roots: &[PathBuf],
        limit: usize,
    ) -> io::Result<Vec<SessionSummary>> {
        // Empty filters can mean "every project" to app-server. One cwd array
        // constrains a single index query across the selected Git checkouts.
        let cwd = match roots {
            [] => return Ok(Vec::new()),
            [root] => json!(root),
            roots => json!(roots),
        };
        let page: Value = self
            .connection
            .request(
                "thread/list",
                json!({
                    "cwd": cwd, "archived": false, "sourceKinds": SOURCES, "modelProviders": [],
                    "limit": limit, "sortKey": "updated_at", "sortDirection": "desc",
                    "useStateDbOnly": true
                }),
            )
            .await?;
        Ok(page["data"]
            .as_array()
            .ok_or_else(invalid_history)?
            .iter()
            .filter_map(|thread| summary(thread, roots))
            .take(limit)
            .collect())
    }

    pub(super) async fn turns_page(
        &mut self,
        native: &str,
        direction: &str,
        items: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> io::Result<Value> {
        self.connection
            .request(
                "thread/turns/list",
                json!({
                    "threadId": native, "sortDirection": direction, "itemsView": items,
                    "limit": limit, "cursor": cursor
                }),
            )
            .await
    }

    pub(super) async fn verify_tip(&mut self, native: &str, expected: &str) -> io::Result<()> {
        let page = self.turns_page(native, "desc", "summary", 1, None).await?;
        let tip = &page["data"][0];
        if tip["id"] != expected
            || !matches!(
                tip["status"].as_str(),
                Some("completed" | "failed" | "interrupted")
            )
        {
            return Err(invalid_history());
        }
        Ok(())
    }

    /// Read only the requested session. Keep the first turn plus the newest
    /// turns, counting older ones from metadata without loading their items.
    pub async fn project_history(
        &mut self,
        cwd: &Path,
        native: &str,
        limit: usize,
    ) -> io::Result<SessionHistory> {
        if limit < 2 || Uuid::parse_str(native).is_err() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid Codex session request.",
            ));
        }
        let thread = self.history_metadata(native).await?;
        if thread["id"] != native || !belongs_to_project(&thread, cwd) {
            return Err(io::Error::other(
                "The Codex session is active or no longer belongs to this checkout.",
            ));
        }
        let created_at = thread["createdAt"].as_i64().ok_or_else(invalid_history)?;
        let mut turns = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = None;
        let mut oldest_id = None;
        let mut remaining_bytes = MAX_HISTORY_BYTES;
        for _ in 0..MAX_HISTORY_PAGES {
            let (view, count) = if turns.len() < limit {
                ("full", (limit - turns.len()).min(10))
            } else {
                ("notLoaded", 500)
            };
            let page = self
                .turns_page(native, "desc", view, count, cursor.as_deref())
                .await?;
            let data = page["data"]
                .as_array()
                .filter(|items| !items.is_empty() && items.len() <= count)
                .ok_or_else(invalid_history)?;
            for turn in data {
                let id = turn["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(invalid_history)?;
                match turn["status"].as_str() {
                    Some("completed" | "failed" | "interrupted") => {}
                    Some("inProgress") => {
                        return Err(io::Error::other(
                            "Wait for Codex to finish its active turn before importing.",
                        ));
                    }
                    _ => return Err(invalid_history()),
                }
                if !seen.insert(id.to_owned()) {
                    return Err(invalid_history());
                }
                if view == "full" {
                    let item = visible_turn(turn, created_at)?;
                    remaining_bytes = remaining_bytes
                        .checked_sub(item.prompt.len() + item.response.len())
                        .ok_or_else(|| {
                            io::Error::other("The selected Codex history exceeds 32 MiB.")
                        })?;
                    turns.push(item);
                }
            }
            if page["nextCursor"].is_null() {
                oldest_id = data
                    .last()
                    .and_then(|turn| turn["id"].as_str())
                    .map(str::to_owned);
                cursor = None;
                break;
            }
            cursor = Some(
                page["nextCursor"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid_history)?
                    .to_owned(),
            );
        }
        if cursor.is_some() {
            return Err(io::Error::other(
                "The Codex session exceeded the history page limit.",
            ));
        }
        let omitted = seen.len() - turns.len();
        if omitted > 0 {
            let page = self.turns_page(native, "asc", "full", 1, None).await?;
            let first = visible_turn(&page["data"][0], created_at)?;
            let oldest = turns.last_mut().ok_or_else(invalid_history)?;
            if oldest_id.as_ref() != Some(&first.id) {
                return Err(invalid_history());
            }
            if first.prompt.len() + first.response.len()
                > remaining_bytes + oldest.prompt.len() + oldest.response.len()
            {
                return Err(io::Error::other(
                    "The selected Codex history exceeds 32 MiB.",
                ));
            }
            *oldest = first;
        }
        self.verify_tip(native, &turns.first().ok_or_else(invalid_history)?.id)
            .await?;
        turns.reverse();
        Ok(SessionHistory {
            model: thread["model"].as_str().map(str::to_owned),
            turns,
            omitted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_is_project_scoped_and_history_keeps_both_boundaries() -> io::Result<()> {
        let script = r#"
import json, os, sys
thread = dict(id='00000000-0000-4000-8000-000000000001', cwd=os.getcwd(), source='exec',
              createdAt=1, updatedAt=4, ephemeral=False, name='Named', preview='Preview',
              model='example', status={'type':'notLoaded'})
def turn(i):
    return dict(id=str(i), startedAt=i, status='completed', items=[
        dict(type='userMessage',content=[dict(type='text',text='question')]),
        dict(type='reasoning',text='private'),
        dict(type='agentMessage', text='answer')])
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request['method']
    p = request['params']
    if method == 'initialize':
        result = {'userAgent':'fixture/1.0'}
    elif method == 'thread/list':
        assert p['useStateDbOnly'] and 'exec' in p['sourceKinds']
        assert p['cwd']==[os.getcwd(),os.path.join(os.getcwd(),'checkout')]
        result = dict(data=[dict(thread, cwd='elsewhere'), dict(thread,source='subAgent'),
                            dict(thread,ephemeral=True), dict(thread,canAcceptDirectInput=False), thread,
                            dict(thread,cwd=p['cwd'][1],id='00000000-0000-4000-8000-000000000002')])
    elif method == 'thread/read':
        assert not p['includeTurns']
        result = {'thread':thread}
    elif method == 'thread/turns/list':
        assert p['threadId']==thread['id']
        if p['sortDirection']=='asc': result = dict(data=[turn(1)])
        elif p['itemsView']=='summary': result = dict(data=[turn(4)])
        elif p['cursor']=='older':
            assert p['itemsView']=='notLoaded'
            result = dict(data=[turn(2),turn(1)])
        else: result = dict(data=[turn(4),turn(3)],nextCursor='older')
    else: raise ValueError(method)
    print(json.dumps(dict(id=request['id'],result=result)),flush=True)
"#;
        let mut command =
            tokio::process::Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args(["-I", "-u", "-c", script]);
        let mut provider = Codex::connect_command(command).await?;
        let cwd = std::env::current_dir()?;
        let roots = [cwd.clone(), cwd.join("checkout")];
        assert!(provider.project_sessions(&[], 10).await?.is_empty());
        let sessions = provider.project_sessions(&roots, 10).await?;
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[1].cwd, roots[1]);
        let session = &sessions[0];
        assert_eq!(session.title, "Named");
        assert!(
            provider
                .project_history(&cwd.join("other"), &session.id, 2)
                .await
                .is_err()
        );
        let history = provider.project_history(&cwd, &session.id, 2).await?;
        assert_eq!(history.omitted, 2);
        assert_eq!(history.model.as_deref(), Some("example"));
        assert_eq!(history.turns.len(), 2);
        assert_eq!(history.turns[0].id, "1");
        assert_eq!(history.turns[1].id, "4");
        assert_eq!(history.turns[1].response, "answer");
        assert!(provider.verify_tip(&session.id, "3").await.is_err());
        provider.shutdown().await
    }
}
