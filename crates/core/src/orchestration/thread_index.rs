//! A workspace snapshot owns its view of history. Directory scans borrow only
//! the last turn. Single-thread reads, edits and serialization see every turn.
use std::{
    collections::BTreeMap,
    io,
    ops::Index,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeMap};

use super::{ModelSelection, Run, Thread, TokenUsage};

pub type HistoryReader = Arc<dyn Fn(&str, usize) -> io::Result<(Vec<Run>, usize)> + Send + Sync>;
pub type UsageReader = Arc<dyn Fn(&str, usize) -> io::Result<Vec<RunUsage>> + Send + Sync>;

/// Only the fields needed for provider discovery and usage accounting.
#[derive(Debug, Deserialize, Serialize)]
pub struct RunUsage {
    pub model: ModelSelection,
    pub provider_thread_id: Option<String>,
    pub provider_turn_id: Option<String>,
    pub token_usage: Option<TokenUsage>,
    pub requested_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

impl From<&Run> for RunUsage {
    fn from(run: &Run) -> Self {
        Self {
            model: run.model.clone(),
            provider_thread_id: run.provider_thread_id.clone(),
            provider_turn_id: run.provider_turn_id.clone(),
            token_usage: run.token_usage,
            requested_at: run.requested_at.clone(),
            started_at: run.started_at.clone(),
            completed_at: run.completed_at.clone(),
        }
    }
}

const HISTORY_BUDGET: usize = 12 * 1024 * 1024;

#[derive(Default, Debug)]
pub struct ThreadIndex {
    entries: BTreeMap<String, Entry>,
    admitted: AtomicBool,
}

impl Clone for ThreadIndex {
    fn clone(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            admitted: AtomicBool::new(true),
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    summary: Arc<Thread>,
    history: Option<Arc<History>>,
    detail: OnceLock<Detail>,
}

#[derive(Clone, Debug)]
struct Detail {
    thread: Arc<Thread>,
    bytes: usize,
    used: Arc<AtomicU64>,
}

struct History {
    count: usize,
    items: OnceLock<usize>,
    read: HistoryReader,
    usage: Option<UsageReader>,
    version: Mutex<Version>,
}

#[derive(Default)]
struct Version {
    shared: Weak<Thread>,
    bytes: usize,
    // Preserve the previous value for readers of an older workspace snapshot
    // before its database rows are changed or removed.
    retired: Option<Arc<Thread>>,
}

impl std::fmt::Debug for History {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("History")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl Detail {
    fn touch(&self) {
        static CLOCK: AtomicU64 = AtomicU64::new(0);
        self.used
            .store(CLOCK.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    }
}

impl Entry {
    fn new(summary: Arc<Thread>) -> Self {
        Self {
            summary,
            history: None,
            detail: OnceLock::new(),
        }
    }

    fn full(&self) -> io::Result<&Arc<Thread>> {
        let Some(history) = &self.history else {
            return Ok(&self.summary);
        };
        if self.detail.get().is_none() {
            let mut version = history
                .version
                .lock()
                .map_err(|_| io::Error::other("History unavailable"))?;
            let thread = if let Some(shared) = version.shared.upgrade() {
                shared
            } else {
                let (runs, bytes) = (history.read)(&self.summary.id, history.count)?;
                let thread = Arc::new(Thread {
                    runs,
                    ..self.summary.as_ref().clone()
                });
                version.shared = Arc::downgrade(&thread);
                version.bytes = bytes;
                thread
            };
            let _ = self.detail.set(Detail {
                thread,
                bytes: version.bytes,
                used: Default::default(),
            });
        }
        let detail = self
            .detail
            .get()
            .ok_or_else(|| io::Error::other("Missing thread detail"))?;
        detail.touch();
        Ok(&detail.thread)
    }

    fn read_once(&self) -> io::Result<Arc<Thread>> {
        if let Some(history) = &self.history
            && self.detail.get().is_none()
        {
            let mut temporary = Self::new(self.summary.clone());
            temporary.history = Some(history.clone());
            return temporary.full().cloned();
        }
        self.full().cloned()
    }
}

impl ThreadIndex {
    /// Only durable, inactive threads may be deferred. The final run remains
    /// available for ordering, badges and workspace recovery.
    pub fn defer(&mut self, summary: Arc<Thread>, count: usize, read: HistoryReader) {
        self.defer_with_usage(summary, count, read, None);
    }

