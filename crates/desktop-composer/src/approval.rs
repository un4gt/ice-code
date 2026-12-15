use ice::orchestration::{ApprovalKind, PendingApproval, Thread};
use ice_desktop_client::requests::pending_approval;
use ice_ui::Element;
use iced::{
    Fill, Task,
    widget::{column, container},
};
use shadcn_iced::icon::lucide;

use super::{Context, prompt::Prompt};
use crate::{
    i18n, motion,
    style::{self, Radius},
};

#[derive(Clone, Debug)]
pub enum Message {
    Answer {
        approval: PendingApproval,
        allowed: bool,
    },
    Answered {
        approval: PendingApproval,
        result: Result<(), String>,
    },
}

pub(super) struct Panel {
    answering: Option<PendingApproval>,
    error: Option<String>,
    cached: Option<PendingApproval>,
    spring: motion::Spring,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            answering: None,
            error: None,
            cached: None,
            spring: motion::Spring::settled(0.0, motion::SpringParams::SNAPPY),
        }
    }
}

impl Panel {
    pub(super) fn is_animating(&self) -> bool {
        self.spring.is_active()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        if !self.spring.step(dt) && self.spring.target() == 0.0 {
            self.cached = None;
        }
    }

    pub(super) fn sync(&mut self, thread: Option<&Thread>) {
        if let Some((_, approval)) = thread.and_then(pending_approval) {
            let opening = self.cached.is_none() || self.spring.target() < 0.5;
            if self
                .cached
                .as_ref()
                .is_none_or(|cached| cached.id != approval.id)
            {
                self.cached = Some(approval.clone());
            }
            if let Some(answering) = &self.answering
                && approval.id != answering.id
            {
                self.answering = None;
            }
            if opening {
                self.spring.animate_to(1.0);
            }
        } else {
            self.answering = None;
            self.error = None;
            if self.cached.is_some() {
                self.spring.animate_to(0.0);
                if !self.spring.is_active() {
                    self.cached = None;
                }
            }
        }
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        context: Option<&Context<'_>>,
    ) -> Task<Message> {
        match message {
            Message::Answer { approval, allowed } => {
                let Some(context) = context else {
                    return Task::none();
                };
                let Some(thread) = context.thread else {
                    return Task::none();
                };
                let Some((run, current)) = pending_approval(thread) else {
                    return Task::none();
                };
                if self.answering.is_some() || current.id != approval.id {
                    return Task::none();
                }
                let thread = thread.id.clone();
                let run = run.id;
                let id = current.id;
                self.answering = Some(approval.clone());
                self.error = None;
                let done = move |result| Message::Answered { approval, result };
                match context.service {
                    super::Service::Local(session) => {
                        let session = session.to_owned_service();
                        Task::perform(
                            ice_desktop_platform::blocking(move || {
                                session.respond_to_approval(&thread, run, id, allowed)
                            }),
                            done,
                        )
                    }
                    super::Service::Remote(remote) => {
                        let remote = remote.clone();
                        Task::perform(
                            async move {
                                remote.call("orchestration.dispatchCommand", serde_json::json!({
                                "type":"runtime-request.respond","commandId":uuid::Uuid::new_v4(),
                                "threadId":thread,"requestId":id,"decision":if allowed {"accept"} else {"decline"}
                            })).await.map_err(|e| e.to_string())
                            },
                            done,
                        )
                    }
                }
            }
            Message::Answered { approval, result } => {
                if self
                    .answering
                    .as_ref()
                    .is_some_and(|answering| answering.id == approval.id)
                    && let Err(error) = result
                {
                    self.answering = None;
                    self.error = Some(error);
                }
                Task::none()
            }
        }
    }

    pub(super) fn view<'a>(
        &'a self,
        thread: Option<&'a Thread>,
        layout: Prompt,
        card_id: iced::widget::Id,
    ) -> Option<Element<'a, Message>> {
        let locale = i18n::current();
        let ct = locale.composer();
        let current = thread
            .and_then(pending_approval)
            .map(|(_, approval)| approval);
        let open = current.is_some();
        let progress = if open && self.cached.is_none() {
            1.0
        } else {
            self.spring.effective(if open { 1.0 } else { 0.0 })
        };
        if !open && progress <= 0.001 {
            return None;
        }
        let approval = current.or(self.cached.as_ref())?;
        let prompt = &approval.prompt;
        let title = match prompt.kind {
            ApprovalKind::Command => ct.approve_command,
            ApprovalKind::FileChange => ct.approve_file_changes,
            ApprovalKind::McpElicitation => ct.approve_mcp_tool,
        };
        let cs = layout.colors;
        let request = column![
            prompt.detail.as_deref().map(|detail| {
                style::surface(
                    layout.label(detail).font(shadcn_iced::font::mono()),
                    cs.surface_subtle,
                    Radius::MD,
                )
                .padding(layout.control_padding())
                .width(Fill)
            }),
            prompt
                .directory
                .as_deref()
                .map(|directory| layout.label(directory).color(cs.muted)),
            prompt
                .reason
                .as_deref()
                .map(|reason| layout.label(reason).color(cs.muted)),
        ]
        .spacing(6);
        let available = self.answering.is_none();
        let decline = available.then(|| Message::Answer {
            approval: approval.clone(),
            allowed: false,
        });
        let allow = (available && prompt.can_approve).then(|| Message::Answer {
            approval: approval.clone(),
            allowed: true,
        });
        let card = layout.card(
            (lucide::SHIELD_CHECK, cs.accent),
            title,
            request,
            self.error.as_deref(),
            Some((ct.decline, decline)),
            (ct.allow_once, allow),
        );
        Some(
            motion::collapse(progress, open, container(card).id(card_id).width(Fill))
                .fade(true)
                .into(),
        )
    }
}
