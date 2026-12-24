//! Web's Changes panel compares the checkout with HEAD or a branch's merge base.
use std::{io, path::Path};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use git2::{Delta, Oid, Repository};
use ice::orchestration::timestamp;
use ice_workspace::{
    diff::{self, Base, PatchKind, Scope},
    repository,
};
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};

use crate::rpc::commands::missing;

fn branch_base(repo: &Repository, name: Option<&str>) -> io::Result<Base> {
    let current = repository::head_commit(repo)?;
    let Some(name) = name else {
        return Base::select(repo, current, Scope::Changes);
    };
    if name == "HEAD" {
        return Base::select(repo, current, Scope::Uncommitted);
    }
    let reference = repo
        .find_reference(&format!("refs/heads/{name}"))
        .or_else(|_| repo.find_reference(&format!("refs/remotes/{name}")))
        .ok()
        .and_then(|r| r.peel_to_commit().ok().map(|commit| commit.id()))
        .ok_or_else(|| missing("Base branch"))?;
    let tip = current.ok_or_else(|| missing("HEAD"))?;
    Ok(Base {
        label: name.to_owned(),
        commit: Some(repo.merge_base(tip, reference).map_err(io::Error::other)?),
    })
}

pub(super) fn preview(root: &Path, input: &Value) -> io::Result<Value> {
    let Some(repo) = repository::open(root)? else {
        return Ok(json!({"cwd":root,"generatedAt":timestamp(),"sources":[]}));
    };
    let file = input.get("file");
    let kind = input["file"]["sourceKind"]
        .as_str()
        .or(input["sourceKind"].as_str())
        .unwrap_or("branch-range");
    let (kind, base, commit) = if let Some(sha) = input["commitSha"].as_str() {
        let id = Oid::from_str(sha).map_err(io::Error::other)?;
        let commit = repo.find_commit(id).map_err(io::Error::other)?;
        let parent = commit.parent_id(0).ok();
        (
            "commit",
            Base {
                label: parent.map(|id| id.to_string()).unwrap_or_default(),
                commit: parent,
            },
            Some(commit),
        )
    } else if kind == "working-tree" {
        (
            kind,
            Base::select(&repo, repository::head_commit(&repo)?, Scope::Uncommitted)?,
            None,
        )
    } else if kind == "branch-range" {
        (kind, branch_base(&repo, input["baseRef"].as_str())?, None)
    } else {
        return Err(missing("Diff source"));
    };
    let merge_base = base.commit.map(|id| id.to_string());
    if let Some(expected) = input["mergeBase"].as_str()
        && expected != "HEAD"
        && Some(expected) != merge_base.as_deref()
    {
        return Err(io::Error::other(
            "The branch changed. Refresh the comparison.",
        ));
    }
    let tree = base.tree(&repo)?;
    let mut options = diff::diff_options();
    options
        .show_untracked_content(true)
        .ignore_whitespace(input["ignoreWhitespace"] == true);
    let mut paths = Vec::new();
    if let Some(file) = file {
        let path = file["path"]
            .as_str()
            .filter(|path| !path.is_empty() && !path.contains('\0'))
            .ok_or_else(|| missing("File path"))?;
        paths.push(path.as_bytes());
        if let Some(previous) = file["previousPath"]
            .as_str()
            .filter(|path| !path.contains('\0'))
        {
            paths.push(previous.as_bytes());
        }
    }
    let mut changes = if let Some(commit) = &commit {
        for path in paths {
            options.pathspec(path);
        }
        let target = commit.tree().map_err(io::Error::other)?;
        repo.diff_tree_to_tree(tree.as_ref(), Some(&target), Some(&mut options))
            .map_err(io::Error::other)?
    } else {
        diff::checkout_diff(&repo, tree.as_ref(), &mut options, &paths)?
    };
    diff::detect_renames_within_budget(&repo, &mut changes)?;

    let metadata_only = input["metadataOnly"] == true && file.is_none();
    let mut files = Vec::new();
    let mut patch_text = String::new();
    let mut digest = Context::new(&SHA256);
    let mut truncated = false;
    for (index, delta) in changes.deltas().enumerate() {
        if matches!(delta.status(), Delta::Ignored | Delta::Unmodified) {
            continue;
        }
        if files.len() >= diff::MAX_FILES {
            truncated = true;
            break;
        }
        let Some(path) = delta
            .new_file()
            .path_bytes()
            .or_else(|| delta.old_file().path_bytes())
        else {
            continue;
        };
        let path = String::from_utf8_lossy(path);
        if let Some(file) = file
            && file["path"].as_str() != Some(path.as_ref())
        {
            continue;
        }
        let patch = diff::load_patch(&repo, &changes, index)?;
        let (added, removed) = match patch.kind {
            PatchKind::Text { added, removed } => (added, removed),
            PatchKind::Metadata
                if delta.status() == Delta::Modified
                    && delta.old_file().mode() == delta.new_file().mode() =>
            {
                continue;
            }
            _ => (0, 0),
        };
        let change_type = match delta.status() {
            Delta::Untracked | Delta::Added => "new",
            Delta::Deleted => "deleted",
            Delta::Renamed if added + removed == 0 => "rename-pure",
            Delta::Renamed => "rename-changed",
            _ => "change",
        };
        let previous = if delta.status() == Delta::Renamed {
            delta.old_file().path_bytes().map(String::from_utf8_lossy)
        } else {
            None
        };
        files.push(json!({"path":path, "previousPath":previous, "changeType":change_type, "additions":added, "deletions":removed}));
        digest.update(path.as_bytes());
        digest.update(patch.contents.as_bytes());
        truncated |= patch.truncated || patch.kind == PatchKind::TooLarge;
        if !metadata_only {
            if patch_text.len() + patch.contents.len() <= diff::MAX_PATCH_BYTES {
                patch_text.push_str(&patch.contents);
            } else {
                truncated = true;
            }
        }
    }
    let hash = URL_SAFE_NO_PAD.encode(digest.finish());
    let mut source = json!({
        "id":kind, "kind":kind, "title":if kind=="working-tree" {"Uncommitted"} else {"Changes"},
        "baseRef":base.commit.map(|_| &base.label), "headRef":repository::head_branch(&repo)?,
        "files":files, "patchesDeferred":metadata_only, "truncated":truncated, "diff":patch_text, "diffHash":hash,
    });
    if let Some(commit) = commit {
        source["id"] = json!(commit.id().to_string());
        source["headRef"] = source["id"].clone();
    } else if kind == "branch-range"
        && let Some(id) = merge_base
    {
        source["mergeBase"] = json!(id);
    }
    Ok(json!({"cwd":root, "generatedAt":timestamp(), "sources":[source]}))
}
