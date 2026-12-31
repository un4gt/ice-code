use super::{Codex, Provider, ThreadRequest, sessions::visible_turn};
use futures_util::future::BoxFuture;
use ice_provider::handoff::{NativeHistory, NativeSessionHandoff, NativeTurn};
use std::{collections::HashSet, io, path::Path};

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Codex history no longer matches ICE Code. Check the original session and checkout. ICE Code kept its history unchanged.",
    )
}

impl Codex {
    async fn check_handoff(&mut self, history: &NativeHistory<'_>) -> io::Result<()> {
        let thread = self.history_metadata(history.native_id).await?;
        if history.turns.is_empty()
            || thread["id"] != history.native_id
            || thread["ephemeral"] != false
            || thread["cwd"].as_str().map(Path::new) != Some(history.cwd)
            || !history.cwd.is_dir()
        {
            return Err(changed());
        }
        if !matches!(
            thread["status"]["type"].as_str(),
            Some("idle" | "notLoaded")
        ) {
            return Err(io::Error::other(
                "Finish the active Codex turn and close the CLI before retrying.",
            ));
        }
        Ok(())
    }

    /// Verify the old history in the same pass that locates new turn IDs.
    /// Summary pages are newest first, so the old segment must end at page exhaustion.
    async fn addition_ids(&mut self, history: &NativeHistory<'_>) -> io::Result<Vec<String>> {
        let anchor = history.turns.last().ok_or_else(changed)?;
        let mut known = history.turns.iter().rev();
        let mut reached_anchor = false;
        let mut additions = Vec::new();
        let mut cursor = None;
        let mut visited = HashSet::new();
        loop {
            let page = self
                .turns_page(history.native_id, "desc", "summary", 100, cursor.as_deref())
                .await?;
            let data = page["data"]
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or_else(changed)?;
            for turn in data {
                let id = turn["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(changed)?;
                if !matches!(
                    turn["status"].as_str(),
                    Some("completed" | "interrupted" | "failed")
                ) {
                    return Err(changed());
                }
                if reached_anchor || id == anchor {
                    reached_anchor = true;
                    if known.next().map(String::as_str) != Some(id) {
                        return Err(changed());
                    }
                    continue;
                }
                if additions.len() >= 2_000 {
                    return Err(io::Error::other(
                        "More than 2,000 external turns need synchronization. ICE Code kept its history unchanged.",
                    ));
                }
                additions.push(id.to_owned());
            }
            if page.get("nextCursor").is_some_and(|next| next.is_null()) {
                break;
            }
            let next = page["nextCursor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(changed)?;
            if known.len() == 0 || !visited.insert(next.to_owned()) {
                return Err(changed());
            }
            cursor = Some(next.to_owned());
        }
        let mut seen = HashSet::new();
        if known.len() != 0
            || history
                .turns
                .iter()
                .chain(&additions)
                .any(|id| !seen.insert(id))
        {
            return Err(changed());
        }
        Ok(additions)
    }

    async fn read_additions(&mut self, history: NativeHistory<'_>) -> io::Result<Vec<NativeTurn>> {
        let native = history.native_id;
        let additions = self.addition_ids(&history).await?;
        let mut turns = Vec::with_capacity(additions.len());
        let mut remaining = 4 * 1024 * 1024usize;
        let mut cursor = None;
        while turns.len() < additions.len() {
            let count = (additions.len() - turns.len()).min(10);
            let page = self
                .turns_page(native, "desc", "full", count, cursor.as_deref())
                .await?;
            for item in page["data"]
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= count)
                .ok_or_else(changed)?
            {
                let timestamp = item["startedAt"].as_i64().ok_or_else(changed)?;
                let turn = visible_turn(item, timestamp)?;
                if additions.get(turns.len()) != Some(&turn.id) {
                    return Err(changed());
                }
                remaining = remaining.checked_sub(turn.prompt.len() + turn.response.len())
                    .ok_or_else(|| io::Error::other(
                        "External messages exceed the 4 MiB sync limit. ICE Code kept its history unchanged.",
                    ))?;
                turns.push(turn);
            }
            if turns.len() < additions.len() {
                cursor = Some(
                    page["nextCursor"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(changed)?
                        .to_owned(),
                );
            }
        }
        turns.reverse();
        Ok(turns)
    }
}

impl NativeSessionHandoff for Codex {
    fn release(mut self, history: NativeHistory<'_>) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let result = async {
                self.check_handoff(&history).await?;
                if !self.addition_ids(&history).await?.is_empty() {
                    return Err(changed());
                }
                Ok(())
            }
            .await;
            let closed = self.shutdown().await;
            result?;
            closed
        })
    }

    fn reclaim<'a>(
        &'a mut self,
        history: NativeHistory<'a>,
    ) -> BoxFuture<'a, io::Result<Vec<NativeTurn>>> {
        Box::pin(async move {
            self.check_handoff(&history).await?;
            self.open_thread(ThreadRequest::Resume {
                thread_id: history.native_id,
            })
            .await
            .map_err(|error| {
                io::Error::other(format!(
                    "Could not reacquire the Codex session. Close the CLI and retry. {error}"
                ))
            })?;
            self.check_handoff(&history).await?;
            self.read_additions(history).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_an_exact_prefix_can_receive_paged_external_turns() -> io::Result<()> {
        let script = r#"
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method, p = request['method'], request['params']
    if method == 'initialize':
        result = {'userAgent':'fixture/1.0'}
    elif method == 'thread/read':
        result = {'thread':{'id':p['threadId'],'status':{'type':'idle'},'ephemeral':False,'cwd':os.getcwd()}}
    elif method == 'thread/resume':
        assert p['excludeTurns']
        result = {'thread':{'id':p['threadId']}}
    elif method == 'thread/turns/list':
        assert p['sortDirection'] == 'desc'
        case = p['threadId']
        ids = {'duplicate':'ccba', 'missing':'dca', 'changed':'dcbx'}.get(case, 'dcba')
        index = int(p['cursor'] or 0)
        turn = {'id':ids[index], 'status':'completed'}
        if case == 'busy' and index == 0: turn['status'] = 'inProgress'
        if p['itemsView'] == 'full':
            assert case in ('ok', 'reordered') and index < 2 and p['limit'] <= 2 - index
            if case == 'reordered': turn['id'] = 'x'
            turn.update(startedAt=100-index, items=[
                {'type':'userMessage','content':[{'type':'text','text':ids[index]}]},
                {'type':'commandExecution','command':'never replay'},
                {'type':'agentMessage','text':'answer '+ids[index]}])
        result = {'data':[turn], 'nextCursor':str(index+1) if index+1 < len(ids) else None}
    else:
        raise ValueError(method)
    print(json.dumps({'id':request['id'],'result':result}),flush=True)
"#;
        let mut command =
            tokio::process::Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args(["-I", "-u", "-c", script]);
        let cwd = std::env::current_dir()?;
        let turns = ["a".to_owned(), "b".to_owned()];
        let history = |native_id| NativeHistory {
            native_id,
            cwd: &cwd,
            turns: &turns,
        };
        let mut provider = Codex::connect_command(command).await?;
        for case in ["duplicate", "missing", "changed", "busy", "reordered"] {
            assert!(
                provider.read_additions(history(case)).await.is_err(),
                "{case}"
            );
        }
        let added = provider.reclaim(history("ok")).await?;
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].id, "c");
        assert_eq!(added[0].prompt, "c");
        assert_eq!(added[1].id, "d");
        assert_eq!(added[1].response, "answer d");
        assert_eq!(added[1].started_at, 100);
        provider.shutdown().await
    }
}
