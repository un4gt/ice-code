use std::collections::HashMap;

use ice::orchestration::{RunStatus, Thread, Workspace};
use ice_code_server::local::{Session, SideChatDraft, SideChatTarget};
use iced::{
    Center, Element, Fill, Task,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, row, scrollable, text_editor},
};
use shadcn_iced::{icon::lucide, primitive::composition, scroll_area::scroll_area, textarea};
use uuid::Uuid;

use super::super::composer::primary_action::PrimaryAction;
use crate::app::{
    backend, i18n,
    style::{self, Colors, Radius, TypeScale},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Edit(String, text_editor::Action),
    Send(String),
    Stop(String),
    Scroll(String, f32),
    Checked {
        parent: String,
        request: Uuid,
        result: Result<(), String>,
    },
    Sent {
        parent: String,
        request: Uuid,
        result: Result<String, String>,
    },
    StopFailed {
        parent: String,
        run: Uuid,
        error: String,
    },
    Stopped,
}

#[derive(Default)]
pub(super) struct Panel {
    chats: HashMap<String, Chat>,
}

#[derive(Default)]
struct Chat {
    draft: Option<SideChatDraft>,
    input: text_editor::Content,
    available: bool,
    submit_after_check: bool,
    target: Option<String>,
    checking: Option<Uuid>,
    sending: Option<(Uuid, String)>,
    sent: Option<String>,
    retry: Option<(Uuid, String)>,
    stopping: Option<Uuid>,
    scroll_offset: Option<f32>,
    error: Option<String>,
}

fn selected_child<'a>(
    workspace: &'a Workspace,
    parent: &str,
    chat: Option<&Chat>,
) -> Option<&'a Thread> {
    match chat.and_then(|chat| chat.target.as_deref()) {
        Some(target) => workspace
            .threads
            .get(target)
            .filter(|thread| thread.is_side_chat_of(parent)),
        None => workspace.side_chat(parent),
    }
}

