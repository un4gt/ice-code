use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, Transaction, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Provider, Record,
    transcript::{cost, count, text},
};

const PAGE_SIZE: usize = 64;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Database {
    tables: BTreeMap<String, BTreeMap<i64, CachedRow>>,
    forks: BTreeMap<String, Fork>,
}

#[derive(Clone, Deserialize, Serialize)]
struct CachedRow {
    version: RowVersion,
    record: Option<Record>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
struct RowVersion {
    id: String,
    session: String,
    created: Option<i64>,
    updated: Option<i64>,
    length: Option<i64>,
    sequence: Option<i64>,
}

#[derive(Deserialize, Serialize)]
struct Fork {
    parent: String,
    created: i64,
    previous: i64,
}

impl Database {
    pub(super) fn read(
        path: &Path,
        previous: Option<&Self>,
        cutoff: i64,
    ) -> rusqlite::Result<Self> {
        let mut connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(Duration::from_millis(100))?;
        let transaction = connection.transaction()?;
        let tables = {
            let mut statement =
                transaction.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?
        };
        let mut next = Self::default();
        for table in ["message", "session_message"] {
            if !tables.contains(table) {
                continue;
            }
            let columns = column_names(&transaction, table)?;
            if table == "session_message"
                && columns.contains("seq")
                && tables.contains("session_v2")
            {
                let session_columns = column_names(&transaction, "session_v2")?;
                if session_columns.contains("fork_session_id")
                    && session_columns.contains("fork_boundary")
                {
                    next.forks = read_forks(&transaction)?;
                }
            }
            next.tables.insert(
                table.to_owned(),
                read_table(
                    &transaction,
                    table,
                    &columns,
                    previous.and_then(|db| db.tables.get(table)),
                    cutoff,
                )?,
            );
        }
        if next.tables.is_empty() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        transaction.commit()?;
        Ok(next)
    }

    pub(super) fn records(&self) -> impl Iterator<Item = &Record> {
        let mut originals = BTreeSet::new();
        self.tables
            .values()
            .flat_map(|rows| rows.values())
            .filter_map(move |row| {
                let record = row.record.as_ref()?;
                if let Some(sequence) = row.version.sequence
                    && !originals
                        .insert((self.origin(&record.session, sequence, record.at), sequence))
                {
                    return None;
                }
                Some(record)
            })
    }

    fn origin<'a>(&'a self, mut session: &'a str, sequence: i64, created: i64) -> &'a str {
        let mut visited = BTreeSet::new();
        while let Some(fork) = self.forks.get(session) {
            if sequence > fork.previous || created >= fork.created || !visited.insert(session) {
                break;
            }
            session = &fork.parent;
        }
        session
    }
}

fn column_names(transaction: &Transaction<'_>, table: &str) -> rusqlite::Result<BTreeSet<String>> {
    let mut statement = transaction.prepare(&format!("PRAGMA table_info({table})"))?;
    statement.query_map([], |row| row.get(1))?.collect()
}

fn read_forks(transaction: &Transaction<'_>) -> rusqlite::Result<BTreeMap<String, Fork>> {
    let mut statement = transaction.prepare(
        "SELECT fork.id, fork.fork_session_id, fork.time_created,
                CASE json_extract(fork.fork_boundary, '$.type')
                     WHEN 'through' THEN boundary.seq
                     WHEN 'before' THEN boundary.seq - 1 END
         FROM session_v2 AS fork
         JOIN session_message AS boundary
           ON boundary.session_id = fork.fork_session_id
          AND boundary.id = json_extract(
              CASE WHEN json_valid(fork.fork_boundary) THEN fork.fork_boundary END,
              '$.messageID')
         WHERE fork.fork_session_id IS NOT NULL",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, Option<i64>>(3)?,
        ))
    })?;
    let mut forks = BTreeMap::new();
    for row in rows {
        let (id, parent, created, previous) = row?;
        if let Some(previous) = previous {
            forks.insert(
                id,
                Fork {
                    parent,
                    created,
                    previous,
                },
            );
        }
    }
    Ok(forks)
}

