//! Import a thread handed off from another environment (`ice_thread_import`).

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use ice::orchestration::{
    ContextTransfer, InteractionMode, PermissionMode, Run, RunStatus, ThreadImportSource,
};
use ring::digest;
use serde::Deserialize;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::{
    super::{
        attachments,
        tools::{self, Context, Error, Result},
        worktrees,
    },
    ModelConfig, defaults,
};
use crate::{
    local::repository,
    orchestration::{NewThread, Prompt},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    environment_id: String,
    thread_id: String,
    handoff_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bundle {
    attachment_id: Uuid,
    branch: Option<String>,
    tip: String,
    snapshot: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportedMessage {
    role: String,
    text: String,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Input {
    source: Source,
    project_id: String,
    title: String,
    model_selection: ModelConfig,
    runtime_mode: Option<PermissionMode>,
    interaction_mode: Option<InteractionMode>,
    worktree_path: Option<PathBuf>,
    branch: Option<String>,
    bundle: Option<Bundle>,
    messages: Vec<ImportedMessage>,
    continuation_prompt: Option<String>,
}

fn imported_thread_id(source: &Source) -> String {
    let payload = format!(
        "{}\n{}\n{}",
        source.environment_id, source.thread_id, source.handoff_id
    );
    let hash = digest::digest(&digest::SHA256, payload.as_bytes());
    let hex: String = hash
        .as_ref()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("thread:import:{hex}")
}

fn git_checked(root: &Path, args: &[&str]) -> io::Result<String> {
    String::from_utf8(repository::checked(root, args)?).map_err(io::Error::other)
}

fn is_commit_oid(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn apply_bundle(
    repo_root: &Path,
    data_dir: &Path,
    preferences: &ice::environment::Preferences,
    bundle: &Bundle,
    bundle_path: &Path,
) -> io::Result<worktrees::Checkout> {
    if !is_commit_oid(&bundle.tip) || !is_commit_oid(&bundle.snapshot) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Bundle tip and snapshot must be full Git commit hashes.",
        ));
    }
    let tip_oid = bundle.tip.to_ascii_lowercase();
    let snapshot_oid = bundle.snapshot.to_ascii_lowercase();

    let target_branch = match bundle
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        Some(branch) => {
            if branch.starts_with('-') || branch == "HEAD" {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Invalid bundle branch name.",
                ));
            }
            git_checked(
                repo_root,
                &["check-ref-format", &format!("refs/heads/{branch}")],
            )
            .map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "Invalid bundle branch name.")
            })?;
            Some(branch.to_owned())
        }
        None => None,
    };

    let bundle_str = bundle_path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Bundle path must be UTF-8."))?;
    git_checked(repo_root, &["bundle", "verify", bundle_str])?;
    let heads_raw = git_checked(repo_root, &["bundle", "list-heads", bundle_str])?;
    let mut snapshot_ref: Option<String> = None;
    let mut tip_ref: Option<String> = None;
    for line in heads_raw.lines().filter(|line| !line.trim().is_empty()) {
        let mut parts = line.split_whitespace();
        let (Some(oid), Some(ref_name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if ref_name.starts_with('-') || ref_name.contains(':') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bundle advertises an invalid reference name.",
            ));
        }
        if oid.eq_ignore_ascii_case(&snapshot_oid) && snapshot_ref.is_none() {
            snapshot_ref = Some(ref_name.to_owned());
        }
        if oid.eq_ignore_ascii_case(&tip_oid) && tip_ref.is_none() {
            tip_ref = Some(ref_name.to_owned());
        }
    }
    let Some(snapshot_ref) = snapshot_ref else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Bundle does not advertise the requested snapshot commit.",
        ));
    };
    git_checked(
        repo_root,
        &["fetch", "--no-tags", "--", bundle_str, &snapshot_ref],
    )?;
    if let Some(ref tip_ref) = tip_ref
        && tip_ref != &snapshot_ref
    {
        git_checked(
            repo_root,
            &["fetch", "--no-tags", "--", bundle_str, tip_ref],
        )?;
    }

    let verified_snapshot = git_checked(
        repo_root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{snapshot_oid}^{{commit}}"),
        ],
    )?
    .trim()
    .to_ascii_lowercase();
    let verified_tip = git_checked(
        repo_root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{tip_oid}^{{commit}}"),
        ],
    )?
    .trim()
    .to_ascii_lowercase();
    if verified_snapshot != snapshot_oid || verified_tip != tip_oid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Bundle commits did not resolve to the requested commit hashes.",
        ));
    }
    if snapshot_oid != tip_oid {
        let parent = git_checked(
            repo_root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{snapshot_oid}^1"),
            ],
        )?
        .trim()
        .to_ascii_lowercase();
        if parent != tip_oid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bundle snapshot commit does not match the requested tip parent.",
            ));
        }
    }

    let worktrees_dir = preferences
        .worktree_directory
        .as_deref()
        .map(ice::runtime::resolve_path)
        .transpose()?
        .unwrap_or_else(|| data_dir.join("worktrees"));
    fs::create_dir_all(&worktrees_dir)?;
    let canonical_root = worktrees_dir.canonicalize()?;
    let directory = tempfile::Builder::new()
        .prefix("handoff-")
        .tempdir_in(&worktrees_dir)?;
    let canonical_dir = directory.path().canonicalize()?;
    if !canonical_dir.starts_with(&canonical_root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Bundle worktree escapes the configured worktree directory.",
        ));
    }
    let worktree_path = directory.path().join("checkout");
    let worktree_str = worktree_path.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "Worktree path must be UTF-8.")
    })?;

    let created_branch = if let Some(ref branch) = target_branch {
        if git_checked(
            repo_root,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                "--",
                worktree_str,
                &tip_oid,
            ],
        )
        .is_ok()
        {
            Some(branch.clone())
        } else {
            git_checked(
                repo_root,
                &["worktree", "add", "--detach", "--", worktree_str, &tip_oid],
            )?;
            None
        }
    } else {
        git_checked(
            repo_root,
            &["worktree", "add", "--detach", "--", worktree_str, &tip_oid],
        )?;
        None
    };

    // Guard the created worktree and branch so any subsequent failure rolls both back.
    let mut checkout = worktrees::Checkout::from_created(
        repo_root.to_owned(),
        worktree_path.clone(),
        worktree_path.clone(),
        None,
        created_branch,
        tip_oid.clone(),
        directory,
    );
    if snapshot_oid != tip_oid {
        git_checked(
            &worktree_path,
            &["read-tree", "--reset", "-u", &snapshot_oid],
        )?;
        git_checked(&worktree_path, &["reset", "--mixed", &tip_oid])?;
    }
    let resolved = ice::workspace::open_directory(&worktree_path, repo_root, false)?;
    checkout.branch = repository::current_branch(&resolved);
    checkout.path = Some(resolved);
    Ok(checkout)
}

