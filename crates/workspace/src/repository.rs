use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
    process::{Command, Output, Stdio},
    sync::{Arc, OnceLock},
};

use git2::{Delta, Diff, DiffOptions, ErrorCode, FileMode, Oid, Patch, ReferenceType};

use super::{
    diff::{self, Base, Scope},
    git_repository,
};

const BINARY_SNIFF_BYTES: usize = 8_000;
const MAX_UNTRACKED_TOTAL_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Repository {
    pub branch: Option<String>,
    pub branches: Vec<Branch>,
    pub staged: bool,
    pub dirty: bool,
    pub can_push: bool,
    pub comparison: Comparison,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Branch {
    Local(String),
    Remote(String),
}

impl Branch {
    pub fn name(&self) -> &str {
        match self {
            Self::Local(name) | Self::Remote(name) => name,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Comparison {
    pub base: Option<String>,
    pub files: Vec<FileChange>,
    pub added: u64,
    pub removed: u64,
}

#[derive(Clone, Debug)]
pub struct FileChange {
    pub path: String,
    pub lines: Option<(u64, u64)>,
}

#[derive(Clone, Debug)]
pub enum RepositoryAction {
    Switch(Branch),
    Commit { message: String, stage_all: bool },
    Push,
}

impl super::files::WorkspaceFiles {
    pub fn repository(&self) -> io::Result<Option<Repository>> {
        Repository::read(&self.0)
    }

    pub fn act_on_repository(
        &self,
        expected_branch: Option<&str>,
        action: RepositoryAction,
    ) -> io::Result<()> {
        let path = &self.0;
        let actual = current_branch(path);
        if actual.as_deref() != expected_branch {
            return Err(io::Error::other(
                "The current branch changed. Try again from the updated repository.",
            ));
        }
        match action {
            RepositoryAction::Switch(Branch::Local(name)) => {
                checked(path, &["switch", "--", &name])?;
            }
            RepositoryAction::Switch(Branch::Remote(name)) => {
                let reference = format!("refs/remotes/{name}");
                checked(path, &["switch", "--track", "--", &reference])?;
            }
            RepositoryAction::Commit { message, stage_all } => {
                let message = message.trim();
                if message.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "A commit message is required",
                    ));
                }
                if stage_all {
                    checked(path, &["add", "-A", "--"])?;
                }
                checked(path, &["commit", "-m", message, "--"])?;
            }
            RepositoryAction::Push => {
                let branch = actual
                    .as_deref()
                    .ok_or_else(|| io::Error::other("Check out a branch before pushing"))?;
                push(path, branch)?;
            }
        }
        Ok(())
    }
}

pub fn open(path: &Path) -> io::Result<Option<git2::Repository>> {
    match git_repository::open(path) {
        Ok(repo) => Ok(Some(repo)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Repository {
    fn read(path: &Path) -> io::Result<Option<Self>> {
        Self::read_with_stats(path, None)
    }

    fn read_with_stats(path: &Path, stats: Option<&CheckoutStats>) -> io::Result<Option<Self>> {
        let Some(repo) = open(path)? else {
            return Ok(None);
        };
        let branch = head_branch(&repo)?;
        let head = head_commit(&repo)?;
        let branches = read_branches(&repo, branch.as_deref())?;
        let base = Base::select(&repo, head, Scope::Changes)?;
        let staged = has_staged_changes(&repo, head)?;
        let comparison = compare(&repo, &base, stats)?;
        let dirty = if staged {
            true
        } else if base.commit == head {
            !comparison.files.is_empty() || repo.index().map_err(io::Error::other)?.has_conflicts()
        } else {
            has_workdir_changes(&repo, head, stats)?
        };
        let has_remote = repo
            .remotes()
            .map_err(io::Error::other)?
            .iter()
            .next()
            .is_some();
        let can_push = branch.is_some() && comparison.base.is_some() && has_remote;
        Ok(Some(Self {
            branch,
            branches,
            staged,
            dirty,
            can_push,
            comparison,
        }))
    }
}

pub fn head_branch(repo: &git2::Repository) -> io::Result<Option<String>> {
    let head = match repo.find_reference("HEAD") {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(io::Error::other(error)),
    };
    Ok(head
        .symbolic_target_bytes()
        .and_then(|target| target.strip_prefix(b"refs/heads/"))
        .map(|name| String::from_utf8_lossy(name).into_owned()))
}

pub fn head_commit(repo: &git2::Repository) -> io::Result<Option<Oid>> {
    match repo.head() {
        Ok(head) => Ok(Some(head.peel_to_commit().map_err(io::Error::other)?.id())),
        Err(error)
            if error.code() == ErrorCode::UnbornBranch || error.code() == ErrorCode::NotFound =>
        {
            Ok(None)
        }
        Err(error) => Err(io::Error::other(error)),
    }
}

pub fn read_branches(repo: &git2::Repository, current: Option<&str>) -> io::Result<Vec<Branch>> {
    let mut local = Vec::new();
    let mut remote = Vec::new();
    let references = repo.references().map_err(io::Error::other)?;
    for reference in references {
        let reference = reference.map_err(io::Error::other)?;
        if reference.kind() == Some(ReferenceType::Symbolic) {
            continue;
        }
        let name = String::from_utf8_lossy(reference.name_bytes());
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            local.push(branch.to_owned());
        } else if let Some(branch) = name.strip_prefix("refs/remotes/") {
            remote.push(branch.to_owned());
        }
    }
    local.sort();
    remote.sort();
    let mut branches = Vec::with_capacity(local.len() + remote.len() + 1);
    if let Some(current) = current
        && !local.iter().any(|name| name == current)
    {
        branches.push(Branch::Local(current.to_owned()));
    }
    branches.extend(local.into_iter().map(Branch::Local));
    branches.extend(remote.into_iter().map(Branch::Remote));
    Ok(branches)
}

fn has_staged_changes(repo: &git2::Repository, head: Option<Oid>) -> io::Result<bool> {
    let head_tree = head
        .map(|oid| repo.find_commit(oid)?.tree())
        .transpose()
        .map_err(io::Error::other)?;
    let mut staged_opts = DiffOptions::new();
    staged_opts.include_typechange(true).update_index(false);
    let staged_diff = repo
        .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut staged_opts))
        .map_err(io::Error::other)?;
    Ok(staged_diff
        .deltas()
        .any(|delta| !matches!(delta.status(), Delta::Unmodified | Delta::Ignored)))
}

fn has_workdir_changes(
    repo: &git2::Repository,
    head: Option<Oid>,
    stats: Option<&CheckoutStats>,
) -> io::Result<bool> {
    let index = repo.index().map_err(io::Error::other)?;
    if index.has_conflicts() {
        return Ok(true);
    }

    // With no staged changes HEAD matches the index. A positive scoped result
    // is conclusive. A reverted edit may leave other paths dirty.
    let tree = Base::select(repo, head, Scope::Uncommitted)?.tree(repo)?;
    let mut options = diff::diff_options();
    options.context_lines(0).interhunk_lines(0);
    if let Some(stats) = stats
        && !stats.paths.is_empty()
    {
        let paths: Vec<_> = stats.paths.iter().map(String::as_bytes).collect();
        let changes = diff::checkout_diff(repo, tree.as_ref(), &mut options, &paths)?;
        if has_real_workdir_changes(&changes)? {
            return Ok(true);
        }
    }
    let mut options = diff::diff_options();
    options.context_lines(0).interhunk_lines(0);
    has_real_workdir_changes(&diff::checkout_diff(
        repo,
        tree.as_ref(),
        &mut options,
        &[],
    )?)
}

fn has_real_workdir_changes(diff: &Diff<'_>) -> io::Result<bool> {
    for (index, delta) in diff.deltas().enumerate() {
        match delta.status() {
            Delta::Unmodified | Delta::Ignored => continue,
            Delta::Modified => {
                let old = delta.old_file();
                let new = delta.new_file();
                if old.mode() != new.mode()
                    || (!new.id().is_zero() && old.id() != new.id())
                    || (old.size() != 0 && new.size() != 0 && old.size() != new.size())
                {
                    return Ok(true);
                }
                match Patch::from_diff(diff, index).map_err(io::Error::other)? {
                    Some(patch) if patch.num_hunks() > 0 => return Ok(true),
                    Some(_) => {
                        let Some(updated) = diff.get_delta(index) else {
                            continue;
                        };
                        if updated.old_file().id() == updated.new_file().id()
                            && !updated.new_file().id().is_zero()
                        {
                            continue;
                        }
                        if updated.old_file().is_binary() || updated.new_file().is_binary() {
                            return Ok(true);
                        }
                    }
                    None => {
                        let Some(updated) = diff.get_delta(index) else {
                            return Ok(true);
                        };
                        if updated.old_file().id() != updated.new_file().id()
                            || updated.new_file().id().is_zero()
                        {
                            return Ok(true);
                        }
                    }
                }
            }
            _ => return Ok(true),
        }
    }
    Ok(false)
}

/// Store one completed result per consumer. A new event takes only the previous
/// generation, so late results cannot overwrite a newer checkout or form a chain.
#[derive(Clone, Debug, Default)]
pub struct CheckoutStats {
    previous: Option<Arc<Snapshot>>,
    paths: Arc<[String]>,
    current: Arc<Snapshot>,
}

#[derive(Default, Debug)]
struct Snapshot {
    comparison: OnceLock<CachedComparison>,
    files: OnceLock<Arc<diff::FileList>>,
}

#[derive(Debug)]
struct CachedComparison {
    checkout: diff::Checkout,
    base: Option<Oid>,
    allow_additions: bool,
    untracked_bytes: Vec<(Vec<u8>, u64)>,
    result: Comparison,
}

impl CheckoutStats {
    pub fn follows(&self, list: &Arc<diff::FileList>) -> bool {
        self.previous
            .as_ref()
            .and_then(|snapshot| snapshot.files.get())
            .is_some_and(|previous| Arc::ptr_eq(previous, list))
    }

    pub fn reuses_patch(&self, files: &diff::FileList, path: &[u8]) -> bool {
        files.incremental && !self.paths.iter().any(|name| name.as_bytes() == path)
    }

    pub fn edited(&self, paths: Vec<String>) -> Self {
        Self {
            previous: Some(self.current.clone()),
            paths: paths.into(),
            current: Arc::default(),
        }
    }

    pub fn repository(&self, path: &Path) -> io::Result<Option<Repository>> {
        Repository::read_with_stats(path, Some(self))
    }

    pub fn working_tree_comparison(&self, repo: &git2::Repository) -> io::Result<Comparison> {
        let base = Base::select(repo, head_commit(repo)?, Scope::Uncommitted)?;
        compare(repo, &base, Some(self))
    }

    pub fn diff_files(
        &self,
        root: &Path,
        project_id: &str,
        scope: Scope,
    ) -> io::Result<Arc<diff::FileList>> {
        let previous = self
            .previous
            .as_ref()
            .and_then(|snapshot| snapshot.files.get());
        let files = Arc::new(diff::read_files_for_edits(
            root,
            project_id,
            scope,
            previous.map(|list| (list.as_ref(), self.paths.as_ref())),
        )?);
        let _ = self.current.files.set(files.clone());
        Ok(files)
    }
}

impl Comparison {
    fn recount(&mut self) {
        self.added = 0;
        self.removed = 0;
        for (added, removed) in self.files.iter().filter_map(|file| file.lines) {
            self.added = self.added.saturating_add(added);
            self.removed = self.removed.saturating_add(removed);
        }
    }
}

/// Working tree totals exclude commits already on the current branch.
pub fn working_tree_comparison(repo: &git2::Repository) -> io::Result<Comparison> {
    let base = Base::select(repo, head_commit(repo)?, Scope::Uncommitted)?;
    compare(repo, &base, None)
}

fn compare(
    repo: &git2::Repository,
    base: &Base,
    stats: Option<&CheckoutStats>,
) -> io::Result<Comparison> {
    let workdir = repo.workdir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Repository has no working tree",
        )
    })?;
    let checkout = stats
        .map(|_| diff::Checkout::read(repo, workdir))
        .transpose()?;
    let previous = stats.and_then(|stats| {
        let cached = stats.previous.as_ref()?.comparison.get()?;
        if Some(&cached.checkout) != checkout.as_ref() || cached.base != base.commit {
            return None;
        }
        Some((cached, stats.paths.as_ref()))
    });
    let tree = base.tree(repo)?;
    let allow_additions = previous.is_some_and(|(cached, _)| cached.allow_additions);
    let paths = diff::edit_paths(
        tree.as_ref(),
        previous.map(|(_, paths)| paths),
        allow_additions,
    );
    let mut options = diff::diff_options();
    options.context_lines(0).interhunk_lines(0);
    let mut tree_diff = diff::checkout_diff(repo, tree.as_ref(), &mut options, &paths)?;
    if !paths.is_empty() && !diff::independent_edits(&tree_diff, &paths, allow_additions) {
        return compare(repo, base, None);
    }
    let _ = diff::detect_renames_within_budget(repo, &mut tree_diff)?;

    let mut comparison = Comparison {
        base: base.commit.map(|_| base.label.clone()),
        ..Comparison::default()
    };
    // The limit applies to one snapshot, not the lifetime of the subscription.
    // Carry forward only the cost of untracked files we are keeping.
    let mut untracked_bytes_left = MAX_UNTRACKED_TOTAL_BYTES;
    let mut untracked_bytes = Vec::new();
    if !paths.is_empty()
        && let Some((previous, _)) = previous
    {
        for (path, bytes) in &previous.untracked_bytes {
            if paths.binary_search(&path.as_slice()).is_err() {
                untracked_bytes_left = untracked_bytes_left.saturating_sub(*bytes);
                untracked_bytes.push((path.clone(), *bytes));
            }
        }
    }
    let mut allow_additions = paths.is_empty() || allow_additions;
    for (index, delta) in tree_diff.deltas().enumerate() {
        let status = delta.status();
        if matches!(status, Delta::Unmodified | Delta::Ignored) {
            continue;
        }
        allow_additions &= matches!(status, Delta::Modified | Delta::Added | Delta::Untracked);
        let path = match status {
            Delta::Deleted => delta.old_file().path_bytes(),
            _ => delta
                .new_file()
                .path_bytes()
                .or_else(|| delta.old_file().path_bytes()),
        };
        let Some(path) = path else { continue };
        let lines = if status == Delta::Untracked {
            // Recompute in Git order if a partial update could exhaust the
            // shared untracked content budget or displace another file.
            if !paths.is_empty() && untracked_bytes_left < diff::MAX_INPUT_BYTES {
                return compare(repo, base, None);
            }
            if path.ends_with(b"/") {
                continue;
            }
            let before = untracked_bytes_left;
            let Some(lines) = count_untracked_lines(workdir, path, &mut untracked_bytes_left)
            else {
                continue;
            };
            if stats.is_some() && untracked_bytes_left < before {
                untracked_bytes.push((path.to_owned(), before - untracked_bytes_left));
            }
            lines
        } else {
            let Some(lines) = tracked_lines(&tree_diff, index)? else {
                continue;
            };
            lines
        };
        comparison.files.push(FileChange {
            path: String::from_utf8_lossy(path).into_owned(),
            lines,
        });
    }
    if !paths.is_empty()
        && let Some((previous, _)) = previous
    {
        comparison.files.extend(
            previous
                .result
                .files
                .iter()
                .filter(|file| paths.binary_search(&file.path.as_bytes()).is_err())
                .cloned(),
        );
        comparison.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    comparison.recount();
    if let (Some(stats), Some(checkout)) = (stats, checkout) {
        if checkout != diff::Checkout::read(repo, workdir)? {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Git checkout changed during comparison",
            ));
        }
        if comparison.files.len() > diff::MAX_FILES {
            return Ok(comparison);
        }
        let _ = stats.current.comparison.set(CachedComparison {
            checkout,
            base: base.commit,
            allow_additions: allow_additions && untracked_bytes_left >= diff::MAX_INPUT_BYTES,
            untracked_bytes,
            result: comparison.clone(),
        });
    }
    Ok(comparison)
}

