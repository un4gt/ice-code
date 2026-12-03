use super::*;
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;
use t3coder_core::orchestration::Schedule;

pub(super) fn sync(db: &Connection, items: &[Value]) -> Result<Vec<Value>> {
    let mut hooks = Vec::new();
    let mut active = BTreeSet::new();
    for item in items {
        let name = field(item, "name")?;
        let workflow = field(item, "workflow")?;
        let kind = field(item, "kind")?;
        active.insert((workflow.to_owned(), name.to_owned(), kind.to_owned()));
        if kind == "webhook" {
            db.execute(
                "INSERT OR IGNORE INTO hooks VALUES(?1,?2,?3)",
                params![workflow, name, Uuid::new_v4().to_string()],
            )
            .map_err(io::Error::other)?;
            let token: String = db
                .query_row(
                    "SELECT token FROM hooks WHERE workflow=?1 AND name=?2",
                    [workflow, name],
                    |r| r.get(0),
                )
                .map_err(io::Error::other)?;
            hooks.push(json!({"workflow":workflow,"name":name,"path":format!("/api/workflow-hooks/{token}")}));
        } else if kind == "schedule" {
            let schedule: Schedule = serde_json::from_value(item["schedule"].clone())?;
            let next = crate::orchestration::next_scheduled_run(&schedule, Utc::now(), false)?;
            let version = item["version"]
                .as_i64()
                .filter(|v| *v > 0)
                .ok_or_else(|| invalid("Expected a positive workflow version"))?;
            db.execute(
                "INSERT INTO workflow_timers VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(workflow,name) DO UPDATE SET version=excluded.version",
                params![workflow, name, version, item["schedule"].to_string(), next],
            )
            .map_err(io::Error::other)?;
        }
    }
    for (table, kind) in [("hooks", "webhook"), ("workflow_timers", "schedule")] {
        let sql = format!("SELECT workflow,name FROM {table}");
        let mut stmt = db.prepare(&sql).map_err(io::Error::other)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(io::Error::other)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(io::Error::other)?;
        for (workflow, name) in rows {
            if !active.contains(&(workflow.clone(), name.clone(), kind.into())) {
                db.execute(
                    &format!("DELETE FROM {table} WHERE workflow=?1 AND name=?2"),
                    [workflow, name],
                )
                .map_err(io::Error::other)?;
            }
        }
    }
    Ok(hooks)
}

pub(super) fn fire(db: &Connection) -> Result<()> {
    let now = Utc::now();
    let mut stmt=db.prepare("SELECT workflow,name,version,schedule,next FROM workflow_timers WHERE julianday(next)<=julianday('now') ORDER BY next").map_err(io::Error::other)?;
    let due = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(io::Error::other)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(io::Error::other)?;
    for (workflow, name, version, encoded, date) in due {
        let schedule: Schedule = serde_json::from_str(&encoded)?;
        let at = DateTime::parse_from_rfc3339(&date).map_err(io::Error::other)?;
        if !matches!(schedule, Schedule::FixedTime { .. })
            || now.signed_duration_since(at).num_minutes() < 10
        {
            let key = format!("schedule/{name}/{date}");
            let version = u64::try_from(version).map_err(io::Error::other)?;
            actions::start(db, &workflow, &key, version, json!({"scheduledAt":date}))?;
        }
        let next = crate::orchestration::next_scheduled_run(&schedule, now, true)?;
        db.execute(
            "UPDATE workflow_timers SET next=?1 WHERE workflow=?2 AND name=?3",
            params![next, workflow, name],
        )
        .map_err(io::Error::other)?;
    }
    Ok(())
}
