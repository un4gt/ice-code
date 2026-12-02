use std::{
    ffi::OsStr,
    fs::File,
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

/// Validated relative file operations within a single local checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceFiles(pub PathBuf);

impl WorkspaceFiles {
    pub fn list_directory(&self, directory: &Path) -> io::Result<Vec<Entry>> {
        validate(directory, Kind::Directory)?;
        let mut entries = path::list(&self.0, directory)?;
        sort_entries(&mut entries);
        Ok(entries)
    }

    pub fn preview(&self, path: &Path) -> io::Result<Preview> {
        validate(path, Kind::File)?;
        read_preview(path::read(&self.0, path)?, PREVIEW_LIMIT)
    }

    pub fn open(&self, path: &Path, editor: &Editor) -> io::Result<()> {
        validate(path, Kind::File)?;
        path::check_file(&self.0, path)?;
        editor.open(&self.0.join(path))
    }
}

/// File browsing initiated by the desktop user. A checkout can contain links to
/// local build caches. Service and agent reads use the restricted WorkspaceFiles API.
pub struct DesktopFiles(pub PathBuf);

impl DesktopFiles {
    pub fn list_directory(&self, directory: &Path) -> io::Result<Vec<Entry>> {
        validate(directory, Kind::Directory)?;
        let mut entries = Vec::new();
        for child in std::fs::read_dir(self.0.join(directory))? {
            let child = child?;
            let name = child.file_name();
            if !allowed_name(&name) {
                continue;
            }
            let Ok(metadata) = std::fs::metadata(child.path()) else {
                // A dangling link or an inaccessible child does not hide its siblings.
                continue;
            };
            let kind = if metadata.is_dir() {
                Kind::Directory
            } else if metadata.is_file() {
                Kind::File
            } else {
                continue;
            };
            entries.push(Entry {
                path: directory.join(name),
                kind,
            });
        }
        sort_entries(&mut entries);
        Ok(entries)
    }

    pub fn preview(&self, relative: &Path) -> io::Result<Preview> {
        validate(relative, Kind::File)?;
        let resolved = self.0.join(relative).canonicalize()?;
        read_preview(path::read_selected(&resolved)?, PREVIEW_LIMIT)
    }

    pub fn entry_path(&self, relative: &Path) -> io::Result<PathBuf> {
        validate(relative, Kind::File)?;
        let path = self.0.join(relative);
        let metadata = path.metadata()?;
        if metadata.is_file() || metadata.is_dir() {
            Ok(path)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a file or folder",
            ))
        }
    }
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_unstable_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.path.file_name().cmp(&right.path.file_name()))
    });
}

impl Session {
    pub fn project_files(&self, project_id: &str) -> io::Result<WorkspaceFiles> {
        self.project_root(project_id).map(WorkspaceFiles)
    }

    pub fn checkout_files(
        &self,
        project_id: &str,
        checkout: Option<&Path>,
    ) -> io::Result<WorkspaceFiles> {
        match checkout {
            Some(root) => Ok(WorkspaceFiles(root.to_owned())),
            None => self.project_files(project_id),
        }
    }

    pub fn list_project_directory(
        &self,
        project_id: &str,
        directory: &Path,
    ) -> io::Result<Vec<Entry>> {
        self.project_files(project_id)?.list_directory(directory)
    }
    pub fn preview_project_file(&self, project_id: &str, path: &Path) -> io::Result<Preview> {
        self.project_files(project_id)?.preview(path)
    }
    pub fn open_project_file(
        &self,
        project_id: &str,
        path: &Path,
        editor: &Editor,
    ) -> io::Result<()> {
        self.project_files(project_id)?.open(path, editor)
    }
}

fn read_preview(mut file: File, limit: usize) -> io::Result<Preview> {
    let mut bytes = Vec::new();
    (&mut file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
    let byte_len = file.metadata()?.len().max(bytes.len() as u64);
    let truncated = bytes.len() > limit;
    bytes.truncate(limit);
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

#[cfg(target_os = "windows")]
pub(crate) fn read_for_side_chat(root: &Path, relative: &Path) -> io::Result<String> {
    const MAX_BYTES: usize = 16 * 1024;
    const MAX_ENTRIES: usize = 80;
    validate(relative, Kind::Directory)?;
    if !relative.as_os_str().is_empty() {
        match path::read(root, relative) {
            Ok(file) => {
                let preview = read_preview(file, MAX_BYTES)?;
                let mut text = preview.text.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "Expected a UTF-8 text file")
                })?;
                if preview.truncated {
                    text.push_str("\n[Content truncated]");
                }
                return Ok(text);
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => (),
            Err(error) => return Err(error),
        }
    }
    let entries = path::list_bounded(root, relative, MAX_ENTRIES + 1)?;
    let truncated = entries.len() > MAX_ENTRIES;
    let mut lines: Vec<_> = entries
        .into_iter()
        .take(MAX_ENTRIES)
        .filter_map(|entry| {
            let name = entry.path.file_name()?.to_string_lossy();
            let suffix = if entry.kind == Kind::Directory {
                "/"
            } else {
                ""
            };
            Some(format!("{name}{suffix}"))
        })
        .collect();
    lines.sort_unstable();
    if truncated {
        lines.push("[More entries omitted]".into());
    }
    Ok(lines.join("\n"))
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
