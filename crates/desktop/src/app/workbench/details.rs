use std::{collections::HashMap, path::PathBuf};

use ice::{
    environment::EnvironmentIdentity,
    orchestration::{Project, Subagent, Thread},
};
use ice_code_server::local::Session;
use ice_ui::tooltip;
use iced::{
    Center, Element, Fill, Task, clipboard,
    widget::{Space, column, container, mouse_area, row},
};
use shadcn_iced::{card, icon::lucide, primitive::Side, separator::separator};

use crate::app::{
    backend, i18n, scrolling,
    style::{self, ButtonStyle, Colors},
};

pub(super) mod agents;
mod editors;
mod repository;

pub(super) fn width(conversation_width: f32) -> f32 {
    let scale = style::ui_scale().clamp(1.0, 1.35);
    (conversation_width * 0.22)
        .min(style::TEXT_SIZE as f32 * 25.0 * scale)
        .max(208.0 * scale)
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    OpenDiff,
    OpenFolder,
    CopyPath,
    FolderOpened(PathBuf, Result<(), String>),
    Editors(editors::Message),
    Repository(repository::Message),
    Agents(agents::Message),
}

#[derive(Default)]
pub(super) struct Details {
    visibility: HashMap<String, bool>,
    target: Option<String>,
    path: Option<PathBuf>,
    folder_error: Option<String>,
    editors: editors::Pane,
    repository: repository::Pane,
    agents: agents::Pane,
}

impl Details {
    pub(super) fn preferred_editor(&self) -> Option<&ice_code_server::local::Editor> {
        self.editors.preferred()
    }

    pub(super) fn visible(&self, default: bool) -> bool {
        self.target
            .as_ref()
            .and_then(|id| self.visibility.get(id))
            .copied()
            .unwrap_or(default)
    }

    pub(super) fn use_preference(&mut self) {
        self.visibility.clear();
    }

    pub(super) fn refresh(&mut self) -> Task<Message> {
        self.repository.refresh().map(Message::Repository)
    }

    pub(super) fn branch(&self) -> Option<&str> {
        self.repository.branch()
    }

    pub(super) fn sync(
        &mut self,
        project: Option<&Project>,
        thread: Option<&Thread>,
        session: Option<&Session>,
    ) -> Task<Message> {
        let next = super::conversation_directory(project, thread);
        self.target = thread
            .map(|t| format!("thread/{}", t.id))
            .or_else(|| project.map(|p| format!("draft/{}", p.id)));
        if self.path.as_deref() != next {
            self.path = next.map(ToOwned::to_owned);
            self.folder_error = None;
            self.editors.clear_error();
        }
        let agents = self.agents.sync(thread, session).map(Message::Agents);
        let git = self
            .repository
            .sync(next.filter(|_| session.is_some()), thread)
            .map(Message::Repository);
        let editors = if project.is_some() {
            self.editors.discover().map(Message::Editors)
        } else {
            Task::none()
        };
        Task::batch([git, editors, agents])
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        default_visibility: bool,
        session: Option<&Session>,
    ) -> Task<Message> {
        match message {
            Message::OpenDiff => {}
            Message::Toggle => {
                let visible = !self.visible(default_visibility);
                if let Some(id) = &self.target {
                    self.visibility.insert(id.clone(), visible);
                }
                if visible {
                    return self.repository.refresh().map(Message::Repository);
                }
            }
            Message::OpenFolder => {
                if let Some(path) = &self.path {
                    let opened = path.clone();
                    let task = path.clone();
                    return Task::perform(
                        backend::blocking(move || open::that_detached(task)),
                        move |result| Message::FolderOpened(opened, result),
                    );
                }
            }
            Message::CopyPath => {
                if let Some(path) = &self.path {
                    return clipboard::write(path.to_string_lossy().into_owned());
                }
            }
            Message::FolderOpened(path, result) if self.path.as_ref() == Some(&path) => {
                self.folder_error = result.err()
            }
            Message::FolderOpened(..) => {}
            Message::Editors(message) => {
                return self
                    .editors
                    .update(message, self.path.as_deref())
                    .map(Message::Editors);
            }
            Message::Repository(message) => {
                return self
                    .repository
                    .update(message, session)
                    .map(Message::Repository);
            }
            Message::Agents(message) => {
                return self.agents.update(message, session).map(Message::Agents);
            }
        }
        Task::none()
    }

