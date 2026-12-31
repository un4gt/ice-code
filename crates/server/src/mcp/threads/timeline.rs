use std::io;

use ice::orchestration::{Run, Thread, TimelineEntry as Entry, Workspace};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{Context, Error, Result, run_status, summary, tools};

const RESULT_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Read {
    thread_id: String,
    item_id: Option<String>,
    text_offset: Option<usize>,
    view: Option<View>,
    after_position: Option<i64>,
    before_position: Option<usize>,
    limit: Option<usize>,
    run_limit: Option<usize>,
    max_chars_per_item: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum View {
    Messages,
    Activity,
}

struct Item<'a> {
    run: &'a Run,
    inherited: bool,
    position: usize,
    entry: Entry<'a>,
}

impl Item<'_> {
    fn id(&self) -> String {
        match self.entry {
            Entry::Prompt => self.run.message_id.clone(),
            Entry::Reply(reply) => reply.id.to_string(),
            Entry::Activity(activity) => format!("{}:{}", self.run.id, activity.id),
            Entry::Steer(message) => message.id.clone(),
            Entry::Subagent(task_id) => format!("{}:subagent:{task_id}", self.run.id),
        }
    }
}

fn items(thread: &Thread) -> impl Iterator<Item = Item<'_>> {
    thread
        .runs
        .iter()
        .enumerate()
        .flat_map(move |(index, run)| {
            run.chat_timeline()
                .into_iter()
                .map(move |entry| (run, entry, index < thread.metadata.inherited_runs))
        })
        .enumerate()
        .map(|(position, (run, entry, inherited))| Item {
            run,
            position,
            entry,
            inherited,
        })
}

pub(super) fn count(thread: &Thread) -> usize {
    thread
        .runs
        .iter()
        .map(|run| {
            if run.is_system_delivery() {
                return run.chat_timeline().len();
            }
            1 + if run.items.is_empty() {
                run.replies.len() + run.activities.len()
            } else {
                run.items.len()
            }
        })
        .sum()
}

pub(super) fn read(context: &Context<'_>, input: Read) -> Result<Value> {
    if input.after_position.is_some_and(|offset| offset < -1)
        || (input.before_position.is_some() && input.after_position.is_some())
        || (input.text_offset.is_some() && input.item_id.is_none())
    {
        return Err(Error::invalid("Invalid position or text cursor"));
    }
    let limit = tools::page_limit(input.limit, 20, 100)?;
    let run_limit = tools::page_limit(input.run_limit, 10, 50)?;
    let max_chars = tools::page_limit(input.max_chars_per_item, 2_000, 20_000)?;
    Ok(context.service.read(|workspace| -> io::Result<_> {
        let thread = tools::thread(workspace, &input.thread_id)?;
        let mut detail = summary(context, thread, OffsetDateTime::now_utc());
        detail["runCount"] = json!(thread.local_runs().iter().filter(|run| run.chat_message_id().is_some()).count());
        detail["activeRunId"] = json!(thread.runs.last().filter(|run| run.status.is_active()).map(|run| run.id));
        if let Some(wait) = thread.runs.last().and_then(|run| run.provider_wait) {
            detail["providerWait"] = json!(wait);
        }
        detail["archived"] = json!(thread.metadata.archived_at.is_some());
        detail["branch"] = json!(thread.branch);
        detail["worktreePath"] = json!(thread.metadata.worktree_path);
        detail["titleRegeneration"] = json!(thread.metadata.title_regeneration);
        detail["pendingRequestCount"] = json!(thread.runs.last().map_or(0, |run| run.approvals.len()+run.questions.len()));
        let recent_runs = thread.local_runs().iter().enumerate().rev().filter(|(_, run)| run.chat_message_id().is_some()).take(run_limit).map(|(index, run)| {
            json!({"runId":run.id,"ordinal":index+1,"status":run_status(run),
                "providerInstanceId":run.model.instance_id,"model":run.model.model,
                "requestedAt":run.requested_at,"startedAt":run.started_at,"completedAt":run.completed_at})
        }).collect::<Vec<_>>();
        let mut page = Vec::new();
        let mut next = None;
        let mut earlier = None;
        let mut more = false;
        if let Some(id) = &input.item_id {
            let item = items(thread).find(|item| &item.id() == id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The item was not found."))?;
            page.push(project_item(
                workspace,
                thread,
                &item,
                input.text_offset.unwrap_or(0),
                max_chars,
            ));
        } else {
            let visible: Vec<_> = items(thread)
                .filter(|item| {
                    !matches!(input.view, None | Some(View::Messages))
                        || !matches!(item.entry, Entry::Activity(_) | Entry::Subagent(_))
                })
                .collect();
            let lower = input.after_position.map_or(0, |cursor| {
                visible.partition_point(|item| item.position as i64 <= cursor)
            });
            let upper = input.before_position.map_or(visible.len(), |cursor| {
                visible.partition_point(|item| item.position < cursor)
            });
            let forward = input.after_position.is_some();
            let selection = if forward {
                &visible[lower..lower.saturating_add(limit).min(upper)]
            } else {
                &visible[upper.saturating_sub(limit)..upper]
            };
            let mut budget = RESULT_BYTES;
            let ordered: Box<dyn Iterator<Item = &Item<'_>>> = if forward {
                Box::new(selection.iter())
            } else {
                Box::new(selection.iter().rev())
            };
            for item in ordered {
                let value = project_item(workspace, thread, item, 0, max_chars);
                let bytes = value.to_string().len();
                if !page.is_empty() && bytes > budget {
                    break;
                }
                budget = budget.saturating_sub(bytes);
                page.push(value);
            }
            if !forward {
                page.reverse();
            }
            if let (Some(first), Some(last)) = (page.first(), page.last()) {
                let first = first["position"].as_u64().unwrap_or_default();
                let last = last["position"].as_u64().unwrap_or_default();
                more = visible.last().is_some_and(|item| item.position as u64 > last);
                next = Some(last);
                earlier = visible.first().filter(|item| (item.position as u64) < first).map(|_| first);
            }
        }
        Ok(json!({"thread":detail,"recentRuns":recent_runs,"items":page,
            "nextPosition":next,"hasMore":more,"earlierPosition":earlier}))
    })??)
}

