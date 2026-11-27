use t3coder_core::orchestration::{MessageDelivery, QueuedRun};

use super::*;

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeliveryMode {
    #[default]
    Auto,
    Queue,
    Steer,
    Restart,
}

pub(crate) struct Delivery {
    pub(crate) run_id: Uuid,
    pub(crate) status: &'static str,
    pub(crate) delivery: MessageDelivery,
}

impl Delivery {
    pub(super) fn started(run: &Run) -> Self {
        let status = match run.status {
            RunStatus::Starting => "starting",
            RunStatus::Running if !run.approvals.is_empty() || !run.questions.is_empty() => {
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
            side_chat::main_thread_only(&store.workspace, thread_id)?;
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
            if prompt.text.trim().is_empty() && prompt.attachments.is_empty() {
                return Err(invalid("Enter a message or add an attachment."));
            }
            let model = prompt.model.as_ref().unwrap_or(&thread.model);
            self.validate_model(model)?;
            self.validate_options(model, &prompt.options)?;
            let mode = if fresh_context || prompt.output_schema.is_some() {
                DeliveryMode::Queue
            } else {
                mode
            };
            let active = thread.runs.last().filter(|run| run.status.is_active());
            let steerable = active
                .filter(|run| run.status == RunStatus::Running && run.provider_turn_id.is_some());
            if matches!(mode, DeliveryMode::Steer | DeliveryMode::Restart) && steerable.is_none() {
                return Err(invalid("The thread has no steerable run."));
            }
            if let Some(run) =
                steerable.filter(|_| matches!(mode, DeliveryMode::Steer | DeliveryMode::Auto))
            {
                let id = run.id;
                let message = SteeredMessage {
                    id: prompt.id,
                    text: prompt.text,
                    attachments: prompt.attachments,
                    created_at: timestamp(),
                };
                (id, Self::request_steer(&store, id, message, None)?)
            } else if let Some(active) = active {
                let active_id = active.id;
                let restart = matches!(mode, DeliveryMode::Restart);
                let mut run = Run::new(
                    model.clone(),
                    prompt.options,
                    prompt.id,
                    prompt.text,
                    prompt.attachments,
                );
                run.output_schema = prompt.output_schema;
                run.restart_of = restart.then_some(active_id);
                run.delivery = Some(if restart {
                    MessageDelivery::Restarted
                } else {
                    MessageDelivery::Queued
                });
                let delivery = Delivery::queued(&run);
                let queued = QueuedRun { run, fresh_context };
                if restart {
                    thread.queued.insert(0, queued);
                    thread.metadata.queue_held = false;
                } else {
                    thread.queued.push(queued);
                }
                self.commit(&mut store, draft)?;
                if restart {
                    Self::interrupt_run(&store, thread_id, active_id)?;
                }
                return Ok(delivery);
            } else {
                if fresh_context {
                    thread.native_id = None;
                }
                let (thread, _) = self.apply_prompt(&mut store, draft, thread_id, Some(prompt))?;
                return Ok(Delivery::started(thread.runs.last().expect("started run")));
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
            let queued = thread
                .queued
                .iter()
                .find(|queued| queued.run.id == run_id)
                .ok_or_else(|| invalid("The queued message was not found."))?;
            if queued.fresh_context || queued.run.output_schema.is_some() {
                return Err(invalid("This queued message needs a separate turn."));
            }
            if !thread
                .runs
                .last()
                .is_some_and(|run| run.id == target_id && run.status == RunStatus::Running)
            {
                return Err(invalid("The target run is no longer steerable."));
            }
            let message = SteeredMessage {
                id: queued.run.message_id.clone(),
                text: queued.run.prompt.clone(),
                attachments: queued.run.attachments.clone(),
                created_at: timestamp(),
            };
            Self::request_steer(&store, target_id, message, Some(run_id))?
        };
        response
            .await
            .map_err(|_| invalid("The active turn ended before it could be steered."))?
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
        message: SteeredMessage,
        queued_run: Option<Uuid>,
    ) -> io::Result<u64> {
        let seen = self.read(|workspace| -> io::Result<_> {
            let thread = &workspace.threads[&job.thread_id];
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
                return Ok(Some(workspace.sequence));
            }
            if let Some(id) = queued_run
                && !thread
                    .queued
                    .iter()
                    .any(|queued| queued.run.id == id && queued.run.prompt == message.text)
            {
                return Err(invalid("The queued message changed before steering."));
            }
            Ok(None)
        })??;
        if let Some(sequence) = seen {
            return Ok(sequence);
        }
        let files = file_inputs(&self.attachment_root(), &message.attachments)?;
        provider
            .steer_turn(turn, &message.id, &message.text, &files)
            .await?;
        self.edit(|workspace| {
            let thread = workspace.thread_mut(&job.thread_id)?;
            if let Some(id) = queued_run {
                thread.queued.retain(|queued| queued.run.id != id);
            }
            thread
                .runs
                .last_mut()
                .expect("active run")
                .record_steering(message);
            Ok(())
        })
        .map(|(_, sequence)| sequence)
    }

    pub(super) fn advance_queue(
        self: &Arc<Self>,
        store: &mut Store,
        thread_id: &str,
    ) -> io::Result<()> {
        if store.shutting_down {
            return Ok(());
        }
        let Some(thread) = store.workspace.threads.get(thread_id) else {
            return Ok(());
        };
        if thread.metadata.queue_held
            || thread.metadata.archived_at.is_some()
            || thread.runs.last().is_some_and(|run| run.status.is_active())
        {
            return Ok(());
        }
        let Some(queued) = thread.queued.first() else {
            return Ok(());
        };
        if !self
            .catalog
            .borrow()
            .get(&queued.run.model.instance_id)
            .is_some_and(|catalog| catalog.available)
        {
            return Ok(());
        }
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        let queued = thread.queued.remove(0);
        if queued.fresh_context {
            thread.native_id = None;
        }
        thread.select_model(queued.run.model.clone())?;
        thread.runs.push(queued.run);
        let job = Job::new(
            &draft,
            &draft.threads[thread_id],
            draft.threads[thread_id].runs.last().expect("queued run"),
        );
        self.commit(store, draft)?;
        self.spawn_job(store, job);
        Ok(())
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
        }
        if let (Some(id), "interrupt_requested") = response {
            Self::interrupt_run(&store, thread_id, id)?;
        }
        Ok(response)
    }

