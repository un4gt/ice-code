//! A subscription owns its baseline. Errors terminate that stream so the
//! existing reconnect path starts from an authoritative snapshot.
use ice::orchestration::Thread;
use serde_json::{Value, json};
use std::{collections::HashMap, io};

#[derive(Default)]
pub(super) struct Model {
    pub data: Value,
    epoch: Option<String>,
    sequence: u64,
    revisions: HashMap<String, u64>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Remote stream needs a new snapshot",
    )
}

fn rows<'a>(data: &'a mut Value, key: &str) -> io::Result<&'a mut Vec<Value>> {
    data.get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid)
}

fn update(data: &mut Value, key: &str, value: &Value) -> io::Result<()> {
    let id = value["id"].as_str().ok_or_else(invalid)?;
    let entries = rows(data, key)?;
    if let Some(row) = entries.iter_mut().rev().find(|row| row["id"] == id) {
        *row = value.clone();
    } else {
        entries.push(value.clone());
    }
    Ok(())
}

fn remove(data: &mut Value, key: &str, id: &Value) -> io::Result<()> {
    let id = id.as_str().ok_or_else(invalid)?;
    rows(data, key)?.retain(|row| row["id"] != id);
    Ok(())
}

impl Model {
    pub fn apply(&mut self, event: &Value, thread: Option<&str>) -> io::Result<bool> {
        if event["kind"] == "synchronized" {
            return Ok(false);
        }
        if event["kind"] == "snapshot" {
            let data = if thread.is_some() {
                &event["projection"]
            } else {
                &event["snapshot"]
            };
            if let Some(id) = thread
                && data["thread"]["id"] != id
            {
                return Err(invalid());
            }
            self.sequence = event["snapshotSequence"]
                .as_u64()
                .or_else(|| data["snapshotSequence"].as_u64())
                .unwrap_or(0);
            self.epoch = event["epoch"].as_str().map(str::to_owned);
            self.revisions.clear();
            self.data = data.clone();
            // The native timeline is built from turnItems in ordinal order.
            if thread.is_some()
                && let Some(obj) = self.data.as_object_mut()
            {
                obj.remove("visibleTurnItems");
            }
            return Ok(true);
        }
        if event["kind"] != "delta"
            || self.epoch.is_none()
            || event["epoch"].as_str() != self.epoch.as_deref()
            || event["threadId"].as_str() != thread
        {
            return Err(invalid());
        }
        let next = event["sequence"].as_u64().ok_or_else(invalid)?;
        if next <= self.sequence {
            return Ok(false);
        }
        if event["prevSequence"].as_u64() != Some(self.sequence) {
            return Err(invalid());
        }
        let changes = event["changes"].as_array().ok_or_else(invalid)?;
        let mut reorder = false;
        for change in changes {
            if thread.is_some() {
                self.detail(change)?;
                reorder |= change["type"] == "turn-item.updated";
            } else {
                self.shell(change)?;
            }
        }
        if reorder {
            rows(&mut self.data, "turnItems")?.sort_by_key(|i| i["ordinal"].as_u64());
        }
        self.sequence = next;
        if thread.is_none() {
            self.data["snapshotSequence"] = json!(next);
        }
        Ok(true)
    }

    fn shell(&mut self, c: &Value) -> io::Result<()> {
        match c["kind"].as_str() {
            Some("project.updated") => update(&mut self.data, "projects", &c["project"]),
            Some("project.removed") => remove(&mut self.data, "projects", &c["projectId"]),
            Some("thread.updated") => {
                let (target, other) = match c["location"].as_str() {
                    Some("archive") => ("archivedThreads", "threads"),
                    Some("active") => ("threads", "archivedThreads"),
                    _ => return Err(invalid()),
                };
                remove(&mut self.data, other, &c["thread"]["id"])?;
                update(&mut self.data, target, &c["thread"])
            }
            Some("thread.removed") => {
                remove(&mut self.data, "threads", &c["threadId"])?;
                remove(&mut self.data, "archivedThreads", &c["threadId"])
            }
            _ => Err(invalid()),
        }
    }

