use std::{io, path::PathBuf, sync::Arc};

use ice::{
    client::WorkspaceStrategy,
    environment::ThreadEnvironmentMode,
    orchestration::{
        InteractionMode, ModelSelection, PermissionMode, ThreadMutation, TurnOptions, timestamp,
    },
    provider::ModelConfig,
    workspace,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use crate::{
    ServerState,
    local::Session,
    orchestration::{NewThread, Prompt, QueueChange},
};

use super::projection;

pub(super) fn search_messages(state: &ServerState, payload: Value) -> io::Result<Value> {
    let query = payload["query"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing search text"))?
        .trim()
        .to_lowercase();
    let threads = state.orchestration.read(|ws| ws.threads.clone())?;
    serde_json::to_value(threads.search_messages(&query)?).map_err(io::Error::other)
}

pub(super) async fn reference_files(state: &ServerState, payload: Value) -> io::Result<Value> {
    let project = payload["projectId"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing project"))?;
    let thread = payload["threadId"].as_str();
    let query = payload["query"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing search text"))?
        .to_owned();
    let root = state
        .orchestration
        .read(|ws| {
            let project = ws.projects.get(project)?;
            Some(
                thread
                    .and_then(|id| ws.threads.get(id))
                    .filter(|t| t.project_id == project.id)
                    .and_then(|t| t.metadata.worktree_path.clone())
                    .unwrap_or_else(|| project.root.clone()),
            )
        })?
        .ok_or_else(|| io::Error::other("Unknown project"))?;
    let files = actix_web::web::block(move || workspace::reference_files(&root, &query))
        .await
        .map_err(io::Error::other)??;
    Ok(json!(files))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspacePath {
    project_id: String,
    thread_id: Option<String>,
    path: PathBuf,
    expected_revision: Option<String>,
    text: Option<String>,
    edit: Option<ice_workspace::files::TextEdit>,
    window: Option<ice_workspace::files::WindowRequest>,
    expected_window: Option<String>,
}

pub(super) async fn workspace_files(
    state: &ServerState,
    method: &str,
    payload: Value,
    can_write: bool,
) -> io::Result<Value> {
    let WorkspacePath {
        project_id,
        thread_id,
        path,
        expected_revision,
        text,
        edit,
        window,
        expected_window,
    } = decode(payload)?;
    let root = state
        .orchestration
        .read(|ws| {
            let project = ws.projects.get(&project_id)?;
            if let Some(id) = &thread_id {
                let thread = ws.threads.get(id).filter(|t| t.project_id == project_id)?;
                if let Some(checkout) = &thread.metadata.worktree_path {
                    return Some(checkout.clone());
                }
            }
            Some(project.root.clone())
        })?
        .ok_or_else(|| missing("Project or thread in this environment"))?;
    let list = method == "workspace.listDirectory";
    let save = method == "workspace.saveFile";
    actix_web::web::block(move || {
        let files = ice_workspace::files::WorkspaceFiles(root);
        if list {
            serde_json::to_value(files.list_directory(&path)?).map_err(io::Error::other)
        } else if save {
            if !can_write {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Permission required: filesystem:write",
                ));
            }
            let expected = expected_revision.ok_or_else(|| missing("File revision"))?;
            let revision = match (text, edit) {
                (Some(text), None) => files.save_text(&path, &expected, &text)?,
                (None, Some(edit)) => files.save_edit(&path, &expected, &edit)?,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Expected exactly one file text or edit",
                    ));
                }
            };
            Ok(json!({ "revision": revision }))
        } else {
            let (mut preview, mut window) = if window.is_some() || expected_window.is_some() {
                files.preview_window(&path, window, expected_window.as_deref())?
            } else {
                (files.preview(&path)?, None)
            };
            if !can_write {
                preview.revision = None;
                if let Some(window) = window.as_mut() {
                    window.editable = false;
                }
            }
            let mut result = serde_json::to_value(preview).map_err(io::Error::other)?;
            result["supportsEdits"] = true.into();
            if let Some(window) = window {
                result["window"] = json!(window);
            }
            Ok(result)
        }
    })
    .await
    .map_err(io::Error::other)?
}

