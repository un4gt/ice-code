use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use super::{RunStatus, Thread, TurnOptions, Workspace, require_text, timestamp};

const AUTO_SETTLE_AFTER: Duration = Duration::days(7);

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct ThreadMetadata {
    pub pinned_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_order_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_order_key: Option<String>,
    pub settled_at: Option<String>,
    pub snoozed_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_at: Option<String>,
    pub archived_at: Option<String>,
    pub unread: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_visited_at: Option<String>,
    pub activated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_options: Option<TurnOptions>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub created_by_agent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settle_after_run: Option<uuid::Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub queue_held: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_thread: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegated_task: Option<uuid::Uuid>,
    #[serde(skip_serializing_if = "is_zero")]
    pub inherited_runs: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pull_requests: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_regeneration: Option<TitleRegeneration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_title_regeneration: Option<LastTitleRegeneration>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub title_commands: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff: Option<ThreadHandoffState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ThreadImportSource>,
    /// Native import is distinct from a portable handoff or a forked prefix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_import: Option<NativeImport>,
    /// Only the matching return request can end this external writing interval.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_handoff_id: Option<uuid::Uuid>,
    /// The old runs stay intact until Codex confirms one of the two histories.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_rollback: Option<Box<NativeRollback>>,
    /// Remote viewers receive the read-only status without the recovery record.
    #[serde(skip_serializing)]
    pub remote_rollback_pending: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeRollback {
    pub target: crate::client::RollbackTarget,
    pub native_id: String,
    /// Fingerprints of the ordered native turn IDs, including any imported prefix.
    pub original: String,
    pub retained: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct NativeImport {
    pub driver: crate::provider::ProviderDriver,
    pub omitted: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadHandoffState {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_prompt: Option<String>,
    pub proposed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadImportSource {
    pub environment_id: String,
    pub thread_id: String,
    pub handoff_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TitleRegeneration {
    pub request_id: String,
    pub started_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LastTitleRegeneration {
    pub request_id: String,
    pub completed_at: String,
    #[serde(flatten)]
    pub outcome: TitleOutcome,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum TitleOutcome {
    Renamed,
    Unchanged,
    Failed { message: String },
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadSection {
    Pinned,
    Active,
    Settled,
    Snoozed,
    Archived,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadMutation {
    Pin(bool),
    Settle,
    Activate,
    Snooze(OffsetDateTime),
    Wake,
    Rename(String),
    SetUnread(bool),
    Archive(bool),
    Delete,
}

impl Workspace {
    pub fn mutate_thread(
        &mut self,
        id: &str,
        mutation: ThreadMutation,
        now: OffsetDateTime,
    ) -> io::Result<()> {
        let thread = self.thread_mut(id)?;
        match mutation {
            ThreadMutation::Pin(true) => {
                if thread.metadata.pinned_at.is_none() {
                    thread.metadata.pinned_at = Some(format_date(now)?);
                }
                thread.metadata.settled_at = None;
                thread.metadata.snoozed_until = None;
                thread.metadata.snoozed_at = None;
            }
            ThreadMutation::Pin(false) => {
                thread.metadata.pinned_at = None;
                thread.metadata.pin_order_key = None;
            }
            ThreadMutation::Settle => {
                if thread.metadata.settled_at.is_none() {
                    thread.metadata.settled_at = Some(format_date(now)?);
                }
                thread.metadata.pinned_at = None;
                thread.metadata.pin_order_key = None;
                thread.metadata.snoozed_until = None;
                thread.metadata.snoozed_at = None;
                thread.metadata.activated_at = None;
            }
            ThreadMutation::Activate => {
                thread.metadata.activated_at = Some(format_date(now)?);
                thread.metadata.pinned_at = None;
                thread.metadata.pin_order_key = None;
                thread.metadata.settled_at = None;
                thread.metadata.snoozed_until = None;
                thread.metadata.snoozed_at = None;
                thread.metadata.archived_at = None;
            }
            ThreadMutation::Snooze(until) => {
                if until <= now {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Choose a future time to wake the thread",
                    ));
                }
                if thread.runs.last().is_some_and(|run| {
                    run.status == RunStatus::Starting || !run.approvals.is_empty()
                }) {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Wait for the run to start or resolve its approval before snoozing",
                    ));
                }
                thread.metadata.snoozed_until = Some(format_date(until)?);
                thread.metadata.snoozed_at = Some(format_date(now)?);
                thread.metadata.pinned_at = None;
                thread.metadata.pin_order_key = None;
                thread.metadata.settled_at = None;
            }
            ThreadMutation::Wake => {
                if thread.metadata.snoozed_until.is_some() {
                    thread.wake_at(format_date(now)?);
                }
            }
            ThreadMutation::Rename(title) => {
                require_text(&title, "Thread title")?;
                thread.title_revision = thread
                    .title_revision
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("Thread title revision is exhausted"))?;
                thread.title = title;
                thread.metadata.title_regeneration = None;
                thread.updated_at = format_date(now)?;
            }
            ThreadMutation::SetUnread(unread) => {
                thread.metadata.unread = unread;
                if unread {
                    thread.metadata.last_visited_at = None;
                }
            }
            ThreadMutation::Archive(true) => {
                if thread.metadata.archived_at.is_none() {
                    let archived_at = format_date(now)?;
                    thread.metadata.archived_at = Some(archived_at.clone());
                    for child in self.threads.resident_mut() {
                        if child.is_side_chat_of(id)
                            && child.metadata.archived_at.is_none()
                            && !child.has_active_run()
                        {
                            Arc::make_mut(child).metadata.archived_at = Some(archived_at.clone());
                        }
                    }
                }
            }
            ThreadMutation::Archive(false) => {
                let previous = thread.metadata.archived_at.take();
                if let Some(previous) = previous {
                    for child in self.threads.resident_mut() {
                        if child.is_side_chat_of(id)
                            && child
                                .metadata
                                .archived_at
                                .as_deref()
                                .is_some_and(|stamp| stamp >= previous.as_str())
                        {
                            Arc::make_mut(child).metadata.archived_at = None;
                        }
                    }
                }
            }
            ThreadMutation::Delete => {
                if thread.has_active_run()
                    || self
                        .threads
                        .summaries()
                        .any(|child| child.is_side_chat_of(id) && child.has_active_run())
                {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Stop the active run before deleting the thread",
                    ));
                }
                let removed: Vec<String> = self
                    .threads
                    .summaries()
                    .filter(|thread| thread.id == id || thread.is_side_chat_of(id))
                    .map(|thread| thread.id.clone())
                    .collect();
                self.threads
                    .retain(|key, thread| key != id && !thread.is_side_chat_of(id));
                self.context_transfers
                    .retain(|transfer| !removed.contains(&transfer.target_thread));
            }
        }
        Ok(())
    }
}

impl Thread {
    /// The imported prefix keeps its source even when the next turn starts
    /// a fresh native session or switches to another provider.
    pub fn native_import_source(&self) -> Option<(&str, &str)> {
        self.metadata.native_import.as_ref()?;
        let first = self.runs.first()?;
        Some((
            &first.model.instance_id,
            first.provider_thread_id.as_deref()?,
        ))
    }

    pub fn has_original_binding(&self) -> bool {
        self.native_import_source()
            .is_some_and(|(instance, native)| {
                instance == self.model.instance_id && self.native_id.as_deref() == Some(native)
            })
    }

    pub fn is_subagent(&self) -> bool {
        self.metadata.delegated_task.is_some()
    }

    pub fn section(&self, now: OffsetDateTime, auto_settle: bool) -> ThreadSection {
        if self.metadata.archived_at.is_some() {
            ThreadSection::Archived
        } else if self.metadata.pinned_at.is_some() {
            ThreadSection::Pinned
        } else if self.snooze_deadline().is_some_and(|until| until > now) {
            ThreadSection::Snoozed
        } else if self.metadata.settled_at.is_some()
            || (auto_settle
                && !self.has_active_run()
                && now - self.activity_at(now) >= AUTO_SETTLE_AFTER)
        {
            ThreadSection::Settled
        } else {
            ThreadSection::Active
        }
    }

    /// Latest turn activity or activation, including a snooze whose deadline has passed.
    pub fn activity_at(&self, now: OffsetDateTime) -> OffsetDateTime {
        let run_activity = self.runs.last().and_then(|run| {
            [
                Some(run.requested_at.as_str()),
                run.started_at.as_deref(),
                run.completed_at.as_deref(),
            ]
            .into_iter()
            .filter_map(parse_date)
            .max()
        });
        let activity = run_activity
            .or_else(|| parse_date(Some(&self.updated_at)))
            .or_else(|| parse_date(Some(&self.created_at)));
        [
            activity,
            parse_date(self.metadata.activated_at.as_deref()),
            self.snooze_deadline().filter(|until| *until <= now),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(now)
    }

    /// Record that the provider successfully started the reserved run.
    pub fn start_run(&mut self) -> io::Result<()> {
        let run = self
            .runs
            .last_mut()
            .filter(|run| run.status == RunStatus::Starting)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "No run is starting"))?;
        run.start();
        self.metadata.settled_at = None;
        self.updated_at = timestamp();
        Ok(())
    }

    /// End a current snooze when a new approval or failure needs attention.
    pub fn wake_for_attention(&mut self, now: OffsetDateTime) {
        if self.section(now, false) == ThreadSection::Snoozed
            && let Ok(at) = format_date(now)
        {
            self.wake_at(at);
        }
    }

    fn wake_at(&mut self, at: String) {
        self.metadata.snoozed_until = None;
        self.metadata.snoozed_at = None;
        self.metadata.activated_at = Some(at);
    }

    fn snooze_deadline(&self) -> Option<OffsetDateTime> {
        parse_date(self.metadata.snoozed_until.as_deref())
    }

    fn has_active_run(&self) -> bool {
        self.runs.last().is_some_and(|run| run.status.is_active())
    }
}

fn format_date(date: OffsetDateTime) -> io::Result<String> {
    date.to_offset(UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn parse_date(value: Option<&str>) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value?, &Rfc3339).ok()
}
