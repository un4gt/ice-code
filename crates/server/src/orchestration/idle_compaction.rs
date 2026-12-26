use super::*;
use ice::{
    orchestration::{ActivityStatus, SecretStatus, SubagentStatus},
    provider::claude::IdleCompaction,
};

fn due(thread: &Thread, now: i64) -> bool {
    let Some(run) = thread.runs.last() else {
        return false;
    };
    run.claude_cache_expires_at
        .is_some_and(|end| (end - 120..end).contains(&now))
        && run.status == RunStatus::Completed
        && !run.stop_requested
        && !run.prompt.trim().eq_ignore_ascii_case("/compact")
        && thread.native_id.is_some()
        && thread.native_id == run.provider_thread_id
        && thread.model == run.model
        && thread.metadata.archived_at.is_none()
        && thread.metadata.settled_at.is_none()
        && !thread
            .metadata
            .snoozed_until
            .as_deref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .is_some_and(|t| t.timestamp() > now)
        && thread.queued.is_empty()
        && !thread.metadata.queue_held
        && run.approvals.is_empty()
        && run.questions.is_empty()
        && !run
            .secret_requests
            .iter()
            .any(|r| r.status == SecretStatus::Pending)
        && !run
            .activities
            .iter()
            .any(|a| a.status == ActivityStatus::Running)
        && !thread
            .subagents
            .iter()
            .any(|a| matches!(a.status, SubagentStatus::Pending | SubagentStatus::Running))
}

impl Orchestration {
    pub(super) fn compact_idle_threads(
        self: &Arc<Self>,
        store: &mut Store,
        now: i64,
    ) -> io::Result<()> {
        if store.shutting_down {
            return Ok(());
        }
        let ids: Vec<String> = {
            let catalogs = self.catalog.borrow();
            let mode = store.workspace.environment_preferences.idle_compaction;
            if !catalogs.values().any(|c| {
                c.driver == ProviderDriver::Claude
                    && c.instance_settings.as_ref().is_some_and(|s| {
                        s.claude.idle_compaction.resolve(mode) == IdleCompaction::BeforeCacheExpires
                    })
            }) {
                return Ok(());
            }
            // Eligibility uses only metadata and the last run kept in the summary.
            store
                .workspace
                .threads
                .summaries()
                .filter(|t| {
                    due(t, now)
                        && catalogs.get(&t.model.instance_id).is_some_and(|c| {
                            c.available
                                && c.enabled_for(Some(&t.project_id))
                                && c.driver == ProviderDriver::Claude
                                && c.instance_settings.as_ref().is_some_and(|s| {
                                    s.claude.idle_compaction.resolve(mode)
                                        == IdleCompaction::BeforeCacheExpires
                                })
                        })
                        && !store.workspace.context_transfers.iter().any(|x| {
                            x.target_thread == t.id
                                && matches!(x.status.as_str(), "pending" | "resolved_portable")
                        })
                })
                .map(|t| t.id.clone())
                .collect()
        };
        // The caller holds the same store lock used by message dispatch until the
        // run is persisted and registered, so a new user turn cannot slip between.
        for id in ids {
            let mut draft = store.workspace.clone();
            let thread = draft.thread_mut(&id)?;
            let previous = thread
                .runs
                .last()
                .ok_or_else(|| io::Error::other("Missing completed run"))?;
            let run = Run::new(
                thread.model.clone(),
                previous.options.clone(),
                format!("idle-compact:{}", previous.id),
                "/compact".into(),
                Vec::new(),
            );
            let job = Job::new(&draft, &draft.threads[&id], &run);
            draft.thread_mut(&id)?.runs.push(run);
            self.commit(store, draft)?;
            self.spawn_job(store, job);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_window_only_applies_to_latest_idle_session() -> io::Result<()> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), Default::default(), "P".into(), None)?;
        let model = ModelSelection {
            instance_id: "claude".into(),
            model: "opus".into(),
        };
        workspace.open_thread("t".into(), "p".into(), "T".into(), model.clone())?;
        let thread = workspace.thread_mut("t")?;
        thread.native_id = Some("session".into());
        let mut run = Run::new(
            model.clone(),
            Default::default(),
            "m".into(),
            "Hello".into(),
            Vec::new(),
        );
        run.finish(RunStatus::Completed, None);
        run.provider_thread_id = thread.native_id.clone();
        run.claude_cache_expires_at = Some(1000);
        thread.runs.push(run);
        assert!(!due(thread, 879) && due(thread, 880) && !due(thread, 1000));
        thread.metadata.queue_held = true;
        assert!(!due(thread, 900));
        thread.metadata.queue_held = false;
        thread.runs.push(Run::new(
            model,
            Default::default(),
            "next".into(),
            "Next".into(),
            Vec::new(),
        ));
        assert!(!due(thread, 900));
        thread.runs.pop();
        thread.runs[0].prompt = "/compact".into();
        assert!(!due(thread, 900));
        Ok(())
    }
}
