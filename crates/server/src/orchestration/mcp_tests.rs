use super::*;

#[actix_web::test]
#[ignore = "Uses the local Codex account and gpt-6.2-sol with high reasoning effort"]
async fn real_codex_sol_high_calls_ice_tools() -> io::Result<()> {
    let (_, workspace) = smoke(
        |project, thread| format!(
            "This is a smoke test of Ice Code tools in a temporary workspace. \
             Use only these Ice Code tools. Run ice_project_list and ice_project_read for project {project}; \
             ice_thread_list and ice_thread_read for the calling thread {thread}; ice_thread_configure \
             with no modelSelection to read the current model. Then use ice_thread_launch to make an \
             idle thread titled Ice MCP temporary thread without a message, ice_thread_wait on the new \
             thread, and ice_thread_update to rename it to Ice MCP verified thread. \
             If each tool succeeded, answer ICE_MCP_OK. If a tool fails, report its name and error."
        ),
        &["ice_project_list", "ice_project_read", "ice_thread_list", "ice_thread_read",
            "ice_thread_configure", "ice_thread_launch", "ice_thread_wait", "ice_thread_update"],
        true,
        None,
    ).await?;
    assert!(
        workspace
            .threads
            .values()
            .any(|thread| { thread.title == "Ice MCP verified thread" && thread.runs.is_empty() })
    );
    Ok(())
}

#[actix_web::test]
#[ignore = "Uses the local Codex account and creates temporary child threads"]
async fn real_codex_sol_high_returns_output_and_delegated_result() -> io::Result<()> {
    let (_, workspace) = smoke(
        |_, _| "Use only the indicated Ice Code tools in this temporary workspace. \
                 Call orchestrator_capabilities with search gpt-6.2-sol. Call create_threads to create one idle thread with the title Output fixture. \
                 Use ice_thread_send to ask that thread to use ice_submit_output to return {\"value\":17}. \
                 Include outputSchema {\"type\":\"object\",\"properties\":{\"value\":{\"type\":\"integer\"}},\"required\":[\"value\"]}. \
                 Call ice_thread_wait for the returned runId with untilOutput true and timeoutMs 45000. Confirm the returned output. \
                 Use delegate_task with mode wait and timeoutMs 45000, task 'Reply exactly DELEGATED_FIXTURE. No tools are needed.' \
                 Use task_status for its handle and confirm the returned summary. Reply ICE_MCP_OK if all succeeded. \
                 If a call fails, report the failing tool and its error."
            .into(),
        &["orchestrator_capabilities", "create_threads", "ice_thread_send", "ice_submit_output",
            "ice_thread_wait", "delegate_task", "task_status"],
        false,
        None,
    ).await?;
    assert!(
        workspace
            .threads
            .values()
            .flat_map(|thread| &thread.runs)
            .any(|run| {
                run.output
                    .as_ref()
                    .is_some_and(|output| output.value == serde_json::json!({"value":17}))
            })
    );
    assert!(
        workspace
            .delegated_tasks
            .values()
            .any(|task| task.acknowledged)
    );
    Ok(())
}

#[actix_web::test]
#[ignore = "Uses Codex gpt-6.2-sol high with a temporary Git repository and local scheduler"]
async fn real_codex_sol_high_creates_worktree_and_saves_schedule() -> io::Result<()> {
    let (_, workspace) = smoke(
        |_, _| "Use only the named Ice Code tools in this temporary workspace. \
                Call ice_worktree_status and ice_worktree_list. Then use ice_thread_launch with title Worktree fixture, \
                no message, and workspaceStrategy {\"type\":\"worktree\",\"baseRef\":\"main\",\"branch\":\"ice-mcp-fixture\",\"startFromOrigin\":false}. \
                Use ice_thread_organize to pin that thread, and look it up with ice_thread_search. \
                Use schedule_task to save a disabled interval task (everyMs 60000, prompt 'Reply SCHEDULE_FIXTURE', enabled false). \
                Use list_scheduled_tasks and delete_scheduled_task for the saved task ID. \
                If all calls succeeded reply ICE_MCP_OK. If a call fails, report its name and error."
            .into(),
        &["ice_worktree_status", "ice_worktree_list", "ice_thread_launch", "ice_thread_organize", "ice_thread_search",
            "schedule_task", "list_scheduled_tasks", "delete_scheduled_task"],
        false,
        None,
    ).await?;
    assert!(workspace.threads.values().any(|thread| {
        thread.title == "Worktree fixture"
            && thread.branch.as_deref() == Some("ice-mcp-fixture")
            && thread.metadata.worktree_path.is_some()
            && thread.metadata.pinned_at.is_some()
    }));
    assert!(workspace.scheduled_tasks.is_empty());
    Ok(())
}

