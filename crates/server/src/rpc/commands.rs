use std::{io, path::PathBuf, sync::Arc};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use t3coder_core::{
    orchestration::{ModelSelection, timestamp},
    workspace,
};
use uuid::Uuid;

use crate::{
    ServerState,
    orchestration::{NewThread, Prompt},
};

use super::projection;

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

pub(super) fn launch(state: &ServerState, payload: Value) -> io::Result<Value> {
    let input: Launch = decode(payload)?;
    if input.workspace_strategy.kind != "root" {
        return Err(unsupported(
            "Choose the project's local folder for this thread",
        ));
    }
    let prompt = input
        .initial_message
        .map(|message| message.into_prompt(None))
        .transpose()?;
    let (thread, sequence) = state.orchestration.open_thread(
        NewThread {
            id: input
                .thread_id
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            project_id: input.project_id,
            title: input.title,
            model: input.model_selection,
            branch: None,
        },
        prompt,
    )?;
    Ok(json!({
        "threadId": thread.id, "projection": projection::thread_projection(&thread),
        "resumed": false, "sequence": sequence,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Launch {
    thread_id: Option<String>,
    project_id: String,
    title: String,
    model_selection: ModelSelection,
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
    fn into_prompt(self, model: Option<ModelSelection>) -> io::Result<Prompt> {
        if !self.attachments.is_empty() {
            return Err(unsupported("This server currently accepts text messages"));
        }
        Ok(Prompt {
            id: self
                .message_id
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            text: self.text,
            attachments: Vec::new(),
            model,
            options: Default::default(),
            output_schema: None,
        })
    }
}

pub(super) fn dispatch(state: &ServerState, payload: Value) -> io::Result<Value> {
    let service = &state.orchestration;
    let sequence = match decode::<ThreadCommand>(payload)? {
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
        } => service.send(&thread_id, message.into_prompt(model_selection)?)?,
        ThreadCommand::Interrupt { thread_id, run_id } => service.interrupt(&thread_id, run_id)?,
        ThreadCommand::SelectModel {
            thread_id,
            model_selection,
        } => {
            service.validate_model(&model_selection)?;
            service
                .edit(|workspace| {
                    let thread = workspace.thread_mut(&thread_id)?;
                    if thread.is_side_chat() {
                        return Err(missing("Thread"));
                    }
                    thread.select_model(model_selection)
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
    #[serde(rename = "thread.create")]
    Create {
        thread_id: String,
        project_id: String,
        title: String,
        model_selection: ModelSelection,
    },
    #[serde(rename = "message.dispatch")]
    Send {
        thread_id: String,
        model_selection: Option<ModelSelection>,
        #[serde(flatten)]
        message: TextInput,
    },
    #[serde(rename = "run.interrupt")]
    Interrupt { thread_id: String, run_id: Uuid },
    #[serde(rename = "thread.model-selection.set")]
    SelectModel {
        thread_id: String,
        model_selection: ModelSelection,
    },
    #[serde(rename = "thread.visit")]
    Visit { thread_id: String },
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
