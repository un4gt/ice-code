//! Plan a page using timeline identities before materializing any item bodies.
use super::{ServerState, commands, projection};
use crate::orchestration::{Pages, timeline::Timeline};
use ice::orchestration::{Run, TimelineEntry, Workspace};
use serde_json::{Value, json};
use std::{collections::HashMap, io, ops::Range};
use uuid::Uuid;

const PAGE_ITEMS: usize = 75;
const PAGE_TURNS: usize = 10;
// Leave space for the stream envelope and completion marker.
pub(super) const PAGE_BYTES: usize = 512 * 1024 - 2048;
pub(super) const MESSAGE_LIMIT: usize = 24 * 1024;
pub(super) const DETAIL_LIMIT: usize = 4096;

pub(super) struct Window<'a> {
    pub index: &'a Timeline,
    pub selected: &'a [Run],
    pub raw_start: usize,
    pub visible_start: usize,
    pub runs: HashMap<Uuid, Range<usize>>,
    pub offset: usize,
    pub latest: bool,
    pub preview: bool,
}

impl Timeline {
    fn cursor(&self, start: usize) -> Option<String> {
        let anchor = self.boundaries.get(start)?;
        (start > 0).then(|| format!("v1.{start}.{anchor:016x}"))
    }

    fn boundary(&self, cursor: &str) -> Option<usize> {
        let start = cursor.split('.').nth(1)?.parse().ok()?;
        (self.cursor(start)? == cursor).then_some(start)
    }

    fn recent_start(&self, end: usize, multiplier: usize) -> usize {
        let turns = self.spans.partition_point(|s| s.entries.start < end);
        let first = turns.saturating_sub(PAGE_TURNS * multiplier);
        let limit = end.saturating_sub(PAGE_ITEMS * multiplier);
        self.spans
            .get(first)
            .map_or(limit, |s| limit.max(s.entries.start))
    }

    fn covered_runs(&self, range: Range<usize>) -> Range<usize> {
        let first = self.spans.partition_point(|s| s.entries.end <= range.start);
        let last = self.spans.partition_point(|s| s.entries.start < range.end);
        first..last
    }
}

fn with_pages<T>(
    state: &ServerState,
    ws: &Workspace,
    id: &str,
    read: impl FnOnce(&Pages<'_>) -> io::Result<T>,
) -> io::Result<T> {
    ws.threads.read_revision(id, |thread, deferred| {
        if thread.is_side_chat() && thread.id.starts_with("side-chat-") {
            return Err(commands::missing("Thread"));
        }
        let pages = Pages::open(&state.orchestration, thread, deferred)?;
        if deferred.is_some() {
            ws.threads.remember_timeline_items(id, pages.index.items);
        }
        read(&pages)
    })
}

pub(super) fn item(state: &ServerState, thread_id: &str, id: &str) -> io::Result<Value> {
    let ws = state.orchestration.read(Clone::clone)?;
    with_pages(state, &ws, thread_id, |pages| {
        let message = id.strip_prefix("message:");
        let activity = id
            .split_once(':')
            .and_then(|(owner, key)| Some((Uuid::parse_str(owner).ok()?, key)));
        let index = &pages.index;
        let found = index.spans.iter().enumerate().find(|(_, span)| {
            activity.is_some_and(|(owner, _)| owner == span.run)
                || message.is_some_and(|m| span.messages.iter().any(|s| s == m))
                || span.requests.iter().any(|s| s == id)
        });
        let mut window = Window {
            index,
            selected: &[],
            raw_start: 0,
            visible_start: index.spans.len(),
            runs: HashMap::new(),
            offset: index.items,
            latest: found.is_none(),
            preview: false,
        };
        let selected;
        if let Some((visible, span)) = found {
            selected = pages.runs(span.raw..span.raw + 1)?;
            let run = &selected[0];
            let timeline = run.chat_timeline();
            let entry = timeline.iter().position(|entry| match entry {
                TimelineEntry::Prompt => message == Some(&run.message_id),
                TimelineEntry::Reply(reply) => message.is_some_and(|m| m == reply.id.to_string()),
                TimelineEntry::Steer(steer) => message == Some(&steer.id),
                TimelineEntry::Activity(item) => activity == Some((run.id, item.id.as_str())),
                TimelineEntry::Subagent(task) => activity.is_some_and(|(owner, key)| {
                    owner == run.id && key == format!("subagent:{task}")
                }),
            });
            let range = entry.map_or(timeline.len()..timeline.len(), |i| i..i + 1);
            window.offset = span.ordinal + range.start;
            window.runs.insert(run.id, range);
            window.selected = &selected;
            window.raw_start = span.raw;
            window.visible_start = visible;
        }
        let catalogs = state.orchestration.catalog.borrow();
        let mut data =
            projection::project_thread(pages.thread, Some(&ws), &catalogs, Some(&window));
        let item = data["turnItems"]
            .as_array_mut()
            .and_then(|items| items.iter_mut().find(|item| item["id"] == id))
            .map(Value::take)
            .unwrap_or(Value::Null);
        Ok(json!({"item":item}))
    })
}

pub(super) fn excerpt(text: &str, limit: usize) -> Option<String> {
    (text.len() > limit).then(|| format!("{}…", &text[..text.floor_char_boundary(limit)]))
}

pub(super) fn preview_field(item: &mut Value, key: &str, limit: usize) {
    if let Some(Value::String(text)) = item.get_mut(key)
        && let Some(preview) = excerpt(text, limit)
    {
        *text = preview;
        item["iceTruncated"] = json!(true);
    }
}

pub(super) fn preview_item(item: &mut Value) {
    for key in [
        "input", "fileName", "pattern", "prompt", "result", "toolName",
    ] {
        preview_field(item, key, DETAIL_LIMIT);
    }
}

pub(super) fn fits(value: &impl serde::Serialize) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= PAGE_BYTES)
}