#[actix_web::test]
#[ignore = "Uses Codex gpt-6.2-sol high with a simulated user answering one secret card"]
async fn real_codex_sol_high_requests_private_input() -> io::Result<()> {
    use t3coder_core::orchestration::SecretStatus;

    let (_, workspace) = smoke(
        |_, _| r#"Use only these named Ice Code tools in this temporary workspace.
Call request_secret with label "Ice private fixture", reason "Test a scheduled task",
clientRequestId "private-fixture", and timeoutMs 60000. The test user will enter a fixture secret.
After receiving a secretRef, call schedule_task with clientRequestId "private-schedule",
enabled false, prompt "Fixture only", and schedule {"type":"webhook","signature":
{"header":"x-hub-signature-256","prefix":"sha256=","encoding":"hex","secretRef":"use the returned reference here"}}.
Confirm webhookSignature set. Call delete_scheduled_task for the saved task. End with ICE_MCP_OK
once all succeed. Never put the secret or its reference in your reply."#
            .into(),
        &["request_secret", "schedule_task", "delete_scheduled_task"],
        false,
        Some(|service| {
            let pending = service.read(|workspace| {
                workspace.threads.values().find_map(|thread| {
                    let request = thread.runs.last()?.secret_requests.iter().find(|request| {
                        request.label == "Ice private fixture" && request.status == SecretStatus::Pending
                    })?;
                    Some((thread.id.clone(), request.id))
                })
            })?;
            if let Some((thread, id)) = pending {
                service.answer_secret(&thread, id, SecretAnswer::Save(
                    [(String::new(), "fixture-only-signing-key".to_owned())].into(),
                ))?;
            }
            Ok(())
        }),
    ).await?;
    assert!(workspace.scheduled_tasks.is_empty());
    let persisted = serde_json::to_string(&workspace)?;
    assert!(!persisted.contains("fixture-only-signing-key"));
    assert!(
        workspace
            .threads
            .values()
            .flat_map(|thread| &thread.runs)
            .flat_map(|run| &run.secret_requests)
            .any(|request| request.status == SecretStatus::Saved)
    );
    Ok(())
}