fn build_history_runs(
    messages: &[ImportedMessage],
    model: &ice::orchestration::ModelSelection,
    options: &ice::orchestration::TurnOptions,
    thread_id: &str,
) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        match message.role.as_str() {
            "user" => {
                let mut run = Run::new(
                    model.clone(),
                    options.clone(),
                    format!("{thread_id}:imported:{index}"),
                    message.text.clone(),
                    Vec::new(),
                );
                run.requested_at.clone_from(&message.created_at);
                run.started_at = Some(message.created_at.clone());
                run.completed_at = Some(message.created_at.clone());
                run.status = RunStatus::Completed;
                runs.push(run);
            }
            "assistant" => {
                if runs.is_empty() {
                    let mut run = Run::new(
                        model.clone(),
                        options.clone(),
                        format!("{thread_id}:imported:seed-{index}"),
                        String::new(),
                        Vec::new(),
                    );
                    run.requested_at.clone_from(&message.created_at);
                    run.started_at = Some(message.created_at.clone());
                    run.completed_at = Some(message.created_at.clone());
                    run.status = RunStatus::Completed;
                    runs.push(run);
                }
                if let Some(run) = runs.last_mut() {
                    run.update_reply(
                        format!("{thread_id}:imported:reply:{index}"),
                        &message.text,
                        true,
                    );
                    if let Some(reply) = run.replies.last_mut() {
                        reply.created_at.clone_from(&message.created_at);
                        reply.updated_at.clone_from(&message.created_at);
                    }
                    run.completed_at = Some(message.created_at.clone());
                }
            }
            _ => {}
        }
    }
    runs
}

