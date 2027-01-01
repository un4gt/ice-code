//! Verify persisted Codex history before reverting it or copying it outside Ice.
use super::{Codex, Provider, ThreadRequest};
use serde_json::{Value, json};
use std::{collections::HashSet, io, path::Path};

/// Holds the source writer from verification until the caller has durably
/// recorded the intent. Dropping it without calling apply leaves history alone.
pub struct PreparedRevert<'a> {
    provider: &'a mut Codex,
    native: &'a str,
    history: Vec<String>,
    keep: usize,
}

impl PreparedRevert<'_> {
    pub fn original(&self) -> &[String] {
        &self.history
    }

    pub fn retained(&self) -> &[String] {
        &self.history[..self.keep]
    }

    pub async fn apply(self) -> io::Result<()> {
        // The reply contains metadata only. Its empty turns array is not proof
        // of an empty history. The caller must separately verify the result.
        let reply: Value = self
            .provider
            .connection
            .request(
                "thread/revert",
                json!({"threadId": self.native, "beforeTurnId": self.history[self.keep]}),
            )
            .await?;
        if reply["thread"]["id"] != self.native {
            return Err(io::Error::other(
                "Codex did not confirm the requested conversation.",
            ));
        }
        Ok(())
    }
}

impl Codex {
    /// A metadata read does not load the thread or start its MCP servers.
    pub(super) async fn history_metadata(&mut self, native: &str) -> io::Result<Value> {
        let mut reply: Value = self
            .connection
            .request(
                "thread/read",
                json!({"threadId":native,"includeTurns":false}),
            )
            .await?;
        Ok(reply.get_mut("thread").map(Value::take).unwrap_or_default())
    }

    pub async fn can_revert(&mut self, native: &str) -> io::Result<bool> {
        let thread = self.history_metadata(native).await?;
        Ok(thread["id"] == native
            && thread["historyMode"] == "paginated"
            && thread["status"]["type"] != "active")
    }

    /// A fork copies every turn up to its boundary. Reject unrecognized earlier
    /// turns as well as changes at the tip, without acquiring the source writer.
    pub async fn verify_export_history(
        &mut self,
        native: &str,
        turns: &[String],
        cwd: &Path,
    ) -> io::Result<()> {
        let thread = self.history_metadata(native).await?;
        if thread["id"] != native
            || thread["ephemeral"] != false
            || !matches!(
                thread["status"]["type"].as_str(),
                Some("idle" | "notLoaded")
            )
        {
            return Err(io::Error::other(
                "Codex could not confirm an idle, saved conversation. Finish the active turn or export Markdown.",
            ));
        }
        let directory = thread["cwd"].as_str().map(Path::new);
        if !cwd.is_dir() || directory.is_none_or(|path| path != cwd) {
            return Err(io::Error::other(
                "The Codex working directory does not match the current checkout. Check the project and worktree before exporting.",
            ));
        }
        if turns.is_empty() || !self.verify_turn_suffix(native, turns).await? {
            return Err(io::Error::other(
                "Codex contains earlier turns that ICE Code cannot verify. Export Markdown instead.",
            ));
        }
        Ok(())
    }

