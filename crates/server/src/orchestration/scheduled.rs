use chrono::{DateTime, Datelike, Local, LocalResult, NaiveTime, TimeZone, Utc};
use ice::orchestration::{
    MessageDelivery, QueuedRun, Schedule, ScheduledRunStatus, ScheduledTask, ScheduledTaskSettings,
};

use super::*;

fn parse_iso(value: &str) -> io::Result<DateTime<Utc>> {
    let input = if value
        .as_bytes()
        .get(16)
        .is_some_and(|ch| matches!(ch, b'Z' | b'+' | b'-'))
    {
        format!("{}:00{}", &value[..16], &value[16..])
    } else {
        value.to_owned()
    };
    DateTime::parse_from_rfc3339(&input)
        .map(|at| at.with_timezone(&Utc))
        .map_err(io::Error::other)
}

pub(crate) fn next_scheduled_run(
    schedule: &Schedule,
    now: DateTime<Utc>,
    fired: bool,
) -> io::Result<Option<String>> {
    let next = match schedule {
        Schedule::Interval { every_ms } => {
            if *every_ms <= 0 {
                return Err(invalid("everyMs must be positive."));
            }
            let duration = chrono::TimeDelta::try_milliseconds(*every_ms)
                .ok_or_else(|| invalid("everyMs is too large."))?;
            Some(
                now.checked_add_signed(duration)
                    .ok_or_else(|| invalid("The next run is outside the supported date range."))?,
            )
        }
        Schedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            let hour = NaiveTime::parse_from_str(time_of_day, "%H:%M")
                .map_err(|_| invalid("timeOfDay must be HH:MM."))?;
            if weekdays
                .as_ref()
                .is_some_and(|days| days.is_empty() || days.iter().any(|day| *day > 6))
            {
                return Err(invalid("weekdays must contain days 0 to 6."));
            }
            let first = now.with_timezone(&Local).date_naive();
            (0..=8)
                .filter_map(|offset| {
                    let date = first.checked_add_days(chrono::Days::new(offset))?;
                    if weekdays.as_ref().is_some_and(|days| {
                        !days.contains(&(date.weekday().num_days_from_sunday() as u8))
                    }) {
                        return None;
                    }
                    let local = Local.from_local_datetime(&date.and_time(hour));
                    let options = match local {
                        LocalResult::None => [None, None],
                        LocalResult::Single(value) => [Some(value), None],
                        LocalResult::Ambiguous(first, last) => [Some(first), Some(last)],
                    };
                    options
                        .into_iter()
                        .flatten()
                        .map(|dt| dt.with_timezone(&Utc))
                        .find(|dt| *dt > now)
                })
                .next()
        }
        Schedule::Once { run_at } => {
            let date = parse_iso(run_at)
                .map_err(|_| invalid("runAt must be an ISO time with an offset."))?;
            (!fired).then_some(date)
        }
        Schedule::Webhook { .. } => None,
    };
    Ok(next.map(|date| date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)))
}

pub(crate) fn update_schedule_deadline(
    task: &mut ScheduledTask,
    previous: Option<&ScheduledTask>,
    now: DateTime<Utc>,
) -> io::Result<()> {
    if !task.enabled {
        task.next_run_at = None;
    } else if !previous.is_some_and(|previous| {
        previous.schedule == task.schedule && previous.enabled == task.enabled
    }) {
        let next = next_scheduled_run(&task.schedule, now, false)?;
        if matches!(task.schedule, Schedule::Once { .. })
            && next
                .as_deref()
                .and_then(|at| at.parse::<DateTime<Utc>>().ok())
                .is_some_and(|at| at <= now)
        {
            return Err(invalid("An enabled one-time task needs a future runAt."));
        }
        task.next_run_at = next;
    }
    Ok(())
}

