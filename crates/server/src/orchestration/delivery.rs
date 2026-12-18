use ice::orchestration::{MessageDelivery, QueuedRun};

use super::*;

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeliveryMode {
    #[default]
    Auto,
    Queue,
    Steer,
    Restart,
    #[serde(skip)]
    Dispatch(ice::provider::DispatchMode),
    #[serde(skip)]
    ClientIntent(Option<ice::provider::FollowUp>),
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
            if prompt.text.trim().is_empty() && prompt.attachments.is_empty() {
                return Err(invalid("Enter a message or add an attachment."));
            }
            let model = prompt.model.as_ref().unwrap_or(&thread.model);
            self.validate_model(model, Some(&thread.project_id))?;
            self.validate_options(model, &prompt.options)?;
            let mode = if fresh_context || prompt.output_schema.is_some() {
                DeliveryMode::Queue
            } else {
                mode
            };
            let active = thread.runs.last().filter(|run| run.status.is_active());
            use ice::provider::DispatchMode;
            // The worker installs its control channel before opening the native turn.
            let allow_starting_steer = matches!(
                mode,
                DeliveryMode::ClientIntent(_)
                    | DeliveryMode::Dispatch(DispatchMode::SteerActive { .. })
            );
            let mode = match mode {
                DeliveryMode::ClientIntent(intent) => match active {
                    None => DeliveryMode::Auto,
                    Some(run) => {
                        use ice::provider::FollowUp;
                        let id = &run.model.instance_id;
                        let preferred = intent
                            .or_else(|| {
                                store
                                    .workspace
                                    .environment_preferences
                                    .provider_model_preferences
                                    .as_ref()?
                                    .get(id)
                                    .map(|p| p.follow_up)
                            })
                            .unwrap_or_default();
                        let native = self
                            .catalog
                            .borrow()
                            .get(id)
                            .is_some_and(|p| p.driver.supports_steer());
                        match preferred {
                            FollowUp::Steer if native && model == &run.model => DeliveryMode::Steer,
                            FollowUp::Restart => DeliveryMode::Restart,
                            _ => DeliveryMode::Queue,
                        }
                    }
                },
                DeliveryMode::Dispatch(DispatchMode::StartImmediately) if active.is_some() => {
                    return Err(invalid(
                        "A turn is already running. Choose a follow-up action.",
                    ));
                }
                DeliveryMode::Dispatch(DispatchMode::StartImmediately) => DeliveryMode::Auto,
                DeliveryMode::Dispatch(DispatchMode::QueueAfterActive) => DeliveryMode::Queue,
                DeliveryMode::Dispatch(
                    dispatch @ (DispatchMode::SteerActive { target_run_id }
                    | DispatchMode::RestartActive { target_run_id }),
                ) => {
                    if active.is_none_or(|r| r.id != target_run_id) {
                        return Err(invalid("The target turn is no longer active."));
                    }
                    if matches!(dispatch, DispatchMode::RestartActive { .. }) {
                        DeliveryMode::Restart
                    } else {
                        if active.is_some_and(|r| &r.model != model) {
                            return Err(invalid(
                                "Steer uses the active model. Choose Queue or Interrupt & send to switch models.",
                            ));
                        }
                        DeliveryMode::Steer
                    }
                }
                mode => mode,
            };
            let steerable = active.filter(|run| {
                (allow_starting_steer && run.status == RunStatus::Starting)
                    || (run.status == RunStatus::Running && run.provider_turn_id.is_some())
            });
            if matches!(mode, DeliveryMode::Steer) && steerable.is_none()
                || matches!(mode, DeliveryMode::Restart) && active.is_none()
            {
                return Err(invalid("The thread has no steerable run."));
            }
            if let Some(run) = steerable
                && matches!(mode, DeliveryMode::Steer | DeliveryMode::Auto)
                && !self.requires_permission_change(run, &prompt.options)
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
            if !thread.runs.last().is_some_and(|run| {
                run.id == target_id
                    && run.status == RunStatus::Running
                    && run.model == queued.run.model
                    && !self.requires_permission_change(run, &queued.run.options)
            }) {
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

    fn requires_permission_change(&self, run: &Run, next: &TurnOptions) -> bool {
        self.catalog
            .borrow()
            .get(&run.model.instance_id)
            .is_some_and(|catalog| {
                catalog
                    .driver
                    .permission_change_requires_new_turn(&run.options, next)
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
            .is_some_and(|catalog| {
                catalog.available && catalog.enabled_for(Some(&thread.project_id))
            })
        {
            return Ok(());
        }
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        let mut queued = thread.queued.remove(0);
        self.prepare_provider_switch(
            &mut draft,
            thread_id,
            &queued.run.model,
            queued.fresh_context,
        )?;
        queued.run.fresh_context = queued.fresh_context;
        let thread = draft.thread_mut(thread_id)?;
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
        self.commit(&mut store, draft)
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
        self.commit(&mut store, draft)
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

    #[tokio::test]
    async fn follow_ups_target_the_active_turn_and_preserve_queue_order() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open(dir.path())?;
        service.catalog.send_modify(|providers| {
            providers.get_mut("codex").expect("Codex catalog").available = true;
        });
        let (id, _) = service.edit(|ws| {
            ws.add_project("p".into(), dir.path().into(), "Project".into(), None)?;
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
        let (control, mut requests) = mpsc::unbounded_channel();
        service
            .lock()?
            .active
            .insert(id, ActiveRun { stop, control });
        let send = |text: &str, mode| {
            service.deliver(
                "t",
                Prompt {
                    id: text.into(),
                    text: text.into(),
                    model: None,
                    attachments: vec![],
                    options: Default::default(),
                    output_schema: None,
                },
                mode,
                false,
                |_| Ok(()),
            )
        };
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