/// Like `count_untracked_lines`, return no entry for a reverted edit, an entry
/// without line counts for binary data, or added/removed counts for text.
fn tracked_lines(diff: &Diff<'_>, index: usize) -> io::Result<Option<Option<(u64, u64)>>> {
    let patch = Patch::from_diff(diff, index).map_err(io::Error::other)?;
    let delta = diff
        .get_delta(index)
        .ok_or_else(|| io::Error::other("Missing Git delta"))?;
    let old = delta.old_file();
    let new = delta.new_file();
    let modified = delta.status() == Delta::Modified && old.mode() == new.mode();
    if old.is_binary() || new.is_binary() {
        if modified && !new.id().is_zero() && old.id() == new.id() {
            return Ok(None);
        }
        return Ok(Some(None));
    }
    if modified
        && matches!(
            old.mode(),
            FileMode::Blob
                | FileMode::BlobGroupWritable
                | FileMode::BlobExecutable
                | FileMode::Link
        )
        && patch.as_ref().is_none_or(|patch| patch.num_hunks() == 0)
    {
        return Ok(None);
    }
    let Some(patch) = patch else {
        return Ok(Some(Some((0, 0))));
    };
    let (_, added, removed) = patch.line_stats().map_err(io::Error::other)?;
    Ok(Some(Some((added as u64, removed as u64))))
}

