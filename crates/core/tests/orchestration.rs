use std::{io, path::PathBuf};

use t3coder_core::orchestration::{ModelSelection, RunStatus, Workspace};

#[test]
fn a_retried_prompt_does_not_duplicate_the_run_and_restart_keeps_native_context() -> io::Result<()>
{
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

    let mut restored: Workspace = serde_json::from_slice(&serde_json::to_vec(&workspace)?)?;
    restored.recover_runs();
    let thread = restored.thread_mut("thread")?;
    assert_eq!(thread.native_id.as_deref(), Some("native-thread"));
    assert_eq!(thread.runs[0].id, run);
    assert_eq!(thread.runs[0].status, RunStatus::Interrupted);
    assert_eq!(thread.runs[0].replies[0].text, "Partial reply");
    assert!(
        thread
            .begin("other".into(), "Follow-up".into(), None)?
            .is_some()
    );
    Ok(())
}
