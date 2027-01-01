use super::Component;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use time::{Date, OffsetDateTime, format_description::well_known::Iso8601};

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_FILES: usize = 8;
const OVERSIZED_EVENT: &[u8] = b"WARN ice: skipped a log event larger than the file size limit\n";

/// Runs on the non-blocking appender's worker, never on the UI thread.
pub(super) struct LogFile {
    directory: PathBuf,
    name: &'static str,
    lock: fs::File,
}

impl LogFile {
    pub(super) fn open(userdata: &Path, component: Component) -> io::Result<Self> {
        let directory = component.directory(userdata);
        fs::create_dir_all(&directory)?;
        // The lock must survive renames and stay outside the log rotation set.
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.with_extension("lock"))?;
        let log = Self {
            directory,
            name: component.name(),
            lock,
        };
        // Check access before installing the subscriber so init can fall back to stderr.
        log.append(&[])?;
        Ok(log)
    }

    fn append(&self, event: &[u8]) -> io::Result<()> {
        self.lock.lock()?;
        let result = self.append_locked(event);
        self.lock.unlock()?;
        result
    }

    fn append_locked(&self, event: &[u8]) -> io::Result<()> {
        let now = OffsetDateTime::now_utc();
        let stem = format!("{}.{}", self.name, now.date());
        let path = self.directory.join(format!("{stem}.log"));
        // Another process may have filled or renamed the file since our last write.
        // Check and append through the same handle, then close it before unlocking.
        match fs::OpenOptions::new().append(true).open(&path) {
            Ok(mut file) => {
                let metadata = file.metadata()?;
                if event.len() as u64 <= MAX_FILE_BYTES.saturating_sub(metadata.len()) {
                    return file.write_all(event);
                }
                drop(file);
                let archive = if metadata.created().is_ok() {
                    self.archive_path(&stem, now.unix_timestamp_nanos())?
                } else {
                    // Preserve the single backup used on filesystems without birth times.
                    self.directory.join(format!("previous.{}.log", self.name))
                };
                fs::rename(&path, archive)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.prune_archives()?;
        fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(path)?
            .write_all(event)
    }

    fn archive_path(&self, stem: &str, mut stamp: i128) -> io::Result<PathBuf> {
        loop {
            let path = self.directory.join(format!("{stem}.{stamp}.log"));
            if !path.try_exists()? {
                return Ok(path);
            }
            stamp += 1;
        }
    }

    // Only scan when creating a new file. Reserve one slot for the active log.
    fn prune_archives(&self) -> io::Result<()> {
        let prefix = format!("{}.", self.name);
        let previous = format!("previous.{}.log", self.name);
        let mut keep = MAX_FILES - 1;
        let mut archives = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let filename = entry.file_name();
            let Some(filename) = filename.to_str() else {
                continue;
            };
            if filename == previous {
                keep -= 1;
            } else if let Some(order) = archive_order(filename, &prefix) {
                archives.push((order, entry.path()));
            }
        }
        archives.sort_unstable();
        for (_, path) in archives.into_iter().rev().skip(keep) {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

// A daily log follows all timestamped archives from the same day. Only accept
// names the logger itself generates, since these files are eligible for deletion.
fn archive_order(filename: &str, prefix: &str) -> Option<(Date, i128)> {
    let suffix = filename.strip_prefix(prefix)?.strip_suffix(".log")?;
    let (day, stamp) = match suffix.split_once('.') {
        Some((day, stamp)) => (day, stamp.parse().ok()?),
        None => (suffix, i128::MAX),
    };
    let date = Date::parse(day, &Iso8601::DATE).ok()?;
    (date.to_string() == day).then_some((date, stamp))
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let event = if buf.len() as u64 > MAX_FILE_BYTES {
            OVERSIZED_EVENT
        } else {
            buf
        };
        self.append(event)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        // Each append writes directly to an unbuffered file.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::LogLevel;

    #[test]
    fn independent_writers_follow_rotation_without_losing_events() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let directory = Component::Cli.directory(data.path());
        let mut first = LogFile::open(data.path(), Component::Cli)?;
        let mut second = LogFile::open(data.path(), Component::Cli)?;
        first.write_all(b"A")?;
        second.write_all(b"B")?;
        first.write_all(&vec![b'x'; MAX_FILE_BYTES as usize - 2])?;
        second.write_all(b"C")?;
        first.write_all(b"D")?;
        first.flush()?;
        second.flush()?;

        let today = OffsetDateTime::now_utc().date();
        let current = directory.join(format!("cli.{today}.log"));
        let mut sizes = Vec::new();
        for entry in fs::read_dir(&directory)? {
            sizes.push(entry?.metadata()?.len());
        }
        sizes.sort_unstable();
        assert_eq!(sizes, [2, MAX_FILE_BYTES]);
        assert_eq!(fs::read(current)?, b"CD");
        Ok(())
    }

    #[test]
    fn pruning_keeps_the_latest_logs_and_leaves_unrelated_files_alone() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let directory = Component::Cli.directory(data.path());
        fs::create_dir_all(&directory)?;
        for day in 1..=MAX_FILES {
            fs::write(directory.join(format!("cli.2020-01-{day:02}.log")), b"old")?;
        }
        let unrelated = [
            "cli.2019-01-01.notes.log",
            "cli.20190102.log",
            "server.2019-01-01.log",
        ];
        for name in unrelated {
            fs::write(directory.join(name), b"keep")?;
        }
        fs::write(directory.join("cli.2020-01-02.123.log"), b"archive")?;
        let _log = LogFile::open(data.path(), Component::Cli)?;
        assert!(!directory.join("cli.2020-01-01.log").try_exists()?);
        assert!(!directory.join("cli.2020-01-02.123.log").try_exists()?);
        assert!(directory.join("cli.2020-01-02.log").try_exists()?);
        for name in unrelated {
            assert_eq!(fs::read(directory.join(name))?, b"keep");
        }
        assert_eq!(
            fs::read_dir(&directory)?.count(),
            MAX_FILES + unrelated.len()
        );
        Ok(())
    }

    #[test]
    fn rotation_accounts_for_previous_runs_and_keeps_the_latest_event() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let component = Component::Desktop(LogLevel::Info);
        let directory = component.directory(data.path());
        let mut log = LogFile::open(data.path(), component)?;
        log.write_all(b"first run\n")?;
        drop(log);
        let today = OffsetDateTime::now_utc().date();
        let current = directory.join(format!("desktop.{today}.log"));
        fs::OpenOptions::new()
            .write(true)
            .open(&current)?
            .set_len(MAX_FILE_BYTES - 1)?;

        let mut log = LogFile::open(data.path(), component)?;
        log.write_all(b"new run\n")?;
        log.flush()?;
        assert_eq!(fs::read(&current)?, b"new run\n");
        assert_eq!(fs::read_dir(&directory)?.count(), 2);
        Ok(())
    }

    #[test]
    fn rotation_bounds_archives_and_skips_oversized_events() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let component = Component::Server;
        let directory = component.directory(data.path());
        let mut log = LogFile::open(data.path(), component)?;
        let today = OffsetDateTime::now_utc().date();
        let current = directory.join(format!("server.{today}.log"));
        for _ in 0..MAX_FILES + 2 {
            fs::OpenOptions::new()
                .write(true)
                .open(&current)?
                .set_len(MAX_FILE_BYTES)?;
            log.write_all(b"next\n")?;
        }
        log.write_all(&vec![b'x'; MAX_FILE_BYTES as usize + 1])?;
        log.write_all(b"last\n")?;
        log.flush()?;
        let expected = if current.metadata()?.created().is_ok() {
            MAX_FILES
        } else {
            2
        };
        assert_eq!(fs::read_dir(&directory)?.count(), expected);
        assert_eq!(
            fs::read(&current)?,
            [b"next\n", OVERSIZED_EVENT, b"last\n"].concat()
        );
        Ok(())
    }
}
