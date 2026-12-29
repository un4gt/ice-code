//! Per-subscription projection cursors. A watch wakeup may cover several commits.
use super::{ServerState, Subscription, ThreadSignature, commands, history, projection};
use crate::orchestration::{AppendTarget, StreamAppend};
use ice::orchestration::Workspace;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
};

enum Next {
    Ready(Option<Value>),
    Reconcile(Box<Workspace>),
}

// Visible rows duplicate the turn item body. The diff only needs their positions.
fn retained(mut snapshot: Value) -> Value {
    if let Some(rows) = snapshot
        .get_mut("projection")
        .and_then(|p| p["visibleTurnItems"].as_array_mut())
    {
        for row in rows {
            if let Some(row) = row.as_object_mut() {
                row.remove("item");
            }
        }
    }
    snapshot
}

pub(super) struct Cursor {
    baseline: Value,
    signature: Option<ThreadSignature>,
    // checked advances over unrelated writes. sent only advances with a wire item.
    checked: u64,
    sent: u64,
    delta: bool,
    text: bool,
    bounded: bool,
    compact: bool,
    revisions: HashMap<String, u64>,
}

fn baseline(
    state: &ServerState,
    subscription: &Subscription,
    ws: &Workspace,
    bounded: bool,
    previous: Option<&Value>,
) -> io::Result<Value> {
    let epoch = state.orchestration.workspace_epoch;
    match subscription {
        Subscription::Shell {
            guide_notifications,
        } => {
            let catalogs = state.orchestration.catalog.borrow();
            let mut event = json!({"kind":"snapshot","epoch":epoch,"snapshot":projection::shell(ws, &catalogs)});
            if *guide_notifications {
                let statuses = ws.pull_request_guides.iter().map(|(key, record)| {
                    let status = json!({
                        "generation": record.generation,
                        "run": record.run.as_ref().map(|r| json!({"_tag": r["_tag"]})),
                        "guide": record.guide.as_ref().map(|g| json!({"generatedAt": g["generatedAt"]})),
                    });
                    (key.clone(), status)
                });
                event["reviewGuideStatuses"] = Value::Object(statuses.collect());
            }
            Ok(event)
        }
        Subscription::Thread(id) => {
            if bounded {
                let mut initial = history::snapshot(state, ws, id, previous)?;
                initial["kind"] = json!("snapshot");
                initial["epoch"] = json!(epoch);
                return Ok(initial);
            }
            let thread = ws
                .threads
                .try_get(id)?
                .filter(|t| !t.is_side_chat() || !t.id.starts_with("side-chat-"))
                .ok_or_else(|| commands::missing("Thread"))?;
            let catalogs = state.orchestration.catalog.borrow();
            Ok(
                json!({"kind":"snapshot","epoch":epoch,"snapshotSequence":ws.sequence,
                "projection":projection::thread_projection(thread,Some(ws),&catalogs)}),
            )
        }
        _ => unreachable!(),
    }
}

impl Cursor {
    pub(super) fn start(
        state: &ServerState,
        subscription: &Subscription,
        payload: &Value,
    ) -> io::Result<(Self, Value)> {
        let ws = state.orchestration.read(Clone::clone)?;
        let delta = payload["acceptDeltaV1"] == true;
        let signature = match subscription {
            Subscription::Thread(id) => ThreadSignature::capture(&ws, id),
            _ => None,
        };
        let bounded = matches!(subscription, Subscription::Thread(_))
            && payload["acceptBoundedSnapshot"] == true;
        let compact = bounded && payload["acceptCompactTurnItems"] == true;
        let mut initial = baseline(state, subscription, &ws, bounded, None)?;
        let cursor = Self {
            baseline: if !delta && signature.is_some() {
                Value::Null
            } else {
                retained(initial.clone())
            },
            signature,
            checked: ws.sequence,
            sent: ws.sequence,
            delta,
            text: delta && payload["acceptTextDeltaV1"] == true,
            bounded,
            compact,
            revisions: HashMap::new(),
        };
        if compact {
            history::compact(&mut initial);
        }
        Ok((cursor, initial))
    }

    pub(super) fn legacy_thread(&self) -> bool {
        !self.delta && self.signature.is_some()
    }

