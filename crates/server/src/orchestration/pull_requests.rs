use std::collections::BTreeSet;

use futures_util::{StreamExt, stream};
use ice::{
    environment::BackgroundProfile,
    orchestration::{MessageDelivery, QueuedRun},
};
use serde_json::{Value, json};

use super::*;
use crate::{local::pull_request::Repository, mcp::pull_requests};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Watched {
    repository: Repository,
    number: u64,
}

impl Orchestration {
    pub(super) fn start_pull_request_watches(self: &Arc<Self>) {
        let service = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let mut delay = Duration::from_secs(60);
            loop {
                tokio::time::sleep(delay).await;
                let Some(service) = service.upgrade() else {
                    break;
                };
                if service.lock().is_ok_and(|store| store.shutting_down) {
                    break;
                }
                let profile = service.read(|workspace| {
                    workspace
                        .environment_preferences
                        .background_activity
                        .profile
                });
                delay = Duration::from_secs(match profile {
                    Ok(BackgroundProfile::Performance) => 30,
                    Ok(BackgroundProfile::BatterySaver) => 180,
                    _ => 60,
                });
                if let Err(error) = service.refresh_linked_pull_requests().await {
                    tracing::warn!(kind = ?error.kind(), "could not refresh linked pull requests");
                }
            }
        });
    }

    async fn refresh_linked_pull_requests(self: &Arc<Self>) -> io::Result<()> {
        let watched = self.read(|workspace| {
            // Scanning links must not hydrate every conversation on each poll.
            workspace
                .threads
                .summaries()
                .filter(|thread| thread.metadata.archived_at.is_none())
                .flat_map(|thread| &thread.metadata.pull_requests)
                .filter_map(|link| {
                    if matches!(link["state"].as_str(), Some("closed" | "merged")) {
                        return None;
                    }
                    Some(Watched {
                        repository: Repository::parse(link["repository"].as_str()?)?,
                        number: link["number"].as_u64()?,
                    })
                })
                .collect::<BTreeSet<_>>()
        })?;
        let mut updates = stream::iter(watched.into_iter().map(|key| async move {
            let snapshot = pull_requests::observe(&key.repository, key.number).await;
            (key, snapshot)
        }))
        .buffer_unordered(4);
        while let Some((key, snapshot)) = updates.next().await {
            if let Some((pull, observed)) = snapshot {
                self.apply_pull_request_update(&key, &pull, &observed)?;
            }
        }
        Ok(())
    }

    fn apply_pull_request_update(
        self: &Arc<Self>,
        key: &Watched,
        pull: &Value,
        current: &Value,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        if store.shutting_down {
            return Ok(());
        }
        let repo = key.repository.to_string();
        let mut updates = Vec::new();
        for thread in store
            .workspace
            .threads
            .summaries()
            .filter(|thread| thread.metadata.archived_at.is_none())
        {
            let Some((index, link)) = thread
                .metadata
                .pull_requests
                .iter()
                .enumerate()
                .find(|(_, link)| link["repository"] == repo && link["number"] == key.number)
            else {
                continue;
            };
            let previous = link["observed"].clone();
            let mut updated = link.clone();
            pull_requests::update_link(&mut updated, pull);
            updated["observed"] = current.clone();
            if updated == *link {
                continue;
            }
            updates.push((thread.id.clone(), index, previous, updated));
        }
        if updates.is_empty() {
            return Ok(());
        }
        let mut draft = store.workspace.clone();
        let mut wakeups = Vec::new();
        for (thread_id, index, previous, mut updated) in updates {
            let Ok(thread) = draft.thread_mut(&thread_id) else {
                continue;
            };
            let ended = matches!(current["state"].as_str(), Some("merged" | "closed"));
            let checks_changed = previous["checks"] != current["checks"]
                && matches!(current["checks"].as_str(), Some("passing" | "failing"));
            let discussion_changed =
                ["comments", "reviewComments", "reviews"]
                    .into_iter()
                    .any(|field| {
                        current[field].as_u64().unwrap_or_default()
                            > previous[field].as_u64().unwrap_or_default()
                    });
            let conflicting = previous["mergeable"] != false && current["mergeable"] == false;
            let watch = updated["watching"] == true;
            if ended {
                updated["watching"] = json!(false);
            }
            let url = updated["url"].clone();
            thread.metadata.pull_requests[index] = updated;
            let notify = watch
                && !thread.metadata.queue_held
                && !previous.is_null()
                && (ended || checks_changed || discussion_changed || conflicting);
            if notify {
                let text = format!(
                    "A watched pull request changed. Read the current pull request before acting.\n{}",
                    json!({"url":url,"previous":previous,"current":current})
                );
                let options = thread
                    .metadata
                    .model_options
                    .clone()
                    .or_else(|| thread.runs.last().map(|run| run.options.clone()))
                    .unwrap_or_default();
                let mut run = Run::new(
                    thread.model.clone(),
                    options,
                    Uuid::new_v4().to_string(),
                    text,
                    Vec::new(),
                );
                run.delivery = Some(MessageDelivery::Queued);
                thread.queued.push(QueuedRun {
                    run,
                    fresh_context: false,
                });
                wakeups.push(thread.id.clone());
            } else if current["state"] == "merged"
                && !thread.runs.last().is_some_and(|run| run.status.is_active())
                && thread
                    .metadata
                    .pull_requests
                    .iter()
                    .all(|link| matches!(link["state"].as_str(), Some("merged" | "closed")))
            {
                thread.metadata.settled_at = Some(timestamp());
                thread.metadata.pinned_at = None;
                thread.metadata.snoozed_until = None;
            }
        }
        self.commit(&mut store, draft)?;
        for thread in wakeups {
            self.advance_queue(&mut store, &thread)?;
        }
        self.deliver_completed_tasks(&store);
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test]
async fn polling_and_unrelated_pull_updates_leave_history_cold() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let service = Orchestration::open(home.path())?;
    service.edit(|workspace| {
        workspace.add_project("p".into(), home.path().into(), "Project".into(), None)?;
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        };
        workspace.open_thread("t".into(), "p".into(), "Thread".into(), model)?;
        let thread = workspace.thread_mut("t")?;
        for prompt in ["first", "last"] {
            thread.begin(prompt.into(), prompt.into(), None)?;
            let run = thread
                .runs
                .last_mut()
                .ok_or_else(|| io::Error::other("missing run"))?;
            run.finish(RunStatus::Completed, None);
        }
        Ok(())
    })?;
    let key = Watched {
        repository: Repository::parse("owner/repo")
            .ok_or_else(|| io::Error::other("invalid repository"))?,
        number: 1,
    };
    service.refresh_linked_pull_requests().await?;
    service.apply_pull_request_update(&key, &Value::Null, &Value::Null)?;
    service.read(|workspace| {
        assert_eq!(workspace.threads.cached_history_stats(), (0, 0));
        assert_eq!(
            workspace
                .threads
                .summary("t")
                .map(|thread| thread.runs.len()),
            Some(1)
        );
        assert_eq!(workspace.threads["t"].runs.len(), 2);
    })?;
    Ok(())
}