    pub(crate) fn answer_questions(
        &self,
        thread_id: &str,
        request: Uuid,
        answers: serde_json::Map<String, serde_json::Value>,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<u64> {
        use serde_json::{Value, json};
        let mut store = self.lock()?;
        authorize(&store.workspace)?;
        let thread = store.workspace.thread_mut(thread_id)?;
        let run = thread
            .runs
            .last()
            .filter(|run| run.status.is_active())
            .ok_or_else(|| invalid("The request is no longer pending."))?;
        let pending = run
            .questions
            .iter()
            .find(|question| question.id == request)
            .ok_or_else(|| invalid("The request is not a pending user question."))?;
        let run_id = run.id;
        let answers = pending
            .questions
            .iter()
            .filter_map(|question| {
                let id = question["id"].as_str()?;
                let value = answers.get(id)?;
                let to_string = |value: &Value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string())
                };
                let values = match value {
                    Value::Array(values) => values.iter().map(to_string).collect(),
                    Value::Null => Vec::new(),
                    value => vec![to_string(value)],
                };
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
        thread
            .runs
            .last_mut()
            .expect("pending question has a run")
            .questions
            .retain(|item| item.id != request);
        store.workspace.sequence += 1;
        self.changes.send_replace(store.workspace.sequence);
        Ok(store.workspace.sequence)
    }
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
