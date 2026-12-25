use std::{
    collections::HashSet,
    io,
    path::{Component, Path, PathBuf},
};

use git2::{
    Delta, Diff, DiffDelta, DiffFile, DiffFindOptions, DiffOptions, ErrorCode, FileMode, Odb, Oid,
    Patch, Repository, Tree,
};

use super::git_repository;

pub mod history;
mod ignore;
pub use self::ignore::IgnoreRules;

pub const MAX_FILES: usize = 500;
const MAX_RENAME_CANDIDATES: usize = 200;
const MAX_RENAME_BYTES: u64 = 32 * 1024 * 1024;
const MAX_REVERSION_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_INPUT_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_PATCH_BYTES: usize = 1024 * 1024;
const MAX_LINE_BYTES: usize = 8 * 1024;
const MAX_PATCH_LINES: usize = 5_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Changes,
    Uncommitted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    Untracked,
    TypeChanged,
    Unreadable,
    Conflicted,
}

#[derive(Clone, Debug)]
pub struct FileChange {
    status: FileStatus,
    old_path: Option<Vec<u8>>,
    new_path: Option<Vec<u8>>,
}

impl FileChange {
    pub fn status(&self) -> FileStatus {
        self.status
    }

    /// Git's original bytes, relative to the repository worktree.
    pub fn old_path(&self) -> Option<&[u8]> {
        self.old_path.as_deref()
    }

    /// Git's original bytes, relative to the repository worktree.
    pub fn new_path(&self) -> Option<&[u8]> {
        self.new_path.as_deref()
    }
}

#[derive(Debug)]
pub struct FileList {
    checkout: Checkout,
    pub(crate) incremental: bool,
    project_id: String,
    base: Base,
    files: Vec<FileChange>,
    pub truncated: bool,
    pub rename_detection_limited: bool,
    pub worktree_verification_limited: bool,
}

impl FileList {
    pub fn base_label(&self) -> &str {
        &self.base.label
    }

    pub fn base_commit(&self) -> Option<Oid> {
        self.base.commit
    }

    pub fn files(&self) -> &[FileChange] {
        &self.files
    }