/// Returns `None` when the untracked entry is a directory or missing (skip from file list),
/// `Some(None)` for binary/oversized files, and `Some(Some((lines, 0)))` for text files.
fn count_untracked_lines(
    workdir: &Path,
    path_bytes: &[u8],
    bytes_left: &mut u64,
) -> Option<Option<(u64, u64)>> {
    let relative = diff::native_path(path_bytes)?;
    let full = workdir.join(relative);
    let metadata = fs::symlink_metadata(&full).ok()?;
    let file_type = metadata.file_type();
    if file_type.is_dir() {
        return None;
    }
    if file_type.is_symlink() {
        return Some(Some((1, 0)));
    }
    if !file_type.is_file() {
        return Some(None);
    }
    let size = metadata.len();
    if size == 0 {
        return Some(Some((0, 0)));
    }
    if size > diff::MAX_INPUT_BYTES || size > *bytes_left {
        return Some(None);
    }
    let mut file = File::open(&full).ok()?;
    let mut buffer = [0u8; BINARY_SNIFF_BYTES];
    let first = read_full_chunk(&mut file, &mut buffer).ok()?;
    *bytes_left = bytes_left.saturating_sub(first as u64);
    if first == 0 {
        return Some(Some((0, 0)));
    }
    if buffer[..first].contains(&0) {
        return Some(None);
    }
    let mut lines = count_newlines(&buffer[..first]);
    let mut last_byte = buffer[first - 1];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        *bytes_left = bytes_left.saturating_sub(read as u64);
        lines += count_newlines(&buffer[..read]);
        last_byte = buffer[read - 1];
    }
    if last_byte != b'\n' {
        lines += 1;
    }
    Some(Some((lines, 0)))
}