pub(super) async fn browse(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: Browse = decode(payload)?;
    let cwd = input.cwd.unwrap_or_else(|| state.cwd.clone());
    let dirs = actix_web::web::block(move || workspace::browse(&input.partial_path, &cwd))
        .await
        .map_err(io::Error::other)??;
    let entries: Vec<_> = dirs
        .directories
        .iter()
        .map(|path| {
            json!({
                "name": path.file_name().and_then(|name| name.to_str()).expect("UTF-8 child directory"),
                "fullPath": path,
            })
        })
        .collect();
    Ok(json!({"parentPath": dirs.parent, "entries": entries}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Browse {
    partial_path: String,
    cwd: Option<PathBuf>,
}

pub(super) async fn project(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: ProjectCommand = decode(payload)?;
    let service = Arc::clone(&state.orchestration);
    match input {
        ProjectCommand::Create {
            project_id,
            title,
            workspace_root,
            create_workspace_root_if_missing,
            default_model_selection,
        } => {
            let cwd = state.cwd.clone();
            let (path, discovered) = actix_web::web::block(move || -> io::Result<_> {
                let path = workspace::open_directory(
                    &workspace_root,
                    &cwd,
                    create_workspace_root_if_missing,
                )?;
                let discovered = crate::local::project_folders::discover(&path);
                Ok((path, discovered))
            })
            .await
            .map_err(io::Error::other)??;
            let (project, _) = service.edit(move |workspace| {
                let created =
                    workspace.add_project(project_id, path, title, default_model_selection)?;
                if let Some(entry) = workspace.projects.get_mut(&created.id) {
                    entry.discovered_folders = discovered;
                    return Ok(entry.clone());
                }
                Ok(created)
            })?;
            Ok(projection::project(&project))
        }
        ProjectCommand::Update {
            project_id,
            title,
            workspace_root,
            default_model_selection,
            auto_pull,
            project_icon,
            favicon_path,
            default_thread_env_mode,
            scripts,
            pinned,
            archived,
        } => {
            let scripts = scripts
                .map(crate::mcp::projects::validate_scripts)
                .transpose()?;
            let resolved_root = if let Some(root) = workspace_root {
                let cwd = state.cwd.clone();
                Some(
                    actix_web::web::block(move || -> io::Result<_> {
                        let root = workspace::open_directory(&root, &cwd, false)?;
                        let discovered = crate::local::project_folders::discover(&root);
                        Ok((root, discovered))
                    })
                    .await
                    .map_err(io::Error::other)??,
                )
            } else {
                None
            };
            let (project, _) = service.edit(move |workspace| {
                if let Some((root, _)) = &resolved_root {
                    crate::mcp::projects::check_root_available(workspace, &project_id, root)?;
                }
                let project = workspace
                    .projects
                    .get_mut(&project_id)
                    .ok_or_else(|| missing("Project"))?;
                if let Some((root, discovered)) = resolved_root {
                    crate::mcp::projects::check_tracked_folders(
                        &root,
                        &project.tracked_folder_names,
                    )?;
                    project.root = root;
                    project.discovered_folders = discovered;
                }
                if let Some(title) = title {
                    let trimmed = title.trim();
                    if trimmed.is_empty() {
                        return Err(invalid("Project title cannot be empty"));
                    }
                    project.title = trimmed.to_owned();
                }
                if let Some(selection) = default_model_selection {
                    project.default_model = selection;
                }
                if let Some(auto_pull) = auto_pull {
                    project.auto_pull = Some(auto_pull);
                }
                if let Some(icon) = project_icon {
                    project.project_icon = icon;
                }
                if let Some(favicon) = favicon_path {
                    project.favicon_path = favicon;
                }
                if let Some(mode) = default_thread_env_mode {
                    project.default_thread_env_mode = mode;
                }
                if let Some(scripts) = scripts {
                    project.scripts = scripts;
                }
                if let Some(pinned) = pinned {
                    project.pinned_at = pinned.then(timestamp);
                }
                if let Some(archived) = archived {
                    project.archived_at = archived.then(timestamp);
                }
                project.updated_at = timestamp();
                Ok(project.clone())
            })?;
            Ok(projection::project(&project))
        }
        ProjectCommand::Delete { project_id, force } => {
            let threads = service.read(|workspace| {
                if !workspace.projects.contains_key(&project_id) {
                    return Err(missing("Project"));
                }
                Ok(workspace
                    .threads
                    .values()
                    .filter(|thread| thread.project_id == project_id && !thread.is_side_chat())
                    .map(|thread| thread.id.clone())
                    .collect::<Vec<_>>())
            })??;
            if !force && !threads.is_empty() {
                return Err(invalid(
                    "The project is not empty; force=true is required to delete it.",
                ));
            }
            if force {
                let session = Session(Arc::clone(&service));
                for id in threads {
                    session.delete_thread(&id).await?;
                }
            }
            let (deleted, _) = service.edit(move |workspace| {
                let project = workspace
                    .projects
                    .get(&project_id)
                    .ok_or_else(|| missing("Project"))?;
                let mut deleted = projection::project(project);
                let remaining: Vec<_> = workspace
                    .threads
                    .values()
                    .filter(|thread| thread.project_id == project_id)
                    .map(|thread| thread.id.clone())
                    .collect();
                if !force && !remaining.is_empty() {
                    return Err(invalid(
                        "The project is not empty; force=true is required to delete it.",
                    ));
                }
                for thread in &remaining {
                    if workspace.threads.contains_key(thread) {
                        workspace.mutate_thread(
                            thread,
                            ThreadMutation::Delete,
                            OffsetDateTime::now_utc(),
                        )?;
                    }
                }
                workspace.projects.remove(&project_id);
                workspace
                    .scheduled_tasks
                    .retain(|_, task| task.project_id != project_id);
                let at = timestamp();
                deleted["updatedAt"] = json!(at);
                deleted["deletedAt"] = json!(at);
                Ok(deleted)
            })?;
            Ok(deleted)
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
enum ProjectCommand {
    #[serde(rename = "project.create")]
    Create {
        project_id: String,
        title: String,
        workspace_root: PathBuf,
        #[serde(default)]
        create_workspace_root_if_missing: bool,
        default_model_selection: Option<ModelSelection>,
    },
    #[serde(rename = "project.update")]
    Update {
        project_id: String,
        title: Option<String>,
        workspace_root: Option<PathBuf>,
        #[serde(default, deserialize_with = "present")]
        default_model_selection: Option<Option<ModelSelection>>,
        auto_pull: Option<bool>,
        #[serde(default, deserialize_with = "present")]
        project_icon: Option<Option<Value>>,
        #[serde(default, deserialize_with = "present")]
        favicon_path: Option<Option<String>>,
        #[serde(default, deserialize_with = "present")]
        default_thread_env_mode: Option<Option<ThreadEnvironmentMode>>,
        scripts: Option<Vec<Value>>,
        pinned: Option<bool>,
        archived: Option<bool>,
    },
    #[serde(rename = "project.delete")]
    Delete {
        project_id: String,
        #[serde(default)]
        force: bool,
    },
}

pub(super) async fn launch(state: &ServerState, payload: Value, client: &str) -> io::Result<Value> {
    let input: Launch = decode(payload)?;
    let mut options = input.model_selection.turn_options(input.runtime_mode)?;
    options.interaction_mode = input.interaction_mode;
    let generate_title = input.generate_title && input.initial_message.is_some();
    let service = state.orchestration.clone();
    let client = client.to_owned();
    let (thread, sequence) = tokio::task::spawn_blocking(move || {
        let (prompt, claims) = input
            .initial_message
            .map(|message| message.into_prompt(None, options, &service, &client))
            .transpose()?
            .unzip();
        let result = service.launch_thread(
            NewThread {
                id: input
                    .thread_id
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                project_id: input.project_id,
                title: input.title,
                model: input.model_selection.selection,
                branch: None,
            },
            prompt,
            Some(input.workspace_strategy),
        )?;
        if let Some(claims) = claims {
            claims.keep();
        }
        Ok::<_, io::Error>(result)
    })
    .await
    .map_err(io::Error::other)??;
    if generate_title {
        state.orchestration.start_initial_title(&thread.id, None);
    }
    Ok(json!({
        "threadId": thread.id, "projection": projection::thread_projection(&thread, None, &state.orchestration.catalog.borrow()),
        "resumed": false, "sequence": sequence,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Launch {
    thread_id: Option<String>,
    project_id: String,
    title: String,
    #[serde(default)]
    generate_title: bool,
    model_selection: ModelConfig,
    runtime_mode: Option<PermissionMode>,
    #[serde(default)]
    interaction_mode: InteractionMode,
    workspace_strategy: WorkspaceStrategy,
    initial_message: Option<TextInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextInput {
    message_id: Option<String>,
    text: String,
    context: Option<Value>,
    #[serde(default)]
    attachments: Vec<Value>,
}

impl TextInput {
    fn into_prompt<'a>(
        self,
        model: Option<ModelSelection>,
        options: TurnOptions,
        service: &'a crate::orchestration::Orchestration,
        client: &str,
    ) -> io::Result<(Prompt, crate::mcp::attachments::Claims<'a>)> {
        let claims =
            crate::mcp::attachments::claim_for_client(&service.uploads, client, self.attachments)?;
        Ok((
            Prompt {
                id: self
                    .message_id
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                text: ice::prompt_context::from_wire(self.text, self.context.as_ref())?,
                attachments: claims.attachments.clone(),
                model,
                options,
                output_schema: None,
            },
            claims,
        ))
    }
}

pub(super) async fn dispatch(
    state: &ServerState,
    payload: Value,
    client: &str,
) -> io::Result<Value> {
    let service = &state.orchestration;
    let sequence = match decode::<ThreadCommand>(payload)? {
        ThreadCommand::UpdateMetadata {
            thread_id,
            command_id,
            title,
            regenerate_title,
            branch,
            worktree_path,
            expected_branch,
            expected_worktree_path,
            expected_empty,
        } => {
            if let Some(branch) = branch {
                if title.is_some() || regenerate_title {
                    return Err(invalid("Update the branch and title separately"));
                }
                let branch = branch
                    .as_deref()
                    .map(|name| require_non_empty(name, "branch"))
                    .transpose()?;
                service
                    .edit(|workspace| {
                        let thread = workspace.thread_mut(&thread_id)?;
                        if expected_empty && (!thread.runs.is_empty() || !thread.queued.is_empty())
                        {
                            return Err(invalid("Thread is no longer empty"));
                        }
                        if expected_branch.is_some_and(|expected| expected != thread.branch)
                            || expected_worktree_path
                                .is_some_and(|expected| expected != thread.metadata.worktree_path)
                        {
                            return Err(invalid("Thread checkout has changed"));
                        }
                        // Web echoes the checkout when recording a branch change before send.
                        // Only a worktree handoff can move the session to another directory.
                        if worktree_path.is_some_and(|path| path != thread.metadata.worktree_path) {
                            return Err(unsupported("Cannot change worktrees via branch metadata"));
                        }
                        if thread.branch != branch {
                            thread.branch = branch;
                            thread.updated_at = timestamp();
                        }
                        Ok(())
                    })?
                    .1
            } else {
                if title.is_some() == regenerate_title {
                    return Err(unsupported("Select either rename or regenerate title"));
                }
                let result = service.update_title(&thread_id, &command_id, title, |_| Ok(()))?;
                return Ok(json!({"sequence": result["sequence"]}));
            }
        }
        ThreadCommand::CheckRollback { thread_id, target } => {
            let available = service.can_rollback(&thread_id, target).await?;
            let sequence = service.read(|workspace| workspace.sequence)?;
            return Ok(json!({"sequence":sequence, "available":available}));
        }
        ThreadCommand::Rollback { thread_id, target } => {
            service.rollback(&thread_id, target).await?
        }
        ThreadCommand::Fork {
            source_thread_id,
            target_thread_id,
            side_chat,
            source_point,
            title,
            workspace_strategy,
        } => {
            Uuid::parse_str(&target_thread_id).map_err(|_| missing("Valid target thread ID"))?;
            if side_chat {
                if source_point != ice::client::ForkPoint::LatestStable
                    || workspace_strategy.is_some()
                {
                    return Err(unsupported(
                        "Side chats require the latest stable turn and the same workspace",
                    ));
                }
                service.side_chat_availability().await?;
                service.fork_side_chat(&source_thread_id, &target_thread_id)?
            } else {
                let request = crate::orchestration::transfer::ForkRequest {
                    target_id: Some(target_thread_id),
                    point: source_point,
                    title,
                    strategy: workspace_strategy,
                    created_by_agent: false,
                };
                service
                    .fork_thread(&source_thread_id, request, |_| Ok(()))
                    .await?
                    .1
            }
        }
        ThreadCommand::RuntimeMode {
            thread_id,
            runtime_mode,
        } => {
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    let Some(mode) = runtime_mode else {
                        return Err(invalid("A runtimeMode is required"));
                    };
                    if !service.permission_supported(&thread.model.instance_id, mode) {
                        return Err(invalid("Unsupported runtime mode for this provider"));
                    }
                    let mut options = thread
                        .metadata
                        .model_options
                        .clone()
                        .or_else(|| thread.local_runs().last().map(|run| run.options.clone()))
                        .unwrap_or_default();
                    options.permissions = Some(mode);
                    service.validate_options(&thread.model, &options)?;
                    thread.metadata.model_options = Some(options);
                    thread.updated_at = timestamp();
                    Ok(())
                })?
                .1
        }
        ThreadCommand::InteractionMode {
            thread_id,
            interaction_mode,
        } => {
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    let mut options = thread
                        .metadata
                        .model_options
                        .clone()
                        .or_else(|| thread.local_runs().last().map(|run| run.options.clone()))
                        .unwrap_or_default();
                    options.interaction_mode = interaction_mode;
                    service.validate_options(&thread.model, &options)?;
                    thread.metadata.model_options = Some(options);
                    thread.updated_at = timestamp();
                    Ok(())
                })?
                .1
        }
        ThreadCommand::Archive { thread_id } => {
            require_normal_thread(service, &thread_id)?;
            Session(Arc::clone(service))
                .mutate_thread(&thread_id, ThreadMutation::Archive(true))?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::Unarchive { thread_id } => {
            require_normal_thread(service, &thread_id)?;
            Session(Arc::clone(service))
                .mutate_thread(&thread_id, ThreadMutation::Archive(false))?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::Delete {
            thread_id,
            only_if_unused: true,
        } => {
            let (_, sequence) = service.delete_thread_if_unused(&thread_id)?;
            sequence
        }
        ThreadCommand::Delete {
            thread_id,
            only_if_unused: false,
        } => {
            Session(Arc::clone(service))
                .delete_thread(&thread_id)
                .await?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::Pin {
            thread_id,
            order_key,
        } => {
            let key = order_key
                .map(|value| require_non_empty(&value, "orderKey"))
                .transpose()?;
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    workspace.mutate_thread(
                        &thread_id,
                        ThreadMutation::Pin(true),
                        OffsetDateTime::now_utc(),
                    )?;
                    if let Some(key) = key {
                        workspace.thread_mut(&thread_id)?.metadata.pin_order_key = Some(key);
                    }
                    Ok(())
                })?
                .1
        }
        ThreadCommand::Unpin { thread_id } => {
            require_normal_thread(service, &thread_id)?;
            Session(Arc::clone(service)).mutate_thread(&thread_id, ThreadMutation::Pin(false))?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::PinReorder {
            thread_id,
            order_key,
        } => {
            let key = require_non_empty(&order_key, "orderKey")?;
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    if thread.metadata.pinned_at.is_none() {
                        return Err(invalid("Only pinned threads can be reordered"));
                    }
                    thread.metadata.pin_order_key = Some(key);
                    Ok(())
                })?
                .1
        }
        ThreadCommand::ActiveReorder {
            thread_id,
            order_key,
        } => {
            let key = require_non_empty(&order_key, "orderKey")?;
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    thread.metadata.active_order_key = Some(key);
                    Ok(())
                })?
                .1
        }
        ThreadCommand::Settle {
            thread_id,
            expected_latest_run_id,
            settled_at,
        } => {
            let custom_settled_at = settled_at
                .as_deref()
                .map(|raw| parse_iso(raw, "settledAt").map(|_| raw.to_owned()))
                .transpose()?;
            let sequence = service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    if let Some(expected) = expected_latest_run_id
                        && thread.local_runs().last().map(|r| r.id) != Some(expected)
                    {
                        return Err(invalid("Thread latest run has changed"));
                    }
                    workspace.mutate_thread(
                        &thread_id,
                        ThreadMutation::Settle,
                        OffsetDateTime::now_utc(),
                    )?;
                    if let Some(at) = custom_settled_at {
                        workspace.thread_mut(&thread_id)?.metadata.settled_at = Some(at);
                    }
                    Ok(())
                })?
                .1;
            if let Err(error) = service.terminals.settle(&thread_id) {
                tracing::warn!(kind = ?error.kind(), "could not settle terminal");
            }
            sequence
        }
        ThreadCommand::Unsettle {
            thread_id,
            restore_unsettled_at,
        } => {
            let restored = match restore_unsettled_at {
                Some(Some(raw)) => {
                    parse_iso(&raw, "restoreUnsettledAt")?;
                    Some(Some(raw))
                }
                Some(None) => Some(None),
                None => None,
            };
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    workspace.mutate_thread(
                        &thread_id,
                        ThreadMutation::Activate,
                        OffsetDateTime::now_utc(),
                    )?;
                    if let Some(restored) = restored {
                        workspace.thread_mut(&thread_id)?.metadata.activated_at = restored;
                    }
                    Ok(())
                })?
                .1
        }
        ThreadCommand::Snooze {
            thread_id,
            snoozed_until,
        } => {
            require_normal_thread(service, &thread_id)?;
            let until = parse_iso(&snoozed_until, "snoozedUntil")?;
            Session(Arc::clone(service))
                .mutate_thread(&thread_id, ThreadMutation::Snooze(until))?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::Unsnooze { thread_id } => {
            require_normal_thread(service, &thread_id)?;
            Session(Arc::clone(service)).mutate_thread(&thread_id, ThreadMutation::Wake)?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::MarkUnread { thread_id } => {
            require_normal_thread(service, &thread_id)?;
            Session(Arc::clone(service))
                .mutate_thread(&thread_id, ThreadMutation::SetUnread(true))?;
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::Create {
            thread_id,
            project_id,
            title,
            model_selection,
        } => {
            service
                .open_thread(
                    NewThread {
                        id: thread_id,
                        project_id,
                        title,
                        model: model_selection,
                        branch: None,
                    },
                    None,
                )?
                .1
        }
        ThreadCommand::Send {
            thread_id,
            model_selection,
            message,
            runtime_mode,
            interaction_mode,
            dispatch_mode,
            delivery_intent,
            fresh_context,
        } => {
            let is_first_side_chat_turn = service.read(|ws| {
                ws.threads
                    .get(&thread_id)
                    .is_some_and(|t| t.is_side_chat() && t.runs.is_empty())
            })?;
            // The web client includes runtime and interaction modes when launching a thread.
            // Subsequent dispatches can omit them, including when appending to an active turn.
            let inherited = service
                .read(|workspace| {
                    let thread = workspace.threads.get(&thread_id)?;
                    let requested = model_selection
                        .as_ref()
                        .map_or(&thread.model, |m| &m.selection);
                    if requested.instance_id != thread.model.instance_id {
                        return None;
                    }
                    thread.metadata.model_options.clone().or_else(|| {
                        thread
                            .local_runs()
                            .last()
                            .filter(|r| r.model.instance_id == requested.instance_id)
                            .map(|r| r.options.clone())
                    })
                })?
                .unwrap_or_default();
            let permission = runtime_mode.or(inherited.permissions);
            let interaction = interaction_mode.unwrap_or(inherited.interaction_mode);
            let mut options = match model_selection.as_ref() {
                Some(model) => model.turn_options(permission)?,
                None => TurnOptions {
                    permissions: permission,
                    ..inherited
                },
            };
            options.interaction_mode = interaction;
            let (prompt, claims) = message.into_prompt(
                model_selection.map(|model| model.selection),
                options,
                service,
                client,
            )?;
            use crate::orchestration::DeliveryMode;
            let mode = match (dispatch_mode, delivery_intent) {
                (None | Some(ice::provider::DispatchMode::StartImmediately), Some(intent)) => {
                    DeliveryMode::ClientIntent(match intent {
                        ClientIntent::Auto => None,
                        ClientIntent::Steer => Some(ice::provider::FollowUp::Steer),
                        ClientIntent::Restart => Some(ice::provider::FollowUp::Restart),
                    })
                }
                (Some(mode), _) => DeliveryMode::Dispatch(mode),
                (None, None) => DeliveryMode::ClientIntent(None),
            };
            service
                .deliver(&thread_id, prompt, mode, fresh_context, |_| Ok(()))
                .await?;
            claims.keep();
            if is_first_side_chat_turn {
                service.start_initial_title(&thread_id, None);
            }
            service.read(|ws| ws.sequence)?
        }
        ThreadCommand::EditQueued {
            thread_id,
            run_id,
            text,
            context,
            attachments,
        } => {
            let claims = if let Some(inputs) = attachments {
                let existing = service
                    .read(|ws| {
                        ws.threads
                            .get(&thread_id)?
                            .queued
                            .iter()
                            .find(|q| q.run.id == run_id && !q.run.is_system_delivery())
                            .map(|q| q.run.attachments.clone())
                    })?
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::NotFound, "The queued message was not found.")
                    })?;
                Some(crate::mcp::attachments::claim_for_queue_edit(
                    &service.uploads,
                    client,
                    inputs,
                    &existing,
                )?)
            } else {
                None
            };
            let change = QueueChange::Edit {
                text: ice::prompt_context::from_wire(text, context.as_ref())?,
                attachments: claims.as_ref().map(|c| c.attachments.clone()),
            };
            let sequence = service.change_queued(&thread_id, run_id, change, |_| Ok(()))?;
            if let Some(claims) = claims {
                claims.keep();
            }
            sequence
        }
        ThreadCommand::RetryUnsent { thread_id, run_id } => {
            service.retry_unsent(&thread_id, run_id)?
        }
        ThreadCommand::CancelQueued { thread_id, run_id } => {
            service.change_queued(&thread_id, run_id, QueueChange::Cancel, |_| Ok(()))?
        }
        ThreadCommand::StartQueued { thread_id, run_id } => {
            service.start_queued(&thread_id, run_id)?
        }
        ThreadCommand::ResumeQueue {
            thread_id,
            expected_run_id,
        } => service.resume_queue(&thread_id, expected_run_id)?,
        ThreadCommand::Promote {
            thread_id,
            queued_run_id,
            target_run_id,
        } => {
            service
                .promote_to_steer(&thread_id, queued_run_id, target_run_id, |_| Ok(()))
                .await?
        }
        ThreadCommand::Interrupt { thread_id, run_id } => service.interrupt(&thread_id, run_id)?,
        ThreadCommand::Respond {
            thread_id,
            request_id,
            answers: Some(answers),
            decision: None,
        } => {
            service
                .answer_questions(&thread_id, request_id, answers, |_| Ok(()))
                .await?
        }
        ThreadCommand::Respond {
            thread_id,
            request_id,
            answers: None,
            decision: Some(decision),
        } => {
            let allowed = match decision.as_str() {
                "accept" => true,
                "decline" | "cancel" => false,
                _ => return Err(unsupported("Choose a one-time approval decision")),
            };
            let (run_id, dismissible_question) = service
                .read(|ws| {
                    let run = ws.threads.get(&thread_id)?.runs.last()?;
                    let is_message_question = run
                        .questions
                        .iter()
                        .any(|q| q.id == request_id && q.message_response);
                    Some((run.id, is_message_question))
                })?
                .ok_or_else(|| missing("Run"))?;
            if !allowed && dismissible_question {
                service.dismiss_question(&thread_id, request_id, |_| Ok(()))?
            } else {
                service.respond_to_approval(&thread_id, run_id, request_id, allowed)?;
                service.read(|ws| ws.sequence)?
            }
        }
        ThreadCommand::Respond { .. } => {
            return Err(unsupported("Expected answers or an approval decision"));
        }
        ThreadCommand::SelectModel {
            thread_id,
            model_selection,
        } => {
            service
                .edit(|workspace| {
                    let (project_id, switching, previous_permissions, previous_interaction) = {
                        let thread = workspace.thread_mut(&thread_id)?;
                        if thread.is_side_chat() {
                            return Err(missing("Thread"));
                        }
                        let previous = thread
                            .metadata
                            .model_options
                            .as_ref()
                            .or_else(|| thread.local_runs().last().map(|run| &run.options));
                        (
                            thread.project_id.clone(),
                            thread.model.instance_id != model_selection.selection.instance_id,
                            previous.and_then(|o| o.permissions),
                            previous.map_or(Default::default(), |o| o.interaction_mode),
                        )
                    };
                    let mut options = model_selection.turn_options(None)?;
                    options.permissions = previous_permissions.filter(|mode| {
                        !switching
                            || service
                                .permission_supported(&model_selection.selection.instance_id, *mode)
                    });
                    options.interaction_mode = if switching {
                        Default::default()
                    } else {
                        previous_interaction
                    };
                    service.validate_model(&model_selection.selection, Some(&project_id))?;
                    service.validate_options(&model_selection.selection, &options)?;
                    service.prepare_provider_switch(
                        workspace,
                        &thread_id,
                        &model_selection.selection,
                        false,
                    )?;
                    let thread = workspace.thread_mut(&thread_id)?;
                    thread.select_model(model_selection.selection)?;
                    thread.metadata.model_options = Some(options);
                    Ok(())
                })?
                .1
        }
        ThreadCommand::Visit {
            thread_id,
            visited_at,
        } => {
            let parsed_visit = visited_at
                .as_deref()
                .map(|raw| parse_iso(raw, "visitedAt").map(|dt| (raw.to_owned(), dt)))
                .transpose()?;
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    thread.metadata.unread = false;
                    let next = match parsed_visit {
                        Some((raw, next_dt)) => {
                            let existing_newer = thread
                                .metadata
                                .last_visited_at
                                .as_deref()
                                .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
                                .is_some_and(|existing| existing > next_dt);
                            if existing_newer { None } else { Some(raw) }
                        }
                        None => Some(timestamp()),
                    };
                    if let Some(at) = next {
                        thread.metadata.last_visited_at = Some(at);
                    }
                    Ok(())
                })?
                .1
        }
    };
    Ok(json!({"sequence": sequence}))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
