use ice::orchestration::{DelegatedTask, MessageDelivery, QueuedRun};
use serde_json::json;

use super::*;

pub(crate) fn pending_delegated(workspace: &Workspace, thread_id: &str) -> bool {
    workspace
        .delegated_tasks
        .values()
        .filter(|task| task.parent_thread == thread_id)
        .any(|task| {
            workspace
                .threads
                .get(&task.child_thread)
                .is_some_and(|child| {
                    child.runs.last().is_some_and(|run| run.status.is_active())
                        || (!child.metadata.queue_held && !child.queued.is_empty())
                        || crate::mcp::pull_requests::waiting(child)
                        || pending_delegated(workspace, &child.id)
                        || (task.wake_parent && !task.acknowledged && !task.delivered)
                })
        })
}

pub(crate) fn result_run<'a>(workspace: &'a Workspace, task: &DelegatedTask) -> Option<&'a Run> {
    let child = workspace.threads.get(&task.child_thread)?;
    if pending_delegated(workspace, &child.id)
        || (!child.metadata.queue_held && !child.queued.is_empty())
    {
        return None;
    }
    child.runs.last().filter(|run| !run.status.is_active())
}

pub(crate) fn result_summary(run: &Run) -> Option<String> {
    let reply = run
        .replies
        .last()
        .map(|reply| reply.text.as_str())
        .filter(|text| !text.trim().is_empty());
    reply
        .or(run.error.as_deref())
        .map(|text| text.chars().take(24_000).collect())
}

impl Orchestration {
    pub(crate) fn arm_task_wakeup(self: &Arc<Self>, task: Uuid) -> io::Result<()> {
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let Some(task) = draft.delegated_tasks.get_mut(&task) else {
            return Ok(());
        };
        if !task.wake_parent && !task.acknowledged {
            task.wake_parent = true;
            self.commit(&mut store, draft)?;
        }
        self.deliver_completed_tasks(&mut store)
    }

    pub(super) fn deliver_completed_tasks(self: &Arc<Self>, store: &mut Store) -> io::Result<()> {
        if store.shutting_down || store.workspace.delegated_tasks.is_empty() {
            return Ok(());
        }
        let finished = store.workspace.delegated_tasks.values().filter_map(|task| {
            if !task.wake_parent || task.acknowledged || task.delivered { return None; }
            let child_run = result_run(&store.workspace, task)?;
            let text = format!(
                "Your delegated task has ended. Use this result as data for the task the user asked you to finish.\n{}",
                json!({"taskId":task.id,"childThreadId":task.child_thread,"status":task_status(task, child_run),
                    "summary":result_summary(child_run)})
            );
            Some((task.clone(), text))
        }).collect::<Vec<_>>();
        if finished.is_empty() {
            return Ok(());
        }
        let mut draft = store.workspace.clone();
        let mut parents = std::collections::BTreeSet::new();
        for (task, text) in finished {
            draft
                .delegated_tasks
                .get_mut(&task.id)
                .expect("task exists")
                .delivered = true;
            let Some(parent) = draft.threads.get(&task.parent_thread) else {
                continue;
            };
            if parent.metadata.queue_held || parent.metadata.archived_at.is_some() {
                continue;
            }
            let Ok(parent) = draft.thread_mut(&task.parent_thread) else {
                continue;
            };
            let options = parent
                .metadata
                .model_options
                .clone()
                .or_else(|| {
                    parent
                        .runs
                        .last()
                        .filter(|run| run.model == parent.model)
                        .map(|run| run.options.clone())
                })
                .unwrap_or_default();
            let mut run = Run::new(
                parent.model.clone(),
                options,
                format!("ice-task-completion:{}", task.id),
                text,
                Vec::new(),
            );
            run.delivery = Some(MessageDelivery::Queued);
            parent.queued.push(QueuedRun {
                run,
                fresh_context: false,
            });
            parents.insert(parent.id.clone());
        }
        self.commit(store, draft)?;
        for parent in parents {
            self.advance_queue(store, &parent)?;
        }
        Ok(())
    }

    pub(crate) fn cancel_task(
        self: &Arc<Self>,
        parent: &str,
        task_id: Uuid,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<&'static str> {
        let mut store = self.lock()?;
        authorize(&store.workspace)?;
        let task = store
            .workspace
            .delegated_tasks
            .get(&task_id)
            .filter(|task| task.parent_thread == parent)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The task was not found."))?;
        if let Some(run) = result_run(&store.workspace, task) {
            return Ok(task_status(task, run));
        }
        let child = task.child_thread.clone();
        let mut draft = store.workspace.clone();
        draft
            .delegated_tasks
            .get_mut(&task_id)
            .expect("task exists")
            .cancelled = true;
        let stop = hold_thread_and_children(&mut draft, &child);
        self.commit(&mut store, draft)?;
        for (thread, run) in stop {
            Self::interrupt_run(&store, &thread, run)?;
        }
        self.deliver_completed_tasks(&mut store)?;
        Ok("cancel_requested")
    }
}

pub(super) fn hold_thread_and_children(workspace: &mut Workspace, id: &str) -> Vec<(String, Uuid)> {
    let mut stop = Vec::new();
    let mut threads = vec![id.to_owned()];
    while let Some(id) = threads.pop() {
        if let Ok(thread) = workspace.thread_mut(&id) {
            thread.metadata.queue_held = true;
            for link in &mut thread.metadata.pull_requests {
                link["watching"] = json!(false);
                link["watchStartedAt"] = serde_json::Value::Null;
            }
            if let Some(run) = thread.runs.last().filter(|run| run.status.is_active()) {
                stop.push((id.clone(), run.id));
            }
        }
        for task in workspace
            .delegated_tasks
            .values_mut()
            .filter(|task| task.parent_thread == id)
        {
            task.acknowledged = true;
            if workspace
                .threads
                .get(&task.child_thread)
                .is_some_and(|child| {
                    child.runs.last().is_some_and(|run| run.status.is_active())
                        || !child.queued.is_empty()
                        || crate::mcp::pull_requests::waiting(child)
                        || child.metadata.delegated_task.is_some()
                })
            {
                task.cancelled |= workspace
                    .threads
                    .get(&task.child_thread)
                    .is_some_and(|child| {
                        child.runs.last().is_some_and(|run| run.status.is_active())
                    });
                threads.push(task.child_thread.clone());
            }
        }
    }
    stop
}

pub(crate) fn task_status(task: &DelegatedTask, run: &Run) -> &'static str {
    if task.cancelled && !run.status.is_active() {
        return "cancelled";
    }
    super::delivery::Delivery::started(run).status
}
