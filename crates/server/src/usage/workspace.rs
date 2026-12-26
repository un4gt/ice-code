//! A generic ACP agent need not maintain a readable log. Ice already persists
//! its confirmed counters on each run. Project those in memory; never read or
//! copy the transcript text into the usage index.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Weak},
};

use ice::orchestration::{Thread, ThreadIndex};
use ice_provider_acp::usage::{Scope, thread_records};

use super::{Provider, Record, Snapshot, SourceSnapshot};

#[derive(Default)]
pub(super) struct Index {
    threads: BTreeMap<String, IndexedThread>,
    scopes: BTreeMap<String, Scope>,
    records: Arc<[Record]>,
    dirty: bool,
}

struct IndexedThread {
    source: Weak<Thread>,
    instances: BTreeSet<String>,
    records: Vec<Record>,
}

impl Index {
    /// Workspace edits use Arc::make_mut. A weak reference detects replacements
    /// without keeping chats alive or forcing a copy of their contents.
    pub(super) fn sync(&mut self, threads: &ThreadIndex) -> std::io::Result<BTreeSet<String>> {
        self.threads.retain(|id, indexed| {
            let keep = threads
                .summary(id)
                .is_some_and(|current| indexed.source.as_ptr() == Arc::as_ptr(current));
            self.dirty |= !keep && !indexed.records.is_empty();
            keep
        });
        let mut used = BTreeSet::new();
        for summary in threads.summaries() {
            let entry = self.threads.entry(summary.id.clone());
            let entry = match entry {
                std::collections::btree_map::Entry::Occupied(indexed) => indexed.into_mut(),
                std::collections::btree_map::Entry::Vacant(vacant) => {
                    let Some(thread) = threads.read_once(&summary.id)? else {
                        continue;
                    };
                    let mut instances = BTreeSet::new();
                    if thread.native_id.is_some() {
                        instances.insert(thread.model.instance_id.clone());
                    }
                    for run in &thread.runs {
                        if run.provider_thread_id.is_some() || run.provider_turn_id.is_some() {
                            instances.insert(run.model.instance_id.clone());
                        }
                    }
                    let records = thread_records(&thread, &self.scopes);
                    self.dirty |= !records.is_empty();
                    vacant.insert(IndexedThread {
                        source: Arc::downgrade(summary),
                        instances,
                        records,
                    })
                }
            };
            used.extend(entry.instances.iter().cloned());
        }
        Ok(used)
    }

    pub(super) fn include_acp(
        &mut self,
        snapshot: &mut Snapshot,
        userdata: &Path,
        scopes: BTreeMap<String, Scope>,
        cutoff: i64,
        threads: &ThreadIndex,
    ) -> std::io::Result<()> {
        if scopes != self.scopes {
            for (id, entry) in &mut self.threads {
                if let Some(thread) = threads.read_once(id)? {
                    entry.records = thread_records(&thread, &scopes);
                }
            }
            self.scopes = scopes;
            self.dirty = true;
        }
        if self.dirty
            || self
                .records
                .first()
                .is_some_and(|record| record.at < cutoff)
        {
            let mut records = Vec::new();
            for entry in self.threads.values_mut() {
                entry.records.retain(|record| record.at >= cutoff);
                records.extend_from_slice(&entry.records);
            }
            records.sort_by_key(|record| record.at);
            self.records = records.into();
            self.dirty = false;
        }
        if self.scopes.is_empty() {
            return Ok(());
        }
        snapshot
            .records
            .insert(Provider::Acp, Arc::clone(&self.records));
        snapshot.sources.push(SourceSnapshot {
            provider: Provider::Acp,
            root: userdata.join("workspace.json"),
            exists: true,
            scanned_files: 1,
            skipped_files: 0,
            malformed_records: 0,
            partial: false,
            records: Arc::clone(&self.records),
        });
        Ok(())
    }
}