    pub fn defer_with_usage(
        &mut self,
        summary: Arc<Thread>,
        count: usize,
        read: HistoryReader,
        usage: Option<UsageReader>,
    ) {
        let mut entry = Entry::new(summary);
        entry.history = Some(Arc::new(History {
            count,
            read,
            usage,
            version: Mutex::default(),
            items: OnceLock::new(),
        }));
        self.entries.insert(entry.summary.id.clone(), entry);
    }

    pub fn summaries(&self) -> impl DoubleEndedIterator<Item = &Arc<Thread>> {
        self.entries.values().map(|entry| &entry.summary)
    }

    pub fn summary(&self, id: &str) -> Option<&Arc<Thread>> {
        self.entries.get(id).map(|entry| &entry.summary)
    }

    /// A directory must never hydrate an unopened thread just to show a badge.
    pub fn known_timeline_items(&self, summary: &Thread) -> Option<usize> {
        let entry = self.entries.get(&summary.id)?;
        match &entry.history {
            Some(history) => history.items.get().copied(),
            None => Some(summary.timeline_items()),
        }
    }

    pub fn remember_timeline_items(&self, id: &str, count: usize) {
        if let Some(history) = self
            .entries
            .get(id)
            .and_then(|entry| entry.history.as_ref())
        {
            let _ = history.items.set(count);
        }
    }

