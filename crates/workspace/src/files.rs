use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use ice::editors::Editor;

mod path;
mod save;
mod window;
pub use save::TextEdit;
pub use window::{LineWindow, WindowRequest};

pub const PREVIEW_LIMIT: usize = 1024 * 1024;

pub fn image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "bmp" | "gif" | "ico" | "jpg" | "jpeg" | "png" | "svg" | "webp"
            )
        })
}

/// A single image directly inside a provider's trusted conversation directory.
#[derive(Clone)]
pub struct ThreadImage {
    directory: PathBuf,
    name: PathBuf,
}

impl ThreadImage {
    pub fn resolve(directories: &[PathBuf], path: &Path) -> Option<Self> {
        if !path.is_absolute() || !image_path(path) {
            return None;
        }
        let parent = path.parent()?;
        let directory = directories.iter().find(|dir| dir.as_path() == parent)?;
        let name = path.file_name()?.to_str()?;
        if name.starts_with('.') || !crate::attachments::valid_name(name) {
            return None;
        }
        validate(Path::new(name), Kind::File).ok()?;
        Some(Self {
            directory: directory.clone(),
            name: name.into(),
        })
    }

    pub fn open(&self) -> io::Result<File> {
        // Verify the directory and leaf on every open, including after a URL was issued.
        path::read(&self.directory, &self.name)
    }
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Directory,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    /// `None` denotes data that cannot be shown as UTF-8 text.
    pub text: Option<String>,
    pub byte_len: u64,
    pub truncated: bool,
    /// The exact bytes the editor may replace. Absent for read-only previews.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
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

// A Cargo checkout can mount its build output outside the project. Callers
// still need to check containment within the mount before reading a file.
pub(crate) fn cargo_target(root: &Path) -> Option<PathBuf> {
    let target = root.join("target");
    (root.join("Cargo.toml").is_file() && target.join(".rustc_info.json").is_file())
        .then_some(target)
}

/// Local desktop file access. Service and agent reads use the restricted
/// WorkspaceFiles API.
pub struct DesktopFiles(pub PathBuf);

impl DesktopFiles {
    /// Automatically loaded previews must not follow arbitrary checkout links.
    /// mbx v1 names each checkout's target after its absolute workspace path.
    pub fn open_mbx_output(&self, path: &Path) -> io::Result<File> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let relative = if path.is_absolute() {
            path.strip_prefix(&self.0).map_err(|_| denied())?
        } else {
            path
        };
        let relative = relative.strip_prefix(".").unwrap_or(relative);
        let output = relative.strip_prefix("target").map_err(|_| denied())?;
        validate(output, Kind::File)?;

        let root = ice::workspace::open_directory(&self.0, &self.0, false)?;
        let target = cargo_target(&root).ok_or_else(denied)?;
        let target = ice::workspace::open_directory(&target, &root, false)?;
        let key = blake3::hash(root.to_string_lossy().as_bytes()).to_hex();
        if !target.ends_with(Path::new("v1").join(key.as_str())) {
            return Err(denied());
        }
        // Open relative to the verified cache, rejecting any further links.
        path::read(&target, output)
    }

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
        if let Ok(file) = path::read(&self.0, relative) {
            return read_preview(file, PREVIEW_LIMIT);
        }
        // Desktop can display selected links, but must not replace their targets.
        let resolved = self.0.join(relative).canonicalize()?;
        let mut preview = read_preview(path::read_selected(&resolved)?, PREVIEW_LIMIT)?;
        preview.revision = None;
        Ok(preview)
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

fn read_preview(mut file: File, limit: usize) -> io::Result<Preview> {
    let mut bytes = Vec::new();
    (&mut file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
    let metadata = file.metadata()?;
    let byte_len = metadata.len().max(bytes.len() as u64);
    let truncated = bytes.len() > limit || byte_len > bytes.len() as u64;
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
    let revision = text
        .as_deref()
        .filter(|_| !truncated && !metadata.permissions().readonly())
        .map(save::revision);
    Ok(Preview {
        text,
        byte_len,
        truncated,
        revision,
    })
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
