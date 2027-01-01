use super::*;
use crate::orchestration::test_provider::TestProvider;
use crate::provider::Turn;
use ice::orchestration::QueuedRun;

struct Fixture {
    origin: Uuid,
    tasks: [Uuid; 4],
    commands: mpsc::UnboundedReceiver<RunControl>,
    stopped: watch::Receiver<bool>,
}

fn prepare(service: &Arc<Orchestration>, dir: &Path) -> io::Result<Fixture> {
    let model = ModelSelection {
        instance_id: CODEX_INSTANCE.into(),
        model: "test".into(),
    };
    let tasks = [
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    ];
    let (origin, _) = service.edit(|ws| {
        ws.add_project("p".into(), dir.into(), "Project".into(), None)?;
        ws.open_thread("t".into(), "p".into(), "Parent".into(), model.clone())?;
        let parent = ws.thread_mut("t")?;
        parent.begin("user".into(), "Delegate".into(), None)?;
        parent.start_run()?;
        parent.runs[0].provider_turn_id = Some("turn".into());
        let origin = parent.runs[0].id;
        parent.queued.push(QueuedRun {
            hold: None,
            run: Run::new(
                model.clone(),
                Default::default(),
                "follow".into(),
                "Keep me".into(),
                vec![],
            ),
            fresh_context: false,
        });
        for id in tasks {
            let child = id.to_string();
            ws.open_thread(child.clone(), "p".into(), "Child".into(), model.clone())?;
            let thread = ws.thread_mut(&child)?;
            thread.begin("prompt".into(), "Task".into(), None)?;
            thread.start_run()?;
            ws.delegated_tasks.insert(
                id,
                DelegatedTask {
                    id,
                    parent_run: origin,
                    parent_thread: "t".into(),
                    child_thread: child,
                    wake_parent: true,
                    cancelled: false,
                    acknowledged: false,
                    delivered: false,
                },
            );
        }
        Ok(origin)
    })?;
    let (stop, stopped) = watch::channel(false);
    let (control, commands) = mpsc::unbounded_channel();
    service.lock()?.active.insert(
        origin,
        ActiveRun {
            progress: Default::default(),
            stop,
            control,
            sending_queued: None,
        },
    );
    Ok(Fixture {
        origin,
        tasks,
        commands,
        stopped,
    })
}

fn finish(service: &Arc<Orchestration>, id: Uuid) -> io::Result<()> {
    service.edit(|ws| {
        let child = ws.thread_mut(&id.to_string())?;
        child.runs[0].update_reply("result".into(), &format!("result for {id}"), true);
        child.runs[0].finish(RunStatus::Completed, None);
        Ok(())
    })?;
    let store = service.lock()?;
    service.deliver_completed_tasks(&store);
    Ok(())
}

