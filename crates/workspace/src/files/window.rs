use super::{Kind, PREVIEW_LIMIT, Preview, WorkspaceFiles, path, read_preview, validate};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{File, Metadata},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};

const WINDOW_BYTES: usize = 64 * 1024;
const LINE_BYTES: usize = 16 * 1024;
const STRIDE: usize = 256;
const MAX_SCAN: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRequest {
    pub anchor_line: usize,
    pub before: usize,
    pub after: usize,
}

/// Logical lines are one-based and inclusive. A window version is only a read
/// cache key. It cannot be used in place of a complete file revision for writes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineWindow {
    pub first: usize,
    pub last: usize,
    pub more_after: bool,
    pub version: String,
    pub editable: bool,
    pub clipped: bool,
}

fn version(path: &Path, meta: &Metadata) -> io::Result<String> {
    let mut hash = blake3::Hasher::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(&meta.len().to_le_bytes());
    hash.update(format!("{:?} {:?}", meta.modified()?, meta.created().ok()).as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hash.update(&meta.dev().to_le_bytes());
        hash.update(&meta.ino().to_le_bytes());
        hash.update(&meta.ctime_nsec().to_le_bytes());
    }
    Ok(hash.finalize().to_hex().to_string())
}

// Store only offsets, never file contents or handles. Keep I/O outside this lock.
#[derive(Default)]
struct Index {
    version: String,
    offsets: BTreeMap<usize, u64>,
}

static INDICES: Mutex<VecDeque<Index>> = Mutex::new(VecDeque::new());

impl Index {
    fn nearest(version: &str, line: usize) -> (usize, u64) {
        let Ok(indices) = INDICES.lock() else {
            return (1, 0);
        };
        indices
            .iter()
            .find(|i| i.version == version)
            .and_then(|i| i.offsets.range(..=line).next_back())
            .map_or((1, 0), |(&line, &offset)| (line, offset))
    }

    fn remember(self) {
        if self.offsets.is_empty() {
            return;
        }
        let Ok(mut indices) = INDICES.lock() else {
            return;
        };
        let mut entry = indices
            .iter()
            .position(|i| i.version == self.version)
            .and_then(|pos| indices.remove(pos))
            .unwrap_or_else(|| Index {
                version: self.version,
                ..Index::default()
            });
        entry.offsets.extend(self.offsets);
        while entry.offsets.len() > 4096 {
            entry.offsets.pop_first();
        }
        indices.push_front(entry);
        indices.truncate(16);
    }
}

impl WorkspaceFiles {
    pub fn preview_window(
        &self,
        relative: &Path,
        window: Option<WindowRequest>,
        expected: Option<&str>,
    ) -> io::Result<(Preview, Option<LineWindow>)> {
        validate(relative, Kind::File)?;
        let file = path::read(&self.0, relative)?;
        let meta = file.metadata()?;
        let path = self.0.join(relative);
        let stamp = version(&path, &meta)?;
        let changed =
            || io::Error::other("File changed while reading. Reopen the file before editing.");
        if expected.is_some_and(|old| old != stamp) {
            return Err(changed());
        }
        let result = if let Some(request) = window
            && meta.len() > WINDOW_BYTES as u64
        {
            read_window(&file, request, &meta, stamp.clone())?
        } else {
            (read_preview(file.try_clone()?, PREVIEW_LIMIT)?, None)
        };
        if version(&path, &file.metadata()?)? != stamp {
            return Err(changed());
        }
        Ok(result)
    }
}

struct Row {
    body: Vec<u8>,
    clipped: bool,
    newline: bool,
}

// Keep memory bounded even if the file is a single unterminated line.
fn row(reader: &mut impl BufRead, retain: bool) -> io::Result<Row> {
    let mut result = Row {
        body: Vec::new(),
        clipped: false,
        newline: false,
    };
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        let end = chunk
            .iter()
            .position(|b| matches!(b, b'\n' | b'\r'))
            .unwrap_or(chunk.len());
        let delimiter = chunk.get(end).copied();
        if retain {
            let count = end.min(LINE_BYTES - result.body.len());
            result.body.extend_from_slice(&chunk[..count]);
            result.clipped |= count < end;
        }
        reader.consume(end + usize::from(delimiter.is_some()));
        if let Some(delimiter) = delimiter {
            if delimiter == b'\r' && reader.fill_buf()?.first() == Some(&b'\n') {
                reader.consume(1);
            }
            result.newline = true;
            break;
        }
    }
    Ok(result)
}