impl Panel {
    pub(super) fn set_prompt(&mut self, session: &Session, parent: &str, prompt: String) {
        let chat = self.chats.entry(parent.into()).or_default();
        match session.fork_side_chat(parent) {
            Ok(target) => {
                *chat = Chat {
                    checking: chat.checking,
                    target: Some(target),
                    ..Chat::default()
                };
                chat.draft = None;
                chat.error = None;
                chat.submit_after_check = !prompt.is_empty();
            }
            Err(error) => {
                chat.checking = None;
                chat.error = Some(error.to_string());
                chat.submit_after_check = false;
            }
        }
        chat.input = text_editor::Content::with_text(&prompt);
    }
    pub(super) fn open(
        &mut self,
        session: &Session,
        parent_id: &str,
        workspace: &Workspace,
    ) -> Task<Message> {
        if parent(workspace, parent_id).is_none() {
            return Task::none();
        }
        let chat = self.chats.entry(parent_id.to_owned()).or_default();
        if workspace.side_chat(parent_id).is_none() && chat.draft.is_none() && chat.sent.is_none() {
            match session.prepare_side_chat(parent_id) {
                Ok(draft) => chat.draft = Some(draft),
                Err(error) => {
                    chat.error = Some(error.to_string());
                    return Task::none();
                }
            }
        }
        let request = Uuid::new_v4();
        chat.checking = Some(request);
        let restore_scroll = chat.scroll_offset.map_or_else(Task::none, |y| {
            iced::widget::operation::snap_to(
                scroll_id(parent_id),
                scrollable::RelativeOffset { x: 0.0, y },
            )
        });
        let session = session.clone();
        let parent = parent_id.to_owned();
        Task::batch([
            self.sync(parent_id, workspace),
            restore_scroll,
            Task::perform(
                async move {
                    session
                        .side_chat_availability()
                        .await
                        .map_err(|error| error.to_string())
                },
                move |result| Message::Checked {
                    parent,
                    request,
                    result,
                },
            ),
        ])
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        session: &Session,
        parent_id: &str,
        workspace: &Workspace,
    ) -> Task<Message> {
        match message {
            Message::Checked {
                parent,
                request,
                result,
            } => {
                if let Some(chat) = self.chats.get_mut(&parent)
                    && chat.checking == Some(request)
                {
                    chat.checking = None;
                    chat.available = result.is_ok();
                    chat.error = result.err();
                    if std::mem::take(&mut chat.submit_after_check) && chat.available {
                        return self.send(session, parent, workspace);
                    }
                }
            }
            Message::Sent {
                parent,
                request,
                result,
            } => {
                if let Some(chat) = self.chats.get_mut(&parent)
                    && let Some((_, prompt)) =
                        chat.sending.take_if(|(active, _)| *active == request)
                {
                    match result {
                        Ok(thread_id) => {
                            chat.sent = Some(thread_id);
                            chat.draft = None;
                            chat.retry = None;
                            if chat.input.text() == prompt {
                                chat.input = text_editor::Content::new();
                            }
                            chat.scroll_offset = None;
                        }
                        Err(error) => {
                            chat.retry = Some((request, prompt));
                            chat.error = Some(error);
                        }
                    }
                }
            }
            Message::StopFailed { parent, run, error } => {
                if let Some(chat) = self.chats.get_mut(&parent)
                    && chat.stopping == Some(run)
                {
                    chat.stopping = None;
                    chat.error = Some(error);
                }
            }
            Message::Edit(parent, action) if parent == parent_id => {
                if let Some(chat) = self.chats.get_mut(&parent) {
                    chat.input.perform(action);
                }
            }
            Message::Scroll(parent, offset) if parent == parent_id => {
                if let Some(chat) = self.chats.get_mut(&parent) {
                    chat.scroll_offset = (offset.is_finite() && offset < 0.97).then_some(offset);
                }
            }
            Message::Send(parent) if parent == parent_id => {
                return self.send(session, parent, workspace);
            }
            Message::Stop(parent) if parent == parent_id => {
                return self.stop(session, parent, workspace);
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn sync(&mut self, parent_id: &str, workspace: &Workspace) -> Task<Message> {
        self.chats
            .retain(|id, _| workspace.threads.contains_key(id));
        let Some(chat) = self.chats.get_mut(parent_id) else {
            return Task::none();
        };
        let thread = selected_child(workspace, parent_id, Some(chat));
        if thread.is_some() {
            chat.sent = None;
            chat.draft = None;
        }
        if active_run(thread) != chat.stopping {
            chat.stopping = None;
        }
        if chat.scroll_offset.is_some() || thread.is_none() {
            Task::none()
        } else {
            iced::widget::operation::snap_to(scroll_id(parent_id), scrollable::RelativeOffset::END)
        }
    }

    fn send(&mut self, session: &Session, parent: String, workspace: &Workspace) -> Task<Message> {
        if self::parent(workspace, &parent).is_none() {
            return Task::none();
        }
        let Some(chat) = self.chats.get_mut(&parent) else {
            return Task::none();
        };
        let child = selected_child(workspace, &parent, Some(chat));
        let prompt = chat.input.text();
        if !chat.available
            || chat.checking.is_some()
            || chat.sending.is_some()
            || prompt.trim().is_empty()
            || active_run(child).is_some()
        {
            return Task::none();
        }
        let target = if let Some(id) = &chat.target {
            SideChatTarget::Existing(id.clone())
        } else if let Some(thread) = child {
            SideChatTarget::Existing(thread.id.clone())
        } else if let Some(draft) = &chat.draft {
            SideChatTarget::Draft(draft.clone())
        } else {
            return Task::none();
        };
        let request = chat
            .retry
            .as_ref()
            .filter(|(_, text)| text == &prompt)
            .map_or_else(Uuid::new_v4, |(id, _)| *id);
        chat.sending = Some((request, prompt.clone()));
        chat.error = None;
        let session = session.clone();
        let id = parent.clone();
        Task::perform(
            async move {
                session
                    .send_side_chat(&id, target, request.to_string(), prompt)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| Message::Sent {
                parent,
                request,
                result,
            },
        )
    }

    fn stop(&mut self, session: &Session, parent: String, workspace: &Workspace) -> Task<Message> {
        let Some(chat) = self.chats.get_mut(&parent) else {
            return Task::none();
        };
        let Some(thread) = selected_child(workspace, &parent, Some(chat)) else {
            return Task::none();
        };
        let Some(run) = active_run(Some(thread)).filter(|_| chat.stopping.is_none()) else {
            return Task::none();
        };
        chat.stopping = Some(run);
        let session = session.clone();
        let thread_id = thread.id.clone();
        let parent_id = parent.clone();
        Task::perform(
            backend::blocking(move || session.stop_side_chat(&parent_id, &thread_id, run)),
            move |result| match result {
                Ok(()) => Message::Stopped,
                Err(error) => Message::StopFailed { parent, run, error },
            },
        )
    }

    pub(super) fn view<'a>(
        &'a self,
        parent_id: &'a str,
        workspace: &'a Workspace,
        colors: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let Some(parent) = parent(workspace, parent_id) else {
            return container(
                style::ui_text(pt.side_chat_requires_codex)
                    .size(style::scaled(14.0))
                    .color(colors.muted),
            )
            .padding(14)
            .center(Fill)
            .into();
        };
        let chat = self.chats.get(parent_id);
        let child = selected_child(workspace, parent_id, chat);
        let source = child
            .and_then(|thread| thread.side_chat.as_ref())
            .map(|context| context.source_run_id)
            .or_else(|| {
                chat.and_then(|chat| chat.draft.as_ref())
                    .map(SideChatDraft::source_run_id)
            });
        let context = match source {
            Some(Some(id)) => parent
                .runs
                .iter()
                .position(|run| run.id == id)
                .map(|index| locale.side_chat_parent_turn_index(index + 1))
                .unwrap_or_else(|| locale.side_chat_parent_turn_id(id)),
            Some(None) => pt.side_chat_no_parent_turns.into(),
            None => pt.side_chat_preparing_context.into(),
        };
        let header = column![
            row![
                lucide::LOCK.sized(13).color(colors.muted),
                style::ui_text(pt.side_chat_read_only)
                    .size(style::scaled(TypeScale::UI))
                    .font(style::ui_font_medium())
                    .color(colors.text),
            ]
            .spacing(6)
            .align_y(Center),
            style::ui_text(context)
                .size(style::scaled(TypeScale::CAPTION))
                .color(colors.muted),
        ]
        .spacing(3);
        let mut body = column![
            header,
            style::hairline_h(colors.border_subtle, 0.0),
            timeline(parent_id, child, colors),
        ]
        .spacing(10);
        if let Some(chat) = chat {
            if let Some(error) = &chat.error {
                body = body.push(
                    style::ui_text(error)
                        .size(style::scaled(13.0))
                        .color(colors.danger),
                );
            }
            if chat.checking.is_some() {
                body = body.push(
                    style::ui_text(pt.side_chat_checking_support)
                        .size(style::scaled(12.0))
                        .color(colors.muted),
                );
            }
            if active_run(child).is_some() || (chat.available && chat.checking.is_none()) {
                body = body.push(composer(parent_id, chat, active_run(child).is_some()));
            }
        }
        container(body).padding(12).width(Fill).height(Fill).into()
    }
}

fn parent<'a>(workspace: &'a Workspace, id: &str) -> Option<&'a Thread> {
    workspace.threads.get(id).filter(|thread| {
        !thread.is_side_chat()
            && thread.metadata.archived_at.is_none()
            && thread.model.instance_id == "codex"
    })
}

fn active_run(thread: Option<&Thread>) -> Option<Uuid> {
    thread?
        .runs
        .last()
        .filter(|run| run.status.is_active())
        .map(|run| run.id)
}

fn scroll_id(parent: &str) -> String {
    format!("side-chat-transcript-{parent}")
}

fn timeline<'a>(parent: &str, thread: Option<&'a Thread>, colors: Colors) -> Element<'a, Message> {
    let pt = i18n::panels();
    let Some(thread) = thread else {
        return Space::new().height(Fill).into();
    };
    let mut messages = column![].spacing(13).width(Fill);
    for run in &thread.runs {
        let prompt = style::bordered_surface(
            container(
                style::ui_text(&run.prompt)
                    .size(style::scaled(TypeScale::BODY))
                    .color(colors.text),
            )
            .padding([8, 12]),
            colors.surface_subtle,
            colors.border_subtle,
            Radius::LG,
        );
        messages = messages.push(container(prompt).align_right(Fill));
        for reply in &run.replies {
            messages = messages.push(
                style::ui_text(&reply.text)
                    .size(style::scaled(TypeScale::BODY))
                    .color(colors.text),
            );
        }
        let status = match run.status {
            RunStatus::Starting => Some(pt.side_chat_starting),
            RunStatus::Running => Some(pt.side_chat_working),
            RunStatus::Interrupted => Some(pt.side_chat_stopped),
            RunStatus::Failed if run.error.is_none() => Some(pt.side_chat_failed),
            _ => None,
        };
        if let Some(status) = status {
            messages = messages.push(
                style::ui_text(status)
                    .size(style::scaled(12.0))
                    .color(colors.muted),
            );
        }
        if let Some(error) = &run.error {
            messages = messages.push(
                style::ui_text(error)
                    .size(style::scaled(13.0))
                    .color(colors.danger),
            );
        }
    }
    let parent = parent.to_owned();
    scroll_area(messages)
        .id(scroll_id(&parent))
        .on_scroll(move |view| Message::Scroll(parent.clone(), view.relative_offset().y))
        .width(Fill)
        .height(Fill)
        .into()
}