fn read_full_chunk(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buffer.len() {
        let read = file.read(&mut buffer[total..])?;
        if read == 0 {
            break;
        }
        total += read;
    }
    Ok(total)
}

fn count_newlines(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|byte| **byte == b'\n').count() as u64
}

pub fn push(path: &Path, branch: &str) -> io::Result<()> {
    push_branch(path, branch, true)
}

pub fn push_branch(path: &Path, branch: &str, allow_hooks: bool) -> io::Result<()> {
    let (remote, target, tracked) = push_destination(path, branch)?;
    let refspec = format!("refs/heads/{branch}:{target}");
    let mut args = vec!["push"];
    if !allow_hooks {
        args.push("--no-verify");
    }
    if !tracked {
        args.push("--set-upstream");
    }
    args.extend(["--", &remote, &refspec]);
    checked(path, &args)?;
    Ok(())
}

pub fn current_push_repository(path: &Path) -> Option<(super::pull_request::Repository, String)> {
    push_repository(path, &current_branch(path)?)
}

pub fn push_repository(
    path: &Path,
    branch: &str,
) -> Option<(super::pull_request::Repository, String)> {
    let (remote, target, _) = push_destination(path, branch).ok()?;
    let urls = value(path, &["remote", "get-url", "--push", "--all", &remote])
        .ok()
        .flatten()?;
    if urls.lines().count() != 1 {
        return None;
    }
    let repository = super::pull_request::github_repository(urls.trim())?;
    let target = target.strip_prefix("refs/heads/")?.to_owned();
    Some((repository, target))
}

