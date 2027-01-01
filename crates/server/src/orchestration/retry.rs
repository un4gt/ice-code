use super::ProviderEvent;
use ice::orchestration::{
    Activity, ActivityKind, ActivityStatus, ProviderRetry, RetryReason, Run, RunStatus,
};
use uuid::Uuid;

/// Only the observing turn can own a live retry. Run::record_activity updates
/// entries in place or appends, so the index is stable for the turn.
#[derive(Default)]
pub(super) struct Retries {
    active: Option<usize>,
}

impl Retries {
    pub(super) fn record(
        &mut self,
        run: &mut Run,
        attempt: Option<u32>,
        max_attempts: Option<u32>,
        reason: RetryReason,
    ) -> bool {
        let previous = self.active.and_then(|index| run.activities.get(index));
        let last = previous.and_then(|item| match item.kind {
            ActivityKind::ProviderRetry(retry) => Some(retry),
            _ => None,
        });
        let attempt = attempt
            .filter(|n| *n > 0)
            .unwrap_or_else(|| last.map_or(1, |retry| retry.attempt.saturating_add(1)));
        let retry = ProviderRetry {
            attempt,
            max_attempts: max_attempts.filter(|max| *max >= attempt),
            reason,
        };
        if last == Some(retry) {
            return false;
        }
        let id = match previous {
            Some(item) => item.id.clone(),
            None => {
                self.active = Some(run.activities.len());
                format!("provider-retry:{}", Uuid::new_v4())
            }
        };
        tracing::warn!(
            attempt,
            max_attempts = retry.max_attempts,
            ?reason,
            "provider retrying"
        );
        run.record_activity(Activity {
            id,
            kind: ActivityKind::ProviderRetry(retry),
            status: ActivityStatus::Running,
            title: format!("Provider retry ({retry})"),
            detail: Some(reason.description()),
            read_paths: Vec::new(),
        });
        true
    }

    /// Local command output and completion of an existing tool can arrive
    /// while the model connection is still down.
    pub(super) fn recover(&mut self, run: &mut Run, event: &ProviderEvent) -> bool {
        if self.active.is_none() {
            return false;
        }
        let resumed = match event {
            ProviderEvent::TextDelta { .. } | ProviderEvent::TextCompleted { .. } => true,
            ProviderEvent::Activity { item, .. } => {
                item.status == ActivityStatus::Running
                    && item.kind != ActivityKind::Compaction
                    && !run.activities.iter().any(|old| old.id == item.id)
            }
            ProviderEvent::ActivityDelta { item_id, delta, .. } => {
                !delta.trim().is_empty()
                    && run.activities.iter().rev().any(|a| {
                        a.id == *item_id
                            && matches!(a.kind, ActivityKind::Reasoning | ActivityKind::Plan)
                    })
            }
            _ => false,
        };
        resumed && self.complete(run)
    }

    pub(super) fn complete(&mut self, run: &mut Run) -> bool {
        let Some(index) = self.active.take() else {
            return false;
        };
        let item = &mut run.activities[index];
        item.status = ActivityStatus::Completed;
        tracing::info!(retry = ?item.kind, "provider retry recovered");
        true
    }
}

// Run::finish_with_background_tools settles remaining activities, including
// interruption and process errors that have no native turn/completed event.
pub(super) fn log_settlement(run: &Run, status: RunStatus) {
    if let Some(item) = run.activities.iter().rev().find(|item| {
        item.status == ActivityStatus::Running
            && matches!(item.kind, ActivityKind::ProviderRetry(_))
    }) {
        tracing::info!(retry = ?item.kind, ?status, "provider retry settled with turn");
    }
}
