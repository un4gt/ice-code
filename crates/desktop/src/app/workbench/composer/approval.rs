use ice::orchestration::{ApprovalKind, PendingApproval, Run, Thread};
use iced::{
    Center, Element, Fill, Padding, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{button::Size, icon::lucide};

use super::Context;
use crate::app::{
    backend, i18n, motion, scrolling,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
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
        max_height: f32,
        card_id: iced::widget::Id,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let locale = i18n::current();
        let ct = locale.composer();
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
        let detail_size = style::scaled(13.0);
        let body_size = style::scaled(13.0);
        let button_size = style::scaled(13.0);
        let request = column![
            prompt.detail.as_deref().map(|detail| {
                style::surface(
                    text(detail)
                        .size(detail_size)
                        .font(shadcn_iced::font::mono())
                        .line_height(text::LineHeight::Relative(1.4))
                        .color(cs.text)
                        .width(Fill),
                    cs.surface_subtle,
                    Radius::MD,
                )
                .padding([8, 10])
                .width(Fill)
            }),
            prompt.directory.as_deref().map(|directory| {
                text(directory)
                    .size(body_size)
                    .line_height(text::LineHeight::Relative(1.4))
                    .color(cs.muted)
                    .width(Fill)
            }),
            prompt.reason.as_deref().map(|reason| {
                text(reason)
                    .size(body_size)
                    .line_height(text::LineHeight::Relative(1.45))
                    .color(cs.muted)
                    .width(Fill)
            }),
        ]
        .spacing(6)
        .padding(Padding::ZERO.right(4))
        .width(Fill);
        let available = self.answering.is_none();
        let decisions = row![
            Space::new().width(Fill),
            style::control(ct.decline, ButtonStyle::Plain)
                .size(Size::Default)
                .text_size(button_size)
                .padding_x(14.0)
                .disabled(!available)
                .on_press_maybe(available.then(|| Message::Answer {
                    approval: approval.clone(),
                    allowed: false
                })),
            style::control(ct.allow_once, ButtonStyle::Primary)
                .size(Size::Default)
                .text_size(button_size)
                .padding_x(14.0)
                .disabled(!prompt.can_approve || !available)
                .on_press_maybe((available && prompt.can_approve).then(|| Message::Answer {
                    approval: approval.clone(),
                    allowed: true
                })),
        ]
        .spacing(8)
        .align_y(Center);
        let header = row![
            lucide::SHIELD_CHECK.sized(16).color(cs.accent),
            text(title)
                .size(style::scaled(14.5))
                .font(style::font_heading(locale))
                .color(cs.text),
        ]
        .spacing(8)
        .align_y(Center);
        let scroll_max_height = (max_height - 116.0).clamp(80.0, 180.0);
        let content = column![
            header,
            container(scrolling::vertical(request, |scroll| scroll.width(Fill)))
                .max_height(scroll_max_height)
                .width(Fill),
            self.error.as_deref().map(|error| {
                text(error)
                    .size(style::scaled(12.5))
                    .color(cs.danger)
                    .width(Fill)
            }),
            decisions,
        ]
        .spacing(10)
        .width(Fill);
        let card = style::elevated_surface_alpha(
            content,
            cs.elevated,
            cs.border,
            Radius::XL,
            ShadowLevel::Floating,
            cs.dark,
            cs.opacity,
        )
        .id(card_id)
        .padding([14, 16])
        .width(Fill);
        Some(motion::collapse(progress, open, card).fade(true).into())
    }
}

fn pending(thread: Option<&Thread>) -> Option<(&Run, &PendingApproval)> {
    let run = thread?.runs.last().filter(|run| run.status.is_active())?;
    Some((run, run.approvals.first()?))
}