fn push_destination(path: &Path, branch: &str) -> io::Result<(String, String, bool)> {
    let branch_ref = format!("refs/heads/{branch}");
    let upstream = value(
        path,
        &[
            "for-each-ref",
            "--format=%(upstream:remotename) %(upstream:remoteref)",
            &branch_ref,
        ],
    )?;
    let remotes = checked(path, &["remote"])?;
    let remotes = String::from_utf8_lossy(&remotes);
    let remotes: Vec<_> = remotes.lines().collect();
    let branch_remote = format!("branch.{branch}.pushRemote");
    let preferred = value(path, &["config", "--get", &branch_remote])?
        .or(value(path, &["config", "--get", "remote.pushDefault"])?);
    let upstream = upstream
        .as_deref()
        .and_then(|value| value.split_once(' '))
        .filter(|(remote, reference)| !remote.is_empty() && !reference.is_empty());
    let remote = preferred
        .as_deref()
        .or(upstream.map(|(name, _)| name))
        .or_else(|| {
            if remotes.contains(&"origin") {
                Some("origin")
            } else if remotes.len() == 1 {
                remotes.first().copied()
            } else {
                None
            }
        })
        .filter(|name| remotes.contains(name))
        .ok_or_else(|| {
            io::Error::other("Resolve the push remote in this branch's Git configuration")
        })?;
    let target = upstream
        .filter(|(name, _)| *name == remote)
        .map_or(branch_ref.as_str(), |(_, reference)| reference);
    Ok((remote.to_owned(), target.to_owned(), upstream.is_some()))
}