    pub(super) fn advance(
        &mut self,
        state: &ServerState,
        sub: &Subscription,
    ) -> io::Result<Option<Value>> {
        // Pure appends bypass both directory scans and history projection. Copy
        // the workspace only when a structural change needs reconciliation.
        let update = state.orchestration.read_stream(|ws, log| {
            let from = self.checked;
            self.checked = ws.sequence;
            if from == ws.sequence {
                return Next::Ready(None);
            }
            let appends = recent_appends(log, from, ws.sequence);
            if let Subscription::Thread(id) = sub {
                if let Some(mut entries) = appends {
                    // Child replies are also projected into the parent. Unrelated
                    // simultaneous runs must not disable text deltas for each other.
                    let child_changed = ws.delegated_tasks.values().any(|task| {
                        &task.parent_thread == id
                            && entries.iter().any(|e| e.thread_id == task.child_thread)
                    });
                    if !child_changed {
                        entries.retain(|entry| &entry.thread_id == id);
                        if entries.is_empty() {
                            return Next::Ready(None);
                        }
                        if self.text
                            && let Some(changes) = self.append_changes(ws, id, &entries)
                        {
                            if let Some(signature) = &mut self.signature
                                && let Some(thread) = ws.threads.summary(id)
                            {
                                signature.thread = std::sync::Arc::downgrade(thread);
                            }
                            return Next::Ready(self.batch(sub, changes));
                        }
                    }
                }
                let signature = ThreadSignature::capture(ws, id);
                if self
                    .signature
                    .as_ref()
                    .zip(signature.as_ref())
                    .is_some_and(|(a, b)| a.matches(b))
                {
                    return Next::Ready(None);
                }
                self.signature = signature;
            } else if appends.is_some() {
                return Next::Ready(None);
            }
            Next::Reconcile(Box::new(ws.clone()))
        })?;
        let ws = match update {
            Next::Ready(item) => return Ok(item),
            Next::Reconcile(ws) => ws,
        };
        let mut next = baseline(state, sub, &ws, self.bounded, Some(&self.baseline))?;
        let changes = match sub {
            Subscription::Shell { .. }
                if self.baseline["reviewGuideStatuses"] == next["reviewGuideStatuses"] =>
            {
                shell_changes(&self.baseline["snapshot"], &next["snapshot"])
            }
            Subscription::Thread(id)
                if self.delta && self.baseline["historyCursor"] == next["historyCursor"] =>
            {
                thread_changes(&self.baseline["projection"], &next["projection"], id)
            }
            _ => None,
        };
        if let Some(changes) = changes.filter(|changes| !self.bounded || history::fits(changes)) {
            if changes.is_empty() {
                return Ok(None);
            }
            if self.delta {
                for change in &changes {
                    if matches!(
                        change["type"].as_str(),
                        Some("turn-item.updated" | "turn-item.removed")
                    ) {
                        let id = change["payload"]["id"]
                            .as_str()
                            .or_else(|| change["itemId"].as_str());
                        if let Some(id) = id {
                            self.revisions.remove(id);
                        }
                    }
                    if let Some(id) = change["payload"]["id"]
                        .as_str()
                        .filter(|_| change["type"] == "message.updated")
                    {
                        self.revisions.remove(&format!("message:{id}"));
                    }
                }
                self.baseline = retained(next);
                return Ok(self.batch(sub, changes));
            }
        }
        self.sent = ws.sequence;
        self.revisions.clear();
        if self.delta || matches!(sub, Subscription::Shell { .. }) {
            self.baseline = retained(next.clone());
        }
        if self.compact {
            history::compact(&mut next);
        }
        Ok(Some(next))
    }

    fn batch(&mut self, sub: &Subscription, changes: Vec<Value>) -> Option<Value> {
        if changes.is_empty() {
            return None;
        }
        let mut item = json!({"kind":"delta", "epoch":self.baseline["epoch"],
            "prevSequence":self.sent,"sequence":self.checked});
        item["changes"] = Value::Array(changes);
        if let Subscription::Thread(id) = sub {
            item["threadId"] = json!(id);
        }
        self.sent = self.checked;
        Some(item)
    }

