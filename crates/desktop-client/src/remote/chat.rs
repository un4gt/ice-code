use super::{Remote, receive, request};
use ice::client::{MessageTarget, OutgoingMessage, QueueUpdate};
use ice::orchestration::{
    Activity, ActivityKind, Attachment, QueuedRun, RunItem, SteeredMessage, Thread, Workspace,
};
use iced::futures::{SinkExt, Stream, StreamExt};
use serde_json::{Value, json};
use std::io;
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
        workspace.threads.insert(thread.id.clone(), thread.into());
    }
    Ok(workspace)
}

fn project(p: &Value) -> io::Result<ice::orchestration::Project> {
    let mut project = serde_json::from_value::<ice::orchestration::Project>(json!({
        "id":p["id"], "title":p["title"], "root":p["workspaceRoot"],
        "default_model":p["defaultModelSelection"], "archived_at":p["archivedAt"],
        "default_thread_env_mode":p["defaultThreadEnvMode"],
        "created_at":p["createdAt"], "updated_at":p["updatedAt"]
    }))?;
    if !p["defaultModelSelection"].is_null() {
        let model: ice::provider::ModelConfig =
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
    let selection: ice::provider::ModelConfig =
        serde_json::from_value(header["modelSelection"].clone())?;
    let options = selection.reported_options(None)?;
    Ok(serde_json::from_value(json!({
        "id":header["id"], "project_id":header["projectId"], "title":header["title"],
        "model":header["modelSelection"], "native_id":header["activeProviderThreadId"], "runs":[], "created_at":header["createdAt"],
        "updated_at":header["updatedAt"], "branch":header["branch"],
        "metadata":{"model_options":options, "archived_at":header["archivedAt"], "settled_at":header["settledAt"],
            "activated_at":header["unsettledAt"],"pinned_at":header["pinnedAt"],
            "pin_order_key":header["pinOrderKey"],"active_order_key":header["activeOrderKey"],
            "imported_from":header["importedFrom"],
            "native_handoff_id":header["nativeHandoffId"],
            "remote_rollback_pending":header["nativeRollbackPending"].as_bool().unwrap_or(false),
            "worktree_path":header["worktreePath"],
            "parent_thread":header["forkedFrom"]["threadId"],
            "snoozed_at":header["snoozedAt"],"snoozed_until":header["snoozedUntil"],
            "last_visited_at":header["lastVisitedAt"],
            "title_regeneration":header["titleRegeneration"], "last_title_regeneration":header["lastTitleRegeneration"]}
    }))?)
}

fn projection(value: &Value) -> io::Result<Thread> {
    let mut thread = thread_header(&value["thread"])?;
    if let Some(agents) = value.get("iceSubagents") {
        thread.subagents = serde_json::from_value(agents.clone())?;
    }
    let messages = list(value, "messages")?;
    for entry in list(value, "runs")? {
        let queued = entry["status"] == "queued";
        let mut run: ice::orchestration::Run = serde_json::from_value(json!({
            "id":entry["id"], "model":entry["modelSelection"], "message_id":entry["userMessageId"],
            "requested_at":entry["requestedAt"], "started_at":entry["startedAt"],
            "context_usage":entry["iceContextUsage"],
            "completed_at":entry["completedAt"], "status":if queued {json!("starting")} else {entry["status"].clone()}, "provider_turn_id":entry["providerTurnId"], "provider_thread_id":entry["providerThreadId"], "prompt":"", "replies":[]
        }))?;
        let model: ice::provider::ModelConfig =
            serde_json::from_value(entry["modelSelection"].clone())?;
        run.options =
            model.reported_options(serde_json::from_value(entry["runtimeMode"].clone())?)?;
        if !entry["interactionMode"].is_null() {
            run.options.interaction_mode =
                serde_json::from_value(entry["interactionMode"].clone())?;
        }
        run.error = entry["error"].as_str().map(str::to_owned);
        run.stop_requested = entry["iceStopRequested"] == true;
        run.provider_wait = entry
            .get("iceProviderWait")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        run.remote_edit_blocked = entry["iceEditablePrompt"] == false;
        run.remote_diff_turn_count = entry["iceDiffTurnCount"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .filter(|count| *count > 0);
        // A newer server can introduce unknown diagnostic codes. Preserve the
        // plain error and the rest of the conversation in that case.
        run.provider_failure = entry
            .get("iceProviderFailure")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        run.remote_retry_blocked =
            run.provider_failure.is_some() && entry["iceCanRetryUnsent"] != true;
        if let Some(questions) = entry.get("icePendingQuestions") {
            run.questions = serde_json::from_value(questions.clone())?;
        } else if let Some(runtime_requests) = value["runtimeRequests"].as_array()
            && let Some(items) = value["turnItems"].as_array()
        {
            for req in runtime_requests
                .iter()
                .filter(|r| r["kind"] == "user_input" && r["status"] == "pending")
            {
                let Some(req_id) = req["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) else {
                    continue;
                };
                let Some(item) = items.iter().find(|item| {
                    item["type"] == "user_input_request"
                        && item["runId"] == entry["id"]
                        && item["requestId"].as_str() == req["id"].as_str()
                }) else {
                    continue;
                };
                let questions = item["questions"].as_array().cloned().unwrap_or_default();
                if questions.is_empty() {
                    continue;
                }
                let message_response = req["responseCapability"]["type"] == "message"
                    || item["responseMode"] == "message";
                run.questions.push(ice::orchestration::PendingQuestion {
                    id: req_id,
                    created_at: req["createdAt"].as_str().unwrap_or_default().to_owned(),
                    questions,
                    message_response,
                });
            }
        }
        if let Some(approvals) = entry.get("icePendingApprovals") {
            run.approvals = serde_json::from_value(approvals.clone())?;
        }
        for message in messages.iter().filter(|m| m["runId"] == entry["id"]) {
            if message["role"] == "user" {
                let text = ice::prompt_context::from_wire(
                    message["text"].as_str().unwrap_or_default().to_owned(),
                    message.get("context"),
                )?;
                let attachments: Vec<_> = message["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|f| {
                        serde_json::from_value::<Attachment>(json!({"id":f["id"], "name":f["name"],
                        "kind":f["type"], "bytes":f["sizeBytes"], "mime_type":f["mimeType"]}))
                        .ok()
                    })
                    .collect();
                // Never restore a truncated prompt or silently omit an attachment.
                run.remote_edit_blocked |= message["iceTruncated"] == true
                    || message["attachments"]
                        .as_array()
                        .is_some_and(|files| files.len() != attachments.len());
                if message["id"] == entry["userMessageId"] {
                    run.prompt = text;
                    run.attachments = attachments;
                } else if let Some(id) = message["id"].as_str() {
                    run.record_steering(SteeredMessage {
                        id: id.into(),
                        receipt: message
                            .get("iceSteerReceipt")
                            .and_then(|value| serde_json::from_value(value.clone()).ok()),
                        text,
                        attachments,
                        created_at: message["createdAt"].as_str().unwrap_or_default().into(),
                    });
                }
            } else if message["role"] == "assistant" {
                let reply: ice::orchestration::AssistantMessage = serde_json::from_value(json!({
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
            run.steer_when_ready_run_id =
                serde_json::from_value(entry["steerWhenReadyRunId"].clone())?;
            let held = entry["queueHeld"].as_bool().unwrap_or_default();
            thread.metadata.queue_held |= held;
            thread.queued.push(QueuedRun {
                hold: held.then(|| {
                    serde_json::from_value(entry["iceQueueHoldReason"].clone())
                        .unwrap_or(ice::orchestration::QueueHold::UserStopped)
                }),
                run,
                fresh_context: entry["freshContext"].as_bool().unwrap_or_default(),
            });
        } else {
            thread.runs.push(run);
        }
    }
    thread.metadata.inherited_runs = value["iceInheritedRunCount"]
        .as_u64()
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or_default()
        .min(thread.runs.len());
    Ok(thread)
}

#[test]
fn remote_shell_and_thread_projection_preserve_migration_origin_and_sidebar_order() -> io::Result<()>
{
    let handoff = Uuid::new_v4();
    let native = Uuid::new_v4().to_string();
    let origin = json!({
        "environmentId": Uuid::new_v4(), "threadId":"source", "handoffId":"migration:sample"
    });
    let mut header = json!({
        "id":"copy", "projectId":"p", "title":"Test",
        "nativeHandoffId":handoff, "activeProviderThreadId":native,
        "modelSelection":{"instanceId":"codex","model":"fixture"},
        "createdAt":"2026-01-01T00:00:00Z", "updatedAt":"2026-01-01T00:00:00Z",
        "importedFrom":origin, "pinOrderKey":"a0", "activeOrderKey":"a1"
    });
    let workspace = shell(&json!({"projects":[],"threads":[header]}))?;
    let detail = projection(&json!({"thread":header,"runs":[],"messages":[]}))?;
    for thread in [workspace.threads["copy"].as_ref(), &detail] {
        assert_eq!(thread.metadata.native_handoff_id, Some(handoff));
        assert_eq!(thread.native_id.as_deref(), Some(native.as_str()));
        assert!(thread.ensure_native_writable().is_err());
        assert_eq!(
            serde_json::to_value(&thread.metadata.imported_from)?,
            origin
        );
        assert_eq!(thread.metadata.pin_order_key.as_deref(), Some("a0"));
        assert_eq!(thread.metadata.active_order_key.as_deref(), Some("a1"));
    }
    header
        .as_object_mut()
        .expect("test header")
        .remove("importedFrom");
    assert!(thread_header(&header)?.metadata.imported_from.is_none());
    header
        .as_object_mut()
        .expect("test header")
        .remove("nativeHandoffId");
    thread_header(&header)?.ensure_native_writable()?;
    header["nativeRollbackPending"] = json!(true);
    let pending = projection(&json!({"thread":header,"runs":[],"messages":[]}))?;
    assert!(pending.ensure_native_writable().is_err());
    assert!(!pending.can_edit_history());
    assert!(shell(&json!({"projects":[],"threads":[header]}))?.threads["copy"].rollback_pending());
    Ok(())
}

#[test]
fn remote_follow_up_preserves_wait_and_only_restores_complete_input() -> io::Result<()> {
    let run_id = Uuid::new_v4();
    let model = json!({"instanceId":"codex","model":"fixture"});
    let mut snapshot = json!({
        "thread":{"id":"t","projectId":"p","title":"Test","modelSelection":model,
            "createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"},
        "runs":[{"id":run_id,"modelSelection":model,"userMessageId":"m",
            "requestedAt":"2026-01-01T00:00:00Z","status":"running",
            "iceProviderWait":{"stage":"response","idleSeconds":120}}],
        "messages":[{"id":"f","role":"user","runId":run_id,"text":"follow-up",
            "iceSteerReceipt":"submitted","attachments":[]}]
    });
    let thread = projection(&snapshot)?;
    assert_eq!(
        thread.runs[0].provider_wait.map(|wait| wait.idle_seconds),
        Some(120)
    );
    assert!(thread.recoverable_follow_up(run_id, "f").is_none());
    assert!(!thread.runs[0].stop_requested);
    snapshot["runs"][0]["iceStopRequested"] = json!(true);
    assert!(projection(&snapshot)?.runs[0].stop_requested);
    snapshot["runs"][0]["status"] = json!("interrupted");
    snapshot["runs"][0]["iceProviderWait"] = Value::Null;
    assert!(
        projection(&snapshot)?
            .recoverable_follow_up(run_id, "f")
            .is_some()
    );
    snapshot["messages"][0]["iceTruncated"] = json!(true);
    assert!(
        projection(&snapshot)?
            .recoverable_follow_up(run_id, "f")
            .is_none()
    );
    snapshot["messages"][0]["iceTruncated"] = json!(false);
    snapshot["messages"][0]["iceSteerReceipt"] = json!("included");
    assert!(
        projection(&snapshot)?
            .recoverable_follow_up(run_id, "f")
            .is_none()
    );
    Ok(())
}

#[test]
fn remote_provider_retry_is_distinct_from_terminal_errors() {
    use ice::orchestration::{ActivityStatus, ProviderRetry, RetryReason};
    let kind = ActivityKind::ProviderRetry(ProviderRetry {
        attempt: 1,
        max_attempts: Some(5),
        reason: RetryReason::StreamClosed,
    });
    let mut item = json!({
        "id":"r", "type":"error", "iceKind":kind, "status":"running",
        "title":"Provider retry (1/5)", "failure":{"message":"Stream closed."},
        "retry":{"attempt":1,"maxAttempts":5,"retryDelayMs":null}
    });
    let retry = read_activity(&item).expect("retry activity");
    assert_eq!(retry.kind, kind);
    assert_eq!(retry.status, ActivityStatus::Running);
    item["retry"] = Value::Null;
    assert!(read_activity(&item).is_none());
}

#[test]
fn remote_retry_requires_explicit_server_permission_and_a_known_failure() -> io::Result<()> {
    let model = json!({"instanceId":"acp","model":"fixture"});
    let mut snapshot = json!({
        "thread": {
            "id":"t", "projectId":"p", "title":"Test", "modelSelection":model,
            "createdAt":"2026-01-01T00:00:00Z", "updatedAt":"2026-01-01T00:00:00Z"
        },
        "runs":[{
            "id":Uuid::new_v4(), "modelSelection":model, "userMessageId":"m",
            "requestedAt":"2026-01-01T00:00:00Z", "status":"failed", "error":"Fallback text",
            "iceProviderFailure":{"code":"model_options_unavailable", "stage":"resume"}
        }],
        "messages":[]
    });
    assert!(projection(&snapshot)?.retryable_unsent().is_none());
    snapshot["runs"][0]["iceCanRetryUnsent"] = json!(true);
    assert!(projection(&snapshot)?.retryable_unsent().is_some());
    snapshot["runs"][0]["iceProviderFailure"]["code"] = json!("newer_server_code");
    let thread = projection(&snapshot)?;
    assert!(thread.retryable_unsent().is_none());
    assert_eq!(thread.runs[0].error.as_deref(), Some("Fallback text"));
    Ok(())
}

fn read_activity(item: &Value) -> Option<Activity> {
    let ice_kind = serde_json::from_value(item["iceKind"].clone()).ok();
    let (kind, label, detail) = match item["type"].as_str()? {
        "error" if item["retry"].is_object() => {
            let kind @ ActivityKind::ProviderRetry(_) = ice_kind? else {
                return None;
            };
            (kind, &item["title"], &item["failure"]["message"])
        }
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
        "context_compaction" | "compaction" => (
            ActivityKind::Compaction,
            &item["title"],
            item.get("iceDetail").unwrap_or(&item["summary"]),
        ),
        _ => return None,
    };
    Some(Activity {
        id: item["id"].as_str()?.into(),
        kind: ice_kind.unwrap_or(kind),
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
    pub async fn browse(&self, path: &str) -> io::Result<ice::workspace::DirectoryListing> {
        let data = self
            .request("filesystem.browse", json!({"partialPath":path}))
            .await?;
        Ok(ice::workspace::DirectoryListing {
            parent: serde_json::from_value(data["parentPath"].clone())?,
            directories: list(&data, "entries")?
                .iter()
                .map(|entry| serde_json::from_value(entry["fullPath"].clone()))
                .collect::<Result<_, _>>()?,
        })
    }

    pub async fn open_project(&self, path: &str) -> io::Result<ice::orchestration::Project> {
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

    pub fn thread(self, id: String) -> impl Stream<Item = Result<Thread, String>> {
        iced::stream::channel(4, async move |mut output| {
            let result: io::Result<()> = async {
                let mut socket = self.socket().await?;
                request(
                    &mut socket,
                    1,
                    "orchestration.subscribeThread",
                    json!({"threadId":id,"acceptDeltaV1":true,"acceptTextDeltaV1":true,
                        "requestCompletionMarker":true}),
                )
                .await?;
                let mut model = super::delta::Model::default();
                let mut live = None;
                loop {
                    let frame = receive(&mut socket).await?;
                    for event in list(&frame, "values")? {
                        if !model.apply(event, Some(&id))? {
                            continue;
                        }
                        if !live
                            .as_mut()
                            .is_some_and(|thread| super::delta::append_live(thread, event))
                        {
                            live = Some(projection(&model.data)?);
                        }
                        if output
                            .send(Ok(live.as_ref().expect("projection installed").clone()))
                            .await
                            .is_err()
                        {
                            return Ok(());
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

    async fn upload_attachment(&self, path: &std::path::Path) -> io::Result<Value> {
        use ice::http::{Method, header};
        use tokio::io::AsyncReadExt;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| io::Error::other("Invalid attachment name"))?;
        let meta = tokio::fs::metadata(path).await?;
        let limit = ice::client::MAX_ATTACHMENT_BYTES;
        if !meta.is_file() || meta.len() > limit {
            return Err(io::Error::other("Select a regular file of at most 16 MiB"));
        }
        let mut data = Vec::new();
        tokio::fs::File::open(path)
            .await?
            .take(limit + 1)
            .read_to_end(&mut data)
            .await?;
        if data.len() as u64 > limit {
            return Err(io::Error::other("Attachment exceeds 16 MiB"));
        }
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let kind = match mime.essence_str() {
            "image/jpeg" | "image/png" | "image/webp" | "image/gif" => "image",
            _ => "file",
        };
        self.ensure_online()?;
        let mut url = self
            .origin
            .join("api/orchestration/attachments")
            .map_err(io::Error::other)?;
        url.query_pairs_mut()
            .append_pair("name", name)
            .append_pair("type", kind)
            .append_pair("mimeType", mime.essence_str())
            .append_pair("sizeBytes", &data.len().to_string());
        let client = self.http(std::time::Duration::from_secs(120))?;
        let mut response = client
            .request(Method::POST, url)
            .header(header::COOKIE, self.cookie.as_ref())
            .body(data)
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 8192 {
                return Err(io::Error::other("Invalid attachment response"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn send(
        &self,
        target: MessageTarget,
        selection: Value,
        outgoing: OutgoingMessage,
        dispatch: ice::provider::DispatchMode,
        fresh_context: bool,
        files: &[std::path::PathBuf],
    ) -> io::Result<String> {
        let OutgoingMessage { id, text, options } = outgoing;
        let mut attachments = Vec::new();
        for file in files {
            attachments.push(self.upload_attachment(file).await?);
        }
        let (text, context) = ice::prompt_context::to_wire(&text);
        let mut message = json!({"messageId":id,"text":text,"attachments":attachments});
        if let Some(context) = context {
            message["context"] = context;
        }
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
            "workspaceStrategy":target.workspace_strategy.unwrap_or(ice::client::WorkspaceStrategy::Root { branch: None }),
            "initialMessage":message,"generateTitle":true
        })).await?;
        result["threadId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("Remote server omitted thread ID"))
    }

    pub async fn fork_thread(
        &self,
        source: &str,
        point: impl Into<ice::client::ForkPoint>,
        strategy: Option<ice::client::WorkspaceStrategy>,
    ) -> io::Result<String> {
        let target = Uuid::new_v4().to_string();
        self.call(
            "orchestration.dispatchCommand",
            json!({
                "type":"thread.fork", "commandId":Uuid::new_v4(),
                "sourceThreadId":source, "targetThreadId":target,
                "sourcePoint":point.into(), "workspaceStrategy":strategy
            }),
        )
        .await?;
        Ok(target)
    }

    pub async fn export_codex_copy(
        &self,
        thread_id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<ice::client::CodexCopy> {
        let result = self
            .request(
                "orchestration.exportCodexCopy",
                json!({"threadId":thread_id, "expectedLastRunId":expected_last_run_id}),
            )
            .await?;
        serde_json::from_value(result).map_err(io::Error::other)
    }

    pub async fn can_rollback(
        &self,
        thread: &str,
        target: ice::client::RollbackTarget,
    ) -> io::Result<bool> {
        let response = self.request("orchestration.dispatchCommand", json!({
            "type":"thread.rollback.check", "commandId":Uuid::new_v4(), "threadId":thread,
            "beforeRunId":target.before_run_id, "expectedLastRunId":target.expected_last_run_id
        })).await?;
        Ok(response["available"] == true)
    }

    pub async fn rollback(
        &self,
        thread: &str,
        target: ice::client::RollbackTarget,
    ) -> io::Result<()> {
        self.call(
            "orchestration.dispatchCommand",
            json!({
                "type":"thread.rollback", "commandId":Uuid::new_v4(), "threadId":thread,
                "beforeRunId":target.before_run_id, "expectedLastRunId":target.expected_last_run_id
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn retry_unsent(&self, thread: &str, run: Uuid) -> io::Result<()> {
        self.call(
            "orchestration.dispatchCommand",
            json!({
                "type":"message.retry-unsent", "threadId":thread, "runId":run,
                "commandId":Uuid::new_v4()
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn send_queued_now(
        &self,
        thread: &str,
        queued: Uuid,
        target: Option<Uuid>,
    ) -> io::Result<()> {
        let command = match target {
            Some(target) => json!({
                "type": "queued-message.promote-to-steer", "threadId": thread,
                "queuedRunId": queued, "targetRunId": target, "commandId": Uuid::new_v4(),
            }),
            None => json!({
                "type": "queued-run.start", "threadId": thread,
                "runId": queued, "commandId": Uuid::new_v4(),
            }),
        };
        self.call("orchestration.dispatchCommand", command).await
    }

    pub async fn resume_queue(&self, thread: &str, expected_first: Uuid) -> io::Result<()> {
        self.call(
            "orchestration.dispatchCommand",
            json!({
                "type": "queue.resume", "threadId": thread, "expectedRunId": expected_first,
                "commandId": Uuid::new_v4(),
            }),
        )
        .await
    }

    pub async fn update_queued(
        &self,
        thread: &str,
        queued: Uuid,
        update: QueueUpdate,
    ) -> io::Result<()> {
        let mut command = json!({
            "threadId":thread, "runId":queued, "commandId":Uuid::new_v4(),
        });
        match update {
            QueueUpdate::Cancel => command["type"] = json!("queued-run.cancel"),
            QueueUpdate::Edit {
                text,
                retained,
                files,
            } => {
                let mut attachments: Vec<_> = retained.iter().map(|file| json!({
                    "id":file.id, "name":file.name, "type":file.kind, "sizeBytes":file.bytes,
                    "mimeType":file.mime_type.as_deref().unwrap_or("application/octet-stream"),
                })).collect();
                for path in files {
                    attachments.push(self.upload_attachment(&path).await?);
                }
                command["type"] = json!("queued-run.edit");
                let (text, context) = ice::prompt_context::to_wire(&text);
                if let Some(context) = context {
                    command["context"] = context;
                }
                command["text"] = json!(text);
                command["attachments"] = Value::Array(attachments);
            }
        }
        self.call("orchestration.dispatchCommand", command).await
    }

    pub async fn interrupt(&self, thread: String, run: Uuid) -> io::Result<()> {
        self.call("orchestration.dispatchCommand", json!({"type":"run.interrupt","threadId":thread,"runId":run,"commandId":Uuid::new_v4()})).await
    }

    pub async fn regenerate_title(&self, thread: String) -> io::Result<()> {
        use ice::orchestration::TitleOutcome;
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
