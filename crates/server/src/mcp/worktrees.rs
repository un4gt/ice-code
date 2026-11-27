use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::{
    terminal::{Key, MAX_HISTORY_BYTES},
    workspace,
};
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
};
use crate::{
    local::repository,
    terminal::{Launch, OpenMode},
};

pub(super) fn definitions() -> Vec<Value> {
    let field = json!({"type":"string"});
    vec![
        tools::local_definition(
            "ice_worktree_status",
            "Report this thread's workspace, branch, and startFromOrigin default.",
            json!({}),
            &[],
            true,
        ),
        tools::definition(
            "ice_worktree_list",
            "List branch refs and checkout paths for a thread's project.",
            json!({"threadId":field,"query":field,"cursor":{"type":"integer","minimum":0},
                "limit":{"type":"integer","minimum":1,"maximum":200},"refKind":{"enum":["all","local","remote"]},
                "includeMatchingRemoteRefs":{"type":"boolean"}}),
            &[],
            true,
        ),
        tools::local_definition(
            "ice_worktree_handoff",
            "Move this thread into a new Git worktree and end the live turn. Pass continuationPrompt to resume there automatically.",
            json!({"branch":field,"baseRef":field,"startFromOrigin":{"type":"boolean"},
                "runSetupScript":{"type":"boolean"},"continuationPrompt":field}),
            &["branch"],
            false,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Strategy {
    Root {
        branch: Option<String>,
    },
    ExistingWorktree {
        worktree_path: PathBuf,
        branch: Option<String>,
    },
    Worktree {
        base_ref: String,
        branch: Option<String>,
        start_from_origin: Option<bool>,
        repositories: Option<Vec<Value>>,
    },
}

pub(super) fn strategy_schema() -> Value {
    json!({"type":"object","properties":{
        "type":{"enum":["root","existing_worktree","worktree"]},"branch":{"type":"string"},
        "worktreePath":{"type":"string"},"baseRef":{"type":"string"},"startFromOrigin":{"type":"boolean"},
        "repositories":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}}},
        "required":["type"]})
}

pub(crate) struct Checkout {
    pub(crate) path: Option<PathBuf>,
    pub(crate) branch: Option<String>,
    pub(super) from_origin: bool,
    created: Option<Created>,
}

impl Checkout {
    pub(super) fn created_new(&self) -> bool {
        self.created.is_some()
    }

    pub(crate) fn keep(mut self) {
        if let Some(mut created) = self.created.take()
            && let Some(directory) = created.directory.take()
        {
            let _ = directory.keep();
        }
    }
}

struct Created {
    root: PathBuf,
    path: PathBuf,
    branch: String,
    commit: String,
    directory: Option<tempfile::TempDir>,
}

impl Drop for Created {
    fn drop(&mut self) {
        if self.directory.is_none() {
            return;
        }
        if let Some(path) = self.path.to_str()
            && git(&self.root, &["worktree", "remove", "--force", "--", path]).is_ok()
        {
            let _ = git(
                &self.root,
                &[
                    "update-ref",
                    "-d",
                    &format!("refs/heads/{}", self.branch),
                    &self.commit,
                ],
            );
        }
    }
}

pub(crate) fn prepare(
    root: &Path,
    data: &Path,
    strategy: Strategy,
    preferences: &t3coder_core::environment::Preferences,
) -> io::Result<Checkout> {
    match strategy {
        Strategy::Root { branch } => Ok(Checkout {
            path: None,
            branch: branch.or_else(|| repository::current_branch(root)),
            from_origin: false,
            created: None,
        }),
        Strategy::ExistingWorktree {
            worktree_path,
            branch,
        } => {
            let path = workspace::open_directory(&worktree_path, root, false)?;
            let git_worktrees = worktree_paths(root)?;
            if !git_worktrees.iter().any(|(candidate, _)| {
                workspace::open_directory(candidate, root, false)
                    .is_ok_and(|candidate| candidate == path)
            }) {
                return Err(invalid(
                    "worktreePath must be one of this project's Git worktrees.",
                ));
            }
            let current = repository::current_branch(&path);
            if branch.is_some() && branch != current {
                return Err(invalid(
                    "The specified branch is not checked out in this worktree.",
                ));
            }
            Ok(Checkout {
                path: Some(path),
                branch: current,
                from_origin: false,
                created: None,
            })
        }
        Strategy::Worktree {
            base_ref,
            branch,
            start_from_origin,
            repositories,
        } => {
            if repositories.is_some_and(|repositories| !repositories.is_empty()) {
                return Err(invalid(
                    "Select a single Git project's checkout for this worktree.",
                ));
            }
            let base = base_ref.trim();
            if base.is_empty() || base == "-" {
                return Err(invalid("Pass a Git branch, tag, or commit as baseRef."));
            }
            let branch = branch.unwrap_or_else(|| format!("ice/{}", Uuid::new_v4().simple()));
            if branch.starts_with('-') || branch == "HEAD" {
                return Err(invalid("Invalid worktree branch name."));
            }
            git(root, &["check-ref-format", &format!("refs/heads/{branch}")])
                .map_err(|_| invalid("Invalid worktree branch name."))?;
            let remote_commit =
                if start_from_origin.unwrap_or(preferences.new_worktrees_start_from_origin) {
                    fetch_base(root, base)?
                } else {
                    None
                };
            let from_origin = remote_commit.is_some();
            let commit = remote_commit.map_or_else(|| resolve_commit(root, base), Ok)?;
            let worktrees = preferences
                .worktree_directory
                .as_deref()
                .map(t3coder_core::runtime::resolve_path)
                .transpose()?
                .unwrap_or_else(|| data.join("worktrees"));
            fs::create_dir_all(&worktrees)?;
            let directory = tempfile::tempdir_in(worktrees)?;
            let path = directory.path().join("checkout");
            let name = path
                .to_str()
                .ok_or_else(|| invalid("The worktree path must be UTF-8."))?;
            git(
                root,
                &["worktree", "add", "-b", &branch, "--", name, &commit],
            )?;
            let created = Created {
                root: root.to_owned(),
                path: path.clone(),
                branch: branch.clone(),
                commit,
                directory: Some(directory),
            };
            let path = workspace::open_directory(&path, root, false)?;
            Ok(Checkout {
                path: Some(path),
                branch: Some(branch),
                from_origin,
                created: Some(created),
            })
        }
    }
}

fn resolve_commit(root: &Path, base: &str) -> io::Result<String> {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )
    .map(|sha| sha.trim().to_owned())
}