    fn append_changes(
        &mut self,
        ws: &Workspace,
        id: &str,
        entries: &[&StreamAppend],
    ) -> Option<Vec<Value>> {
        let thread = ws.threads.summary(id)?;
        let run = thread.runs.last()?;
        let p = &mut self.baseline["projection"];
        let mut seen = HashSet::new();
        let mut changes = Vec::new();
        for edit in entries {
            if edit.run_id != run.id {
                return None;
            }
            if !seen.insert(&edit.target) {
                continue;
            }
            let (item_id, body, updated, message) = match &edit.target {
                AppendTarget::Message(key) => {
                    let reply = run.replies.iter().rev().find(|r| &r.id == key)?;
                    (
                        format!("message:{key}"),
                        &reply.text,
                        &reply.updated_at,
                        Some(key),
                    )
                }
                AppendTarget::Activity(key) => {
                    let activity = run.activities.iter().rev().find(|a| &a.id == key)?;
                    (
                        format!("{}:{key}", run.id),
                        activity.detail.as_ref()?,
                        &thread.updated_at,
                        None,
                    )
                }
            };
            let item = p["turnItems"]
                .as_array()?
                .iter()
                .rev()
                .find(|i| i["id"] == item_id)?;
            let field = match item["type"].as_str()? {
                "assistant_message" | "reasoning" => "text",
                "dynamic_tool" | "command_execution" => "output",
                "file_change" => "iceDetail",
                _ => return None,
            };
            let len = item[field].as_str().unwrap_or("").len();
            if self.bounded {
                let limit = if message.is_some() {
                    history::MESSAGE_LIMIT
                } else {
                    history::DETAIL_LIMIT
                };
                // Pure appends cannot change an already clipped prefix. Reconcile
                // once when crossing the limit, and again on completion or edit.
                if body.len() > limit {
                    if item["iceTruncated"] == true && len >= limit {
                        continue;
                    }
                    return None;
                }
            }
            let suffix = body.get(len..)?;
            if suffix.is_empty() {
                continue;
            }
            let revision = self.revisions.get(&item_id).copied().unwrap_or(0);
            let mut change = json!({"threadId":id, "runId":run.id,"itemId":item_id,
                "baseRevision":revision,"revision":revision + 1,"textDelta":suffix,
                "updatedAt":updated,"streaming":item["status"] == "running"});
            if let Some(key) = message {
                change["type"] = json!("message.text-appended");
                change["messageId"] = json!(key);
            } else {
                change["type"] = json!("turn-item.text-appended");
                change["field"] = json!(field);
                change["status"] = item["status"].clone();
            }
            changes.push(change);
        }
        if self.bounded && !history::fits(&changes) {
            return None;
        }
        for change in &changes {
            let item = change["itemId"].as_str()?;
            self.revisions
                .insert(item.to_owned(), change["revision"].as_u64()?);
            if let Some(message) = change["messageId"].as_str() {
                append_body(
                    p["messages"]
                        .as_array_mut()?
                        .iter_mut()
                        .rev()
                        .find(|m| m["id"] == message)?,
                    change,
                )?;
            }
            append_body(
                p["turnItems"]
                    .as_array_mut()?
                    .iter_mut()
                    .rev()
                    .find(|t| t["id"] == item)?,
                change,
            )?;
        }
        Some(changes)
    }
}

fn append_body(entity: &mut Value, change: &Value) -> Option<()> {
    let suffix = change["textDelta"].as_str()?;
    let field = change["field"].as_str().unwrap_or("text");
    if !entity[field].is_string() {
        entity[field] = json!("");
    }
    if let Value::String(body) = &mut entity[field] {
        body.push_str(suffix);
    }
    entity["updatedAt"] = change["updatedAt"].clone();
    Some(())
}

fn recent_appends(log: &VecDeque<StreamAppend>, from: u64, to: u64) -> Option<Vec<&StreamAppend>> {
    let count = usize::try_from(to.checked_sub(from)?).ok()?;
    let entries = log.range(log.len().checked_sub(count)?..);
    entries
        .zip(from + 1..=to)
        .map(|(entry, seq)| (entry.sequence == seq).then_some(entry))
        .collect()
}

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn by_id(collection: &Value) -> Option<HashMap<&str, &Value>> {
    rows(collection)
        .map(|row| Some((row["id"].as_str()?, row)))
        .collect()
}

fn same_summary(old: &Value, new: &Value) -> bool {
    if old == new {
        return true;
    }
    if new["activeRunId"].is_null() {
        return false;
    }
    let mut previous = old.clone();
    for key in ["itemCount", "visibleItemCount"] {
        if (previous[key] == 0) != (new[key] == 0) {
            return false;
        }
        previous[key] = new[key].clone();
    }
    for key in ["updatedAt", "latestVisibleMessage"] {
        previous[key] = new[key].clone();
    }
    previous == *new
}

