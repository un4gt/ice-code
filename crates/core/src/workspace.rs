//! Directory operations for the server and desktop clients.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::runtime::resolve_path;

#[derive(Clone, Debug)]
pub struct DirectoryListing {
    pub parent: PathBuf,
    pub directories: Vec<PathBuf>,
}

/// Files under the project root, respecting repository ignore rules.
pub fn project_file_paths(root: &Path) -> io::Result<impl Iterator<Item = String> + '_> {
    fs::read_dir(root)?;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .follow_links(false)
        .filter_entry(|e| {
            !e.file_type().is_some_and(|t| t.is_dir())
                || !matches!(
                    e.file_name().to_str(),
                    Some(".git" | "node_modules" | "target")
                )
        })
        .build();
    Ok(walker.flatten().filter_map(move |entry| {
        if !entry.file_type()?.is_file() {
            return None;
        }
        let path = entry.path().strip_prefix(root).ok()?.to_str()?;
        Some(path.replace(std::path::MAIN_SEPARATOR, "/"))
    }))
}

/// Workspace-relative file names for composer references, respecting ignore files.
pub fn reference_files(root: &Path, query: &str) -> io::Result<Vec<String>> {
    let query = query.to_lowercase();
    let mut best = Vec::new();
    for path in project_file_paths(root)? {
        let lower = path.to_lowercase();
        if !lower.contains(&query) {
            continue;
        }
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        let rank = (name != query, !name.starts_with(&query), path.len(), path);
        let at = best.partition_point(|candidate| candidate < &rank);
        if at < 8 {
            best.insert(at, rank);
            best.truncate(8);
        }
    }
    Ok(best.into_iter().map(|(_, _, _, p)| p).collect())
}

/// Resolve a directory selected on this host. Canonical paths identify projects.
pub fn open_directory(path: &Path, cwd: &Path, create: bool) -> io::Result<PathBuf> {
    let path = resolve_from(path, cwd)?;
    if create {
        fs::create_dir_all(&path)?;
    }
    let directory = path.canonicalize()?;
    if !directory.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("Not a directory: {}", path.display()),
        ));
    }
    #[cfg(target_os = "windows")]
    if let Some(directory) = directory.to_str() {
        if let Some(unc) = directory.strip_prefix(r"\\?\UNC\") {
            return Ok(PathBuf::from(format!(r"\\{unc}")));
        }
        if let Some(disk) = directory.strip_prefix(r"\\?\")
            && disk.as_bytes().get(1) == Some(&b':')
        {
            return Ok(PathBuf::from(disk));
        }
    }
    Ok(directory)
}

/// A trailing separator opens a directory. Otherwise complete the final segment.
pub fn browse(partial_path: &str, cwd: &Path) -> io::Result<DirectoryListing> {
    let bare_drive = cfg!(windows)
        && partial_path.len() == 2
        && partial_path.as_bytes()[0].is_ascii_alphabetic()
        && partial_path.as_bytes()[1] == b':';
    let normalized = if bare_drive {
        std::borrow::Cow::Owned(format!("{partial_path}\\"))
    } else {
        std::borrow::Cow::Borrowed(partial_path)
    };
    let partial_path = normalized.as_ref();
    let path = resolve_from(Path::new(partial_path), cwd)?;
    let opens_directory = partial_path.ends_with('/')
        || (cfg!(windows) && partial_path.ends_with('\\'))
        || matches!(partial_path, "~" | "." | "..");
    let (parent, prefix) = if opens_directory || path.parent().is_none() {
        (path.as_path(), String::new())
    } else {
        (
            path.parent().expect("checked parent"),
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
        )
    };
    let mut directories = Vec::new();
    for entry in fs::read_dir(parent)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.to_lowercase().starts_with(&prefix)
            && (opens_directory || prefix.starts_with('.') || !name.starts_with('.'))
        {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() || (file_type.is_symlink() && entry.path().is_dir()) {
                directories.push(entry.path());
            }
        }
    }
    directories.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
    Ok(DirectoryListing {
        parent: parent.to_owned(),
        directories,
    })
}

fn resolve_from(path: &Path, cwd: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter a directory path",
        ));
    }
    if path.is_absolute() || path.starts_with("~") {
        resolve_path(path)
    } else {
        resolve_path(&cwd.join(path))
    }
}