fn composer<'a>(parent: &str, chat: &'a Chat, running: bool) -> Element<'a, Message> {
    let pt = i18n::panels();
    let parent = parent.to_owned();
    let can_send = !running && chat.sending.is_none() && !chat.input.text().trim().is_empty();
    let edit_parent = parent.clone();
    let key_parent = parent.clone();
    let input = composition(
        text_editor(&chat.input)
            .placeholder(pt.side_chat_placeholder)
            .font(style::ui_font())
            .min_height(42.0)
            .max_height(150.0)
            .size(style::scaled(14.0))
            .on_action(move |action| Message::Edit(edit_parent.clone(), action))
            .style(|theme, status| textarea::style(theme, status, false))
            .key_binding(move |key| {
                if matches!(key.status, text_editor::Status::Focused { .. })
                    && key.key == Key::Named(Named::Enter)
                    && key.modifiers.command()
                {
                    return Some(text_editor::Binding::Custom(Message::Send(
                        key_parent.clone(),
                    )));
                }
                text_editor::Binding::from_key_press(key)
            }),
    );
    let (kind, label, action) = if running {
        if chat.stopping.is_some() {
            (PrimaryAction::Stop, pt.side_chat_stopping, None)
        } else {
            (
                PrimaryAction::Stop,
                pt.side_chat_stop,
                Some(Message::Stop(parent)),
            )
        }
    } else if chat.sending.is_some() {
        (PrimaryAction::Sending, pt.side_chat_sending, None)
    } else {
        (
            PrimaryAction::Send,
            pt.side_chat_send,
            can_send.then_some(Message::Send(parent)),
        )
    };
    let button = kind.button(label.into(), action);
    column![input, container(button).align_right(Fill)]
        .spacing(6)
        .into()
}
