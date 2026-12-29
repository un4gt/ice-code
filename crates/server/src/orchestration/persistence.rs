//! One transaction per durable workspace change. The caller holds the store mutex.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader},
    mem,
    path::Path,
    sync::{Arc, Mutex},
};

use super::timeline::Timeline;
use ice::orchestration::{
    HistoryReader, Project, RunUsage, Thread, ThreadIndex, UsageReader, Workspace,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::de::DeserializeOwned;
mod pages;
pub(crate) use pages::Pages;

#[cfg(test)]
mod tests;

const SCHEMA: &str = "
    CREATE TABLE state (
        key TEXT PRIMARY KEY,
        payload TEXT NOT NULL
    );
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        payload TEXT NOT NULL
    );
    CREATE TABLE threads (
        id TEXT PRIMARY KEY,
        payload TEXT NOT NULL
    );
    CREATE TABLE runs (
        thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
        ordinal INTEGER NOT NULL,
        payload TEXT NOT NULL,
        PRIMARY KEY (thread_id, ordinal)
    );
    PRAGMA user_version = 1;
";

// A derived cache. Invalidate it in the same transaction as the original runs,
// including when an older application edits a workspace created by this build.
const USAGE_CACHE: &str = "
    CREATE TABLE IF NOT EXISTS thread_usage (
        thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
        data BLOB NOT NULL
    );
    CREATE TRIGGER IF NOT EXISTS usage_after_run_insert AFTER INSERT ON runs
    BEGIN DELETE FROM thread_usage WHERE thread_id = NEW.thread_id; END;
    CREATE TRIGGER IF NOT EXISTS usage_after_run_update AFTER UPDATE ON runs
    BEGIN DELETE FROM thread_usage WHERE thread_id IN (OLD.thread_id, NEW.thread_id); END;
    CREATE TRIGGER IF NOT EXISTS usage_after_run_delete AFTER DELETE ON runs
    BEGIN DELETE FROM thread_usage WHERE thread_id = OLD.thread_id; END;
";

pub(super) struct WorkspaceDb {
    connection: Connection,
    reader: Readers,
    committed: CommittedRows,
}

// A streaming run can change in memory between commits. Compare with the last durable
// state, not the current live workspace. Unchanged threads share their existing Arc.
#[derive(Default)]
struct CommittedRows {
    projects: BTreeMap<String, Project>,
    threads: ThreadIndex,
}

impl WorkspaceDb {
    pub(super) fn open(directory: &Path) -> io::Result<(Self, Workspace)> {
        let path = directory.join("workspace.sqlite3");
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(&path)?;
        }
        let mut connection = Connection::open(path).map_err(io::Error::other)?;
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(io::Error::other)?;
        if !matches!(version, 0 | 1) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported workspace.sqlite3 schema version {version}"),
            ));
        }
        connection
            .execute_batch(
                "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;",
            )
            .map_err(io::Error::other)?;

        let reader = history_reader(&connection)?;
        let (committed, workspace) = if version == 0 {
            // Import once. The schema version and all rows become visible together,
            // so an interrupted migration can safely retry from the untouched JSON.
            let legacy = match File::open(directory.join("workspace.json")) {
                Ok(file) => serde_json::from_reader(BufReader::new(file))?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Workspace::default(),
                Err(error) => return Err(error),
            };
            let tx = connection.transaction().map_err(io::Error::other)?;
            tx.execute_batch(SCHEMA).map_err(io::Error::other)?;
            tx.execute_batch(pages::SCHEMA).map_err(io::Error::other)?;
            let committed = CommittedRows::default().write(&tx, &legacy)?;
            tx.commit().map_err(io::Error::other)?;
            (committed, legacy)
        } else {
            connection
                .execute_batch(pages::SCHEMA)
                .map_err(io::Error::other)?;
            let workspace = load_directory(&connection, &reader)?;
            let committed = CommittedRows {
                projects: workspace.projects.clone(),
                threads: workspace.threads.clone(),
            };
            (committed, workspace)
        };
        connection
            .execute_batch(USAGE_CACHE)
            .map_err(io::Error::other)?;
        Ok((
            Self {
                connection,
                reader,
                committed,
            },
            workspace,
        ))
    }

    pub(super) fn save(&mut self, workspace: &Workspace) -> io::Result<()> {
        let tx = self.connection.transaction().map_err(io::Error::other)?;
        let committed = self.committed.write(&tx, workspace)?;
        tx.commit().map_err(io::Error::other)?;
        self.committed = committed;
        Ok(())
    }

    pub(super) fn save_live(&mut self, workspace: &mut Workspace) -> io::Result<()> {
        let settled: Vec<_> = workspace
            .threads
            .summaries()
            .filter(|thread| {
                thread.runs.len() > 1
                    && can_defer(thread)
                    && !self
                        .committed
                        .threads
                        .summary(&thread.id)
                        .is_some_and(|old| Arc::ptr_eq(old, thread))
            })
            .cloned()
            .collect();
        self.save(workspace)?;
        // Only committed turns are safe to read back. Live provider edits keep
        // their Arc until the transaction containing their final state succeeds.
        if !settled.is_empty() {
            for thread in settled {
                let mut summary = thread_header(&thread);
                summary.runs.extend(thread.runs.last().cloned());
                self.reader.defer(
                    &mut workspace.threads,
                    summary,
                    thread.runs.len(),
                    Some(thread.timeline_items()),
                );
            }
            self.committed.threads = workspace.threads.clone();
            self.committed.threads.trim(0, None);
        }
        Ok(())
    }
}

