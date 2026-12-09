use std::path::{Path, PathBuf};

use ice::orchestration::{
    ModelSelection, Project, Thread, ThreadMutation, ThreadSection, Workspace,
};
use ice_code_server::local::Session;
use ice_ui::breadcrumb::breadcrumb;
use iced::{
    Center, Element, Fill, Padding, Size as Viewport, Subscription, Task,
    widget::{Space, Stack, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    icon::lucide,
    resizable::{Axis, resizable},
    separator::separator,
};
use time::OffsetDateTime;

use super::{
    backend::{self, Backend},
    i18n,
    settings::{self, Settings},
    style::{self, Appearance, ButtonStyle, Colors},
    titlebar,
    usage::{self, Usage},
    windows::Shortcut,
};

#[cfg(windows)]
pub(in crate::app) mod accessible;
mod agents;
mod checkout_watch;
mod composer;
mod details;
use super::style::ellipsized;
mod file_actions;
pub(in crate::app) mod gallery;
mod home;
#[cfg(test)]
mod interaction_tests;
mod navigation;
mod notifications;
mod picker;
pub(super) mod remote;
mod right_panel;
mod search;
pub(super) mod sidebar;
mod terminal;
mod thread_actions;
mod transcript;

pub(super) use right_panel::{SavedPanel, Surface};

const CONTENT_GUTTER: f32 = style::TEXT_SIZE as f32 * 1.2;
const DETAILS_INSET: f32 = style::TEXT_SIZE as f32 * 0.8;
const DETAILS_RIGHT_INSET: f32 = DETAILS_INSET + titlebar::RESIZE_BORDER;
const DETAILS_GAP: f32 = style::TEXT_SIZE as f32 * 1.8;

#[derive(Clone, Debug)]
pub(super) enum Message {
    Sidebar(sidebar::Message),
    Home(home::Message),
    Search(search::Event),
    RemoteSearch(
        String,
        Result<std::collections::BTreeMap<String, search::Hit>, String>,
    ),
    Picker(picker::Message),
    Composer(composer::Message),
    Gallery(gallery::Event),
    Transcript(transcript::Message),
    Agents(agents::Message),
    Details(details::Message),
    CheckoutWatchReady,
    CheckoutChanged(PathBuf),
    RightPanel(right_panel::Message),
    Terminal(terminal::Message),
    ThreadActions(thread_actions::Message),
    Titlebar(titlebar::Message),
    Usage(usage::Message),
    Settings(settings::Message),
    ProjectOpened {
        path: PathBuf,
        result: Result<Box<Project>, String>,
    },
    FileOpened(Result<(), String>),
    DismissNotification(u64),
    Dismiss,
}

pub(super) enum Action {
    Task(Task<Message>),
    Settings(settings::Action),
    Titlebar(titlebar::Message),
    ToggleFavorite(ModelSelection),
    Retry,
}

#[derive(Default)]
pub(super) struct Workbench {
    sidebar: sidebar::Sidebar,
    search: search::Search,
    picker: Option<picker::Picker>,
    composer: composer::Composer,
    gallery: Option<gallery::Gallery>,
    transcript: transcript::Transcript,
    agents: agents::Agents,
    details: details::Details,
    right_panel: right_panel::Panel,
    terminal: terminal::Panel,
    history: navigation::History,
    thread_actions: thread_actions::ThreadActions,
    notifications: notifications::Notifications,
    usage: Usage,
    requested: Option<PathBuf>,
    requested_create: bool,
    project: Option<Project>,
    thread: Option<String>,
    home: bool,
    error: Option<String>,
}

impl Workbench {
    pub(super) fn set_modifiers(&mut self, modifiers: iced::keyboard::Modifiers) {
        self.composer.command_modifier = modifiers.command();
        self.sidebar
            .hold_jump_modifier(modifiers == iced::keyboard::Modifiers::COMMAND);
    }

    pub(super) fn restore(&mut self, settings: &Settings) {
        self.right_panel.restore(settings.right_panel_tabs());
        self.usage.restore(settings.usage_preferences().clone());
        self.usage.restore_prices(settings.usage_config());
    }

    pub(super) fn saved_right_panel(&self, workspace: &Workspace) -> Vec<SavedPanel> {
        self.right_panel.saved(workspace)
    }

    pub(super) fn subscription(
        &self,
        state: &Backend,
        show_details: bool,
    ) -> Subscription<Message> {
        Subscription::batch([
            self.sidebar
                .subscription(&state.workspace)
                .map(Message::Sidebar),
            if state.session.is_some()
                && (self.details.visible(show_details) || self.right_panel.diff_visible())
            {
                self.checkout_path(state)
                    .map_or_else(Subscription::none, |path| {
                        Subscription::run_with(path.to_owned(), |path| {
                            checkout_watch::changes(path)
                        })
                    })
            } else {
                Subscription::none()
            },
        ])
    }

    fn checkout_path<'a>(&'a self, state: &'a Backend) -> Option<&'a Path> {
        let thread = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id));
        conversation_directory(self.project.as_ref(), thread)
    }

    pub(super) fn current_path(&self) -> Option<&Path> {
        self.requested
            .as_deref()
            .or_else(|| self.project.as_ref().map(|project| project.root.as_path()))
    }

    pub(super) fn open(&mut self, path: PathBuf, backend: &Backend) -> Task<Message> {
        self.open_with_create(path, false, backend)
    }

    fn open_with_create(
        &mut self,
        path: PathBuf,
        create: bool,
        backend: &Backend,
    ) -> Task<Message> {
        self.sidebar.dismiss();
        if self.current_path() == Some(path.as_path()) && self.project.is_some() {
            self.picker = None;
            return Task::none();
        }
        self.home = false;
        self.project = None;
        self.thread = None;
        self.requested = Some(path);
        self.requested_create = create;
        self.picker = None;
        self.error = None;
        self.composer.select(None, None);
        self.transcript.reset();
        self.agents.reset();
        Task::batch([
            self.details
                .sync(None, None, backend.session.as_ref())
                .map(Message::Details),
            self.terminal
                .sync(None, backend.session.as_ref())
                .map(Message::Terminal),
            self.right_panel
                .sync(None, backend.session.as_ref(), &backend.workspace)
                .map(Message::RightPanel),
            self.connect(backend),
        ])
    }

    pub(super) fn connect(&self, state: &Backend) -> Task<Message> {
        let usage = if self.usage.is_open() && state.session.is_some() {
            Task::done(Message::Usage(usage::Message::Refresh))
        } else {
            Task::none()
        };
        let (Some(path), Some(session)) = (self.requested.clone(), state.session.clone()) else {
            return usage;
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        let lookup = path.clone();
        let create = self.requested_create;
        Task::batch([
            usage,
            Task::perform(
                backend::blocking(move || {
                    session
                        .open_or_create_project(&lookup, &cwd, create)
                        .map(Box::new)
                }),
                move |result| Message::ProjectOpened { path, result },
            ),
        ])
    }

    pub(super) fn sync(&mut self, state: &Backend) -> Task<Message> {
        if let Some(project) = &self.project
            && let Some(updated) = state.workspace.projects.get(&project.id)
        {
            self.project = Some(updated.clone());
        }
        if self.project.is_none() && self.requested.is_none() && !self.home {
            let now = OffsetDateTime::now_utc();
            let active = state
                .workspace
                .threads
                .values()
                .filter(|thread| {
                    state.workspace.projects.contains_key(&thread.project_id)
                        && !thread.is_side_chat()
                        && !thread.is_subagent()
                        && !matches!(
                            thread.section(now, false),
                            ThreadSection::Archived | ThreadSection::Snoozed
                        )
                })
                .max_by_key(|thread| thread.activity_at(now));
            self.project = active
                .and_then(|thread| state.workspace.projects.get(&thread.project_id))
                .or_else(|| sidebar::recent_project(&state.workspace, now, None))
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
        self.composer.sync(thread, &state.workspace);
        if state.remote.is_some() {
            return self.transcript.sync_remote(thread).map(Message::Transcript);
        }
        let terminal_target =
            self.project
                .as_ref()
                .zip(self.composer.thread_id())
                .map(|(project, id)| {
                    let path = thread
                        .and_then(|thread| thread.metadata.worktree_path.as_deref())
                        .unwrap_or(&project.root);
                    (id, path)
                });
        let surface_target = self
            .project
            .as_ref()
            .zip(self.composer.thread_id())
            .map(|(project, thread)| (project.id.as_str(), thread));
        self.usage.sync_providers(state.providers.as_ref());
        Task::batch([
            self.usage
                .sync_source_scope(
                    state
                        .workspace
                        .environment_preferences
                        .include_other_provider_usage,
                    state.session.as_ref(),
                )
                .map(Message::Usage),
            self.transcript
                .sync(
                    thread,
                    conversation_directory(self.project.as_ref(), thread),
                    state.session.as_ref().map(|s| s.data_directory()),
                )
                .map(Message::Transcript),
            self.details
                .sync(self.project.as_ref(), thread, state.session.as_ref())
                .map(Message::Details),
            self.terminal
                .sync(terminal_target, state.session.as_ref())
                .map(Message::Terminal),
            self.right_panel
                .sync(surface_target, state.session.as_ref(), &state.workspace)
                .map(Message::RightPanel),
        ])
    }

    pub(super) fn find_bar_open(&self) -> bool {
        matches!(self.search, search::Search::Find { .. })
    }

    pub(super) fn palette_open(&self) -> bool {
        self.search.is_palette()
    }

    pub(super) fn usage_open(&self) -> bool {
        self.usage.is_open()
    }

    pub(super) fn shortcut(
        &self,
        shortcut: Shortcut,
        state: &Backend,
        settings: &Settings,
    ) -> Option<Message> {
        if self.usage.is_open() {
            return self.usage.shortcut(shortcut).map(Message::Usage);
        }
        if let Some(picker) = &self.picker {
            return match shortcut {
                Shortcut::Escape if !picker.is_busy() => {
                    Some(Message::Picker(picker::Message::Cancel))
                }
                _ => None,
            };
        }
        let sidebar = match shortcut {
            Shortcut::Find
                if self.thread.is_some() && !self.agents.active() && self.picker.is_none() =>
            {
                return Some(Message::Search(search::Event::Find));
            }
            Shortcut::Find => return None,
            Shortcut::Palette if matches!(self.search, search::Search::Palette(_)) => {
                return Some(Message::Search(search::Event::Close));
            }
            Shortcut::FilePicker if matches!(self.search, search::Search::Files(_)) => {
                return Some(Message::Search(search::Event::Close));
            }
            Shortcut::FilePicker => return Some(Message::Search(search::Event::Files)),
            Shortcut::Palette => return Some(Message::Search(search::Event::Palette)),
            Shortcut::Search => sidebar::Message::FocusSearch,
            Shortcut::Sidebar => sidebar::Message::Toggle,
            Shortcut::NewThread => sidebar::Message::NewThread,
            Shortcut::OpenFolder => sidebar::Message::OpenFolder,
            Shortcut::Settings => sidebar::Message::Settings,
            Shortcut::Usage => sidebar::Message::Usage,
            Shortcut::Back => sidebar::Message::Back,
            Shortcut::Forward => sidebar::Message::Forward,
            Shortcut::PreviousThread => self
                .sidebar
                .step_thread(false, &self.sidebar_view(state, settings))?,
            Shortcut::NextThread => self
                .sidebar
                .step_thread(true, &self.sidebar_view(state, settings))?,
            Shortcut::RightPanel if self.picker.is_none() && self.project.is_some() => {
                return Some(Message::RightPanel(right_panel::Message::Toggle));
            }
            Shortcut::RightPanel => return None,
            Shortcut::RightPanelExpand
                if self.picker.is_none()
                    && self.project.is_some()
                    && self.right_panel.layout() != right_panel::Layout::Closed =>
            {
                return Some(Message::RightPanel(right_panel::Message::Expand));
            }
            Shortcut::RightPanelExpand => return None,
            Shortcut::Diff if self.picker.is_none() && self.project.is_some() => {
                if self.right_panel.diff_visible() {
                    return Some(Message::RightPanel(right_panel::Message::Toggle));
                }
                return self
                    .right_panel_availability(state)
                    .git
                    .then_some(Message::RightPanel(right_panel::Message::Open(
                        Surface::Diff,
                    )));
            }
            Shortcut::Diff => return None,
            Shortcut::Details if self.picker.is_none() && self.project.is_some() => {
                return Some(Message::Details(details::Message::Toggle));
            }
            Shortcut::Details => return None,
            Shortcut::Terminal if self.picker.is_none() && self.project.is_some() => {
                return Some(Message::Terminal(terminal::Message::Toggle));
            }
            Shortcut::Terminal => return None,
            Shortcut::Surface(surface)
                if self.right_panel.layout() != right_panel::Layout::Closed
                    && self.right_panel.active().is_none()
                    && self.right_panel_availability(state).allows(surface) =>
            {
                return Some(Message::RightPanel(right_panel::Message::Open(surface)));
            }
            Shortcut::Surface(_) => return None,
            Shortcut::NumberedJump(index) if self.can_jump() => self
                .sidebar
                .jump(index, &self.sidebar_view(state, settings))?,
            Shortcut::ModelPicker | Shortcut::NumberedJump(_) | Shortcut::ModelPickerStep(_) => {
                if self.picker.is_some() || self.agents.active() {
                    return None;
                }
                return self.composer.shortcut(shortcut).map(Message::Composer);
            }
            Shortcut::Escape => return Some(Message::Dismiss),
            Shortcut::UsageMetric(_) | Shortcut::UsagePeriod(_) => return None,
        };
        Some(Message::Sidebar(sidebar))
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        state: &Backend,
        settings: &mut Settings,
    ) -> Action {
        let (appearance, cs) = settings
            .preferences
            .appearance
            .environment(&state.workspace.themes, settings.system_theme);
        self.update_with_colors(message, state, settings, appearance, cs)
    }

    pub(super) fn update_with_colors(
        &mut self,
        message: Message,
        state: &Backend,
        settings: &mut Settings,
        appearance: Appearance,
        cs: Colors,
    ) -> Action {
        let old_layout = self.right_panel.layout();
        let resized = matches!(
            message,
            Message::RightPanel(right_panel::Message::Resize(_))
        );
        let task = match message {
            Message::Gallery(event) => self.update_gallery(event),
            Message::Settings(message) => {
                let before = settings.preferences.show_details;
                let provider_saved = matches!(
                    &message,
                    settings::Message::Provider(settings::providers::Message::Saved(
                        Some(_),
                        Ok(())
                    ))
                );
                let action = settings.update(message);
                if before != settings.preferences.show_details {
                    self.details.use_preference();
                }
                if provider_saved {
                    return Action::Task(
                        self.usage
                            .reload_sources(state.session.as_ref())
                            .map(Message::Usage),
                    );
                }
                return Action::Settings(action);
            }
            Message::RemoteSearch(..) => Task::none(),
            Message::Search(search::Event::Choose(action)) => {
                self.search = search::Search::Closed;
                return Action::Task(Task::done(Message::Sidebar(action)));
            }
            Message::Search(search::Event::OpenFile(path)) => {
                if matches!(self.search, search::Search::Files(_))
                    && let Some(session) = &state.session
                {
                    self.search = search::Search::Closed;
                    self.right_panel
                        .show_project_file(session, path.into())
                        .map(Message::RightPanel)
                } else {
                    Task::none()
                }
            }
            Message::Search(event) => self.search.update(
                event,
                self.project.as_ref(),
                state.remote.is_some(),
                self.thread
                    .as_ref()
                    .and_then(|id| state.workspace.threads.get(id)),
            ),
            Message::Home(message) => match message {
                home::Message::OpenPicker(source) => {
                    self.open_picker(Some(source), state, settings)
                }
                home::Message::SelectProject(id) => match state.workspace.projects.get(&id) {
                    Some(project) => self.select(project.clone(), None, state),
                    None => Task::none(),
                },
                home::Message::SelectThread(id) => match state
                    .workspace
                    .threads
                    .get(&id)
                    .and_then(|thread| state.workspace.projects.get(&thread.project_id))
                {
                    Some(project) => self.select(project.clone(), Some(id), state),
                    None => Task::none(),
                },
                home::Message::ConfigureProviders => {
                    self.composer.close_picker();
                    settings.show_providers();
                    Task::none()
                }
                home::Message::Retry => return Action::Retry,
            },
            Message::Sidebar(sidebar::Message::Match(id, message)) => {
                let select = self.open_thread_from_settings(id, state);
                select.chain(Task::done(Message::Transcript(transcript::Message::Jump(
                    message,
                ))))
            }
            Message::Sidebar(message) => match self.sidebar.update(message) {
                sidebar::Action::Update(command) => {
                    return Action::Settings(settings::Action::DesktopUpdate(command));
                }
                sidebar::Action::Settings => {
                    self.composer.close_picker();
                    settings.show(None);
                    Task::none()
                }
                sidebar::Action::ProjectSettings(id) => {
                    if let Some(project) = state.workspace.projects.get(&id) {
                        self.composer.close_picker();
                        settings.show(Some(project));
                    }
                    Task::none()
                }
                sidebar::Action::Usage => {
                    self.composer.close_picker();
                    self.usage.sync_providers(state.providers.as_ref());
                    self.usage.show(state.session.as_ref()).map(Message::Usage)
                }
                sidebar::Action::Task(task) => task.map(Message::Sidebar),
                sidebar::Action::History { forward } => match self.history.step(forward) {
                    Some(navigation::Location::Home) => self.show_home(state),
                    Some(navigation::Location::Workspace { project, thread }) => {
                        match state.workspace.projects.get(&project) {
                            Some(project) => {
                                let thread =
                                    thread.filter(|id| state.workspace.threads.contains_key(id));
                                self.activate(project.clone(), thread, state)
                            }
                            None => Task::none(),
                        }
                    }
                    None => Task::none(),
                },
                sidebar::Action::Home => self.go_home(state),
                sidebar::Action::OpenFolder => self.open_picker(None, state, settings),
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
                sidebar::Action::DiscardDraft {
                    project_id,
                    draft_id,
                } => {
                    if self.composer.discard_draft(project_id, &draft_id) {
                        self.sync(state)
                    } else {
                        Task::none()
                    }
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
                    if state.session.is_some() || state.remote.is_some() {
                        self.thread_actions
                            .regenerate(state, thread_id, settings.title_model.clone())
                            .map(Message::ThreadActions)
                    } else {
                        self.notifications
                            .show_warning_message(i18n::workbench().connect_workspace_regenerate);
                        Task::none()
                    }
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
                match picker.update(message, state.session.as_ref()) {
                    picker::Action::None => Task::none(),
                    picker::Action::Task(task) => task.map(Message::Picker),
                    picker::Action::Open { path, create } => {
                        self.open_with_create(path, create, state)
                    }
                    picker::Action::Prepared(project) => self.select(*project, None, state),
                    picker::Action::Cancel => {
                        self.picker = None;
                        Task::none()
                    }
                }
            }
            Message::Composer(message) => {
                return self.update_composer(message, state, settings);
            }
            Message::ThreadActions(message) => match self.thread_actions.update(message) {
                Some(thread_actions::Action::OpenFork { source, target })
                    if self.thread.as_deref() == Some(&source)
                        && !self.agents.active()
                        && self.picker.is_none() =>
                {
                    self.project.clone().map_or_else(Task::none, |project| {
                        self.select(project, Some(target), state)
                    })
                }
                Some(thread_actions::Action::Leave(leaving))
                    if self.thread.as_deref() == Some(&leaving) =>
                {
                    let Some(project) = self.project.clone() else {
                        return Action::Task(Task::none());
                    };
                    let now = OffsetDateTime::now_utc();
                    let next = state
                        .workspace
                        .threads
                        .values()
                        .filter(|thread| {
                            !thread.is_side_chat()
                                && !thread.is_subagent()
                                && thread.project_id == project.id
                                && thread.id != leaving
                        })
                        .filter(|thread| {
                            matches!(
                                thread.section(now, settings.preferences.auto_settle_threads),
                                ThreadSection::Pinned | ThreadSection::Active
                            )
                        })
                        .max_by_key(|thread| thread.activity_at(now))
                        .map(|thread| thread.id.clone());
                    let project = if next.is_none() {
                        sidebar::recent_project(&state.workspace, now, Some(&leaving))
                            .cloned()
                            .unwrap_or(project)
                    } else {
                        project
                    };
                    self.select(project, next, state)
                }
                Some(thread_actions::Action::Failed { title, detail }) => {
                    self.notifications.show_error_message(title, detail);
                    Task::none()
                }
                Some(thread_actions::Action::TitleRegenerated) => {
                    self.notifications
                        .show_information_message(i18n::workbench().title_regenerated);
                    Task::none()
                }
                _ => Task::none(),
            },
            Message::Usage(message) => {
                let task = self
                    .usage
                    .update(message, state.session.as_ref())
                    .map(Message::Usage);
                settings.save_usage_preferences(self.usage.preferences());
                if let Some(error) = settings.take_error() {
                    self.show_settings_error(error);
                }
                task
            }
            Message::Dismiss if self.picker.is_some() => {
                if self.picker.as_ref().is_some_and(|picker| !picker.is_busy()) {
                    self.picker = None;
                }
                Task::none()
            }
            Message::Dismiss if !matches!(self.search, search::Search::Closed) => {
                self.search = search::Search::Closed;
                Task::none()
            }
            Message::Dismiss => {
                if !self.sidebar.dismiss() && !self.agents.dismiss() {
                    self.transcript.dismiss();
                }
                Task::none()
            }
            Message::DismissNotification(id) => {
                self.notifications.dismiss(id);
                Task::none()
            }
            Message::Transcript(transcript::Message::Inspect(selection)) => {
                self.open_gallery(selection, false)
            }
            Message::Agents(agents::Message::Transcript(transcript::Message::Inspect(
                selection,
            ))) => self.open_gallery(selection, true),
            Message::FileOpened(result) => {
                if let Err(error) = result {
                    self.notifications
                        .show_error_message(i18n::workbench().could_not_open_file, error);
                }
                Task::none()
            }
            Message::Transcript(transcript::Message::OpenVisualization(document))
            | Message::Agents(agents::Message::Transcript(
                transcript::Message::OpenVisualization(document),
            )) => Task::perform(
                crate::app::backend::blocking(move || document.open()),
                Message::FileOpened,
            ),
            Message::Transcript(transcript::Message::OpenFileInEditor(link))
            | Message::Agents(agents::Message::Transcript(
                transcript::Message::OpenFileInEditor(link),
            )) => self.open_file_in_editor(link),
            Message::Transcript(transcript::Message::RevealFile(path))
            | Message::Agents(agents::Message::Transcript(transcript::Message::RevealFile(path))) => {
                Task::perform(file_actions::Open::Reveal.run(path), Message::FileOpened)
            }
            Message::Transcript(transcript::Message::OpenLink(link))
            | Message::Agents(agents::Message::Transcript(transcript::Message::OpenLink(link))) => {
                self.open_transcript_link(&link, state, settings.preferences.pull_requests_in_app)
            }
            Message::Transcript(transcript::Message::OpenThread(id))
            | Message::Agents(agents::Message::Transcript(transcript::Message::OpenThread(id))) => {
                self.open_thread_by_id(id, state)
            }
            Message::Transcript(transcript::Message::Fork { thread_id, run_id }) => {
                if self.thread.as_deref() == Some(&thread_id)
                    && let Some(session) = state.session.as_ref()
                {
                    self.thread_actions
                        .fork(session, thread_id, run_id)
                        .map(Message::ThreadActions)
                } else {
                    Task::none()
                }
            }
            Message::Transcript(message) => {
                let thread = self
                    .thread
                    .as_ref()
                    .and_then(|id| state.workspace.threads.get(id));
                self.transcript
                    .update(message, thread, state.session.as_ref())
                    .map(Message::Transcript)
            }
            Message::Agents(message) => {
                let returning = self.agents.active()
                    && matches!(&message, agents::Message::Open(path) if path.is_empty());
                if matches!(&message, agents::Message::Toggle | agents::Message::Open(_)) {
                    self.sidebar.dismiss();
                    self.composer.close_picker();
                }
                let parent = self
                    .thread
                    .as_ref()
                    .and_then(|id| state.workspace.threads.get(id));
                let agent = self
                    .agents
                    .update(
                        message,
                        parent,
                        state.session.as_ref(),
                        conversation_directory(self.project.as_ref(), parent),
                        state.remote.as_ref(),
                    )
                    .map(Message::Agents);
                if returning {
                    Task::batch([agent, self.transcript.resume().map(Message::Transcript)])
                } else {
                    agent
                }
            }
            Message::Details(details::Message::Agents(details::agents::Message::Select(id))) => {
                let parent = self
                    .thread
                    .as_ref()
                    .and_then(|id| state.workspace.threads.get(id));
                let choices = self.details.known_agents(parent);
                let path = agents::path_to(&id, &choices);
                if path.is_empty() {
                    Task::none()
                } else {
                    self.agents
                        .update(
                            agents::Message::Open(path),
                            parent,
                            state.session.as_ref(),
                            conversation_directory(self.project.as_ref(), parent),
                            state.remote.as_ref(),
                        )
                        .map(Message::Agents)
                }
            }
            Message::CheckoutWatchReady => Task::none(),
            Message::CheckoutChanged(path) => {
                if self.checkout_path(state) == Some(path.as_path()) {
                    let details = if self.details.visible(settings.preferences.show_details) {
                        self.details.refresh().map(Message::Details)
                    } else {
                        Task::none()
                    };
                    Task::batch([
                        details,
                        self.right_panel
                            .refresh_diff(state.session.as_ref())
                            .map(Message::RightPanel),
                    ])
                } else {
                    Task::none()
                }
            }
            Message::Details(details::Message::OpenDiff) => self.update_right_panel(
                right_panel::Message::Open(Surface::Diff),
                state,
                appearance,
                cs,
            ),
            Message::Details(message) => self
                .details
                .update(
                    message,
                    settings.preferences.show_details,
                    state.session.as_ref(),
                )
                .map(Message::Details),
            Message::RightPanel(message) => {
                if let Some(path) = self.right_panel.chat_mention(&message) {
                    self.composer.append_file(path).map(Message::Composer)
                } else {
                    self.update_right_panel(message, state, appearance, cs)
                }
            }
            Message::Terminal(message) => {
                if matches!(message, terminal::Message::Toggle) && self.picker.is_some() {
                    return Action::Task(Task::none());
                }
                if matches!(message, terminal::Message::Toggle) {
                    self.composer.close_picker();
                }
                let previous_dock = self.terminal.dock();
                let task = self
                    .terminal
                    .update(message, state.session.as_ref(), appearance, cs)
                    .map(Message::Terminal);
                if previous_dock == Some(terminal::Dock::Right)
                    && self.terminal.dock() != Some(terminal::Dock::Right)
                {
                    let (panel, _) = self.right_panel.close(
                        Surface::Terminal,
                        state.session.as_ref(),
                        &state.workspace,
                    );
                    Task::batch([task, panel.map(Message::RightPanel)])
                } else {
                    task
                }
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
                                !thread.is_side_chat()
                                    && !thread.is_subagent()
                                    && thread.project_id == project.id
                                    && !matches!(
                                        thread.section(now, false),
                                        ThreadSection::Archived | ThreadSection::Snoozed
                                    )
                            })
                            .max_by_key(|thread| thread.activity_at(now))
                            .map(|thread| thread.id.clone());
                        self.select(*project, thread, state)
                    }
                    Err(error) => {
                        self.error = Some(error);
                        Task::none()
                    }
                }
            }
            Message::ProjectOpened { .. } => Task::none(),
        };
        if (old_layout != self.right_panel.layout() || resized)
            && self.right_panel.layout() != right_panel::Layout::Expanded
        {
            return Action::Task(Task::batch([
                task,
                self.transcript.resume().map(Message::Transcript),
            ]));
        }
        Action::Task(task)
    }

    fn open_picker(
        &mut self,
        source: Option<picker::Source>,
        state: &Backend,
        settings: &Settings,
    ) -> Task<Message> {
        self.sidebar.dismiss();
        self.composer.close_picker();
        self.search = search::Search::Closed;
        let cwd = std::env::current_dir().unwrap_or_default();
        let base_dir = settings.default_projects_dir.as_deref();
        let (picker, task) = match (&state.remote, source) {
            (Some(remote), _) => picker::Picker::remote(remote.clone()),
            (None, Some(source)) => picker::Picker::with_source(base_dir, cwd, source),
            (None, None) => picker::Picker::sources(base_dir, cwd),
        };
        self.picker = Some(picker);
        task.map(Message::Picker)
    }

    fn go_home(&mut self, state: &Backend) -> Task<Message> {
        self.history.visit(navigation::Location::Home);
        self.show_home(state)
    }

    fn show_home(&mut self, state: &Backend) -> Task<Message> {
        self.sidebar.dismiss();
        self.composer.close_picker();
        self.home = true;
        self.project = None;
        self.thread = None;
        self.requested = None;
        self.requested_create = false;
        self.picker = None;
        self.error = None;
        self.search = search::Search::Closed;
        self.agents.reset();
        self.composer.select(None, None);
        self.transcript.reset();
        Task::batch([
            self.details
                .sync(None, None, state.session.as_ref())
                .map(Message::Details),
            self.terminal
                .sync(None, state.session.as_ref())
                .map(Message::Terminal),
            self.right_panel
                .sync(None, state.session.as_ref(), &state.workspace)
                .map(Message::RightPanel),
        ])
    }

    fn select(
        &mut self,
        project: Project,
        thread: Option<String>,
        state: &Backend,
    ) -> Task<Message> {
        self.history.visit(navigation::Location::Workspace {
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
        self.home = false;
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
        self.requested_create = false;
        self.picker = None;
        self.error = None;
        let focus = if thread.is_none() {
            self.composer.focus().map(Message::Composer)
        } else {
            Task::none()
        };
        let agent_was_active = self.agents.active();
        self.agents.reset();
        if self
            .project
            .as_ref()
            .is_some_and(|current| current.id == project.id)
            && self.thread == thread
        {
            return if agent_was_active {
                Task::batch([self.sync(state), focus, mark_read])
            } else {
                Task::batch([focus, mark_read])
            };
        }
        self.search = search::Search::Closed;
        self.project = Some(project);
        self.thread = thread;
        self.transcript.reset();
        Task::batch([self.sync(state), focus, mark_read])
    }

    fn record_location(&mut self) {
        if self.home {
            self.history.visit(navigation::Location::Home);
        } else if let Some(project) = &self.project {
            self.history.visit(navigation::Location::Workspace {
                project: project.id.clone(),
                thread: self.thread.clone(),
            });
        }
    }

    pub(super) fn open_thread_from_settings(
        &mut self,
        id: String,
        state: &Backend,
    ) -> Task<Message> {
        let project = state
            .workspace
            .threads
            .get(&id)
            .and_then(|thread| state.workspace.projects.get(&thread.project_id));
        if let Some(project) = project {
            self.select(project.clone(), Some(id), state)
        } else {
            self.show_settings_error(i18n::workbench().archived_thread_unavailable.into());
            Task::none()
        }
    }

    pub(super) fn mutate_thread_from_settings(
        &mut self,
        id: String,
        mutation: ThreadMutation,
        state: &Backend,
    ) -> Task<Message> {
        if let Some(session) = &state.session {
            self.thread_actions
                .mutate(session, id, mutation)
                .map(Message::ThreadActions)
        } else {
            self.show_settings_error(i18n::updates().local_service_unavailable.into());
            Task::none()
        }
    }

    pub(super) fn show_settings_error(&mut self, error: String) {
        self.notifications
            .show_error_message(i18n::workbench().settings_title, error);
    }

    pub(super) fn language_changed(
        &mut self,
        id: &'static str,
        session: Option<&Session>,
    ) -> Task<Message> {
        self.right_panel
            .language_changed(id, session)
            .map(Message::RightPanel)
    }

    pub(super) fn notify_completed_turns(&mut self, threads: &[String]) {
        let locale = i18n::current();
        for title in threads {
            self.notifications
                .show_information_message(&locale.turn_completed_notice(title));
        }
    }

    fn update_right_panel(
        &mut self,
        message: right_panel::Message,
        state: &Backend,
        appearance: Appearance,
        cs: Colors,
    ) -> Task<Message> {
        if matches!(
            message,
            right_panel::Message::Open(_) | right_panel::Message::Select(_)
        ) {
            self.composer.close_picker();
        }
        let (panel, terminal) =
            self.right_panel
                .update(message, state.session.as_ref(), &state.workspace);
        let dock = self.terminal.dock();
        let right = Some(terminal::Dock::Right);
        let action = match terminal {
            Some(right_panel::TerminalAction::Show) if dock != right => {
                Some(terminal::Message::OpenRight)
            }
            Some(right_panel::TerminalAction::Hide) if dock == right => {
                Some(terminal::Message::Hide)
            }
            _ => None,
        };
        let terminal = action.map_or_else(Task::none, |message| {
            self.terminal
                .update(message, state.session.as_ref(), appearance, cs)
                .map(Message::Terminal)
        });
        Task::batch([panel.map(Message::RightPanel), terminal])
    }

    fn open_file_in_editor(&mut self, link: file_actions::Link) -> Task<Message> {
        let wt = i18n::workbench();
        let Some(editor) = self.details.preferred_editor().cloned() else {
            self.notifications
                .show_error_message(wt.could_not_open_file, wt.no_supported_editor.into());
            return Task::none();
        };
        Task::perform(
            backend::blocking(move || editor.open_at(&link.absolute, &link.position)),
            Message::FileOpened,
        )
    }

    fn open_thread_by_id(&mut self, id: String, state: &Backend) -> Task<Message> {
        let Some(project) = state
            .workspace
            .threads
            .get(&id)
            .and_then(|thread| state.workspace.projects.get(&thread.project_id))
        else {
            return Task::none();
        };
        self.select(project.clone(), Some(id), state)
    }

    fn open_thread_reference(
        &mut self,
        env_id: Option<&str>,
        target_id: String,
        state: &Backend,
    ) -> Task<Message> {
        let local_env = state
            .session
            .as_ref()
            .map(|session| session.environment().id.to_string());
        if let Some(other) = env_id
            && local_env.as_deref().is_some_and(|local| local != other)
        {
            let locale = i18n::current();
            self.notifications.show_error_message(
                locale.workbench().thread_in_another_environment,
                locale.thread_in_another_environment_detail(&target_id, other),
            );
            return Task::none();
        }
        if state.workspace.threads.contains_key(&target_id) {
            return self.open_thread_by_id(target_id, state);
        }
        Task::none()
    }

    fn open_transcript_link(
        &mut self,
        link: &str,
        state: &Backend,
        in_app_pull_requests: bool,
    ) -> Task<Message> {
        if let Some((env_id, target_id)) = ice::environment::parse_thread_reference(link) {
            return self.open_thread_reference(env_id.as_deref(), target_id, state);
        }
        let parsed = url::Url::parse(link);
        if let Ok(url) = &parsed
            && matches!(url.scheme(), "https" | "http")
        {
            if in_app_pull_requests
                && let Some(session) = &state.session
                && let Some(task) = self.right_panel.show_pull_request_link(session, url)
            {
                return task.map(Message::RightPanel);
            }
            if let Err(error) = open::that_detached(url.as_str()) {
                self.notifications
                    .show_error_message(i18n::workbench().could_not_open_link, error.to_string());
            }
            return Task::none();
        }
        let (Some(project), Some(session)) = (&self.project, &state.session) else {
            return Task::none();
        };
        let checkout = self.checkout_path(state);
        let Some(target) = file_actions::Link::resolve(link, checkout.unwrap_or(&project.root))
        else {
            return Task::none();
        };
        let Some(path) = target.relative else {
            return self.open_file_in_editor(target);
        };
        self.right_panel
            .show_project_file(session, path)
            .map(Message::RightPanel)
    }

    pub(super) fn gallery_open(&self) -> bool {
        self.gallery.is_some()
    }

    fn open_gallery(&mut self, selection: gallery::Selection, agent: bool) -> Task<Message> {
        if selection.current().is_none() {
            return Task::none();
        }
        let (gallery, capture) = gallery::Gallery::open(selection, agent);
        self.gallery = Some(gallery);
        Task::batch([capture.map(Message::Gallery), self.load_gallery_image(true)])
    }

    fn update_gallery(&mut self, event: gallery::Event) -> Task<Message> {
        let Some(gallery) = &mut self.gallery else {
            return Task::none();
        };
        match event {
            gallery::Event::Close => self.gallery = None,
            gallery::Event::Backdrop(request, handle) => gallery.backdrop(request, handle),
            gallery::Event::Step(forward) => {
                gallery.selection.step(forward);
                return self.load_gallery_image(false);
            }
            gallery::Event::Retry => return self.load_gallery_image(true),
            gallery::Event::Reveal => {
                if let Some(gallery::Item {
                    source: gallery::Source::Attachment(path),
                    ..
                }) = gallery.selection.current()
                    && let Some(parent) = path.parent()
                {
                    let _ = open::that_detached(parent);
                }
            }
        }
        Task::none()
    }

    fn load_gallery_image(&mut self, retry: bool) -> Task<Message> {
        let Some(gallery) = &self.gallery else {
            return Task::none();
        };
        let Some(gallery::Item {
            source: gallery::Source::Markdown(source),
            ..
        }) = gallery.selection.current()
        else {
            return Task::none();
        };
        if gallery.agent {
            self.agents
                .transcript
                .images
                .load(source, retry)
                .map(|msg| Message::Agents(agents::Message::Transcript(msg)))
        } else {
            self.transcript
                .images
                .load(source, retry)
                .map(Message::Transcript)
        }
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
        let service = state
            .remote
            .as_ref()
            .map(composer::Service::Remote)
            .or_else(|| state.session.as_ref().map(composer::Service::Local));
        let side_chat = self.right_panel_availability(state).side_chat;
        let context = service.map(|service| composer::Context {
            service,
            catalog: state.providers.as_ref(),
            thread,
            favorites: &settings.favorite_models,
            side_chat,
            follow_up_behavior: settings.preferences.follow_up_behavior,
            slash_skills: settings.preferences.show_skills_in_slash_menu,
            title_model: settings.title_model.as_deref(),
            defaults: composer::Defaults::new(
                &state.workspace,
                self.project.as_ref().map(|project| project.id.as_str()),
            ),
            directory: thread
                .and_then(|thread| thread.metadata.worktree_path.as_deref())
                .or_else(|| self.project.as_ref().map(|project| project.root.as_path())),
        });
        match self.composer.update(message, context) {
            composer::Action::Preview(selection) => {
                Action::Task(self.open_gallery(selection, false))
            }
            composer::Action::SideChat(prompt) => {
                let (appearance, cs) = settings
                    .preferences
                    .appearance
                    .environment(&state.workspace.themes, settings.system_theme);
                let open = self.update_right_panel(
                    right_panel::Message::Open(Surface::SideChat),
                    state,
                    appearance,
                    cs,
                );
                if let Some(session) = &state.session {
                    self.right_panel.side_prompt(session, prompt);
                }
                Action::Task(open)
            }
            composer::Action::None => Action::Task(Task::none()),
            composer::Action::Task(task) => Action::Task(task.map(Message::Composer)),
            composer::Action::Submitting(thread, task) => Action::Task(Task::batch([
                self.transcript
                    .follow_latest(&thread)
                    .map(Message::Transcript),
                task.map(Message::Composer),
            ])),
            composer::Action::ToggleFavorite(model) => Action::ToggleFavorite(model),
            composer::Action::Sent(thread) => {
                self.thread = Some(thread);
                self.record_location();
                Action::Task(self.sync(state))
            }
        }
    }

    fn sidebar_view<'a>(&'a self, state: &'a Backend, settings: &'a Settings) -> sidebar::View<'a> {
        sidebar::View {
            updates: &settings.desktop_updates,
            jump_enabled: self.can_jump()
                && !settings.is_open()
                && !settings.desktop_updates.confirming(),
            keybindings: &settings.keybindings,
            workspace: &state.workspace,
            project: self.project.as_ref().map(|project| project.id.as_str()),
            thread: self
                .thread
                .as_deref()
                .map(|id| listed_ancestor(&state.workspace, id)),
            drafts: self.composer.draft_rows(&self.terminal),
            group_threads: settings.preferences.group_threads,
            project_order: settings.preferences.project_order,
            working_section: settings.preferences.working_section,
            confirm_unpin: settings.preferences.confirm_unpin,
            confirm_archive: settings.preferences.confirm_archive,
            confirm_delete: settings.preferences.confirm_delete,
            environment: state.session.as_ref().map(|session| session.environment()),
            auto_settle: settings.preferences.auto_settle_threads,
            branches: &self.thread_actions.branches,
            regenerating: &self.thread_actions.regenerating,
        }
    }

    fn can_jump(&self) -> bool {
        self.sidebar.can_jump()
            && self.right_panel.layout() != right_panel::Layout::Expanded
            && !self.composer.picker_open()
            && matches!(
                self.search,
                search::Search::Closed | search::Search::Find { .. }
            )
            && !self.usage.is_open()
            && self.picker.is_none()
            && self.gallery.is_none()
    }

    #[cfg(test)]
    pub(super) fn view<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        viewport: Viewport,
        maximized: bool,
    ) -> Element<'a, Message> {
        let (appearance, cs) = settings
            .preferences
            .appearance
            .environment(&state.workspace.themes, settings.system_theme);
        self.view_with_colors(state, settings, appearance, cs, viewport, maximized)
    }

    pub(super) fn view_with_colors<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        appearance: Appearance,
        cs: Colors,
        viewport: Viewport,
        maximized: bool,
    ) -> Element<'a, Message> {
        let mut preferences = settings.preferences;
        preferences.appearance = appearance;
        let width = viewport.width;
        let project = self.project.as_ref();
        let thread: Option<&Thread> = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id));
        let sidebar_width = self.sidebar.width(width);
        let layout = self.right_panel.layout();
        let surfaces = self.right_panel_availability(state);
        let (ratio, lower, upper) = self.right_panel.split(width, sidebar_width);
        let workspace_width = if layout == right_panel::Layout::Split {
            width * ratio
        } else {
            width
        };
        let conversation_width = workspace_width - sidebar_width;
        let details_width = details::width(conversation_width);
        let typography = preferences.typography;
        let lane_font_size = if thread.is_some() || self.agents.active() {
            typography.input_size().max(typography.chat_size())
        } else {
            typography.input_size()
        };
        let min_chat = (lane_font_size * 36.0).max(440.0);
        let details_fit = conversation_width
            >= details_width
                + DETAILS_RIGHT_INSET
                + DETAILS_GAP
                + min_chat
                + transcript::RAIL_WIDTH;
        let show_details = (details_fit && self.current_path().is_some())
            .then(|| self.details.visible(preferences.show_details));
        let (header, body): (Element<'a, Message>, Element<'a, Message>) = if layout
            == right_panel::Layout::Expanded
        {
            (
                self.right_header(maximized, surfaces, cs),
                self.with_bottom_terminal(
                    self.right_surface(state, surfaces, preferences, cs),
                    appearance,
                    cs,
                ),
            )
        } else {
            let sidebar_view = self.sidebar_view(state, settings);
            let sidebar = self
                .sidebar
                .view(&sidebar_view, sidebar_width, cs)
                .map(Message::Sidebar);
            let header = self.header(
                (&sidebar_view, sidebar_width),
                thread,
                show_details,
                cs,
                maximized,
                conversation_width,
            );
            let body = if project.is_some() {
                self.conversation(
                    state,
                    settings,
                    appearance,
                    cs,
                    thread,
                    show_details.unwrap_or(false),
                    Viewport::new(conversation_width, viewport.height),
                )
            } else {
                self.home_view(state, settings, cs)
            };
            let left = row![sidebar, body].width(Fill).height(Fill);
            if layout == right_panel::Layout::Split {
                let header = row![
                    container(header).width(workspace_width),
                    self.right_header(maximized, surfaces, cs),
                ]
                .width(Fill);
                let body = resizable(left, self.right_surface(state, surfaces, preferences, cs))
                    .axis(Axis::Horizontal)
                    .ratio(ratio)
                    .limits(lower, upper)
                    .grip(true)
                    .on_resize(|ratio| Message::RightPanel(right_panel::Message::Resize(ratio)));
                (header.into(), body.into())
            } else {
                (header, left.into())
            }
        };
        let content = column![header, body].width(Fill).height(Fill);
        let mut layers = Stack::new().push(content);
        if !maximized {
            layers = layers.push(titlebar::resize_border().map(Message::Titlebar));
        }
        let base = self.usage.overlay(
            self.palette(
                layers.into(),
                &state.workspace,
                viewport,
                cs,
                &settings.keybindings,
            ),
            viewport,
            cs,
        );
        let base = if let Some(picker) = &self.picker {
            picker.overlay(base, viewport, cs)
        } else {
            base
        };
        let base = settings.overlay(base, viewport, state, cs);
        let markdown = self
            .gallery
            .as_ref()
            .and_then(|g| match &g.selection.current()?.source {
                gallery::Source::Markdown(source) => {
                    let transcript = if g.agent {
                        &self.agents.transcript
                    } else {
                        &self.transcript
                    };
                    transcript.images.get(source)
                }
                _ => None,
            });
        gallery::Gallery::overlay(
            self.gallery.as_ref(),
            self.notifications.overlay(base),
            markdown,
            viewport,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn header<'a>(
        &'a self,
        (sidebar_view, sidebar_width): (&sidebar::View<'_>, f32),
        thread: Option<&'a Thread>,
        show_details: Option<bool>,
        cs: Colors,
        maximized: bool,
        width: f32,
    ) -> Element<'a, Message> {
        let at_home = self.project.is_none() && self.requested.is_none();
        let brand = self
            .sidebar
            .header(
                self.history.can_go_back(),
                self.history.can_go_forward(),
                at_home,
                cs,
            )
            .map(Message::Sidebar);
        let brand =
            titlebar::drag_region(titlebar::brand(brand, sidebar_width, cs), Message::Titlebar);

        let project = self.project.as_ref();
        let folder = self
            .current_path()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy());
        let name = folder
            .as_deref()
            .or_else(|| project.map(|project| project.title.as_str()));
        let compact = width < 640.0;
        let mut trail = breadcrumb().text_size(style::text_size()).spacing(4.0);
        if let Some(name) = name {
            let label = row![
                style::project_icon(name),
                container(
                    style::ui_text(sidebar::short(name, if compact { 7 } else { 30 }))
                        .size(style::text_size())
                        .color(cs.muted)
                        .wrapping(text::Wrapping::None)
                )
                .max_width(if compact { 54.0 } else { 250.0 })
                .clip(true),
            ]
            .spacing(6)
            .align_y(Center);
            trail = trail.item(
                style::control_with(label, ButtonStyle::Quiet)
                    .size(Size::Xs)
                    .padding_x(4.0)
                    .on_press_maybe(project.map(|_| Message::Sidebar(sidebar::Message::NewThread))),
            );
        }
        if let (Some(thread), Some(project)) = (thread, project) {
            let subagent_ancestors = if thread.is_subagent() {
                subagent_ancestor_chain(sidebar_view.workspace, thread)
            } else {
                Vec::new()
            };
            let has_chain = self.agents.active() || !subagent_ancestors.is_empty();
            let limit = if compact && has_chain {
                10
            } else if compact {
                24
            } else if has_chain {
                32
            } else {
                60
            };
            for ancestor in subagent_ancestors {
                let label = style::ui_text(sidebar::short(&ancestor.title, limit))
                    .size(style::text_size())
                    .color(cs.muted)
                    .wrapping(text::Wrapping::None);
                trail = trail.item(
                    style::control_with(label, ButtonStyle::Quiet)
                        .size(Size::Xs)
                        .padding_x(4.0)
                        .on_press(Message::Sidebar(sidebar::Message::Thread(
                            ancestor.id.clone(),
                        ))),
                );
            }
            if thread.is_subagent() {
                let label = row![
                    lucide::BOT.sized(13).color(cs.muted),
                    style::ui_text(sidebar::short(&thread.title, limit))
                        .size(style::text_size())
                        .font(style::ui_font_medium())
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5)
                .align_y(Center);
                trail = trail.item(container(label).padding([0, 4]));
            } else {
                trail = trail.item(
                    self.sidebar
                        .title_menu(thread, project, sidebar_view, limit, cs)
                        .map(Message::Sidebar),
                );
            }
            trail = self.agents.breadcrumbs(trail, compact, cs);
        }
        let trail = titlebar::drag_region(
            container(container(trail).height(28).clip(true))
                .align_y(Center)
                .padding([0, 16])
                .width(Fill)
                .height(Fill),
            Message::Titlebar,
        );
        let mut panels = row![].spacing(4).align_y(Center);
        if let Some(show_details) = show_details {
            let wt = i18n::workbench();
            let (label, variant) = if show_details {
                (wt.hide_thread_details, ButtonStyle::Selected)
            } else {
                (wt.show_thread_details, ButtonStyle::Quiet)
            };
            panels = panels.push(titlebar::panel_button(
                lucide::SQUARE_MENU,
                label,
                variant,
                Some(Message::Details(details::Message::Toggle)),
            ));
        }
        let window_controls = self.right_panel.layout() == right_panel::Layout::Closed;
        if window_controls {
            panels = panels
                .push(self.terminal_toggle())
                .push(self.right_panel_toggle());
        }
        let main_bar = row![
            trail,
            panels.padding([0, 8]),
            window_controls.then(|| titlebar::divider(cs)),
            window_controls.then(|| titlebar::window_buttons(maximized, cs).map(Message::Titlebar)),
        ]
        .align_y(Center)
        .width(Fill)
        .height(Fill);
        let main = container(column![main_bar, separator()].width(Fill).height(Fill))
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.background));
        row![brand, main]
            .align_y(Center)
            .height(titlebar::HEIGHT)
            .width(Fill)
            .into()
    }

    fn terminal_available(&self) -> bool {
        self.picker.is_none() && self.terminal.available()
    }

    fn right_panel_availability(&self, state: &Backend) -> right_panel::Availability {
        let workspace_ready =
            self.picker.is_none() && self.project.is_some() && state.session.is_some();
        let side_chat = self
            .thread
            .as_deref()
            .and_then(|id| state.workspace.threads.get(id))
            .is_some_and(|thread| {
                !thread.is_side_chat()
                    && thread.model.instance_id == "codex"
                    && state
                        .providers
                        .as_ref()
                        .and_then(|catalogs| catalogs.get("codex"))
                        .is_some_and(|catalog| catalog.available)
            });
        right_panel::Availability {
            terminal: self.terminal_available(),
            files: workspace_ready,
            git: workspace_ready && self.right_panel.git_available(),
            side_chat: workspace_ready && side_chat,
        }
    }

    fn terminal_toggle(&self) -> Element<'static, Message> {
        let wt = i18n::workbench();
        let (label, style) = if self.terminal.dock() == Some(terminal::Dock::Bottom) {
            (wt.hide_terminal, ButtonStyle::Selected)
        } else {
            (wt.show_bottom_terminal, ButtonStyle::Quiet)
        };
        titlebar::panel_button(
            lucide::PANEL_BOTTOM,
            label,
            style,
            self.terminal_available()
                .then_some(Message::Terminal(terminal::Message::Toggle)),
        )
    }

    fn right_panel_toggle(&self) -> Element<'static, Message> {
        let wt = i18n::workbench();
        let (label, style) = if self.right_panel.layout() == right_panel::Layout::Closed {
            (wt.show_right_panel, ButtonStyle::Quiet)
        } else {
            (wt.hide_right_panel, ButtonStyle::Selected)
        };
        container(titlebar::panel_button(
            lucide::PANEL_RIGHT,
            label,
            style,
            Some(Message::RightPanel(right_panel::Message::Toggle)),
        ))
        .id("right-panel-toggle")
        .into()
    }

    fn right_header(
        &self,
        maximized: bool,
        available: right_panel::Availability,
        cs: Colors,
    ) -> Element<'static, Message> {
        let wt = i18n::workbench();
        let expanded = self.right_panel.layout() == right_panel::Layout::Expanded;
        let (expand_icon, expand_label) = if expanded {
            (lucide::MINIMIZE_2, wt.restore_split_view)
        } else {
            (lucide::MAXIMIZE_2, wt.expand_right_panel)
        };
        let panels = row![
            titlebar::panel_button(
                expand_icon,
                expand_label,
                ButtonStyle::Quiet,
                Some(Message::RightPanel(right_panel::Message::Expand)),
            ),
            self.terminal_toggle(),
            self.right_panel_toggle(),
        ]
        .align_y(Center)
        .spacing(4)
        .padding([0, 8]);
        let filler =
            titlebar::drag_region(Space::new().width(Fill).height(Fill), Message::Titlebar);
        let bar = row![
            container(right_panel::add_button(available).map(Message::RightPanel)).padding([0, 4]),
            filler,
            panels,
            titlebar::divider(cs),
            titlebar::window_buttons(maximized, cs).map(Message::Titlebar),
        ]
        .align_y(Center)
        .height(Fill)
        .width(Fill);
        container(column![bar, separator()].width(Fill).height(Fill))
            .height(titlebar::HEIGHT)
            .width(Fill)
            .style(move |_| container::Style::default().background(cs.background))
            .into()
    }

    fn right_surface<'a>(
        &'a self,
        state: &'a Backend,
        available: right_panel::Availability,
        preferences: settings::Preferences,
        colors: Colors,
    ) -> Element<'a, Message> {
        let appearance = preferences.appearance;
        let active = if self.right_panel.active() == Some(Surface::Terminal)
            && self.terminal.dock() == Some(terminal::Dock::Right)
        {
            self.terminal
                .view(appearance, colors)
                .map(Message::Terminal)
        } else {
            self.right_panel
                .view(&state.workspace, available, colors, preferences.diff_layout)
                .map(Message::RightPanel)
        };
        column![
            self.right_panel
                .tabs(colors)
                .map(|tabs| tabs.map(Message::RightPanel)),
            container(active).width(Fill).height(Fill),
        ]
        .width(Fill)
        .height(Fill)
        .into()
    }

    #[allow(clippy::too_many_arguments)]
    fn conversation<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        appearance: Appearance,
        cs: Colors,
        thread: Option<&'a Thread>,
        show_details: bool,
        viewport: Viewport,
    ) -> Element<'a, Message> {
        let mut preferences = settings.preferences;
        preferences.appearance = appearance;
        let width = viewport.width;
        let trailing = if show_details {
            details::width(width) + DETAILS_RIGHT_INSET + DETAILS_GAP
        } else {
            CONTENT_GUTTER
        };
        let viewing_agent = self.agents.active();
        let pending = self.composer.pending().filter(|_| !viewing_agent);
        let displayed = if viewing_agent {
            self.agents.thread()
        } else {
            thread.or_else(|| state.workspace.threads.get(&pending?.thread))
        };
        let transcript_state = if viewing_agent {
            &self.agents.transcript
        } else {
            &self.transcript
        };
        let rail = displayed.filter(|thread| !thread.runs.is_empty());
        let leading = rail.map_or(CONTENT_GUTTER, |_| transcript::RAIL_WIDTH + 3.0);
        let project_draft = self.thread.is_none() && pending.is_none() && !viewing_agent;
        let (measure, comfortable_width) = if project_draft {
            (preferences.typography.input_size(), 50.0)
        } else {
            (preferences.typography.chat_size(), 59.0)
        };
        let max_width = match preferences.chat_width {
            settings::ChatWidth::Comfortable => comfortable_width * measure,
            settings::ChatWidth::Wide => 76.0 * measure,
            settings::ChatWidth::Full => f32::INFINITY,
        };
        let lane_width = (width - trailing - leading).max(1.0);
        let draft_width_bonus = if self.thread.is_none() { 72.0 } else { 0.0 };
        let chat_width = lane_width.min(max_width + draft_width_bonus);
        let left = leading + (lane_width - chat_width) / 2.0;
        let message_column = transcript::MessageColumn {
            left,
            width: chat_width,
        };
        let map_transcript = move |message| {
            if viewing_agent {
                Message::Agents(agents::Message::Transcript(message))
            } else {
                Message::Transcript(message)
            }
        };
        let draft_project = self.project.as_ref().filter(|_| project_draft);
        let timeline: Element<'_, Message> = if let Some(project) = draft_project {
            let heading = sidebar::draft_heading(
                project,
                &state.workspace,
                preferences.project_order,
                chat_width,
                preferences.typography.input_size(),
                cs,
            )
            .map(Message::Sidebar);
            container(row![
                Space::new().width(left),
                container(heading).center_x(chat_width),
            ])
            .width(Fill)
            .align_bottom(Fill)
            .padding(iced::Padding::ZERO.bottom(measure * 0.45))
            .into()
        } else {
            let transcript = if viewing_agent && displayed.is_none() {
                message_column
                    .place(self.agents.view_loading(cs).map(Message::Agents))
                    .height(Fill)
                    .into()
            } else {
                let fork = match displayed {
                    Some(thread)
                        if !viewing_agent && !thread.is_side_chat() && state.session.is_some() =>
                    {
                        if self.thread_actions.forking.contains(&thread.id) {
                            transcript::ForkButton::Pending
                        } else {
                            transcript::ForkButton::Ready
                        }
                    }
                    _ => transcript::ForkButton::Hidden,
                };
                transcript_state
                    .view(
                        transcript::Conversation {
                            workspace: &state.workspace,
                            providers: state.providers.as_ref(),
                            thread: displayed,
                            pending,
                            cached_skills: self.composer.cached_skills(
                                displayed.map(|thread| thread.model.instance_id.as_str()),
                                conversation_directory(self.project.as_ref(), displayed),
                            ),
                        },
                        state.session.as_ref(),
                        cs,
                        preferences,
                        message_column,
                        fork,
                    )
                    .map(map_transcript)
            };
            let mut timeline = Stack::new().push(transcript);
            if let Some(thread) = rail {
                timeline = timeline.push(transcript_state.rail(thread, cs).map(map_transcript));
            }
            container(timeline)
                .padding(Padding::ZERO.right(titlebar::RESIZE_BORDER))
                .width(Fill)
                .height(Fill)
                .into()
        };
        let composer = self
            .composer
            .view(
                state,
                thread,
                settings,
                composer::Defaults::new(
                    &state.workspace,
                    self.project.as_ref().map(|project| project.id.as_str()),
                ),
                Viewport::new(chat_width, viewport.height),
                cs,
            )
            .map(Message::Composer);
        let dock = if viewing_agent {
            column![
                style::control(i18n::workbench().back_to_thread, ButtonStyle::Quiet)
                    .on_press(Message::Agents(agents::Message::Open(Vec::new())))
            ]
        } else {
            let mut dock = column![composer].spacing(measure * 0.35).width(Fill);
            if state.remote.is_some()
                && let Some(thread) = thread
                && !thread.subagents.is_empty()
            {
                let mut children = row![].spacing(4);
                for child in &thread.subagents {
                    children = children.push(
                        style::control(
                            child.title.as_deref().unwrap_or(&child.id),
                            ButtonStyle::Quiet,
                        )
                        .on_press(Message::Agents(agents::Message::Open(
                            agents::path_to(&child.id, &thread.subagents),
                        ))),
                    );
                }
                dock = dock.push(children.wrap());
            }
            if draft_project.is_some() {
                dock = dock.push(self.execution_context(
                    chat_width,
                    state,
                    thread,
                    &settings.favorite_models,
                    cs,
                ));
            }
            dock
        };
        let dock = container(dock)
            .padding(iced::Padding::ZERO.top(measure * 0.4).bottom(measure))
            .width(chat_width);
        let chat = column![
            timeline,
            row![Space::new().width(left), dock],
            draft_project.map(|_| Space::new().height(Fill)),
        ]
        .width(Fill)
        .height(Fill);
        // Keep the Scrollable in the same widget tree when the details pane appears or disappears.
        let mut conversation = Stack::new().push(chat).height(Fill);
        if show_details {
            let right = self
                .details
                .view(
                    state.session.as_ref().map(|session| session.environment()),
                    thread,
                    details::width(width),
                    cs,
                )
                .map(Message::Details);
            conversation = conversation.push(
                container(right)
                    .padding(Padding::new(DETAILS_INSET).right(DETAILS_RIGHT_INSET))
                    .align_right(Fill),
            );
        }
        if let Some(find) = self.search.find_bar(thread, cs) {
            let right_inset = if show_details {
                trailing
            } else {
                CONTENT_GUTTER + titlebar::RESIZE_BORDER
            };
            conversation = conversation.push(
                container(find)
                    .padding(Padding::ZERO.top(10.0).right(right_inset))
                    .align_right(Fill),
            );
        }
        self.with_bottom_terminal(conversation.into(), appearance, cs)
    }

    fn with_bottom_terminal<'a>(
        &'a self,
        content: Element<'a, Message>,
        appearance: Appearance,
        cs: Colors,
    ) -> Element<'a, Message> {
        if self.terminal.dock() == Some(terminal::Dock::Bottom) {
            resizable(
                content,
                self.terminal.view(appearance, cs).map(Message::Terminal),
            )
            .axis(Axis::Vertical)
            .ratio(self.terminal.split())
            .limits(0.38, 0.78)
            .grip(true)
            .on_resize(|ratio| Message::Terminal(terminal::Message::Split(ratio)))
            .into()
        } else {
            content
        }
    }

    fn execution_context(
        &self,
        width: f32,
        backend: &Backend,
        thread: Option<&Thread>,
        favorites: &[ice::orchestration::ModelSelection],
        cs: Colors,
    ) -> Element<'_, Message> {
        let wt = i18n::workbench();
        let mut context = row![
            lucide::MONITOR.sized(13).color(cs.muted),
            style::ui_text(if backend.remote.is_some() {
                wt.remote_checkout
            } else if width >= 420.0 {
                wt.current_checkout
            } else {
                wt.local
            })
            .size(style::scaled(11.0))
            .color(cs.muted),
        ]
        .spacing(6)
        .align_y(Center);
        if let Some(branch) = self.details.branch() {
            context = context
                .push(lucide::GIT_BRANCH.sized(13).color(cs.muted))
                .push(
                    style::ui_text(sidebar::short(branch, 18))
                        .size(style::scaled(11.0))
                        .color(cs.muted),
                );
        }
        context
            .push(Space::new().width(Fill))
            .push(
                self.composer
                    .workspace_access(
                        backend.providers.as_ref(),
                        thread,
                        favorites,
                        composer::Defaults::new(
                            &backend.workspace,
                            self.project.as_ref().map(|project| project.id.as_str()),
                        ),
                        cs,
                    )
                    .map(Message::Composer),
            )
            .padding([0, 5])
            .into()
    }

    fn home_view<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        cs: Colors,
    ) -> Element<'a, Message> {
        home::view(home::Props {
            workspace: &state.workspace,
            providers: state.providers.as_ref(),
            keybindings: &settings.keybindings,
            project_order: settings.preferences.project_order,
            connecting: state.is_connecting(),
            requested: self.requested.as_deref(),
            error: self.error.as_deref().or(state.error.as_deref()),
            can_retry: state.error.is_some(),
            remote: state.remote.is_some(),
            cs,
        })
        .map(Message::Home)
    }
}