    pub(super) fn known_agents<'a>(
        &self,
        thread: Option<&'a Thread>,
    ) -> std::borrow::Cow<'a, [Subagent]> {
        self.agents.known(thread)
    }

    pub(super) fn view<'a>(
        &'a self,
        environment: Option<&'a EnvironmentIdentity>,
        thread: Option<&'a Thread>,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let Some(path) = self.path.as_deref() else {
            return Space::new().into();
        };
        let folder = style::icon_control(
            lucide::FOLDER,
            ButtonStyle::Quiet,
            Some(Message::OpenFolder),
        );
        let location = container(
            style::ui_text(path.to_string_lossy().into_owned())
                .size(style::scaled(12.0))
                .wrapping(iced::widget::text::Wrapping::Glyph),
        )
        .max_width(width - 16.0)
        .max_height(330)
        .clip(true);
        let folder = tooltip::custom(
            mouse_area(folder).on_right_press(Message::CopyPath),
            location,
        )
        .side(Side::Left);
        let pt = i18n::panels();
        let name = environment.map_or(pt.local_environment, |identity| identity.name.as_str());
        let header = row![
            lucide::MONITOR.sized(15).color(cs.muted),
            label(name, 26),
            folder,
        ]
        .align_y(Center)
        .spacing(8)
        .padding([0, 8]);
        let workspace = column![
            header,
            self.editors.view(cs).map(Message::Editors),
            placeholder(lucide::PLUS, pt.add_project_script, cs),
            self.folder_error
                .as_deref()
                .map(|error| error_text(error, cs)),
        ]
        .padding([4, 6]);
        let body = column![
            workspace,
            separator(),
            self.repository.view(cs).map(|message| match message {
                repository::Message::OpenDiff => Message::OpenDiff,
                message => Message::Repository(message),
            }),
        ]
        .push(
            self.agents
                .view(thread, cs)
                .map(|agents| column![separator(), agents.map(Message::Agents)]),
        )
        .width(Fill);
        container(scrolling::vertical(body, |scroll| scroll.width(Fill)))
            .style(card::style)
            .padding([3, 1])
            .width(width)
            .into()
    }
}

fn label<'a, M: 'a>(value: &str, chars: usize) -> Element<'a, M> {
    container(
        style::ui_text(super::sidebar::short(value, chars))
            .size(style::text_size())
            .wrapping(iced::widget::text::Wrapping::None),
    )
    .width(Fill)
    .clip(true)
    .into()
}

fn control<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>) -> ice_ui::button::Button<'a, M> {
    style::control_with(content, ButtonStyle::Plain)
        .width(Fill)
        .size(ice_ui::button::Size::Sm)
        .padding_x(8.0)
}

fn placeholder<'a, M: Clone + 'a>(
    icon: shadcn_iced::Icon,
    title: &'static str,
    cs: Colors,
) -> Element<'a, M> {
    row![
        icon.sized(15).color(cs.muted),
        style::ui_text(title)
            .size(style::text_size())
            .color(cs.muted)
    ]
    .align_y(Center)
    .spacing(8)
    .height(style::text_size() * 2.4)
    .padding([0, 8])
    .width(Fill)
    .into()
}

fn error_text<'a, M: 'a>(error: &str, cs: Colors) -> Element<'a, M> {
    container(
        style::ui_text(super::sidebar::short(error, 240))
            .size(style::scaled(12.0))
            .color(cs.danger)
            .wrapping(iced::widget::text::Wrapping::Glyph),
    )
    .padding([3, 8])
    .width(Fill)
    .clip(true)
    .into()
}
