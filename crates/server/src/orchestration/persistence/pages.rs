use super::{
    Connection, OptionalExtension, Thread, Timeline, invalid_history, io, params, read_range,
};
use crate::orchestration::{Orchestration, Run, timeline};
use std::{borrow::Cow, ops::Range};

/// The table is disposable. An older binary can still write the workspace:
/// invalidation follows the source rows inside the same SQLite transaction.
pub(super) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS thread_timeline_v1 (
        thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
        items INTEGER NOT NULL,
        data BLOB NOT NULL
    );
    CREATE TRIGGER IF NOT EXISTS timeline_after_insert AFTER INSERT ON runs
    BEGIN DELETE FROM thread_timeline_v1 WHERE thread_id=NEW.thread_id; END;
    CREATE TRIGGER IF NOT EXISTS timeline_after_update AFTER UPDATE ON runs
    BEGIN DELETE FROM thread_timeline_v1 WHERE thread_id IN (OLD.thread_id,NEW.thread_id); END;
    CREATE TRIGGER IF NOT EXISTS timeline_after_delete AFTER DELETE ON runs
    BEGIN DELETE FROM thread_timeline_v1 WHERE thread_id=OLD.thread_id; END;
";

// Run changes invalidate the index via SQLite triggers. Only a change in
// session or editing eligibility affects the derived context and rollback
// fields. Renames, visits and pin changes leave all positions intact.
fn scope(thread: &Thread) -> (&ice::orchestration::ModelSelection, Option<&str>, bool) {
    (
        &thread.model,
        thread.native_id.as_deref(),
        thread.can_edit_history(),
    )
}

pub(super) fn store(db: &Connection, thread: &Thread, index: &Timeline) -> io::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO thread_timeline_v1(thread_id,items,data) VALUES(?1,?2,?3)",
        params![
            thread.id,
            index.items as i64,
            serde_json::to_vec(&(scope(thread), index))?
        ],
    )
    .map_err(io::Error::other)?;
    Ok(())
}

/// Used inside ThreadIndex::read_revision. A concurrent writer cannot retire
/// this revision until the selected runs have been read.
pub(crate) struct Pages<'a> {
    pub thread: &'a Thread,
    pub index: Timeline,
    db: Option<Connection>,
}

impl<'a> Pages<'a> {
    pub fn open(
        service: &Orchestration,
        thread: &'a Thread,
        deferred: Option<usize>,
    ) -> io::Result<Self> {
        let Some(count) = deferred else {
            return Ok(Self {
                thread,
                index: Timeline::new(thread),
                db: None,
            });
        };
        let db = Connection::open_with_flags(
            service.userdata().join("workspace.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map_err(io::Error::other)?;
        // A cache miss may coincide with an unrelated workspace write. Never
        // wait for a writer that could be waiting for our revision lock.
        db.busy_timeout(std::time::Duration::ZERO)
            .map_err(io::Error::other)?;
        let index = load_index(&db, thread, count)?;
        Ok(Self {
            thread,
            index,
            db: Some(db),
        })
    }

    pub fn runs(&self, range: Range<usize>) -> io::Result<Cow<'_, [Run]>> {
        let Some(db) = &self.db else {
            return Ok(Cow::Borrowed(&self.thread.runs[range]));
        };
        let (runs, bytes) = read_range(db, &self.thread.id, range)?;
        tracing::debug!(runs = runs.len(), bytes, "read thread page");
        Ok(Cow::Owned(runs))
    }
}

fn load_index(db: &Connection, thread: &Thread, count: usize) -> io::Result<Timeline> {
    let id = &thread.id;
    let cached: Option<Vec<u8>> = db
        .query_row(
            "SELECT data FROM thread_timeline_v1 WHERE thread_id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(io::Error::other)?;
    type CacheEntry = (
        (ice::orchestration::ModelSelection, Option<String>, bool),
        Timeline,
    );
    if let Some(bytes) = cached
        && let Ok(((model, native, editable), index)) = serde_json::from_slice::<CacheEntry>(&bytes)
        && (&model, native.as_deref(), editable) == scope(thread)
    {
        return Ok(index);
    }

    // Older workspaces lack absolute item positions. Backfill just this
    // conversation, releasing each run before decoding the next.
    let mut builder = timeline::Builder::new(thread);
    {
        let mut statement = db
            .prepare("SELECT ordinal, payload FROM runs WHERE thread_id=?1 ORDER BY ordinal")
            .map_err(io::Error::other)?;
        let mut rows = statement.query([id]).map_err(io::Error::other)?;
        for raw in 0..count {
            let row = rows
                .next()
                .map_err(io::Error::other)?
                .ok_or_else(|| invalid_history(id))?;
            if row.get::<_, i64>(0).map_err(io::Error::other)? != raw as i64 {
                return Err(invalid_history(id));
            }
            let payload = row
                .get_ref(1)
                .map_err(io::Error::other)?
                .as_bytes()
                .map_err(io::Error::other)?;
            builder.push(raw, &serde_json::from_slice(payload)?);
        }
    }
    if let Err(error) = store(db, thread, &builder.timeline) {
        tracing::debug!(%error, "Skipping timeline index cache write");
    }
    Ok(builder.timeline)
}