    /// Pin a deferred revision while a storage reader selects individual runs.
    /// The writer retires it before replacing any rows. A retired or resident
    /// snapshot must use its own in-memory runs, never the newer database rows.
    pub fn read_revision<T>(
        &self,
        id: &str,
        read: impl FnOnce(&Thread, Option<usize>) -> io::Result<T>,
    ) -> io::Result<T> {
        let entry = self
            .entries
            .get(id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Thread not found"))?;
        let Some(history) = &entry.history else {
            return read(&entry.summary, None);
        };
        let version = history
            .version
            .lock()
            .map_err(|_| io::Error::other("History unavailable"))?;
        if let Some(thread) = version.shared.upgrade() {
            drop(version);
            return read(&thread, None);
        }
        read(&entry.summary, Some(history.count))
    }

    /// Use the same revision as full history, even when a newer snapshot has
    /// already replaced the durable rows. Never admit details to the cache.
    pub fn usage_runs(&self, id: &str) -> io::Result<Vec<RunUsage>> {
        let entry = self
            .entries
            .get(id)
            .ok_or_else(|| io::Error::other("Thread not found"))?;
        if let Some(history) = &entry.history
            && let Some(read) = &history.usage
        {
            let version = history
                .version
                .lock()
                .map_err(|_| io::Error::other("History unavailable"))?;
            if let Some(thread) = version.shared.upgrade() {
                return Ok(thread.runs.iter().map(RunUsage::from).collect());
            }
            return read(id, history.count);
        }
        Ok(entry.read_once()?.runs.iter().map(RunUsage::from).collect())
    }

    /// Remote workspace snapshots show a count but do not need to retain all
    /// messages. Compute it once per durable revision, shared across snapshots.
    pub fn timeline_items(&self, summary: &Thread) -> io::Result<usize> {
        let Some(history) = self
            .entries
            .get(&summary.id)
            .and_then(|entry| entry.history.as_ref())
        else {
            return Ok(summary.timeline_items());
        };
        if let Some(count) = history.items.get() {
            return Ok(*count);
        }
        let thread = self
            .read_once(&summary.id)?
            .ok_or_else(|| io::Error::other("Thread not found"))?;
        let count = thread.timeline_items();
        let _ = history.items.set(count);
        Ok(count)
    }

    pub fn try_get(&self, id: &str) -> io::Result<Option<&Arc<Thread>>> {
        let Some(entry) = self.entries.get(id) else {
            return Ok(None);
        };
        if entry.history.is_some() && entry.detail.get().is_none() {
            self.admitted.store(true, Ordering::Relaxed);
        }
        entry.full().map(Some)
    }

    pub fn get(&self, id: &str) -> Option<&Arc<Thread>> {
        self.try_get(id).ok().flatten()
    }

    pub fn try_get_mut(&mut self, id: &str) -> io::Result<Option<&mut Arc<Thread>>> {
        let Some(entry) = self.entries.get_mut(id) else {
            return Ok(None);
        };
        if entry.history.is_some() {
            *entry = Entry::new(entry.full()?.clone());
        }
        Ok(Some(&mut entry.summary))
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Arc<Thread>> {
        self.try_get_mut(id).ok().flatten()
    }

    pub fn retire(&self, id: &str) -> io::Result<()> {
        if let Some(entry) = self.entries.get(id)
            && let Some(history) = &entry.history
        {
            let previous = entry.full()?.clone();
            history
                .version
                .lock()
                .map_err(|_| io::Error::other("History unavailable"))?
                .retired = Some(previous);
        }
        Ok(())
    }

    /// Read once without admitting the result to the snapshot cache (e.g. search).
    pub fn read_once(&self, id: &str) -> io::Result<Option<Arc<Thread>>> {
        self.entries.get(id).map(Entry::read_once).transpose()
    }

    /// Count admitted history and its budget cost without reading or touching any thread.
    pub fn cached_history_stats(&self) -> (usize, usize) {
        self.entries
            .values()
            .filter_map(|entry| entry.detail.get())
            .fold((0, 0), |(count, bytes), detail| {
                (count + 1, bytes.saturating_add(detail.bytes))
            })
    }

    pub fn maintain_cache(&mut self, keep: Option<&str>) {
        if *self.admitted.get_mut() {
            self.trim(HISTORY_BUDGET, keep);
        }
    }

    pub fn trim(&mut self, budget: usize, keep: Option<&str>) {
        *self.admitted.get_mut() = false;
        let mut size = 0usize;
        let mut cached = Vec::new();
        for (id, entry) in &mut self.entries {
            if let Some(detail) = entry.detail.get() {
                size = size.saturating_add(detail.bytes);
                if Some(id.as_str()) != keep {
                    cached.push((detail.used.load(Ordering::Relaxed), detail.bytes, entry));
                }
            }
        }
        if size <= budget {
            return;
        }
        cached.sort_unstable_by_key(|(used, ..)| *used);
        for (_, bytes, entry) in cached {
            entry.detail.take();
            size = size.saturating_sub(bytes);
            if size <= budget {
                break;
            }
        }
    }

    pub fn insert(&mut self, id: String, thread: Arc<Thread>) -> Option<Arc<Thread>> {
        self.entries
            .insert(id, Entry::new(thread))
            .and_then(|old| old.full().ok().cloned())
    }

    pub fn remove(&mut self, id: &str) -> Option<Arc<Thread>> {
        self.entries
            .remove(id)
            .and_then(|old| old.full().ok().cloned())
    }

    pub fn contains_key(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &String> {
        self.entries.keys()
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &Arc<Thread>> {
        self.admitted.store(true, Ordering::Relaxed);
        self.entries.values().filter_map(|entry| entry.full().ok())
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&String, &Arc<Thread>)> {
        self.admitted.store(true, Ordering::Relaxed);
        self.entries
            .iter()
            .filter_map(|(id, entry)| Some((id, entry.full().ok()?)))
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&String, &Arc<Thread>) -> bool) {
        self.entries.retain(|key, entry| keep(key, &entry.summary));
    }
    pub(super) fn resident_mut(&mut self) -> impl Iterator<Item = &mut Arc<Thread>> {
        self.entries
            .values_mut()
            .filter(|entry| entry.history.is_none())
            .map(|entry| &mut entry.summary)
    }
}

impl<T: AsRef<str> + ?Sized> Index<&T> for ThreadIndex {
    type Output = Arc<Thread>;
    fn index(&self, key: &T) -> &Self::Output {
        self.get(key.as_ref())
            .expect("thread not found or history unavailable")
    }
}

impl Thread {
    pub fn timeline_items(&self) -> usize {
        self.runs
            .iter()
            .map(|run| {
                if run.is_system_delivery() {
                    return run.chat_timeline().len();
                }
                run.replies.len()
                    + run.activities.len()
                    + run.steering.len()
                    + run.secret_requests.len()
                    + run.link_requests.len()
                    + 1
            })
            .sum()
    }
}

impl Serialize for ThreadIndex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (id, entry) in &self.entries {
            let thread = entry.read_once().map_err(serde::ser::Error::custom)?;
            map.serialize_entry(id, &thread)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ThreadIndex {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let threads = BTreeMap::<String, Arc<Thread>>::deserialize(deserializer)?;
        Ok(Self {
            entries: threads
                .into_iter()
                .map(|(id, thread)| (id, Entry::new(thread)))
                .collect(),
            ..Self::default()
        })
    }
}