impl Orchestration {
    pub(crate) fn save_scheduled_task(
        &self,
        id: Option<Uuid>,
        settings: ScheduledTaskSettings,
    ) -> io::Result<()> {
        self.edit(|workspace| {
            let title = settings.title.trim();
            let prompt = settings.prompt.trim();
            if title.is_empty() || title.encode_utf16().count() > 512 {
                return Err(invalid("Enter a task name of up to 512 characters."));
            }
            if prompt.is_empty() || prompt.encode_utf16().count() > 120_000 {
                return Err(invalid("Enter a prompt of up to 120,000 characters."));
            }
            if !workspace.projects.contains_key(&settings.project_id) {
                return Err(invalid("The project was not found."));
            }
            let previous = id
                .map(|id| {
                    workspace
                        .scheduled_tasks
                        .get(&id)
                        .ok_or_else(|| invalid("The scheduled task was not found."))
                })
                .transpose()?;
            if previous.is_some_and(|task| task.project_id != settings.project_id) {
                return Err(invalid("The task belongs to a different project."));
            }
            if let Some(id) = &settings.thread_id {
                let thread = workspace
                    .threads
                    .get(id)
                    .filter(|thread| {
                        thread.project_id == settings.project_id
                            && thread.metadata.archived_at.is_none()
                            && !thread.is_side_chat()
                    })
                    .ok_or_else(|| invalid("Choose an active thread in this project."))?;
                if !settings.fresh_session
                    && thread.native_id.is_some()
                    && thread.model.instance_id != settings.model.instance_id
                {
                    return Err(invalid("Choose the bound thread's provider."));
                }
            }
            if matches!(settings.schedule, Schedule::Interval { every_ms } if every_ms < 60_000) {
                return Err(invalid("The minimum interval is one minute."));
            }
            if matches!(settings.schedule, Schedule::Webhook { .. })
                && previous.is_none_or(|task| task.schedule != settings.schedule)
            {
                return Err(invalid("Creating a webhook requires a webhook endpoint."));
            }
            if let Some(previous) = previous
                && matches!(previous.schedule, Schedule::Webhook { .. })
                && previous.schedule != settings.schedule
            {
                return Err(invalid("The trigger for a webhook task is fixed."));
            }
            let now = Utc::now();
            next_scheduled_run(&settings.schedule, now, false)?;
            self.validate_model(&settings.model, Some(&settings.project_id))?;
            self.validate_options(&settings.model, &settings.options)?;

            let mut task = ScheduledTask {
                id: id.unwrap_or_else(Uuid::new_v4),
                title: title.to_owned(),
                prompt: prompt.to_owned(),
                project_id: settings.project_id,
                thread_id: settings.thread_id,
                fresh_session: settings.fresh_session,
                enabled: settings.enabled,
                schedule: settings.schedule,
                webhook_signing_key: previous.and_then(|task| task.webhook_signing_key),
                last_save_request: previous.and_then(|task| task.last_save_request),
                next_run_at: previous.and_then(|task| task.next_run_at.clone()),
                model: settings.model,
                options: settings.options,
                last_run_id: previous.and_then(|task| task.last_run_id),
                last_thread: previous.and_then(|task| task.last_thread.clone()),
                last_run_status: previous
                    .map_or(ScheduledRunStatus::Never, |task| task.last_run_status),
                last_run_error: previous.and_then(|task| task.last_run_error.clone()),
                run_count: previous.map_or(0, |task| task.run_count),
            };
            update_schedule_deadline(&mut task, previous, now)?;
            workspace.scheduled_tasks.insert(task.id, task);
            Ok(())
        })?;
        Ok(())
    }

    pub(crate) fn delete_scheduled_task(&self, id: Uuid) -> io::Result<()> {
        self.edit(|workspace| {
            workspace.scheduled_tasks.remove(&id);
            Ok(())
        })?;
        Ok(())
    }

