use std::{
    ffi::OsStr,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use super::{Editor, Session};

mod path;
#[cfg(test)]
mod tests;

const PREVIEW_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Directory,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub struct Preview {
    /// `None` denotes data that cannot be shown as UTF-8 text.
    pub text: Option<String>,
    pub byte_len: u64,
    pub truncated: bool,
}

impl Session {
    /// List one level. An empty path selects the registered project root.
    pub fn list_project_directory(
        &self,
        project_id: &str,
        directory: &Path,
    ) -> io::Result<Vec<Entry>> {
        let root = self.project_root(project_id)?;
        validate(directory, Kind::Directory)?;
        let mut entries = path::list(&root, directory)?;
        entries.sort_unstable_by(|left, right| {
            left.kind
                .cmp(&right.kind)
                .then_with(|| left.path.file_name().cmp(&right.path.file_name()))
        });
        Ok(entries)
    }

    pub fn preview_project_file(&self, project_id: &str, path: &Path) -> io::Result<Preview> {
        let root = self.project_root(project_id)?;
        validate(path, Kind::File)?;
        let mut file = path::read(&root, path)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(PREVIEW_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        let byte_len = file.metadata()?.len().max(bytes.len() as u64);
        let truncated = bytes.len() > PREVIEW_LIMIT;
        bytes.truncate(PREVIEW_LIMIT);
        let text = if bytes.contains(&0) {
            None
        } else {
            match String::from_utf8(bytes) {
                Ok(text) => Some(text),
                Err(error) if truncated && error.utf8_error().error_len().is_none() => {
                    let valid = error.utf8_error().valid_up_to();
                    let mut bytes = error.into_bytes();
                    bytes.truncate(valid);
                    String::from_utf8(bytes).ok()
                }
                Err(_) => None,
            }
        };
        Ok(Preview {
            text,
            byte_len,
            truncated,
        })
    }

    pub fn open_project_file(
        &self,
        project_id: &str,
        path: &Path,
        editor: &Editor,
    ) -> io::Result<()> {
        let root = self.project_root(project_id)?;
        validate(path, Kind::File)?;
        path::check_file(&root, path)?;
        editor.open(&root.join(path))
    }
}

fn validate(path: &Path, kind: Kind) -> io::Result<()> {
    if path.as_os_str().is_empty() && kind == Kind::Directory {
        return Ok(());
    }
    let is_relative = !path.as_os_str().is_empty()
        && path.components().all(|part| match part {
            Component::Normal(name) => allowed_name(name),
            _ => false,
        })
        && !path
            .as_os_str()
            .as_encoded_bytes()
            .split(|byte| *byte == b'/' || (cfg!(windows) && *byte == b'\\'))
            .any(|part| part == b".");
    if is_relative {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a project-relative path without reserved components",
        ))
    }
}

fn allowed_name(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    if name.contains(&0) || name == b".git" {
        return false;
    }
    if !cfg!(windows) {
        return true;
    }
    if name.eq_ignore_ascii_case(b".git")
        || name.contains(&b':')
        || name.ends_with(b" ")
        || name.ends_with(b".")
    {
        return false;
    }
    let stem = name.split(|byte| *byte == b'.').next().unwrap_or_default();
    let stem = stem.trim_ascii_end();
    let device = [b"CON", b"PRN", b"AUX", b"NUL"]
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(*reserved));
    let serial = stem.get(..3).is_some_and(|prefix| {
        (prefix.eq_ignore_ascii_case(b"COM") || prefix.eq_ignore_ascii_case(b"LPT"))
            && matches!(
                stem.get(3..),
                Some([b'1'..=b'9'] | b"\xc2\xb9" | b"\xc2\xb2" | b"\xc2\xb3")
            )
    });
    !device
        && !serial
        && ![b"CONIN$".as_slice(), b"CONOUT$"]
            .iter()
            .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}
