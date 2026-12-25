//! Read-only Git queries and live status updates for Web clients.
mod review;
use std::{
    collections::HashMap,
    future::poll_fn,
    io,
    path::{Path, PathBuf},
    task::Poll,
    time::Duration,
};

use actix_web::web;
use futures_util::{StreamExt, stream::LocalBoxStream};
use git2::{BranchType, Repository};
use ice_workspace::repository::{self, Branch, open};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{RequestId, Subscription, chunk, commands, defect, known_cwd_root};
use crate::{ServerState, local::checkout_updates};

pub(super) type Updates = LocalBoxStream<'static, io::Result<Value>>;

enum StatusView {
    Branch,
    Snapshot(repository::CheckoutStats),
    Refresh,
}

pub(super) async fn next(subscriptions: &mut HashMap<RequestId, Subscription>) -> Value {
    let (id, result) = poll_fn(|cx| {
        for (id, subscription) in subscriptions.iter_mut() {
            if let Subscription::Vcs(updates) = subscription
                && let Poll::Ready(Some(result)) = updates.poll_next_unpin(cx)
            {
                return Poll::Ready((id.clone(), result));
            }
        }
        Poll::Pending
    })
    .await;
    match result {
        Ok(event) => chunk(id, [event]),
        Err(error) => {
            subscriptions.remove(&id);
            defect(id, error)
        }
    }
}

pub(super) fn subscribe(
    state: &ServerState,
    payload: Value,
    branch_only: bool,
) -> io::Result<Updates> {
    let cwd = payload["cwd"]
        .as_str()
        .ok_or_else(|| commands::missing("Workspace"))?;
    let root = known_cwd_root(state, cwd)?;
    let mut previous = None;
    Ok(checkout_updates(&root)
        .then(move |stats| live_status(root.clone(), branch_only, stats))
        .filter_map(move |result| {
            let changed = match &result {
                Ok(status) if previous.as_ref() == Some(status) => false,
                Ok(status) => {
                    previous = Some(status.clone());
                    true
                }
                Err(_) => true,
            };
            std::future::ready(changed.then_some(result))
        })
        .boxed_local())
}

async fn live_status(
    root: PathBuf,
    branch_only: bool,
    mut stats: repository::CheckoutStats,
) -> io::Result<Value> {
    let mut retries = 2;
    loop {
        let view = if branch_only {
            StatusView::Branch
        } else {
            StatusView::Snapshot(stats)
        };
        let path = root.clone();
        let result = web::block(move || status(&path, view))
            .await
            .map_err(io::Error::other)?;
        // A file can change between libgit2's stat and patch reads. Retry a
        // cold snapshot before terminating the subscription.
        if retries == 0 || !result.as_ref().is_err_and(checkout_in_motion) {
            return result;
        }
        retries -= 1;
        tokio::time::sleep(Duration::from_millis(250)).await;
        stats = repository::CheckoutStats::default();
    }
}

fn checkout_in_motion(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
        || error
            .get_ref()
            .and_then(|source| source.downcast_ref::<git2::Error>())
            .is_some_and(|source| source.class() == git2::ErrorClass::Filesystem)
}

pub(super) async fn query(state: &ServerState, tag: &str, payload: Value) -> io::Result<Value> {
    let cwd = payload["cwd"]
        .as_str()
        .ok_or_else(|| commands::missing("Workspace"))?;
    let root = known_cwd_root(state, cwd)?;
    let tag = tag.to_owned();
    web::block(move || match tag.as_str() {
        "vcs.listRefs" => refs(&root, commands::decode(payload)?),
        "vcs.refreshBranch" => status(&root, StatusView::Branch).map(|_| Value::Null),
        "vcs.refreshStatus" => status(&root, StatusView::Refresh),
        "review.getDiffPreview" => review::preview(&root, &payload),
        "review.getBranchCommits" => review::commits(&root, &payload),
        _ => Err(commands::missing("Git operation")),
    })
    .await
    .map_err(io::Error::other)?
}

fn primary_remote(repo: &Repository) -> io::Result<Option<String>> {
    let remotes = repo.remotes().map_err(io::Error::other)?;
    let mut first = None;
    for name in remotes.iter() {
        let Some(name) = name.map_err(io::Error::other)? else {
            continue;
        };
        if name == "origin" {
            return Ok(Some(name.to_owned()));
        }
        first.get_or_insert_with(|| name.to_owned());
    }
    Ok(first)
}

fn default_ref(repo: &Repository, remote: Option<&str>) -> Option<String> {
    if let Some(remote) = remote {
        let prefix = format!("refs/remotes/{remote}/");
        if let Ok(reference) = repo.find_reference(&format!("{prefix}HEAD"))
            && let Ok(Some(target)) = reference.symbolic_target()
            && let Some(name) = target.strip_prefix(&prefix)
        {
            return Some(name.to_owned());
        }
    }
    ["main", "master"]
        .into_iter()
        .find(|name| repo.find_branch(name, BranchType::Local).is_ok())
        .map(str::to_owned)
}