    /// Resolve a current worktree entry only if it belongs to the opened project.
    pub fn working_file(&self, index: usize) -> Option<PathBuf> {
        let file = self.files.get(index)?;
        if matches!(file.status(), FileStatus::Deleted | FileStatus::Unreadable) {
            return None;
        }
        let relative = self.checkout.project_file(file.new_path()?)?;
        Some(self.checkout.project_root.join(relative))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum PatchKind {
    Text { added: usize, removed: usize },
    Binary,
    Metadata,
    TooLarge,
}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct FilePatch {
    pub kind: PatchKind,
    pub contents: String,
    pub truncated: bool,
    #[serde(skip)]
    pub project_path: Option<PathBuf>,
}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct TurnFile {
    pub path: String,
    pub patch: FilePatch,
}

/// A Codex turn diff is independent of the worktree and can be shown after a branch change.
pub fn turn_files(contents: &str) -> io::Result<Vec<TurnFile>> {
    let diff = Diff::from_buffer(contents.as_bytes()).map_err(io::Error::other)?;
    parse_turn(&diff)
}

fn parse_turn(diff: &Diff<'_>) -> io::Result<Vec<TurnFile>> {
    diff.deltas()
        .enumerate()
        .take(MAX_FILES)
        .map(|(index, delta)| {
            let path = delta
                .new_file()
                .path_bytes()
                .or_else(|| delta.old_file().path_bytes())
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                .unwrap_or_else(|| "Changed file".to_owned());
            let mut patch = FilePatch {
                kind: PatchKind::Metadata,
                contents: String::new(),
                truncated: false,
                project_path: None,
            };
            if delta.old_file().is_binary() || delta.new_file().is_binary() {
                patch.kind = PatchKind::Binary;
            } else if let Some(mut source) =
                Patch::from_diff(diff, index).map_err(io::Error::other)?
            {
                if source.num_hunks() != 0 {
                    let (_, added, removed) = source.line_stats().map_err(io::Error::other)?;
                    patch.kind = PatchKind::Text { added, removed };
                }
                let buffer = source.to_buf().map_err(io::Error::other)?;
                (patch.contents, patch.truncated) = bounded_patch(&buffer);
            }
            Ok(TurnFile { path, patch })
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Checkout {
    project_root: PathBuf,
    worktree: PathBuf,
    git_dir: PathBuf,
    head_ref: Option<Vec<u8>>,
    head: Option<Oid>,
    index: Option<(u64, std::time::SystemTime)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Base {
    pub label: String,
    pub commit: Option<Oid>,
}

impl super::files::WorkspaceFiles {
    pub fn diff_files(&self, project_id: &str, scope: Scope) -> io::Result<FileList> {
        read_files(&self.0, project_id, scope)
    }

    pub fn diff_patch(
        &self,
        project_id: &str,
        list: &FileList,
        file: usize,
    ) -> io::Result<FilePatch> {
        let mut patch = read_patch(&self.0, project_id, list, file)?;
        patch.project_path = patch.project_path.filter(|path| self.preview(path).is_ok());
        Ok(patch)
    }
}

impl Checkout {
    pub(crate) fn read(repo: &Repository, project_root: &Path) -> io::Result<Self> {
        let worktree = repo.workdir().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Repository has no working tree",
            )
        })?;
        let head_ref = repo
            .find_reference("HEAD")
            .map_err(io::Error::other)?
            .symbolic_target_bytes()
            .map(<[u8]>::to_vec);
        let head = match repo.head() {
            Ok(head) => Some(head.peel_to_commit().map_err(io::Error::other)?.id()),
            Err(error) if error.code() == ErrorCode::UnbornBranch => None,
            Err(error) => return Err(io::Error::other(error)),
        };
        let index = match repo.path().join("index").metadata() {
            Ok(info) => Some((info.len(), info.modified()?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            project_root: project_root.canonicalize()?,
            worktree: worktree.canonicalize()?,
            git_dir: repo.path().canonicalize()?,
            head_ref,
            head,
            index,
        })
    }

    fn project_file(&self, path: &[u8]) -> Option<PathBuf> {
        let path = self.worktree.join(native_path(path)?);
        let relative = path.strip_prefix(&self.project_root).ok()?;
        Some(relative.to_owned())
    }
}

impl Base {
    pub fn select(repo: &Repository, head: Option<Oid>, scope: Scope) -> io::Result<Self> {
        let Some(head) = head else {
            return Ok(Self {
                label: "Empty tree".into(),
                commit: None,
            });
        };
        if scope == Scope::Changes {
            for (label, name) in [
                ("main", "refs/heads/main"),
                ("main", "refs/remotes/origin/main"),
                ("origin/HEAD", "refs/remotes/origin/HEAD"),
                ("master", "refs/heads/master"),
                ("master", "refs/remotes/origin/master"),
            ] {
                let reference = match repo.find_reference(name) {
                    Ok(reference) => reference,
                    Err(error) if error.code() == ErrorCode::NotFound => continue,
                    Err(error) => return Err(io::Error::other(error)),
                };
                let target = match reference.peel_to_commit() {
                    Ok(commit) => commit.id(),
                    Err(error) if error.code() == ErrorCode::NotFound => continue,
                    Err(error) => return Err(io::Error::other(error)),
                };
                let commit = match repo.merge_base(target, head) {
                    Ok(commit) => commit,
                    Err(error) if error.code() == ErrorCode::NotFound => continue,
                    Err(error) => return Err(io::Error::other(error)),
                };
                let label = reference
                    .symbolic_target_bytes()
                    .and_then(|target| target.strip_prefix(b"refs/remotes/origin/"))
                    .map_or_else(
                        || label.to_owned(),
                        |name| String::from_utf8_lossy(name).into(),
                    );
                return Ok(Self {
                    label,
                    commit: Some(commit),
                });
            }
        }
        Ok(Self {
            label: "HEAD".into(),
            commit: Some(head),
        })
    }

    pub fn tree<'repo>(&self, repo: &'repo Repository) -> io::Result<Option<Tree<'repo>>> {
        self.commit
            .map(|id| repo.find_commit(id)?.tree())
            .transpose()
            .map_err(io::Error::other)
    }
}

fn read_files(project_root: &Path, project_id: &str, scope: Scope) -> io::Result<FileList> {
    read_files_for_edits(project_root, project_id, scope, None)
}

/// New files are independent only when the last diff had no rename sources.
/// An empty pathspec requests a complete comparison.
pub(crate) fn edit_paths<'a>(
    tree: Option<&Tree<'_>>,
    edits: Option<&'a [String]>,
    allow_additions: bool,
) -> Vec<&'a [u8]> {
    let Some(edits) = edits else {
        return Vec::new();
    };
    let mut paths = Vec::with_capacity(edits.len());
    for path in edits {
        match tree.map(|tree| tree.get_path(Path::new(path))) {
            Some(Ok(item)) if matches!(item.filemode(), 0o100644 | 0o100755) => {}
            Some(Err(error)) if error.code() == ErrorCode::NotFound && allow_additions => {}
            None if allow_additions => {}
            _ => return Vec::new(),
        }
        paths.push(path.as_bytes());
    }
    paths.sort_unstable();
    paths
}