    /// Only turn IDs are needed. Never hydrate full messages or tool output.
    pub async fn rollback_history(&mut self, native: &str) -> io::Result<Vec<String>> {
        let thread = self.history_metadata(native).await?;
        if thread["id"] != native
            || thread["historyMode"] != "paginated"
            || !matches!(
                thread["status"]["type"].as_str(),
                Some("idle" | "notLoaded")
            )
        {
            return Err(io::Error::other("Codex history is busy or unavailable."));
        }
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Incomplete or changing Codex history.",
            )
        };
        let mut history = Vec::new();
        let mut cursor = None;
        let mut visited = HashSet::new();
        let mut seen = HashSet::new();
        loop {
            let page = self
                .turns_page(native, "desc", "summary", 100, cursor.as_deref())
                .await?;
            let data = page["data"].as_array().ok_or_else(invalid)?;
            for turn in data {
                let id = turn["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(invalid)?;
                if !matches!(
                    turn["status"].as_str(),
                    Some("completed" | "interrupted" | "failed")
                ) || !seen.insert(id.to_owned())
                {
                    return Err(invalid());
                }
                history.push(id.to_owned());
            }
            if page.get("nextCursor").is_some_and(Value::is_null) {
                history.reverse();
                return Ok(history);
            }
            let next = page["nextCursor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(invalid)?;
            if data.is_empty() || !visited.insert(next.to_owned()) {
                return Err(invalid());
            }
            cursor = Some(next.to_owned());
        }
    }

    pub async fn prepare_revert<'a>(
        &'a mut self,
        native: &'a str,
        turns: &[String],
    ) -> io::Result<PreparedRevert<'a>> {
        if turns.is_empty() {
            return Err(io::Error::other("Choose a Codex turn to revert."));
        }
        if !self.can_revert(native).await? {
            return Err(io::Error::other(
                "This Codex conversation does not support reverting. Edit in a new conversation instead.",
            ));
        }
        self.open_thread(ThreadRequest::Resume { thread_id: native })
            .await?;
        let history = self.rollback_history(native).await?;
        if !history.ends_with(turns) {
            return Err(io::Error::other(
                "Codex history has changed. Refresh the conversation and select the message again.",
            ));
        }
        Ok(PreparedRevert {
            provider: self,
            native,
            keep: history.len() - turns.len(),
            history,
        })
    }

    pub async fn revert(&mut self, native: &str, turns: &[String]) -> io::Result<()> {
        self.prepare_revert(native, turns).await?.apply().await
    }

    /// Mismatches are errors. Returns true if the verified suffix starts at the first turn.
    async fn verify_turn_suffix(&mut self, native: &str, turns: &[String]) -> io::Result<bool> {
        let mut cursor = None;
        let mut visited = HashSet::new();
        let mut remaining = turns.iter().rev();
        loop {
            let page = self
                .turns_page(
                    native,
                    "desc",
                    "summary",
                    remaining.len().min(100),
                    cursor.as_deref(),
                )
                .await?;
            let changed = || {
                io::Error::other(
                    "Codex history has changed. Refresh the conversation and select the message again.",
                )
            };
            let data = page["data"]
                .as_array()
                .filter(|data| !data.is_empty())
                .ok_or_else(changed)?;
            for turn in data {
                let expected = remaining.next().ok_or_else(changed)?;
                if turn["id"].as_str() != Some(expected.as_str()) || turn["status"] == "inProgress"
                {
                    return Err(changed());
                }
            }
            if remaining.len() == 0 {
                return Ok(page["nextCursor"].is_null());
            }
            let next = page["nextCursor"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(changed)?;
            if !visited.insert(next.to_owned()) {
                return Err(changed());
            }
            cursor = Some(next.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn copying_checks_the_entire_history_without_resuming_the_source() -> io::Result<()> {
        let script = r#"
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request['method']
    p = request['params']
    if method == 'initialize':
        result = {'userAgent':'fixture/1.0'}
    elif method == 'thread/read':
        assert not p['includeTurns']
        result = {'thread':{'id':'source','status':{'type':'notLoaded'},'ephemeral':False,'cwd':os.getcwd()}}
    elif method == 'thread/turns/list':
        assert p['sortDirection'] == 'desc' and p['itemsView'] == 'summary'
        older = p['cursor'] == 'next'
        result = {'data':[{'id':'first' if older else 'last','status':'completed'}],
                  'nextCursor':None if older else 'next'}
    elif method == 'thread/fork':
        assert p['threadId'] == 'source' and p['lastTurnId'] == 'last'
        assert p.get('config') is None
        result = {'thread':{'id':'copy'}}
    else:
        raise ValueError(method)
    print(json.dumps({'id':request['id'],'result':result}),flush=True)
"#;
        let mut command =
            tokio::process::Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args(["-I", "-u", "-c", script]);
        let cwd = std::env::current_dir()?;
        let mut provider = Codex::connect_command(command).await?;
        let turns = ["first".to_owned(), "last".to_owned()];
        for incomplete in [&turns[..1], &turns[1..]] {
            assert!(
                provider
                    .verify_export_history("source", incomplete, &cwd)
                    .await
                    .is_err()
            );
        }
        provider
            .verify_export_history("source", &turns, &cwd)
            .await?;
        let copy = provider.fork_thread("source", "last", &cwd, "test").await?;
        assert_eq!(copy, "copy");
        provider.shutdown().await
    }
}
