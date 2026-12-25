//! Bounded, read-only comparisons. No path in a review grants access to a local file.
use std::{io, path::Path};

use git2::{Delta, Diff, Oid, Repository};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Base, MAX_FILES, MAX_PATCH_BYTES, PatchKind, Scope, TurnFile};
use crate::repository;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub commits: Vec<Commit>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub committed_at: String,
}

pub fn commits(repo: &Repository, exclude: Option<Oid>) -> io::Result<History> {
    let mut result = History::default();
    let Some(head) = repository::head_commit(repo)? else {
        return Ok(result);
    };
    let mut walk = repo.revwalk().map_err(io::Error::other)?;
    walk.push(head).map_err(io::Error::other)?;
    if let Some(base) = exclude {
        walk.hide(base).map_err(io::Error::other)?;
    }
    for id in walk {
        let id = id.map_err(io::Error::other)?;
        if result.commits.len() == 100 {
            result.truncated = true;
            break;
        }
        let commit = repo.find_commit(id).map_err(io::Error::other)?;
        let committed_at = OffsetDateTime::from_unix_timestamp(commit.time().seconds())
            .map_err(io::Error::other)?
            .format(&Rfc3339)
            .map_err(io::Error::other)?;
        let subject = String::from_utf8_lossy(commit.summary_bytes().unwrap_or_default())
            .chars()
            .take(256)
            .collect::<String>();
        result.commits.push(Commit {
            sha: id.to_string(),
            committed_at,
            subject: if subject.trim().is_empty() {
                id.to_string()
            } else {
                subject
            },
        });
    }
    Ok(result)
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Review {
    pub files: Vec<TurnFile>,
    pub truncated: bool,
    pub base: String,
}

impl Review {
    pub fn checkout(root: &Path, scope: Scope, sha: Option<&str>) -> io::Result<Self> {
        let repo = repository::open(root)?.ok_or_else(|| io::Error::other("No Git checkout"))?;
        let mut options = super::diff_options();
        options.show_untracked_content(true);
        let (mut diff, base) = if let Some(sha) = sha {
            let id = Oid::from_str(sha).map_err(io::Error::other)?;
            let commit = repo.find_commit(id).map_err(io::Error::other)?;
            let parent = commit.parent_id(0).ok();
            let base = Base {
                label: parent.map_or_else(|| "∅".into(), |id| id.to_string()[..7].into()),
                commit: parent,
            };
            let tree = base.tree(&repo)?;
            let target = commit.tree().map_err(io::Error::other)?;
            let diff = repo
                .diff_tree_to_tree(tree.as_ref(), Some(&target), Some(&mut options))
                .map_err(io::Error::other)?;
            (diff, base)
        } else {
            let base = Base::select(&repo, repository::head_commit(&repo)?, scope)?;
            let tree = base.tree(&repo)?;
            let diff = super::checkout_diff(&repo, tree.as_ref(), &mut options, &[])?;
            (diff, base)
        };
        let limited = super::detect_renames_within_budget(&repo, &mut diff)?;
        Self::collect(&repo, &diff, base.label, limited)
    }

    pub fn collect(
        repo: &Repository,
        diff: &Diff<'_>,
        base: String,
        limited: bool,
    ) -> io::Result<Self> {
        let mut result = Self {
            base,
            truncated: limited,
            ..Self::default()
        };
        let mut remaining = MAX_PATCH_BYTES;
        for (index, delta) in diff.deltas().enumerate() {
            if matches!(delta.status(), Delta::Ignored | Delta::Unmodified) {
                continue;
            }
            if result.files.len() == MAX_FILES || remaining == 0 {
                result.truncated = true;
                break;
            }
            let Some(path) = delta
                .new_file()
                .path_bytes()
                .or_else(|| delta.old_file().path_bytes())
            else {
                continue;
            };
            let mut patch = super::load_patch(repo, diff, index)?;
            if patch.kind == PatchKind::Metadata
                && delta.status() == Delta::Modified
                && delta.old_file().mode() == delta.new_file().mode()
            {
                continue;
            }
            if patch.contents.len() > remaining {
                patch
                    .contents
                    .truncate(patch.contents.floor_char_boundary(remaining));
                patch.contents.shrink_to_fit();
                // Rounding the cut to a UTF-8 boundary may leave a few bytes.
                // Do not read the rest of the checkout to fill that gap.
                remaining = 0;
                patch.truncated = true;
            } else {
                remaining -= patch.contents.len();
            }
            result.truncated |= patch.truncated || patch.kind == PatchKind::TooLarge;
            result.files.push(TurnFile {
                path: String::from_utf8_lossy(path).into_owned(),
                patch,
            });
        }
        Ok(result)
    }

    pub fn turn(text: &str) -> io::Result<Self> {
        let complete = text.strip_suffix("\n\n[truncated]").unwrap_or(text);
        let truncated = complete.len() != text.len() || complete.len() > MAX_PATCH_BYTES;
        let input = &complete[..complete.floor_char_boundary(complete.len().min(MAX_PATCH_BYTES))];
        if input.trim().is_empty() {
            return Ok(Self {
                truncated,
                ..Self::default()
            });
        }
        let diff = match Diff::from_buffer(input.as_bytes()) {
            Ok(diff) => diff,
            Err(_) if truncated => {
                // A cut inside a hunk is not a parseable unified diff. Keep its visible bytes.
                return Ok(Self {
                    truncated: true,
                    base: String::new(),
                    files: vec![TurnFile {
                        path: "…".into(),
                        patch: super::FilePatch {
                            kind: PatchKind::Text {
                                added: 0,
                                removed: 0,
                            },
                            contents: input.to_owned(),
                            truncated: true,
                            project_path: None,
                        },
                    }],
                });
            }
            Err(error) => return Err(io::Error::other(error)),
        };
        let files = super::parse_turn(&diff)?;
        Ok(Self {
            truncated: truncated
                || diff.deltas().len() > MAX_FILES
                || files.iter().any(|file| file.patch.truncated),
            files,
            base: String::new(),
        })
    }
}