pub(crate) fn independent_edits(diff: &Diff<'_>, paths: &[&[u8]], allow_additions: bool) -> bool {
    diff.deltas().all(|delta| {
        (delta.status() == Delta::Modified
            || (allow_additions && matches!(delta.status(), Delta::Added | Delta::Untracked)))
            && delta
                .new_file()
                .path_bytes()
                .is_some_and(|path| paths.binary_search(&path).is_ok())
    })
}

pub(crate) fn read_files_for_edits(
    project_root: &Path,
    project_id: &str,
    scope: Scope,
    previous: Option<(&FileList, &[String])>,
) -> io::Result<FileList> {
    let repo = git_repository::open(project_root)?;
    let checkout = Checkout::read(&repo, project_root)?;
    let base = Base::select(&repo, checkout.head, scope)?;
    let previous = previous.filter(|(list, _)| {
        list.project_id == project_id
            && list.checkout == checkout
            && list.base == base
            && !list.truncated
            && !list.rename_detection_limited
            && !list.worktree_verification_limited
    });
    let tree = base.tree(&repo)?;
    let allow_additions = previous.is_some_and(|(list, _)| {
        list.files.iter().all(|file| {
            matches!(
                file.status,
                FileStatus::Added | FileStatus::Untracked | FileStatus::Modified
            )
        })
    });
    let paths = edit_paths(
        tree.as_ref(),
        previous.map(|(_, paths)| paths),
        allow_additions,
    );
    let mut diff = checkout_diff(&repo, tree.as_ref(), &mut diff_options(), &paths)?;
    if !paths.is_empty() && !independent_edits(&diff, &paths, allow_additions) {
        return read_files(project_root, project_id, scope);
    }
    let rename_detection_limited = detect_renames_within_budget(&repo, &mut diff)?;
    let (reverted, worktree_verification_limited) = reverted_paths(&repo, &base, &diff)?;
    let mut changes = diff.deltas().filter_map(|delta| {
        let (status, old_path, new_path) = change_paths(&delta)?;
        if status == FileStatus::Modified && new_path.is_some_and(|path| reverted.contains(path)) {
            return None;
        }
        Some(FileChange {
            status,
            old_path: old_path.map(<[u8]>::to_vec),
            new_path: new_path.map(<[u8]>::to_vec),
        })
    });
    let mut files: Vec<_> = changes.by_ref().take(MAX_FILES).collect();
    let truncated = changes.next().is_some();
    if !paths.is_empty()
        && let Some((list, _)) = previous
    {
        files.extend(
            list.files
                .iter()
                .filter(|file| {
                    file.new_path()
                        .or(file.old_path())
                        .is_none_or(|path| paths.binary_search(&path).is_err())
                })
                .cloned(),
        );
        if truncated || files.len() > MAX_FILES || worktree_verification_limited {
            return read_files(project_root, project_id, scope);
        }
        files.sort_by(|a, b| {
            a.new_path()
                .or(a.old_path())
                .cmp(&b.new_path().or(b.old_path()))
        });
    }
    if checkout != Checkout::read(&repo, project_root)? {
        return Err(checkout_changed());
    }
    Ok(FileList {
        checkout,
        incremental: !paths.is_empty(),
        project_id: project_id.into(),
        base,
        files,
        truncated,
        rename_detection_limited,
        worktree_verification_limited,
    })
}