fn project_item(
    workspace: &Workspace,
    thread: &Thread,
    item: &Item<'_>,
    offset: usize,
    limit: usize,
) -> Value {
    let (kind, text, title, message, updated) = match item.entry {
        Entry::Prompt => (
            "user_message",
            Some(item.run.prompt.as_str()),
            None,
            Some(item.run.message_id.clone()),
            &item.run.requested_at,
        ),
        Entry::Reply(reply) => (
            "assistant_message",
            Some(reply.text.as_str()),
            None,
            Some(reply.id.to_string()),
            &reply.updated_at,
        ),
        Entry::Steer(message) => (
            "user_message",
            Some(message.text.as_str()),
            None,
            Some(message.id.clone()),
            &message.created_at,
        ),
        Entry::Activity(activity) => (
            "activity",
            activity.detail.as_deref(),
            Some(activity.title.as_str()),
            None,
            item.run
                .completed_at
                .as_ref()
                .unwrap_or(&item.run.requested_at),
        ),
        Entry::Subagent(task_id) => {
            let child_title = workspace
                .delegated_tasks
                .get(&task_id)
                .and_then(|task| workspace.threads.get(&task.child_thread))
                .map(|child| child.title.as_str());
            (
                "subagent",
                None,
                child_title,
                None,
                item.run
                    .completed_at
                    .as_ref()
                    .unwrap_or(&item.run.requested_at),
            )
        }
    };
    let sliced = text.map(|text| text_page(text, offset, limit));
    let (author, source) = match item.entry {
        Entry::Prompt if thread.metadata.created_by_agent => (Some("agent"), Some("mcp")),
        Entry::Prompt => (Some("user"), Some("server")),
        Entry::Steer(_) => (Some("agent"), Some("mcp")),
        Entry::Reply(_) => (Some("agent"), Some("provider")),
        Entry::Activity(_) | Entry::Subagent(_) => (None, None),
    };
    let mut projected = json!({"position":item.position,"visibility":if item.inherited {"inherited"} else {"local"},
        "sourceThreadId":if item.inherited {thread.metadata.parent_thread.as_deref().unwrap_or(&thread.id)} else {&thread.id},
        "itemId":item.id(),"runId":item.run.id,"messageId":message,"createdBy":author,
        "creationSource":source,
        "type":kind,"status":if item.run.status.is_active() && kind != "user_message" {"running"} else {"completed"},
        "title":area_title(title),"text":sliced.map(|(text, _)| text),
        "textTruncated":sliced.is_some_and(|(_, next)| next.is_some()),
        "nextTextOffset":sliced.and_then(|(_, next)| next),"updatedAt":updated});
    if let Entry::Steer(input) = item.entry
        && let Some(receipt) = input.receipt
    {
        projected["steerReceipt"] = json!(receipt);
    }
    projected
}

fn area_title(title: Option<&str>) -> Option<String> {
    title.map(|title| title.chars().take(512).collect())
}

fn text_page(text: &str, offset: usize, limit: usize) -> (&str, Option<usize>) {
    let mut chars = text.char_indices().peekable();
    let mut units: usize = 0;
    while units < offset {
        let Some((_, ch)) = chars.next() else { break };
        units += ch.len_utf16();
    }
    let start = chars.peek().map_or(text.len(), |(idx, _)| *idx);
    let end = units.saturating_add(limit);
    while let Some((_, ch)) = chars.peek() {
        if units + ch.len_utf16() > end && units > offset {
            break;
        }
        units += ch.len_utf16();
        chars.next();
    }
    let cut = chars.peek().map(|(idx, _)| *idx);
    (&text[start..cut.unwrap_or(text.len())], cut.map(|_| units))
}
