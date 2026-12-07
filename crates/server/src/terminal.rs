//! PTYs and bounded output history shared by the local and Web entry points.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

use ice::{
    orchestration::timestamp,
    terminal::{Event, EventKind, Key, MAX_HISTORY_BYTES, MAX_WRITE_BYTES, Size, Snapshot, Status},
};
use tokio::sync::{broadcast, watch};

mod history;
mod process;

pub(super) use history::retained as bounded_history;

const MAX_SESSIONS: usize = 64;
const REMEMBERED_CLOSES: usize = 512;
const HISTORY_TRIM_MARGIN: usize = 64 * 1024;

#[derive(Default)]
pub(super) struct Launch {
    pub cwd: Option<PathBuf>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub env: BTreeMap<String, String>,
    pub stop_on_settle: bool,
}

#[derive(Clone, Copy)]
pub(super) enum OpenMode {
    Open,
    Attach { resume: bool, restart: bool },
    Observe,
}

pub(super) struct Manager {
    registry: Mutex<Registry>,
    notifications: Arc<Notifications>,
}

#[derive(Default)]
struct Registry {
    sessions: HashMap<Key, Session>,
    closed: VecDeque<Key>,
    shutdown: bool,
}

struct Session {
    shared: Arc<Shared>,
    process: Option<process::Process>,
    env: BTreeMap<String, String>,
    stop_on_settle: bool,
}

struct Notifications {
    events: broadcast::Sender<Arc<Event>>,
    metadata: watch::Sender<()>,
    sequence: AtomicU64,
    viewer: AtomicU64,
}

pub(super) struct Shared {
    notifications: Arc<Notifications>,
    data: Mutex<Data>,
}

struct Data {
    summary: Snapshot,
    history: String,
    viewers: Vec<u64>,
}

pub(super) struct Opened {
    pub snapshot: Snapshot,
    pub lease: Option<Lease>,
}

pub(super) struct Lease {
    shared: Arc<Shared>,
    id: u64,
}

impl Lease {
    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn is_active(&self) -> bool {
        self.shared.data().viewers.contains(&self.id)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.shared.data().viewers.retain(|id| *id != self.id);
    }
}

/// A local viewport receives the snapshot followed by ordered updates.
pub struct Attachment {
    pub snapshot: Snapshot,
    lease: Lease,
    events: broadcast::Receiver<Arc<Event>>,
    sequence: u64,
}

impl Attachment {
    pub(super) fn new(opened: Opened, events: broadcast::Receiver<Arc<Event>>) -> Self {
        Self {
            sequence: opened.snapshot.sequence,
            snapshot: opened.snapshot,
            lease: opened.lease.expect("attachment owns a viewport lease"),
            events,
        }
    }

    pub fn viewer(&self) -> u64 {
        self.lease.id()
    }

    pub async fn next(&mut self) -> Option<Arc<Event>> {
        loop {
            let event = match self.events.recv().await {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Closed) => return None,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let data = self.lease.shared.data();
                    let kind = if data.viewers.contains(&self.lease.id) {
                        EventKind::Restarted(Arc::new(data.snapshot(MAX_HISTORY_BYTES)))
                    } else {
                        EventKind::Closed
                    };
                    Arc::new(Event {
                        key: data.summary.key.clone(),
                        sequence: data.summary.sequence,
                        kind,
                    })
                }
            };
            if event.key == self.snapshot.key && event.sequence > self.sequence {
                self.sequence = event.sequence;
                return Some(event);
            }
        }
    }
}

impl Manager {
    pub(super) fn new() -> Self {
        Self {
            registry: Mutex::new(Registry::default()),
            notifications: Arc::new(Notifications {
                events: broadcast::channel(256).0,
                metadata: watch::channel(()).0,
                sequence: AtomicU64::new(1),
                viewer: AtomicU64::new(1),
            }),
        }
    }

    pub(super) fn events(&self) -> broadcast::Receiver<Arc<Event>> {
        self.notifications.events.subscribe()
    }

    pub(super) fn metadata(&self) -> watch::Receiver<()> {
        self.notifications.metadata.subscribe()
    }

    pub(super) fn summaries(&self) -> io::Result<Vec<Snapshot>> {
        let registry = self.registry()?;
        Ok(registry
            .sessions
            .values()
            .map(|session| session.shared.snapshot(0))
            .collect())
    }

    pub(super) fn snapshot(&self, key: &Key, limit: usize) -> io::Result<Snapshot> {
        self.with_session(key, |session| Ok(session.shared.snapshot(limit)))
    }