    pub(crate) fn enable_scheduled_task(&self, id: Uuid, enabled: bool) -> io::Result<()> {
        self.edit(|workspace| {
            let previous = workspace
                .scheduled_tasks
                .get(&id)
                .ok_or_else(|| invalid("The scheduled task was not found."))?;
            let mut task = previous.clone();
            task.enabled = enabled;
            update_schedule_deadline(&mut task, Some(previous), Utc::now())?;
            workspace.scheduled_tasks.insert(id, task);
            Ok(())
        })?;
        Ok(())
    }

    pub(super) fn start_scheduler(self: &Arc<Self>) {
        let service = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let mut ticks = tokio::time::interval(Duration::from_secs(1));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticks.tick().await;
                let Some(service) = service.upgrade() else {
                    break;
                };
                if service.lock().is_ok_and(|store| store.shutting_down) {
                    break;
                }
                if let Err(error) = service.schedule_due() {
                    tracing::warn!(kind = ?error.kind(), "could not run a scheduled task");
                }
            }
        });
    }

    fn schedule_due(self: &Arc<Self>) -> io::Result<()> {
        let mut store = self.lock()?;
        let now = Utc::now();
        let tasks: Vec<_> = {
            let catalogs = self.catalog.borrow();
            store
                .workspace
                .scheduled_tasks
                .values()
                .filter(|task| {
                    task.enabled
                        && catalogs
                            .get(&task.model.instance_id)
                            .is_some_and(|catalog| {
                                catalog.available && catalog.enabled_for(Some(&task.project_id))
                            })
                        && task.last_run_status != ScheduledRunStatus::Running
                        && task
                            .next_run_at
                            .as_deref()
                            .and_then(|at| parse_iso(at).ok())
                            .is_some_and(|at| at <= now)
                })
                .map(|task| task.id)
                .collect()
        };
        self.compact_idle_threads(&mut store, now.timestamp())?;
        for task in tasks {
            self.start_scheduled(&mut store, task, true)?;
        }
        Ok(())
    }

    pub(crate) fn run_scheduled(
        self: &Arc<Self>,
        id: Uuid,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<ScheduledTask> {
        let mut store = self.lock()?;
        authorize(&store.workspace)?;
        self.start_scheduled(&mut store, id, false)
    }

    fn start_scheduled(
        self: &Arc<Self>,
        store: &mut Store,
        id: Uuid,
        due: bool,
    ) -> io::Result<ScheduledTask> {
        let mut draft = store.workspace.clone();
        let mut task = draft
            .scheduled_tasks
            .get(&id)
            .cloned()
            .ok_or_else(|| invalid("The scheduled task was not found."))?;
        if store.shutting_down || task.last_run_status == ScheduledRunStatus::Running {
            return Ok(task);
        }
        if due {
            task.next_run_at = next_scheduled_run(&task.schedule, Utc::now(), true)?;
        }
        let attempt = (|| -> io::Result<Option<Job>> {
            self.validate_model(&task.model, Some(&task.project_id))?;
            self.validate_options(&task.model, &task.options)?;
            let thread_id = if let Some(thread) = &task.thread_id {
                thread.clone()
            } else {
                Uuid::new_v4().to_string()
            };
            if !draft.threads.contains_key(&thread_id) {
                if task.thread_id.is_some() {
                    return Err(invalid("The scheduled thread was deleted."));
                }
                draft.open_thread(
                    thread_id.clone(),
                    task.project_id.clone(),
                    task.title.clone(),
                    task.model.clone(),
                )?;
                let thread = draft.thread_mut(&thread_id)?;
                thread.metadata.created_by_agent = true;
                thread.metadata.model_options = Some(task.options.clone());
            }
            let thread = draft.thread_mut(&thread_id)?;
            if thread.metadata.archived_at.is_some() {
                return Err(invalid("The scheduled thread is archived."));
            }
            let mut run = Run::new(
                task.model.clone(),
                task.options.clone(),
                Uuid::new_v4().to_string(),
                task.prompt.clone(),
                Vec::new(),
            );
            run.scheduled_task = Some(task.id);
            task.last_run_id = Some(run.id);
            task.last_thread = Some(thread_id.clone());
            if task.fresh_session {
                task.thread_id = Some(thread_id.clone());
            }
            thread.ensure_native_writable()?;
            ice_delivery::check_compaction(thread, &run.prompt, !run.attachments.is_empty(), None)?;
            if thread.metadata.queue_held
                || thread.runs.last().is_some_and(|run| run.status.is_active())
            {
                run.delivery = Some(MessageDelivery::Queued);
                ice_delivery::enqueue(thread, QueuedRun::new(run, task.fresh_session));
                return Ok(None);
            }
            self.prepare_provider_switch(&mut draft, &thread_id, &run.model, task.fresh_session)?;
            run.fresh_context = task.fresh_session;
            let thread = draft.thread_mut(&thread_id)?;
            thread.select_model(run.model.clone())?;
            thread.runs.push(run);
            let thread = &draft.threads[&thread_id];
            Ok(Some(Job::new(
                &draft,
                thread,
                thread.runs.last().expect("scheduled run"),
            )))
        })();
        task.run_count += 1;
        let job = match attempt {
            Ok(job) => {
                task.last_run_status = ScheduledRunStatus::Running;
                task.last_run_error = None;
                job
            }
            Err(error) => {
                draft = store.workspace.clone();
                task.last_thread = None;
                task.last_run_id = None;
                task.last_run_status = ScheduledRunStatus::Failed;
                task.last_run_error = Some(error.to_string());
                None
            }
        };
        draft.scheduled_tasks.insert(id, task.clone());
        self.commit(store, draft)?;
        if let Some(job) = job {
            self.spawn_job(store, job);
        }
        Ok(task)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_task_edit_keeps_its_deadline_and_previous_run() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let service = Orchestration::open(directory.path())?;
        let model = ModelSelection {
            instance_id: CODEX_INSTANCE.to_owned(),
            model: "test-model".to_owned(),
        };
        let mut catalog = registry::catalog(
            CODEX_INSTANCE,
            &ProviderInstanceConfig::builtin(ProviderDriver::Codex),
        );
        catalog.available = true;
        service
            .catalog
            .send_replace([(CODEX_INSTANCE.to_owned(), catalog)].into());
        let root = directory.path().to_owned();
        service.edit(|workspace| {
            workspace.add_project("project".to_owned(), root, "Project".to_owned(), None)
        })?;
        let mut settings = ScheduledTaskSettings {
            title: "Review project".to_owned(),
            prompt: "Summarize the changes.".to_owned(),
            project_id: "project".to_owned(),
            thread_id: None,
            fresh_session: false,
            enabled: true,
            schedule: Schedule::Interval {
                every_ms: 3_600_000,
            },
            model,
            options: TurnOptions::default(),
        };
        service.save_scheduled_task(None, settings.clone())?;
        let (task, _) = service.edit(|workspace| {
            let task = workspace
                .scheduled_tasks
                .values_mut()
                .next()
                .ok_or_else(|| invalid("Expected scheduled task"))?;
            task.run_count = 1;
            task.last_run_id = Some(Uuid::new_v4());
            task.last_run_status = ScheduledRunStatus::Succeeded;
            Ok(task.clone())
        })?;
        assert!(task.next_run_at.is_some());
        settings.title = "Updated review".to_owned();
        service.save_scheduled_task(Some(task.id), settings)?;
        let updated = service
            .read(|workspace| workspace.scheduled_tasks.get(&task.id).cloned())?
            .ok_or_else(|| invalid("Expected updated scheduled task"))?;
        assert_eq!(updated.title, "Updated review");
        assert_eq!(updated.next_run_at, task.next_run_at);
        assert_eq!(updated.last_run_id, task.last_run_id);
        assert_eq!(updated.last_run_status, ScheduledRunStatus::Succeeded);
        assert_eq!(updated.run_count, 1);
        service.delete_scheduled_task(task.id)?;
        assert!(service.read(|workspace| workspace.scheduled_tasks.is_empty())?);
        service.shutdown().await;
        Ok(())
    }
}