fn read_patch(
    project_root: &Path,
    project_id: &str,
    list: &FileList,
    file: usize,
) -> io::Result<FilePatch> {
    let repo = git_repository::open(project_root)?;
    if list.project_id != project_id || Checkout::read(&repo, project_root)? != list.checkout {
        return Err(checkout_changed());
    }
    let file = list
        .files
        .get(file)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "No such file in this diff"))?;
    let mut diff = worktree_diff(&repo, &list.base, file)?;
    if file.status == FileStatus::Modified {
        let (reverted, _) = reverted_paths(&repo, &list.base, &diff)?;
        if file.new_path().is_some_and(|path| reverted.contains(path)) {
            return Err(file_changed());
        }
    }
    let renames_limited =
        file.status == FileStatus::Renamed && detect_renames_within_budget(&repo, &mut diff)?;
    let mut result = if renames_limited {
        FilePatch::too_large()
    } else {
        let index = diff
            .deltas()
            .position(|delta| {
                change_paths(&delta) == Some((file.status, file.old_path(), file.new_path()))
            })
            .ok_or_else(file_changed)?;
        load_patch(&repo, &diff, index)?
    };
    result.project_path = file
        .new_path()
        .and_then(|path| list.checkout.project_file(path));
    if list.checkout != Checkout::read(&repo, project_root)? {
        return Err(checkout_changed());
    }
    Ok(result)
}

impl FilePatch {
    fn too_large() -> Self {
        Self {
            kind: PatchKind::TooLarge,
            contents: String::new(),
            truncated: false,
            project_path: None,
        }
    }
}

pub fn load_patch(repo: &Repository, diff: &Diff<'_>, index: usize) -> io::Result<FilePatch> {
    let odb = repo.odb().map_err(io::Error::other)?;
    let delta = diff.get_delta(index).ok_or_else(file_changed)?;
    if delta_over_budget(&odb, &delta)? {
        return Ok(FilePatch::too_large());
    }
    let patch = Patch::from_diff(diff, index).map_err(io::Error::other)?;
    // libgit2 can mark the delta as binary while loading file contents.
    let delta = diff.get_delta(index).ok_or_else(file_changed)?;
    if delta_over_budget(&odb, &delta)? {
        return Ok(FilePatch::too_large());
    }
    let mut result = FilePatch {
        kind: PatchKind::Metadata,
        contents: String::new(),
        truncated: false,
        project_path: None,
    };
    if delta.old_file().is_binary() || delta.new_file().is_binary() {
        result.kind = PatchKind::Binary;
    } else if let Some(mut patch) = patch {
        result.kind = if patch.num_hunks() == 0 {
            PatchKind::Metadata
        } else {
            let (_, added, removed) = patch.line_stats().map_err(io::Error::other)?;
            PatchKind::Text { added, removed }
        };
        let buffer = patch.to_buf().map_err(io::Error::other)?;
        (result.contents, result.truncated) = bounded_patch(&buffer);
    }
    Ok(result)
}

fn worktree_diff<'repo>(
    repo: &'repo Repository,
    base: &Base,
    file: &FileChange,
) -> io::Result<Diff<'repo>> {
    let tree = base.tree(repo)?;
    let mut options = diff_options();
    options.show_untracked_content(true);
    let mut paths = Vec::new();
    if let Some(path) = file.old_path() {
        paths.push(path);
    }
    if let Some(path) = file
        .new_path()
        .filter(|path| Some(*path) != file.old_path())
    {
        paths.push(path);
    }
    checkout_diff(repo, tree.as_ref(), &mut options, &paths)
}