    pub(super) fn open(
        &self,
        key: Key,
        launch: Launch,
        mode: OpenMode,
        limit: usize,
        resolve_directory: impl FnOnce(Option<&Path>) -> io::Result<PathBuf>,
    ) -> io::Result<Option<Opened>> {
        key.validate()?;
        let mut registry = self.registry()?;
        if registry.shutdown {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Terminal service is shutting down",
            ));
        }
        if matches!(mode, OpenMode::Attach { resume: true, .. }) && registry.closed.contains(&key) {
            return Ok(None);
        }
        let existing = registry.sessions.get(&key);
        if matches!(mode, OpenMode::Observe) {
            return existing
                .map(|session| {
                    Some(Opened {
                        snapshot: session.shared.snapshot(limit),
                        lease: None,
                    })
                })
                .ok_or_else(unknown_terminal);
        }
        let previous = existing.map(|session| session.shared.snapshot(0));
        let may_start = match mode {
            OpenMode::Open => true,
            OpenMode::Attach { resume, restart } => previous.is_none() || (!resume && restart),
            OpenMode::Observe => false,
        };
        if previous.is_none() && launch.cwd.is_none() {
            return Err(unknown_terminal());
        }
        let existing_directory = previous.as_ref().map(|snapshot| snapshot.cwd.as_path());
        let cwd = resolve_directory(launch.cwd.as_deref().or(existing_directory))?;
        let prior_size = previous
            .as_ref()
            .map_or_else(Size::default, |snapshot| snapshot.size);
        let size = Size {
            cols: launch.cols.unwrap_or(prior_size.cols),
            rows: launch.rows.unwrap_or(prior_size.rows),
        }
        .validate()?;
        let context_changed = existing.is_some_and(|session| {
            matches!(mode, OpenMode::Open)
                && (existing_directory != Some(cwd.as_path()) || session.env != launch.env)
        });
        let start = may_start
            && (context_changed
                || previous
                    .as_ref()
                    .is_none_or(|snapshot| snapshot.status != Status::Running));

        if existing.is_none() {
            if registry.sessions.len() == MAX_SESSIONS {
                return Err(io::Error::other("Close a terminal before opening another"));
            }
            registry.sessions.insert(
                key.clone(),
                Session {
                    shared: Arc::new(Shared::new(
                        key.clone(),
                        cwd.clone(),
                        size,
                        Arc::clone(&self.notifications),
                    )),
                    process: None,
                    env: BTreeMap::new(),
                    stop_on_settle: launch.stop_on_settle,
                },
            );
        }
        registry.closed.retain(|closed| closed != &key);
        let session = registry
            .sessions
            .get_mut(&key)
            .ok_or_else(unknown_terminal)?;
        if start {
            let old_process = session.process.take();
            session.shared.prepare(cwd.clone(), size, context_changed);
            session.env = launch.env;
            session.stop_on_settle = launch.stop_on_settle;
            let shared = Arc::clone(&session.shared);
            let env = session.env.clone();
            drop(registry);

            // Never hold the global registry mutex across blocking PTY stop or spawn.
            if let Some(mut old) = old_process {
                old.stop()?;
            }
            let started = process::Process::start(Arc::clone(&shared), &cwd, size, &env);

            let mut registry = self.registry()?;
            if registry.shutdown {
                drop(registry);
                if let Ok(mut process) = started {
                    let _ = process.stop();
                }
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "Terminal service is shutting down",
                ));
            }
            let Some(session) = registry.sessions.get_mut(&key) else {
                drop(registry);
                if let Ok(mut process) = started {
                    let _ = process.stop();
                }
                return Err(unknown_terminal());
            };
            match started {
                Ok(process) => {
                    let replaced = session.process.replace(process);
                    if let Some(mut stale) = replaced {
                        drop(registry);
                        let _ = stale.stop();
                        let registry = self.registry()?;
                        let session = registry.sessions.get(&key).ok_or_else(unknown_terminal)?;
                        let lease = matches!(mode, OpenMode::Attach { .. })
                            .then(|| session.shared.attach());
                        return Ok(Some(Opened {
                            snapshot: session.shared.snapshot(limit),
                            lease,
                        }));
                    }
                }
                Err(error) => session.shared.ended(Err(error)),
            }
            let lease = matches!(mode, OpenMode::Attach { .. }).then(|| session.shared.attach());
            return Ok(Some(Opened {
                snapshot: session.shared.snapshot(limit),
                lease,
            }));
        } else if size != prior_size
            && session.shared.primary().is_none()
            && let Some(process) = &session.process
        {
            process.resize(size)?;
            session.shared.resized(size);
        }
        let lease = matches!(mode, OpenMode::Attach { .. }).then(|| session.shared.attach());
        Ok(Some(Opened {
            snapshot: session.shared.snapshot(limit),
            lease,
        }))
    }

    pub(super) fn write(
        &self,
        key: &Key,
        bytes: Vec<u8>,
        reply: bool,
        viewer: Option<u64>,
    ) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > MAX_WRITE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid terminal input length",
            ));
        }
        self.with_session(key, |session| {
            if reply && (viewer.is_none() || session.shared.primary() != viewer) {
                return Ok(());
            }
            session
                .process
                .as_ref()
                .ok_or_else(not_running)?
                .write(bytes)
        })
    }

    pub(super) fn resize(&self, key: &Key, size: Size, viewer: Option<u64>) -> io::Result<()> {
        let size = size.validate()?;
        self.with_session(key, |session| {
            if session
                .shared
                .primary()
                .is_some_and(|primary| Some(primary) != viewer)
            {
                return Ok(());
            }
            if session.shared.snapshot(0).size == size {
                return Ok(());
            }
            session
                .process
                .as_ref()
                .ok_or_else(not_running)?
                .resize(size)?;
            session.shared.resized(size);
            Ok(())
        })
    }

    pub(super) fn clear(&self, key: &Key) -> io::Result<()> {
        self.with_session(key, |session| {
            session.shared.clear();
            Ok(())
        })
    }

    pub(super) fn close(
        &self,
        thread: &str,
        terminal: Option<&str>,
        delete: bool,
    ) -> io::Result<()> {
        self.close_matching(
            |key, _| key.thread_id == thread && terminal.is_none_or(|id| key.terminal_id == id),
            delete,
        )
    }

    pub(super) fn settle(&self, thread: &str) -> io::Result<()> {
        self.close_matching(
            |key, session| key.thread_id == thread && session.stop_on_settle,
            false,
        )
    }

    pub(super) fn shutdown(&self) {
        let sessions: Vec<(Arc<Shared>, Option<process::Process>)> = {
            let Ok(mut registry) = self.registry() else {
                return;
            };
            registry.shutdown = true;
            std::mem::take(&mut registry.sessions)
                .into_values()
                .map(|mut session| (session.shared, session.process.take()))
                .collect()
        };
        for (shared, process) in sessions {
            if let Some(mut process) = process {
                let _ = process.stop();
            }
            shared.closed();
        }
    }

    fn close_matching(
        &self,
        matches: impl Fn(&Key, &Session) -> bool,
        delete: bool,
    ) -> io::Result<()> {
        let taken: Vec<(Key, Arc<Shared>, Option<process::Process>)> = {
            let mut registry = self.registry()?;
            let selected: Vec<_> = registry
                .sessions
                .iter()
                .filter(|(key, session)| matches(key, session))
                .map(|(key, _)| key.clone())
                .collect();
            let mut items = Vec::with_capacity(selected.len());
            for key in selected {
                if let Some(session) = registry.sessions.get_mut(&key) {
                    items.push((key, Arc::clone(&session.shared), session.process.take()));
                }
            }
            items
        };

        let mut stopped = Vec::with_capacity(taken.len());
        let mut first_error = None;
        for (key, shared, process) in taken {
            if let Some(mut process) = process
                && let Err(error) = process.stop()
            {
                first_error.get_or_insert(error);
                continue;
            }
            shared.closed();
            stopped.push(key);
        }

        if !stopped.is_empty() {
            let mut registry = self.registry()?;
            for key in stopped {
                if delete {
                    registry.sessions.remove(&key);
                }
                registry.closed.retain(|closed| closed != &key);
                registry.closed.push_back(key);
                if registry.closed.len() > REMEMBERED_CLOSES {
                    registry.closed.pop_front();
                }
            }
        }
        self.notifications.metadata.send_replace(());
        first_error.map_or(Ok(()), Err)
    }

    fn registry(&self) -> io::Result<MutexGuard<'_, Registry>> {
        self.registry
            .lock()
            .map_err(|_| io::Error::other("Terminal service is unavailable"))
    }

    fn with_session<T>(
        &self,
        key: &Key,
        run: impl FnOnce(&Session) -> io::Result<T>,
    ) -> io::Result<T> {
        let registry = self.registry()?;
        run(registry.sessions.get(key).ok_or_else(unknown_terminal)?)
    }
}

