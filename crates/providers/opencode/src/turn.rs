use std::{
    collections::{HashMap, VecDeque},
    io,
    time::Duration,
};

use futures_util::future::try_join_all;
use ice::http::Method;
use serde::Deserialize;
use serde_json::Value;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use ice_provider::{ProviderEvent, Turn, TurnStatus};

use super::{
    api::{Api, protocol},
    events::{Projection, failure},
    instance::Instance,
    requests::{Pending, cancel_form},
    stream::{Event, Stream},
};

const DELIVERY_CHECK: Duration = Duration::from_secs(2);
const CHECK_INTERVAL: Duration = Duration::from_millis(300);
const STOP_TIMEOUT: Duration = Duration::from_secs(4);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_READ_ATTEMPTS: usize = 3;
const MAX_HISTORY_PAGES: usize = 8;

pub(super) struct ActiveTurn {
    pub(super) turn: Turn,
    pub(super) requests: Pending,
    pub(super) events: VecDeque<ProviderEvent>,
    stream: Option<Stream>,
    projection: Projection,
    // Native inbox ID -> Ice follow-up ID. The initial input has no follow-up ID.
    pending_input: HashMap<String, Option<String>>,
    command_boundary: Option<Option<String>>,
    snapshot_at: Option<Instant>,
    failed_reads: usize,
    idle_checks: usize,
    started: bool,
    delivered: bool,
    stopping: bool,
    stop_confirmed: bool,
    interrupt_on_finish: bool,
    finished: bool,
    terminal: Option<TurnStatus>,
}

#[derive(Deserialize)]
struct Interrupt {
    interrupted: bool,
}

#[derive(Deserialize)]
struct HistoryPage {
    data: Vec<Value>,
    cursor: Cursor,
}

#[derive(Deserialize)]
struct Cursor {
    next: Option<String>,
}

impl Api {
    pub(super) async fn message_page(
        &self,
        session: &str,
        cursor: Option<&str>,
    ) -> io::Result<(Vec<Value>, Option<String>)> {
        let request = self
            .get(&["session", session, "message"])
            .header("X-OpenCode-Capabilities", "experimental-media-uri")
            .query(&[("limit", "32")]);
        let request = match cursor {
            Some(cursor) => request.query(&[("cursor", cursor)]),
            None => request.query(&[("order", "desc")]),
        };
        let page: HistoryPage = Api::json(request).await?;
        Ok((page.data, page.cursor.next))
    }

    pub(super) async fn active_sessions(
        &self,
    ) -> io::Result<HashMap<String, serde::de::IgnoredAny>> {
        self.data(self.get(&["session", "active"])).await
    }
}

impl ActiveTurn {
    pub(super) fn new(turn: Turn, stream: Stream, window: Option<u64>) -> Self {
        let pending_input = HashMap::from([(turn.turn_id.clone(), None)]);
        Self {
            turn,
            requests: Pending::default(),
            events: VecDeque::new(),
            stream: Some(stream),
            projection: Projection::new(window),
            pending_input,
            command_boundary: None,
            snapshot_at: Some(Instant::now() + DELIVERY_CHECK),
            failed_reads: 0,
            idle_checks: 0,
            started: false,
            delivered: false,
            stopping: false,
            stop_confirmed: false,
            interrupt_on_finish: false,
            finished: false,
            terminal: None,
        }
    }

    pub(super) fn command(&mut self, boundary: Option<String>, is_compaction: bool) {
        self.pending_input.clear();
        self.command_boundary = Some(boundary);
        self.delivered = true;
        if is_compaction {
            self.projection
                .compaction_started(&self.turn, &mut self.events);
        }
        self.check_delivery();
    }

    pub(super) fn check_delivery(&mut self) {
        self.snapshot_at = Some(Instant::now());
    }

    pub(super) fn can_steer(&self) -> bool {
        !self.stopping && self.terminal.is_none() && !self.finished
    }

    pub(super) fn track_input(&mut self, id: String, message_id: String) {
        self.pending_input.insert(id, Some(message_id));
    }

