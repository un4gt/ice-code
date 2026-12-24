use ice_provider::{DETAIL_BYTES, TurnStatus};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    time::Duration,
};

// Antigravity may return end_turn after recording an upstream failure as step type 17,
// or complete background compaction by writing a CHECKPOINT entry to transcript.jsonl.
pub(crate) struct Baseline {
    database: Option<Connection>,
    profile: PathBuf,
    id: String,
    index: i64,
    transcript_offset: u64,
}
impl Baseline {
    pub(crate) fn start(profile: &Path, id: &str) -> Option<Self> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return None;
        }
        let path = database_path(profile, id)?;
        let database = if path.try_exists().ok()? {
            Some(open(&path)?)
        } else {
            None
        };
        let index = match &database {
            Some(db) => db
                .query_row("SELECT coalesce(max(idx),-1) FROM steps", [], |r| r.get(0))
                .ok()?,
            None => -1,
        };
        let transcript_offset = transcript_path(profile, id)
            .and_then(|path| fs::metadata(path).ok())
            .filter(|meta| meta.is_file())
            .map_or(0, |meta| meta.len());
        Some(Self {
            database,
            profile: profile.into(),
            id: id.into(),
            index,
            transcript_offset,
        })
    }

    pub(crate) fn failure(&self) -> Option<TurnStatus> {
        let fresh;
        let db = match self.database.as_ref() {
            Some(db) => db,
            None => {
                fresh = open(&database_path(&self.profile, &self.id)?)?;
                &fresh
            }
        };
        let (kind,payload):(i64,Option<Vec<u8>>)=db.query_row(
            "SELECT step_type, substr(step_payload, 1, 16384) FROM steps WHERE idx > ?1 ORDER BY idx DESC LIMIT 1",
            [self.index], |r|Ok((r.get(0)?,r.get(1)?))).optional().ok()??;
        if kind != 17 {
            return None;
        }
        let bytes = payload.unwrap_or_default();
        let error = String::from_utf8_lossy(&bytes);
        if error.contains("QUOTA_EXHAUSTED") || error.contains("RESOURCE_EXHAUSTED") {
            return Some(TurnStatus::UsageLimit {
                message: "Antigravity reported a quota limit for this request".into(),
            });
        }
        if error.contains("thinking.signature: Field required")
            || error.contains("Invalid `signature` in `thinking` block")
        {
            return Some(TurnStatus::InvalidHistory{message:"Antigravity rejected the saved thinking history. The next turn will start a fresh session.".into()});
        }
        let message = if error.contains("UNAVAILABLE") {
            "Antigravity reported that the service was unavailable. Check the service status before retrying."
        } else if error.contains("INTERNAL") {
            "Antigravity reported an internal error while generating the response. Check the CLI log for this request."
        } else {
            "Antigravity recorded an error while generating the response. Check the CLI log for this request."
        };
        Some(TurnStatus::Failed {
            message: Some(message.into()),
        })
    }
    pub(crate) fn compacted(&self) -> Option<Option<String>> {
        let path = transcript_path(&self.profile, &self.id)?;
        let mut file = fs::File::open(path).ok()?;
        let length = file.metadata().ok()?.len();
        if length <= self.transcript_offset {
            return None;
        }
        let start = self
            .transcript_offset
            .max(length.saturating_sub(256 * 1024));
        file.seek(std::io::SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.take(256 * 1024).read_to_end(&mut bytes).ok()?;
        let content = String::from_utf8_lossy(&bytes);
        let skip_partial = usize::from(start > self.transcript_offset);
        content
            .lines()
            .skip(skip_partial)
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|step| step["type"] == "CHECKPOINT")
            .last()
            .map(|step| {
                step["content"]
                    .as_str()
                    .or_else(|| step["summary"].as_str())
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(|text| {
                        text[..text.floor_char_boundary(DETAIL_BYTES.min(text.len()))].to_owned()
                    })
            })
    }
}

impl ice_provider_acp::TurnOutcome for Baseline {
    fn failure(&self) -> Option<TurnStatus> {
        self.failure()
    }

    fn compacted(&self) -> Option<Option<String>> {
        self.compacted()
    }
}

fn transcript_path(profile: &Path, id: &str) -> Option<PathBuf> {
    super::safe_path(profile).ok()?;
    let mut path = profile.to_owned();
    for component in ["brain", id, ".system_generated", "logs", "transcript.jsonl"] {
        path.push(component);
        super::safe_path(&path).ok()?;
    }
    Some(path)
}

pub(super) fn database_path(profile: &Path, id: &str) -> Option<PathBuf> {
    super::safe_path(profile).ok()?;
    let mut path = profile.to_owned();
    let filename = format!("{id}.db");
    for component in ["conversations", &filename] {
        path.push(component);
        super::safe_path(&path).ok()?;
    }
    Some(path)
}
pub(super) fn open(path: &Path) -> Option<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .ok()?;
    db.busy_timeout(Duration::from_millis(100)).ok()?;
    Some(db)
}