/// Include collapsed ignored entries as candidates, without descending into
/// build directories. A re-included directory can expose another rules file.
pub fn checkout_diff<'repo>(
    repo: &'repo Repository,
    tree: Option<&Tree<'repo>>,
    options: &mut DiffOptions,
    paths: &[&[u8]],
) -> io::Result<Diff<'repo>> {
    let mut rules = IgnoreRules::new(repo).map_err(io::Error::other)?;
    if !paths.is_empty() {
        for &path in paths {
            if let Some(relative) = native_path(path) {
                rules.restore(relative).map_err(io::Error::other)?;
            }
            options.pathspec(path);
        }
        return repo
            .diff_tree_to_workdir_with_index(tree, Some(options))
            .map_err(io::Error::other);
    }
    options.include_ignored(true);
    loop {
        let diff = repo
            .diff_tree_to_workdir_with_index(tree, Some(options))
            .map_err(io::Error::other)?;
        let before = rules.count();
        for entry in diff.deltas().filter(|d| d.status() == Delta::Ignored) {
            if let Some(path) = entry.new_file().path_bytes().and_then(native_path) {
                rules.restore(path).map_err(io::Error::other)?;
            }
        }
        if rules.count() == before {
            return Ok(diff);
        }
    }
}

pub fn diff_options() -> DiffOptions {
    let mut options = DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_typechange(true)
        .disable_pathspec_match(true)
        .max_size(MAX_INPUT_BYTES as i64)
        .update_index(false);
    options
}

fn reverted_paths<'diff>(
    repo: &Repository,
    base: &Base,
    diff: &'diff Diff<'_>,
) -> io::Result<(HashSet<&'diff [u8]>, bool)> {
    let mut reverted = HashSet::new();
    let mut candidates = HashSet::new();
    let mut options = diff_options();
    options.include_unmodified(true);

    // The combined diff can trust the index file size without hashing the
    // worktree. A reverted staged edit or an EOL conversion can then appear
    // modified even though the filtered worktree content matches the base tree.
    let mut checked_bytes = 0;
    let mut limited = false;
    for delta in diff
        .deltas()
        .filter(|delta| delta.status() == Delta::Modified)
    {
        let old = delta.old_file();
        let new = delta.new_file();
        let Some(path) = new.path_bytes() else {
            continue;
        };
        if !is_blob(&old) || old.mode() != new.mode() || old.path_bytes() != Some(path) {
            continue;
        }
        if !new.id().is_zero() {
            if old.id() == new.id() {
                reverted.insert(path);
            }
            continue;
        }
        if new.size() > MAX_INPUT_BYTES
            || checked_bytes + new.size() > MAX_REVERSION_BYTES
            || candidates.len() == MAX_FILES
        {
            limited = true;
            continue;
        }
        options.pathspec(path);
        candidates.insert(path);
        checked_bytes += new.size();
    }

    if !candidates.is_empty() {
        let tree = base.tree(repo)?;
        let direct = repo
            .diff_tree_to_workdir(tree.as_ref(), Some(&mut options))
            .map_err(io::Error::other)?;
        for delta in direct
            .deltas()
            .filter(|delta| delta.status() == Delta::Unmodified)
        {
            if let Some(path) = delta.new_file().path_bytes()
                && let Some(candidate) = candidates.get(path)
            {
                reverted.insert(*candidate);
            }
        }
    }
    Ok((reverted, limited))
}

type ChangePaths<'diff> = (FileStatus, Option<&'diff [u8]>, Option<&'diff [u8]>);

fn change_paths<'diff>(delta: &DiffDelta<'diff>) -> Option<ChangePaths<'diff>> {
    let status = match delta.status() {
        Delta::Added => FileStatus::Added,
        Delta::Deleted => FileStatus::Deleted,
        Delta::Modified => FileStatus::Modified,
        Delta::Renamed => FileStatus::Renamed,
        Delta::Copied => FileStatus::Copied,
        Delta::Untracked => FileStatus::Untracked,
        Delta::Typechange => FileStatus::TypeChanged,
        Delta::Unreadable => FileStatus::Unreadable,
        Delta::Conflicted => FileStatus::Conflicted,
        Delta::Unmodified | Delta::Ignored => return None,
    };
    let old = match status {
        FileStatus::Added | FileStatus::Untracked => None,
        _ => delta.old_file().path_bytes(),
    };
    let new = match status {
        FileStatus::Deleted => None,
        _ => delta.new_file().path_bytes(),
    };
    Some((status, old, new))
}