impl CommittedRows {
    fn write(&self, tx: &Transaction<'_>, workspace: &Workspace) -> io::Result<Self> {
        // Keep the frequently changing sequence separate from settings and task data.
        let mut metadata = workspace.clone();
        metadata.sequence = 0;
        let mut next = Self {
            projects: mem::take(&mut metadata.projects),
            threads: mem::take(&mut metadata.threads),
        };
        tx.execute(
            "INSERT INTO state (key, payload) VALUES ('sequence', ?1), ('metadata', ?2)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload
             WHERE state.payload <> excluded.payload",
            params![
                workspace.sequence.to_string(),
                serde_json::to_string(&metadata)?
            ],
        )
        .map_err(io::Error::other)?;

        self.write_projects(tx, &workspace.projects)?;
        self.write_threads(tx, &workspace.threads)?;
        next.threads.trim(0, None);
        Ok(next)
    }

    fn write_projects(
        &self,
        tx: &Transaction<'_>,
        projects: &BTreeMap<String, Project>,
    ) -> io::Result<()> {
        for id in self.projects.keys() {
            if !projects.contains_key(id) {
                tx.execute("DELETE FROM projects WHERE id = ?1", [id])
                    .map_err(io::Error::other)?;
            }
        }
        for (id, project) in projects {
            if self.projects.get(id) != Some(project) {
                tx.execute(
                    "INSERT INTO projects (id, payload) VALUES (?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET payload = excluded.payload",
                    params![id, serde_json::to_string(project)?],
                )
                .map_err(io::Error::other)?;
            }
        }

        Ok(())
    }

    fn write_threads(&self, tx: &Transaction<'_>, threads: &ThreadIndex) -> io::Result<()> {
        for id in self.threads.keys() {
            if !threads.contains_key(id) {
                self.threads.retire(id)?;
                tx.execute("DELETE FROM threads WHERE id = ?1", [id])
                    .map_err(io::Error::other)?;
            }
        }
        let mut upsert_run = tx
            .prepare(
                "INSERT INTO runs (thread_id, ordinal, payload) VALUES (?1, ?2, ?3)
                 ON CONFLICT(thread_id, ordinal) DO UPDATE SET payload = excluded.payload
                 WHERE runs.payload <> excluded.payload",
            )
            .map_err(io::Error::other)?;
        for summary in threads.summaries() {
            let id = &summary.id;
            if self
                .threads
                .summary(id)
                .is_some_and(|old| Arc::ptr_eq(old, summary))
            {
                continue;
            }
            // A directory entry is never a writable timeline. Resolve both sides
            // before comparing lengths, including during rollback and deletion.
            let thread = threads
                .try_get(id)?
                .ok_or_else(|| io::Error::other("Missing history"))?;
            let previous = self.threads.try_get(id)?;
            self.threads.retire(id)?;
            tx.execute(
                "INSERT INTO threads (id, payload) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET payload = excluded.payload
                 WHERE threads.payload <> excluded.payload",
                params![id, serde_json::to_string(&thread_header(thread))?],
            )
            .map_err(io::Error::other)?;

            // Forks can inherit the same run IDs. The position within each thread
            // also preserves the order of imported, reordered and truncated history.
            let old_runs = previous.map_or(&[][..], |old| old.runs.as_slice());
            if old_runs.len() > thread.runs.len() {
                tx.execute(
                    "DELETE FROM runs WHERE thread_id = ?1 AND ordinal >= ?2",
                    params![id, thread.runs.len() as i64],
                )
                .map_err(io::Error::other)?;
            }
            for (ordinal, run) in thread.runs.iter().enumerate() {
                if old_runs.get(ordinal) != Some(run) {
                    upsert_run
                        .execute(params![id, ordinal as i64, serde_json::to_string(run)?])
                        .map_err(io::Error::other)?;
                }
            }
            // A finishing provider already has its runs in memory. Other edits
            // must not rebuild the history index or add writes on behalf of a
            // remote reader that may never open this thread.
            if old_runs.last().is_some_and(|run| run.status.is_active())
                && thread.runs.len() > 1
                && can_defer(thread)
            {
                pages::store(tx, thread, &Timeline::new(thread))?;
            }
        }
        Ok(())
    }
}

