use ice::orchestration::{ApprovalKind, PendingApproval, Run, Thread};
use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{button::Size, icon::lucide, scroll_area::scroll_area};

use super::Context;
use crate::app::{
    backend, i18n, motion,
    style::{self, ButtonStyle, Colors, Radius, TypeScale},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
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
        if let Some((_, approval)) = pending(thread) {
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
                let Some((run, current)) = pending(Some(thread)) else {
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
                        let session = session.clone();
                        Task::perform(
                            backend::blocking(move || {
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
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let ct = i18n::composer();
        let current = pending(thread).map(|(_, approval)| approval);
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
        let request = column![
            prompt.detail.as_deref().map(|detail| {
                style::bordered_surface(
                    text(detail)
                        .size(TypeScale::MONO)
                        .font(shadcn_iced::font::mono())
                        .color(cs.text),
                    cs.surface_subtle,
                    cs.border_subtle,
                    Radius::MD,
                )
                .padding([7, 10])
                .width(Fill)
            }),
            prompt
                .directory
                .as_deref()
                .map(|directory| text(directory).size(TypeScale::CAPTION).color(cs.muted)),
            prompt
                .reason
                .as_deref()
                .map(|reason| text(reason).size(TypeScale::CAPTION).color(cs.muted)),
        ]
        .spacing(5);
        let available = self.answering.is_none();
        let decisions = row![
            Space::new().width(Fill),
            style::control(ct.decline, ButtonStyle::Plain)
                .size(Size::Sm)
                .on_press_maybe(available.then(|| Message::Answer {
                    approval: approval.clone(),
                    allowed: false
                })),
            style::control(ct.allow_once, ButtonStyle::Primary)
                .size(Size::Sm)
                .disabled(!prompt.can_approve || !available)
                .on_press_maybe((available && prompt.can_approve).then(|| Message::Answer {
                    approval: approval.clone(),
                    allowed: true
                })),
        ]
        .spacing(6);
        let header = row![
            lucide::SHIELD_CHECK.sized(15).color(cs.warning),
            text(title)
                .size(TypeScale::UI)
                .font(shadcn_iced::font::semibold())
                .color(cs.text)
        ]
        .spacing(7)
        .align_y(Center);
        let content = column![
            header,
            container(scroll_area(request).width(Fill)).max_height(132),
            self.error
                .as_deref()
                .map(|error| text(error).size(TypeScale::CAPTION).color(cs.danger)),
            decisions,
        ]
        .spacing(8)
        .padding([10, 12])
        .width(Fill);
        let accent_bar = style::surface(Space::new().width(3).height(Fill), cs.warning, 1.5);
        let card = style::bordered_surface(
            row![accent_bar, content].width(Fill),
            cs.surface,
            cs.border,
            Radius::LG,
        )
        .clip(true)
        .width(Fill);
        Some(motion::collapse(progress, open, card).fade(true).into())
    }
}

fn pending(thread: Option<&Thread>) -> Option<(&Run, &PendingApproval)> {
    let run = thread?.runs.last().filter(|run| run.status.is_active())?;
    Some((run, run.approvals.first()?))
}
