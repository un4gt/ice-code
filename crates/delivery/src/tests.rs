use std::io;

use ice::orchestration::{ModelSelection, QueueHold, QueuedRun, Run, Thread, Workspace};
use ice::provider::{DispatchMode, FollowUp, ProviderDriver};
use uuid::Uuid;

use super::*;

fn pending() -> io::Result<Workspace> {
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), std::env::current_dir()?, "Project".into(), None)?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "test".into(),
    };
    workspace.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
    let thread = workspace.thread_mut("t")?;
    for text in ["B", "C", "D"] {
        let run = Run::new(
            model.clone(),
            Default::default(),
            text.into(),
            text.into(),
            vec![],
        );
        enqueue(thread, QueuedRun::new(run, false));
    }
    Ok(workspace)
}

fn take(thread: &mut Thread, action: Start) -> io::Result<Option<String>> {
    take_next(thread, action, |_, _| Ok(()))
        .map(|item| item.map(|item| item.run.prompt))
        .map_err(|(_, error)| error)
}

#[test]
fn send_now_releases_remaining_messages_in_order() -> io::Result<()> {
    let mut workspace = pending()?;
    let thread = workspace.thread_mut("t")?;
    let selected = thread.queued[1].run.id;
    thread.queued[0].run.steer_when_ready_run_id = Some(Uuid::new_v4());
    hold(thread, QueueHold::UserStopped);
    assert!(
        thread
            .queued
            .iter()
            .all(|item| item.run.steer_when_ready_run_id.is_none())
    );
    assert!(take(thread, Start::Automatic)?.is_none());
    assert_eq!(
        take(thread, Start::SendNow(selected))?.as_deref(),
        Some("C")
    );
    assert!(!thread.metadata.queue_held);
    assert!(thread.queued.iter().all(|item| item.hold.is_none()));
    assert_eq!(take(thread, Start::Automatic)?.as_deref(), Some("B"));
    assert_eq!(take(thread, Start::Automatic)?.as_deref(), Some("D"));
    assert!(take(thread, Start::Automatic)?.is_none());
    Ok(())
}

#[test]
fn recovery_is_idempotent_and_resume_requires_the_same_head() -> io::Result<()> {
    let mut workspace = pending()?;
    let thread = workspace.thread_mut("t")?;
    hold_pending(thread, QueueHold::ProviderFailed);
    thread.queued[0].run.steer_when_ready_run_id = Some(Uuid::new_v4());
    assert!(recover(&mut workspace)?);
    assert!(!recover(&mut workspace)?);
    let thread = workspace.thread_mut("t")?;
    let action = Start::Resume {
        expected_first: thread.queued[0].run.id,
    };
    thread.queued.swap(0, 1);
    assert!(take(thread, action).is_err());
    assert!(
        thread
            .queued
            .iter()
            .all(|item| item.hold == Some(QueueHold::ProviderFailed))
    );
    thread.queued.swap(0, 1);
    assert_eq!(take(thread, action)?.as_deref(), Some("B"));
    assert!(take(thread, action).is_err());
    assert_eq!(take(thread, Start::Automatic)?.as_deref(), Some("C"));
    Ok(())
}

fn decide(thread: &Thread, mode: DeliveryMode) -> io::Result<Route> {
    route(
        thread,
        Request {
            mode,
            model: &thread.model,
            options: &Default::default(),
            driver: Some(ProviderDriver::Codex),
            preference: FollowUp::Steer,
            requires_own_turn: false,
        },
    )
}

#[test]
fn only_client_messages_can_wake_a_paused_thread() -> io::Result<()> {
    let mut workspace = pending()?;
    let thread = workspace.thread_mut("t")?;
    hold(thread, QueueHold::UserStopped);
    assert_eq!(decide(thread, DeliveryMode::Auto)?, Route::Queue);
    assert_eq!(decide(thread, DeliveryMode::Queue)?, Route::Queue);
    assert_eq!(
        decide(
            thread,
            DeliveryMode::Dispatch(DispatchMode::QueueAfterActive)
        )?,
        Route::Queue
    );
    assert_eq!(
        decide(thread, DeliveryMode::ClientIntent(None))?,
        Route::Start
    );
    assert_eq!(
        decide(
            thread,
            DeliveryMode::Dispatch(DispatchMode::StartImmediately)
        )?,
        Route::Start
    );
    Ok(())
}

#[test]
fn targeted_restart_cannot_interrupt_a_stopping_or_different_turn() -> io::Result<()> {
    let mut workspace = pending()?;
    let thread = workspace.thread_mut("t")?;
    let id = thread
        .begin_with_options("A".into(), "A".into(), None, Default::default())?
        .expect("active run");
    let restart =
        |target_run_id| DeliveryMode::Dispatch(DispatchMode::RestartActive { target_run_id });
    assert_eq!(decide(thread, restart(id))?, Route::Restart(id));
    assert!(decide(thread, restart(Uuid::new_v4())).is_err());
    thread.runs[0].stop_requested = true;
    assert!(decide(thread, restart(id)).is_err());
    assert_eq!(
        decide(thread, DeliveryMode::ClientIntent(None))?,
        Route::Queue
    );
    Ok(())
}
