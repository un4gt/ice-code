use ice::orchestration::{MessageDelivery, QueueHold, QueuedRun};
pub(crate) use ice_delivery::DeliveryMode;
use ice_delivery::{Route, Start};

use super::*;

pub(crate) struct Delivery {
    pub(crate) run_id: Uuid,
    pub(crate) status: &'static str,
    pub(crate) delivery: MessageDelivery,
}

pub(crate) enum QueueChange {
    Edit {
        text: String,
        attachments: Option<Vec<Attachment>>,
    },
    Cancel,
    Reorder {
        before: Option<Uuid>,
    },
}

impl Delivery {
    pub(super) fn started(run: &Run) -> Self {
        let status = match run.status {
            RunStatus::Starting => "starting",
            RunStatus::Running
                if !run.approvals.is_empty()
                    || run.questions.iter().any(|q| !q.message_response) =>
            {
                "waiting"
            }
            RunStatus::Running => "running",
            RunStatus::Completed => "completed",
            RunStatus::Failed => "failed",
            RunStatus::Interrupted => "interrupted",
        };
        Self {
            run_id: run.id,
            status,
            delivery: run.delivery.unwrap_or(MessageDelivery::Started),
        }
    }

    fn queued(run: &Run) -> Self {
        Self {
            status: "queued",
            ..Self::started(run)
        }
    }
}

impl Prompt {
    pub(super) fn check_compaction_queue(&self, thread: &Thread) -> io::Result<()> {
        ice_delivery::check_compaction(thread, &self.text, !self.attachments.is_empty(), None)
    }
}