fn read_window(
    mut file: &File,
    request: WindowRequest,
    meta: &Metadata,
    stamp: String,
) -> io::Result<(Preview, Option<LineWindow>)> {
    let anchor = request.anchor_line.max(1);
    let start = anchor.saturating_sub(request.before.min(512)).max(1);
    let end = anchor.saturating_add(request.after.min(512));
    let (mut number, offset) = Index::nearest(&stamp, start);
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file.take(MAX_SCAN));
    let mut index = Index {
        version: stamp.clone(),
        ..Index::default()
    };
    let mut rows = VecDeque::<(usize, Row)>::new();
    let mut bytes = 0;
    let more_after;
    loop {
        let position = offset + MAX_SCAN - reader.get_ref().limit() - reader.buffer().len() as u64;
        if number > 1 && (number - 1).is_multiple_of(STRIDE) && index.offsets.len() < 4096 {
            index.offsets.insert(number, position);
        }
        let mut line = row(&mut reader, number >= start)?;
        if reader.get_ref().limit() == 0
            && reader.buffer().is_empty()
            && offset + MAX_SCAN < meta.len()
        {
            return Err(io::Error::other("File location exceeds the scan limit"));
        }
        // If the requested location was beyond EOF, return the actual last line.
        if number < start && !line.newline && position < meta.len() {
            file.seek(SeekFrom::Start(position))?;
            line = row(&mut BufReader::new(file.take(MAX_SCAN)), true)?;
        }
        let newline = line.newline;
        if number >= start || !newline {
            let size = line.body.len() + 1 + usize::from(line.clipped) * 3;
            if number > anchor && bytes + size > WINDOW_BYTES {
                more_after = true;
                break;
            }
            // Reserve room after the target. Without this, long rows can fill
            // the entire response before the anchor and scrolling stalls.
            let budget = if number < anchor {
                WINDOW_BYTES / 2
            } else {
                WINDOW_BYTES
            };
            while bytes + size > budget
                && let Some((_, old)) = rows.pop_front()
            {
                bytes -= old.body.len() + 1 + usize::from(old.clipped) * 3;
            }
            bytes += size;
            rows.push_back((number, line));
        }
        if !newline || number >= end {
            more_after = newline;
            break;
        }
        number += 1;
    }
    index.remember();
    let first = rows.front().map_or(number, |r| r.0);
    let last = rows.back().map_or(number, |r| r.0);
    let clipped = rows.iter().any(|(_, r)| r.clipped);
    let mut text = String::with_capacity(bytes);
    for (n, line) in rows {
        if n > first {
            text.push('\n');
        }
        let value = match std::str::from_utf8(&line.body) {
            Ok(s) if !s.contains('\0') => s,
            Err(e) if line.clipped && e.error_len().is_none() && !line.body.contains(&0) => {
                std::str::from_utf8(&line.body[..e.valid_up_to()]).map_err(io::Error::other)?
            }
            _ => {
                return Ok((
                    Preview {
                        text: None,
                        byte_len: meta.len(),
                        truncated: true,
                        revision: None,
                    },
                    None,
                ));
            }
        };
        text.push_str(value);
        if line.clipped {
            text.push('…');
        }
    }
    let window = LineWindow {
        first,
        last,
        more_after,
        version: stamp,
        clipped,
        editable: !clipped && !meta.permissions().readonly() && meta.len() <= PREVIEW_LIMIT as u64,
    };
    Ok((
        Preview {
            text: Some(text),
            byte_len: meta.len(),
            truncated: true,
            revision: None,
        },
        Some(window),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_jump_indexes_lines_past_preview_and_rejects_stale_windows() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = ice::workspace::open_directory(temp.path(), temp.path(), false)?;
        let files = WorkspaceFiles(root);
        let path = Path::new("test.txt");
        let text = (1..=20_000)
            .map(|i| format!("{i} {}\r\n", "测试".repeat(12)))
            .collect::<String>();
        std::fs::write(files.0.join(path), text)?;
        let request = WindowRequest {
            anchor_line: 19_000,
            before: 60,
            after: 60,
        };
        let (preview, window) = files.preview_window(path, Some(request), None)?;
        assert!(preview.truncated && preview.revision.is_none());
        let window = window.ok_or_else(|| io::Error::other("missing window"))?;
        assert_eq!((window.first, window.last), (18_940, 19_060));
        assert!(!window.editable && window.more_after);
        let text = preview
            .text
            .ok_or_else(|| io::Error::other("missing text"))?;
        assert!(text.len() <= WINDOW_BYTES);
        assert!(
            text.lines()
                .nth(60)
                .is_some_and(|line| line.starts_with("19000 "))
        );
        assert!(Index::nearest(&window.version, window.first).1 > PREVIEW_LIMIT as u64);
        let (repeat, _) = files.preview_window(path, Some(request), Some(&window.version))?;
        assert_eq!(repeat.text.as_ref(), Some(&text));
        std::fs::write(files.0.join(path), "external change")?;
        assert!(
            files
                .preview_window(path, None, Some(&window.version))
                .is_err()
        );
        Ok(())
    }
}