#[tokio::test]
async fn sole_completion_waits_for_approval_and_reaches_the_same_turn_once() -> io::Result<()> {
    use ice::orchestration::{ApprovalKind, ApprovalPrompt};

    let dir = tempfile::tempdir()?;
    let service = Orchestration::open(dir.path())?;
    let Fixture {
        origin,
        tasks,
        mut stopped,
        mut commands,
    } = prepare(&service, dir.path())?;
    let job = service.read(|ws| Job::new(ws, &ws.threads["t"], &ws.threads["t"].runs[0]))?;
    let turn = Turn {
        thread_id: "t".into(),
        turn_id: "turn".into(),
    };
    let (events, incoming) = mpsc::unbounded_channel();
    let mut provider = TestProvider {
        incoming: Some(incoming),
        ..Default::default()
    };
    events
        .send(ProviderEvent::ApprovalRequested {
            turn: turn.clone(),
            id: RequestId::Number(1),
            prompt: ApprovalPrompt {
                kind: ApprovalKind::Command,
                detail: Some("git status".into()),
                directory: None,
                reason: None,
                can_approve: true,
            },
        })
        .map_err(io::Error::other)?;
    {
        let mut worker = Box::pin(service.observe_turn(
            &mut provider,
            turn.clone(),
            &job,
            &mut stopped,
            &mut commands,
        ));
        assert!(futures_util::poll!(&mut worker).is_pending());
        let approval = service.read(|ws| ws.threads["t"].runs[0].approvals[0].id)?;
        finish(&service, tasks[0])?;
        assert!(futures_util::poll!(&mut worker).is_pending());
        assert!(!service.read(|ws| ws.delegated_tasks[&tasks[0]].delivered)?);
        service.respond_to_approval("t", origin, approval, true)?;
        assert!(futures_util::poll!(&mut worker).is_pending());
        assert!(service.read(|ws| ws.delegated_tasks[&tasks[0]].delivered)?);
        events
            .send(ProviderEvent::ApprovalResolved(RequestId::Number(1)))
            .map_err(io::Error::other)?;
        events
            .send(ProviderEvent::TurnFinished {
                turn,
                status: TurnStatus::Completed,
            })
            .map_err(io::Error::other)?;
        assert_eq!(worker.await?, TurnStatus::Completed);
    }
    assert_eq!(provider.received.len(), 2);
    assert_eq!(provider.received[0], "approved=true");
    assert!(provider.received[1].contains(&format!("result for {}", tasks[0])));
    service.lock()?.active.remove(&origin);
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn delegated_results_stay_with_the_originating_turn() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let service = Orchestration::open(dir.path())?;
    let Fixture {
        origin,
        tasks,
        mut commands,
        stopped,
    } = prepare(&service, dir.path())?;
    let job = service.read(|ws| Job::new(ws, &ws.threads["t"], &ws.threads["t"].runs[0]))?;
    let turn = Turn {
        thread_id: "t".into(),
        turn_id: "turn".into(),
    };
    let mut provider = TestProvider::default();
    finish(&service, tasks[0])?;
    finish(&service, tasks[1])?;
    assert!(matches!(
        commands.try_recv(),
        Ok(RunControl::DeliverCompletion)
    ));
    service.steer_completion(&mut provider, &turn, &job).await?;
    // A second signal must not replay either result.
    service.steer_completion(&mut provider, &turn, &job).await?;
    assert_eq!(provider.received.len(), 1);
    for id in &tasks[..2] {
        assert!(provider.received[0].contains(&format!("result for {id}")));
    }
    finish(&service, tasks[2])?;
    provider.reject = true;
    assert!(
        service
            .steer_completion(&mut provider, &turn, &job)
            .await
            .is_err()
    );
    finish(&service, tasks[3])?;
    service.interrupt("t", origin)?;
    assert!(*stopped.borrow());
    service.steer_completion(&mut provider, &turn, &job).await?;
    assert_eq!(provider.received.len(), 2);
    service.read(|ws| {
        let thread = &ws.threads["t"];
        assert_eq!(thread.queued.len(), 1);
        assert_eq!(thread.queued[0].run.message_id, "follow");
        assert_eq!(thread.runs.len(), 1);
        assert!(thread.runs[0].steering.is_empty());
        assert!(ws.delegated_tasks[&tasks[0]].delivered && ws.delegated_tasks[&tasks[1]].delivered);
        assert!(!ws.delegated_tasks[&tasks[2]].delivered);
        assert!(result_run(ws, &ws.delegated_tasks[&tasks[2]]).is_some());
        assert!(!pending_delegated(ws, "t"));
    })?;
    service.lock()?.active.remove(&origin);
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn delegated_results_never_restart_a_completed_parent_including_on_upgrade() -> io::Result<()>
{
    let dir = tempfile::tempdir()?;
    let service = Orchestration::open(dir.path())?;
    let Fixture {
        origin,
        tasks,
        mut commands,
        ..
    } = prepare(&service, dir.path())?;
    // Three children completed before the user's turn settled, one afterwards.
    for id in &tasks[..3] {
        finish(&service, *id)?;
    }
    assert!(matches!(
        commands.try_recv(),
        Ok(RunControl::DeliverCompletion)
    ));
    service.edit(|ws| {
        let parent = ws.thread_mut("t")?;
        parent.runs[0].finish(RunStatus::Completed, None);
        assert_eq!(parent.queued.len(), 1);
        Ok(())
    })?;
    service.lock()?.active.remove(&origin);
    finish(&service, tasks[3])?;
    service.arm_task_wakeup(tasks[3])?;
    service.edit(|ws| {
        let parent = ws.thread_mut("t")?;
        assert_eq!(parent.runs.len(), 1);
        assert_eq!(parent.queued.len(), 1);
        for id in &tasks[..3] {
            let run = Run::new(
                parent.model.clone(),
                Default::default(),
                format!("ice-task-completion:{id}"),
                "old".into(),
                vec![],
            );
            parent.queued.push(QueuedRun {
                hold: None,
                run,
                fresh_context: false,
            });
        }
        Ok(())
    })?;
    service.shutdown().await;
    drop(service);
    let service = Orchestration::open(dir.path())?;
    service.read(|ws| {
        let parent = &ws.threads["t"];
        assert_eq!(parent.queued.len(), 1);
        assert_eq!(parent.queued[0].run.message_id, "follow");
        assert_eq!(parent.runs.len(), 1);
        assert!(!pending_delegated(ws, "t"));
        assert!(
            tasks
                .iter()
                .all(|id| result_run(ws, &ws.delegated_tasks[id]).is_some())
        );
    })?;
    service.shutdown().await;
    Ok(())
}
