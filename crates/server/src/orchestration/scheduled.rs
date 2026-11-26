use chrono::{DateTime, Datelike, Local, LocalResult, NaiveTime, TimeZone, Utc};
use t3coder_core::orchestration::{
    MessageDelivery, QueuedRun, Schedule, ScheduledRunStatus, ScheduledTask,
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

impl Orchestration {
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
                if !service.catalog.borrow().available {
                    continue;
                }
                if let Err(error) = service.schedule_due() {
                    eprintln!("Could not run a scheduled task: {error}");
                }
            }
        });
    }

    fn schedule_due(self: &Arc<Self>) -> io::Result<()> {
        let mut store = self.lock()?;
        let now = Utc::now();
        let tasks: Vec<_> = store
            .workspace
            .scheduled_tasks
            .values()
            .filter(|task| {
                task.enabled
                    && task.last_run_status != ScheduledRunStatus::Running
                    && task
                        .next_run_at
                        .as_deref()
                        .and_then(|at| parse_iso(at).ok())
                        .is_some_and(|at| at <= now)
            })
            .map(|task| task.id)
            .collect();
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
            self.validate_model(&task.model)?;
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
            thread.metadata.queue_held = false;
            if thread.runs.last().is_some_and(|run| run.status.is_active()) {
                run.delivery = Some(MessageDelivery::Queued);
                thread.queued.push(QueuedRun {
                    run,
                    fresh_context: task.fresh_session,
                });
                return Ok(None);
            }
            if task.fresh_session {
                thread.native_id = None;
            }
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
