use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{button::Size, icon::lucide, scroll_area::scroll_area};
use t3coder_core::orchestration::{ApprovalKind, PendingApproval, Run, Thread};

use super::Context;
use crate::app::{
    backend,
    i18n::Locale,
    style::{self, ButtonStyle, Colors},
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

#[derive(Default)]
pub(super) struct Panel {
    answering: Option<PendingApproval>,
    error: Option<String>,
}

impl Panel {
    pub(super) fn sync(&mut self, thread: Option<&Thread>) {
        if pending(thread).is_none() {
            *self = Self::default();
        } else if let Some(answering) = &self.answering
            && pending(thread).is_some_and(|(_, approval)| approval.id != answering.id)
        {
            self.answering = None;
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
                let Some((run, current)) = pending(context.thread) else {
                    return Task::none();
                };
                if self.answering.is_some() || current.id != approval.id {
                    return Task::none();
                }
                let thread = context
                    .thread
                    .expect("a pending run has a thread")
                    .id
                    .clone();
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
        locale: Locale,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let ct = locale.composer();
        let (_, approval) = pending(thread)?;
        let prompt = &approval.prompt;
        let title = match prompt.kind {
            ApprovalKind::Command => ct.approve_command,
            ApprovalKind::FileChange => ct.approve_file_changes,
            ApprovalKind::McpElicitation => ct.approve_mcp_tool,
        };
        let request = column![
            prompt
                .detail
                .as_deref()
                .map(|detail| text(detail).size(13).font(shadcn_iced::font::mono())),
            prompt
                .directory
                .as_deref()
                .map(|directory| text(directory).size(12).color(cs.muted)),
            prompt
                .reason
                .as_deref()
                .map(|reason| text(reason).size(12).color(cs.muted)),
        ]
        .spacing(3);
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
        let header = row![lucide::SHIELD_CHECK.sized(15), text(title).size(14)]
            .spacing(7)
            .align_y(Center);
        let content = column![
            header,
            container(scroll_area(request).width(Fill)).max_height(124),
            self.error
                .as_deref()
                .map(|error| text(error).size(12).color(cs.danger)),
            decisions,
        ]
        .spacing(7);
        Some(
            style::surface(content, cs.sidebar, 9.0)
                .padding(9)
                .width(Fill)
                .into(),
        )
    }
}

fn pending(thread: Option<&Thread>) -> Option<(&Run, &PendingApproval)> {
    let run = thread?.runs.last().filter(|run| run.status.is_active())?;
    Some((run, run.approvals.first()?))
}
