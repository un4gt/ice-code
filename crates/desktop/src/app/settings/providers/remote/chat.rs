use super::{Remote, receive, request};
use iced::futures::{SinkExt, Stream, StreamExt};
use serde_json::{Value, json};
use std::io;
use t3coder_core::orchestration::{
    Activity, ActivityKind, Attachment, QueuedRun, RunItem, SteeredMessage, Thread, Workspace,
};
use t3coder_server::local::{MessageTarget, OutgoingMessage};
use uuid::Uuid;

pub(super) fn shell(value: &Value) -> io::Result<Workspace> {
    let mut workspace = Workspace::default();
    for p in list(value, "projects")? {
        let project = project(p)?;
        workspace.projects.insert(project.id.clone(), project);
    }
    for header in list(value, "threads")?
        .iter()
        .chain(value["archivedThreads"].as_array().into_iter().flatten())
    {
        let thread = thread_header(header)?;
        workspace.threads.insert(thread.id.clone(), thread);
    }
    Ok(workspace)
}

fn project(p: &Value) -> io::Result<t3coder_core::orchestration::Project> {
    let mut project = serde_json::from_value::<t3coder_core::orchestration::Project>(json!({
        "id":p["id"], "title":p["title"], "root":p["workspaceRoot"],
        "default_model":p["defaultModelSelection"], "archived_at":p["archivedAt"],
        "created_at":p["createdAt"], "updated_at":p["updatedAt"]
    }))?;
    if !p["defaultModelSelection"].is_null() {
        let model: t3coder_core::provider::ModelConfig =
            serde_json::from_value(p["defaultModelSelection"].clone())?;
        project.default_model_options = Some(model.reported_options(None)?);
    }
    Ok(project)
}

fn list<'a>(value: &'a Value, key: &str) -> io::Result<&'a Vec<Value>> {
    value[key].as_array().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Missing {key} in the remote workspace"),
        )
    })
}

fn thread_header(header: &Value) -> io::Result<Thread> {
    let selection: t3coder_core::provider::ModelConfig =
        serde_json::from_value(header["modelSelection"].clone())?;
    let options = selection.reported_options(None)?;
    Ok(serde_json::from_value(json!({
        "id":header["id"], "project_id":header["projectId"], "title":header["title"],
        "model":header["modelSelection"], "runs":[], "created_at":header["createdAt"],
        "updated_at":header["updatedAt"], "branch":header["branch"],
        "metadata":{"model_options":options, "archived_at":header["archivedAt"], "settled_at":header["settledAt"],
            "title_regeneration":header["titleRegeneration"], "last_title_regeneration":header["lastTitleRegeneration"]}
    }))?)
}