pub fn detect_renames_within_budget(repo: &Repository, diff: &mut Diff<'_>) -> io::Result<bool> {
    let source = diff
        .deltas()
        .any(|delta| matches!(delta.status(), Delta::Deleted | Delta::Typechange));
    let target = diff.deltas().any(|delta| {
        matches!(
            delta.status(),
            Delta::Added | Delta::Untracked | Delta::Typechange | Delta::Unreadable
        )
    });
    if !source || !target {
        return Ok(false);
    }

    // Similarity detection reads candidate contents before any patch is generated.
    let mut files = 0;
    let mut bytes = 0;
    let odb = repo.odb().map_err(io::Error::other)?;
    for delta in diff.deltas() {
        let candidates = match delta.status() {
            Delta::Deleted => [Some(delta.old_file()), None],
            Delta::Added | Delta::Untracked | Delta::Unreadable => [Some(delta.new_file()), None],
            Delta::Typechange => [Some(delta.old_file()), Some(delta.new_file())],
            _ => continue,
        };
        for file in candidates.into_iter().flatten().filter(is_blob) {
            files += 1;
            let size = file_size(&odb, &file)?;
            bytes += size.min(MAX_RENAME_BYTES);
            if files > MAX_RENAME_CANDIDATES || size > MAX_INPUT_BYTES || bytes > MAX_RENAME_BYTES {
                return Ok(true);
            }
        }
    }

    let mut options = DiffFindOptions::new();
    options
        .renames(true)
        .for_untracked(true)
        .rename_limit(MAX_RENAME_CANDIDATES);
    diff.find_similar(Some(&mut options))
        .map_err(io::Error::other)?;
    Ok(false)
}

fn is_blob(file: &DiffFile<'_>) -> bool {
    matches!(
        file.mode(),
        FileMode::Blob | FileMode::BlobGroupWritable | FileMode::BlobExecutable | FileMode::Link
    )
}

fn file_size(odb: &Odb<'_>, file: &DiffFile<'_>) -> io::Result<u64> {
    if file.size() != 0 || file.id().is_zero() {
        return Ok(file.size());
    }
    // Tree entries do not carry blob sizes. An empty worktree file can have an
    // ID that has not been written to the object database.
    match odb.read_header(file.id()) {
        Ok((size, _)) => Ok(size as u64),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(0),
        Err(error) => Err(io::Error::other(error)),
    }
}

fn delta_over_budget(odb: &Odb<'_>, delta: &DiffDelta<'_>) -> io::Result<bool> {
    for file in [delta.old_file(), delta.new_file()] {
        if is_blob(&file) && file_size(odb, &file)? > MAX_INPUT_BYTES {
            return Ok(true);
        }
    }
    Ok(false)
}

fn bounded_patch(bytes: &[u8]) -> (String, bool) {
    let mut contents = String::new();
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        if index >= MAX_PATCH_LINES || line.len() > MAX_LINE_BYTES {
            return (contents, true);
        }
        let line = String::from_utf8_lossy(line);
        if contents.len() + line.len() > MAX_PATCH_BYTES || line.len() > MAX_LINE_BYTES {
            return (contents, true);
        }
        contents.push_str(&line);
    }
    (contents, false)
}

fn file_changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "This file change is no longer present. Refresh the diff.",
    )
}

fn checkout_changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "The Git checkout has changed. Refresh the diff.",
    )
}

pub fn native_path(bytes: &[u8]) -> Option<&Path> {
    #[cfg(unix)]
    let path = {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        Path::new(OsStr::from_bytes(bytes))
    };
    #[cfg(not(unix))]
    let path = Path::new(std::str::from_utf8(bytes).ok()?);
    (!path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_))))
    .then_some(path)
}

#[cfg(test)]
mod tests;
