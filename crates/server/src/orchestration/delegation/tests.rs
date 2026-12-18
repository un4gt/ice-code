use super::*;
use crate::provider::{ThreadRequest, Turn};
use futures_util::future::BoxFuture;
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
    service
        .lock()?
        .active
        .insert(origin, ActiveRun { stop, control });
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

struct TestProvider {
    reject: bool,
    received: Vec<String>,
}

impl Provider for TestProvider {
    fn steer_turn<'a>(
        &'a mut self,
        _: &'a Turn,
        _: &'a str,
        text: &'a str,
        _: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>> {
        self.received.push(text.into());
        Box::pin(async {
            if self.reject {
                Err(io::Error::other("turn ended"))
            } else {
                Ok(())
            }
        })
    }
    fn open_thread<'a>(&'a mut self, _: ThreadRequest<'a>) -> BoxFuture<'a, io::Result<String>> {
        unreachable!()
    }
    fn start_turn<'a>(&'a mut self, _: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        unreachable!()
    }
    fn interrupt_turn<'a>(&'a mut self, _: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        unreachable!()
    }
    fn respond_to_approval<'a>(
        &'a mut self,
        _: &'a RequestId,
        _: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        unreachable!()
    }
    fn answer_questions<'a>(
        &'a mut self,
        _: &'a RequestId,
        _: serde_json::Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        unreachable!()
    }
    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        unreachable!()
    }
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
    let mut provider = TestProvider {
        reject: false,
        received: vec![],
    };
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
