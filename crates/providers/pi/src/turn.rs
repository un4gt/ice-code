use std::{
    collections::{HashMap, VecDeque},
    io,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    events::{Transcript, failure},
    rpc::{COMMAND_TIMEOUT, Reply, Rpc, invalid, timed_out},
    session::State,
    ui::{self, Dialogs},
};
use ice::orchestration::PermissionMode;
use ice_provider::{ProviderEvent, Turn, TurnStatus};

const STOP_TIMEOUT: Duration = Duration::from_secs(3);
const IDLE_RECHECK: Duration = Duration::from_millis(100);

pub(super) struct Run {
    pub(super) turn: Turn,
    pub(super) accepts_images: bool,
    permission: PermissionMode,
    transcript: Transcript,
    dialogs: Dialogs,
    requests: HashMap<String, Pending>,
    agent_started: bool,
    may_be_idle: bool,
    native_aborted: bool,
    poll_after: Option<Instant>,
    stop_by: Option<Instant>,
}

struct Pending {
    command: &'static str,
    deadline: Instant,
}

pub(super) enum Progress {
    Running,
    Idle(State),
    Finish(TurnStatus),
    Retire,
}

impl Run {
    pub(super) fn start(
        turn: Turn,
        accepts_images: bool,
        permission: PermissionMode,
        rpc: &mut Rpc,
        prompt: Value,
    ) -> io::Result<Self> {
        let mut run = Self {
            turn,
            accepts_images,
            permission,
            transcript: Transcript::default(),
            dialogs: Dialogs::default(),
            requests: HashMap::new(),
            agent_started: false,
            may_be_idle: false,
            native_aborted: false,
            poll_after: None,
            stop_by: None,
        };
        let command = if prompt["type"] == "compact" {
            "compact"
        } else {
            "prompt"
        };
        run.submit(rpc, command, prompt)?;
        Ok(run)
    }

    pub(super) fn start_compaction(&mut self, events: &mut VecDeque<ProviderEvent>) {
        self.transcript.compaction_started(&self.turn, events);
    }

    fn submit(&mut self, rpc: &mut Rpc, command: &'static str, mut frame: Value) -> io::Result<()> {
        frame["type"] = json!(command);
        let id = rpc.submit(frame)?;
        self.requests.insert(
            id,
            Pending {
                command,
                deadline: Instant::now()
                    + if command == "compact" {
                        Duration::from_secs(600)
                    } else {
                        COMMAND_TIMEOUT
                    },
            },
        );
        Ok(())
    }

