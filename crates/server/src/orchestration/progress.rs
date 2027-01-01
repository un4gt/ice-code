//! Watch a single provider job without cancelling its in-flight read or resending input.
use super::{Job, Orchestration, ProviderEvent, TurnStatus};
use ice::orchestration::{
    ActivityKind, ActivityStatus, ProviderWait, Run, RunStatus, SecretStatus, SteerReceipt,
    WaitStage,
};
use std::{future::Future, io, time::Duration};
use tokio::time::{Instant, sleep_until};

const QUIET: Duration = Duration::from_secs(120);
const TOOL_QUIET: Duration = Duration::from_secs(300);

pub(super) struct Progress {
    last: Instant,
    event: &'static str,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            last: Instant::now(),
            event: "starting",
        }
    }
}

impl Progress {
    pub(super) fn mark(&mut self, event: &'static str) {
        self.last = Instant::now();
        self.event = event;
    }

    /// Called only for events accepted by the owning turn. Metadata refreshes,
    /// repeated usage snapshots and follow-up submissions are not progress.
    pub(super) fn signal(event: &ProviderEvent, run: &Run) -> Option<&'static str> {
        match event {
            ProviderEvent::InputIncluded { .. } => Some("input_included"),
            ProviderEvent::TextDelta { delta, .. } if !delta.is_empty() => Some("text"),
            ProviderEvent::TextCompleted { item_id, text, .. }
                if !text.is_empty()
                    && !run
                        .replies
                        .iter()
                        .rev()
                        .any(|reply| &reply.native_item_id == item_id && &reply.text == text) =>
            {
                Some("reply_completed")
            }
            ProviderEvent::Activity { .. } => Some("activity"),
            ProviderEvent::ActivityDelta { delta, .. } if !delta.is_empty() => Some("tool_output"),
            ProviderEvent::Diff { .. } => Some("diff"),
            ProviderEvent::ApprovalRequested { .. } => Some("approval"),
            ProviderEvent::ApprovalResolved(_) => Some("approval_resolved"),
            ProviderEvent::Questions { .. } | ProviderEvent::AsyncQuestions { .. } => {
                Some("question")
            }
            ProviderEvent::Subagents { .. } => Some("subagent"),
            _ => None,
        }
    }

    pub(super) fn advance(&mut self, run: &mut Run, event: &'static str) -> bool {
        let cleared = run.provider_wait.take().is_some();
        if cleared {
            tracing::info!(
                event,
                idle_ms = self.last.elapsed().as_millis(),
                "provider progress resumed"
            );
        }
        self.mark(event);
        cleared
    }

    pub(super) fn pending(run: &Run) -> usize {
        run.steering
            .iter()
            .filter(|input| input.receipt == Some(SteerReceipt::Submitted))
            .count()
    }
}

impl Orchestration {
    pub(super) async fn with_progress(
        &self,
        job: &Job,
        work: impl Future<Output = io::Result<TurnStatus>>,
    ) -> io::Result<TurnStatus> {
        tokio::pin!(work);
        let mut deadline = Instant::now() + QUIET;
        loop {
            tokio::select! {
                biased;
                result = &mut work => return result,
                _ = sleep_until(deadline) => {
                    // A tool can finish immediately after this check. Do not
                    // carry its longer deadline into the response stage.
                    let next = Instant::now() + QUIET;
                    deadline = self.check_progress(job).map_or(next, |at| at.min(next));
                }
            }
        }
    }

    // This clock is independent of thread.updated_at. UI edits and queued messages
    // must not hide a silent provider. Publish only the first warning per interval.
    pub(super) fn check_progress(&self, job: &Job) -> Option<Instant> {
        let mut store = self.lock().ok()?;
        let active = store.active.get(&job.id)?;
        let run = store.workspace.threads.get(&job.thread_id)?.runs.last()?;
        if run.id != job.id
            || !run.status.is_active()
            || *active.stop.borrow()
            || run.provider_wait.is_some()
            || !run.approvals.is_empty()
            || run.questions.iter().any(|q| !q.message_response)
            || run
                .secret_requests
                .iter()
                .any(|s| s.status == SecretStatus::Pending)
        {
            return None;
        }
        let tool = run.activities.iter().rev().find(|a| {
            a.status == ActivityStatus::Running
                && !matches!(
                    a.kind,
                    ActivityKind::Reasoning | ActivityKind::Plan | ActivityKind::ProviderRetry(_)
                )
        });
        let (stage, limit) = if run.status == RunStatus::Starting {
            (WaitStage::Starting, QUIET)
        } else if tool.is_some() {
            (WaitStage::Tool, TOOL_QUIET)
        } else {
            (WaitStage::Response, QUIET)
        };
        let deadline = active.progress.last + limit;
        if Instant::now() < deadline {
            return Some(deadline);
        }
        let idle_seconds = active.progress.last.elapsed().as_secs();
        tracing::warn!(
            run_id = %job.id, ?stage, idle_seconds, last_event = active.progress.event,
            last_activity = ?run.activities.last().map(|a| (a.kind, a.status)),
            tool_kind = ?tool.map(|a| a.kind), unconfirmed = Progress::pending(run),
            "provider progress quiet"
        );
        let thread = store.workspace.thread_mut(&job.thread_id).ok()?;
        thread.runs.last_mut()?.provider_wait = Some(ProviderWait {
            stage,
            idle_seconds,
        });
        store.workspace.sequence += 1;
        self.changes.send_replace(store.workspace.sequence);
        None
    }
}