// Construct this explicitly so changing a title never clones or encodes historical runs.
fn thread_header(thread: &Thread) -> Thread {
    Thread {
        id: thread.id.clone(),
        project_id: thread.project_id.clone(),
        title: thread.title.clone(),
        model: thread.model.clone(),
        native_id: thread.native_id.clone(),
        subagents: thread.subagents.clone(),
        runs: Vec::new(),
        queued: thread.queued.clone(),
        cancelled_queue: thread.cancelled_queue.clone(),
        created_at: thread.created_at.clone(),
        updated_at: thread.updated_at.clone(),
        metadata: thread.metadata.clone(),
        branch: thread.branch.clone(),
        title_revision: thread.title_revision,
        side_chat: thread.side_chat.clone(),
    }
}

#[cfg(test)]
fn load(db: &Connection) -> io::Result<Workspace> {
    load_directory(db, &history_reader(db)?)
}

fn load_directory(db: &Connection, reader: &Readers) -> io::Result<Workspace> {
    let state = |key: &str| -> io::Result<String> {
        db.query_row("SELECT payload FROM state WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .map_err(io::Error::other)
    };
    let mut workspace: Workspace = serde_json::from_str(&state("metadata")?)?;
    workspace.sequence = serde_json::from_str(&state("sequence")?)?;
    workspace.projects = load_rows(db, "SELECT id, payload FROM projects")?;
    let mut threads = load_rows::<Thread>(db, "SELECT id, payload FROM threads")?;
    // This scan is covered by the existing primary-key index. Only the final
    // payload of each thread is read, even for databases created by older builds.
    let mut counts = db
        .prepare(
            "SELECT thread_id, count(*), min(ordinal), max(ordinal) FROM runs GROUP BY thread_id",
        )
        .map_err(io::Error::other)?;
    let mut rows = counts.query([]).map_err(io::Error::other)?;
    let mut last = db
        .prepare(
            "SELECT r.payload, t.items FROM runs r LEFT JOIN thread_timeline_v1 t
                  ON t.thread_id=r.thread_id WHERE r.thread_id=?1 AND r.ordinal=?2",
        )
        .map_err(io::Error::other)?;
    while let Some(row) = rows.next().map_err(io::Error::other)? {
        let id: String = row.get(0).map_err(io::Error::other)?;
        let count = usize::try_from(row.get::<_, i64>(1).map_err(io::Error::other)?)
            .map_err(|_| invalid_history(&id))?;
        let first: i64 = row.get(2).map_err(io::Error::other)?;
        let end: i64 = row.get(3).map_err(io::Error::other)?;
        let mut thread = threads.remove(&id).ok_or_else(|| invalid_history(&id))?;
        if thread.id != id || first != 0 || end != count as i64 - 1 || !thread.runs.is_empty() {
            return Err(invalid_history(&id));
        }
        let (payload, items): (String, Option<i64>) = last
            .query_row(params![id, end], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(io::Error::other)?;
        thread.runs.push(serde_json::from_str(&payload)?);
        if count > 1 && can_defer(&thread) {
            reader.defer(
                &mut workspace.threads,
                thread,
                count,
                items.and_then(|n| usize::try_from(n).ok()),
            );
        } else {
            if count > 1 {
                thread.runs = read_runs(db, &id, count)?.0;
            }
            workspace.threads.insert(id, Arc::new(thread));
        }
    }
    for (id, thread) in threads {
        if thread.id != id {
            return Err(invalid_history(&id));
        }
        workspace.threads.insert(id, Arc::new(thread));
    }
    Ok(workspace)
}

fn can_defer(thread: &Thread) -> bool {
    !thread.runs.last().is_some_and(|run| run.status.is_active())
        && thread.queued.is_empty()
        && thread.metadata.title_regeneration.is_none()
        && thread.subagents.is_empty()
        && !thread.is_side_chat()
        && !thread.is_subagent()
        && thread.metadata.inherited_runs == 0
        && thread.runs.last().is_some_and(|run| {
            run.chat_message_id().is_some() && run.approvals.is_empty() && run.questions.is_empty()
        })
}

fn invalid_history(id: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Invalid history for thread {id}"),
    )
}

struct Readers {
    history: HistoryReader,
    usage: UsageReader,
}

impl Readers {
    fn defer(
        &self,
        threads: &mut ThreadIndex,
        summary: Thread,
        count: usize,
        items: Option<usize>,
    ) {
        let summary = Arc::new(summary);
        threads.defer_with_usage(
            summary.clone(),
            count,
            self.history.clone(),
            Some(self.usage.clone()),
        );
        if let Some(count) = items {
            threads.remember_timeline_items(&summary.id, count);
        }
    }
}

fn history_reader(db: &Connection) -> io::Result<Readers> {
    let path = db
        .path()
        .ok_or_else(|| io::Error::other("Missing workspace database path"))?;
    let reader = Mutex::new(
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(io::Error::other)?,
    );
    let usage_db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(io::Error::other)?;
    // Never wait for the workspace writer while holding a history revision lock.
    usage_db
        .busy_timeout(std::time::Duration::ZERO)
        .map_err(io::Error::other)?;
    let usage_reader = Mutex::new(usage_db);
    let usage: UsageReader = Arc::new(move |id, count| {
        let db = usage_reader
            .lock()
            .map_err(|_| io::Error::other("History database unavailable"))?;
        read_usage(&db, id, count)
    });
    let history: HistoryReader = Arc::new(move |id, count| {
        let db = reader
            .lock()
            .map_err(|_| io::Error::other("History database unavailable"))?;
        read_runs(&db, id, count).inspect_err(|error| {
            tracing::error!(thread_id = id, %error, "could not load thread history");
        })
    });
    Ok(Readers { history, usage })
}

fn read_usage(db: &Connection, id: &str, count: usize) -> io::Result<Vec<RunUsage>> {
    let tx = db.unchecked_transaction().map_err(io::Error::other)?;
    let cached: Option<Vec<u8>> = tx
        .query_row(
            "SELECT data FROM thread_usage WHERE thread_id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(io::Error::other)?;
    if let Some(data) = cached
        && let Ok(runs) = serde_json::from_slice::<Vec<RunUsage>>(&data)
        && runs.len() == count
    {
        return Ok(runs);
    }
    // Old workspaces and edited threads need one projection. A concurrent
    // commit can prevent upgrading this read transaction; the result is still valid.
    let (runs, _) = read_runs::<RunUsage>(&tx, id, count)?;
    let data = serde_json::to_vec(&runs)?;
    if let Err(error) = tx
        .execute(
            "INSERT OR REPLACE INTO thread_usage(thread_id, data) VALUES (?1, ?2)",
            params![id, data],
        )
        .and_then(|_| tx.commit())
    {
        tracing::debug!(%error, "Skipping usage cache write");
    }
    Ok(runs)
}

fn read_runs<T: DeserializeOwned>(
    db: &Connection,
    id: &str,
    count: usize,
) -> io::Result<(Vec<T>, usize)> {
    read_range(db, id, 0..count)
}

fn read_range<T: DeserializeOwned>(
    db: &Connection,
    id: &str,
    range: std::ops::Range<usize>,
) -> io::Result<(Vec<T>, usize)> {
    let count = range.len();
    let mut statement = db
        .prepare("SELECT ordinal, payload FROM runs WHERE thread_id=?1 AND ordinal>=?2 AND ordinal<?3 ORDER BY ordinal")
        .map_err(io::Error::other)?;
    let mut rows = statement
        .query(params![id, range.start as i64, range.end as i64])
        .map_err(io::Error::other)?;
    let mut runs = Vec::with_capacity(count);
    let mut bytes = count.saturating_mul(size_of::<T>());
    while let Some(row) = rows.next().map_err(io::Error::other)? {
        let ordinal: i64 = row.get(0).map_err(io::Error::other)?;
        if ordinal != (range.start + runs.len()) as i64 {
            return Err(invalid_history(id));
        }
        let payload = row
            .get_ref(1)
            .map_err(io::Error::other)?
            .as_bytes()
            .map_err(io::Error::other)?;
        bytes = bytes.saturating_add(payload.len());
        runs.push(serde_json::from_slice(payload)?);
    }
    if runs.len() != count {
        return Err(invalid_history(id));
    }
    Ok((runs, bytes))
}

fn load_rows<T: DeserializeOwned>(db: &Connection, query: &str) -> io::Result<BTreeMap<String, T>> {
    let mut statement = db.prepare(query).map_err(io::Error::other)?;
    let mut rows = statement.query([]).map_err(io::Error::other)?;
    let mut entries = BTreeMap::new();
    while let Some(row) = rows.next().map_err(io::Error::other)? {
        let id = row.get(0).map_err(io::Error::other)?;
        let payload: String = row.get(1).map_err(io::Error::other)?;
        entries.insert(id, serde_json::from_str(&payload)?);
    }
    Ok(entries)
}