    fn detail(&mut self, c: &Value) -> io::Result<()> {
        let payload = &c["payload"];
        let data = &mut self.data;
        match c["type"].as_str() {
            Some("thread.metadata-updated") if payload["id"] == data["thread"]["id"] => {
                data["thread"] = payload.clone()
            }
            Some("run.created" | "run.updated") => update(data, "runs", payload)?,
            Some("run.removed") => remove(data, "runs", &c["runId"])?,
            Some("message.updated") => {
                self.revisions.remove(&format!(
                    "message:{}",
                    payload["id"].as_str().ok_or_else(invalid)?
                ));
                update(data, "messages", payload)?;
            }
            Some("message.removed") => remove(data, "messages", &c["messageId"])?,
            Some("runtime-request.updated") => update(data, "runtimeRequests", payload)?,
            Some("runtime-request.removed") => remove(data, "runtimeRequests", &c["requestId"])?,
            Some("subagent.updated") => update(data, "subagents", payload)?,
            Some("provider-thread.updated") => update(data, "providerThreads", payload)?,
            Some("provider-session.updated") => update(data, "providerSessions", payload)?,
            Some("ice-subagents.updated") => data["iceSubagents"] = payload.clone(),
            Some("turn-item.updated") => {
                self.revisions
                    .remove(payload["id"].as_str().ok_or_else(invalid)?);
                update(data, "turnItems", payload)?;
            }
            Some("turn-item.removed") => {
                self.revisions
                    .remove(c["itemId"].as_str().ok_or_else(invalid)?);
                remove(data, "turnItems", &c["itemId"])?;
            }
            Some("message.text-appended" | "turn-item.text-appended") => {
                let id = c["itemId"].as_str().ok_or_else(invalid)?;
                let revision = self.revisions.entry(id.to_owned()).or_default();
                if c["threadId"] != data["thread"]["id"]
                    || c["baseRevision"] != *revision
                    || c["revision"] != *revision + 1
                {
                    return Err(invalid());
                }
                let body = c["textDelta"].as_str().ok_or_else(invalid)?;
                let field = match c["field"].as_str() {
                    None if c["type"] == "message.text-appended" => {
                        append(data, "messages", &c["messageId"], "text", body, c)?;
                        "text"
                    }
                    Some(key @ ("text" | "output" | "iceDetail")) => key,
                    _ => return Err(invalid()),
                };
                append(data, "turnItems", &c["itemId"], field, body, c)?;
                data["thread"]["updatedAt"] = c["updatedAt"].clone();
                *revision += 1;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

fn append(
    data: &mut Value,
    key: &str,
    id: &Value,
    field: &str,
    body: &str,
    c: &Value,
) -> io::Result<()> {
    let row = rows(data, key)?
        .iter_mut()
        .rev()
        .find(|row| row["id"] == *id && row["runId"] == c["runId"])
        .ok_or_else(invalid)?;
    if row[field].is_null() {
        row[field] = json!("");
    }
    let Value::String(text) = &mut row[field] else {
        return Err(invalid());
    };
    text.push_str(body);
    row["updatedAt"] = c["updatedAt"].clone();
    if row.get("streaming").is_some() {
        row["streaming"] = c["streaming"].clone();
    }
    if c.get("status").is_some() {
        row["status"] = c["status"].clone();
    }
    Ok(())
}

// Avoid rejoining all historical messages and runs for every text fragment.
pub(super) fn append_live(thread: &mut Thread, event: &Value) -> bool {
    if event["kind"] != "delta" {
        return false;
    }
    let Some(run) = thread.runs.last_mut() else {
        return false;
    };
    for change in event["changes"].as_array().into_iter().flatten() {
        if change["runId"] != run.id.to_string() {
            return false;
        }
        let Some(body) = change["textDelta"].as_str() else {
            return false;
        };
        let Some(time) = change["updatedAt"].as_str() else {
            return false;
        };
        match change["type"].as_str() {
            Some("message.text-appended") => {
                let Some(message) = run
                    .replies
                    .iter_mut()
                    .rev()
                    .find(|m| change["messageId"] == m.id.to_string())
                else {
                    return false;
                };
                message.text.push_str(body);
                message.updated_at = time.into();
            }
            Some("turn-item.text-appended") => {
                let Some(activity) = run
                    .activities
                    .iter_mut()
                    .rev()
                    .find(|a| change["itemId"] == a.id)
                else {
                    return false;
                };
                activity.detail.get_or_insert_default().push_str(body);
            }
            _ => return false,
        }
        thread.updated_at = time.into();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_moves_archived_rows_and_rejects_foreign_cursors() -> io::Result<()> {
        let mut shell = Model::default();
        shell.apply(
            &json!({"kind":"snapshot","epoch":"host","snapshot":{
                "snapshotSequence":4,"projects":[],"threads":[{"id":"t"}],"archivedThreads":[]
            }}),
            None,
        )?;
        let batch = json!({"kind":"delta","epoch":"host","prevSequence":4,"sequence":8,"changes":[
            {"kind":"project.updated","project":{"id":"p"}},
            {"kind":"thread.updated","location":"archive","thread":{"id":"t"}}
        ]});
        assert!(shell.apply(&batch, None)?);
        assert_eq!(shell.data["projects"][0]["id"], "p");
        assert_eq!(shell.data["threads"], json!([]));
        assert_eq!(shell.data["archivedThreads"][0]["id"], "t");
        assert!(!shell.apply(&batch, None)?);
        let mut bad = batch;
        bad["sequence"] = json!(9);
        assert!(shell.apply(&bad, None).is_err());
        bad["prevSequence"] = json!(8);
        bad["epoch"] = json!("restarted");
        assert!(shell.apply(&bad, None).is_err());
        Ok(())
    }

    #[test]
    fn append_once_then_reset_revisions_on_snapshot() -> io::Result<()> {
        let mut detail = Model::default();
        let snapshot = json!({"kind":"snapshot","epoch":"host","snapshotSequence":10,"projection":{
            "thread":{"id":"t"},"messages":[{"id":"m","runId":"r","text":"a"}],
            "turnItems":[{"id":"message:m","runId":"r","text":"a"},{"id":"r:act","runId":"r"}]
        }});
        let batch = json!({"kind":"delta","epoch":"host","threadId":"t","prevSequence":10,"sequence":14,"changes":[
            {"type":"message.text-appended","threadId":"t","runId":"r","messageId":"m","itemId":"message:m",
                "baseRevision":0,"revision":1,"textDelta":"你好","streaming":true,"updatedAt":"now"},
            {"type":"turn-item.text-appended","threadId":"t","runId":"r","itemId":"r:act","field":"output",
                "baseRevision":0,"revision":1,"textDelta":"out","status":"running","updatedAt":"now"}
        ]});
        for _ in 0..2 {
            detail.apply(&snapshot, Some("t"))?;
            assert!(detail.apply(&batch, Some("t"))?);
            assert!(!detail.apply(&batch, Some("t"))?);
            assert_eq!(detail.data["messages"][0]["text"], "a你好");
            assert_eq!(detail.data["turnItems"][0]["text"], "a你好");
            assert_eq!(detail.data["turnItems"][1]["output"], "out");
        }
        let mut bad = batch;
        bad["prevSequence"] = json!(14);
        bad["sequence"] = json!(15);
        assert!(detail.apply(&bad, Some("t")).is_err());
        Ok(())
    }
}