pub fn current_branch(root: &Path) -> Option<String> {
    let repo = git2::Repository::discover(root).ok()?;
    head_branch(&repo).ok().flatten()
}

fn value(path: &Path, args: &[&str]) -> io::Result<Option<String>> {
    let output = git(path, args)?;
    let text = String::from_utf8_lossy(&output.stdout);
    let text = text.trim();
    Ok((output.status.success() && !text.is_empty()).then(|| text.to_owned()))
}

pub fn checked(path: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    checked_output(git(path, args)?, args[0])
}

fn checked_output(output: Output, operation: &str) -> io::Result<Vec<u8>> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let error = error.trim();
    let message = if error.is_empty() {
        format!("Git {operation} exited with {}", output.status)
    } else {
        error.to_owned()
    };
    Err(io::Error::other(message))
}

fn git(path: &Path, args: &[&str]) -> io::Result<Output> {
    git_command(path).args(args).output()
}

fn git_command(path: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command
            .args(["-c", "core.longpaths=true"])
            .creation_flags(0x0800_0000);
    }
    command.arg("-C").arg(path);
    command
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn comparison_includes_untracked_files_and_renames_without_changing_the_index() -> io::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let run = |args: &[&str]| checked(root, args);
        run(&["init", "-b", "main"])?;
        run(&["config", "user.name", "Ice Test"])?;
        run(&["config", "user.email", "ice@example.invalid"])?;
        run(&["config", "commit.gpgsign", "false"])?;
        run(&["config", "core.hooksPath", ".git/test-hooks"])?;
        fs::write(root.join("tracked.txt"), "old\nkeep\n")?;
        fs::write(root.join("before.txt"), "renamed contents\n")?;
        fs::write(root.join(".gitignore"), "ignored.txt\n")?;
        run(&["add", "--", "tracked.txt", "before.txt", ".gitignore"])?;
        run(&["commit", "-m", "Base"])?;
        run(&["switch", "-c", "feature/change-counts"])?;
        fs::write(root.join("branch output.txt"), "one\ntwo\n")?;
        run(&["add", "--", "branch output.txt"])?;
        run(&["commit", "-m", "Branch change"])?;
        fs::write(root.join("tracked.txt"), "new\nkeep\n")?;
        fs::rename(root.join("before.txt"), root.join("renamed file.txt"))?;
        fs::write(root.join("[new] 文本.txt"), "untracked\nalso untracked\n")?;
        fs::write(root.join("ignored.txt"), "ignored\n")?;
        let index = root.join(".git/index");
        let before = fs::read(&index)?;

        let repo = Repository::read(root)?
            .ok_or_else(|| io::Error::other("fixture repository not found"))?;
        assert_eq!(repo.branch.as_deref(), Some("feature/change-counts"));
        assert!(repo.branches.contains(&Branch::Local("main".into())));
        assert!(repo.dirty);
        assert!(!repo.staged);
        assert_eq!(repo.comparison.base.as_deref(), Some("main"));
        assert_eq!((repo.comparison.added, repo.comparison.removed), (5, 1));
        assert!(
            repo.comparison
                .files
                .iter()
                .any(|change| change.path == "branch output.txt")
        );
        assert!(
            repo.comparison.files.iter().any(|change| {
                change.path == "renamed file.txt" && change.lines == Some((0, 0))
            })
        );
        assert_eq!(fs::read(&index)?, before);
        Ok(())
    }

    #[test]
    fn git2_read_handles_edge_cases_and_matches_expected_counts() -> io::Result<()> {
        let non_repo = tempfile::tempdir()?;
        assert!(Repository::read(non_repo.path())?.is_none());

        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let run = |args: &[&str]| checked(root, args).map(|_| ());
        run(&["init", "-b", "main"])?;
        run(&["config", "user.name", "Ice Test"])?;
        run(&["config", "user.email", "ice@example.invalid"])?;
        run(&["config", "commit.gpgsign", "false"])?;
        run(&["config", "core.hooksPath", ".git/test-hooks"])?;

        // Unborn branch with untracked binary + text file.
        fs::write(root.join("note.txt"), "hello\nworld")?;
        fs::write(root.join("pic.png"), [0x89, b'P', b'N', b'G', 0x00, 0x01])?;
        let unborn = Repository::read(root)?
            .ok_or_else(|| io::Error::other("expected unborn repository"))?;
        assert_eq!(unborn.branch.as_deref(), Some("main"));
        assert!(unborn.branches.contains(&Branch::Local("main".into())));
        assert!(!unborn.staged);
        assert!(unborn.dirty);
        assert!(!unborn.can_push);
        assert_eq!(unborn.comparison.base, None);
        assert_eq!((unborn.comparison.added, unborn.comparison.removed), (2, 0));
        assert!(
            unborn
                .comparison
                .files
                .iter()
                .any(|f| f.path == "pic.png" && f.lines.is_none())
        );

        // Commit base on main and branch off to test clean feature branch.
        fs::write(root.join("doc.txt"), "a\nb\nc\nd\ne\n")?;
        fs::write(root.join("replaced.txt"), "old1\nold2\n")?;
        run(&["add", "--", "doc.txt", "replaced.txt"])?;
        fs::remove_file(root.join("note.txt"))?;
        fs::remove_file(root.join("pic.png"))?;
        run(&["commit", "-m", "Base"])?;
        run(&["switch", "-c", "feature/clean"])?;
        fs::write(root.join("committed.txt"), "line1\nline2\n")?;
        run(&["add", "--", "committed.txt"])?;
        run(&["commit", "-m", "Feature commit"])?;

        let clean = Repository::read(root)?
            .ok_or_else(|| io::Error::other("expected feature repository"))?;
        assert_eq!(clean.branch.as_deref(), Some("feature/clean"));
        assert!(!clean.staged);
        assert!(!clean.dirty);
        assert_eq!(clean.comparison.base.as_deref(), Some("main"));
        assert_eq!((clean.comparison.added, clean.comparison.removed), (2, 0));

        // Rename in worktree with 1 modified line (untracked rename destination).
        fs::remove_file(root.join("doc.txt"))?;
        fs::write(root.join("doc-renamed.txt"), "a\nb\nc-edited\nd\ne\n")?;
        // Staged deletion + new worktree file at the same path.
        run(&["rm", "--", "replaced.txt"])?;
        fs::write(root.join("replaced.txt"), "brand-new\n")?;

        let modified = Repository::read(root)?
            .ok_or_else(|| io::Error::other("expected modified repository"))?;
        assert!(modified.staged);
        assert!(modified.dirty);
        assert!(
            modified
                .comparison
                .files
                .iter()
                .any(|f| f.path == "doc-renamed.txt" && f.lines == Some((1, 1))),
            "unexpected comparison files: {:?}",
            modified.comparison.files
        );
        let replaced_entries: Vec<_> = modified
            .comparison
            .files
            .iter()
            .filter(|f| f.path == "replaced.txt")
            .collect();
        assert_eq!(
            replaced_entries.len(),
            1,
            "unexpected replaced.txt entries: {:?}",
            modified.comparison.files
        );

        // Detached HEAD returns branch = None.
        run(&["checkout", "--force", "--detach", "HEAD"])?;
        let detached = Repository::read(root)?
            .ok_or_else(|| io::Error::other("expected detached repository"))?;
        assert_eq!(detached.branch, None);
        assert!(!detached.can_push);
        assert_eq!(current_branch(root), None);
        Ok(())
    }
}
