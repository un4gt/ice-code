//! Read-only orchestration queries: diffs, turn items, thread families, pagination, and search.

mod diff_compose;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
    io,
};

use ice::orchestration::{RunItem, Thread, Workspace};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::ServerState;

use super::{
    commands::{decode, missing},
    projection,
};

const MAX_COMBINED_DIFF_BYTES: usize = 1024 * 1024;
const CHECKPOINT_DIFF_TRUNCATED_MARKER: &str = "\n\n[truncated]";
const MAX_SNIPPET_CHARS: usize = 240;

pub(super) fn archived_shell_snapshot(state: &ServerState) -> io::Result<Value> {
    state.orchestration.read(|workspace| {
        let catalog = state.orchestration.catalog.borrow();
        let projects: Vec<_> = workspace
            .projects
            .values()
            .map(projection::project)
            .collect();
        let threads: Vec<_> = workspace
            .threads
            .values()
            .filter(|t| {
                t.metadata.archived_at.is_some()
                    && (!t.is_side_chat() || !t.id.starts_with("side-chat-"))
            })
            .map(|t| projection::thread_shell(t, &catalog))
            .collect();
        json!({
            "schemaVersion": 1,
            "snapshotSequence": workspace.sequence,
            "projects": projects,
            "threads": threads,
        })
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnDiffInput {
    thread_id: String,
    from_turn_count: usize,
    to_turn_count: usize,
    #[serde(default)]
    ignore_whitespace: bool,
}

pub(super) fn get_turn_diff(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: TurnDiffInput = decode(payload)?;
    if input.from_turn_count > input.to_turn_count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fromTurnCount must be less than or equal to toTurnCount",
        ));
    }
    read_thread_diff(
        state,
        &input.thread_id,
        input.from_turn_count,
        input.to_turn_count,
        input.ignore_whitespace,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullThreadDiffInput {
    thread_id: String,
    to_turn_count: usize,
    #[serde(default)]
    ignore_whitespace: bool,
}

pub(super) fn get_full_thread_diff(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: FullThreadDiffInput = decode(payload)?;
    read_thread_diff(
        state,
        &input.thread_id,
        0,
        input.to_turn_count,
        input.ignore_whitespace,
    )
}

fn read_thread_diff(
    state: &ServerState,
    thread_id: &str,
    from_turn_count: usize,
    to_turn_count: usize,
    ignore_whitespace: bool,
) -> io::Result<Value> {
    let diff_text = state.orchestration.read(|workspace| {
        let thread = workspace
            .threads
            .get(thread_id)
            .ok_or_else(|| missing("Thread"))?;
        Ok::<_, io::Error>(diff_compose::compose_run_diffs(
            thread.local_runs(),
            from_turn_count,
            to_turn_count,
            ignore_whitespace,
            MAX_COMBINED_DIFF_BYTES,
            CHECKPOINT_DIFF_TRUNCATED_MARKER,
        ))
    })??;
    Ok(json!({
        "threadId": thread_id,
        "fromTurnCount": from_turn_count,
        "toTurnCount": to_turn_count,
        "diff": diff_text,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetTurnItemInput {
    thread_id: String,
    item_id: String,
}

pub(super) fn get_turn_item(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: GetTurnItemInput = decode(payload)?;
    state.orchestration.read(|workspace| {
        let thread = workspace
            .threads
            .get(&input.thread_id)
            .ok_or_else(|| missing("Thread"))?;
        let catalog = state.orchestration.catalog.borrow();
        let projected = projection::thread_projection(thread, Some(workspace), &catalog);
        let item = projected["turnItems"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["id"].as_str() == Some(input.item_id.as_str()))
            })
            .cloned()
            .unwrap_or(Value::Null);
        Ok(json!({ "item": item }))
    })?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadFamilyInput {
    thread_id: String,
}

pub(super) fn get_thread_family(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: ThreadFamilyInput = decode(payload)?;
    state.orchestration.read(|workspace| {
        let Some(target) = workspace.threads.get(&input.thread_id) else {
            return json!({
                "snapshotSequence": workspace.sequence,
                "threads": [],
            });
        };
        let target_root = root_thread_id(workspace, target);
        let catalog = state.orchestration.catalog.borrow();
        let threads: Vec<_> = workspace
            .threads
            .values()
            .filter(|thread| {
                thread.metadata.archived_at.is_none()
                    && (!thread.is_side_chat() || !thread.id.starts_with("side-chat-"))
                    && root_thread_id(workspace, thread) == target_root
            })
            .map(|thread| projection::thread_shell(thread, &catalog))
            .collect();
        json!({
            "snapshotSequence": workspace.sequence,
            "threads": threads,
        })
    })
}

fn root_thread_id<'a>(workspace: &'a Workspace, thread: &'a Thread) -> &'a str {
    let mut current = thread;
    let mut visited = HashSet::new();
    visited.insert(current.id.as_str());
    loop {
        let parent = current
            .side_chat
            .as_ref()
            .map(|s| s.parent_id.as_str())
            .or(current.metadata.parent_thread.as_deref());
        let Some(parent_id) = parent else {
            return current.id.as_str();
        };
        if !visited.insert(parent_id) {
            return current.id.as_str();
        }
        match workspace.threads.get(parent_id) {
            Some(next) => current = next,
            None => return parent_id,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OlderSettledCursor {
    settled_at: String,
    thread_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OlderSettledInput {
    before: OlderSettledCursor,
    project_ids: Option<Vec<String>>,
    limit: usize,
}

pub(super) fn get_older_settled_threads(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: OlderSettledInput = decode(payload)?;
    if input.limit > 50 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "limit must be between 0 and 50",
        ));
    }
    let before_dt = OffsetDateTime::parse(input.before.settled_at.trim(), &Rfc3339)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid before.settledAt"))?;
    let project_filter: Option<HashSet<&str>> = input
        .project_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect());

    state.orchestration.read(|workspace| {
        let mut eligible: Vec<(OffsetDateTime, &Thread)> = workspace
            .threads
            .values()
            .filter(|thread| is_listed_top_level(thread))
            .filter(|thread| {
                project_filter
                    .as_ref()
                    .is_none_or(|allowed| allowed.contains(thread.project_id.as_str()))
            })
            .filter_map(|thread| {
                let settled = thread.metadata.settled_at.as_deref()?;
                let dt = OffsetDateTime::parse(settled, &Rfc3339).ok()?;
                let below_cursor = match input.before.thread_id.as_deref() {
                    None => dt < before_dt,
                    Some(cursor_id) => {
                        dt < before_dt || (dt == before_dt && thread.id.as_str() > cursor_id)
                    }
                };
                below_cursor.then_some((dt, thread.as_ref()))
            })
            .collect();

        eligible.sort_by(|(a_dt, a_thread), (b_dt, b_thread)| {
            Reverse(*a_dt)
                .cmp(&Reverse(*b_dt))
                .then_with(|| a_thread.id.cmp(&b_thread.id))
        });

        let mut counts_by_project: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, thread) in &eligible {
            *counts_by_project
                .entry(thread.project_id.as_str())
                .or_insert(0) += 1;
        }

        if input.limit == 0 {
            let counts: Vec<_> = counts_by_project
                .into_iter()
                .map(|(project_id, count)| json!({ "projectId": project_id, "count": count }))
                .collect();
            return json!({
                "snapshotSequence": workspace.sequence,
                "threads": [],
                "counts": counts,
            });
        }

        let catalog = state.orchestration.catalog.borrow();
        let threads: Vec<_> = eligible
            .into_iter()
            .take(input.limit)
            .map(|(_, thread)| projection::thread_shell(thread, &catalog))
            .collect();
        json!({
            "snapshotSequence": workspace.sequence,
            "threads": threads,
            "counts": [],
        })
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchThreadsInput {
    query: String,
    limit: Option<usize>,
    older_settled_before: Option<String>,
    project_ids: Option<Vec<String>>,
    #[serde(default)]
    titles_only: bool,
}

pub(super) fn search_threads(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: SearchThreadsInput = decode(payload)?;
    let query = input.query.trim();
    if query.chars().count() < 2 || query.chars().count() > 200 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "query must be between 2 and 200 characters",
        ));
    }
    let limit = input.limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "limit must be between 1 and 50",
        ));
    }
    let older_before = input
        .older_settled_before
        .as_deref()
        .map(|raw| {
            OffsetDateTime::parse(raw.trim(), &Rfc3339).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "Invalid olderSettledBefore")
            })
        })
        .transpose()?;
    let folded_query = query.to_lowercase();
    let project_filter: Option<HashSet<&str>> = input
        .project_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect());

    state.orchestration.read(|workspace| {
        let mut matches = Vec::new();
        let mut older_threads = Vec::new();
        let catalog = state.orchestration.catalog.borrow();

        for thread in workspace.threads.values() {
            if !is_listed_top_level(thread) {
                continue;
            }
            if let Some(allowed) = &project_filter
                && !allowed.contains(thread.project_id.as_str())
            {
                continue;
            }

            let best_message = if input.titles_only {
                None
            } else {
                best_thread_message_match(thread, &folded_query)
            };

            let older_settled = older_before.is_some_and(|cutoff| {
                thread
                    .metadata
                    .settled_at
                    .as_deref()
                    .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
                    .is_some_and(|dt| dt < cutoff)
            });

            if older_settled {
                let project_title = workspace
                    .projects
                    .get(&thread.project_id)
                    .map(|p| p.title.as_str())
                    .unwrap_or_default();
                let header_hit = thread.title.to_lowercase().contains(&folded_query)
                    || thread
                        .branch
                        .as_deref()
                        .is_some_and(|b| b.to_lowercase().contains(&folded_query))
                    || project_title.to_lowercase().contains(&folded_query);
                if header_hit || best_message.is_some() {
                    older_threads.push((
                        header_hit,
                        OffsetDateTime::parse(&thread.updated_at, &Rfc3339).ok(),
                        thread.id.as_str(),
                        thread,
                    ));
                }
            }

            if let Some(hit) = best_message {
                matches.push(hit);
            }
        }

        matches.sort_by(|a, b| {
            b.quality
                .total_cmp(&a.quality)
                .then_with(|| b.timestamp.cmp(&a.timestamp))
                .then_with(|| a.thread_id.cmp(&b.thread_id))
        });
        matches.truncate(limit);

        let match_values: Vec<_> = matches
            .into_iter()
            .map(|hit| {
                json!({
                    "threadId": hit.thread_id,
                    "projectId": hit.project_id,
                    "source": hit.source,
                    "snippet": hit.snippet,
                    "messageCreatedAt": hit.created_at,
                    "quality": hit.quality,
                    "hits": hit.hits,
                    "messageId": hit.message_id,
                })
            })
            .collect();

        let mut response = json!({
            "matches": match_values,
            "snapshotSequence": workspace.sequence,
        });
        if older_before.is_some() {
            older_threads.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| a.2.cmp(b.2))
            });
            let shells: Vec<_> = older_threads
                .into_iter()
                .take(limit)
                .map(|(_, _, _, thread)| projection::thread_shell(thread, &catalog))
                .collect();
            response["threads"] = json!(shells);
        }
        response
    })
}