    fn input_delivered(&mut self, id: &str) {
        if let Some(Some(message_id)) = self.pending_input.remove(id) {
            self.events.push_back(ProviderEvent::InputIncluded {
                turn: self.turn.clone(),
                message_id,
            });
        }
    }

    pub(super) fn discard_input(&mut self, id: &str) {
        self.pending_input.remove(id);
    }

    pub(super) async fn stop(&mut self, api: &Api) -> io::Result<()> {
        if self.finished || self.terminal.is_some() || self.stop_confirmed {
            return Ok(());
        }
        self.stopping = true;
        self.snapshot_at = Some(Instant::now() + CHECK_INTERVAL);
        let session = &self.turn.thread_id;
        // Delete only inputs admitted by this connection. A delivered ID is a
        // no-op at this endpoint. Disable resume to keep the inbox parked.
        let result = timeout(STOP_TIMEOUT, async {
            // Even a failed inbox request must not prevent interrupting a
            // delivered prompt. Finish retries any remaining inbox removal.
            let _ = timeout(Duration::from_secs(1), self.cancel_input(api)).await;
            interrupt(api, session).await
        })
        .await
        .map_err(|_| {
            io::Error::new(io::ErrorKind::TimedOut, "OpenCode did not acknowledge Stop")
        })??;
        self.stop_confirmed = result.interrupted;
        self.snapshot_at = Some(Instant::now() + CHECK_INTERVAL);
        Ok(())
    }

    pub(super) async fn next(&mut self, instance: &Instance) -> ProviderEvent {
        let api = &instance.api;
        loop {
            if let Some(event) = self.events.pop_front() {
                return event;
            }
            if self.terminal.is_some() {
                self.finish(api).await;
                continue;
            }
            if !instance.is_running() {
                self.terminal = Some(TurnStatus::Failed {
                    message: Some("OpenCode exited during the turn. Reconnect the instance to reopen the session.".into()),
                });
                continue;
            }
            if let Some(at) = self.snapshot_at
                && (self.stream.is_none() || at <= Instant::now())
            {
                sleep_until(at).await;
                if let Err(error) = self.recover(api).await {
                    self.read_failed(error);
                }
                continue;
            }
            if let Some(id) = self.requests.unsupported_form() {
                let id = id.to_owned();
                match cancel_form(
                    api,
                    &self.turn.thread_id,
                    &id,
                    Some("ICE Code supports OpenCode question forms with text or choice fields."),
                )
                .await
                {
                    Ok(()) => {
                        self.requests.resolve(&id);
                    }
                    Err(error) => self.fail_unverified(format!(
                        "Could not cancel an unsupported OpenCode form: {error}"
                    )),
                }
                continue;
            }
            let Some(stream) = &mut self.stream else {
                self.check_delivery();
                continue;
            };
            let event = match self.snapshot_at {
                Some(at) => timeout_at(at, stream.next()).await.ok(),
                None => Some(stream.next().await),
            };
            match event {
                Some(Ok(event)) => self.observe(event),
                Some(Err(error)) => self.read_failed(error),
                None => {}
            }
        }
    }

    fn observe(&mut self, event: Event) {
        let data = &event.data;
        let owner = if event.kind == "form.created" {
            &data["form"]["sessionID"]
        } else {
            &data["sessionID"]
        };
        if owner != &self.turn.thread_id {
            return;
        }
        self.failed_reads = 0;
        match event.kind.as_str() {
            "session.execution.started" => {
                self.started = true;
                if self.delivered && !self.stopping {
                    self.snapshot_at = None;
                }
            }
            "session.inbox.delivered" => {
                if let Some(id) = data["inboxID"].as_str() {
                    self.input_delivered(id);
                    if id == self.turn.turn_id {
                        self.delivered = true;
                        if self.started && !self.stopping {
                            self.snapshot_at = None;
                        }
                    }
                }
            }
            "session.inbox.cancelled" if data["inboxID"] == self.turn.turn_id => {
                self.check_delivery()
            }
            "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted" => {
                if self.started && self.delivered {
                    self.terminal = Some(match event.kind.as_str() {
                        "session.execution.succeeded" => TurnStatus::Completed,
                        "session.execution.failed" => failure(&data["error"]),
                        _ => TurnStatus::Interrupted,
                    });
                } else if self.started || self.delivered || self.stopping {
                    self.check_delivery();
                }
            }
            _ if !(self.started && self.delivered) => {}
            "permission.asked" => self
                .events
                .extend(self.requests.permission(&self.turn, data)),
            "form.created" => self
                .events
                .extend(self.requests.form(&self.turn, &data["form"])),
            "permission.replied" | "form.replied" | "form.cancelled" => {
                let id = if event.kind == "permission.replied" {
                    &data["requestID"]
                } else {
                    &data["id"]
                };
                if let Some(id) = id.as_str() {
                    self.events.extend(self.requests.resolve(id));
                }
            }
            _ => self.projection.event(&self.turn, event, &mut self.events),
        }
    }

