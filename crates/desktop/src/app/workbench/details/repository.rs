use std::{
    io,
    path::Path,
    process::{Command, Output},
};

#[derive(Clone, Debug)]
pub(super) struct Change {
    pub(super) status: String,
    pub(super) path: String,
}

#[derive(Clone, Debug)]
pub(in crate::app) struct Repository {
    pub(super) branch: String,
    pub(super) changes: Vec<Change>,
    pub(super) added: u64,
    pub(super) removed: u64,
}

impl Repository {
    pub(super) fn read(path: &Path) -> io::Result<Option<Self>> {
        let inside = match git(path, &["rev-parse", "--is-inside-work-tree"]) {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !inside.status.success() || !inside.stdout.starts_with(b"true") {
            return Ok(None);
        }
        let status = git(
            path,
            &[
                "status",
                "--porcelain=v1",
                "--branch",
                "-z",
                "--untracked-files=all",
            ],
        )?;
        if !status.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&status.stderr).trim().to_owned(),
            ));
        }
        let mut records = status
            .stdout
            .split(|&byte| byte == 0)
            .filter(|record| !record.is_empty());
        let branch = records
            .next()
            .and_then(|record| record.strip_prefix(b"## "))
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .unwrap_or_default();
        let branch = branch.strip_prefix("No commits yet on ").unwrap_or(&branch);
        let branch = branch.split("...").next().unwrap_or(branch).to_owned();
        let mut changes = Vec::new();
        while let Some(record) = records.next() {
            let Some(code) = record.get(..2) else {
                continue;
            };
            let Some(path) = record.get(3..) else {
                continue;
            };
            if code.iter().any(|&ch| ch == b'R' || ch == b'C') {
                records.next();
            }
            changes.push(Change {
                status: String::from_utf8_lossy(code).trim().to_owned(),
                path: String::from_utf8_lossy(path).into_owned(),
            });
        }
        let (added, removed) = if changes.is_empty() {
            (0, 0)
        } else {
            let diff = git(
                path,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--numstat",
                    "HEAD",
                ],
            )?;
            let diff = if diff.status.success() {
                diff
            } else {
                git(
                    path,
                    &[
                        "diff",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--numstat",
                        "--cached",
                    ],
                )?
            };
            diff_counts(&diff.stdout)
        };
        Ok(Some(Self {
            branch,
            changes,
            added,
            removed,
        }))
    }
}

fn git(path: &Path, arguments: &[&str]) -> io::Result<Output> {
    Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(path)
        .args(arguments)
        .output()
}

fn diff_counts(output: &[u8]) -> (u64, u64) {
    String::from_utf8_lossy(output)
        .lines()
        .fold((0_u64, 0_u64), |(added, removed), row| {
            let mut columns = row.splitn(3, '\t');
            let add = columns
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let remove = columns
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            (added.saturating_add(add), removed.saturating_add(remove))
        })
}
