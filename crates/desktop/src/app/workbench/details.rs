use std::{collections::HashMap, path::PathBuf};

use ice::{
    environment::EnvironmentIdentity,
    orchestration::{Project, Subagent, Thread},
};
use ice_code_server::local::Session;
use ice_ui::tooltip;
use iced::{
    Center, Element, Fill, Task, clipboard,
    widget::{Space, column, container, mouse_area, row, text},
};
use shadcn_iced::{icon::lucide, primitive::Side};

use crate::app::{
    backend, i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    style::{self, ButtonStyle, Colors, Radius, TypeScale},
};

pub(super) mod agents;
mod editors;
mod repository;

pub(super) fn width(conversation_width: f32) -> f32 {
    let scale = style::ui_scale().clamp(1.0, 1.35);
    (conversation_width * 0.24).clamp(240.0 * scale, 276.0 * scale)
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

pub(super) struct Details {
    visibility: HashMap<String, bool>,
    target: Option<String>,
    path: Option<PathBuf>,
    folder_error: Option<String>,
    editors: editors::Pane,
    repository: repository::Pane,
    agents: agents::Pane,
    open_spring: Spring,
}

impl Default for Details {
    fn default() -> Self {
        Self {
            visibility: HashMap::new(),
            target: None,
            path: None,
            folder_error: None,
            editors: editors::Pane::default(),
            repository: repository::Pane::default(),
            agents: agents::Pane::default(),
            open_spring: Spring::settled(0.0, SpringParams::SMOOTH),
        }
    }
}

impl Details {
    pub(super) fn is_animating(&self) -> bool {
        self.open_spring.is_active() || self.agents.is_animating()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        self.open_spring.step(dt);
        self.agents.advance_motion(dt);
    }

    pub(super) fn restore(&mut self, show_details: bool) {
        self.open_spring
            .snap_to(if show_details { 1.0 } else { 0.0 });
    }

    #[cfg(test)]
    pub(super) fn set_progress_for_test(&mut self, visible: bool, progress: f32) {
        let clamped = progress.clamp(0.0, 1.0);
        self.open_spring.snap_to(clamped);
        let target = if visible { 1.0 } else { 0.0 };
        if (clamped - target).abs() > 0.002 {
            self.open_spring
                .animate_to_with(target, SpringParams::SMOOTH);
        }
    }

    pub(super) fn progress(&self, default_visibility: bool) -> f32 {
        let logical = if self.visible(default_visibility) {
            1.0
        } else {
            0.0
        };
        if !motion::is_enabled() || self.open_spring.is_settled() {
            logical
        } else {
            self.open_spring.clamped()
        }
    }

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

    pub(super) fn use_preference(&mut self, previous_default: bool, next_default: bool) {
        let was_visible = self.visible(previous_default);
        self.visibility.clear();
        if self.open_spring.is_settled() {
            self.open_spring
                .snap_to(if was_visible { 1.0 } else { 0.0 });
        }
        self.open_spring
            .animate_to(if next_default { 1.0 } else { 0.0 });
    }

    pub(super) fn transition_to(
        &mut self,
        from_progress: f32,
        visible: bool,
        params: SpringParams,
    ) {
        let target = if visible { 1.0 } else { 0.0 };
        if !motion::is_enabled() {
            self.open_spring.snap_to(target);
            return;
        }
        if self.open_spring.is_settled() {
            self.open_spring.snap_to(from_progress.clamp(0.0, 1.0));
        }
        self.open_spring.animate_to_with(target, params);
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
        preserve_motion: bool,
    ) -> Task<Message> {
        let next = super::conversation_directory(project, thread);
        let next_target = thread
            .map(|t| format!("thread/{}", t.id))
            .or_else(|| project.map(|p| format!("draft/{}", p.id)));
        if self.target != next_target {
            self.target = next_target;
            if !preserve_motion {
                self.open_spring.snap_to_target();
            }
        }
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
                let was_visible = self.visible(default_visibility);
                let visible = !was_visible;
                if let Some(id) = &self.target {
                    self.visibility.insert(id.clone(), visible);
                    if self.open_spring.is_settled() {
                        self.open_spring
                            .snap_to(if was_visible { 1.0 } else { 0.0 });
                    }
                    if visible {
                        self.open_spring.animate_to_with(1.0, SpringParams::SMOOTH);
                    } else {
                        self.open_spring
                            .animate_to_with(0.0, SpringParams::SMOOTH.exit());
                    }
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
        is_remote: bool,
        thread: Option<&'a Thread>,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let Some(path) = self.path.as_deref() else {
            return Space::new().into();
        };
        let pt = i18n::panels();
        let wt = i18n::workbench();
        let folder = style::icon_control(
            lucide::FOLDER,
            ButtonStyle::Quiet,
            Some(Message::OpenFolder),
        );
        let path_display = path.to_string_lossy();
        let location = container(
            style::ui_text(path_display.clone().into_owned())
                .size(style::scaled(TypeScale::CAPTION))
                .wrapping(iced::widget::text::Wrapping::Glyph),
        )
        .max_width(width - 24.0)
        .max_height(330)
        .clip(true);
        let folder = tooltip::custom(
            mouse_area(folder).on_right_press(Message::CopyPath),
            location,
        )
        .side(Side::Left);

        let folder_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| pt.local_environment.to_owned());
        let env_label = if is_remote {
            environment.map_or(pt.local_environment, |identity| identity.name.as_str())
        } else {
            pt.local_environment
        };

        let top_bar = container(
            row![
                style::ui_text(env_label)
                    .size(style::scaled(TypeScale::UI))
                    .font(style::ui_font_semibold())
                    .color(cs.text),
                Space::new().width(Fill),
                style::icon_button(
                    lucide::X,
                    wt.hide_thread_details,
                    ButtonStyle::Quiet,
                    Some(Message::Toggle),
                ),
            ]
            .align_y(Center)
            .spacing(6),
        )
        .height(42)
        .align_y(Center)
        .padding([0, 12])
        .width(Fill);

        let workspace_head = row![
            style::project_icon(&folder_name),
            container(
                style::ui_text(super::sidebar::short(&folder_name, 22))
                    .size(style::scaled(TypeScale::UI))
                    .font(style::ui_font_semibold())
                    .color(cs.text)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .width(Fill)
            .clip(true),
            folder,
        ]
        .align_y(Center)
        .spacing(7);

        let workspace_path = container(
            text(super::sidebar::short(&path_display, 34))
                .size(style::scaled(11.5))
                .font(shadcn_iced::font::mono())
                .color(cs.muted)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .width(Fill)
        .clip(true);

        let workspace_card = style::bordered_surface(
            column![
                workspace_head,
                workspace_path,
                self.editors.view(cs).map(Message::Editors),
                self.folder_error
                    .as_deref()
                    .map(|error| error_text(error, cs)),
            ]
            .spacing(7)
            .width(Fill),
            cs.surface,
            cs.border_subtle,
            Radius::LG,
        )
        .padding([10, 10])
        .width(Fill);

        let mut sections = column![workspace_card]
            .spacing(12)
            .padding([12, 12])
            .width(Fill);

        if let Some(repo) = self.repository.view(cs) {
            let repo_card = style::bordered_surface(
                repo.map(|message| match message {
                    repository::Message::OpenDiff => Message::OpenDiff,
                    message => Message::Repository(message),
                }),
                cs.surface,
                cs.border_subtle,
                Radius::LG,
            )
            .padding([6, 6])
            .width(Fill);
            sections = sections.push(repo_card);
        }

        if let Some(agents) = self.agents.view(thread, cs) {
            let agents_card = style::bordered_surface(
                agents.map(Message::Agents),
                cs.surface,
                cs.border_subtle,
                Radius::LG,
            )
            .padding([6, 6])
            .width(Fill);
            sections = sections.push(agents_card);
        }

        let left_border = container(Space::new())
            .width(1)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.border_subtle));

        let panel = column![
            top_bar,
            style::hairline_h(cs.border_subtle, 0.0),
            scrolling::vertical(sections, |scroll| scroll.width(Fill).height(Fill)),
        ]
        .width(Fill)
        .height(Fill);

        style::surface(
            row![left_border, panel].width(Fill).height(Fill),
            cs.surface_subtle,
            0.0,
        )
        .width(width)
        .height(Fill)
        .into()
    }
}

fn label<'a, M: 'a>(value: &str, chars: usize) -> Element<'a, M> {
    container(
        style::ui_text(super::sidebar::short(value, chars))
            .size(style::scaled(TypeScale::UI))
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

fn error_text<'a, M: 'a>(error: &str, cs: Colors) -> Element<'a, M> {
    container(
        style::ui_text(super::sidebar::short(error, 240))
            .size(style::scaled(TypeScale::CAPTION))
            .color(cs.danger)
            .wrapping(iced::widget::text::Wrapping::Glyph),
    )
    .padding([4, 8])
    .width(Fill)
    .clip(true)
    .into()
}
