//! Requests that can be acted on from the desktop composer or its thread row.

use ice::orchestration::{
    LinkRequest, LinkRequestStatus, PendingApproval, PendingQuestion, Run, RunStatus,
    SecretRequest, SecretStatus, Thread, ThreadHandoffState,
};
use uuid::Uuid;

pub enum InputRequest<'a> {
    Secret(&'a SecretRequest),
    Question(&'a PendingQuestion),
    Link(&'a LinkRequest),
    Handoff(&'a ThreadHandoffState),
}

impl InputRequest<'_> {
    pub fn id(&self) -> Uuid {
        match self {
            Self::Secret(request) => request.id,
            Self::Question(request) => request.id,
            Self::Link(request) => Uuid::new_v5(&Uuid::NAMESPACE_OID, request.id.as_bytes()),
            Self::Handoff(handoff) => Uuid::new_v5(
                &Uuid::NAMESPACE_OID,
                format!("handoff:{}", handoff.proposed_at).as_bytes(),
            ),
        }
    }
}

pub fn pending_approval(thread: &Thread) -> Option<(&Run, &PendingApproval)> {
    let run = thread
        .local_runs()
        .last()
        .filter(|run| run.status.is_active())?;
    Some((run, run.approvals.first()?))
}

pub fn pending_input(thread: &Thread) -> Option<InputRequest<'_>> {
    if let Some(run) = thread
        .local_runs()
        .last()
        .filter(|run| run.status.is_active())
    {
        if let Some(secret) = run
            .secret_requests
            .iter()
            .find(|request| request.status == SecretStatus::Pending)
        {
            return Some(InputRequest::Secret(secret));
        }
        if let Some(question) = run.questions.first() {
            return Some(InputRequest::Question(question));
        }
    }
    for run in thread.local_runs().iter().rev() {
        if let Some(link) = run
            .link_requests
            .iter()
            .find(|request| request.status == LinkRequestStatus::Pending)
        {
            return Some(InputRequest::Link(link));
        }
        if run.status == RunStatus::Completed
            && let Some(question) = run
                .questions
                .iter()
                .find(|question| question.message_response)
        {
            return Some(InputRequest::Question(question));
        }
    }
    thread
        .metadata
        .handoff
        .as_ref()
        .filter(|handoff| handoff.state == "proposed")
        .map(InputRequest::Handoff)
}