fn fetch_base(root: &Path, base: &str) -> io::Result<Option<String>> {
    let remotes = git(root, &["remote"])?;
    let remotes: Vec<_> = remotes.lines().collect();
    let base = base.strip_prefix("refs/remotes/").unwrap_or(base);
    let (remote, branch) = if let Some((remote, branch)) = base
        .split_once('/')
        .filter(|(name, _)| remotes.contains(name))
    {
        (remote, branch)
    } else {
        let Some(remote) = remotes
            .iter()
            .find(|remote| **remote == "origin")
            .or(remotes.first())
        else {
            return Ok(None);
        };
        (*remote, base.strip_prefix("refs/heads/").unwrap_or(base))
    };
    let ref_name = format!("refs/heads/{branch}");
    if git(root, &["check-ref-format", &ref_name]).is_err()
        || resolve_commit(root, &format!("refs/remotes/{remote}/{branch}")).is_err()
    {
        return Ok(None);
    }
    git(root, &["fetch", "--no-tags", "--", remote, &ref_name])?;
    resolve_commit(root, "FETCH_HEAD").map(Some)
}

fn worktree_paths(root: &Path) -> io::Result<Vec<(PathBuf, Option<String>)>> {
    let raw = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(raw
        .split("\0\0")
        .filter_map(|record| {
            let mut fields = record.split('\0');
            let path = fields.next()?.strip_prefix("worktree ")?;
            let branch = fields
                .find_map(|field| field.strip_prefix("branch refs/heads/"))
                .map(str::to_owned);
            Some((PathBuf::from(path), branch))
        })
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    thread_id: Option<String>,
    query: Option<String>,
    cursor: Option<usize>,
    limit: Option<usize>,
    ref_kind: Option<RefKind>,
    include_matching_remote_refs: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum RefKind {
    #[default]
    All,
    Local,
    Remote,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Handoff {
    branch: String,
    base_ref: Option<String>,
    start_from_origin: Option<bool>,
    run_setup_script: Option<bool>,
    continuation_prompt: Option<String>,
}

pub(super) async fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    match name {
        "ice_worktree_list" => list(context, tools::decode(arguments)?).await,
        "ice_worktree_handoff" => handoff(context, tools::decode(arguments)?).await,
        "ice_worktree_status" => {
            let (root, path, branch, origin) =
                context.service.read(|workspace| -> io::Result<_> {
                    let thread = context.active_caller(workspace)?;
                    let project = &workspace.projects[&thread.project_id];
                    Ok((
                        project.root.clone(),
                        thread.metadata.worktree_path.clone(),
                        thread.branch.clone(),
                        workspace
                            .environment_preferences
                            .new_worktrees_start_from_origin,
                    ))
                })??;
            let cwd = path.clone().unwrap_or_else(|| root.clone());
            let branch =
                tokio::task::spawn_blocking(move || repository::current_branch(&cwd).or(branch))
                    .await
                    .map_err(io::Error::other)?;
            Ok(
                json!({"attached":path.is_some(),"worktreePath":path,"branch":branch,"projectWorkspaceRoot":root,"defaultStartFromOrigin":origin}),
            )
        }
        _ => Err(Error::invalid("Unknown Ice Code worktree tool")),
    }
}

async fn list(context: &Context<'_>, input: List) -> Result<Value> {
    let id = context.thread_id(input.thread_id.as_deref());
    let (root, cwd) = context.service.read(|workspace| -> io::Result<_> {
        let thread = tools::thread(workspace, id)?;
        let root = workspace.projects[&thread.project_id].root.clone();
        Ok((
            root.clone(),
            thread.metadata.worktree_path.clone().unwrap_or(root),
        ))
    })??;
    let query = input
        .query
        .as_deref()
        .map(|query| tools::text(query, "query", 256))
        .transpose()?
        .map(str::to_lowercase);
    let limit = tools::page_limit(input.limit, 40, 200)?;
    let cursor = input.cursor.unwrap_or_default();
    let ref_kind = input.ref_kind.unwrap_or_default();
    let output = tokio::task::spawn_blocking(move || -> io::Result<_> {
        let repo = git(&cwd, &["rev-parse","--show-toplevel"]).ok();
        let mut refs = Vec::new();
        let mut has_remote = false;
        let mut at_root = false;
        if let Some(repo) = &repo {
            has_remote = !git(&cwd, &["remote"])?.trim().is_empty();
            at_root = workspace::open_directory(Path::new(repo.trim()), &cwd, false)? == cwd;
            let checkouts: BTreeMap<_, _> = worktree_paths(&root)?.into_iter()
                .filter_map(|(path, branch)| Some((branch?, path))).collect();
            let current = repository::current_branch(&cwd);
            let default = git(&cwd, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).ok()
                .and_then(|name| name.trim().strip_prefix("refs/remotes/origin/").map(str::to_owned))
                .or_else(|| ["main","master"].into_iter().find(|name| resolve_commit(&cwd, &format!("refs/heads/{name}")).is_ok()).map(str::to_owned));
            let rows = git(&cwd, &["for-each-ref","--format=%(refname)%09%(upstream)%09%(symref)","refs/heads","refs/remotes"])?;
            for row in rows.lines() {
                let mut fields = row.split('\t');
                let reference = fields.next().unwrap_or_default();
                let upstream = fields.next().filter(|name| !name.is_empty());
                if fields.next().is_some_and(|symref| !symref.is_empty()) { continue; }
                let remote = reference.starts_with("refs/remotes/");
                let Some(name) = reference.strip_prefix(if remote { "refs/remotes/" } else { "refs/heads/" }) else { continue; };
                if (remote && matches!(ref_kind, RefKind::Local) && !(input.include_matching_remote_refs == Some(true) && query.is_some()))
                    || (!remote && matches!(ref_kind, RefKind::Remote))
                    || query.as_ref().is_some_and(|query| !name.to_lowercase().contains(query))
                { continue; }
                let mut item = json!({"name":name,"current":!remote && current.as_deref()==Some(name),
                    "isDefault":!remote && default.as_deref()==Some(name),"worktreePath":checkouts.get(name)});
                if remote {
                    item["isRemote"] = json!(true);
                    item["remoteName"] = json!(name.split_once('/').map(|(remote, _)| remote));
                    item["upstreamRef"] = json!(reference);
                } else if let Some(upstream) = upstream {
                    item["upstreamRef"] = json!(upstream);
                }
                refs.push(item);
            }
        }
        let total = refs.len();
        let refs: Vec<_> = refs.into_iter().skip(cursor).take(limit).collect();
        let next = cursor.saturating_add(refs.len());
        Ok(json!({"isAtRepositoryRoot":at_root,"refs":refs,"isRepo":repo.is_some(),"hasPrimaryRemote":has_remote,
            "nextCursor":(next<total).then_some(next),"totalCount":total}))
    }).await.map_err(io::Error::other)??;
    Ok(output)
}

async fn handoff(context: &Context<'_>, input: Handoff) -> Result<Value> {
    let branch = tools::text(&input.branch, "branch", 255)?.to_owned();
    let continuation = input
        .continuation_prompt
        .as_deref()
        .map(|prompt| tools::text(prompt, "continuationPrompt", 120_000))
        .transpose()?
        .map(str::to_owned);
    let (project, preferences) = context.service.read(|workspace| -> io::Result<_> {
        let thread = context.active_caller(workspace)?;
        if thread.metadata.worktree_path.is_some() {
            return Err(invalid("This thread already has a worktree."));
        }
        Ok((
            workspace.projects[&thread.project_id].clone(),
            workspace.environment_preferences.clone(),
        ))
    })??;
    let root = project.root.clone();
    let data = context.service.userdata().to_owned();
    let (checkout, base_ref) = tokio::task::spawn_blocking(move || -> io::Result<_> {
        let base = input
            .base_ref
            .or_else(|| repository::current_branch(&root))
            .ok_or_else(|| invalid("Pass baseRef when the project has no checked-out branch."))?;
        let checkout = prepare(
            &root,
            &data,
            Strategy::Worktree {
                base_ref: base.clone(),
                branch: Some(branch),
                start_from_origin: input.start_from_origin,
                repositories: None,
            },
            &preferences,
        )?;
        Ok((checkout, base))
    })
    .await
    .map_err(io::Error::other)??;
    let path = checkout.path.clone().expect("created worktree");
    let branch = checkout.branch.clone().expect("created branch");
    let from_origin = checkout.from_origin;
    let continuation_status = if continuation.is_some() {
        json!({"status":"scheduled","delivery":"queued"})
    } else {
        json!({"status":"skipped"})
    };
    context.service.edit(|workspace| {
        let thread = context.active_caller(workspace)?;
        if thread.metadata.worktree_path.is_some() {
            return Err(invalid("This thread already has a worktree."));
        }
        let options = threads::defaults(thread);
        let thread = workspace.thread_mut(&context.caller.thread_id)?;
        thread.metadata.worktree_path = Some(path.clone());
        thread.branch = Some(branch.clone());
        if let Some(prompt) = continuation {
            use t3coder_core::orchestration::{MessageDelivery, QueuedRun, Run};
            let mut run = Run::new(
                thread.model.clone(),
                options,
                Uuid::new_v4().to_string(),
                prompt,
                Vec::new(),
            );
            run.delivery = Some(MessageDelivery::Queued);
            thread.queued.insert(
                0,
                QueuedRun {
                    run,
                    fresh_context: false,
                },
            );
            thread.metadata.queue_held = false;
        }
        Ok(())
    })?;
    checkout.keep();
    let setup = if input.run_setup_script == Some(false) {
        json!({"status":"skipped"})
    } else {
        setup_script(context, &context.caller.thread_id, &path, &project.scripts).await
    };
    context
        .service
        .interrupt(&context.caller.thread_id, context.caller.run_id)?;
    Ok(
        json!({"worktreePath":path,"branch":branch,"baseRef":base_ref,"startedFromOrigin":from_origin,
        "setupScript":setup,"continuation":continuation_status,
        "note":"Handoff recorded. The current turn ends and the conversation resumes in the worktree on the next turn."}),
    )
}

pub(super) async fn setup_script(
    context: &Context<'_>,
    thread: &str,
    path: &Path,
    scripts: &[Value],
) -> Value {
    let Some(script) = scripts
        .iter()
        .find(|script| script["runOnWorktreeCreate"] == true)
    else {
        return json!({"status":"no-script"});
    };
    let Some(command) = script["command"]
        .as_str()
        .filter(|command| !command.trim().is_empty())
    else {
        return json!({"status":"failed","detail":"The setup script has no command."});
    };
    let name = script["name"].as_str().unwrap_or("Setup").to_owned();
    let key = Key {
        thread_id: thread.to_owned(),
        terminal_id: Uuid::new_v4().to_string(),
    };
    let terminal_id = key.terminal_id.clone();
    let path = path.to_owned();
    let service = context.service.clone();
    let mut command = command.as_bytes().to_vec();
    command.push(b'\r');
    let result = tokio::task::spawn_blocking(move || {
        service.open_terminal(
            key.clone(),
            Launch {
                cwd: Some(path),
                ..Default::default()
            },
            OpenMode::Open,
            MAX_HISTORY_BYTES,
        )?;
        service.terminals.write(&key, command, false, None)
    })
    .await
    .map_err(io::Error::other)
    .and_then(|result| result);
    match result {
        Ok(()) => json!({"status":"started","scriptName":name,"terminalId":terminal_id}),
        Err(error) => json!({"status":"failed","detail":error.to_string()}),
    }
}

fn git(root: &Path, args: &[&str]) -> io::Result<String> {
    String::from_utf8(repository::checked(root, args)?).map_err(io::Error::other)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