fn conversation_directory<'a>(
    project: Option<&'a Project>,
    thread: Option<&'a Thread>,
) -> Option<&'a Path> {
    thread
        .and_then(|thread| thread.metadata.worktree_path.as_deref())
        .or_else(|| project.map(|project| project.root.as_path()))
}

fn listed_ancestor<'a>(
    workspace: &'a ice::orchestration::Workspace,
    thread_id: &'a str,
) -> &'a str {
    let mut current = thread_id;
    for _ in 0..16 {
        let Some(thread) = workspace.threads.get(current) else {
            break;
        };
        if !thread.is_subagent() {
            return current;
        }
        let Some(parent) = thread.metadata.parent_thread.as_deref() else {
            break;
        };
        current = parent;
    }
    thread_id
}

fn subagent_ancestor_chain<'a>(
    workspace: &'a ice::orchestration::Workspace,
    thread: &'a Thread,
) -> Vec<&'a Thread> {
    let mut chain = Vec::new();
    let mut cursor = thread.metadata.parent_thread.as_deref();
    for _ in 0..16 {
        let Some(parent_id) = cursor else {
            break;
        };
        let Some(parent) = workspace.threads.get(parent_id) else {
            break;
        };
        if chain.iter().any(|seen: &&Thread| seen.id == parent.id) {
            break;
        }
        chain.push(parent);
        if !parent.is_subagent() {
            break;
        }
        cursor = parent.metadata.parent_thread.as_deref();
    }
    chain.reverse();
    chain
}