fn read_table(
    transaction: &Transaction<'_>,
    table: &str,
    columns: &BTreeSet<String>,
    previous: Option<&BTreeMap<i64, CachedRow>>,
    cutoff: i64,
) -> rusqlite::Result<BTreeMap<i64, CachedRow>> {
    let field = |column: &'static str| {
        if columns.contains(column) {
            column
        } else {
            "NULL"
        }
    };
    let has_updated = columns.contains("time_updated");
    let filter = if table == "session_message" && columns.contains("type") {
        "AND type IN ('assistant', 'compaction')"
    } else {
        ""
    };
    let mut listing = transaction.prepare(&format!(
        "SELECT rowid, id, session_id, {created}, {updated}, octet_length(data), {sequence}
         FROM {table} WHERE ({created} IS NULL OR {created} >= ?1) {filter} ORDER BY rowid",
        created = field("time_created"),
        updated = field("time_updated"),
        sequence = field("seq"),
    ))?;
    let listed = listing.query_map(params![cutoff], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            RowVersion {
                id: row.get(1)?,
                session: row.get(2)?,
                created: row.get(3)?,
                updated: row.get(4)?,
                length: row.get(5)?,
                sequence: row.get(6)?,
            },
        ))
    })?;
    let mut misses = Vec::new();
    let mut entries = BTreeMap::new();
    for row in listed {
        let (id, version) = row?;
        let cached_record = previous
            .and_then(|rows| rows.get(&id))
            .filter(|cached| has_updated && version.updated.is_some() && cached.version == version);
        if let Some(cached) = cached_record {
            entries.insert(id, cached.clone());
        } else {
            misses.push(id);
            entries.insert(
                id,
                CachedRow {
                    version,
                    record: None,
                },
            );
        }
    }
    for page in misses.chunks(PAGE_SIZE) {
        // Only project pricing fields. Assistant or user message bodies may be very large.
        let params = std::iter::repeat_n("?", page.len())
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = transaction.prepare(&format!(
            "SELECT rowid, json_object('tokens', data -> '$.tokens', 'cost', data -> '$.cost',
                    'model', data -> '$.model', 'modelID', data -> '$.modelID',
                    'providerID', data -> '$.providerID', 'time', data -> '$.time')
             FROM {table} WHERE rowid IN ({params})
               AND CASE WHEN json_valid(data)
                        THEN json_type(data, '$.role') IS NULL OR data ->> '$.role' = 'assistant' END"
        ))?;
        let records = statement.query_map(params_from_iter(page), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in records {
            let (id, value) = row?;
            if let Some(entry) = entries.get_mut(&id)
                && let Ok(value) = serde_json::from_str::<Value>(&value)
            {
                entry.record = parse_message(
                    &value,
                    &entry.version.id,
                    &entry.version.session,
                    entry.version.created,
                );
            }
        }
    }
    Ok(entries)
}

pub(super) fn parse_legacy(value: &Value, filename_id: Option<&str>) -> Option<Record> {
    parse_message(
        value,
        filename_id.unwrap_or_else(|| text(&value["id"])),
        text(&value["sessionID"]),
        None,
    )
}

fn parse_message(value: &Value, id: &str, session: &str, created: Option<i64>) -> Option<Record> {
    if value["role"]
        .as_str()
        .is_some_and(|role| role != "assistant")
    {
        return None;
    }
    let model = [
        &value["model"]["id"],
        &value["model"]["modelID"],
        &value["modelID"],
    ]
    .into_iter()
    .map(text)
    .find(|model| !model.is_empty())?;
    let provider = value["model"]["providerID"]
        .as_str()
        .unwrap_or_else(|| text(&value["providerID"]));
    let at = value["time"]["created"].as_i64().or(created)?;
    let usage = &value["tokens"];
    let mut record = Record::new(Provider::OpenCode, at, model, session);
    record.reasoning = count(&usage["reasoning"]);
    record.tokens = [
        count(&usage["input"]),
        count(&usage["cache"]["read"]),
        count(&usage["cache"]["write"]),
        count(&usage["output"]).saturating_add(record.reasoning),
    ];
    if record.tokens == [0; 4] {
        return None;
    }
    let free = matches!(provider, "opencode" | "opencode-go") && model.ends_with("-free");
    record.reported_cost = cost(&value["cost"]).filter(|cost| free || *cost > 0.0);
    record.rate_model =
        (provider == "opencode-go" && !model.contains('/')).then(|| format!("opencode_go/{model}"));
    record.key = (!id.is_empty()).then(|| id.to_owned());
    Some(record)
}
