use std::path::{Path, PathBuf};

use iced::{
    Center, Element, Fill, Subscription, Task,
    widget::{Space, Stack, column, container, row, stack, text},
};
use shadcn_iced::{
    breadcrumb::breadcrumb,
    empty::empty,
    icon::lucide,
    resizable::{Axis, resizable},
};
use t3coder_core::orchestration::{ModelSelection, Project, Thread, ThreadMutation, ThreadSection};
use time::OffsetDateTime;

use super::{
    backend::{self, Backend},
    settings::Settings,
    style::{self, Appearance, ButtonStyle, Colors},
    titlebar,
    windows::Shortcut,
};

mod composer;
mod details;
mod navigation;
mod picker;
mod sidebar;
mod terminal;
mod thread_actions;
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
    Terminal(terminal::Message),
    ThreadActions(thread_actions::Message),
    Titlebar(titlebar::Message),
    ProjectOpened {
        path: PathBuf,
        result: Result<Project, String>,
    },
    Dismiss,
    Retry,
}

pub(super) enum Action {
    Task(Task<Message>),
    Settings,
    Usage,
    Titlebar(titlebar::Message),
    ToggleFavorite(ModelSelection),
    Retry,
}

#[derive(Default)]
pub(super) struct Workbench {
    sidebar: sidebar::Sidebar,
    picker: Option<picker::Picker>,
    composer: composer::Composer,
    transcript: transcript::Transcript,
    details: details::Details,
    terminal: terminal::Panel,
    history: navigation::History,
    thread_actions: thread_actions::ThreadActions,
    requested: Option<PathBuf>,
    project: Option<Project>,
    thread: Option<String>,
    error: Option<String>,
}

impl Workbench {
    pub(super) fn subscription(
        &self,
        state: &Backend,
        show_details: bool,
    ) -> Subscription<Message> {
        Subscription::batch([
            self.sidebar
                .subscription(&state.workspace)
                .map(Message::Sidebar),
            self.details
                .subscription(show_details)
                .map(Message::Details),
        ])
    }

    pub(super) fn current_path(&self) -> Option<&Path> {
        self.requested
            .as_deref()
            .or_else(|| self.project.as_ref().map(|project| project.root.as_path()))
    }