fn shell_changes(old: &Value, new: &Value) -> Option<Vec<Value>> {
    let mut changes = Vec::new();
    let projects = by_id(&old["projects"])?;
    for project in rows(&new["projects"]) {
        if projects.get(project["id"].as_str()?).copied() != Some(project) {
            changes.push(json!({"kind":"project.updated","project":project}));
        }
    }
    let mut threads = by_id(&old["threads"])?;
    threads.extend(by_id(&old["archivedThreads"])?);
    for (key, location) in [("threads", "active"), ("archivedThreads", "archive")] {
        for thread in rows(&new[key]) {
            let id = thread["id"].as_str()?;
            if threads
                .remove(id)
                .is_none_or(|prior| !same_summary(prior, thread))
            {
                changes.push(json!({"kind":"thread.updated","thread":thread,"location":location}));
            }
        }
    }
    for (id, thread) in threads {
        let location = if thread["archivedAt"].is_null() {
            "active"
        } else {
            "archive"
        };
        changes.push(json!({"kind":"thread.removed","threadId":id,"location":location}));
    }
    let current = by_id(&new["projects"])?;
    for id in projects.keys().filter(|id| !current.contains_key(**id)) {
        changes.push(json!({"kind":"project.removed","projectId":id}));
    }
    Some(changes)
}

// On structural mutations, diff by stable projected IDs. A shape not representable
// in V1 (e.g. an attempt reset or reordered history) needs a new baseline.
fn thread_changes(old: &Value, new: &Value, thread_id: &str) -> Option<Vec<Value>> {
    let mut changes = Vec::new();
    for key in [
        "attempts",
        "nodes",
        "providerTurns",
        "iceInheritedRunCount",
        "contextTransfers",
        "checkpoints",
        "checkpointScopes",
        "plans",
        "contextHandoffs",
    ] {
        if old[key] != new[key] {
            return None;
        }
    }
    if old["thread"] != new["thread"] {
        changes.push(json!({"type":"thread.metadata-updated","payload":new["thread"]}));
    }
    if old["iceSubagents"] != new["iceSubagents"] {
        changes.push(json!({"type":"ice-subagents.updated","payload":new["iceSubagents"]}));
    }
    let positions = |projection: &Value| -> Option<HashMap<String, Value>> {
        rows(&projection["visibleTurnItems"])
            .map(|row| {
                Some((
                    row["sourceItemId"].as_str()?.to_owned(),
                    row["position"].clone(),
                ))
            })
            .collect()
    };
    let before = positions(old)?;
    let after = positions(new)?;
    for (key, kind, remove) in [
        ("runs", "run", Some("runId")),
        ("messages", "message", Some("messageId")),
        ("runtimeRequests", "runtime-request", Some("requestId")),
        ("subagents", "subagent", None),
        ("providerThreads", "provider-thread", None),
        ("providerSessions", "provider-session", None),
        ("turnItems", "turn-item", Some("itemId")),
    ] {
        let previous = by_id(&old[key])?;
        let current = by_id(&new[key])?;
        let mut retained = rows(&old[key])
            .filter_map(|row| row["id"].as_str())
            .filter(|id| current.contains_key(*id))
            .peekable();
        for row in rows(&new[key]) {
            let id = row["id"].as_str()?;
            let prior = previous.get(id);
            if prior.is_none() && key != "turnItems" && retained.peek().is_some() {
                // Inserting before a retained entity requires an ordering operation.
                return None;
            }
            if prior.is_some() && retained.next() != Some(id) {
                return None;
            }
            if prior.copied() == Some(row)
                && (key != "turnItems" || before.get(id) == after.get(id))
            {
                continue;
            }
            let name = if key == "runs" && prior.is_none() {
                "run.created".to_owned()
            } else {
                format!("{kind}.updated")
            };
            let mut event = json!({"type":name,"payload":row});
            if key == "turnItems" {
                event["visible"] = json!(after.contains_key(id));
                event["position"] = after.get(id).unwrap_or(&row["ordinal"]).clone();
                event["sourceThreadId"] = json!(thread_id);
            }
            changes.push(event);
        }
        for id in previous.keys().filter(|id| !current.contains_key(**id)) {
            let mut event = json!({"type":format!("{kind}.removed")});
            event[remove?] = json!(id);
            if key == "turnItems" {
                event["sourceThreadId"] = json!(thread_id);
            }
            changes.push(event);
        }
    }
    Some(changes)
}
