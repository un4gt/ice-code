use std::{fs, process::Stdio};

use git2::{DiffDelta, DiffFormat, DiffOptions, Oid};
use tempfile::TempDir;
use tokio::process::Command;

use super::*;
use crate::local::{pull_request::github_repository, repository::checked};

pub(super) struct Checkout {
    root: PathBuf,
    path: PathBuf,
    base: String,
    head: String,
    expected: String,
    _directory: TempDir,
}

impl Checkout {
    pub(super) async fn create(data: &Path, id: Uuid, request: &Request) -> io::Result<Self> {
        let base_branch = format!("refs/heads/{}", request.base_branch);
        checked(&request.root, &["check-ref-format", &base_branch])?;
        if !matches!(request.head.len(), 40 | 64)
            || !request.head.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(io::Error::other("Invalid pull request head."));
        }
        let remotes = checked(&request.root, &["remote"])?;
        let remote = String::from_utf8_lossy(&remotes)
            .lines()
            .find(|name| {
                let matches = |url: Vec<u8>| {
                    github_repository(String::from_utf8_lossy(&url).trim()).as_ref()
                        == Some(&request.repo)
                };
                checked(&request.root, &["remote", "get-url", "--", name]).is_ok_and(matches)
                    || checked(
                        &request.root,
                        &["config", "--get", &format!("remote.{name}.url")],
                    )
                    .is_ok_and(matches)
            })
            .map(str::to_owned)
            .ok_or_else(|| {
                io::Error::other("The project's Git remote no longer matches this PR.")
            })?;
        let worktrees = data.join("worktrees");
        fs::create_dir_all(&worktrees)?;
        let directory = tempfile::Builder::new()
            .prefix("review-guide-")
            .tempdir_in(worktrees)?;
        let checkout = Self {
            path: directory.path().join("checkout"),
            root: request.root.clone(),
            base: format!("refs/ice/review-guide/{id}/base"),
            head: format!("refs/ice/review-guide/{id}/head"),
            expected: request.head.clone(),
            _directory: directory,
        };
        checkout
            .fetch(&remote, &format!("+{base_branch}:{}", checkout.base))
            .await?;
        if revision(&checkout.root, &checkout.expected).is_err() {
            checkout
                .fetch(
                    &remote,
                    &format!("+refs/pull/{}/head:{}", request.number, checkout.head),
                )
                .await?;
            if revision(&checkout.root, &checkout.head)? != checkout.expected {
                return Err(io::Error::other(
                    "The PR head changed while the guide was starting.",
                ));
            }
        }
        let path = checkout
            .path
            .to_str()
            .ok_or_else(|| io::Error::other("Invalid checkout path"))?;
        // Fetch and inspect Git objects. Skipping file checkout avoids running repo hooks and filters.
        checked(
            &checkout.root,
            &[
                "worktree",
                "add",
                "--detach",
                "--no-checkout",
                "--quiet",
                "--",
                path,
                &checkout.expected,
            ],
        )?;
        Ok(checkout)
    }

    async fn fetch(&self, remote: &str, reference: &str) -> io::Result<()> {
        let mut command = Command::new("git");
        #[cfg(windows)]
        command
            .args(["-c", "core.longpaths=true"])
            .creation_flags(0x0800_0000);
        let status = timeout(
            Duration::from_secs(300),
            command
                .current_dir(&self.root)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args([
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-recurse-submodules",
                    "--no-write-fetch-head",
                    "--",
                    remote,
                    reference,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await
        .map_err(io::Error::other)??;
        if !status.success() {
            return Err(io::Error::other(format!(
                "Could not fetch the PR commit ({status})."
            )));
        }
        Ok(())
    }

    pub(super) fn change(&self) -> io::Result<Change> {
        let edit = io::Error::other;
        let repo = git2::Repository::open(&self.path).map_err(edit)?;
        let base = repo.revparse_single(&self.base).map_err(edit)?.id();
        let head = Oid::from_str(&self.expected).map_err(edit)?;
        let common = repo.merge_base(base, head).map_err(edit)?;
        let from = repo
            .find_commit(common)
            .and_then(|commit| commit.tree())
            .map_err(edit)?;
        let to = repo
            .find_commit(head)
            .and_then(|commit| commit.tree())
            .map_err(edit)?;
        let mut options = DiffOptions::new();
        options.context_lines(0);
        let mut diff = repo
            .diff_tree_to_tree(Some(&from), Some(&to), Some(&mut options))
            .map_err(edit)?;
        diff.find_similar(None).map_err(edit)?;
        let mut data = Change {
            files: BTreeSet::new(),
            hunks: BTreeMap::new(),
            patch: String::new(),
        };
        for delta in diff.deltas() {
            if let Some(path) = patch_path(&delta) {
                data.files.insert(path);
            }
        }
        let mut patch = Vec::new();
        diff.print(DiffFormat::Patch, |delta, hunk, line| {
            if line.origin() == 'H'
                && let Some(hunk) = hunk
                && let Some(path) = patch_path(&delta)
            {
                for (side, start, count) in [
                    (Side::Old, hunk.old_start(), hunk.old_lines()),
                    (Side::New, hunk.new_start(), hunk.new_lines()),
                ] {
                    if count != 0 {
                        data.hunks
                            .entry((path.clone(), side))
                            .or_default()
                            .push((start, start.saturating_add(count - 1)));
                    }
                }
            }
            if patch.len() < MAX_PATCH_BYTES {
                if matches!(line.origin(), ' ' | '+' | '-') {
                    patch.push(line.origin() as u8);
                }
                let line = line.content();
                let remaining = MAX_PATCH_BYTES.saturating_sub(patch.len());
                patch.extend_from_slice(&line[..line.len().min(remaining)]);
            }
            true
        })
        .map_err(edit)?;
        data.patch = String::from_utf8_lossy(&patch).into_owned();
        Ok(data)
    }
}

fn patch_path(delta: &DiffDelta<'_>) -> Option<String> {
    let bytes = delta
        .new_file()
        .path_bytes()
        .or_else(|| delta.old_file().path_bytes())?;
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

impl Drop for Checkout {
    fn drop(&mut self) {
        if self.path.exists()
            && let Some(path) = self.path.to_str()
        {
            let _ = checked(&self.root, &["worktree", "remove", "--force", "--", path]);
        }
        for reference in [&self.head, &self.base] {
            let _ = checked(&self.root, &["update-ref", "-d", reference]);
        }
    }
}

fn revision(root: &Path, reference: &str) -> io::Result<String> {
    checked(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )
    .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::repository::checked;

    #[tokio::test]
    async fn guide_checkout_reads_the_requested_head_and_removes_its_worktree() -> io::Result<()> {
        let remote = tempfile::tempdir()?;
        let root = remote.path();
        checked(root, &["init", "-b", "main"])?;
        checked(root, &["config", "user.name", "Ice Test"])?;
        checked(root, &["config", "user.email", "fixture@example.invalid"])?;
        checked(root, &["config", "commit.gpgsign", "false"])?;
        fs::write(root.join("changed.txt"), "old\n")?;
        checked(root, &["add", "--", "changed.txt"])?;
        checked(root, &["commit", "-m", "base"])?;
        checked(root, &["switch", "-c", "feature"])?;
        fs::write(root.join("changed.txt"), "new\n")?;
        checked(root, &["add", "--", "changed.txt"])?;
        checked(root, &["commit", "-m", "change"])?;
        let head = revision(root, "HEAD")?;
        checked(root, &["update-ref", "refs/pull/1/head", &head])?;
        let source = tempfile::tempdir()?;
        let local = source.path();
        let remote_path = root.to_str().unwrap();
        checked(
            local,
            &[
                "clone",
                "--single-branch",
                "--branch",
                "main",
                "--",
                remote_path,
                ".",
            ],
        )?;
        let web = "https://github.com/fixture/project.git";
        checked(local, &["remote", "set-url", "origin", web])?;
        checked(
            local,
            &["config", &format!("url.{remote_path}.insteadOf"), web],
        )?;
        let state = tempfile::tempdir()?;
        let request = Request {
            root: local.to_owned(),
            repo: Repository::parse("fixture/project").unwrap(),
            number: 1,
            head,
            base_branch: "main".into(),
            title: "Fixture".into(),
            body: String::new(),
            model: ModelSelection {
                instance_id: "codex".into(),
                model: "fixture".into(),
            },
            effort: None,
        };
        let checkout = Checkout::create(state.path(), Uuid::new_v4(), &request).await?;
        let path = checkout.path.clone();
        let change = checkout.change()?;
        assert_eq!(change.files, BTreeSet::from(["changed.txt".into()]));
        assert_eq!(change.hunks[&("changed.txt".into(), Side::New)], [(1, 1)]);
        assert!(change.patch.contains("-old") && change.patch.contains("+new"));
        assert_eq!(revision(&path, "HEAD")?, request.head);
        drop(checkout);
        assert!(!path.exists());
        assert!(checked(local, &["for-each-ref", "refs/ice/review-guide"])?.is_empty());
        assert_eq!(revision(local, "HEAD")?, revision(root, "main")?);
        Ok(())
    }
}