async fn smoke(
    prompt: impl FnOnce(&str, &str) -> String,
    expected: &[&str],
    resume: bool,
    answer: Option<fn(&Orchestration) -> io::Result<()>>,
) -> io::Result<(Run, Workspace)> {
    let home = tempfile::tempdir()?;
    let project_root = tempfile::tempdir()?;
    use crate::local::repository::checked;
    checked(project_root.path(), &["init", "-b", "main", "--", "."])?;
    checked(
        project_root.path(),
        &[
            "-c",
            "user.name=Ice MCP Test",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Initial fixture",
        ],
    )?;
    let service = Orchestration::open(home.path())?;
    service.refresh_catalog().await;
    let model = ModelSelection {
        instance_id: CODEX_INSTANCE.into(),
        model: "gpt-6.2-sol".into(),
    };
    let options = TurnOptions {
        reasoning_effort: Some("high".into()),
        permissions: Some(t3coder_core::orchestration::PermissionMode::AutoAcceptEdits),
        ..Default::default()
    };
    service.validate_model(&model, None)?;
    service.validate_options(&model, &options)?;
    let project_id = Uuid::new_v4().to_string();
    let thread_id = Uuid::new_v4().to_string();
    service.edit(|workspace| {
        workspace.add_project(
            project_id.clone(),
            project_root.path().to_owned(),
            "Ice MCP test".into(),
            None,
        )
    })?;
    let prompt = prompt(&project_id, &thread_id);
    service.open_thread(
        NewThread {
            id: thread_id.clone(),
            project_id,
            title: "MCP smoke test".into(),
            model,
            branch: None,
        },
        Some(Prompt {
            output_schema: None,
            id: Uuid::new_v4().to_string(),
            text: prompt,
            options: options.clone(),
            attachments: Vec::new(),
            model: None,
        }),
    )?;
    let result = async {
        let run = wait_for_run(&service, &thread_id, answer).await?;
        let calls = audit(&service);
        if resume && run.status == RunStatus::Completed {
            let native = service.read(|workspace| workspace.threads[&thread_id].native_id.clone())?;
            service.send(&thread_id, Prompt {
                id:Uuid::new_v4().to_string(),model:None,options,attachments:Vec::new(),output_schema:None,
                text:format!(
                    "Read the calling thread {thread_id} with ice_thread_read. \
                     Then use ice_thread_transfer with action fork and title 'Ice fork fixture' to fork it from the latest stable run. \
                     Use ice_thread_send to ask the forked thread to call ice_thread_read for its own thread ID, then reply ICE_FORK_OK. \
                     Use ice_thread_wait on the returned runId until it completes. \
                     When all calls succeed, answer ICE_MCP_RESUME_OK. Use only the named Ice Code tools. \
                     If any call fails, give its name and error."
                ),
            })?;
            let continuation=wait_for_run(&service, &thread_id, None).await?;
            assert_eq!(continuation.status,RunStatus::Completed,"{:?}",continuation.error);
            assert!(continuation.replies.iter().any(|reply|reply.text.contains("ICE_MCP_RESUME_OK")));
            let resume_calls = &audit(&service)[calls.len()..];
            for name in ["ice_thread_read", "ice_thread_transfer", "ice_thread_send", "ice_thread_wait"] {
                assert!(resume_calls.iter().any(|(tool, ok)| tool == name && *ok), "{name}: {resume_calls:?}");
            }
            assert!(native.is_some());
            assert_eq!(native,service.read(|workspace|workspace.threads[&thread_id].native_id.clone())?);
            assert!(service.read(|workspace| workspace.threads.values().any(|fork| {
                fork.title == "Ice fork fixture"
                    && fork.native_id.is_some() && fork.native_id != native
                    && fork.local_runs().last().is_some_and(|run| {
                        run.replies.iter().any(|reply| reply.text.contains("ICE_FORK_OK"))
                    })
            }))?);
            println!("Resume and fork calls: {resume_calls:?}");
        }
        Ok::<_,io::Error>((run,calls))
    }.await;
    service.shutdown().await;
    let (run, calls) = result?;
    let reply = run
        .replies
        .iter()
        .map(|reply| reply.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    println!("Ice MCP calls: {calls:?}");
    assert_eq!(run.status, RunStatus::Completed, "{:?}: {reply}", run.error);
    for &name in expected {
        assert!(
            calls.iter().any(|(called, ok)| called == name && *ok),
            "{name} was not successful: {reply}"
        );
    }
    assert!(reply.contains("ICE_MCP_OK"), "{reply}");
    Ok((run, service.read(Clone::clone)?))
}

async fn wait_for_run(
    service: &Orchestration,
    thread_id: &str,
    answer: Option<fn(&Orchestration) -> io::Result<()>>,
) -> io::Result<Run> {
    let mut changes = service.subscribe();
    timeout(Duration::from_secs(200), async {
        loop {
            let result = service.read(|workspace| {
                workspace
                    .threads
                    .get(thread_id)
                    .and_then(|thread| thread.runs.last())
                    .filter(|run| !run.status.is_active())
                    .cloned()
            })?;
            if let Some(run) = result {
                return Ok::<_, io::Error>(run);
            }
            if let Some(answer) = answer {
                answer(service)?;
            }
            let approvals = service.read(|workspace| {
                workspace
                    .threads
                    .values()
                    .filter_map(|thread| {
                        let run = thread.runs.last()?;
                        (!run.approvals.is_empty())
                            .then(|| (thread.id.clone(), run.id, run.approvals.clone()))
                    })
                    .collect::<Vec<_>>()
            })?;
            for (target, run_id, approvals) in approvals {
                for approval in approvals {
                    use t3coder_core::orchestration::ApprovalKind;
                    // Only the Ice MCP server in this isolated workspace may be approved.
                    let approved = approval.prompt.kind == ApprovalKind::McpElicitation
                        && matches!(
                            approval.prompt.detail.as_deref(),
                            Some("ice-code" | "ice-code-direct")
                        );
                    service.respond_to_approval(&target, run_id, approval.id, approved)?;
                }
            }
            changes.changed().await.map_err(io::Error::other)?;
        }
    })
    .await
    .map_err(io::Error::other)?
}

fn audit(service: &Orchestration) -> Vec<(String, bool)> {
    service
        .mcp
        .lock()
        .expect("MCP server lock")
        .as_ref()
        .map(|server| server.calls())
        .unwrap_or_default()
}
