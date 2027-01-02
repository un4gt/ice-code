use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
    time::SystemTime,
};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;

use super::{Candidate, History, HistoryTurn, MAX_SESSIONS, MAX_TURNS};

// Discovery is explicit and bounded, even if the provider's store also holds
// years of screenshots and transcripts belonging to other projects.
const MAX_ENTRIES: usize = 20_000;
const MAX_SCAN_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECORDS: usize = 100_000;

pub(super) fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) struct Transcript {
    pub path: PathBuf,
    pub updated_at: String,
    file: File,
    size: u64,
}

impl Transcript {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let mut options = File::options();
        options.read(true);
        #[cfg(unix)]
        {
            use rustix::fs::OFlags;
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(&path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES || fs::canonicalize(&path)? != path {
            return Err(invalid("Expected a regular session file of at most 64 MiB"));
        }
        let updated_at =
            DateTime::<Utc>::from(meta.modified()?).to_rfc3339_opts(SecondsFormat::Millis, true);
        Ok(Self {
            path,
            updated_at,
            file,
            size: meta.len(),
        })
    }

    pub fn records(&self, visit: impl FnMut(Value) -> io::Result<()>) -> io::Result<()> {
        self.read_records(false, visit)
    }

    pub fn read_records(
        &self,
        live: bool,
        mut visit: impl FnMut(Value) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut file = &self.file;
        file.rewind()?;
        let mut reader = BufReader::new(file.take(self.size));
        let mut line = Vec::new();
        for _ in 0..MAX_RECORDS {
            line.clear();
            let size = reader
                .by_ref()
                .take(MAX_LINE_BYTES + 1)
                .read_until(b'\n', &mut line)?;
            if size == 0 {
                return Ok(());
            }
            if size as u64 > MAX_LINE_BYTES {
                return Err(invalid("A session record exceeds 8 MiB"));
            }
            if !line.iter().all(u8::is_ascii_whitespace) {
                match serde_json::from_slice(&line) {
                    Ok(record) => visit(record)?,
                    // A running agent can append across the captured file boundary.
                    Err(error) if live && error.is_eof() && !line.ends_with(b"\n") => return Ok(()),
                    Err(_) => return Err(invalid("Invalid session JSONL record")),
                }
            }
        }
        Err(invalid("Too many session records"))
    }
}

pub(super) fn checkout(path: &str, roots: &[PathBuf]) -> io::Result<PathBuf> {
    let directory = Path::new(path);
    let invalid_cwd = || invalid("Session does not belong to this project");
    if !directory.is_absolute() {
        return Err(invalid_cwd());
    }
    if let Some(root) = roots.iter().find(|root| root.as_path() == directory) {
        return Ok(root.clone());
    }
    let root = roots.first().ok_or_else(invalid_cwd)?;
    let resolved = ice::workspace::open_directory(directory, root, false)?;
    roots
        .contains(&resolved)
        .then_some(resolved)
        .ok_or_else(invalid_cwd)
}

// Claude and Pi use one directory per project. Pi can also be configured
// with a flat session directory. Never descend into a subagent directory.
pub(super) fn files(
    directory: &Path,
    preferred: &[String],
    include_flat: bool,
    filename: Option<&str>,
) -> io::Result<Vec<PathBuf>> {
    let root = match fs::canonicalize(directory) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    let mut pending = vec![(true, root.clone())];
    let mut remaining = MAX_ENTRIES;
    while let Some((priority, parent)) = pending.pop() {
        if remaining == 0 {
            break;
        }
        let entries = match fs::read_dir(&parent) {
            Ok(entries) => entries,
            Err(error) if parent == root => return Err(error),
            Err(_) => continue,
        };
        for entry in entries.take(remaining) {
            remaining -= 1;
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if parent == root
                && kind.is_dir()
                && fs::canonicalize(&path).ok().as_ref() == Some(&path)
            {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let matches = preferred.iter().any(|dir| dir.eq_ignore_ascii_case(&name));
                pending.push((matches, path));
            } else if kind.is_file()
                && (include_flat || parent != root)
                && path.extension().is_some_and(|ext| ext == "jsonl")
                && filename.is_none_or(|name| entry.file_name() == name)
            {
                let modified = entry
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                found.push((priority, modified, path));
            }
        }
        if parent == root {
            // The encoding can vary with a shell's spelling of the checkout,
            // so prioritize likely matches but let the recorded cwd decide.
            pending.sort_unstable_by_key(|(priority, _)| *priority);
        }
    }
    found.sort_unstable_by(|a, b| b.cmp(a));
    Ok(found.into_iter().map(|(_, _, path)| path).collect())
}

pub(super) fn scan(
    paths: Vec<PathBuf>,
    parse: impl Fn(&Transcript) -> io::Result<(PathBuf, History, Option<String>)>,
) -> Vec<(PathBuf, Candidate)> {
    let mut remaining = MAX_SCAN_BYTES;
    let mut candidates = Vec::new();
    for path in paths {
        if remaining == 0 {
            break;
        }
        let Ok(mut transcript) = Transcript::open(path) else {
            continue;
        };
        if transcript.size > remaining {
            continue;
        }
        // A different checkout is normally rejected by the first JSONL
        // record. Count the actual bytes read, including BufReader read-ahead.
        let result = parse(&transcript);
        let read = transcript.file.stream_position().unwrap_or(transcript.size);
        remaining = remaining.saturating_sub(read);
        let Ok((cwd, history, title)) = result else {
            continue;
        };
        let Some(first) = history.turns.first() else {
            continue;
        };
        let title = title
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&first.prompt)
            .trim()
            .chars()
            .take(160)
            .collect::<String>();
        candidates.push((
            cwd,
            Candidate {
                id: history.native_id,
                title: title.split_whitespace().collect::<Vec<_>>().join(" "),
                updated_at: transcript.updated_at,
            },
        ));
        if candidates.len() >= MAX_SESSIONS {
            break;
        }
    }
    candidates
}

