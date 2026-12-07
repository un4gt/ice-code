use std::{io, path::PathBuf, sync::Arc};

use ice::{
    orchestration::{InteractionMode, ModelSelection, PermissionMode, TurnOptions, timestamp},
    provider::ModelConfig,
    workspace,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    ServerState,
    orchestration::{NewThread, Prompt},
};

use super::projection;

pub(super) fn search_messages(state: &ServerState, payload: Value) -> io::Result<Value> {
    let query = payload["query"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing search text"))?
        .trim()
        .to_lowercase();
    state
        .orchestration
        .read(|ws| {
            ws.threads
                .values()
                .filter(|t| !query.is_empty() && !t.is_side_chat())
                .filter_map(|t| {
                    ice::orchestration::message_matches(t, &query)
                        .next_back()
                        .map(|hit| (t.id.clone(), hit))
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        })
        .and_then(|hits| serde_json::to_value(hits).map_err(io::Error::other))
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
    let (project, _) = match input {
        ProjectCommand::Create {
            project_id,
            title,
            workspace_root,
            create_workspace_root_if_missing,
            default_model_selection,
        } => {
            let cwd = state.cwd.clone();
            let path = actix_web::web::block(move || {
                workspace::open_directory(&workspace_root, &cwd, create_workspace_root_if_missing)
            })
            .await
            .map_err(io::Error::other)??;
            service.edit(move |workspace| {
                workspace.add_project(project_id, path, title, default_model_selection)
            })?
        }
        ProjectCommand::Update {
            project_id,
            title,
            default_model_selection,
        } => service.edit(move |workspace| {
            let project = workspace
                .projects
                .get_mut(&project_id)
                .ok_or_else(|| missing("Project"))?;
            if let Some(title) = title {
                project.title = title;
            }
            if let Some(selection) = default_model_selection {
                project.default_model = selection;
            }
            project.updated_at = timestamp();
            Ok(project.clone())
        })?,
    };
    Ok(projection::project(&project))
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
        #[serde(default, deserialize_with = "present")]
        default_model_selection: Option<Option<ModelSelection>>,
    },
}

pub(super) fn launch(state: &ServerState, payload: Value, client: &str) -> io::Result<Value> {
    let input: Launch = decode(payload)?;
    if input.workspace_strategy.kind != "root" {
        return Err(unsupported(
            "Choose the project's local folder for this thread",
        ));
    }
    let mut options = input.model_selection.turn_options(input.runtime_mode)?;
    options.interaction_mode = input.interaction_mode;
    let (prompt, claims) = input
        .initial_message
        .map(|message| message.into_prompt(None, options, state, client))
        .transpose()?
        .unzip();
    let generate_title = input.generate_title && prompt.is_some();
    let (thread, sequence) = state.orchestration.open_thread(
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
    )?;
    if let Some(claims) = claims {
        claims.keep();
    }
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
struct WorkspaceStrategy {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextInput {
    message_id: Option<String>,
    text: String,
    #[serde(default)]
    attachments: Vec<Value>,
}

impl TextInput {
    fn into_prompt<'a>(
        self,
        model: Option<ModelSelection>,
        options: TurnOptions,
        state: &'a ServerState,
        client: &str,
    ) -> io::Result<(Prompt, crate::mcp::attachments::Claims<'a>)> {
        let claims = crate::mcp::attachments::claim_for_client(
            &state.orchestration.uploads,
            client,
            self.attachments,
        )?;
        Ok((
            Prompt {
                id: self
                    .message_id
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                text: self.text,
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
        } => {
            if title.is_some() == regenerate_title {
                return Err(unsupported("Select either rename or regenerate title"));
            }
            let result = service.update_title(&thread_id, &command_id, title, |_| Ok(()))?;
            return Ok(json!({"sequence": result["sequence"]}));
        }
        ThreadCommand::Fork {
            source_thread_id,
            target_thread_id,
            side_chat: true,
            source_point,
        } if source_point["type"] == "latest_stable" => {
            Uuid::parse_str(&target_thread_id).map_err(|_| missing("Valid side chat ID"))?;
            service.side_chat_availability().await?;
            service.fork_side_chat(&source_thread_id, &target_thread_id)?
        }
        ThreadCommand::Fork { .. } => {
            return Err(unsupported(
                "Only latest-stable side chat forks are supported here",
            ));
        }
        ThreadCommand::SideMode { thread_id } => service
            .read(|ws| {
                ws.threads
                    .get(&thread_id)
                    .filter(|t| t.is_side_chat())
                    .map(|_| ws.sequence)
            })?
            .ok_or_else(|| unsupported("Side chat uses its fixed read-only mode"))?,
        ThreadCommand::Discard {
            thread_id,
            only_if_unused: true,
        } => {
            service
                .edit(|ws| {
                    if let Some(thread) = ws.threads.get(&thread_id) {
                        if !thread.is_side_chat() {
                            return Err(unsupported("Expected an unused side chat"));
                        }
                        if thread.runs.is_empty() {
                            ws.threads.remove(&thread_id);
                        }
                    }
                    Ok(())
                })?
                .1
        }
        ThreadCommand::Discard { .. } => return Err(unsupported("Expected an unused side chat")),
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
            if let Some(parent) = service.read(|ws| {
                ws.threads
                    .get(&thread_id)
                    .and_then(|t| t.side_chat.as_ref().map(|side| side.parent_id.clone()))
            })? {
                service.side_chat_availability().await?;
                let (prompt, claims) =
                    message.into_prompt(None, Default::default(), state, client)?;
                service.send_side_chat(&parent, Some(&thread_id), None, prompt)?;
                claims.keep();
                return Ok(json!({"sequence":service.read(|ws|ws.sequence)?}));
            }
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
                state,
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
            service.read(|ws| ws.sequence)?
        }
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
        ThreadCommand::Visit { thread_id } => service
            .read(|workspace| {
                workspace
                    .threads
                    .get(&thread_id)
                    .filter(|thread| !thread.is_side_chat())
                    .map(|_| workspace.sequence)
            })?
            .ok_or_else(|| missing("Thread"))?,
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
    },
    #[serde(rename = "thread.fork")]
    Fork {
        source_thread_id: String,
        target_thread_id: String,
        #[serde(default)]
        side_chat: bool,
        source_point: Value,
    },
    #[serde(rename = "thread.runtime-mode.set")]
    SideMode { thread_id: String },
    #[serde(rename = "thread.delete")]
    Discard {
        thread_id: String,
        #[serde(default)]
        only_if_unused: bool,
    },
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
    Visit { thread_id: String },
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
