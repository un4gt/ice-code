use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use ice::environment::EnvironmentIdentity;
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{
    Provider, RETENTION_MS, Record, Snapshot, SourceSnapshot, archive,
    opencode::{self, Database},
    sources::{Format, Source},
    transcript::Transcript,
};

const FILE_SLACK_MS: i64 = 36 * 3_600_000;
const LEGACY_SIZE_LIMIT: u64 = 8 * 1024 * 1024;
const CACHE_FILE: &str = "usage-index-v1.sqlite3";
const DECODE_BATCH_BYTES: usize = 16 * 1024 * 1024;
type FileKey = (Provider, PathBuf);
type SourceKey = (Provider, PathBuf);

#[derive(Clone, Copy, Default)]
struct SourceScanStats {
    exists: bool,
    scanned_files: usize,
    skipped_files: usize,
    partial: bool,
}

pub(super) struct Cache {
    pub(super) workspace: super::workspace::Index,
    connection: Connection,
    files: BTreeMap<FileKey, CachedFile>,
    sources: BTreeSet<Source>,
    source_stats: BTreeMap<SourceKey, SourceScanStats>,
    source_snapshots: Vec<SourceSnapshot>,
    records: BTreeMap<Provider, Arc<[Record]>>,
    scanned_at: Option<i64>,
    warnings: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
struct Signature {
    length: u64,
    created: Option<i64>,
    modified: Option<i64>,
}

impl Signature {
    fn of(metadata: &Metadata) -> Self {
        Self {
            length: metadata.len(),
            created: metadata.created().ok().and_then(nanos),
            modified: metadata.modified().ok().and_then(nanos),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
struct Stamp {
    file: Signature,
    wal: Option<Signature>,
}

impl Stamp {
    fn of(path: &Path, format: Format, metadata: &Metadata) -> Self {
        let wal = if format == Format::Database {
            let mut name = path.as_os_str().to_owned();
            name.push("-wal");
            fs::metadata(PathBuf::from(name))
                .ok()
                .map(|metadata| Signature::of(&metadata))
        } else {
            None
        };
        Self {
            file: Signature::of(metadata),
            wal,
        }
    }
}

fn nanos(time: SystemTime) -> Option<i64> {
    chrono::DateTime::<chrono::Utc>::from(time).timestamp_nanos_opt()
}

#[derive(Deserialize, Serialize)]
struct CachedFile {
    source: Source,
    path: PathBuf,
    stamp: Stamp,
    usage: Usage,
}

#[derive(Deserialize, Serialize)]
enum Usage {
    Transcript(Box<Transcript>),
    Database(Database),
    Legacy(Option<Record>),
}

impl CachedFile {
    fn read(
        source: &Source,
        path: &Path,
        stamp: Stamp,
        previous: Option<&Self>,
        cutoff: i64,
    ) -> io::Result<Self> {
        let usage = match source.format {
            Format::Jsonl if path.extension().is_some_and(|extension| extension == "zst") => {
                let mut transcript = Box::<Transcript>::default();
                transcript.scan(archive::open(path)?, source.provider, cutoff)?;
                Usage::Transcript(transcript)
            }
            Format::Jsonl => {
                let mut file = File::open(path)?;
                let mut transcript = match previous {
                    Some(previous)
                        if stamp.file.length > previous.stamp.file.length
                            && stamp.file.created == previous.stamp.file.created =>
                    {
                        match &previous.usage {
                            Usage::Transcript(transcript)
                                if transcript.can_resume(&mut file)? =>
                            {
                                transcript.clone()
                            }
                            _ => Box::default(),
                        }
                    }
                    _ => Box::default(),
                };
                transcript.records.retain(|record| record.at >= cutoff);
                transcript.append(&mut file, stamp.file.length, source.provider, cutoff)?;
                Usage::Transcript(transcript)
            }
            Format::Database => {
                let previous = previous
                    .filter(|previous| previous.stamp.file == stamp.file)
                    .and_then(|previous| match &previous.usage {
                        Usage::Database(database) => Some(database),
                        _ => None,
                    });
                Usage::Database(Database::read(path, previous, cutoff).map_err(io::Error::other)?)
            }
            Format::LegacyMessage => {
                let value = serde_json::from_reader(File::open(path)?.take(LEGACY_SIZE_LIMIT))?;
                let usage =
                    opencode::parse_legacy(&value, path.file_stem().and_then(|name| name.to_str()));
                Usage::Legacy(usage)
            }
        };
        Ok(Self {
            source: source.clone(),
            path: path.to_owned(),
            stamp,
            usage,
        })
    }

    fn for_each_record<'a>(&'a self, emit: impl FnMut(&'a Record)) {
        match &self.usage {
            Usage::Transcript(transcript) => transcript
                .records
                .iter()
                .chain(&transcript.tail)
                .for_each(emit),
            Usage::Database(database) => database.records().for_each(emit),
            Usage::Legacy(record) => record.iter().for_each(emit),
        }
    }

    fn malformed_records(&self) -> u64 {
        match &self.usage {
            Usage::Transcript(transcript) => transcript
                .oversized_lines
                .saturating_add(transcript.malformed_lines),
            Usage::Database(_) | Usage::Legacy(_) => 0,
        }
    }
}

impl Cache {
    pub(super) fn open(userdata: &Path) -> io::Result<Self> {
        let connection = Connection::open(userdata.join(CACHE_FILE)).map_err(io::Error::other)?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS file (
                provider INTEGER NOT NULL,
                path TEXT NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY(provider, path)
            );
            CREATE TABLE IF NOT EXISTS scan (
                id INTEGER PRIMARY KEY CHECK(id = 0),
                refreshed INTEGER NOT NULL
            );",
            )
            .map_err(io::Error::other)?;
        let scanned_at = connection
            .query_row("SELECT refreshed FROM scan WHERE id = 0", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(io::Error::other)?;
        Ok(Self {
            workspace: super::workspace::Index::default(),
            connection,
            files: BTreeMap::new(),
            sources: BTreeSet::new(),
            source_stats: BTreeMap::new(),
            source_snapshots: Vec::new(),
            records: BTreeMap::new(),
            scanned_at,
            warnings: Vec::new(),
        })
    }

    fn load_files(&self, sources: &BTreeSet<Source>) -> io::Result<BTreeMap<FileKey, CachedFile>> {
        let mut files = BTreeMap::new();
        let providers: BTreeSet<_> = sources.iter().map(|source| source.provider).collect();
        let mut statement = self
            .connection
            .prepare("SELECT path, data FROM file WHERE provider = ?1")
            .map_err(io::Error::other)?;
        for provider in providers {
            let mut rows = statement
                .query([provider as u8])
                .map_err(io::Error::other)?;
            // Keep SQLite on this thread. Decode independent files in parallel,
            // without retaining a second copy of the entire on-disk index.
            loop {
                let mut batch = Vec::new();
                let mut bytes = 0;
                while bytes < DECODE_BATCH_BYTES {
                    let Some(row) = rows.next().map_err(io::Error::other)? else {
                        break;
                    };
                    let path: String = row.get(0).map_err(io::Error::other)?;
                    if !sources.iter().any(|source| {
                        source.provider == provider && source.contains_path(Path::new(&path))
                    }) {
                        continue;
                    }
                    let data: Vec<u8> = row.get(1).map_err(io::Error::other)?;
                    bytes += data.len();
                    batch.push(data);
                }
                let decoded: Vec<_> = batch
                    .into_par_iter()
                    .filter_map(|data| serde_json::from_slice::<CachedFile>(&data).ok())
                    .collect();
                for file in decoded {
                    if file.source.provider == provider && contains_file(sources, &file) {
                        files.insert((provider, file.path.clone()), file);
                    }
                }
                if bytes < DECODE_BATCH_BYTES {
                    break;
                }
            }
        }
        Ok(files)
    }

    pub(super) fn snapshot(&self, environment: EnvironmentIdentity) -> Snapshot {
        Snapshot {
            environment,
            providers: BTreeSet::new(),
            records: self.records.clone(),
            sources: self.source_snapshots.clone(),
            scanned_at: self.scanned_at,
            warnings: self.warnings.clone(),
        }
    }

    pub(super) fn select_sources(&mut self, sources: BTreeSet<Source>, now: i64) -> io::Result<()> {
        if self.sources == sources {
            return Ok(());
        }
        self.files = self.load_files(&sources)?;
        self.sources = sources;
        self.warnings.clear();
        let cutoff = now - RETENTION_MS;
        self.records = Provider::READERS
            .into_par_iter()
            .filter(|provider| {
                self.sources
                    .iter()
                    .any(|source| source.provider == *provider)
            })
            .map(|provider| {
                (
                    provider,
                    collect_records(&self.files, &self.sources, provider, cutoff),
                )
            })
            .collect();
        self.source_snapshots = build_source_snapshots(
            &self.files,
            &self.sources,
            &self.source_stats,
            &self.records,
            cutoff,
        );
        Ok(())
    }

    pub(super) fn refresh(&mut self, sources: BTreeSet<Source>, now: i64) -> io::Result<()> {
        self.select_sources(sources, now)?;
        let cutoff = now - RETENTION_MS;
        let mut pending = Vec::new();
        let mut found = BTreeSet::new();
        let mut partial = BTreeSet::new();
        let mut next_stats: BTreeMap<SourceKey, SourceScanStats> = BTreeMap::new();
        let listings: Vec<_> = self
            .sources
            .par_iter()
            .map(|source| (source, source.files()))
            .collect();
        for (source, listing) in listings {
            let group_key = (source.provider, source.logical_root());
            let stats = next_stats.entry(group_key).or_default();
            stats.exists |= listing.root_exists;
            stats.skipped_files = stats.skipped_files.saturating_add(listing.skipped);
            if listing.partial {
                stats.partial = true;
                partial.insert(source.provider);
            }
            for (path, metadata) in listing.files {
                let id = (source.provider, path.clone());
                let stamp = Stamp::of(&path, source.format, &metadata);
                if source.format != Format::Database
                    && stamp.file.modified.is_some_and(|modified| {
                        modified.div_euclid(1_000_000) < cutoff - FILE_SLACK_MS
                    })
                {
                    continue;
                }
                if !found.insert(id.clone()) {
                    continue;
                }
                let previous = self.files.get(&id);
                if previous.is_some_and(|previous| {
                    previous.stamp == stamp && previous.source.format == source.format
                }) {
                    stats.scanned_files = stats.scanned_files.saturating_add(1);
                    continue;
                }
                pending.push((source, id, stamp, previous));
            }
        }
        // Every log has its own cursor and cumulative counters. Stream each file
        // in order, then merge by path so scheduling cannot affect deduplication.
        let scanned: Vec<_> = pending
            .into_par_iter()
            .map(|(source, id, stamp, previous)| {
                let result = CachedFile::read(source, &id.1, stamp, previous, cutoff);
                (source, id, result)
            })
            .collect();
        let mut updates = BTreeMap::new();
        for (source, id, result) in scanned {
            let stats = next_stats
                .entry((source.provider, source.logical_root()))
                .or_default();
            match result {
                Ok(file) => {
                    updates.insert(id, file);
                    stats.scanned_files = stats.scanned_files.saturating_add(1);
                }
                Err(_) => {
                    stats.skipped_files = stats.skipped_files.saturating_add(1);
                    stats.partial = true;
                    partial.insert(source.provider);
                }
            }
        }
        let mut expired = Vec::new();
        for (key, file) in &self.files {
            if updates.contains_key(key) {
                continue;
            }
            if !found.contains(key) {
                let mut recent = false;
                file.for_each_record(|record| recent |= record.at >= cutoff);
                let replaced_by_archive = file.source.format == Format::Jsonl
                    && key
                        .1
                        .extension()
                        .is_some_and(|extension| extension == "jsonl")
                    && {
                        let mut archive = key.1.as_os_str().to_owned();
                        archive.push(".zst");
                        let archive = (key.0, PathBuf::from(archive));
                        found.contains(&archive)
                            && (updates.contains_key(&archive) || self.files.contains_key(&archive))
                    };
                if !recent || replaced_by_archive {
                    expired.push(key.clone());
                }
            }
        }
        self.persist(&updates, &expired, now)?;
        let changed: BTreeSet<_> = updates
            .keys()
            .chain(&expired)
            .map(|(provider, _)| *provider)
            .collect();
        self.files.extend(updates);
        for key in expired {
            self.files.remove(&key);
        }
        let records: Vec<_> = changed
            .into_par_iter()
            .map(|provider| {
                (
                    provider,
                    collect_records(&self.files, &self.sources, provider, cutoff),
                )
            })
            .collect();
        self.records.extend(records);
        self.source_stats = next_stats;
        self.source_snapshots = build_source_snapshots(
            &self.files,
            &self.sources,
            &self.source_stats,
            &self.records,
            cutoff,
        );
        self.scanned_at = Some(now);
        self.warnings = partial
            .into_iter()
            .map(|provider| {
                format!(
                    "Some {} history could not be read. Cached records are still shown.",
                    provider.label()
                )
            })
            .collect();
        if self.files.values().any(|file| {
            contains_file(&self.sources, file)
                && matches!(&file.usage, Usage::Transcript(data) if data.oversized_lines > 0)
        }) {
            self.warnings
                .push("Some transcript lines exceeded the reader size limit.".to_owned());
        }
        Ok(())
    }

    fn persist(
        &mut self,
        updates: &BTreeMap<FileKey, CachedFile>,
        expired: &[FileKey],
        now: i64,
    ) -> io::Result<()> {
        let transaction = self.connection.transaction().map_err(io::Error::other)?;
        for ((provider, path), entry) in updates {
            let Some(path) = path.to_str() else { continue };
            let data = serde_json::to_vec(entry)?;
            transaction
                .execute(
                    "INSERT INTO file (provider, path, data) VALUES (?1, ?2, ?3)
                 ON CONFLICT(provider, path) DO UPDATE SET data = excluded.data",
                    params![*provider as u8, path, data],
                )
                .map_err(io::Error::other)?;
        }
        for (provider, path) in expired {
            if let Some(path) = path.to_str() {
                transaction
                    .execute(
                        "DELETE FROM file WHERE provider = ?1 AND path = ?2",
                        params![*provider as u8, path],
                    )
                    .map_err(io::Error::other)?;
            }
        }
        transaction
            .execute(
                "INSERT INTO scan (id, refreshed) VALUES (0, ?1)
                             ON CONFLICT(id) DO UPDATE SET refreshed = excluded.refreshed",
                params![now],
            )
            .map_err(io::Error::other)?;
        transaction.commit().map_err(io::Error::other)
    }
}

fn collect_records(
    files: &BTreeMap<FileKey, CachedFile>,
    sources: &BTreeSet<Source>,
    provider: Provider,
    cutoff: i64,
) -> Arc<[Record]> {
    let mut keys = HashMap::<&str, usize>::new();
    let mut codex_copies = HashMap::new();
    let mut records: Vec<Record> = Vec::new();
    let mut selected: Vec<_> = files
        .values()
        .filter(|file| file.source.provider == provider && contains_file(sources, file))
        .collect();
    if provider == Provider::OpenCode {
        selected.sort_by_key(|file| {
            (
                file.source.format == Format::LegacyMessage,
                file.path
                    .file_name()
                    .is_none_or(|name| name != "opencode.db"),
            )
        });
    }
    for file in selected {
        if file.source.format == Format::Jsonl
            && file
                .path
                .extension()
                .is_some_and(|extension| extension == "zst")
            && files.contains_key(&(provider, file.path.with_extension("")))
        {
            continue;
        }
        let mut occurrences = HashMap::new();
        file.for_each_record(|record| {
            if record.at < cutoff {
                return;
            }
            if let Some(key) = record.key.as_deref() {
                match keys.entry(key) {
                    Entry::Occupied(entry) => {
                        if provider != Provider::OpenCode {
                            merge_copies(&mut records[*entry.get()], record);
                        }
                        return;
                    }
                    Entry::Vacant(entry) => {
                        entry.insert(records.len());
                    }
                }
            } else if provider == Provider::Codex && !record.session.is_empty() {
                // Equal legacy requests inside one file are distinct. Match their ordinal across files.
                let key = (
                    record.session.as_str(),
                    record.model.as_str(),
                    record.at,
                    record.tokens,
                    record.reasoning,
                );
                let occurrence = occurrences.entry(key).or_insert(0u64);
                *occurrence += 1;
                let maximum = codex_copies.entry(key).or_insert(0u64);
                if *maximum >= *occurrence {
                    return;
                }
                *maximum = *occurrence;
            }
            let mut record = record.clone();
            if record.session.is_empty() {
                record.session = file.path.to_string_lossy().into_owned();
            }
            records.push(record);
        });
    }
    records.sort_by_key(|record| record.at);
    records.into()
}

fn build_source_snapshots(
    files: &BTreeMap<FileKey, CachedFile>,
    sources: &BTreeSet<Source>,
    stats_map: &BTreeMap<SourceKey, SourceScanStats>,
    provider_records: &BTreeMap<Provider, Arc<[Record]>>,
    cutoff: i64,
) -> Vec<SourceSnapshot> {
    let mut grouped: BTreeMap<SourceKey, BTreeSet<Source>> = BTreeMap::new();
    let mut provider_root_counts: BTreeMap<Provider, usize> = BTreeMap::new();
    for source in sources {
        let entry = grouped
            .entry((source.provider, source.logical_root()))
            .or_default();
        if entry.is_empty() {
            *provider_root_counts.entry(source.provider).or_insert(0) += 1;
        }
        entry.insert(source.clone());
    }
    grouped
        .into_iter()
        .map(|((provider, root), group_sources)| {
            let matching_files: Vec<&CachedFile> = files
                .values()
                .filter(|file| {
                    file.source.provider == provider && contains_file(&group_sources, file)
                })
                .collect();
            let malformed_records = matching_files.iter().fold(0u64, |acc, file| {
                acc.saturating_add(file.malformed_records())
            });
            let records = if provider_root_counts.get(&provider).copied() == Some(1)
                && let Some(shared) = provider_records.get(&provider)
            {
                Arc::clone(shared)
            } else {
                collect_records(files, &group_sources, provider, cutoff)
            };
            let (exists, scanned_files, skipped_files, partial) =
                match stats_map.get(&(provider, root.clone())) {
                    Some(stats) => (
                        stats.exists,
                        stats.scanned_files,
                        stats.skipped_files,
                        stats.partial,
                    ),
                    None => (
                        !matching_files.is_empty() || root.exists(),
                        matching_files.len(),
                        0,
                        false,
                    ),
                };
            SourceSnapshot {
                provider,
                root,
                exists,
                scanned_files,
                skipped_files,
                malformed_records,
                partial,
                records,
            }
        })
        .collect()
}

fn contains_file(sources: &BTreeSet<Source>, file: &CachedFile) -> bool {
    sources.contains(&file.source)
        || sources
            .iter()
            .any(|source| source.covers(&file.source, &file.path))
}

fn merge_copies(first: &mut Record, copy: &Record) {
    for (held, value) in first.tokens.iter_mut().zip(copy.tokens) {
        *held = (*held).max(value);
    }
    first.reasoning = first.reasoning.max(copy.reasoning);
    first.cache_write_1h = first.cache_write_1h.max(copy.cache_write_1h);
    if let Some(cost) = copy.reported_cost {
        first.reported_cost = Some(first.reported_cost.map_or(cost, |held| held.max(cost)));
    }
}