fn upstream_counts(repo: &Repository, branch: &str) -> Option<(usize, usize)> {
    let local = repo.find_branch(branch, BranchType::Local).ok()?;
    let upstream = local.upstream().ok()?;
    repo.graph_ahead_behind(local.get().target()?, upstream.get().target()?)
        .ok()
}

fn status(root: &Path, view: StatusView) -> io::Result<Value> {
    let repo = open(root)?;
    let branch = repo
        .as_ref()
        .map(repository::head_branch)
        .transpose()?
        .flatten();
    if matches!(view, StatusView::Branch) {
        return Ok(json!({"isRepo":repo.is_some(), "refName":branch}));
    }

    let mut local = json!({
        "isRepo":repo.is_some(), "refName":branch, "hasPrimaryRemote":false,
        "isDefaultRef":false, "hasWorkingTreeChanges":false,
        "workingTree":{"files":[], "insertions":0, "deletions":0},
    });
    let mut counts = None;
    if let Some(repo) = &repo {
        let remote = primary_remote(repo)?;
        local["hasPrimaryRemote"] = json!(remote.is_some());
        if let Some(branch) = branch.as_deref() {
            local["isDefaultRef"] =
                json!(default_ref(repo, remote.as_deref()).as_deref() == Some(branch));
            counts = upstream_counts(repo, branch);
        }
        let comparison = match &view {
            StatusView::Snapshot(stats) => stats.working_tree_comparison(repo)?,
            _ => repository::working_tree_comparison(repo)?,
        };
        if matches!(view, StatusView::Snapshot(_)) && repository::head_branch(repo)? != branch {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Git branch changed during status read",
            ));
        }
        let files: Vec<_> = comparison
            .files
            .iter()
            .map(|file| {
                let (added, removed) = file.lines.unwrap_or_default();
                json!({"path":file.path, "insertions":added, "deletions":removed})
            })
            .collect();
        local["hasWorkingTreeChanges"] = json!(!files.is_empty());
        local["workingTree"] = json!({
            "rootPath":repo.workdir(), "files":files,
            "insertions":comparison.added, "deletions":comparison.removed,
        });
    }
    let (ahead, behind) = counts.unwrap_or_default();
    let remote = json!({
        "hasUpstream":counts.is_some(), "aheadCount":ahead, "behindCount":behind, "pr":null,
    });
    if matches!(view, StatusView::Snapshot(_)) {
        Ok(json!({"_tag":"snapshot", "local":local, "remote":remote}))
    } else {
        if let (Value::Object(local), Value::Object(remote)) = (&mut local, remote) {
            local.extend(remote);
        }
        Ok(local)
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RefQuery {
    query: String,
    cursor: usize,
    limit: Option<usize>,
    ref_kind: String,
}

fn refs(root: &Path, input: RefQuery) -> io::Result<Value> {
    let Some(repo) = open(root)? else {
        return Ok(
            json!({"isRepo":false, "hasPrimaryRemote":false, "refs":[], "nextCursor":null, "totalCount":0}),
        );
    };
    let current = repository::head_branch(&repo)?;
    let remote = primary_remote(&repo)?;
    let default = default_ref(&repo, remote.as_deref());
    let search = input.query.trim().to_lowercase();
    let mut branches = repository::read_branches(&repo, current.as_deref())?;
    branches.retain(|branch| {
        let include = match input.ref_kind.as_str() {
            "local" => matches!(branch, Branch::Local(_)),
            "remote" => matches!(branch, Branch::Remote(_)),
            _ => true,
        };
        include && (search.is_empty() || branch.name().to_lowercase().contains(&search))
    });
    branches.sort_by_key(
        |branch| !matches!(branch, Branch::Local(name) if Some(name) == current.as_ref()),
    );
    let total = branches.len();
    let limit = input.limit.unwrap_or(100).clamp(1, 200);
    let refs: Vec<_> = branches
        .into_iter()
        .skip(input.cursor)
        .take(limit)
        .map(|branch| {
            let name = branch.name();
            let local = matches!(branch, Branch::Local(_));
            let active = local && Some(name) == current.as_deref();
            let mut item = json!({
                "name":name, "current":active, "isRemote":!local,
                "isDefault":local && Some(name) == default.as_deref(),
                "worktreePath":if active {repo.workdir()} else {None},
            });
            if local {
                if let Ok(upstream) = repo.branch_upstream_name(&format!("refs/heads/{name}"))
                    && let Ok(reference) = upstream.as_str()
                {
                    item["upstreamRef"] = json!(reference);
                }
            } else if let Some((remote, _)) = name.split_once('/') {
                item["remoteName"] = json!(remote);
            }
            item
        })
        .collect();
    let next = input.cursor.saturating_add(refs.len());
    Ok(json!({
        "isRepo":true, "hasPrimaryRemote":remote.is_some(), "refs":refs,
        "isAtRepositoryRoot":repo.workdir().is_some_and(|p| p.canonicalize().ok() == root.canonicalize().ok()),
        "nextCursor":(next < total).then_some(next), "totalCount":total,
    }))
}
