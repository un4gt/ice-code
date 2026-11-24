use std::path::{Path, PathBuf};

use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, container, row, stack, text},
};
use t3coder_core::orchestration::{Project, Thread};

use super::{
    backend::{self, Backend},
    settings::Preferences,
    style::{self, ButtonStyle, Colors, Icon},
    windows::Shortcut,
};

mod composer;
mod details;
mod navigation;
mod picker;
mod sidebar;
mod transcript;

const CONVERSATION_WIDTH: f32 = 736.0;
const CONTENT_GUTTER: f32 = 16.0;
const DETAILS_INSET: f32 = 12.0;
const DETAILS_GAP: f32 = 32.0;

#[derive(Clone, Debug)]
pub(super) enum Message {
    Sidebar(sidebar::Message),
    Picker(picker::Message),
    Composer(composer::Message),
    Transcript(transcript::Message),
    Details(details::Message),
    ProjectOpened {
        path: PathBuf,
        result: Result<Project, String>,
    },
    Retry,
}

pub(super) enum Action {
    Task(Task<Message>),
    Settings,
    Usage,
    Retry,
}

#[derive(Default)]
pub(super) struct Workbench {
    sidebar: sidebar::Sidebar,
    picker: Option<picker::Picker>,
    composer: composer::Composer,
    transcript: transcript::Transcript,
    details: details::Details,
    history: navigation::History,
    requested: Option<PathBuf>,
    project: Option<Project>,
    thread: Option<String>,
    error: Option<String>,
}

impl Workbench {
    pub(super) fn current_path(&self) -> Option<&Path> {
        self.requested
            .as_deref()
            .or_else(|| self.project.as_ref().map(|project| project.root.as_path()))
    }

    pub(super) fn open(&mut self, path: PathBuf, backend: &Backend) -> Task<Message> {
        if self.current_path() == Some(path.as_path()) && self.project.is_some() {
            self.picker = None;
            return Task::none();
        }
        self.project = None;
        self.thread = None;
        self.requested = Some(path);
        self.picker = None;
        self.error = None;
        self.composer.select(None, None);
        self.transcript.reset();
        Task::batch([
            self.details.sync(None, None).map(Message::Details),
            self.connect(backend),
        ])
    }