    pub(super) fn open(&mut self, path: PathBuf, backend: &Backend) -> Task<Message> {
        self.sidebar.dismiss();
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
            self.details
                .sync(None, None, backend.session.as_ref())
                .map(Message::Details),
            self.terminal
                .sync(None, backend.session.as_ref())
                .map(Message::Terminal),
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
            let now = OffsetDateTime::now_utc();
            let active = state
                .workspace
                .threads
                .values()
                .filter(|thread| {
                    !matches!(
                        thread.section(now, false),
                        ThreadSection::Archived | ThreadSection::Snoozed
                    )
                })
                .max_by_key(|thread| thread.activity_at(now));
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
        let terminal_target = self
            .project
            .as_ref()
            .zip(self.composer.thread_id())
            .map(|(project, thread)| (thread, project.root.as_path()));
        Task::batch([
            self.transcript.sync(thread).map(Message::Transcript),
            self.details
                .sync(self.project.as_ref(), thread, state.session.as_ref())
                .map(Message::Details),
            self.terminal
                .sync(terminal_target, state.session.as_ref())
                .map(Message::Terminal),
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
            Shortcut::Details if self.picker.is_none() && self.project.is_some() => {
                return Some(Message::Details(details::Message::Toggle));
            }
            Shortcut::Details => return None,
            Shortcut::Terminal if self.picker.is_none() && self.project.is_some() => {
                return Some(Message::Terminal(terminal::Message::Toggle));
            }
            Shortcut::Terminal => return None,
            Shortcut::ModelPicker | Shortcut::ModelPickerJump(_) | Shortcut::ModelPickerStep(_) => {
                if self.picker.is_some() {
                    return None;
                }
                return self.composer.shortcut(shortcut).map(Message::Composer);
            }
            Shortcut::Escape => return Some(Message::Dismiss),
        };
        Some(Message::Sidebar(sidebar))
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        state: &Backend,
        settings: &Settings,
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
                            Some(project) => {
                                let thread = location
                                    .thread
                                    .filter(|id| state.workspace.threads.contains_key(id));
                                self.activate(project.clone(), thread, state)
                            }
                            None => Task::none(),
                        },
                        None => Task::none(),
                    }
                }
                sidebar::Action::OpenFolder => {
                    self.sidebar.dismiss();
                    self.composer.close_picker();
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
                sidebar::Action::NewThreadForProject(id) => match state.workspace.projects.get(&id)
                {
                    Some(project) => self.select(project.clone(), None, state),
                    None => Task::none(),
                },
                sidebar::Action::InspectBranch(project_id) => {
                    state.session.as_ref().map_or_else(Task::none, |session| {
                        self.thread_actions
                            .inspect_branch(session, project_id)
                            .map(Message::ThreadActions)
                    })
                }
                sidebar::Action::ThreadMutation {
                    thread_id,
                    mutation,
                } => state.session.as_ref().map_or_else(Task::none, |session| {
                    self.thread_actions
                        .mutate(session, thread_id, mutation)
                        .map(Message::ThreadActions)
                }),
                sidebar::Action::RegenerateTitle(thread_id) => {
                    state.session.as_ref().map_or_else(Task::none, |session| {
                        self.thread_actions
                            .regenerate(session, thread_id, settings.title_model.clone())
                            .map(Message::ThreadActions)
                    })
                }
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
            Message::Composer(message) => {
                return self.update_composer(message, state, settings);
            }
            Message::ThreadActions(message) => {
                let leaving = self.thread_actions.update(message);
                if let Some(leaving) = leaving
                    && self.thread.as_deref() == Some(&leaving)
                    && let Some(project) = self.project.clone()
                {
                    let now = OffsetDateTime::now_utc();
                    let next = state
                        .workspace
                        .threads
                        .values()
                        .filter(|thread| thread.project_id == project.id && thread.id != leaving)
                        .filter(|thread| {
                            matches!(
                                thread.section(now, settings.preferences.auto_settle_threads),
                                ThreadSection::Pinned | ThreadSection::Active
                            )
                        })
                        .max_by_key(|thread| thread.activity_at(now))
                        .map(|thread| thread.id.clone());
                    self.select(project, next, state)
                } else {
                    Task::none()
                }
            }
            Message::Dismiss => {
                if !self.sidebar.dismiss() {
                    self.picker = None;
                }
                Task::none()
            }
            Message::Transcript(message) => {
                self.transcript.update(message).map(Message::Transcript)
            }
            Message::Details(message) => self
                .details
                .update(
                    message,
                    settings.preferences.show_details,
                    state.session.as_ref(),
                )
                .map(Message::Details),
            Message::Terminal(message) => {
                if matches!(message, terminal::Message::Toggle) && self.picker.is_some() {
                    return Action::Task(Task::none());
                }
                if matches!(message, terminal::Message::Toggle) {
                    self.composer.close_picker();
                }
                self.terminal
                    .update(
                        message,
                        state.session.as_ref(),
                        settings.preferences.appearance,
                    )
                    .map(Message::Terminal)
            }
            Message::Titlebar(message) => return Action::Titlebar(message),
            Message::ProjectOpened { path, result } if self.requested.as_ref() == Some(&path) => {
                match result {
                    Ok(project) => {
                        let now = OffsetDateTime::now_utc();
                        let thread = state
                            .workspace
                            .threads
                            .values()
                            .filter(|thread| {
                                thread.project_id == project.id
                                    && !matches!(
                                        thread.section(now, false),
                                        ThreadSection::Archived | ThreadSection::Snoozed
                                    )
                            })
                            .max_by_key(|thread| thread.activity_at(now))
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
        self.sidebar.dismiss();
        let mark_read = thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id))
            .filter(|thread| thread.metadata.unread)
            .and_then(|thread| {
                state.session.as_ref().map(|session| {
                    self.thread_actions
                        .mutate(session, thread.id.clone(), ThreadMutation::SetUnread(false))
                        .map(Message::ThreadActions)
                })
            })
            .unwrap_or_else(Task::none);
        self.requested = None;
        self.picker = None;
        self.error = None;
        if self
            .project
            .as_ref()
            .is_some_and(|current| current.id == project.id)
            && self.thread == thread
        {
            return mark_read;
        }
        self.project = Some(project);
        self.thread = thread;
        self.transcript.reset();
        Task::batch([self.sync(state), mark_read])
    }

    fn record_location(&mut self) {
        if let Some(project) = &self.project {
            self.history.visit(navigation::Location {
                project: project.id.clone(),
                thread: self.thread.clone(),
            });
        }
    }

    pub(super) fn show_composer_error(&mut self, error: String) {
        self.composer.show_error(error);
    }

    fn update_composer(
        &mut self,
        message: composer::Message,
        state: &Backend,
        settings: &Settings,
    ) -> Action {
        let thread = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id));
        let context = state.session.as_ref().map(|session| composer::Context {
            session,
            catalog: state.providers.as_ref(),
            thread,
            favorites: &settings.favorite_models,
            title_model: settings.title_model.as_deref(),
        });
        match self.composer.update(message, context) {
            composer::Action::None => Action::Task(Task::none()),
            composer::Action::Task(task) => Action::Task(task.map(Message::Composer)),
            composer::Action::ToggleFavorite(model) => Action::ToggleFavorite(model),
            composer::Action::Sent(thread) => {
                self.thread = Some(thread);
                self.record_location();
                Action::Task(self.sync(state))
            }
        }
    }

    pub(super) fn view<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        width: f32,
        maximized: bool,
    ) -> Element<'a, Message> {
        let preferences = settings.preferences;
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
                    environment: state.session.as_ref().map(|session| session.environment()),
                    auto_settle: preferences.auto_settle_threads,
                    branches: &self.thread_actions.branches,
                    regenerating: &self.thread_actions.regenerating,
                },
                cs,
            )
            .map(Message::Sidebar);
        let header = self.header(
            project,
            thread,
            show_details,
            preferences.appearance,
            maximized,
        );
        let body = if let Some(picker) = &self.picker {
            picker.view(cs).map(Message::Picker)
        } else if project.is_some() {
            self.conversation(
                state,
                settings,
                thread,
                show_details,
                width - self.sidebar.width(),
            )
        } else {
            self.empty(state, cs)
        };
        let content = column![
            header,
            self.thread_actions
                .error(cs)
                .map(|notice| notice.map(Message::ThreadActions)),
            row![sidebar, body].width(Fill).height(Fill),
        ]
        .height(Fill);
        let mut layers = Stack::new().push(content);
        if !maximized {
            layers = layers.push(titlebar::resize_border().map(Message::Titlebar));
        }
        layers.into()
    }

    fn header<'a>(
        &'a self,
        project: Option<&'a Project>,
        thread: Option<&'a Thread>,
        show_details: bool,
        appearance: Appearance,
        maximized: bool,
    ) -> Element<'a, Message> {
        let cs = appearance.colors();
        let brand = self
            .sidebar
            .header(self.history.can_go_back(), self.history.can_go_forward())
            .map(Message::Sidebar);
        let brand = titlebar::drag_region(
            titlebar::brand(brand, self.sidebar.width(), appearance),
            Message::Titlebar,
        );

        let path_name = self
            .current_path()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        let project_name = project.map(|project| project.title.clone()).or(path_name);
        let mut trail = breadcrumb().separator(lucide::SLASH);
        if let Some(project_name) = project_name {
            trail = trail.item(
                row![
                    style::project_icon(&project_name),
                    text(sidebar::short(&project_name, 34))
                        .size(14)
                        .color(cs.muted),
                ]
                .spacing(8)
                .align_y(Center),
            );
        }
        if let Some(thread) = thread {
            trail = trail.page(sidebar::short(&thread.title, 62));
        }
        let trail = titlebar::drag_region(
            container(container(trail).height(23).clip(true))
                .align_y(Center)
                .padding([0, 16])
                .width(Fill)
                .height(Fill),
            Message::Titlebar,
        );
        let mut panels = row![].spacing(4).align_y(Center);
        if self.current_path().is_some() {
            let (label, variant) = if show_details {
                ("Hide thread details (Ctrl+Shift+B)", ButtonStyle::Selected)
            } else {
                ("Show thread details (Ctrl+Shift+B)", ButtonStyle::Quiet)
            };
            let (terminal_label, terminal_style) = if self.terminal.visible() {
                ("Hide terminal (Ctrl+J)", ButtonStyle::Selected)
            } else {
                ("Show terminal (Ctrl+J)", ButtonStyle::Quiet)
            };
            panels = panels
                .push(titlebar::panel_button(
                    lucide::SQUARE_MENU,
                    label,
                    variant,
                    Some(Message::Details(details::Message::Toggle)),
                ))
                .push(titlebar::panel_button(
                    lucide::PANEL_BOTTOM,
                    terminal_label,
                    terminal_style,
                    (project.is_some() && self.picker.is_none())
                        .then_some(Message::Terminal(terminal::Message::Toggle)),
                ))
                .push(titlebar::panel_button(
                    lucide::PANEL_RIGHT,
                    "Preview panel unavailable",
                    ButtonStyle::Quiet,
                    None,
                ));
        }
        row![
            brand,
            trail,
            panels.padding([0, 10]),
            titlebar::window_buttons(maximized).map(Message::Titlebar),
        ]
        .align_y(Center)
        .height(titlebar::HEIGHT)
        .width(Fill)
        .into()
    }

    fn conversation<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        thread: Option<&'a Thread>,
        show_details: bool,
        width: f32,
    ) -> Element<'a, Message> {
        let preferences = settings.preferences;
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
                &settings.favorite_models,
                preferences.send_with_enter,
                chat_width,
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
        let conversation: Element<'_, Message> = if show_details {
            let right = self
                .details
                .view(
                    state.session.as_ref().map(|session| session.environment()),
                    thread,
                    cs,
                )
                .map(Message::Details);
            let right = container(right).padding(DETAILS_INSET);
            stack![chat, right.align_right(Fill)].height(Fill).into()
        } else {
            chat.into()
        };
        if self.terminal.visible() {
            resizable(
                conversation,
                self.terminal
                    .view(preferences.appearance)
                    .map(Message::Terminal),
            )
            .axis(Axis::Vertical)
            .ratio(self.terminal.split())
            .limits(0.38, 0.78)
            .grip(true)
            .on_resize(|ratio| Message::Terminal(terminal::Message::Split(ratio)))
            .into()
        } else {
            conversation
        }
    }

    fn execution_context(&self, width: f32, cs: Colors) -> Element<'_, Message> {
        let mut context = row![
            lucide::MONITOR.sized(13).color(cs.muted),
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
                .push(lucide::GIT_BRANCH.sized(13).color(cs.muted))
                .push(text(sidebar::short(branch, 18)).size(11).color(cs.muted));
        }
        context
            .push(Space::new().width(Fill))
            .push(text("Workspace access").size(11).color(cs.muted))
            .padding([0, 5])
            .into()
    }

    fn empty<'a>(&'a self, state: &'a Backend, cs: Colors) -> Element<'a, Message> {
        let mut info = empty("Open a workspace").icon(lucide::BOX);
        if let Some(error) = self.error.as_deref().or(state.error.as_deref()) {
            info = info.extra(text(error).size(14).color(cs.danger));
            if state.error.is_some() {
                info = info.content(
                    style::control("Retry", ButtonStyle::Primary).on_press(Message::Retry),
                );
            }
        } else if self.requested.is_some() {
            info = info.description("Opening workspace…");
        } else {
            info = info.content(
                style::control("Open folder", ButtonStyle::Primary)
                    .on_press(Message::Sidebar(sidebar::Message::OpenFolder)),
            );
        }
        container(info).center(Fill).into()
    }
}