fn projection(value: &Value) -> io::Result<Thread> {
    let mut thread = thread_header(&value["thread"])?;
    let messages = list(value, "messages")?;
    for entry in list(value, "runs")? {
        let queued = entry["status"] == "queued";
        let mut run: t3coder_core::orchestration::Run = serde_json::from_value(json!({
            "id":entry["id"], "model":entry["modelSelection"], "message_id":entry["userMessageId"],
            "requested_at":entry["requestedAt"], "started_at":entry["startedAt"],
            "completed_at":entry["completedAt"], "status":if queued {json!("starting")} else {entry["status"].clone()}, "provider_turn_id":entry["providerTurnId"], "provider_thread_id":entry["providerThreadId"], "prompt":"", "replies":[]
        }))?;
        let model: t3coder_core::provider::ModelConfig =
            serde_json::from_value(entry["modelSelection"].clone())?;
        run.options =
            model.reported_options(serde_json::from_value(entry["runtimeMode"].clone())?)?;
        if !entry["interactionMode"].is_null() {
            run.options.interaction_mode =
                serde_json::from_value(entry["interactionMode"].clone())?;
        }
        run.error = entry["error"].as_str().map(str::to_owned);
        for message in messages.iter().filter(|m| m["runId"] == entry["id"]) {
            if message["role"] == "user" {
                let text = message["text"].as_str().unwrap_or_default().to_owned();
                let attachments = message["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|f| {
                        serde_json::from_value::<Attachment>(json!({"id":f["id"], "name":f["name"],
                        "kind":f["type"], "bytes":f["sizeBytes"], "mime_type":f["mimeType"]}))
                        .ok()
                    })
                    .collect();
                if message["id"] == entry["userMessageId"] {
                    run.prompt = text;
                    run.attachments = attachments;
                } else if let Some(id) = message["id"].as_str() {
                    run.record_steering(SteeredMessage {
                        id: id.into(),
                        text,
                        attachments,
                        created_at: message["createdAt"].as_str().unwrap_or_default().into(),
                    });
                }
            } else if message["role"] == "assistant" {
                let reply: t3coder_core::orchestration::AssistantMessage =
                    serde_json::from_value(json!({
                        "id":message["id"], "native_item_id":message["id"], "text":message["text"],
                        "created_at":message["createdAt"], "updated_at":message["updatedAt"]
                    }))?;
                run.items.push(RunItem::Reply(reply.id));
                run.replies.push(reply);
            }
        }
        if let Some(items) = value["turnItems"].as_array() {
            let mut ordered = Vec::new();
            for item in items.iter().filter(|i| i["runId"] == entry["id"]) {
                match item["type"].as_str() {
                    Some("assistant_message") => {
                        if let Some(id) = item["messageId"]
                            .as_str()
                            .and_then(|id| Uuid::parse_str(id).ok())
                        {
                            ordered.push(RunItem::Reply(id));
                        }
                    }
                    Some("user_message") if item["messageId"] != entry["userMessageId"] => {
                        if let Some(id) = item["messageId"].as_str() {
                            ordered.push(RunItem::Steer(id.into()));
                        }
                    }
                    _ => {
                        if let Some(activity) = read_activity(item) {
                            ordered.push(RunItem::Activity(activity.id.clone()));
                            run.activities.push(activity);
                        }
                    }
                }
            }
            if !ordered.is_empty() {
                run.items = ordered;
            }
        }
        if queued {
            thread.metadata.queue_held = entry["queueHeld"].as_bool().unwrap_or_default();
            thread.queued.push(QueuedRun {
                run,
                fresh_context: entry["freshContext"].as_bool().unwrap_or_default(),
            });
        } else {
            thread.runs.push(run);
        }
    }
    Ok(thread)
}

fn read_activity(item: &Value) -> Option<Activity> {
    let (kind, label, detail) = match item["type"].as_str()? {
        "command_execution" => (ActivityKind::Command, &item["input"], &item["output"]),
        "dynamic_tool" => (ActivityKind::Tool, &item["toolName"], &item["output"]),
        "reasoning" => (ActivityKind::Reasoning, &item["type"], &item["text"]),
        "file_change" => (
            ActivityKind::Edit,
            &item["fileName"],
            item.get("iceDetail").unwrap_or(&item["fileName"]),
        ),
        "web_search" => (ActivityKind::Search, &item["type"], &item["patterns"][0]),
        "file_search" => (ActivityKind::Search, &item["type"], &item["pattern"]),
        _ => return None,
    };
    Some(Activity {
        id: item["id"].as_str()?.into(),
        kind: serde_json::from_value(item["iceKind"].clone()).unwrap_or(kind),
        status: serde_json::from_value(item["status"].clone()).ok()?,
        read_paths: serde_json::from_value(item["readPaths"].clone()).unwrap_or_default(),
        title: item["title"]
            .as_str()
            .or(label.as_str())
            .unwrap_or("Tool")
            .into(),
        detail: detail.as_str().map(str::to_owned),
    })
}

impl Remote {
    pub(in crate::app) async fn browse(
        &self,
        path: &str,
    ) -> io::Result<t3coder_core::workspace::DirectoryListing> {
        let data = self
            .request("filesystem.browse", json!({"partialPath":path}))
            .await?;
        Ok(t3coder_core::workspace::DirectoryListing {
            parent: serde_json::from_value(data["parentPath"].clone())?,
            directories: list(&data, "entries")?
                .iter()
                .map(|entry| serde_json::from_value(entry["fullPath"].clone()))
                .collect::<Result<_, _>>()?,
        })
    }

