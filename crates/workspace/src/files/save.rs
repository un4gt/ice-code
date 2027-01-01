use std::{
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

use super::{Kind, PREVIEW_LIMIT, WorkspaceFiles, path, read_preview, validate};

pub(super) fn revision(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

/// Half-open UTF-8 byte range in the exact (including BOM and CRLF) base revision.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextEdit {
    pub start: usize,
    pub end: usize,
    pub insert: String,
}

impl TextEdit {
    pub fn between(before: &str, after: &str) -> Self {
        let prefix = before
            .bytes()
            .zip(after.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let start = before.floor_char_boundary(prefix);
        let suffix = before[start..]
            .bytes()
            .rev()
            .zip(after[start..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let end = before.ceil_char_boundary(before.len() - suffix);
        let inserted_end = after.len() - (before.len() - end);
        Self {
            start,
            end,
            insert: after[start..inserted_end].to_owned(),
        }
    }

    fn apply(&self, mut base: String) -> io::Result<String> {
        if base.get(self.start..self.end).is_none()
            || self.insert.len() > PREVIEW_LIMIT
            || base.len() - (self.end - self.start) + self.insert.len() > PREVIEW_LIMIT
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid file edit range or size",
            ));
        }
        base.replace_range(self.start..self.end, &self.insert);
        Ok(base)
    }
}

impl WorkspaceFiles {
    /// Replace one existing, complete UTF-8 file, never a link or an incomplete preview.
    pub fn save_text(&self, relative: &Path, expected: &str, text: &str) -> io::Result<String> {
        self.replace_text(relative, expected, |_| Ok(std::borrow::Cow::Borrowed(text)))
    }

    pub fn save_edit(
        &self,
        relative: &Path,
        expected: &str,
        edit: &TextEdit,
    ) -> io::Result<String> {
        self.replace_text(relative, expected, |base| {
            edit.apply(base).map(std::borrow::Cow::Owned)
        })
    }

    fn replace_text<'a>(
        &self,
        relative: &Path,
        expected: &str,
        apply: impl FnOnce(String) -> io::Result<std::borrow::Cow<'a, str>>,
    ) -> io::Result<String> {
        validate(relative, Kind::File)?;
        let (Some(parent), Some(name)) = (relative.parent(), relative.file_name()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a file path",
            ));
        };
        // Two tabs or RPC clients can submit the same revision concurrently.
        static SAVING: Mutex<()> = Mutex::new(());
        let _guard = SAVING
            .lock()
            .map_err(|_| io::Error::other("File save lock unavailable"))?;
        path::with_parent(&self.0, parent, |directory| {
            let file = path::read(&self.0, relative)?;
            let permissions = file.metadata()?.permissions();
            let current = read_preview(file, PREVIEW_LIMIT)?;
            if current.revision.as_deref() != Some(expected) {
                return Err(io::Error::other(
                    "File changed on disk or is read-only. Copy your changes before reloading.",
                ));
            }
            let base = current
                .text
                .ok_or_else(|| io::Error::other("Missing file text"))?;
            let text = apply(base)?;
            if text.len() > PREVIEW_LIMIT || text.contains('\0') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected UTF-8 text up to 1 MiB without NUL bytes",
                ));
            }
            let mut staged = tempfile::NamedTempFile::new_in(directory)?;
            staged.write_all(text.as_bytes())?;
            staged.as_file().set_permissions(permissions)?;
            staged.as_file().sync_all()?;
            // The user may have been editing the same file in an external editor.
            if self.preview(relative)?.revision.as_deref() != Some(expected) {
                return Err(io::Error::other(
                    "File changed while saving. Copy your changes before reloading.",
                ));
            }
            staged
                .persist(directory.join(name))
                .map_err(|error| error.error)?;
            Ok(revision(&text))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn edits_respect_utf8_and_exact_disk_bytes() -> io::Result<()> {
        for (old, new) in [
            ("\u{feff}你\r\n末尾", "\u{feff}好\r\n末尾"),
            ("x😀y", "x😁y"),
            ("É", "ĉ"),
            ("", "new"),
            ("delete", ""),
            ("unchanged", "unchanged"),
        ] {
            let edit = TextEdit::between(old, new);
            assert_eq!(edit.apply(old.into())?, new);
        }
        for (start, end) in [(1, 2), (3, 0), (0, usize::MAX)] {
            let edit = TextEdit {
                start,
                end,
                insert: String::new(),
            };
            assert!(edit.apply("你".into()).is_err());
        }
        Ok(())
    }

    #[test]
    fn saves_only_the_complete_current_revision_in_this_checkout() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let files = WorkspaceFiles(ice::workspace::open_directory(
            root.path(),
            root.path(),
            false,
        )?);
        let path = Path::new("nested/测试.txt");
        fs::create_dir(files.0.join("nested"))?;
        let target = files.0.join(path);
        fs::write(&target, "before\r\n")?;
        let original = files
            .preview(path)?
            .revision
            .ok_or_else(|| io::Error::other("missing revision"))?;
        let saved = files.save_text(path, &original, "after\r\n")?;
        assert_eq!(
            files.preview(path)?.revision.as_deref(),
            Some(saved.as_str())
        );
        assert!(files.save_text(path, &original, "stale").is_err());
        assert!(files.save_text(Path::new("../other"), &saved, "").is_err());
        assert_eq!(fs::read_to_string(&target)?, "after\r\n");
        fs::write(&target, vec![b'a'; PREVIEW_LIMIT + 1])?;
        let truncated = files.preview(path)?;
        assert!(truncated.truncated && truncated.revision.is_none());
        assert!(
            files
                .save_text(path, &revision(&"a".repeat(PREVIEW_LIMIT)), "")
                .is_err()
        );
        #[cfg(unix)]
        {
            let link = files.0.join("link");
            std::os::unix::fs::symlink(&target, &link)?;
            fs::write(&target, "after\r\n")?;
            assert!(
                files
                    .save_text(Path::new("link"), &saved, "overwrite")
                    .is_err()
            );
            assert_eq!(fs::read_to_string(&target)?, "after\r\n");
        }
        Ok(())
    }
}
