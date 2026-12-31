//! Private local transport for ice thread. Only the typed operations below
//! are exposed, independently of browser sharing and provider MCP grants.
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};

use ice::{
    desktop_activation::{Listener, connect_thread_cli},
    desktop_ipc::{read_private, write_private},
    orchestration::{PermissionMode, Thread, TurnOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinSet,
    time::timeout,
};
use uuid::Uuid;

use super::{
    Caller, threads,
    tools::{self, Context, Error, Result},
};
use crate::orchestration::Orchestration;

const REQUEST_LIMIT: usize = 1024 * 1024;
const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
pub struct Project {
    pub selector: String,
    /// Resolved by the client, whose working directory may differ from the server's.
    pub path: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    /// Same-user IPC only. Never expose this operation as a provider tool.
    Pair {
        probe: bool,
    },
    List {
        project: Project,
    },
    Show {
        thread_id: String,
        messages: usize,
    },
    Start {
        project: Project,
        title: String,
        message: String,
        generate_title: bool,
        model: Option<Value>,
        workspace: Option<Box<ice::client::WorkspaceStrategy>>,
        output_schema: Option<Value>,
    },
    Send {
        thread_id: String,
        message: String,
        output_schema: Option<Value>,
    },
    Wait {
        thread_id: String,
        run_id: Uuid,
    },
}

type Reply = std::result::Result<Value, String>;

/// One request per connection. Never retry a write after losing its acknowledgement.
pub async fn request(userdata: &Path, command: Request) -> io::Result<Value> {
    let mut stream = timeout(HANDSHAKE, connect_thread_cli(userdata)).await?
        .map_err(|e| io::Error::new(e.kind(), format!(
            "Cannot reach ICE Code at {}. Start a matching Desktop or server with the same --base-dir or ICE_HOME ({e})", userdata.display()
        )))?;
    let nonce: Uuid = timeout(HANDSHAKE, read_private(&mut stream, 1024)).await??;
    let write = matches!(command, Request::Send { .. } | Request::Start { .. });
    timeout(
        HANDSHAKE,
        write_private(&mut stream, &(nonce, command), REQUEST_LIMIT),
    )
    .await??;
    let result: io::Result<(Uuid, Reply)> =
        timeout(REPLY_TIMEOUT, read_private(&mut stream, RESPONSE_LIMIT))
            .await
            .unwrap_or_else(|_| {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "ICE Code did not reply within 60 seconds",
                ))
            });
    let (received, reply) = result.map_err(|e| {
        if write {
            io::Error::new(
                e.kind(),
                format!("{e}. Delivery unknown. Check the thread before resending."),
            )
        } else {
            e
        }
    })?;
    if received != nonce {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected ICE Code thread reply",
        ));
    }
    reply.map_err(io::Error::other)
}

pub(crate) async fn serve(mut listener: Listener, service: Weak<Orchestration>) {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            connection = listener.accept(), if clients.len() < 16 => {
                let stream = match connection {
                    Ok(stream) => stream,
                    Err(error) => {
                        tracing::warn!(%error, "thread CLI listener stopped");
                        return;
                    }
                };
                let service = service.clone();
                clients.spawn(async move {
                    if let Err(error) = handle(stream, service).await {
                        tracing::debug!(kind = ?error.kind(), "local thread connection ended");
                    }
                });
            }
        }
    }
}

async fn handle(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    service: Weak<Orchestration>,
) -> io::Result<()> {
    // Bind each Windows user-protected request to this connection, not a
    // previously recorded pipe conversation. Unix sockets are owner-only.
    let nonce = Uuid::new_v4();
    timeout(HANDSHAKE, write_private(&mut stream, &nonce, 1024)).await??;
    let (received, command): (Uuid, Request) =
        timeout(HANDSHAKE, read_private(&mut stream, REQUEST_LIMIT)).await??;
    if received != nonce {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected thread request",
        ));
    }
    let Some(service) = service.upgrade() else {
        return Ok(());
    };
    let reply = execute(&service, command)
        .await
        .map_err(Error::into_message);
    drop(service);
    timeout(
        HANDSHAKE,
        write_private(&mut stream, &(nonce, reply), RESPONSE_LIMIT),
    )
    .await??;
    Ok(())
}

