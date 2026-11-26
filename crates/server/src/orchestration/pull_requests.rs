use std::collections::BTreeSet;

use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use t3coder_core::{
    environment::BackgroundProfile,
    orchestration::{MessageDelivery, QueuedRun},
};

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
                    eprintln!("Could not refresh linked pull requests: {error}");
                }
            }
        });
    }

    async fn refresh_linked_pull_requests(self: &Arc<Self>) -> io::Result<()> {
        let watched = self.read(|workspace| {
            workspace
                .threads
                .values()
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
        let mut draft = store.workspace.clone();
        let mut changed = false;
        let mut wakeups = Vec::new();
        let repo = key.repository.to_string();
        for thread in draft
            .threads
            .values_mut()
            .filter(|thread| thread.metadata.archived_at.is_none())
        {
            let Some(link) = thread
                .metadata
                .pull_requests
                .iter_mut()
                .find(|link| link["repository"] == repo && link["number"] == key.number)
            else {
                continue;
            };
            let previous = link["observed"].clone();
            let before = link.clone();
            pull_requests::update_link(link, pull);
            link["observed"] = current.clone();
            if before == *link {
                continue;
            }
            changed = true;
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
            let watch = link["watching"] == true;
            if ended {
                link["watching"] = json!(false);
            }
            let notify = watch
                && !thread.metadata.queue_held
                && !previous.is_null()
                && (ended || checks_changed || discussion_changed || conflicting);
            if notify {
                let text = format!(
                    "A watched pull request changed. Read the current pull request before acting.\n{}",
                    json!({"url":link["url"],"previous":previous,"current":current})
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
        if changed {
            self.commit(&mut store, draft)?;
            for thread in wakeups {
                self.advance_queue(&mut store, &thread)?;
            }
            self.deliver_completed_tasks(&mut store)?;
        }
        Ok(())
    }
}