    pub(in crate::app) async fn open_project(
        &self,
        path: &str,
    ) -> io::Result<t3coder_core::orchestration::Project> {
        let folder = self
            .browse(&format!("{}/", path.trim_end_matches(['/', '\\'])))
            .await?
            .parent;
        let title = folder
            .to_string_lossy()
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("Workspace")
            .to_owned();
        let value=self.request("projects.mutate", json!({"type":"project.create","projectId":Uuid::new_v4(),"workspaceRoot":folder,"title":title,"createWorkspaceRootIfMissing":false})).await?;
        project(&value)
    }

    pub(in crate::app) fn thread(self, id: String) -> impl Stream<Item = Result<Thread, String>> {
        iced::stream::channel(4, async move |mut output| {
            let result: io::Result<()> = async {
                let mut socket = self.socket().await?;
                request(
                    &mut socket,
                    1,
                    "orchestration.subscribeThread",
                    json!({"threadId":id}),
                )
                .await?;
                loop {
                    let frame = receive(&mut socket).await?;
                    for event in list(&frame, "values")? {
                        if let Some(data) = event.get("projection") {
                            let thread = projection(data)?;
                            if output.send(Ok(thread)).await.is_err() {
                                return Ok(());
                            }
                        }
                    }
                }
            }
            .await;
            if let Err(error) = result {
                let _ = output.send(Err(error.to_string())).await;
            }
        })
    }

    pub(in crate::app) async fn send(
        &self,
        target: MessageTarget,
        selection: Value,
        outgoing: OutgoingMessage,
        dispatch: t3coder_core::provider::DispatchMode,
        fresh_context: bool,
    ) -> io::Result<String> {
        let OutgoingMessage { id, text, options } = outgoing;
        let mut message = json!({"messageId":id,"text":text,"attachments":[]});
        let command = Uuid::new_v4();
        if let Some(id) = target.thread_id {
            message["type"] = json!("message.dispatch");
            message["freshContext"] = json!(fresh_context);
            message["dispatchMode"] = json!(dispatch);
            message["commandId"] = json!(command);
            message["threadId"] = json!(id);
            message["modelSelection"] = selection;
            message["runtimeMode"] = json!(options.permissions);
            message["interactionMode"] = json!(options.interaction_mode);
            self.call("orchestration.dispatchCommand", message).await?;
            return Ok(id);
        }
        let result = self.request("orchestration.launchThread",json!({
            "commandId":command,"threadId":target.draft_id,"projectId":target.project_id,
            "title":text.lines().next().unwrap_or("New thread").chars().take(80).collect::<String>(),
            "modelSelection":selection,"runtimeMode":options.permissions,"interactionMode":options.interaction_mode,
            "workspaceStrategy":{"type":"root"},"initialMessage":message,"generateTitle":true
        })).await?;
        result["threadId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("Remote server omitted thread ID"))
    }

    pub(in crate::app) async fn interrupt(&self, thread: String, run: Uuid) -> io::Result<()> {
        self.call("orchestration.dispatchCommand", json!({"type":"run.interrupt","threadId":thread,"runId":run,"commandId":Uuid::new_v4()})).await
    }

    pub(in crate::app) async fn regenerate_title(&self, thread: String) -> io::Result<()> {
        use t3coder_core::orchestration::TitleOutcome;
        let request = Uuid::new_v4().to_string();
        self.call("orchestration.dispatchCommand", json!({
            "type":"thread.metadata.update", "threadId":thread, "commandId":request, "regenerateTitle":true
        })).await?;
        let mut updates = Box::pin(self.clone().thread(thread));
        while let Some(update) = updates.next().await {
            let metadata = update.map_err(io::Error::other)?.metadata;
            if let Some(last) = metadata
                .last_title_regeneration
                .filter(|last| last.request_id == request)
            {
                return match last.outcome {
                    TitleOutcome::Failed { message } => Err(io::Error::other(message)),
                    _ => Ok(()),
                };
            }
            if !metadata
                .title_regeneration
                .is_some_and(|pending| pending.request_id == request)
            {
                return Err(io::Error::other("Title regeneration was superseded"));
            }
        }
        Err(io::Error::other(
            "Disconnected while regenerating the title",
        ))
    }
}
