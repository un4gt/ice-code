//! One transaction per durable workspace change. The caller holds the store mutex.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader},
    mem,
    path::Path,
    sync::Arc,
};

use ice::orchestration::{Project, Thread, Workspace};
use rusqlite::{Connection, Transaction, params};
use serde::de::DeserializeOwned;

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

pub(super) struct WorkspaceDb {
    connection: Connection,
    committed: CommittedRows,
}

// A streaming run can change in memory between commits. Compare with the last durable
// state, not the current live workspace. Unchanged threads share their existing Arc.
#[derive(Default)]
struct CommittedRows {
    projects: BTreeMap<String, Project>,
    threads: BTreeMap<String, Arc<Thread>>,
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
            let committed = CommittedRows::default().write(&tx, &legacy)?;
            tx.commit().map_err(io::Error::other)?;
            (committed, legacy)
        } else {
            let workspace = load(&connection)?;
            let committed = CommittedRows {
                projects: workspace.projects.clone(),
                threads: workspace.threads.clone(),
            };
            (committed, workspace)
        };
        Ok((
            Self {
                connection,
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
}

impl CommittedRows {
    fn write(&self, tx: &Transaction<'_>, workspace: &Workspace) -> io::Result<Self> {
        // Keep the frequently changing sequence separate from settings and task data.
        let mut metadata = workspace.clone();
        metadata.sequence = 0;
        let next = Self {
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

    fn write_threads(
        &self,
        tx: &Transaction<'_>,
        threads: &BTreeMap<String, Arc<Thread>>,
    ) -> io::Result<()> {
        for id in self.threads.keys() {
            if !threads.contains_key(id) {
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
        for (id, thread) in threads {
            let previous = self.threads.get(id);
            if previous.is_some_and(|old| Arc::ptr_eq(old, thread)) {
                continue;
            }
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

fn load(db: &Connection) -> io::Result<Workspace> {
    let state = |key: &str| -> io::Result<String> {
        db.query_row("SELECT payload FROM state WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .map_err(io::Error::other)
    };
    let mut workspace: Workspace = serde_json::from_str(&state("metadata")?)?;
    workspace.sequence = serde_json::from_str(&state("sequence")?)?;
    workspace.projects = load_rows(db, "SELECT id, payload FROM projects")?;
    workspace.threads = load_rows(db, "SELECT id, payload FROM threads")?;

    let mut statement = db
        .prepare("SELECT thread_id, ordinal, payload FROM runs ORDER BY thread_id, ordinal")
        .map_err(io::Error::other)?;
    let mut rows = statement.query([]).map_err(io::Error::other)?;
    while let Some(row) = rows.next().map_err(io::Error::other)? {
        let id: String = row.get(0).map_err(io::Error::other)?;
        let ordinal: i64 = row.get(1).map_err(io::Error::other)?;
        let thread = workspace.threads.get_mut(&id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Missing thread {id} for run {ordinal}"),
            )
        })?;
        if thread.runs.len() as i64 != ordinal {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid run order in thread {id}"),
            ));
        }
        let payload: String = row.get(2).map_err(io::Error::other)?;
        Arc::make_mut(thread)
            .runs
            .push(serde_json::from_str(&payload)?);
    }
    Ok(workspace)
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