fn is_listed_top_level(thread: &Thread) -> bool {
    thread.metadata.archived_at.is_none() && !thread.is_side_chat() && !thread.is_subagent()
}

struct ThreadSearchHit {
    thread_id: String,
    project_id: String,
    source: &'static str,
    snippet: String,
    created_at: String,
    timestamp: Option<OffsetDateTime>,
    message_id: String,
    quality: f64,
    hits: usize,
}

fn best_thread_message_match(thread: &Thread, folded_query: &str) -> Option<ThreadSearchHit> {
    let mut best: Option<ThreadSearchHit> = None;
    let mut total_hits = 0usize;

    for run in &thread.runs {
        let mut entries: Vec<(String, &'static str, &str, &str)> = vec![(
            run.message_id.clone(),
            "user",
            run.prompt.as_str(),
            run.requested_at.as_str(),
        )];
        if run.items.is_empty() {
            entries.extend(run.replies.iter().map(|reply| {
                (
                    reply.id.to_string(),
                    "assistant",
                    reply.text.as_str(),
                    reply.created_at.as_str(),
                )
            }));
        } else {
            entries.extend(run.items.iter().filter_map(|item| match item {
                RunItem::Reply(id) => run.replies.iter().find(|r| r.id == *id).map(|reply| {
                    (
                        reply.id.to_string(),
                        "assistant",
                        reply.text.as_str(),
                        reply.created_at.as_str(),
                    )
                }),
                RunItem::Steer(id) => run.steering.iter().find(|s| s.id == *id).map(|steer| {
                    (
                        steer.id.clone(),
                        "user",
                        steer.text.as_str(),
                        steer.created_at.as_str(),
                    )
                }),
                RunItem::Activity(_) | RunItem::Subagent(_) => None,
            }));
        }

        for (message_id, source, body, created_at) in entries {
            let folded = body.to_lowercase();
            let Some(pos) = folded.find(folded_query) else {
                continue;
            };
            total_hits += 1;
            let quality = match_quality(&folded, pos, folded_query.len());
            let timestamp = OffsetDateTime::parse(created_at, &Rfc3339).ok();
            let replace = best.as_ref().is_none_or(|current| {
                quality > current.quality
                    || (quality == current.quality && timestamp >= current.timestamp)
            });
            if replace {
                best = Some(ThreadSearchHit {
                    thread_id: thread.id.clone(),
                    project_id: thread.project_id.clone(),
                    source,
                    snippet: build_snippet(body, folded_query),
                    created_at: created_at.to_owned(),
                    timestamp,
                    message_id,
                    quality,
                    hits: 0,
                });
            }
        }
    }

    best.map(|mut hit| {
        hit.hits = total_hits;
        hit
    })
}