async fn resolve_project(service: &Orchestration, project: Project) -> Result<String> {
    let roots = service.read(|workspace| {
        if workspace.projects.contains_key(&project.selector) {
            return None;
        }
        let worktrees = workspace.threads.summaries().filter_map(|thread| {
            let path = thread.metadata.worktree_path.as_ref()?;
            Some((thread.project_id.clone(), path.clone()))
        });
        Some(
            workspace
                .projects
                .values()
                .map(|p| (p.id.clone(), p.root.clone()))
                .chain(worktrees)
                .collect::<std::collections::BTreeSet<_>>(),
        )
    })?;
    let Some(roots) = roots else {
        return Ok(project.selector);
    };
    let missing = || {
        Error::invalid(format!(
            "No project matches '{}'. Open the project in ICE Code first or use its project ID.",
            project.selector
        ))
    };
    let directory = project.path.ok_or_else(missing)?;
    let mut matches: Vec<_> = tokio::task::spawn_blocking(move || {
        roots
            .into_iter()
            .filter_map(|(id, root)| {
                let root = root.canonicalize().ok()?;
                directory
                    .starts_with(&root)
                    .then_some((root.components().count(), id))
            })
            .collect()
    })
    .await
    .map_err(io::Error::other)?;
    matches.sort_unstable();
    matches.dedup();
    let (depth, id) = matches.pop().ok_or_else(missing)?;
    if matches.last().is_some_and(|(other, _)| *other == depth) {
        return Err(Error::invalid(
            "Multiple projects match this directory. Use a project ID.",
        ));
    }
    Ok(id)
}

fn snapshot(service: &Orchestration, id: &str) -> Result<Arc<Thread>> {
    service
        .read(|ws| ws.threads.read_once(id))??
        .ok_or_else(|| Error::invalid("Thread not found in this ICE Code environment."))
}

fn list(context: &Context<'_>, project: &str) -> Result<Value> {
    let mut threads = context.service.read(|workspace| {
        workspace
            .threads
            .summaries()
            .filter(|thread| {
                thread.project_id == project
                    && !thread.is_side_chat()
                    && thread.metadata.archived_at.is_none()
                    && thread.metadata.delegated_task.is_none()
            })
            .cloned()
            .collect::<Vec<_>>()
    })?;
    threads.sort_unstable_by(|a, b| (&b.updated_at, &b.id).cmp(&(&a.updated_at, &a.id)));
    let now = OffsetDateTime::now_utc();
    Ok(Value::Array(
        threads
            .iter()
            .map(|thread| threads::directory_entry(context, thread, now))
            .collect(),
    ))
}

fn show(context: &Context<'_>, thread: &Thread, count: usize) -> Result<Value> {
    if count > 1000 {
        return Err(Error::invalid("Choose at most 1000 messages."));
    }
    let mut detail = threads::summary(context, thread, OffsetDateTime::now_utc());
    let last = thread.local_runs().last();
    detail["pendingRequestCount"] =
        json!(last.map_or(0, |r| r.approvals.len() + r.questions.len()));
    detail["worktreePath"] = json!(thread.metadata.worktree_path);
    detail["branch"] = json!(thread.branch);
    detail["archived"] = json!(thread.metadata.archived_at.is_some());
    let mut messages = Vec::new();
    let mut bytes = 0;
    for (id, message) in thread
        .runs
        .iter()
        .rev()
        .flat_map(|run| {
            run.chat_messages()
                .rev()
                .map(move |message| (run.id, message))
        })
        .take(count)
    {
        let item = json!({"role":message.role,"runId":id,"text":message.text});
        bytes += item.to_string().len();
        if bytes > RESPONSE_LIMIT - 65536 {
            return Err(Error::invalid(
                "Conversation too large. Request fewer messages with --messages.",
            ));
        }
        messages.push(item);
    }
    messages.reverse();
    Ok(json!({"thread":detail,"messages":messages,"error":last.and_then(|r| r.error.as_deref())}))
}