impl Orchestration {
    pub(crate) async fn deliver(
        self: &Arc<Self>,
        thread_id: &str,
        prompt: Prompt,
        mode: DeliveryMode,
        fresh_context: bool,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<Delivery> {
        let (run, steering) = {
            let mut store = self.lock()?;
            authorize(&store.workspace)?;
            let mut draft = store.workspace.clone();
            let thread = draft.thread_mut(thread_id)?;
            if thread.metadata.archived_at.is_some() {
                return Err(invalid(
                    "Unarchive the target thread before sending a message.",
                ));
            }
            if let Some(delivery) = replay(thread, &prompt)? {
                return Ok(delivery);
            }
            thread.ensure_native_writable()?;
            if prompt.text.trim().is_empty() && prompt.attachments.is_empty() {
                return Err(invalid("Enter a message or add an attachment."));
            }
            let model = prompt.model.as_ref().unwrap_or(&thread.model);
            self.validate_model(model, Some(&thread.project_id))?;
            self.validate_options(model, &prompt.options)?;
            prompt.check_compaction_queue(thread)?;
            let instance = thread
                .runs
                .last()
                .filter(|run| run.status.is_active())
                .map_or(&thread.model.instance_id, |run| &run.model.instance_id);
            let driver = self
                .catalog
                .borrow()
                .get(instance)
                .map(|catalog| catalog.driver);
            let preference = store
                .workspace
                .environment_preferences
                .provider_model_preferences
                .as_ref()
                .and_then(|preferences| preferences.get(instance))
                .map(|preferences| preferences.follow_up)
                .unwrap_or_default();
            let route = ice_delivery::route(
                thread,
                ice_delivery::Request {
                    mode,
                    driver,
                    preference,
                    model,
                    options: &prompt.options,
                    requires_own_turn: fresh_context
                        || prompt.output_schema.is_some()
                        || (prompt.attachments.is_empty()
                            && ice::orchestration::compact_command(&prompt.text)),
                },
            )?;
            if let Route::Steer(id) = route {
                let message = SteeredMessage {
                    id: prompt.id,
                    receipt: None,
                    text: prompt.text,
                    attachments: prompt.attachments,
                    created_at: timestamp(),
                };
                (id, Self::request_steer(&store, id, message, None)?)
            } else if route != Route::Start {
                let mut run = Run::new(
                    model.clone(),
                    prompt.options,
                    prompt.id,
                    prompt.text,
                    prompt.attachments,
                );
                run.output_schema = prompt.output_schema;
                let queued = ice_delivery::queue_follow_up(
                    thread,
                    QueuedRun::new(run, fresh_context),
                    route,
                )?;
                let delivery = Delivery::queued(queued);
                let restart = queued.restart_of;
                self.commit(&mut store, draft)?;
                if let Some(active_id) = restart {
                    Self::interrupt_run(&store, thread_id, active_id)?;
                }
                return Ok(delivery);
            } else {
                let (thread, _) =
                    self.apply_prompt(&mut store, draft, thread_id, Some(prompt), fresh_context)?;
                let started = thread
                    .runs
                    .last()
                    .ok_or_else(|| io::Error::other("Run did not start for delivered prompt"))?;
                return Ok(Delivery::started(started));
            }
        };
        steering
            .await
            .map_err(|_| invalid("The active turn ended before it could be steered."))??;
        Ok(Delivery {
            run_id: run,
            status: "running",
            delivery: MessageDelivery::Steered,
        })
    }

    pub(crate) fn change_queued(
        &self,
        thread_id: &str,
        queued_id: Uuid,
        change: QueueChange,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<u64> {
        let mut store = self.lock()?;
        authorize(&store.workspace)?;
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        if thread
            .runs
            .last()
            .and_then(|run| store.active.get(&run.id))
            .is_some_and(|active| active.sending_queued == Some(queued_id))
        {
            return Err(invalid("The queued message is already being sent."));
        }
        let not_found =
            || io::Error::new(io::ErrorKind::NotFound, "The queued message was not found.");
        let index = thread
            .queued
            .iter()
            .position(|item| item.run.id == queued_id && !item.run.is_system_delivery())
            .ok_or_else(not_found)?;
        match change {
            QueueChange::Edit { text, attachments } => {
                let has_attachments = !attachments
                    .as_ref()
                    .unwrap_or(&thread.queued[index].run.attachments)
                    .is_empty();
                ice_delivery::check_compaction(thread, &text, has_attachments, Some(queued_id))?;
                let run = &mut thread.queued[index].run;
                if let Some(attachments) = attachments {
                    run.attachments = attachments;
                }
                if text.encode_utf16().count() > 100_000
                    || (run.attachments.is_empty()
                        && (text.trim().is_empty() || text.trim().eq_ignore_ascii_case("/logout")))
                {
                    return Err(invalid("Enter a valid queued message."));
                }
                if let Some(schema) = &run.output_schema {
                    validate_output_request(schema, &text, !run.attachments.is_empty())?;
                }
                run.prompt = text;
                if run.is_compact_command() {
                    run.steer_when_ready_run_id = None;
                }
            }
            QueueChange::Cancel => {
                let queued = ice_delivery::remove(thread, index);
                thread
                    .cancelled_queue
                    .insert(queued_id, queued.run.message_id);
            }
            QueueChange::Reorder { before } => {
                if before != Some(queued_id) {
                    let queued = thread.queued.remove(index);
                    let destination = match before {
                        Some(id) => thread
                            .queued
                            .iter()
                            .position(|item| item.run.id == id)
                            .ok_or_else(not_found)?,
                        None => thread.queued.len(),
                    };
                    thread.queued.insert(destination, queued);
                }
            }
        }
        self.commit(&mut store, draft)
    }

    pub(crate) async fn promote_to_steer(
        &self,
        thread_id: &str,
        run_id: Uuid,
        target_id: Uuid,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<u64> {
        let response = {
            let store = self.lock()?;
            authorize(&store.workspace)?;
            let thread = store
                .workspace
                .threads
                .get(thread_id)
                .ok_or_else(|| invalid("The thread was not found."))?;
            let message = self.queued_steer(thread, run_id, target_id)?;
            Self::request_steer(&store, target_id, message, Some(run_id))?
        };
        response
            .await
            .map_err(|_| invalid("The active turn ended before it could be steered."))?
    }

    pub(super) fn queued_steer(
        &self,
        thread: &Thread,
        run_id: Uuid,
        target_id: Uuid,
    ) -> io::Result<SteeredMessage> {
        let queued = thread
            .queued
            .iter()
            .find(|queued| queued.run.id == run_id)
            .ok_or_else(|| invalid("The queued message was not found."))?;
        let active = thread
            .runs
            .last()
            .filter(|run| run.id == target_id)
            .ok_or_else(|| invalid("The target run is no longer active."))?;
        if thread.metadata.archived_at.is_some()
            || !self
                .catalog
                .borrow()
                .get(&active.model.instance_id)
                .is_some_and(|catalog| queued.can_steer(active, catalog.driver))
        {
            return Err(invalid("The target run is no longer steerable."));
        }
        self.validate_model(&queued.run.model, Some(&thread.project_id))?;
        self.validate_options(&queued.run.model, &queued.run.options)?;
        Ok(SteeredMessage {
            id: queued.run.message_id.clone(),
            receipt: None,
            text: queued.run.prompt.clone(),
            attachments: queued.run.attachments.clone(),
            created_at: timestamp(),
        })
    }

    fn request_steer(
        store: &Store,
        run: Uuid,
        message: SteeredMessage,
        queued_run: Option<Uuid>,
    ) -> io::Result<oneshot::Receiver<io::Result<u64>>> {
        let active = store
            .active
            .get(&run)
            .filter(|active| !*active.stop.borrow())
            .ok_or_else(|| invalid("The active turn is stopping."))?;
        let (response, result) = oneshot::channel();
        active
            .control
            .send(RunControl::Steer {
                message,
                queued_run,
                response,
            })
            .map_err(|_| invalid("The active turn already ended."))?;
        Ok(result)
    }

    pub(super) async fn steer(
        &self,
        provider: &mut dyn Provider,
        turn: &crate::provider::Turn,
        job: &Job,
        mut message: SteeredMessage,
        queued_run: Option<Uuid>,
    ) -> io::Result<u64> {
        let files = file_inputs(&self.attachment_root(), &message.attachments)?;
        {
            let mut store = self.lock()?;
            let thread = &store.workspace.threads[&job.thread_id];
            let run = thread
                .runs
                .last()
                .filter(|run| run.id == job.id && run.status.is_active())
                .ok_or_else(|| invalid("The active turn already ended."))?;
            if let Some(previous) = run
                .steering
                .iter()
                .find(|previous| previous.id == message.id)
            {
                if previous.text != message.text || previous.attachments != message.attachments {
                    return Err(invalid("The message ID is already in use."));
                }
                return Ok(store.workspace.sequence);
            }
            if let Some(id) = queued_run
                && !thread.queued.iter().any(|queued| {
                    queued.run.id == id
                        && queued.run.prompt == message.text
                        && queued.run.message_id == message.id
                        && queued.run.attachments == message.attachments
                })
            {
                return Err(invalid("The queued message changed before steering."));
            }
            let active = store
                .active
                .get_mut(&job.id)
                .filter(|active| !*active.stop.borrow())
                .ok_or_else(|| invalid("The active turn is stopping."))?;
            active.sending_queued = queued_run;
        }
        let text = thread_references::for_provider(&message.text, self.environment());
        let started = Instant::now();
        tracing::debug!(
            from_queue = queued_run.is_some(),
            "submitting provider follow-up"
        );
        let sent = provider.steer_turn(turn, &message.id, &text, &files).await;
        let mut store = self.lock()?;
        if let Some(active) = store.active.get_mut(&job.id) {
            active.sending_queued = None;
        }
        if let Err(error) = sent {
            tracing::warn!(kind = ?error.kind(), elapsed_ms = started.elapsed().as_millis(),
                from_queue = queued_run.is_some(), "provider follow-up submission failed");
            return Err(error);
        }
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(&job.thread_id)?;
        if let Some(id) = queued_run
            && let Some(position) = thread.queued.iter().position(|queued| queued.run.id == id)
        {
            ice_delivery::remove(thread, position);
        }
        let run = thread
            .runs
            .last_mut()
            .filter(|run| run.id == job.id)
            .ok_or_else(|| invalid("The target run already ended."))?;
        message.receipt = Some(SteerReceipt::Submitted);
        let ordinal = run.steering.len() + 1;
        run.record_steering(message);
        let sequence = self.commit(&mut store, draft)?;
        tracing::info!(
            ordinal,
            from_queue = queued_run.is_some(),
            elapsed_ms = started.elapsed().as_millis(),
            "provider follow-up submitted"
        );
        Ok(sequence)
    }

    pub(super) fn advance_queue(
        self: &Arc<Self>,
        store: &mut Store,
        thread_id: &str,
    ) -> io::Result<()> {
        if store.shutting_down
            || store
                .workspace
                .threads
                .summary(thread_id)
                .is_none_or(|thread| thread.metadata.queue_held || thread.queued.is_empty())
        {
            return Ok(());
        }
        self.start_queued_at(store, thread_id, Start::Automatic)
    }

    pub(crate) fn start_queued(self: &Arc<Self>, thread_id: &str, run_id: Uuid) -> io::Result<u64> {
        let mut store = self.lock()?;
        self.start_queued_at(&mut store, thread_id, Start::SendNow(run_id))?;
        Ok(store.workspace.sequence)
    }

    pub(crate) fn resume_queue(
        self: &Arc<Self>,
        thread_id: &str,
        expected_first: Uuid,
    ) -> io::Result<u64> {
        let mut store = self.lock()?;
        self.start_queued_at(&mut store, thread_id, Start::Resume { expected_first })?;
        Ok(store.workspace.sequence)
    }

    fn start_queued_at(
        self: &Arc<Self>,
        store: &mut Store,
        thread_id: &str,
        action: Start,
    ) -> io::Result<()> {
        if store.shutting_down {
            return Err(invalid("The server is shutting down."));
        }
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        let next = ice_delivery::take_next(thread, action, |project_id, run| {
            self.validate_model(&run.model, Some(project_id))
                .map_err(|error| (QueueHold::ProviderUnavailable, error))?;
            self.validate_options(&run.model, &run.options)
                .map_err(|error| (QueueHold::InvalidRequest, error))
        });
        let prepared = next.and_then(|queued| {
            queued
                .map(|item| self.prepare_queued_job(&mut draft, thread_id, item))
                .transpose()
                .map_err(|error| (QueueHold::InvalidRequest, error))
        });
        let job = match prepared {
            Ok(Some(job)) => job,
            Ok(None) => return Ok(()),
            Err((reason, error)) => {
                if action != Start::Automatic {
                    return Err(error);
                }
                // Discard partial provider switches and restore the original queue order.
                let mut paused = store.workspace.clone();
                ice_delivery::hold(paused.thread_mut(thread_id)?, reason);
                self.commit(store, paused)?;
                tracing::warn!(thread_id, ?reason, kind = ?error.kind(), "paused queued delivery");
                return Ok(());
            }
        };
        self.commit(store, draft)?;
        self.spawn_job(store, job);
        Ok(())
    }

    fn prepare_queued_job(
        &self,
        draft: &mut Workspace,
        thread_id: &str,
        mut queued: QueuedRun,
    ) -> io::Result<Job> {
        self.prepare_provider_switch(draft, thread_id, &queued.run.model, queued.fresh_context)?;
        queued.run.fresh_context = queued.fresh_context;
        let thread = draft.thread_mut(thread_id)?;
        thread.select_model(queued.run.model.clone())?;
        thread.runs.push(queued.run);
        let thread = &draft.threads[thread_id];
        let run = thread
            .runs
            .last()
            .ok_or_else(|| io::Error::other("Queued run did not start"))?;
        Ok(Job::new(draft, thread, run))
    }

    pub(crate) fn interrupt_delivery(
        &self,
        thread_id: &str,
        requested: Option<Uuid>,
        stop: bool,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<(Option<Uuid>, &'static str)> {
        let mut store = self.lock()?;
        authorize(&store.workspace)?;
        let thread = &store.workspace.threads[thread_id];
        let run =
            if let Some(id) = requested.filter(|_| !stop) {
                Some(thread.runs.iter().find(|run| run.id == id).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "The run was not found.")
                })?)
            } else {
                thread.runs.last().filter(|run| run.status.is_active())
            };
        let mut response = (None, "no_active_run");
        if let Some(run) = run {
            response = (
                Some(run.id),
                if run.status.is_active() {
                    "interrupt_requested"
                } else {
                    Delivery::started(run).status
                },
            );
        }
        if stop {
            let mut draft = store.workspace.clone();
            let stopped = super::delegation::hold_thread_and_children(&mut draft, thread_id);
            self.commit(&mut store, draft)?;
            for (thread, run) in stopped {
                Self::interrupt_run(&store, &thread, run)?;
            }
        } else if let (Some(id), "interrupt_requested") = response {
            Self::interrupt_run(&store, thread_id, id)?;
        }
        Ok(response)
    }

    pub(crate) async fn answer_questions(
        self: &Arc<Self>,
        thread_id: &str,
        request: Uuid,
        answers: serde_json::Map<String, serde_json::Value>,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<u64> {
        use serde_json::{Value, json};
        let message_reply = {
            let mut store = self.lock()?;
            authorize(&store.workspace)?;
            let thread = store.workspace.thread_mut(thread_id)?;
            let (run_id, run_status, run_options, pending) = thread
                .runs
                .iter()
                .rev()
                .find_map(|run| {
                    run.questions
                        .iter()
                        .find(|question| question.id == request)
                        .map(|question| (run.id, run.status, run.options.clone(), question.clone()))
                })
                .ok_or_else(|| invalid("The request is not a pending user question."))?;
            if pending.message_response {
                if !run_status.is_active() && run_status != RunStatus::Completed {
                    return Err(invalid("The request is no longer pending."));
                }
                let text = format_message_answers(&pending.questions, &answers)?;
                Some((text, run_options))
            } else {
                if !run_status.is_active() {
                    return Err(invalid("The request is no longer pending."));
                }
                let answers = pending
                    .questions
                    .iter()
                    .filter_map(|question| {
                        let id = question["id"].as_str()?;
                        let value = answers.get(id)?;
                        let values = extract_answer_strings(value);
                        Some((id.to_owned(), json!({"answers":values})))
                    })
                    .collect::<serde_json::Map<_, _>>();
                let active = store
                    .active
                    .get(&run_id)
                    .filter(|active| !*active.stop.borrow())
                    .ok_or_else(|| invalid("The request is no longer pending."))?;
                active
                    .control
                    .send(RunControl::Answer {
                        id: request,
                        answers: Value::Object(answers),
                    })
                    .map_err(|_| invalid("The request is no longer pending."))?;
                let thread = store.workspace.thread_mut(thread_id)?;
                if let Some(run) = thread.runs.iter_mut().rev().find(|run| run.id == run_id) {
                    run.questions.retain(|item| item.id != request);
                }
                if let Some(active) = store.active.get_mut(&run_id) {
                    active.progress.mark("question_answered");
                }
                store.workspace.sequence += 1;
                self.changes.send_replace(store.workspace.sequence);
                return Ok(store.workspace.sequence);
            }
        };
        let (text, options) = message_reply.ok_or_else(|| invalid("Missing message answer."))?;
        let prompt = Prompt {
            id: format!("async-answer:{request}"),
            text,
            attachments: Vec::new(),
            model: None,
            options,
            output_schema: None,
        };
        self.deliver(
            thread_id,
            prompt,
            DeliveryMode::ClientIntent(Some(ice::provider::FollowUp::Steer)),
            false,
            |_| Ok(()),
        )
        .await?;
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        if let Ok(thread) = draft.thread_mut(thread_id) {
            for run in &mut thread.runs {
                run.questions.retain(|item| item.id != request);
            }
        }
        let sequence = self.commit(&mut store, draft)?;
        // Message-based questions have no native request in the turn worker.
        self.deliver_completed_tasks(&store);
        Ok(sequence)
    }

    pub(crate) fn dismiss_question(
        &self,
        thread_id: &str,
        request: Uuid,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<u64> {
        let mut store = self.lock()?;
        authorize(&store.workspace)?;
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        let removed = thread.runs.iter_mut().rev().any(|run| {
            if let Some(index) = run
                .questions
                .iter()
                .position(|question| question.id == request && question.message_response)
            {
                run.questions.remove(index);
                true
            } else {
                false
            }
        });
        if !removed {
            return Err(invalid("The request cannot be dismissed."));
        }
        let sequence = self.commit(&mut store, draft)?;
        self.deliver_completed_tasks(&store);
        Ok(sequence)
    }
}

fn extract_answer_strings(value: &serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    let to_string = |item: &Value| {
        item.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| item.to_string())
    };
    match value {
        Value::Object(map) if map.get("answers").is_some() => map
            .get("answers")
            .map(extract_answer_strings)
            .unwrap_or_default(),
        Value::Array(values) => values.iter().map(to_string).collect(),
        Value::Null => Vec::new(),
        other => vec![to_string(other)],
    }
}

fn format_message_answers(
    questions: &[serde_json::Value],
    answers: &serde_json::Map<String, serde_json::Value>,
) -> io::Result<String> {
    let mut replies = Vec::new();
    for question in questions {
        let Some(id) = question["id"].as_str() else {
            continue;
        };
        let values: Vec<String> = answers
            .get(id)
            .map(extract_answer_strings)
            .unwrap_or_default()
            .into_iter()
            .map(|item| item.trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect();
        if values.is_empty() {
            if question["optional"] == true {
                continue;
            }
            return Err(invalid("Answer each question before sending."));
        }
        let prompt = question["question"].as_str().unwrap_or(id);
        replies.push(format!("{prompt}\n{}", values.join(", ")));
    }
    if replies.is_empty() {
        return Err(invalid("Enter an answer before sending."));
    }
    Ok(replies.join("\n\n"))
}

fn replay(thread: &Thread, prompt: &Prompt) -> io::Result<Option<Delivery>> {
    for (run, queued) in thread
        .runs
        .iter()
        .map(|run| (run, false))
        .chain(thread.queued.iter().map(|queued| (&queued.run, true)))
    {
        if run.message_id == prompt.id {
            if run.prompt != prompt.text
                || run.attachments != prompt.attachments
                || run.output_schema != prompt.output_schema
            {
                return Err(invalid("The message ID is already in use."));
            }
            return Ok(Some(if queued {
                Delivery::queued(run)
            } else {
                Delivery::started(run)
            }));
        }
        if let Some(message) = run.steering.iter().find(|message| message.id == prompt.id) {
            if message.text != prompt.text || message.attachments != prompt.attachments {
                return Err(invalid("The message ID is already in use."));
            }
            return Ok(Some(Delivery {
                delivery: MessageDelivery::Steered,
                ..Delivery::started(run)
            }));
        }
    }
    Ok(thread
        .cancelled_queue
        .iter()
        .find(|(_, id)| **id == prompt.id)
        .map(|(id, _)| Delivery {
            run_id: *id,
            status: "cancelled",
            delivery: MessageDelivery::Queued,
        }))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::provider::DispatchMode;

    struct ActiveThread {
        id: Uuid,
        stopped: watch::Receiver<bool>,
        requests: mpsc::UnboundedReceiver<RunControl>,
    }

    fn start_active(service: &Orchestration, dir: &Path) -> io::Result<ActiveThread> {
        service.catalog.send_modify(|providers| {
            providers.get_mut("codex").expect("Codex catalog").available = true;
        });
        let (id, _) = service.edit(|ws| {
            ws.add_project("p".into(), dir.into(), "Project".into(), None)?;
            ws.open_thread(
                "t".into(),
                "p".into(),
                "Thread".into(),
                ModelSelection {
                    instance_id: "codex".into(),
                    model: "test".into(),
                },
            )?;
            let thread = ws.thread_mut("t")?;
            let id = thread
                .begin_with_options("first".into(), "First".into(), None, Default::default())?
                .expect("new run");
            thread.start_run()?;
            thread.runs[0].provider_turn_id = Some("native".into());
            Ok(id)
        })?;
        let (stop, stopped) = watch::channel(false);
        let (control, requests) = mpsc::unbounded_channel();
        service.lock()?.active.insert(
            id,
            ActiveRun {
                progress: Progress::default(),
                stop,
                control,
                sending_queued: None,
            },
        );
        Ok(ActiveThread {
            id,
            stopped,
            requests,
        })
    }

    fn prompt(text: &str) -> Prompt {
        Prompt {
            id: text.into(),
            text: text.into(),
            model: None,
            attachments: vec![],
            options: Default::default(),
            output_schema: None,
        }
    }

    #[tokio::test]
    async fn late_stop_and_automatic_follow_up_leave_the_current_approval_pending() -> io::Result<()>
    {
        use ice::orchestration::{ApprovalKind, ApprovalPrompt, PendingApproval};
        use ice::provider::{FollowUp, ModelPreferencesPatch};

        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread {
            id,
            stopped,
            requests,
        } = start_active(&service, dir.path())?;
        let pending = PendingApproval {
            id: Uuid::new_v4(),
            created_at: timestamp(),
            prompt: ApprovalPrompt {
                kind: ApprovalKind::Command,
                detail: Some("git status".into()),
                directory: None,
                reason: None,
                can_approve: true,
            },
        };
        let (previous, _) = service.edit(|ws| {
            ModelPreferencesPatch {
                set_provider_follow_up: [("codex".into(), FollowUp::Restart)].into(),
                ..Default::default()
            }
            .apply(&mut ws.environment_preferences);
            let thread = ws.thread_mut("t")?;
            let mut earlier = Run::new(
                thread.model.clone(),
                Default::default(),
                "previous".into(),
                "Previous".into(),
                vec![],
            );
            earlier.finish(RunStatus::Completed, None);
            let previous = earlier.id;
            thread.runs[0].approvals.push(pending.clone());
            thread.runs.insert(0, earlier);
            Ok(previous)
        })?;
        service.interrupt("t", previous)?;
        let follow_up = service
            .deliver(
                "t",
                prompt("follow up"),
                DeliveryMode::ClientIntent(None),
                false,
                |_| Ok(()),
            )
            .await?;
        assert_eq!(follow_up.delivery, MessageDelivery::Queued);
        assert!(!*stopped.borrow());
        assert!(requests.is_empty());
        service.read(|ws| {
            let thread = &ws.threads["t"];
            assert_eq!(thread.runs[1].approvals, [pending]);
            assert_eq!(thread.queued[0].run.id, follow_up.run_id);
        })?;
        service.interrupt("t", id)?;
        assert!(*stopped.borrow());
        service.lock()?.active.remove(&id);
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn manual_stop_keeps_ordinary_follow_ups_queued_after_settlement() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread { id, stopped, .. } = start_active(&service, dir.path())?;
        let enqueue =
            |text: &str| service.deliver("t", prompt(text), DeliveryMode::Queue, false, |_| Ok(()));
        let first = enqueue("one").await?;
        service.interrupt("t", Uuid::new_v4())?;
        assert!(!*stopped.borrow());
        assert!(!service.read(|ws| ws.threads["t"].metadata.queue_held)?);

        let sequence = service.interrupt("t", id)?;
        assert!(*stopped.borrow());
        assert_eq!(service.interrupt("t", id)?, sequence);
        assert!(service.read(|ws| ws.threads["t"].metadata.queue_held)?);
        assert!(
            service
                .promote_to_steer("t", first.run_id, id, |_| Ok(()))
                .await
                .is_err()
        );
        // A follow-up already in flight can arrive while the provider stops.
        let second = enqueue("two").await?;
        service.lock()?.active.remove(&id);
        service.edit(|ws| {
            let thread = ws.thread_mut("t")?;
            assert!(thread.runs[0].stop_requested);
            thread.runs[0].finish(RunStatus::Interrupted, None);
            Ok(())
        })?;
        service.resume_provider_queues();
        service.read(|ws| {
            let thread = &ws.threads["t"];
            assert_eq!(thread.runs.len(), 1);
            assert_eq!(thread.queued.len(), 2);
            assert_eq!(thread.queued[0].run.id, first.run_id);
            assert_eq!(thread.queued[1].run.id, second.run_id);
        })?;
        service.change_queued("t", second.run_id, QueueChange::Cancel, |_| Ok(()))?;
        assert!(service.read(|ws| ws.threads["t"].metadata.queue_held)?);
        service.change_queued("t", first.run_id, QueueChange::Cancel, |_| Ok(()))?;
        assert!(!service.read(|ws| ws.threads["t"].metadata.queue_held)?);
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn first_queue_request_arriving_during_stop_is_held() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread { id, .. } = start_active(&service, dir.path())?;
        service.interrupt("t", id)?;
        assert!(!service.read(|ws| ws.threads["t"].metadata.queue_held)?);
        let first = service
            .deliver("t", prompt("late"), DeliveryMode::Queue, false, |_| Ok(()))
            .await?;
        assert!(service.read(|ws| ws.threads["t"].metadata.queue_held)?);
        service.lock()?.active.remove(&id);
        service.change_queued("t", first.run_id, QueueChange::Cancel, |_| Ok(()))?;
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].finish(RunStatus::Interrupted, None);
            Ok(())
        })?;
        let delayed = service
            .deliver(
                "t",
                prompt("after stop"),
                DeliveryMode::Dispatch(DispatchMode::QueueAfterActive),
                false,
                |_| Ok(()),
            )
            .await?;
        assert_eq!(delayed.status, "queued");
        service.read(|ws| {
            let thread = &ws.threads["t"];
            assert_eq!(thread.runs.len(), 1);
            assert!(thread.metadata.queue_held);
            assert_eq!(thread.queued[0].hold, Some(QueueHold::UserStopped));
        })?;
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn quiet_turn_warns_once_and_manual_stop_holds_the_queue() -> io::Result<()> {
        use ice::orchestration::{Activity, ApprovalKind, ApprovalPrompt, WaitStage};
        use tokio::time::advance;

        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        tokio::time::pause();
        let ActiveThread {
            id,
            stopped,
            mut requests,
        } = start_active(&service, dir.path())?;
        let job = service.read(|ws| Job::new(ws, &ws.threads["t"], &ws.threads["t"].runs[0]))?;
        let wait = || service.read(|ws| ws.threads["t"].runs[0].provider_wait);
        let approval_id = Uuid::new_v4();
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].approvals.push(PendingApproval {
                id: approval_id,
                created_at: timestamp(),
                prompt: ApprovalPrompt {
                    kind: ApprovalKind::Command,
                    detail: None,
                    directory: None,
                    reason: None,
                    can_approve: true,
                },
            });
            Ok(())
        })?;
        advance(Duration::from_secs(600)).await;
        service.check_progress(&job);
        assert!(wait()?.is_none());
        service.respond_to_approval("t", id, approval_id, true)?;
        assert!(matches!(
            requests.recv().await,
            Some(RunControl::Approval { .. })
        ));
        advance(Duration::from_secs(119)).await;
        assert!(service.check_progress(&job).is_some());
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].record_activity(Activity {
                id: "tool".into(),
                title: "command".into(),
                kind: ActivityKind::Command,
                status: ActivityStatus::Running,
                detail: None,
                read_paths: vec![],
            });
            Ok(())
        })?;
        advance(Duration::from_secs(180)).await;
        assert!(service.check_progress(&job).is_some());
        assert!(wait()?.is_none());
        advance(Duration::from_secs(1)).await;
        service.check_progress(&job);
        assert_eq!(wait()?.map(|wait| wait.stage), Some(WaitStage::Tool));
        let sequence = service.read(|ws| ws.sequence)?;
        advance(Duration::from_secs(300)).await;
        service.check_progress(&job);
        assert_eq!(service.read(|ws| ws.sequence)?, sequence);
        assert!(!*stopped.borrow());
        service
            .deliver("t", prompt("later"), DeliveryMode::Queue, false, |_| Ok(()))
            .await?;
        service.interrupt("t", id)?;
        assert!(*stopped.borrow());
        service.read(|ws| {
            assert!(ws.threads["t"].metadata.queue_held);
            assert_eq!(ws.threads["t"].queued.len(), 1);
        })?;
        service.lock()?.active.remove(&id);
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn quiet_provider_keeps_reading_and_only_matching_native_inputs_confirm_follow_ups()
    -> io::Result<()> {
        use crate::orchestration::test_provider::TestProvider;
        use crate::provider::Turn;
        use ice::orchestration::{SteerReceipt, WaitStage};
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        tokio::time::pause();
        let ActiveThread {
            id,
            mut stopped,
            mut requests,
        } = start_active(&service, dir.path())?;
        let job = service.read(|ws| Job::new(ws, &ws.threads["t"], &ws.threads["t"].runs[0]))?;
        let turn = Turn {
            thread_id: "t".into(),
            turn_id: "native".into(),
        };
        let included = |turn: Turn, message: &str| ProviderEvent::InputIncluded {
            turn,
            message_id: message.into(),
        };
        let mut provider = TestProvider {
            events: [
                included(
                    Turn {
                        thread_id: "t".into(),
                        turn_id: "stale".into(),
                    },
                    "a",
                ),
                included(turn.clone(), "unknown"),
                ProviderEvent::TextDelta {
                    turn: turn.clone(),
                    item_id: "reply".into(),
                    delta: "ok".into(),
                },
                included(turn.clone(), "b"),
                included(turn.clone(), "b"),
                ProviderEvent::TurnFinished {
                    turn: turn.clone(),
                    status: TurnStatus::Completed,
                },
            ]
            .into(),
            ..Default::default()
        };
        let work = async {
            tokio::time::sleep(Duration::from_secs(121)).await;
            for message in ["a", "b"] {
                service
                    .steer(
                        &mut provider,
                        &turn,
                        &job,
                        SteeredMessage {
                            id: message.into(),
                            text: message.into(),
                            receipt: None,
                            created_at: timestamp(),
                            attachments: vec![],
                        },
                        None,
                    )
                    .await?;
            }
            service.read(|ws| {
                let run = &ws.threads["t"].runs[0];
                assert_eq!(
                    run.provider_wait.map(|wait| wait.stage),
                    Some(WaitStage::Response)
                );
                assert!(
                    run.steering
                        .iter()
                        .all(|input| input.receipt == Some(SteerReceipt::Submitted))
                );
            })?;
            service
                .observe_turn(&mut provider, turn, &job, &mut stopped, &mut requests)
                .await
        };
        assert_eq!(
            service.with_progress(&job, work).await?,
            TurnStatus::Completed
        );
        assert_eq!(provider.received, ["a", "b"]);
        service.read(|ws| {
            let run = &ws.threads["t"].runs[0];
            assert!(run.provider_wait.is_none());
            assert_eq!(run.steering[0].receipt, Some(SteerReceipt::Submitted));
            assert_eq!(run.steering[1].receipt, Some(SteerReceipt::Included));
        })?;
        service.lock()?.active.remove(&id);
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn provider_retry_tracks_only_this_turn_and_waits_for_model_output() -> io::Result<()> {
        use crate::orchestration::test_provider::TestProvider;
        use crate::provider::Turn;
        use ice::orchestration::{Activity, ProviderRetry, RetryReason};

        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread {
            id,
            mut stopped,
            mut requests,
        } = start_active(&service, dir.path())?;
        let job = service.read(|ws| Job::new(ws, &ws.threads["t"], &ws.threads["t"].runs[0]))?;
        let turn = Turn {
            thread_id: "t".into(),
            turn_id: "native".into(),
        };
        let retry = |turn, attempt: Option<u32>| ProviderEvent::Retry {
            turn,
            attempt,
            max_attempts: attempt.map(|_| 5),
            reason: RetryReason::StreamClosed,
        };
        let tool = |status| ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                id: "cmd".into(),
                title: "test".into(),
                kind: ActivityKind::Command,
                detail: None,
                read_paths: vec![],
                status,
            },
        };
        let mut provider = TestProvider {
            events: [
                tool(ActivityStatus::Running),
                retry(turn.clone(), Some(1)),
                tool(ActivityStatus::Completed),
                retry(turn.clone(), Some(2)),
                retry(turn.clone(), None),
                retry(
                    Turn {
                        turn_id: "old".into(),
                        ..turn.clone()
                    },
                    Some(5),
                ),
                retry(
                    Turn {
                        thread_id: "child".into(),
                        ..turn.clone()
                    },
                    Some(4),
                ),
                ProviderEvent::TextCompleted {
                    turn: turn.clone(),
                    item_id: "reply".into(),
                    text: "ok".into(),
                },
                retry(turn.clone(), Some(1)),
                ProviderEvent::TurnFinished {
                    turn: turn.clone(),
                    status: TurnStatus::Interrupted,
                },
            ]
            .into(),
            ..Default::default()
        };
        let outcome = service
            .observe_turn(&mut provider, turn, &job, &mut stopped, &mut requests)
            .await?;
        assert_eq!(outcome, TurnStatus::Interrupted);
        assert!(provider.received.is_empty());
        service.read(|ws| {
            let run = &ws.threads["t"].runs[0];
            assert_eq!(run.activities.len(), 3);
            let recovered = &run.activities[1];
            assert_eq!(
                recovered.kind,
                ActivityKind::ProviderRetry(ProviderRetry {
                    attempt: 3,
                    max_attempts: None,
                    reason: RetryReason::StreamClosed,
                })
            );
            assert_eq!(recovered.status, ActivityStatus::Completed);
            assert_ne!(recovered.id, run.activities[2].id);
            assert_eq!(run.activities[2].status, ActivityStatus::Running);
            for (status, expected) in [
                (RunStatus::Interrupted, ActivityStatus::Interrupted),
                (RunStatus::Failed, ActivityStatus::Failed),
                (RunStatus::Completed, ActivityStatus::Completed),
            ] {
                let mut settled = run.clone();
                settled.finish(status, None);
                assert_eq!(settled.activities[1].status, ActivityStatus::Completed);
                assert_eq!(settled.activities[2].status, expected);
            }
        })?;
        service.lock()?.active.remove(&id);
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn compaction_flushes_only_follow_ups_for_this_turn_once() -> io::Result<()> {
        use crate::orchestration::test_provider::TestProvider;
        use crate::provider::Turn;
        use ice::client::{ChatService, QueueUpdate};
        use ice::orchestration::Activity;

        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread {
            id,
            mut stopped,
            mut requests,
        } = start_active(&service, dir.path())?;
        let turn = Turn {
            thread_id: "t".into(),
            turn_id: "native".into(),
        };
        let compaction = |status| Activity {
            id: "compact".into(),
            kind: ActivityKind::Compaction,
            status,
            title: "Compacting context".into(),
            detail: None,
            read_paths: vec![],
        };
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].record_activity(compaction(ActivityStatus::Running));
            Ok(())
        })?;
        let job = service.read(|ws| Job::new(ws, &ws.threads["t"], &ws.threads["t"].runs[0]))?;
        let send = |text: &str, mode| service.deliver("t", prompt(text), mode, false, |_| Ok(()));
        let desktop = DeliveryMode::Dispatch(DispatchMode::SteerActive { target_run_id: id });
        let web = DeliveryMode::ClientIntent(Some(ice::provider::FollowUp::Steer));
        let manual = timeout(Duration::from_secs(3), async {
            send(
                "explicit",
                DeliveryMode::Dispatch(DispatchMode::QueueAfterActive),
            )
            .await?;
            assert_eq!(send("web", web).await?.status, "queued");
            let manual = send("manual", desktop).await?;
            let edit = send("desktop", desktop).await?;
            assert_eq!(edit.status, "queued");
            let session = crate::local::Session(service.clone());
            let file = dir.path().join("note.txt");
            std::fs::write(&file, "retain this attachment")?;
            session.update_queued(
                "t",
                edit.run_id,
                QueueUpdate::Edit {
                    text: "intermediate".into(),
                    retained: Vec::new(),
                    files: vec![file.clone()],
                },
            )?;
            std::fs::remove_file(file)?;
            let retained = service
                .read(|ws| {
                    ws.threads["t"]
                        .queued
                        .last()
                        .map(|q| q.run.attachments.clone())
                })?
                .ok_or_else(|| io::Error::other("missing queued edit"))?;
            assert_eq!(retained.len(), 1);
            session.update_queued(
                "t",
                edit.run_id,
                QueueUpdate::Edit {
                    text: "edited".into(),
                    retained,
                    files: Vec::new(),
                },
            )?;
            let cancelled = send("cancel", web).await?;
            session.update_queued("t", cancelled.run_id, QueueUpdate::Cancel)?;
            Ok::<_, io::Error>(manual.run_id)
        })
        .await
        .map_err(io::Error::other)??;
        assert!(requests.is_empty());
        assert!(service.start_queued("t", manual).is_err());
        let completed = || ProviderEvent::Activity {
            turn: turn.clone(),
            item: compaction(ActivityStatus::Completed),
        };
        let finish = || ProviderEvent::TurnFinished {
            turn: turn.clone(),
            status: TurnStatus::Completed,
        };
        let mut provider = TestProvider {
            events: [completed(), completed(), finish()].into(),
            ..Default::default()
        };
        let (promoted, status) = tokio::join!(
            biased;
            service.promote_to_steer("t", manual, id, |_| Ok(())),
            service.observe_turn(&mut provider, turn.clone(), &job, &mut stopped, &mut requests)
        );
        promoted?;
        assert_eq!(status?, TurnStatus::Completed);
        assert_eq!(provider.received, ["manual", "web", "edited"]);
        assert_eq!(send("web", web).await?.delivery, MessageDelivery::Steered);
        service.read(|ws| {
            let thread = &ws.threads["t"];
            assert_eq!(thread.runs.len(), 1);
            assert_eq!(thread.runs[0].steering.len(), 3);
            assert_eq!(thread.runs[0].steering[2].attachments[0].name, "note.txt");
            assert_eq!(thread.queued.len(), 1);
            assert_eq!(thread.queued[0].run.prompt, "explicit");
        })?;

        // A native rejection must keep the message available for Send now.
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].record_activity(compaction(ActivityStatus::Running));
            Ok(())
        })?;
        let deferred = send("retry", DeliveryMode::ClientIntent(None)).await?;
        provider.reject = true;
        provider.events.extend([completed(), completed(), finish()]);
        service
            .observe_turn(
                &mut provider,
                turn.clone(),
                &job,
                &mut stopped,
                &mut requests,
            )
            .await?;
        assert_eq!(provider.received, ["manual", "web", "edited", "retry"]);
        service.read(|ws| assert_eq!(ws.threads["t"].queued[1].run.id, deferred.run_id))?;
        provider.reject = false;
        provider.events.push_back(finish());
        let (promoted, status) = tokio::join!(
            biased;
            service.promote_to_steer("t", deferred.run_id, id, |_| Ok(())),
            service.observe_turn(&mut provider, turn.clone(), &job, &mut stopped, &mut requests)
        );
        promoted?;
        assert_eq!(status?, TurnStatus::Completed);
        service.read(|ws| assert_eq!(ws.threads["t"].queued.len(), 1))?;
        service.lock()?.active.remove(&id);
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn native_handoff_survives_restart_and_blocks_queue_restart_and_compaction()
    -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let token = Uuid::new_v4();
        let native = Uuid::new_v4().to_string();
        let service = Orchestration::open(dir.path())?;
        let ActiveThread { id, .. } = start_active(&service, dir.path())?;
        service.lock()?.active.remove(&id);
        service.edit(|ws| {
            let thread = ws.thread_mut("t")?;
            thread.runs[0].finish(RunStatus::Completed, None);
            thread.runs[0].provider_thread_id = Some(native.clone());
            thread.native_id = Some(native.clone());
            thread.metadata.native_handoff_id = Some(token);
            Ok(())
        })?;
        service.shutdown().await;
        drop(service);

        let service = Orchestration::open(dir.path())?;
        let before = service.read(|ws| ws.sequence)?;
        let recovered = service.release_native("t".to_owned(), id).await?;
        assert_eq!(recovered.handoff_id, token);
        assert_eq!(recovered.native_id, native);
        assert!(
            service
                .reclaim_native("t".into(), Uuid::new_v4())
                .await
                .is_err()
        );
        for mode in [DeliveryMode::Queue, DeliveryMode::Restart] {
            assert!(
                service
                    .deliver("t", prompt("next"), mode, false, |_| Ok(()))
                    .await
                    .is_err()
            );
        }
        assert!(service.send("t", prompt("/compact")).is_err());
        service.read(|ws| {
            assert_eq!(ws.sequence, before);
            let thread = &ws.threads["t"];
            assert!(!thread.can_edit_history());
            assert!(thread.queued.is_empty());
            assert_eq!(thread.runs.len(), 1);
            assert_eq!(thread.metadata.native_handoff_id, Some(token));
        })?;
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn manual_compaction_cannot_bypass_a_held_queue() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread { id, stopped, .. } = start_active(&service, dir.path())?;
        let send = |text: &str, mode| service.deliver("t", prompt(text), mode, false, |_| Ok(()));
        for text in ["one", "two"] {
            send(text, DeliveryMode::Queue).await?;
        }
        service.edit(|ws| {
            ws.thread_mut("t")?.metadata.queue_held = true;
            Ok(())
        })?;
        let before = service.read(|ws| ws.sequence)?;
        assert!(send("/compact", DeliveryMode::Restart).await.is_err());
        assert!(!*stopped.borrow());
        assert_eq!(service.read(|ws| ws.sequence)?, before);
        service.lock()?.active.remove(&id);
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].finish(RunStatus::Completed, None);
            Ok(())
        })?;
        let start = DeliveryMode::Dispatch(DispatchMode::StartImmediately);
        let before = service.read(|ws| ws.sequence)?;
        let second = service.read(|ws| ws.threads["t"].queued[1].run.id)?;
        let edit = QueueChange::Edit {
            text: "/compact keep the plan".into(),
            attachments: None,
        };
        assert!(
            service
                .change_queued("t", second, edit, |_| Ok(()))
                .is_err()
        );
        assert!(send("/compact", start).await.is_err());
        assert!(
            service
                .send("t", prompt(" /compact keep the plan"))
                .is_err()
        );
        service.read(|ws| {
            assert_eq!(ws.sequence, before);
            let thread = &ws.threads["t"];
            assert!(thread.metadata.queue_held);
            assert_eq!(thread.runs.len(), 1);
            assert_eq!(
                thread
                    .queued
                    .iter()
                    .map(|q| q.run.prompt.as_str())
                    .collect::<Vec<_>>(),
                ["one", "two"]
            );
        })?;
        // A pre-upgrade client could already have persisted such an edit.
        service.edit(|ws| {
            ws.thread_mut("t")?.queued[1].run.prompt = "/compact".into();
            Ok(())
        })?;
        let before = service.read(|ws| ws.sequence)?;
        assert!(service.start_queued("t", second).is_err());
        assert!(service.resume_queue("t", second).is_err());
        service.read(|ws| {
            assert_eq!(ws.sequence, before);
            assert_eq!(ws.threads["t"].queued.len(), 2);
            assert!(ws.threads["t"].metadata.queue_held);
        })?;
        service.edit(|ws| {
            let thread = ws.thread_mut("t")?;
            thread.queued.swap(0, 1);
            Ok(())
        })?;
        let error = service
            .resume_queue("t", second)
            .expect_err("the head still has a sibling");
        assert!(error.to_string().contains("before compacting"));
        service.edit(|ws| {
            ice_delivery::release(ws.thread_mut("t")?);
            Ok(())
        })?;
        service.resume_provider_queues();
        service.read(|ws| {
            let thread = &ws.threads["t"];
            assert_eq!(thread.runs.len(), 1);
            assert_eq!(thread.queued.len(), 2);
            assert_eq!(thread.queued[0].hold, Some(QueueHold::InvalidRequest));
        })?;
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn restart_preserves_the_queue_until_an_explicit_valid_request() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread { id, .. } = start_active(&service, dir.path())?;
        let queued = service
            .deliver("t", prompt("later"), DeliveryMode::Queue, false, |_| Ok(()))
            .await?;
        service.lock()?.active.remove(&id);
        service.edit(|ws| {
            ws.thread_mut("t")?.runs[0].finish(RunStatus::Completed, None);
            Ok(())
        })?;
        service.shutdown().await;
        drop(service);
        let service = Orchestration::open(dir.path())?;
        service.catalog.send_modify(|providers| {
            providers.get_mut("codex").expect("test provider").available = true;
        });
        service.resume_provider_queues();
        let before = service.read(|ws| {
            let thread = &ws.threads["t"];
            assert_eq!(thread.queued[0].hold, Some(QueueHold::ServerRestarted));
            assert_eq!(thread.runs.len(), 1);
            ws.sequence
        })?;
        assert!(service.resume_queue("t", Uuid::new_v4()).is_err());
        assert_eq!(service.read(|ws| ws.sequence)?, before);
        service.edit(|ws| {
            ws.thread_mut("t")?.queued[0].run.options.speed = Some(ModelSpeed::Fast);
            Ok(())
        })?;
        assert!(service.resume_queue("t", queued.run_id).is_err());
        assert!(service.start_queued("t", queued.run_id).is_err());
        service.read(|ws| {
            assert_eq!(ws.threads["t"].queued[0].run.id, queued.run_id);
            assert!(ws.threads["t"].metadata.queue_held);
        })?;
        service.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn follow_ups_target_the_active_turn_and_preserve_queue_order() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        let ActiveThread {
            id,
            stopped,
            mut requests,
        } = start_active(&service, dir.path())?;
        let send = |text: &str, mode| service.deliver("t", prompt(text), mode, false, |_| Ok(()));
        let steer = send("steer", DeliveryMode::ClientIntent(None));
        let ack = async {
            let Some(RunControl::Steer {
                message, response, ..
            }) = requests.recv().await
            else {
                return Err(invalid("expected provider steer"));
            };
            assert_eq!(message.text, "steer");
            let (_, seq) = service.edit(|ws| {
                ws.thread_mut("t")?.runs[0].record_steering(message);
                Ok(())
            })?;
            let _ = response.send(Ok(seq));
            Ok::<_, io::Error>(())
        };
        let (steered, ()) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
            tokio::try_join!(steer, ack)
        })
        .await
        .map_err(io::Error::other)??;
        assert_eq!(steered.run_id, id);
        assert!(!*stopped.borrow());
        let stale = send(
            "stale",
            DeliveryMode::Dispatch(DispatchMode::RestartActive {
                target_run_id: Uuid::new_v4(),
            }),
        )
        .await;
        assert!(stale.is_err());
        assert!(!*stopped.borrow());
        for text in ["one", "two"] {
            let result = send(text, DeliveryMode::Dispatch(DispatchMode::QueueAfterActive)).await?;
            assert_eq!(result.status, "queued");
        }
        let result = send(
            "now",
            DeliveryMode::Dispatch(DispatchMode::RestartActive { target_run_id: id }),
        )
        .await?;
        assert_eq!(result.delivery, MessageDelivery::Restarted);
        assert!(*stopped.borrow());
        service.read(|ws| {
            let thread = &ws.threads["t"];
            assert!(!thread.metadata.queue_held);
            assert_eq!(thread.runs.len(), 1);
            assert_eq!(thread.runs[0].steering[0].text, "steer");
            assert_eq!(
                thread
                    .queued
                    .iter()
                    .map(|q| q.run.prompt.as_str())
                    .collect::<Vec<_>>(),
                ["now", "one", "two"]
            );
        })?;
        service.lock()?.active.remove(&id);
        service.shutdown().await;
        Ok(())
    }
}