impl Shared {
    fn new(key: Key, cwd: PathBuf, size: Size, notifications: Arc<Notifications>) -> Self {
        Self {
            notifications,
            data: Mutex::new(Data {
                summary: Snapshot {
                    key,
                    cwd,
                    size,
                    status: Status::Starting,
                    pid: None,
                    history: String::new(),
                    sequence: 0,
                    exit_code: None,
                    label: "Shell".into(),
                    updated_at: timestamp(),
                    error: None,
                },
                history: String::new(),
                viewers: Vec::new(),
            }),
        }
    }

    fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn snapshot(&self, limit: usize) -> Snapshot {
        self.data().snapshot(limit)
    }

    fn attach(self: &Arc<Self>) -> Lease {
        let id = self.notifications.viewer.fetch_add(1, Ordering::Relaxed);
        self.data().viewers.push(id);
        Lease {
            shared: Arc::clone(self),
            id,
        }
    }

    fn primary(&self) -> Option<u64> {
        self.data().viewers.first().copied()
    }

    fn prepare(&self, cwd: PathBuf, size: Size, clear: bool) {
        let mut data = self.data();
        data.summary.cwd = cwd;
        data.summary.size = size;
        data.summary.status = Status::Starting;
        data.summary.error = None;
        data.summary.exit_code = None;
        if clear {
            data.history.clear();
        }
    }

