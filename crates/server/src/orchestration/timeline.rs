//! A derived index of durable timeline positions. It contains no prompts,
//! replies, attachments, diffs or tool output. The source of truth is runs.
use super::{ContextUsage, Run, RunStatus, Thread, rollback};
use ice::orchestration::TimelineEntry;
use serde::{Deserialize, Serialize};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub(crate) struct Span {
    pub run: Uuid,
    pub raw: usize,
    pub entries: Range<usize>,
    pub ordinal: usize,
    // Activity and subagent keys already name their owning run.
    pub messages: Vec<String>,
    pub requests: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Timeline {
    pub spans: Vec<Span>,
    pub boundaries: Vec<u64>,
    pub items: usize,
    pub rollback_start: usize,
    pub usage: Option<ContextUsage>,
}

impl Timeline {
    pub fn new(thread: &Thread) -> Self {
        let mut builder = Builder::new(thread);
        for (index, run) in thread.runs.iter().enumerate() {
            builder.push(index, run);
        }
        builder.timeline
    }
}

/// Legacy workspaces have no index. Build it one run at a time only when
/// opening that thread. A live workspace uses the same ordering rules.
pub(super) struct Builder<'a> {
    thread: &'a Thread,
    prefix: DefaultHasher,
    pub timeline: Timeline,
}

impl<'a> Builder<'a> {
    pub fn new(thread: &'a Thread) -> Self {
        let mut prefix = DefaultHasher::new();
        thread.id.hash(&mut prefix);
        Self {
            thread,
            prefix,
            timeline: Timeline::default(),
        }
    }

    pub fn push(&mut self, raw: usize, run: &Run) {
        let timeline = &mut self.timeline;
        if raw < self.thread.metadata.inherited_runs || !rollback::reversible_run(self.thread, run)
        {
            timeline.rollback_start = raw + 1;
        }
        if raw >= self.thread.metadata.inherited_runs
            && let std::ops::ControlFlow::Break(sample) = self.thread.context_sample(run)
        {
            timeline.usage = sample.cloned();
        }
        if run.chat_message_id().is_none() {
            return;
        }
        let start = timeline.boundaries.len();
        run.id.hash(&mut self.prefix);
        let mut messages = Vec::new();
        for entry in run.chat_timeline() {
            match entry {
                TimelineEntry::Prompt => messages.push(run.message_id.clone()),
                TimelineEntry::Reply(reply) => messages.push(reply.id.to_string()),
                TimelineEntry::Steer(message) => messages.push(message.id.clone()),
                TimelineEntry::Activity(activity) => activity.id.hash(&mut self.prefix),
                TimelineEntry::Subagent(task) => task.hash(&mut self.prefix),
            }
            if matches!(
                entry,
                TimelineEntry::Prompt | TimelineEntry::Reply(_) | TimelineEntry::Steer(_)
            ) {
                messages.last().hash(&mut self.prefix);
            }
            timeline.boundaries.push(self.prefix.finish());
        }
        let entries = start..timeline.boundaries.len();
        let mut requests = Vec::new();
        if run.status.is_active() {
            requests.extend(run.approvals.iter().map(|r| r.id.to_string()));
        }
        requests.extend(
            run.questions
                .iter()
                .filter(|q| {
                    run.status.is_active()
                        || run.status == RunStatus::Completed && q.message_response
                })
                .map(|r| r.id.to_string()),
        );
        requests.extend(run.secret_requests.iter().map(|r| r.id.to_string()));
        requests.extend(run.link_requests.iter().map(|r| r.id.clone()));
        requests.hash(&mut self.prefix);
        let ordinal = timeline.items;
        timeline.items += entries.len() + requests.len();
        timeline.spans.push(Span {
            run: run.id,
            raw,
            entries,
            ordinal,
            messages,
            requests,
        });
    }
}