pub(super) fn compact(snapshot: &mut Value) {
    let projection = &mut snapshot["projection"];
    let Some(rows) = projection["visibleTurnItems"].as_array() else {
        return;
    };
    let count = rows.len();
    // Compaction is lossless only when all visible items form an exact prefix.
    if count == 0
        || !projection["turnItems"].as_array().is_some_and(|items| {
            items.len() >= count
                && rows
                    .iter()
                    .zip(items)
                    .all(|(row, item)| row["item"] == *item)
        })
    {
        return;
    }
    if let Some(items) = projection["turnItems"].as_array_mut() {
        items.drain(..count);
        snapshot["turnItemsOmitLocalVisible"] = json!(true);
    }
}

pub(super) fn snapshot(
    state: &ServerState,
    ws: &Workspace,
    id: &str,
    previous: Option<&Value>,
) -> io::Result<Value> {
    with_pages(state, ws, id, |pages| {
        page(state, ws, pages, None, previous)
    })
}

fn page(
    state: &ServerState,
    ws: &Workspace,
    pages: &Pages<'_>,
    before: Option<&str>,
    previous: Option<&Value>,
) -> io::Result<Value> {
    let timeline = &pages.index;
    let end = match before {
        Some(cursor) => timeline.boundary(cursor).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                super::ClientError::INVALID_CURSOR,
            )
        })?,
        None => timeline.boundaries.len(),
    };
    // Keep the left edge stable while streaming, so adding one item does not
    // evict an unrelated row and invalidate every already fetched history page.
    let pinned = previous.and_then(|snapshot| match snapshot["historyCursor"].as_str() {
        Some(cursor) => timeline.boundary(cursor),
        None => Some(0),
    });

    let mut start = pinned
        .filter(|start| *start >= timeline.recent_start(end, 2))
        .unwrap_or_else(|| timeline.recent_start(end, 1));
    let covered = timeline.covered_runs(start..end);
    let spans = &timeline.spans[covered.clone()];
    let raw_start = spans.first().map_or(0, |s| s.raw);
    let raw_end = spans.last().map_or(0, |s| s.raw + 1);
    let selected = pages.runs(raw_start..raw_end)?;
    let catalogs = state.orchestration.catalog.borrow();
    loop {
        let mut window = Window {
            index: timeline,
            selected: &selected,
            raw_start,
            visible_start: covered.start,
            runs: HashMap::new(),
            offset: 0,
            latest: before.is_none(),
            preview: true,
        };
        for span in spans {
            if start >= span.entries.end {
                continue;
            }
            let first = start.saturating_sub(span.entries.start);
            if window.runs.is_empty() {
                window.offset = span.ordinal + first;
            }
            window.runs.insert(
                span.run,
                first..end.min(span.entries.end) - span.entries.start,
            );
        }
        let mut data = projection::project_thread(pages.thread, Some(ws), &catalogs, Some(&window));
        let cursor = timeline.cursor(start);
        let mut result = json!({"snapshotSequence":ws.sequence, "hasMoreHistory":cursor.is_some()});
        if before.is_some() {
            result["nextCursor"] = json!(cursor);
            result["items"] = data["visibleTurnItems"].take();
            for key in ["subagents", "messages", "runs"] {
                result[key] = data[key].take();
            }
        } else {
            result["historyCursor"] = json!(cursor);
            result["latestLocalTurnOrdinal"] = data["turnItems"]
                .as_array()
                .and_then(|items| items.last())
                .map_or(Value::Null, |item| item["ordinal"].clone());
            result["projection"] = data;
        }
        if fits(&result) {
            return Ok(result);
        }
        if end - start <= 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Thread metadata exceeds the page size limit",
            ));
        }
        start += (end - start) / 2;
    }
}

pub(super) fn read(
    state: &ServerState,
    id: &str,
    before: Option<&str>,
    compact_items: bool,
) -> io::Result<Value> {
    let ws = state.orchestration.read(Clone::clone)?;
    let mut result = with_pages(state, &ws, id, |pages| {
        page(state, &ws, pages, before, None)
    })?;
    if compact_items && before.is_none() {
        compact(&mut result);
    }
    Ok(result)
}