pub(super) async fn run(context: &Context<'_>, input: Input) -> Result<Value> {
    let env_id = tools::text(&input.source.environment_id, "source.environmentId", 128)?.to_owned();
    let src_thread = tools::text(&input.source.thread_id, "source.threadId", 256)?.to_owned();
    let handoff_id = tools::text(&input.source.handoff_id, "source.handoffId", 128)?.to_owned();
    let title = tools::text(&input.title, "title", 512)?.to_owned();
    if input.worktree_path.is_some() && input.bundle.is_some() {
        return Err(Error::invalid(
            "A bundle lands in a new worktree; omit worktreePath.",
        ));
    }
    if input.messages.len() > 2_000 {
        return Err(Error::invalid("messages accepts at most 2000 entries."));
    }
    for message in &input.messages {
        if !matches!(message.role.as_str(), "user" | "assistant") {
            return Err(Error::invalid(
                "Imported message role must be user or assistant.",
            ));
        }
        if message.text.encode_utf16().count() > 200_000 {
            return Err(Error::invalid(
                "Imported message text exceeds 200000 characters.",
            ));
        }
        if OffsetDateTime::parse(&message.created_at, &Rfc3339).is_err() {
            return Err(Error::invalid(
                "Every message needs a createdAt that is a date.",
            ));
        }
    }
    let continuation = input
        .continuation_prompt
        .as_deref()
        .map(|value| tools::text(value, "continuationPrompt", 120_000).map(str::to_owned))
        .transpose()?;

    let thread_id = imported_thread_id(&Source {
        environment_id: env_id.clone(),
        thread_id: src_thread.clone(),
        handoff_id: handoff_id.clone(),
    });
    let continue_message_id = format!("{thread_id}:continue");

    let _guard = context.service.mcp_launch.lock().await;
    let (project, preferences, existing) =
        context.service.read(|workspace| -> io::Result<_> {
            context.authorize_caller(workspace)?;
            let project = workspace
                .projects
                .get(&input.project_id)
                .cloned()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "The project was not found.")
                })?;
            let existing = workspace.threads.get(&thread_id).cloned();
            Ok((project, workspace.environment_preferences.clone(), existing))
        })??;

    if let Some(existing) = existing {
        if existing.project_id != input.project_id {
            return Err(Error::invalid(format!(
                "This handoff was already imported into another project ({}).",
                existing.project_id
            )));
        }
        let run_id = existing
            .runs
            .iter()
            .find(|run| run.message_id == continue_message_id)
            .map(|run| run.id);
        return Ok(json!({
            "threadId": existing.id,
            "projectId": existing.project_id,
            "created": false,
            "runId": run_id,
        }));
    }

    let caller_mode = context
        .caller
        .options
        .permissions
        .unwrap_or(PermissionMode::AutoAcceptEdits);
    let requested_mode = super::target_mode(context, input.runtime_mode)?;
    let interaction = super::target_interaction(context, input.interaction_mode)?;

    let model = input.model_selection.selection.clone();
    context
        .service
        .validate_model(&model, Some(&input.project_id))?;
    let offered_mode = {
        let catalogs = context.service.catalog.borrow();
        let catalog = catalogs.get(&model.instance_id).ok_or_else(|| {
            Error::code(
                "provider_unavailable",
                "The target provider is unavailable.",
            )
        })?;
        ice_code_mcp::delegation::runtime_mode(
            catalog.driver,
            caller_mode.min_by_rank(requested_mode),
            None,
        )?
    };
    let mut options = input.model_selection.turn_options(Some(offered_mode))?;
    options.permissions = Some(offered_mode);
    options.interaction_mode = interaction;
    context.service.validate_options(&model, &options)?;

    let (worktree_path, branch, created_checkout) = if let Some(bundle) = input.bundle {
        let pending = attachments::take_pending_bundle(context, bundle.attachment_id)?;
        let root = project.root.clone();
        let data = context.service.userdata().to_path_buf();
        let prefs = preferences.clone();
        let bundle_path = pending.path.clone();
        let checkout = tokio::task::spawn_blocking(move || {
            apply_bundle(&root, &data, &prefs, &bundle, &bundle_path)
        })
        .await
        .map_err(io::Error::other)??;
        (
            checkout.path.clone(),
            checkout.branch.clone(),
            Some(checkout),
        )
    } else if let Some(worktree_path) = input.worktree_path {
        let root = project.root.clone();
        let data = context.service.userdata().to_path_buf();
        let branch = input.branch.clone();
        let checkout = tokio::task::spawn_blocking(move || {
            worktrees::prepare(
                &root,
                &data,
                worktrees::Strategy::ExistingWorktree {
                    worktree_path,
                    branch,
                },
                &preferences,
            )
        })
        .await
        .map_err(io::Error::other)??;
        (
            checkout.path.clone(),
            checkout.branch.clone(),
            Some(checkout),
        )
    } else {
        let root = project.root.clone();
        let data = context.service.userdata().to_path_buf();
        let branch = input.branch.clone();
        let checkout = tokio::task::spawn_blocking(move || {
            worktrees::prepare(
                &root,
                &data,
                worktrees::Strategy::Root { branch },
                &preferences,
            )
        })
        .await
        .map_err(io::Error::other)??;
        (
            checkout.path.clone(),
            checkout.branch.clone(),
            Some(checkout),
        )
    };

    let history_runs = build_history_runs(&input.messages, &model, &options, &thread_id);
    let inherited_count = history_runs.len();
    let prompt = continuation.map(|text| Prompt {
        id: continue_message_id.clone(),
        text,
        attachments: Vec::new(),
        model: None,
        options: options.clone(),
        output_schema: None,
    });
    let import_source = ThreadImportSource {
        environment_id: env_id,
        thread_id: src_thread,
        handoff_id,
    };

    let (thread, _) = context.service.open_thread_with(
        NewThread {
            id: thread_id.clone(),
            project_id: input.project_id.clone(),
            title,
            model,
            branch,
        },
        prompt,
        |workspace, created| {
            context.authorize_caller(workspace)?;
            if created {
                let thread = workspace.thread_mut(&thread_id)?;
                thread.metadata.created_by_agent = true;
                thread.metadata.model_options = Some(options.clone());
                thread.metadata.worktree_path = worktree_path.clone();
                thread.metadata.imported_from = Some(import_source.clone());
                thread.metadata.inherited_runs = inherited_count;
                if !history_runs.is_empty() {
                    let portable =
                        crate::orchestration::transfer::portable_context(thread, &history_runs);
                    let mut combined = history_runs.clone();
                    combined.append(&mut thread.runs);
                    thread.runs = combined;
                    workspace.context_transfers.push(ContextTransfer {
                        id: Uuid::new_v4(),
                        source_thread: import_source.thread_id.clone(),
                        target_thread: thread_id.clone(),
                        status: "resolved_portable".into(),
                        context: Some(portable),
                    });
                }
            }
            Ok(())
        },
    )?;
    if let Some(checkout) = created_checkout {
        checkout.keep();
    }
    let _ = defaults(&thread);
    let run_id = thread
        .runs
        .iter()
        .find(|run| run.message_id == continue_message_id)
        .map(|run| run.id);
    Ok(json!({
        "threadId": thread.id,
        "projectId": thread.project_id,
        "created": true,
        "runId": run_id,
    }))
}

trait MinRank {
    fn min_by_rank(self, other: Self) -> Self;
}

impl MinRank for PermissionMode {
    fn min_by_rank(self, other: Self) -> Self {
        if tools::runtime_rank(self) <= tools::runtime_rank(other) {
            self
        } else {
            other
        }
    }
}