    fn read_failed(&mut self, error: io::Error) {
        self.failed_reads += 1;
        self.stream = None;
        if self.failed_reads >= MAX_READ_ATTEMPTS {
            self.fail_unverified(format!(
                "Could not reconcile OpenCode after losing the event stream: {error}"
            ));
        } else {
            self.snapshot_at = Some(Instant::now() + CHECK_INTERVAL);
        }
    }

    fn fail_unverified(&mut self, message: String) {
        self.interrupt_on_finish = true;
        self.terminal = Some(TurnStatus::Failed {
            message: Some(message),
        });
    }

    async fn recover(&mut self, api: &Api) -> io::Result<()> {
        // Subscribe before reading the durable snapshot so changes made
        // while reading it can still arrive over the volatile feed.
        if self.stream.is_none() {
            self.stream = Some(Stream::subscribe(api).await?);
        }
        let session = &self.turn.thread_id;
        let (running, inbox, messages) = tokio::try_join!(
            session_running(api, session),
            api.data::<Vec<Value>>(api.get(&["session", session, "inbox"])),
            self.read_history(api),
        )?;
        if let Some(messages) = messages {
            let idle = messages.iter().any(|message| message["type"] == "idle");
            let (permissions, forms) = if running && !self.stopping && !idle {
                tokio::try_join!(
                    api.data::<Vec<Value>>(api.get(&["session", session, "permission"])),
                    api.data::<Vec<Value>>(api.get(&["session", session, "form"])),
                )?
            } else {
                (Vec::new(), Vec::new())
            };
            self.pending_input.remove(&self.turn.turn_id);
            self.delivered = true;
            self.started = true;
            for message in messages {
                match message["type"].as_str() {
                    Some("user") => {
                        if let Some(id) = message["id"].as_str() {
                            self.input_delivered(id);
                        }
                    }
                    Some("assistant") => {
                        self.projection
                            .history(&self.turn, &message, &mut self.events)
                    }
                    Some("compaction") => self.projection.compaction_finished(
                        &self.turn,
                        message["id"].as_str().map(|id| format!("{id}/compaction")),
                        ice::orchestration::ActivityStatus::Completed,
                        message["summary"]
                            .as_str()
                            .or_else(|| message["text"].as_str()),
                        &mut self.events,
                    ),
                    Some("idle") => {
                        self.terminal = Some(match message["outcome"].as_str() {
                            Some("succeeded") => TurnStatus::Completed,
                            Some("interrupted") => TurnStatus::Interrupted,
                            Some("failed") => failure(&message["error"]),
                            _ => return Err(protocol("OpenCode returned an unknown idle outcome")),
                        });
                        break;
                    }
                    _ => {}
                }
            }
            if self.command_boundary.is_some() && !running && self.terminal.is_none() {
                self.terminal = Some(if self.stopping {
                    TurnStatus::Interrupted
                } else {
                    TurnStatus::Completed
                });
            }
            if self.terminal.is_none() {
                self.requests
                    .reconcile(&self.turn, permissions, forms, &mut self.events);
            }
        }
        if self.terminal.is_some() {
            return Ok(());
        }

        let queued = inbox.iter().any(|item| item["id"] == self.turn.turn_id);
        self.idle_checks = if running && (self.delivered || queued) {
            0
        } else {
            self.idle_checks + 1
        };
        if self.idle_checks >= MAX_READ_ATTEMPTS {
            self.terminal = Some(
                if self.stopping
                    && !running
                    && (self.stop_confirmed || (!self.delivered && !queued))
                {
                    TurnStatus::Interrupted
                } else {
                    TurnStatus::Failed {
                    message: Some("OpenCode history did not establish the outcome of the submitted prompt.".into()),
                }
                },
            );
        } else if !running || self.stopping || !self.delivered {
            self.snapshot_at = Some(Instant::now() + CHECK_INTERVAL);
        } else {
            self.snapshot_at = None;
        }
        Ok(())
    }

