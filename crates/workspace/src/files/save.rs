use std::{
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

use super::{Kind, PREVIEW_LIMIT, WorkspaceFiles, path, read_preview, validate};

pub(super) fn revision(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

impl WorkspaceFiles {
    /// Replace one existing, complete UTF-8 file, never a link or an incomplete preview.
    pub fn save_text(&self, relative: &Path, expected: &str, text: &str) -> io::Result<String> {
        validate(relative, Kind::File)?;
        if text.len() > PREVIEW_LIMIT || text.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected UTF-8 text up to 1 MiB without NUL bytes",
            ));
        }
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
            Ok(revision(text))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