    pub(super) fn connect(&self, state: &Backend) -> Task<Message> {
        let (Some(path), Some(session)) = (self.requested.clone(), state.session.clone()) else {
            return Task::none();
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        let lookup = path.clone();
        Task::perform(
            backend::blocking(move || session.open_project(&lookup, &cwd)),
            move |result| Message::ProjectOpened { path, result },
        )
    }

    pub(super) fn sync(&mut self, state: &Backend) -> Task<Message> {
        if self.project.is_none() && self.requested.is_none() {
            let active = state
                .workspace
                .threads
                .values()
                .max_by_key(|thread| &thread.updated_at);
            self.project = active
                .and_then(|thread| state.workspace.projects.get(&thread.project_id))
                .or_else(|| state.workspace.projects.values().next())
                .cloned();
            self.thread = active.map(|thread| thread.id.clone());
            self.record_location();
        }
        let thread = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id));
        self.composer.select(
            self.project.as_ref().map(|project| project.id.as_str()),
            self.thread.as_deref(),
        );
        self.composer.sync(thread);
        Task::batch([
            self.transcript.sync(thread).map(Message::Transcript),
            self.details
                .sync(
                    self.project.as_ref().map(|project| project.root.as_path()),
                    thread,
                )
                .map(Message::Details),
        ])
    }

    pub(super) fn use_details_preference(&mut self) {
        self.details.use_preference();
    }

    pub(super) fn shortcut(&self, shortcut: Shortcut) -> Option<Message> {
        let sidebar = match shortcut {
            Shortcut::Search => sidebar::Message::FocusSearch,
            Shortcut::NewThread => sidebar::Message::NewThread,
            Shortcut::OpenFolder => sidebar::Message::OpenFolder,
            Shortcut::Settings => sidebar::Message::Settings,
            Shortcut::Usage => sidebar::Message::Usage,
            Shortcut::Back => sidebar::Message::Back,
            Shortcut::Forward => sidebar::Message::Forward,
            Shortcut::Escape => {
                return self
                    .picker
                    .as_ref()
                    .map(|_| Message::Picker(picker::Message::Cancel));
            }
        };
        Some(Message::Sidebar(sidebar))
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        state: &Backend,
        preferences: Preferences,
    ) -> Action {
        let task = match message {
            Message::Sidebar(message) => match self.sidebar.update(message) {
                sidebar::Action::Settings => return Action::Settings,
                sidebar::Action::Usage => return Action::Usage,
                sidebar::Action::Task(task) => task.map(Message::Sidebar),
                sidebar::Action::History { forward } => {
                    let location = self.history.step(forward);
                    match location {
                        Some(location) => match state.workspace.projects.get(&location.project) {
                            Some(project) => self.activate(project.clone(), location.thread, state),
                            None => Task::none(),
                        },
                        None => Task::none(),
                    }
                }
                sidebar::Action::OpenFolder => {
                    let cwd = std::env::current_dir().unwrap_or_default();
                    let (picker, task) =
                        picker::Picker::new(self.current_path().unwrap_or(&cwd), cwd.clone());
                    self.picker = Some(picker);
                    task.map(Message::Picker)
                }
                sidebar::Action::NewThread => match self.project.clone() {
                    Some(project) => self.select(project, None, state),
                    None => Task::none(),
                },
                sidebar::Action::Project(id) => match state.workspace.projects.get(&id) {
                    Some(project) => self.select(project.clone(), None, state),
                    None => Task::none(),
                },
                sidebar::Action::Thread(id) => match state
                    .workspace
                    .threads
                    .get(&id)
                    .and_then(|thread| state.workspace.projects.get(&thread.project_id))
                {
                    Some(project) => self.select(project.clone(), Some(id), state),
                    None => Task::none(),
                },
            },
            Message::Picker(message) => {
                let Some(picker) = &mut self.picker else {
                    return Action::Task(Task::none());
                };
                match picker.update(message) {
                    picker::Action::None => Task::none(),
                    picker::Action::Task(task) => task.map(Message::Picker),
                    picker::Action::Open(path) => self.open(path, state),
                    picker::Action::Cancel => {
                        self.picker = None;
                        Task::none()
                    }
                }
            }
            Message::Composer(message) => self.update_composer(message, state),
            Message::Transcript(message) => {
                self.transcript.update(message).map(Message::Transcript)
            }
            Message::Details(message) => self
                .details
                .update(message, preferences.show_details)
                .map(Message::Details),
            Message::ProjectOpened { path, result } if self.requested.as_ref() == Some(&path) => {
                match result {
                    Ok(project) => {
                        let thread = state
                            .workspace
                            .threads
                            .values()
                            .filter(|thread| thread.project_id == project.id)
                            .max_by_key(|thread| &thread.updated_at)
                            .map(|thread| thread.id.clone());
                        self.select(project, thread, state)
                    }
                    Err(error) => {
                        self.error = Some(error);
                        Task::none()
                    }
                }
            }
            Message::ProjectOpened { .. } => Task::none(),
            Message::Retry => return Action::Retry,
        };
        Action::Task(task)
    }

    fn select(
        &mut self,
        project: Project,
        thread: Option<String>,
        state: &Backend,
    ) -> Task<Message> {
        self.history.visit(navigation::Location {
            project: project.id.clone(),
            thread: thread.clone(),
        });
        self.activate(project, thread, state)
    }

    fn activate(
        &mut self,
        project: Project,
        thread: Option<String>,
        state: &Backend,
    ) -> Task<Message> {
        self.requested = None;
        self.picker = None;
        self.error = None;
        if self
            .project
            .as_ref()
            .is_some_and(|current| current.id == project.id)
            && self.thread == thread
        {
            return Task::none();
        }
        self.project = Some(project);
        self.thread = thread;
        self.transcript.reset();
        self.sync(state)
    }

    fn record_location(&mut self) {
        if let Some(project) = &self.project {
            self.history.visit(navigation::Location {
                project: project.id.clone(),
                thread: self.thread.clone(),
            });
        }
    }

    fn update_composer(&mut self, message: composer::Message, state: &Backend) -> Task<Message> {
        let thread = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id));
        let context = state.session.as_ref().map(|session| composer::Context {
            session,
            catalog: state.providers.as_ref(),
            thread,
        });
        match self.composer.update(message, context) {
            composer::Action::None => Task::none(),
            composer::Action::Task(task) => task.map(Message::Composer),
            composer::Action::Sent(thread) => {
                self.thread = Some(thread);
                self.record_location();
                self.sync(state)
            }
        }
    }

    pub(super) fn view<'a>(
        &'a self,
        state: &'a Backend,
        preferences: Preferences,
        width: f32,
    ) -> Element<'a, Message> {
        let cs = preferences.appearance.colors();
        let project = self.project.as_ref();
        let thread: Option<&Thread> = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id));
        let show_details = self.details.visible(preferences.show_details);
        let sidebar = self
            .sidebar
            .view(
                sidebar::View {
                    workspace: &state.workspace,
                    project: project.map(|project| project.id.as_str()),
                    thread: self.thread.as_deref(),
                    group_threads: preferences.group_threads,
                    project_order: preferences.project_order,
                    working_section: preferences.working_section,
                    can_go_back: self.history.can_go_back(),
                    can_go_forward: self.history.can_go_forward(),
                },
                cs,
            )
            .map(Message::Sidebar);
        let header = self.header(project, thread, show_details, cs);
        let body = if let Some(picker) = &self.picker {
            picker.view(cs).map(Message::Picker)
        } else if let Some(project) = project {
            self.conversation(
                state,
                preferences,
                project,
                thread,
                show_details,
                width - self.sidebar.width(),
            )
        } else {
            self.empty(state, cs)
        };
        row![sidebar, column![header, body].width(Fill).height(Fill)].into()
    }

    fn header<'a>(
        &'a self,
        project: Option<&'a Project>,
        thread: Option<&'a Thread>,
        show_details: bool,
        cs: Colors,
    ) -> Element<'a, Message> {
        let path_name = self
            .current_path()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        let project_name = project.map(|project| project.title.clone()).or(path_name);
        let mut breadcrumb = row![].spacing(8).align_y(Center);
        if let Some(project_name) = project_name {
            breadcrumb = breadcrumb
                .push(style::project_badge(&project_name, cs))
                .push(
                    text(sidebar::short(&project_name, 34))
                        .size(14)
                        .color(cs.muted),
                );
        }
        if let Some(thread) = thread {
            breadcrumb = breadcrumb
                .push(text("/").color(cs.muted))
                .push(text(sidebar::short(&thread.title, 62)).size(14));
        }
        let mut header = row![breadcrumb, Space::new().width(Fill)].spacing(8);
        if self.current_path().is_some() {
            let (label, variant) = if show_details {
                ("Hide workspace details", ButtonStyle::Selected)
            } else {
                ("Show workspace details", ButtonStyle::Quiet)
            };
            header = header.push(style::icon_button(
                Icon::Details,
                label,
                cs,
                variant,
                Some(Message::Details(details::Message::Toggle)),
            ));
        }
        header
            .padding([0, 14])
            .align_y(Center)
            .height(52)
            .width(Fill)
            .into()
    }

    fn conversation<'a>(
        &'a self,
        state: &'a Backend,
        preferences: Preferences,
        project: &'a Project,
        thread: Option<&'a Thread>,
        show_details: bool,
        width: f32,
    ) -> Element<'a, Message> {
        let cs = preferences.appearance.colors();
        let trailing = if show_details {
            details::WIDTH + DETAILS_INSET + DETAILS_GAP
        } else {
            CONTENT_GUTTER
        };
        let chat_width = (width - trailing - CONTENT_GUTTER).clamp(220.0, CONVERSATION_WIDTH);
        let left = ((width - chat_width) / 2.0)
            .min(width - trailing - chat_width)
            .max(0.0);
        let transcript = self
            .transcript
            .view(
                thread,
                preferences.appearance,
                preferences.show_timestamps,
                chat_width,
            )
            .map(Message::Transcript);
        let composer = self
            .composer
            .view(
                state.providers.as_ref(),
                thread,
                preferences.send_with_enter,
                cs,
            )
            .map(Message::Composer);
        let mut dock = column![composer].spacing(6).width(Fill);
        if thread.is_none() {
            dock = dock.push(self.execution_context(chat_width, cs));
        }
        let dock = container(dock).padding(iced::Padding {
            top: 7.0,
            bottom: 20.0,
            ..Default::default()
        });
        let chat = row![
            Space::new().width(left),
            column![transcript, dock].height(Fill).width(chat_width),
        ]
        .width(Fill)
        .height(Fill);
        if !show_details {
            return chat.into();
        }
        let right = self
            .details
            .view(&project.root, &project.title, thread, cs)
            .map(Message::Details);
        let right = container(right).padding(DETAILS_INSET);
        stack![chat, right.align_right(Fill)].height(Fill).into()
    }

    fn execution_context(&self, width: f32, cs: Colors) -> Element<'_, Message> {
        let mut context = row![
            Icon::Monitor.view(cs.muted, 13),
            text(if width >= 420.0 {
                "Current checkout"
            } else {
                "Local"
            })
            .size(11)
            .color(cs.muted),
        ]
        .spacing(6)
        .align_y(Center);
        if let Some(branch) = self.details.branch() {
            context = context
                .push(Icon::Branch.view(cs.muted, 13))
                .push(text(sidebar::short(branch, 18)).size(11).color(cs.muted));
        }
        context
            .push(Space::new().width(Fill))
            .push(text("Workspace access").size(11).color(cs.muted))
            .padding([0, 5])
            .into()
    }

    fn empty<'a>(&'a self, state: &'a Backend, cs: Colors) -> Element<'a, Message> {
        let mut info = column![
            Icon::Brand.view(cs.accent, 34),
            text("Open a workspace").size(22),
        ]
        .spacing(12)
        .align_x(Center);
        if let Some(error) = self.error.as_deref().or(state.error.as_deref()) {
            info = info.push(text(error).size(14).color(cs.danger));
            if state.error.is_some() {
                info = info.push(
                    style::control("Retry", cs, ButtonStyle::Primary).on_press(Message::Retry),
                );
            }
        } else if self.requested.is_some() {
            info = info.push(text("Opening workspace…").size(14).color(cs.muted));
        } else {
            info = info.push(
                style::control("Open folder", cs, ButtonStyle::Primary)
                    .on_press(Message::Sidebar(sidebar::Message::OpenFolder)),
            );
        }
        container(info).center(Fill).into()
    }
}
