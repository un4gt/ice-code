use std::{io, path::PathBuf};

use ice::{
    environment::EnvironmentIdentity,
    orchestration::{
        ApprovalKind, ApprovalPrompt, ModelSelection, PendingApproval, RunStatus, ThreadMetadata,
        ThreadMutation, ThreadSection, TurnOptions, Workspace,
    },
};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

fn workspace_with_thread() -> io::Result<Workspace> {
    let mut workspace = Workspace::default();
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "model".into(),
    };
    workspace.add_project(
        "project".into(),
        PathBuf::from("workspace"),
        "Project".into(),
        None,
    )?;
    workspace.open_thread("thread".into(), "project".into(), "Thread".into(), model)?;
    Ok(workspace)
}

#[test]
fn a_retried_prompt_does_not_duplicate_the_run_and_restart_keeps_native_context() -> io::Result<()>
{
    let mut workspace = workspace_with_thread()?;
    let thread = workspace.thread_mut("thread")?;
    let run = thread
        .begin("message".into(), "First prompt".into(), None)?
        .unwrap();
    assert!(
        thread
            .begin("message".into(), "First prompt".into(), None)?
            .is_none()
    );
    assert_eq!(
        thread
            .begin("other".into(), "Follow-up".into(), None)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    thread.native_id = Some("native-thread".into());
    thread.runs[0].start();
    thread.runs[0].update_reply("item".into(), "Partial reply", false);

    let mut legacy = serde_json::to_value(&workspace)?;
    let legacy_thread = legacy["threads"]["thread"].as_object_mut().unwrap();
    for field in ["metadata", "branch", "title_revision"] {
        legacy_thread.remove(field);
    }
    legacy_thread.get_mut("runs").unwrap()[0]
        .as_object_mut()
        .unwrap()
        .remove("options");
    let mut restored: Workspace = serde_json::from_value(legacy)?;
    restored.recover_runs();
    let thread = restored.thread_mut("thread")?;
    assert_eq!(thread.metadata, ThreadMetadata::default());
    assert_eq!(thread.branch, None);
    assert_eq!(thread.title_revision, 0);
    assert_eq!(thread.native_id.as_deref(), Some("native-thread"));
    assert_eq!(thread.runs[0].id, run);
    assert_eq!(thread.runs[0].options, TurnOptions::default());
    assert_eq!(thread.runs[0].status, RunStatus::Interrupted);
    assert_eq!(thread.runs[0].replies[0].text, "Partial reply");
    assert!(
        thread
            .begin("other".into(), "Follow-up".into(), None)?
            .is_some()
    );
    Ok(())
}

#[test]
fn sidebar_uses_inactivity_and_snooze_deadlines_without_losing_manual_state() -> io::Result<()> {
    let mut workspace = workspace_with_thread()?;
    let created_at = OffsetDateTime::UNIX_EPOCH;
    let now = created_at + Duration::days(7);
    let thread = workspace.thread_mut("thread")?;
    thread.created_at = created_at.format(&Rfc3339).unwrap();
    thread.updated_at = thread.created_at.clone();
    assert_eq!(thread.section(now, true), ThreadSection::Settled);
    assert_eq!(thread.section(now, false), ThreadSection::Active);

    workspace.mutate_thread("thread", ThreadMutation::Activate, now)?;
    assert_eq!(
        workspace.threads["thread"].section(now, true),
        ThreadSection::Active
    );
    workspace.mutate_thread("thread", ThreadMutation::Pin(true), now)?;
    workspace.mutate_thread("thread", ThreadMutation::Archive(true), now)?;
    assert_eq!(
        workspace.threads["thread"].section(now, true),
        ThreadSection::Archived
    );
    workspace.mutate_thread("thread", ThreadMutation::Archive(false), now)?;
    assert_eq!(
        workspace.threads["thread"].section(now + Duration::days(30), true),
        ThreadSection::Pinned
    );

    let deadline = now + Duration::days(14);
    workspace.mutate_thread("thread", ThreadMutation::Snooze(deadline), now)?;
    let thread = workspace.thread_mut("thread")?;
    assert_eq!(thread.section(now, true), ThreadSection::Snoozed);
    let metadata = thread.metadata.clone();
    thread.wake_for_attention(deadline);
    assert_eq!(thread.metadata, metadata);
    assert_eq!(thread.section(deadline, true), ThreadSection::Active);
    assert_eq!(thread.activity_at(deadline), deadline);
    assert_eq!(
        thread.section(deadline + Duration::days(7), true),
        ThreadSection::Settled
    );

    let wake_at = deadline - Duration::days(1);
    workspace.mutate_thread("thread", ThreadMutation::Wake, wake_at)?;
    assert_eq!(workspace.threads["thread"].activity_at(wake_at), wake_at);
    Ok(())
}

#[test]
fn run_start_and_attention_apply_to_the_current_run() -> io::Result<()> {
    let mut workspace = workspace_with_thread()?;
    let now = OffsetDateTime::now_utc();
    let deadline = now + Duration::hours(1);
    workspace.mutate_thread("thread", ThreadMutation::Pin(true), now)?;
    workspace.mutate_thread("thread", ThreadMutation::Settle, now)?;
    assert_eq!(
        workspace.threads["thread"].section(now, false),
        ThreadSection::Settled
    );
    workspace
        .thread_mut("thread")?
        .begin("message".into(), "First prompt".into(), None)?;
    for mutation in [ThreadMutation::Snooze(deadline), ThreadMutation::Delete] {
        assert_eq!(
            workspace
                .mutate_thread("thread", mutation, now)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
    }
    let thread = workspace.thread_mut("thread")?;
    assert_eq!(thread.section(now, false), ThreadSection::Settled);
    thread.start_run()?;
    assert_eq!(thread.section(now, true), ThreadSection::Active);
    assert!(thread.metadata.settled_at.is_none());

    workspace.mutate_thread("thread", ThreadMutation::Snooze(deadline), now)?;
    let thread = workspace.thread_mut("thread")?;
    assert_eq!(thread.section(now, true), ThreadSection::Snoozed);
    thread.runs[0].approvals.push(PendingApproval {
        created_at: now.to_string(),
        id: Uuid::nil(),
        prompt: ApprovalPrompt {
            kind: ApprovalKind::Command,
            detail: None,
            directory: None,
            reason: None,
            can_approve: true,
        },
    });
    let approval_at = now + Duration::minutes(1);
    thread.wake_for_attention(approval_at);
    assert_eq!(thread.section(approval_at, true), ThreadSection::Active);
    assert_eq!(thread.activity_at(approval_at), approval_at);
    let metadata = thread.metadata.clone();
    thread.wake_for_attention(approval_at + Duration::minutes(1));
    assert_eq!(thread.metadata, metadata);
    assert_eq!(
        workspace
            .mutate_thread("thread", ThreadMutation::Snooze(deadline), approval_at)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );

    workspace.thread_mut("thread")?.runs[0].finish(RunStatus::Interrupted, None);
    for revision in 1..=2 {
        workspace.mutate_thread("thread", ThreadMutation::Rename("Same title".into()), now)?;
        assert_eq!(workspace.threads["thread"].title_revision, revision);
    }
    workspace.mutate_thread("thread", ThreadMutation::Delete, now)?;
    assert!(!workspace.threads.contains_key("thread"));
    Ok(())
}

#[test]
fn thread_reference_escapes_the_id_and_uses_only_the_stable_environment_id() {
    let mut environment = EnvironmentIdentity {
        id: Uuid::nil(),
        name: "machine1".into(),
    };
    let reference = environment.thread_reference("thread/雪?#%");
    assert_eq!(
        reference,
        "ice-thread://v1/00000000-0000-0000-0000-000000000000/thread%2F%E9%9B%AA%3F%23%25"
    );
    environment.name = "machine2".into();
    assert_eq!(environment.thread_reference("thread/雪?#%"), reference);
}

#[test]
fn workspace_clone_shares_unchanged_threads_and_roundtrips_json() -> io::Result<()> {
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), PathBuf::from("."), "Project".into(), None)?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
    };
    workspace.open_thread("t1".into(), "p".into(), "One".into(), model.clone())?;
    workspace.open_thread("t2".into(), "p".into(), "Two".into(), model)?;
    workspace
        .thread_mut("t1")?
        .begin("m1".into(), "hello".into(), None)?;
    workspace.thread_mut("t1")?.runs[0].diff = Some("diff --git a/x b/x\n+1\n".into());

    let mut cloned = workspace.clone();
    assert!(std::sync::Arc::ptr_eq(
        &workspace.threads["t1"],
        &cloned.threads["t1"]
    ));
    assert!(std::sync::Arc::ptr_eq(
        &workspace.threads["t2"],
        &cloned.threads["t2"]
    ));

    cloned.thread_mut("t2")?.title = "Two updated".into();
    assert!(std::sync::Arc::ptr_eq(
        &workspace.threads["t1"],
        &cloned.threads["t1"]
    ));
    assert!(!std::sync::Arc::ptr_eq(
        &workspace.threads["t2"],
        &cloned.threads["t2"]
    ));

    let json = serde_json::to_string(&cloned).map_err(io::Error::other)?;
    let restored: Workspace = serde_json::from_str(&json).map_err(io::Error::other)?;
    assert_eq!(
        restored.threads["t1"].runs[0].diff.as_deref(),
        Some("diff --git a/x b/x\n+1\n")
    );
    assert_eq!(restored.threads["t2"].title, "Two updated");
    Ok(())
}