pub(super) fn timestamp(record: &Value, fallback: &str) -> String {
    let value = &record["timestamp"];
    value
        .as_str()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|time| time.to_utc())
        .or_else(|| {
            value
                .as_i64()
                .or_else(|| record["message"]["timestamp"].as_i64())
                .and_then(DateTime::from_timestamp_millis)
        })
        .map(|time| time.to_rfc3339_opts(SecondsFormat::Millis, true))
        .unwrap_or_else(|| fallback.to_owned())
}

pub(super) fn text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Default)]
pub(super) struct Conversation {
    turns: VecDeque<HistoryTurn>,
    omitted: usize,
}

impl Conversation {
    pub fn push(&mut self, user: bool, text: String, created_at: String) {
        if text.trim().is_empty() {
            return;
        }
        if user {
            if self.turns.len() == MAX_TURNS {
                self.turns.remove(1);
                self.omitted += 1;
            }
            self.turns.push_back(HistoryTurn {
                // A message ID is not a native provider turn ID.
                id: None,
                prompt: text,
                response: String::new(),
                created_at,
            });
        } else if let Some(last) = self.turns.back_mut() {
            if !last.response.is_empty() {
                last.response.push_str("\n\n");
            }
            last.response.push_str(&text);
        }
    }

    pub fn finish(self, native_id: String, model: Option<String>) -> io::Result<History> {
        if self.turns.is_empty() {
            return Err(invalid("No visible user messages in this session"));
        }
        Ok(History {
            native_id,
            model,
            turns: self.turns.into(),
            omitted: self.omitted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_retains_the_first_and_latest_turns_and_reports_omissions() -> io::Result<()> {
        let mut conversation = Conversation::default();
        for index in 0..MAX_TURNS + 3 {
            conversation.push(true, index.to_string(), String::new());
            conversation.push(false, format!("reply {index}"), String::new());
        }
        let history = conversation.finish("session".into(), None)?;
        assert_eq!(history.omitted, 3);
        assert_eq!(history.turns.len(), MAX_TURNS);
        assert_eq!(history.turns[0].prompt, "0");
        assert_eq!(history.turns[1].response, "reply 4");
        assert_eq!(
            history.turns[MAX_TURNS - 1].prompt,
            (MAX_TURNS + 2).to_string()
        );
        Ok(())
    }
}