async fn execute(service: &Arc<Orchestration>, command: Request) -> Result<Value> {
    // Local owner access is a ceiling for addressing an existing thread.
    // New conversations use the project defaults, never this ceiling.
    let caller = Caller {
        thread_id: String::new(),
        run_id: Uuid::nil(),
        options: TurnOptions {
            permissions: Some(PermissionMode::FullAccess),
            ..Default::default()
        },
        client_id: Some("local-thread-cli".into()),
        peer_scopes: Some(Vec::new()),
        read_only: !matches!(command, Request::Start { .. } | Request::Send { .. }),
    };
    let context = Context {
        service,
        caller: &caller,
        origin: "",
    };
    let call = |name: &'static str, args| tools::call(service, &caller, "", name, args);
    match command {
        Request::Pair { probe } => {
            let endpoint = service.pairing.get().ok_or_else(|| {
                Error::invalid("ICE Code is running but its local HTTP listener is not ready")
            })?;
            Ok(endpoint.describe(service.environment().id, probe)?)
        }
        Request::List { project } => {
            let project_id = resolve_project(service, project).await?;
            list(&context, &project_id)
        }
        Request::Show {
            thread_id,
            messages,
        } => {
            let thread = snapshot(service, &thread_id)?;
            show(&context, &thread, messages)
        }
        Request::Start {
            project,
            title,
            message,
            generate_title,
            model,
            workspace,
            output_schema,
        } => {
            let project_id = resolve_project(service, project).await?;
            let defaults = service
                .read(|ws| {
                    ws.projects
                        .get(&project_id)
                        .and_then(|project| project.default_model_options.clone())
                })?
                .unwrap_or_default();
            let mut args = json!({
                "projectId":project_id,"title":title,"message":message,"generateTitle":generate_title,
                "runtimeMode":defaults.permissions.unwrap_or(PermissionMode::Supervised),
                "interactionMode":defaults.interaction_mode
            });
            if let Some(selection) = model {
                args["modelSelection"] = selection;
            }
            if let Some(strategy) = workspace {
                args["workspaceStrategy"] = json!(strategy);
            }
            if let Some(schema) = output_schema {
                args["outputSchema"] = schema;
            }
            call("ice_thread_launch", args).await
        }
        Request::Send {
            thread_id,
            message,
            output_schema,
        } => {
            let mut args = json!({"threadId":thread_id,"message":message,"mode":"queue"});
            if let Some(schema) = output_schema {
                args["outputSchema"] = schema;
            }
            call("ice_thread_send", args).await
        }
        Request::Wait { thread_id, run_id } => {
            // Wait on the run returned by send, even when a different turn
            // is still active. MCP follows restart_of but not unrelated turns.
            let mut result = call(
                "ice_thread_wait",
                json!({
                    "threadId":thread_id, "runId":run_id, "timeoutMs":3000
                }),
            )
            .await?;
            if result["timedOut"] == true
                && !matches!(result["status"].as_str(), Some("waiting" | "queued"))
            {
                return Ok(result);
            }
            let thread = snapshot(service, &thread_id)?;
            let id: Uuid = tools::decode(result["runId"].clone())?;
            let run = thread.local_runs().iter().find(|r| r.id == id);
            // An earlier turn may be waiting for approval. Only report that
            // blocker if our message is still behind it in the same snapshot.
            if result["timedOut"] == true {
                let queued = thread.queued.iter().any(|item| item.run.id == id);
                let active = if queued {
                    thread.local_runs().last()
                } else {
                    run
                };
                if active.is_some_and(|r| threads::run_status(r) == "waiting") {
                    result["status"] = json!("waiting");
                } else if queued && thread.metadata.queue_held {
                    result["status"] = json!("waiting");
                    result["reason"] = json!("queue-held");
                } else {
                    return Ok(result);
                }
            }
            result["timedOut"] = json!(false);
            result["reply"] = json!(run.filter(|_| result["status"] == "completed").and_then(
                |r| {
                    r.chat_messages()
                        .rev()
                        .find(|m| m.role == "assistant")
                        .map(|m| m.text)
                }
            ));
            result["error"] = json!(run.and_then(|run| run.error.as_deref()));
            Ok(result)
        }
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_cli_finds_project_and_queues_on_the_exact_busy_thread() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let (service, _grant) = crate::mcp::tests::fixture(dir)?;
        service.listen_for_thread_commands();
        let nested = dir.join("project").join("src");
        std::fs::create_dir(&nested)?;
        let list = Request::List {
            project: Project {
                selector: ".".into(),
                path: Some(nested.canonicalize()?),
            },
        };
        let rows = request(dir, list).await?;
        assert_eq!(rows[0]["threadId"], "caller");
        let active = rows[0]["latestRunId"].clone();
        let send = Request::Send {
            thread_id: "caller".into(),
            message: "First line\n第二行".into(),
            output_schema: None,
        };
        let sent = request(dir, send).await?;
        assert_eq!(sent["delivery"], "queued");
        assert_ne!(sent["runId"], active);
        let state = snapshot(&service, "caller").map_err(|e| io::Error::other(e.into_message()))?;
        assert_eq!(state.queued.len(), 1);
        assert_eq!(state.queued[0].run.prompt, "First line\n第二行");
        assert_eq!(sent["runId"], json!(state.queued[0].run.id));
        let view = request(
            dir,
            Request::Show {
                thread_id: "caller".into(),
                messages: 1,
            },
        )
        .await?;
        assert_eq!(view["messages"][0]["text"], "Fixture");
        assert_eq!(view["thread"]["latestRunId"], active);
        assert_eq!(view["thread"]["status"], "running");
        let other = tempfile::tempdir()?;
        let wrong = Request::Show {
            thread_id: "caller".into(),
            messages: 0,
        };
        assert!(request(other.path(), wrong).await.is_err());
        Ok(())
    }
}
