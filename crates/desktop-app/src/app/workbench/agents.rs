use std::path::Path;

use ice::orchestration::{Subagent, Thread};
use ice_code_server::local::Session;
use ice_ui::{
    breadcrumb::Breadcrumb,
    menu::{item, menu},
};
use iced::{
    Center, Element, Fill, Task,
    widget::{column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    icon::lucide,
    primitive::{Align, Anchored, Side},
};

use super::{sidebar, transcript};
use crate::app::{
    i18n,
    style::{self, ButtonStyle, Colors, Radius},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    Close,
    Open(Vec<Subagent>),
    Loaded {
        request: u64,
        result: Result<Box<Thread>, String>,
    },
    Transcript(transcript::Message),
}

#[derive(Default)]
pub(super) struct Agents {
    open: bool,
    path: Vec<Subagent>,
    request: u64,
    thread: Option<Box<Thread>>,
    error: Option<String>,
    pub(super) transcript: transcript::Transcript,
}

impl Agents {
    pub(super) fn is_animating(&self) -> bool {
        self.transcript.is_animating()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        self.transcript.advance_motion(dt);
    }

    pub(super) fn active(&self) -> bool {
        !self.path.is_empty()
    }

    pub(super) fn thread(&self) -> Option<&Thread> {
        self.thread.as_deref()
    }

    pub(super) fn dismiss(&mut self) -> bool {
        std::mem::take(&mut self.open) || self.transcript.dismiss()
    }

    pub(super) fn reset(&mut self) {
        self.open = false;
        self.path.clear();
        self.request += 1;
        self.thread = None;
        self.error = None;
        self.transcript.reset();
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        parent: Option<&Thread>,
        session: Option<&Session>,
        directory: Option<&Path>,
        remote: Option<&crate::app::settings::providers::remote::Remote>,
    ) -> Task<Message> {
        match message {
            Message::Toggle => self.open = !self.open,
            Message::Close => self.open = false,
            Message::Open(path) => {
                self.reset();
                if path.is_empty() {
                    return Task::none();
                }
                let Some(parent) = parent else {
                    return Task::none();
                };
                let remote = remote.cloned();
                let session = session.cloned();
                let parent = parent.id.clone();
                let ids = path
                    .iter()
                    .map(|agent| agent.id.clone())
                    .collect::<Vec<_>>();
                self.path = path;
                let request = self.request;
                let env_unavailable = i18n::panels().subagent_env_unavailable;
                return Task::perform(
                    async move {
                        let result = if let Some(remote) = remote {
                            remote
                                .request(
                                    "orchestration.getSubagentThread",
                                    serde_json::json!({"threadId":parent,"path":ids}),
                                )
                                .await
                                .and_then(|value| {
                                    serde_json::from_value(value).map_err(std::io::Error::other)
                                })
                        } else if let Some(session) = session {
                            session.subagent_thread(&parent, &ids).await
                        } else {
                            Err(std::io::Error::other(env_unavailable))
                        };
                        result.map(Box::new).map_err(|e| e.to_string())
                    },
                    move |result| Message::Loaded { request, result },
                );
            }
            Message::Loaded { request, result } if request == self.request => match result {
                Ok(thread) => {
                    self.thread = Some(thread);
                    if remote.is_some() {
                        return self
                            .transcript
                            .sync_remote(self.thread.as_deref(), remote)
                            .map(Message::Transcript);
                    }
                    return self
                        .transcript
                        .sync(
                            self.thread.as_deref(),
                            directory,
                            session.map(|session| session.thread_storage(self.thread.as_deref())),
                        )
                        .map(Message::Transcript);
                }
                Err(error) => self.error = Some(error),
            },
            Message::Loaded { .. } => {}
            Message::Transcript(message) => {
                return self
                    .transcript
                    .update(
                        message,
                        self.thread.as_deref(),
                        session.map(Session::attachment_storage),
                    )
                    .map(Message::Transcript);
            }
        }
        Task::none()
    }

    pub(super) fn view_loading<'a>(&self, cs: Colors) -> Element<'a, Message> {
        let mut body = column![].spacing(10).align_x(Center);
        if let Some(error) = &self.error {
            body = body
                .push(
                    style::bordered_surface(
                        row![
                            lucide::CIRCLE_ALERT.sized(14).color(cs.danger),
                            style::ui_text(error.clone())
                                .size(style::text_sm())
                                .color(cs.danger),
                        ]
                        .spacing(8)
                        .align_y(Center),
                        cs.danger.scale_alpha(0.08),
                        cs.danger.scale_alpha(0.22),
                        Radius::MD,
                    )
                    .padding([8, 12]),
                )
                .push(
                    style::control(i18n::common().retry, ButtonStyle::Quiet)
                        .on_press(Message::Open(self.path.clone())),
                );
        } else {
            body = body.push(
                style::ui_text(i18n::panels().subagent_loading)
                    .size(style::text_sm())
                    .color(cs.muted),
            );
        }
        container(body).center(Fill).into()
    }

    pub(super) fn breadcrumbs<'a>(
        &self,
        mut trail: Breadcrumb<'a, super::Message>,
        compact: bool,
        cs: Colors,
    ) -> Breadcrumb<'a, super::Message> {
        let Some(selected) = self.path.last() else {
            return trail;
        };
        let current = self.thread.as_deref();
        let native = current.and_then(|thread| thread.native_id.as_deref());
        let options = current.map_or(&[][..], |thread| thread.subagents.as_slice());
        let choices = options.iter().filter(|agent| {
            agent
                .parent
                .as_deref()
                .is_none_or(|parent| native == Some(parent))
        });
        let count = self.path.len();
        if count > 1 && !compact {
            if count > 2 {
                trail = trail.ellipsis();
            } else {
                trail = trail.link(
                    label(&self.path[0], 18),
                    super::Message::Agents(Message::Open(self.path[..1].to_vec())),
                );
            }
        }
        let title = label(selected, if compact { 7 } else { 28 });
        let trigger = style::control_with(
            row![
                container(
                    style::ui_text(title)
                        .size(style::text_sm())
                        .font(shadcn_iced::font::medium())
                        .wrapping(text::Wrapping::None)
                )
                .max_width(if compact { 64.0 } else { 210.0 })
                .clip(true),
                lucide::CHEVRON_DOWN.sized(12).color(cs.muted)
            ]
            .align_y(Center)
            .spacing(4),
            ButtonStyle::Plain,
        )
        .size(Size::Xs)
        .padding_x(5.0)
        .on_press(Message::Toggle);
        let element: Element<'_, Message> = if self.open {
            let pt = i18n::panels();
            let mut list = menu().width(style::scaled(266.0).min(350.0)).item(
                item(i18n::workbench().back_to_thread)
                    .icon(lucide::CORNER_UP_LEFT)
                    .on_select(Message::Open(Vec::new())),
            );
            if count > 1 {
                list = list.item(
                    item(pt.subagent_parent)
                        .icon(lucide::CHEVRON_UP)
                        .on_select(Message::Open(self.path[..count - 1].to_vec())),
                );
            }
            list = list.item(
                item(pt.subagent_refresh)
                    .icon(lucide::REFRESH_CW)
                    .on_select(Message::Open(self.path.clone())),
            );
            if choices.clone().next().is_some() {
                list = list.separator();
            }
            for agent in choices.rev() {
                let mut path = self.path.clone();
                path.push(agent.clone());
                list = list.item(
                    item(label(agent, 32))
                        .icon(lucide::BOT)
                        .on_select(Message::Open(path)),
                );
            }
            Anchored::new(trigger, list)
                .open(true)
                .on_dismiss(Message::Close)
                .side(Side::Bottom)
                .align(Align::Start)
                .offset(4.0)
                .modal(true)
                .close_on_select(true)
                .menu_keys(true)
                .animate(false)
                .into()
        } else {
            trigger.into()
        };
        trail.item(element.map(super::Message::Agents))
    }
}

pub(super) fn path_to(agent_id: &str, known: &[Subagent]) -> Vec<Subagent> {
    let mut cursor = agent_id;
    let mut path: Vec<Subagent> = Vec::new();
    while let Some(agent) = known.iter().find(|agent| agent.id == cursor) {
        if path.len() == 16 || path.iter().any(|child| child.id == agent.id) {
            return Vec::new();
        }
        path.push(agent.clone());
        let Some(parent) = agent.parent.as_deref() else {
            break;
        };
        cursor = parent;
    }
    path.reverse();
    path
}

fn label(agent: &Subagent, length: usize) -> String {
    let value = agent
        .path
        .as_deref()
        .and_then(|path| path.rsplit('/').find(|part| !part.is_empty()))
        .or(agent.title.as_deref())
        .unwrap_or(&agent.id);
    sidebar::short(value, length)
}
