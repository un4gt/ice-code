use std::io;

use ice::orchestration::{
    MessageDelivery, QueueHold, QueuedRun, Run, Thread, Workspace, compact_command,
};
use uuid::Uuid;

use crate::{Route, invalid};

/// Keep the thread flag for older databases/clients and for a Stop that must
/// also suppress background wakeups when no follow-up has arrived yet.
pub fn hold(thread: &mut Thread, reason: QueueHold) {
    thread.metadata.queue_held = true;
    for queued in &mut thread.queued {
        queued.hold = Some(reason);
        queued.run.steer_when_ready_run_id = None;
    }
}

pub fn hold_pending(thread: &mut Thread, reason: QueueHold) {
    if !thread.queued.is_empty() && !thread.metadata.queue_held {
        hold(thread, reason);
    }
}

pub fn release(thread: &mut Thread) {
    thread.metadata.queue_held = false;
    for queued in &mut thread.queued {
        queued.hold = None;
    }
}

/// Recover only threads with pending work. Leave unrelated cold histories on disk.
pub fn recover(workspace: &mut Workspace) -> io::Result<bool> {
    let pending: Vec<_> = workspace
        .threads
        .summaries()
        .filter(|thread| {
            thread.queued.iter().any(|item| {
                !thread.metadata.queue_held
                    || item.hold.is_none()
                    || item.run.steer_when_ready_run_id.is_some()
            })
        })
        .map(|thread| thread.id.clone())
        .collect();
    for id in &pending {
        let thread = workspace.thread_mut(id)?;
        let reason = if thread.metadata.queue_held {
            thread
                .queued
                .iter()
                .find_map(|item| item.hold)
                .unwrap_or(QueueHold::UserStopped)
        } else {
            QueueHold::ServerRestarted
        };
        hold(thread, reason);
    }
    Ok(!pending.is_empty())
}

/// Record the follow-up before the server signals a restart. A late Queue
/// request still belongs to the interrupted turn even if its worker has exited.
pub fn queue_follow_up(thread: &mut Thread, mut item: QueuedRun, route: Route) -> io::Result<&Run> {
    match route {
        Route::Restart(id) => {
            item.run.restart_of = Some(id);
            item.run.delivery = Some(MessageDelivery::Restarted);
            release(thread);
            thread.queued.insert(0, item);
            return Ok(&thread.queued[0].run);
        }
        Route::AfterCompaction(id) => item.run.steer_when_ready_run_id = Some(id),
        Route::Queue => {
            if !thread.metadata.queue_held
                && thread.runs.last().is_some_and(|run| run.stop_requested)
            {
                hold(thread, QueueHold::UserStopped);
            }
        }
        Route::Start | Route::Steer(_) => {
            return Err(invalid("This message does not require queuing."));
        }
    }
    item.run.delivery = Some(MessageDelivery::Queued);
    enqueue(thread, item);
    Ok(&thread.queued.last().expect("just queued").run)
}

pub fn enqueue(thread: &mut Thread, mut queued: QueuedRun) {
    let stopping = thread
        .runs
        .last()
        .is_some_and(|run| run.status.is_active() && run.stop_requested);
    if stopping || thread.metadata.queue_held {
        let reason = thread
            .queued
            .first()
            .and_then(|first| first.hold)
            .unwrap_or(QueueHold::UserStopped);
        thread.metadata.queue_held = true;
        queued.hold = Some(reason);
        queued.run.steer_when_ready_run_id = None;
    }
    thread.queued.push(queued);
}

/// Editing, reordering, cancelling or acknowledging a steer never resumes other work.
pub fn remove(thread: &mut Thread, position: usize) -> QueuedRun {
    let queued = thread.queued.remove(position);
    if thread.queued.is_empty() {
        thread.metadata.queue_held = false;
    }
    queued
}

/// A queued compact command counts only its siblings, never itself.
pub fn check_compaction(
    thread: &Thread,
    text: &str,
    has_attachments: bool,
    own_id: Option<Uuid>,
) -> io::Result<()> {
    if !has_attachments
        && compact_command(text)
        && thread.queued.iter().any(|item| Some(item.run.id) != own_id)
    {
        return Err(invalid(
            "Wait for queued messages to finish before compacting.",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Automatic,
    Resume { expected_first: Uuid },
    SendNow(Uuid),
}

fn idle(thread: &Thread) -> bool {
    thread.metadata.archived_at.is_none()
        && thread.metadata.native_handoff_id.is_none()
        && !thread.rollback_pending()
        && !thread.runs.last().is_some_and(|run| run.status.is_active())
}

pub fn can_resume(thread: &Thread) -> bool {
    idle(thread) && thread.metadata.queue_held && !thread.queued.is_empty()
}

/// Resolve an action against a single snapshot. Only automatic polling may be a no-op.
fn select(thread: &Thread, action: Start) -> io::Result<Option<usize>> {
    if action == Start::Automatic
        && (!idle(thread) || thread.metadata.queue_held || thread.queued.is_empty())
    {
        return Ok(None);
    }
    if !idle(thread) {
        return Err(invalid("The thread cannot start a queued message now."));
    }
    let position = match action {
        Start::Automatic => 0,
        Start::Resume { expected_first } => {
            if !thread.metadata.queue_held
                || thread
                    .queued
                    .first()
                    .is_none_or(|item| item.run.id != expected_first)
            {
                return Err(invalid(
                    "The paused queue changed. Review it before resuming.",
                ));
            }
            0
        }
        Start::SendNow(id) => thread
            .queued
            .iter()
            .position(|item| item.run.id == id && !item.run.is_system_delivery())
            .ok_or_else(|| invalid("The queued message was not found."))?,
    };
    let queued = &thread.queued[position];
    if action == Start::Automatic && queued.hold.is_some() {
        return Ok(None);
    }
    check_compaction(
        thread,
        &queued.run.prompt,
        !queued.run.attachments.is_empty(),
        Some(queued.run.id),
    )?;
    Ok(Some(position))
}

/// Resolve and validate against the same snapshot before changing any queue state.
pub fn take_next(
    thread: &mut Thread,
    action: Start,
    validate: impl FnOnce(&str, &Run) -> Result<(), (QueueHold, io::Error)>,
) -> Result<Option<QueuedRun>, (QueueHold, io::Error)> {
    let Some(position) =
        select(thread, action).map_err(|error| (QueueHold::InvalidRequest, error))?
    else {
        return Ok(None);
    };
    validate(&thread.project_id, &thread.queued[position].run)?;
    let mut queued = remove(thread, position);
    if action != Start::Automatic {
        release(thread);
    }
    queued.run.steer_when_ready_run_id = None;
    queued.hold = None;
    Ok(Some(queued))
}
