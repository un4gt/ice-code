use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    fs::{self, File, Metadata},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use t3coder_core::environment::EnvironmentIdentity;

use super::{
    Provider, RETENTION_MS, Record, Snapshot,
    opencode::{self, Database},
    sources::{Format, Source},
    transcript::Transcript,
};

const FILE_SLACK_MS: i64 = 36 * 3_600_000;
const LEGACY_SIZE_LIMIT: u64 = 8 * 1024 * 1024;
const CACHE_FILE: &str = "usage-index-v1.sqlite3";
type FileKey = (Provider, PathBuf);

pub(super) struct Cache {
    connection: Connection,
    files: BTreeMap<FileKey, CachedFile>,
    sources: BTreeSet<Source>,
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
                let reader = zstd::stream::read::Decoder::new(File::open(path)?)?;
                transcript.scan(BufReader::new(reader), source.provider, cutoff)?;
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
        let mut files = BTreeMap::new();
        {
            let mut statement = connection
                .prepare("SELECT data FROM file")
                .map_err(io::Error::other)?;
            let mut rows = statement.query([]).map_err(io::Error::other)?;
            while let Some(row) = rows.next().map_err(io::Error::other)? {
                let data: Vec<u8> = row.get(0).map_err(io::Error::other)?;
                if let Ok(file) = serde_json::from_slice::<CachedFile>(&data) {
                    files.insert((file.source.provider, file.path.clone()), file);
                }
            }
        }
        let scanned_at = connection
            .query_row("SELECT refreshed FROM scan WHERE id = 0", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(io::Error::other)?;
        Ok(Self {
            connection,
            files,
            sources: BTreeSet::new(),
            records: BTreeMap::new(),
            scanned_at,
            warnings: Vec::new(),
        })
    }

    pub(super) fn snapshot(&self, environment: EnvironmentIdentity) -> Snapshot {
        Snapshot {
            environment,
            records: self.records.clone(),
            scanned_at: self.scanned_at,
            warnings: self.warnings.clone(),
        }
    }

    pub(super) fn select_sources(&mut self, sources: BTreeSet<Source>, now: i64) {
        if self.sources == sources {
            return;
        }
        self.sources = sources;
        self.warnings.clear();
        self.records = Provider::READERS
            .into_iter()
            .map(|provider| {
                (
                    provider,
                    collect_records(&self.files, &self.sources, provider, now - RETENTION_MS),
                )
            })
            .collect();
    }

    pub(super) fn refresh(&mut self, sources: BTreeSet<Source>, now: i64) -> io::Result<()> {
        self.select_sources(sources, now);
        let cutoff = now - RETENTION_MS;
        let mut updates = BTreeMap::new();
        let mut found = BTreeSet::new();
        let mut partial = BTreeSet::new();
        for source in &self.sources {
            let (files, failed) = source.files();
            if failed {
                partial.insert(source.provider);
            }
            for (path, metadata) in files {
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
                    continue;
                }
                match CachedFile::read(source, &path, stamp, previous, cutoff) {
                    Ok(file) => {
                        updates.insert(id, file);
                    }
                    Err(_) => {
                        partial.insert(source.provider);
                    }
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
        for provider in changed {
            self.records.insert(
                provider,
                collect_records(&self.files, &self.sources, provider, cutoff),
            );
        }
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
