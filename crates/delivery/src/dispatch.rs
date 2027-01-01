use std::io;

use ice::{
    orchestration::{ModelSelection, RunStatus, Thread, TurnOptions},
    provider::{DispatchMode, FollowUp, ProviderDriver},
};
use uuid::Uuid;

use crate::invalid;

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    #[default]
    Auto,
    Queue,
    Steer,
    Restart,
    #[serde(skip)]
    Dispatch(DispatchMode),
    #[serde(skip)]
    ClientIntent(Option<FollowUp>),
}

pub struct Request<'a> {
    pub mode: DeliveryMode,
    pub model: &'a ModelSelection,
    pub options: &'a TurnOptions,
    pub driver: Option<ProviderDriver>,
    pub preference: FollowUp,
    pub requires_own_turn: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Start,
    Steer(Uuid),
    Queue,
    AfterCompaction(Uuid),
    Restart(Uuid),
}

/// Resolve the user's intent against the live turn under the server's thread lock.
/// A stale targeted command must never fall through to a different turn.
pub fn route(thread: &Thread, request: Request<'_>) -> io::Result<Route> {
    let active = thread.runs.last().filter(|run| run.status.is_active());
    let from_client = matches!(
        request.mode,
        DeliveryMode::ClientIntent(_) | DeliveryMode::Dispatch(_)
    );
    if let DeliveryMode::Dispatch(mode) = request.mode {
        match mode {
            DispatchMode::SteerActive { target_run_id }
            | DispatchMode::RestartActive { target_run_id }
                if active.is_none_or(|run| run.id != target_run_id || run.stop_requested) =>
            {
                return Err(invalid("The target turn is no longer active."));
            }
            DispatchMode::StartImmediately if active.is_some() => {
                return Err(invalid(
                    "A turn is already running. Choose a follow-up action.",
                ));
            }
            _ => {}
        }
    }
    let Some(run) = active else {
        return match request.mode {
            DeliveryMode::Steer | DeliveryMode::Restart => {
                Err(invalid("The thread has no steerable run."))
            }
            // A queue click can arrive after Stop has already settled the active turn.
            DeliveryMode::Dispatch(DispatchMode::QueueAfterActive)
            | DeliveryMode::ClientIntent(Some(FollowUp::Queue))
                if thread.metadata.queue_held
                    || thread.runs.last().is_some_and(|run| run.stop_requested) =>
            {
                Ok(Route::Queue)
            }
            _ if thread.metadata.queue_held && !from_client => Ok(Route::Queue),
            _ => Ok(Route::Start),
        };
    };
    if run.stop_requested || request.requires_own_turn {
        return Ok(Route::Queue);
    }
    let can_steer = request
        .driver
        .is_some_and(|driver| run.steer_compatible(request.model, request.options, driver));
    let intent = match request.mode {
        DeliveryMode::ClientIntent(intent) => {
            // A saved preference cannot decide a pending approval.
            if intent.is_none()
                && request.preference == FollowUp::Restart
                && !run.approvals.is_empty()
            {
                return Ok(Route::Queue);
            }
            intent.unwrap_or(request.preference)
        }
        DeliveryMode::Dispatch(DispatchMode::RestartActive { .. }) | DeliveryMode::Restart => {
            FollowUp::Restart
        }
        DeliveryMode::Dispatch(DispatchMode::SteerActive { .. }) if run.model != *request.model => {
            return Err(invalid(
                "Steer uses the active model. Choose Queue or Interrupt & send to switch models.",
            ));
        }
        DeliveryMode::Dispatch(DispatchMode::SteerActive { .. })
        | DeliveryMode::Steer
        | DeliveryMode::Auto => FollowUp::Steer,
        DeliveryMode::Dispatch(_) | DeliveryMode::Queue => FollowUp::Queue,
    };
    match intent {
        FollowUp::Restart if !from_client && thread.metadata.queue_held => Ok(Route::Queue),
        FollowUp::Restart => Ok(Route::Restart(run.id)),
        FollowUp::Queue => Ok(Route::Queue),
        FollowUp::Steer => {
            let ready = (from_client && run.status == RunStatus::Starting)
                || (run.status == RunStatus::Running && run.provider_turn_id.is_some());
            if !ready
                && matches!(
                    request.mode,
                    DeliveryMode::Steer | DeliveryMode::Dispatch(_)
                )
            {
                return Err(invalid("The thread has no steerable run."));
            }
            if !ready || !can_steer {
                return Ok(Route::Queue);
            }
            if run.is_compacting() {
                return Ok(Route::AfterCompaction(run.id));
            }
            Ok(Route::Steer(run.id))
        }
    }
}