    async fn read_history(&self, api: &Api) -> io::Result<Option<Vec<Value>>> {
        let mut newer = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_HISTORY_PAGES {
            let (messages, next) = api
                .message_page(&self.turn.thread_id, cursor.as_deref())
                .await?;
            for message in messages {
                let at_boundary = match &self.command_boundary {
                    Some(id) => id.as_deref().is_some_and(|id| message["id"] == id),
                    None => message["type"] == "user" && message["id"] == self.turn.turn_id,
                };
                if at_boundary {
                    newer.reverse();
                    return Ok(Some(newer));
                }
                if matches!(
                    message["type"].as_str(),
                    Some("assistant" | "idle" | "compaction")
                ) || (message["type"] == "user"
                    && message["id"]
                        .as_str()
                        .is_some_and(|id| matches!(self.pending_input.get(id), Some(Some(_)))))
                {
                    newer.push(message);
                }
            }
            cursor = next;
            if cursor.is_none() {
                if self.command_boundary == Some(None) {
                    newer.reverse();
                    return Ok(Some(newer));
                }
                break;
            }
        }
        Ok(None)
    }

    async fn cancel_input(&self, api: &Api) -> io::Result<()> {
        try_join_all(self.pending_input.keys().map(|id| {
            Api::empty(api.request(
                Method::DELETE,
                &["session", &self.turn.thread_id, "inbox", id],
            ))
        }))
        .await?;
        Ok(())
    }

    async fn finish(&mut self, api: &Api) {
        let cleanup = async {
            if self.interrupt_on_finish {
                let _ = timeout(Duration::from_millis(600), self.cancel_input(api)).await;
                let _ = interrupt(api, &self.turn.thread_id).await;
            } else {
                let _ = self.cancel_input(api).await;
            }
        };
        let (_, patch) = tokio::join!(
            timeout(SETTLE_TIMEOUT, cleanup),
            timeout(SETTLE_TIMEOUT, self.diff(api)),
        );
        if let Ok(Ok(Some(patch))) = patch {
            self.events.push_back(ProviderEvent::Diff {
                turn: self.turn.clone(),
                patch,
            });
        }
        self.requests.clear(&mut self.events);
        if let Some(status) = self.terminal.take() {
            self.projection
                .finish_compaction(&self.turn, &status, &mut self.events);
            self.events.push_back(ProviderEvent::TurnFinished {
                turn: self.turn.clone(),
                status,
            });
        }
        self.stream = None;
        self.finished = true;
    }

    async fn diff(&self, api: &Api) -> io::Result<Option<String>> {
        if !self.delivered {
            return Ok(None);
        }
        let request = api
            .get(&["session", &self.turn.thread_id, "diff"])
            .query(&[("from", self.turn.turn_id.as_str()), ("context", "3")]);
        let diffs = api.data::<Vec<Value>>(request).await?;
        let mut patch = String::new();
        for source in diffs
            .iter()
            .filter_map(|diff| diff["patch"].as_str())
            .filter(|patch| !patch.is_empty())
        {
            if patch.len() + source.len() >= 4 * 1024 * 1024 {
                break;
            }
            patch.push_str(source);
            if !source.ends_with('\n') {
                patch.push('\n');
            }
        }
        Ok((!patch.is_empty()).then_some(patch))
    }
}

async fn interrupt(api: &Api, session: &str) -> io::Result<Interrupt> {
    Api::json(
        api.request(Method::POST, &["session", session, "interrupt"])
            .query(&[("resume", "false")]),
    )
    .await
}

pub(super) async fn session_running(api: &Api, session: &str) -> io::Result<bool> {
    Ok(api.active_sessions().await?.contains_key(session))
}