fn match_quality(folded: &str, start: usize, len: usize) -> f64 {
    let before_boundary = start == 0
        || folded[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric());
    let end = start + len;
    let after_boundary = end >= folded.len()
        || folded[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric());
    if before_boundary && after_boundary {
        1.0
    } else if before_boundary {
        0.8
    } else {
        0.3
    }
}

fn build_snippet(body: &str, folded_query: &str) -> String {
    let folded = body.to_lowercase();
    let byte = folded
        .find(folded_query)
        .and_then(|start| map_folded_offset(body, start))
        .unwrap_or(0);
    let context = body[..byte]
        .char_indices()
        .rev()
        .nth(24)
        .map_or(0, |(idx, _)| idx);
    let prefix = if context > 0 { "…" } else { "" };
    let normalized = body[context..]
        .chars()
        .take(MAX_SNIPPET_CHARS)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut snippet = format!("{prefix}{normalized}");
    if snippet.chars().count() > MAX_SNIPPET_CHARS {
        snippet = snippet.chars().take(MAX_SNIPPET_CHARS - 1).collect();
        snippet.push('…');
    }
    snippet
}

fn map_folded_offset(body: &str, target: usize) -> Option<usize> {
    let mut folded_offset = 0usize;
    for (byte, ch) in body.char_indices() {
        let width = ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if folded_offset + width > target {
            return Some(byte);
        }
        folded_offset += width;
    }
    None
}