    pub(super) fn started(&self, pid: Option<u32>, label: String) {
        let mut data = self.data();
        data.summary.status = Status::Running;
        data.summary.pid = pid;
        data.summary.label = label;
        self.sequence(&mut data);
        let snapshot = data.snapshot(MAX_HISTORY_BYTES);
        self.publish(&data, EventKind::Restarted(Arc::new(snapshot)), true);
    }

    pub(super) fn output(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut data = self.data();
        data.history.push_str(text);
        if data.history.len() > MAX_HISTORY_BYTES + HISTORY_TRIM_MARGIN {
            let length = history::retained(&data.history, MAX_HISTORY_BYTES).len();
            let extra = data.history.len() - length;
            data.history.drain(..extra);
        }
        self.sequence(&mut data);
        self.publish(&data, EventKind::Output(text.into()), false);
    }

    pub(super) fn ended(&self, result: io::Result<portable_pty::ExitStatus>) {
        let mut data = self.data();
        data.summary.pid = None;
        let event = match result {
            Ok(status) => {
                let code = Some(status.exit_code());
                data.summary.status = Status::Exited;
                data.summary.exit_code = code;
                EventKind::Exited(code)
            }
            Err(error) => {
                let message = error.to_string();
                data.summary.status = Status::Error;
                data.summary.error = Some(message.clone());
                EventKind::Error(message)
            }
        };
        self.sequence(&mut data);
        self.publish(&data, event, true);
    }

    fn clear(&self) {
        let mut data = self.data();
        data.history.clear();
        self.sequence(&mut data);
        self.publish(&data, EventKind::Cleared, false);
    }

    fn resized(&self, size: Size) {
        let mut data = self.data();
        data.summary.size = size;
        self.sequence(&mut data);
        self.publish(
            &data,
            EventKind::Resized {
                size,
                label: data.summary.label.clone(),
            },
            false,
        );
    }

    fn closed(&self) {
        let mut data = self.data();
        data.summary.status = Status::Exited;
        data.summary.pid = None;
        data.viewers.clear();
        self.sequence(&mut data);
        self.publish(&data, EventKind::Closed, true);
    }

    fn sequence(&self, data: &mut Data) {
        data.summary.sequence = self.notifications.sequence.fetch_add(1, Ordering::Relaxed);
        data.summary.updated_at = timestamp();
    }

    fn publish(&self, data: &Data, kind: EventKind, metadata: bool) {
        let _ = self.notifications.events.send(Arc::new(Event {
            key: data.summary.key.clone(),
            sequence: data.summary.sequence,
            kind,
        }));
        if metadata {
            self.notifications.metadata.send_replace(());
        }
    }
}

impl Data {
    fn snapshot(&self, limit: usize) -> Snapshot {
        let limit = limit.min(MAX_HISTORY_BYTES);
        let mut snapshot = self.summary.clone();
        if limit > 0 {
            snapshot.history = history::retained(&self.history, limit).to_owned();
        }
        snapshot
    }
}

fn not_running() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Terminal is not running")
}

fn unknown_terminal() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "Terminal session does not exist")
}