enum ThreadCommand {
    #[serde(rename = "thread.metadata.update")]
    UpdateMetadata {
        thread_id: String,
        command_id: String,
        title: Option<String>,
        #[serde(default)]
        regenerate_title: bool,
        #[serde(default, deserialize_with = "present")]
        branch: Option<Option<String>>,
        #[serde(default, deserialize_with = "present")]
        worktree_path: Option<Option<PathBuf>>,
        #[serde(default, deserialize_with = "present")]
        expected_branch: Option<Option<String>>,
        #[serde(default, deserialize_with = "present")]
        expected_worktree_path: Option<Option<PathBuf>>,
        #[serde(default)]
        expected_empty: bool,
    },
    #[serde(rename = "thread.rollback.check")]
    CheckRollback {
        thread_id: String,
        #[serde(flatten)]
        target: ice::client::RollbackTarget,
    },
    #[serde(rename = "thread.rollback")]
    Rollback {
        thread_id: String,
        #[serde(flatten)]
        target: ice::client::RollbackTarget,
    },
    #[serde(rename = "thread.fork")]
    Fork {
        source_thread_id: String,
        target_thread_id: String,
        #[serde(default)]
        side_chat: bool,
        source_point: ice::client::ForkPoint,
        title: Option<String>,
        workspace_strategy: Option<WorkspaceStrategy>,
    },
    #[serde(rename = "thread.runtime-mode.set")]
    RuntimeMode {
        thread_id: String,
        runtime_mode: Option<PermissionMode>,
    },
    #[serde(rename = "thread.interaction-mode.set")]
    InteractionMode {
        thread_id: String,
        interaction_mode: InteractionMode,
    },
    #[serde(rename = "thread.archive")]
    Archive { thread_id: String },
    #[serde(rename = "thread.unarchive")]
    Unarchive { thread_id: String },
    #[serde(rename = "thread.delete")]
    Delete {
        thread_id: String,
        #[serde(default)]
        only_if_unused: bool,
    },
    #[serde(rename = "thread.pin")]
    Pin {
        thread_id: String,
        order_key: Option<String>,
    },
    #[serde(rename = "thread.unpin")]
    Unpin { thread_id: String },
    #[serde(rename = "thread.pin.reorder")]
    PinReorder {
        thread_id: String,
        order_key: String,
    },
    #[serde(rename = "thread.active.reorder")]
    ActiveReorder {
        thread_id: String,
        order_key: String,
    },
    #[serde(rename = "thread.settle")]
    Settle {
        thread_id: String,
        expected_latest_run_id: Option<Uuid>,
        settled_at: Option<String>,
    },
    #[serde(rename = "thread.unsettle")]
    Unsettle {
        thread_id: String,
        #[serde(default, deserialize_with = "present")]
        restore_unsettled_at: Option<Option<String>>,
    },
    #[serde(rename = "thread.snooze")]
    Snooze {
        thread_id: String,
        snoozed_until: String,
    },
    #[serde(rename = "thread.unsnooze")]
    Unsnooze { thread_id: String },
    #[serde(rename = "thread.mark-unread")]
    MarkUnread { thread_id: String },
    #[serde(rename = "thread.create")]
    Create {
        thread_id: String,
        project_id: String,
        title: String,
        model_selection: ModelSelection,
    },
    #[serde(rename = "message.dispatch")]
    Send {
        #[serde(default)]
        fresh_context: bool,
        delivery_intent: Option<ClientIntent>,
        dispatch_mode: Option<ice::provider::DispatchMode>,
        thread_id: String,
        model_selection: Option<ModelConfig>,
        runtime_mode: Option<PermissionMode>,
        interaction_mode: Option<InteractionMode>,
        #[serde(flatten)]
        message: TextInput,
    },
    #[serde(rename = "message.retry-unsent")]
    RetryUnsent { thread_id: String, run_id: Uuid },
    #[serde(rename = "queued-run.edit")]
    EditQueued {
        thread_id: String,
        run_id: Uuid,
        text: String,
        context: Option<Value>,
        attachments: Option<Vec<Value>>,
    },
    #[serde(rename = "queued-run.cancel")]
    CancelQueued { thread_id: String, run_id: Uuid },
    #[serde(rename = "queued-run.start")]
    StartQueued { thread_id: String, run_id: Uuid },
    #[serde(rename = "queue.resume")]
    ResumeQueue {
        thread_id: String,
        expected_run_id: Uuid,
    },
    #[serde(rename = "queued-message.promote-to-steer")]
    Promote {
        thread_id: String,
        queued_run_id: Uuid,
        target_run_id: Uuid,
    },
    #[serde(rename = "run.interrupt")]
    Interrupt { thread_id: String, run_id: Uuid },
    #[serde(rename = "runtime-request.respond")]
    Respond {
        thread_id: String,
        request_id: Uuid,
        answers: Option<serde_json::Map<String, Value>>,
        decision: Option<String>,
    },
    #[serde(rename = "thread.model-selection.set")]
    SelectModel {
        thread_id: String,
        model_selection: ModelConfig,
    },
    #[serde(rename = "thread.visit")]
    Visit {
        thread_id: String,
        visited_at: Option<String>,
    },
}

fn require_normal_thread(
    service: &crate::orchestration::Orchestration,
    thread_id: &str,
) -> io::Result<()> {
    service
        .read(|ws| {
            ws.threads
                .get(thread_id)
                .filter(|t| !t.is_side_chat())
                .map(|_| ())
        })?
        .ok_or_else(|| missing("Thread"))
}

fn require_non_empty(value: &str, field: &str) -> io::Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(invalid(format!("{field} cannot be empty")))
    } else {
        Ok(trimmed.to_owned())
    }
}

fn parse_iso(value: &str, field: &str) -> io::Result<OffsetDateTime> {
    OffsetDateTime::parse(value.trim(), &Rfc3339)
        .map_err(|_| invalid(format!("{field} must be a valid RFC 3339 timestamp")))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ClientIntent {
    Auto,
    Steer,
    Restart,
}

pub(super) fn decode<T: DeserializeOwned>(value: Value) -> io::Result<T> {
    serde_json::from_value(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(decoder).map(Some)
}

pub(super) fn missing(resource: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{resource} does not exist"),
    )
}

fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}