    pub(super) fn steer(&mut self, rpc: &mut Rpc, frame: Value) -> io::Result<()> {
        if self.is_stopping()
            || self.may_be_idle
            || !self.agent_started && self.requests.values().any(|p| p.command == "prompt")
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Pi is not ready to accept a steer",
            ));
        }
        if self.requests.len() >= 8 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Pi has too many outstanding commands",
            ));
        }
        self.submit(rpc, "steer", frame)
    }

    pub(super) fn interrupt(
        &mut self,
        rpc: &mut Rpc,
        events: &mut VecDeque<ProviderEvent>,
    ) -> io::Result<()> {
        if self.is_stopping() {
            return Ok(());
        }
        self.stop_by = Some(Instant::now() + STOP_TIMEOUT);
        self.requests
            .retain(|_, pending| pending.command != "get_state");
        self.submit(rpc, "clear_queue", json!({}))?;
        self.submit(rpc, "abort", json!({}))?;
        for id in self.dialogs.drain() {
            rpc.send(ui::cancel(&id))?;
            events.push_back(ProviderEvent::ApprovalResolved(ui::scoped_id(
                &self.turn, &id,
            )));
        }
        Ok(())
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.stop_by.is_some()
    }

    pub(super) fn answer(
        &mut self,
        rpc: &mut Rpc,
        scoped_id: &str,
        response: ui::Response<'_>,
    ) -> io::Result<()> {
        let Some((turn_id, id)) = scoped_id.split_once(':') else {
            return Ok(());
        };
        if turn_id != self.turn.turn_id {
            return Ok(());
        }
        let frame = match self.dialogs.response(id, response) {
            Ok(frame) => frame,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        rpc.send(frame)?;
        self.close_dialog(id);
        Ok(())
    }

    fn close_dialog(&mut self, id: &str) {
        self.dialogs.remove(id);
        // A dialog can block Pi's prompt preflight before it has sent an ACK.
        for pending in self
            .requests
            .values_mut()
            .filter(|pending| matches!(pending.command, "prompt" | "steer"))
        {
            pending.deadline = Instant::now() + COMMAND_TIMEOUT;
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        let dialog = self.dialogs.next_expiry();
        let request = self
            .requests
            .values()
            .filter(|pending| dialog.is_none() || !matches!(pending.command, "prompt" | "steer"))
            .map(|pending| pending.deadline)
            .min();
        let probe = if self.can_poll() {
            self.poll_after
        } else {
            None
        };
        [self.stop_by, dialog, request, probe]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn tick(
        &mut self,
        rpc: &mut Rpc,
        events: &mut VecDeque<ProviderEvent>,
    ) -> io::Result<Progress> {
        let now = Instant::now();
        if self.stop_by.is_some_and(|deadline| deadline <= now) {
            return Ok(Progress::Retire);
        }
        for id in self.dialogs.expired(now) {
            rpc.send(ui::cancel(&id))?;
            self.close_dialog(&id);
            events.push_back(ProviderEvent::ApprovalResolved(ui::scoped_id(
                &self.turn, &id,
            )));
        }
        if let Some(request) = self.requests.values().find(|pending| {
            pending.deadline <= now
                && (self.dialogs.next_expiry().is_none()
                    || !matches!(pending.command, "prompt" | "steer"))
        }) {
            return Err(timed_out(request.command));
        }
        if self.can_poll() && self.poll_after.is_none_or(|when| when <= now) {
            self.submit(rpc, "get_state", json!({}))?;
            self.poll_after = None;
        }
        Ok(Progress::Running)
    }

    fn can_poll(&self) -> bool {
        self.may_be_idle
            && !self.is_stopping()
            && self.requests.is_empty()
            && self.dialogs.next_expiry().is_none()
    }

    pub(super) fn observe(
        &mut self,
        rpc: &Rpc,
        frame: Value,
        tool_prefix: &str,
        events: &mut VecDeque<ProviderEvent>,
    ) -> io::Result<Progress> {
        match frame["type"].as_str() {
            Some("response") => return self.response(frame, events),
            Some("agent_start") => {
                self.agent_started = true;
                self.may_be_idle = false;
                self.native_aborted = false;
                self.poll_after = None;
            }
            Some("agent_settled") => {
                self.may_be_idle = true;
                self.native_aborted = frame["aborted"] == true;
            }
            Some("extension_ui_request") if ui::is_dialog(&frame) => {
                let id = frame["id"]
                    .as_str()
                    .ok_or_else(|| invalid("Missing Pi dialog id"))?;
                let tool = frame["title"]
                    .as_str()
                    .and_then(|title| title.strip_prefix(tool_prefix))
                    .filter(|_| frame["method"] == "confirm");
                if self.is_stopping() {
                    rpc.send(ui::cancel(id))?;
                } else if tool.is_some()
                    && (self.permission == PermissionMode::FullAccess
                        || self.permission == PermissionMode::AutoAcceptEdits
                            && matches!(tool, Some("edit" | "write")))
                {
                    rpc.send(ui::confirm(id, true))?;
                } else if let Some(event) = self.dialogs.request(&self.turn, &frame, tool) {
                    events.push_back(event);
                }
            }
            _ => {}
        }
        self.transcript.observe(&self.turn, &frame, events);
        Ok(Progress::Running)
    }

    fn response(
        &mut self,
        frame: Value,
        events: &mut VecDeque<ProviderEvent>,
    ) -> io::Result<Progress> {
        let Some(pending) = frame["id"].as_str().and_then(|id| self.requests.remove(id)) else {
            return Ok(Progress::Running);
        };
        let reply = Reply::parse(frame, pending.command)?;
        if self.is_stopping() {
            // Retire even after a confirmed abort: a preflight callback may have outlived it.
            return Ok(
                if self.requests.is_empty()
                    || matches!(pending.command, "clear_queue" | "abort")
                        && matches!(reply, Reply::Rejected)
                {
                    Progress::Retire
                } else {
                    Progress::Running
                },
            );
        }
        match pending.command {
            "compact" => {
                let data = reply.data("compact")?;
                self.transcript.compaction_finished(
                    &self.turn,
                    ice::orchestration::ActivityStatus::Completed,
                    data["summary"].as_str(),
                    events,
                );
                return Ok(Progress::Finish(TurnStatus::Completed));
            }
            "prompt" => match reply {
                Reply::Accepted(data) => match data["disposition"].as_str() {
                    Some("handled") if !self.agent_started => self.may_be_idle = true,
                    Some("started" | "queued" | "handled") => {}
                    _ => return Err(invalid("Pi prompt response is missing a valid disposition")),
                },
                Reply::Rejected => {
                    return Ok(Progress::Finish(failure(
                        "Pi rejected the prompt during preflight",
                    )));
                }
            },
            "steer" if matches!(reply, Reply::Rejected) => {
                self.transcript
                    .notice(&self.turn, "Pi rejected the steer", events);
            }
            "get_state" => {
                let state = State::parse(reply.data("get_state")?)?;
                if self.can_poll() && state.idle() {
                    return Ok(Progress::Idle(state));
                }
                self.poll_after = Some(Instant::now() + IDLE_RECHECK);
            }
            _ => {}
        }
        Ok(Progress::Running)
    }

    pub(super) fn outcome(&mut self) -> TurnStatus {
        if self.native_aborted || self.is_stopping() {
            TurnStatus::Interrupted
        } else {
            self.transcript.outcome()
        }
    }

    pub(super) fn finish(mut self, status: TurnStatus, events: &mut VecDeque<ProviderEvent>) {
        for id in self.dialogs.drain() {
            events.push_back(ProviderEvent::ApprovalResolved(ui::scoped_id(
                &self.turn, &id,
            )));
        }
        self.transcript.finish(&self.turn, &status, events);
        events.push_back(ProviderEvent::TurnFinished {
            turn: self.turn,
            status,
        });
    }
}
