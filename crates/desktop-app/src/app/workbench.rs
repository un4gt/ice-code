use std::path::{Path, PathBuf};

use ice::orchestration::{
    ModelSelection, Project, Thread, ThreadMutation, ThreadSection, Workspace,
};
use ice_code_server::local::{CheckoutStats, Session};
use ice_ui::breadcrumb::breadcrumb;
use iced::{
    Center, Element, Fill, Padding, Size as Viewport, Subscription, Task,
    widget::{Space, Stack, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    empty::empty,
    icon::lucide,
    resizable::{Axis, resizable},
    separator::separator,
};
use time::OffsetDateTime;

use super::{
    backend::{self, Backend},
    html_render::{
        self,
        dialog::{Dialog as HtmlDialog, Event as HtmlEvent},
    },
    i18n, motion,
    settings::{self, Settings},
    style::{self, Appearance, ButtonStyle, Colors},
    titlebar,
    windows::Shortcut,
};

#[cfg(windows)]
pub(in crate::app) mod accessible;
mod agents;
mod checkout;
mod checkout_watch;
mod export;
use ice_desktop_composer as composer;
use sidebar::listed_ancestor;
#[cfg(test)]
mod send_tests;

fn composer_settings(settings: &Settings) -> composer::ViewSettings<'_> {
    composer::ViewSettings {
        preferences: settings.preferences,
        favorite_models: &settings.favorite_models,
        keybindings: &settings.keybindings,
    }
}
use ice_desktop_panels::{conversation_directory, details};
use ice_desktop_platform::file_actions;
pub(in crate::app) use ice_desktop_transcript::gallery;
#[cfg(test)]
mod interaction_tests;
mod navigation;
mod notifications;
use ice_desktop_panels::picker;
pub(super) mod remote;
mod right_panel;
use ice_desktop_panels::search;
pub(super) use ice_desktop_panels::sidebar;
mod split_slot;
use ice_desktop_terminal as terminal;
mod terminal_connection;
mod thread_actions;
mod thread_drag;
use ice_desktop_transcript::transcript;

pub(super) use right_panel::{SavedPanel, Surface, SurfaceKind};

const CONTENT_GUTTER: f32 = 24.0;
const DETAILS_INSET: f32 = 12.0;
const DETAILS_RIGHT_INSET: f32 = 18.0;
const DETAILS_GAP: f32 = 16.0;
const RIGHT_HEADER_CONTROLS_WIDTH: f32 = 280.0;
const RIGHT_HEADER_MIN_WIDTH: f32 = RIGHT_HEADER_CONTROLS_WIDTH + 184.0;
const DOCK_TOP_PAD: f32 = 8.0;
const DOCK_BOTTOM_PAD: f32 = 14.0;
const DRAFT_DOCK_FORWARD_MS: f32 = 220.0;
const DRAFT_DOCK_REVERSE_MS: f32 = 200.0;
const DRAFT_DOCK_PARAMS: motion::SpringParams =
    motion::SpringParams::with_exit_ms(DRAFT_DOCK_FORWARD_MS, DRAFT_DOCK_REVERSE_MS)
        .with_precision(0.002, 0.0);

struct DraftDock {
    spring: motion::Spring,
    /// Last observed conversation stage mode:
    /// - `None`: no conversation stage visible (startup / empty workspace / folder picker)
    /// - `Some(true)`: centered draft home
    /// - `Some(false)`: bottom-docked conversation
    stage_draft: Option<bool>,
    /// Project snapshot kept while fading out the exiting draft hero/starters during
    /// a `draft -> conversation` transition (covers switching from Project A draft directly
    /// to a thread in Project B).
    exiting_project: Option<Project>,
    /// Thread id kept while fading out the exiting conversation timeline during
    /// a reverse `conversation -> draft` transition (`+ New thread`).
    exiting_thread: Option<String>,
}

impl Default for DraftDock {
    fn default() -> Self {
        Self {
            spring: motion::Spring::settled(1.0, DRAFT_DOCK_PARAMS),
            stage_draft: None,
            exiting_project: None,
            exiting_thread: None,
        }
    }
}

impl DraftDock {
    fn is_animating(&self) -> bool {
        self.spring.is_active()
    }

    fn advance_motion(&mut self, dt: f32) {
        self.spring.step(dt);
        if self.spring.is_settled() {
            self.exiting_project = None;
            self.exiting_thread = None;
        }
    }

    /// Progress in `[0.0, 1.0]`: `0.0` = centered draft, `1.0` = bottom-docked conversation.
    fn progress(&self, is_draft: bool) -> f32 {
        let logical = if is_draft { 0.0 } else { 1.0 };
        self.spring.effective(logical).clamp(0.0, 1.0)
    }

    /// Synchronizes the draft ↔ conversation transition. Returns the timing parameters
    /// when a smooth transition started, or `None` when snapped / unchanged.
    fn sync(
        &mut self,
        has_stage: bool,
        is_draft: bool,
        previous_project: Option<&Project>,
        previous_thread: Option<&str>,
    ) -> Option<motion::SpringParams> {
        let target = if is_draft { 0.0 } else { 1.0 };
        if !has_stage {
            self.stage_draft = None;
            self.exiting_project = None;
            self.exiting_thread = None;
            self.spring.snap_to(target);
            return None;
        }
        match self.stage_draft {
            None => {
                self.stage_draft = Some(is_draft);
                self.exiting_project = None;
                self.exiting_thread = None;
                self.spring.snap_to(target);
                None
            }
            Some(was_draft) if was_draft == is_draft => None,
            Some(_) => {
                self.stage_draft = Some(is_draft);
                let params = if is_draft {
                    self.exiting_project = None;
                    self.exiting_thread = previous_thread.map(str::to_owned);
                    DRAFT_DOCK_PARAMS.exit()
                } else {
                    self.exiting_project = previous_project.cloned();
                    self.exiting_thread = None;
                    DRAFT_DOCK_PARAMS
                };
                if motion::is_enabled() {
                    self.spring.animate_to_with(target, params);
                    if self.spring.is_settled() {
                        self.exiting_project = None;
                        self.exiting_thread = None;
                        None
                    } else {
                        Some(params)
                    }
                } else {
                    self.exiting_project = None;
                    self.exiting_thread = None;
                    self.spring.snap_to(target);
                    None
                }
            }
        }
    }

    #[cfg(test)]
    fn set_progress_for_test(
        &mut self,
        is_draft: bool,
        progress: f32,
        exiting_project: Option<Project>,
        exiting_thread: Option<String>,
    ) {
        let clamped = progress.clamp(0.0, 1.0);
        self.stage_draft = Some(is_draft);
        self.exiting_project = exiting_project;
        self.exiting_thread = exiting_thread;
        self.spring.snap_to(clamped);
        let target = if is_draft { 0.0 } else { 1.0 };
        if (clamped - target).abs() > 0.002 {
            let params = if is_draft {
                DRAFT_DOCK_PARAMS.exit()
            } else {
                DRAFT_DOCK_PARAMS
            };
            self.spring.animate_to_with(target, params);
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Sidebar(sidebar::Message),
    ThreadDropped {
        source: String,
        side_chat: Option<String>,
    },
    Search(search::Event),
    LocalSearch(
        String,
        Result<std::collections::BTreeMap<String, search::Hit>, String>,
    ),
    RemoteSearch(
        String,
        Result<std::collections::BTreeMap<String, search::Hit>, String>,
    ),
    Picker(picker::Message),
    Composer(composer::Message),
    Gallery(gallery::Event),
    Html(HtmlEvent),
    Transcript(transcript::Message),
    Agents(agents::Message),
    Details(details::Message),
    Checkout(checkout::Event),
    Export(export::Event),
    CheckoutWatchReady,
    CheckoutChanged(PathBuf, CheckoutStats),
    RightPanel(right_panel::Message),
    Terminal(terminal::Message),
    ThreadActions(thread_actions::Message),
    ForkSnapshotTimeout(String),
    Titlebar(titlebar::Message),
    Settings(settings::Message),
    ProjectOpened {
        path: PathBuf,
        result: Result<Box<Project>, String>,
    },
    FileOpened(Result<(), String>),
    OpenSideChatInPanel(String),
    DismissNotification(u64),
    RetryFinished(String, Result<(), String>),
    FollowUpRestored {
        environment: Option<uuid::Uuid>,
        thread_id: String,
        run_id: uuid::Uuid,
        message_id: String,
        result: Result<thread_actions::EditDraft, String>,
    },
    Dismiss,
    Retry,
}

#[allow(clippy::large_enum_variant)]
pub(super) enum Action {
    OpenUsage,
    Navigate(sidebar::Navigation),
    Task(Task<Message>),
    Settings(settings::Action),
    Titlebar(titlebar::Message),
    ToggleFavorite(ModelSelection),
    Retry,
}

struct PendingFork {
    source: String,
    target: String,
    edit: bool,
}

#[derive(Default)]
pub(super) struct Workbench {
    pressed_thread: std::cell::Cell<Option<String>>,
    pub(super) sidebar: sidebar::Sidebar,
    history_search: Option<iced::task::Handle>,
    search: search::Search,
    picker: Option<picker::Picker>,
    composer: composer::Composer,
    gallery: Option<gallery::Gallery>,
    html_dialog: Option<HtmlDialog>,
    checkout: Option<checkout::Dialog>,
    export: Option<export::Dialog>,
    reclaiming: std::collections::HashSet<uuid::Uuid>,
    pending_fork: Option<PendingFork>,
    transcript: transcript::Transcript,
    agents: agents::Agents,
    details: details::Details,
    right_panel: right_panel::Panel,
    terminal: terminal::Panel,
    history: navigation::History,
    thread_actions: thread_actions::ThreadActions,
    notifications: notifications::Notifications,
    requested: Option<PathBuf>,
    requested_create: bool,
    project: Option<Project>,
    thread: Option<String>,
    // A new thread or fork may be selected before its first workspace snapshot.
    selection_confirmed: bool,
    error: Option<String>,
    draft_dock: DraftDock,
}

impl Workbench {
    pub(super) fn set_modifiers(&mut self, modifiers: iced::keyboard::Modifiers) {
        self.composer.command_modifier = modifiers.command();
        self.right_panel.set_modifiers(modifiers.command());
        self.sidebar
            .hold_jump_modifier(modifiers == iced::keyboard::Modifiers::COMMAND);
    }

    pub(super) fn restore(&mut self, settings: &Settings) {
        self.right_panel.restore(settings.right_panel_tabs());
        self.details.restore(settings.preferences.show_details);
    }

    pub(super) fn saved_right_panel(&self, workspace: &Workspace) -> Vec<SavedPanel> {
        self.right_panel.saved(workspace)
    }

    pub(super) fn is_animating(&self) -> bool {
        self.sidebar.is_animating()
            || self.composer.is_animating()
            || self.transcript.is_animating()
            || self.agents.is_animating()
            || self.details.is_animating()
            || self.right_panel.is_animating()
            || self.terminal.is_animating()
            || self.draft_dock.is_animating()
    }

    fn is_layout_animating(&self) -> bool {
        self.right_panel.is_layout_animating()
            || self.terminal.is_animating()
            || self.sidebar.is_animating()
            || self.details.is_animating()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) -> Task<Message> {
        let layout_was_animating = self.is_layout_animating();
        self.sidebar.advance_motion(dt);
        self.composer.advance_motion(dt);
        self.transcript.advance_motion(dt);
        self.agents.advance_motion(dt);
        self.details.advance_motion(dt);
        self.right_panel.advance_motion(dt);
        self.terminal.advance_motion(dt);
        let had_exiting_thread = self.draft_dock.exiting_thread.is_some();
        self.draft_dock.advance_motion(dt);
        if had_exiting_thread && self.draft_dock.exiting_thread.is_none() && self.thread.is_none() {
            self.transcript.reset();
        }
        if layout_was_animating
            && !self.is_layout_animating()
            && self.right_panel.layout() != right_panel::Layout::Expanded
        {
            self.transcript.resume().map(Message::Transcript)
        } else {
            Task::none()
        }
    }

    pub(super) fn subscription(
        &self,
        state: &Backend,
        show_details: bool,
    ) -> Subscription<Message> {
        let details_default = self.details_default(show_details);
        Subscription::batch([
            self.sidebar
                .subscription(&state.workspace)
                .map(Message::Sidebar),
            if state.session.is_some()
                && (self.details.visible(details_default) || self.right_panel.diff_visible())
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

    fn is_project_draft(&self) -> bool {
        self.project.is_some()
            && self.thread.is_none()
            && self.composer.pending().is_none()
            && !self.agents.active()
    }

    fn details_default(&self, show_details: bool) -> bool {
        show_details && !self.is_project_draft()
    }

    fn sync_draft_dock(
        &mut self,
        previous_project: Option<&Project>,
        previous_thread: Option<&str>,
        details_sync: Option<(bool, bool, f32)>,
    ) {
        let has_stage = self.project.is_some() && self.picker.is_none();
        let is_draft = self.is_project_draft();
        if let Some(params) =
            self.draft_dock
                .sync(has_stage, is_draft, previous_project, previous_thread)
            && let Some((show_details, prev_visible, prev_progress)) = details_sync
        {
            let now_visible = self.details.visible(self.details_default(show_details));
            if prev_visible != now_visible {
                self.details
                    .transition_to(prev_progress, now_visible, params);
            }
        }
        if self.thread.is_none() && self.draft_dock.exiting_thread.is_none() {
            self.transcript.reset();
        }
    }

    fn checkout_path<'a>(&'a self, state: &'a Backend) -> Option<&'a Path> {
        let thread = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id))
            .map(std::sync::Arc::as_ref);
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
        self.project = None;
        self.thread = None;
        self.requested = Some(path);
        self.requested_create = create;
        self.picker = None;
        self.error = None;
        self.composer.select(None, None);
        self.transcript.reset();
        self.agents.reset();
        self.sync_draft_dock(None, None, None);
        Task::batch([
            self.details
                .sync(None, None, backend.project_service(), false)
                .map(Message::Details),
            self.terminal
                .sync(None, terminal_connection::connector(backend))
                .map(Message::Terminal),
            self.right_panel
                .sync(None, backend)
                .map(Message::RightPanel),
            self.connect(backend),
        ])
    }

    pub(super) fn connect(&self, state: &Backend) -> Task<Message> {
        let (Some(path), Some(session)) = (self.requested.clone(), state.session.clone()) else {
            return Task::none();
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        let lookup = path.clone();
        let create = self.requested_create;
        Task::perform(
            backend::blocking(move || {
                session
                    .open_or_create_project(&lookup, &cwd, create)
                    .map(Box::new)
            }),
            move |result| Message::ProjectOpened { path, result },
        )
    }

    pub(super) fn sync(&mut self, state: &Backend) -> Task<Message> {
        self.sync_workspace(
            state,
            ice_desktop_client::preferences::Preferences::default().auto_settle_threads,
        )
    }

    pub(super) fn sync_workspace(&mut self, state: &Backend, auto_settle: bool) -> Task<Message> {
        if state.remote.is_none() {
            self.sidebar.sync_local_requests(&state.workspace);
        }
        let previous_project = self.project.clone();
        let previous_thread = self.thread.clone();
        let workspace = &state.workspace;
        if self.selection_confirmed
            && let Some(project) = &previous_project
        {
            let project_removed = !workspace.projects.contains_key(&project.id);
            let removed = previous_thread
                .as_deref()
                .filter(|id| !workspace.threads.contains_key(id));
            if project_removed || removed.is_some() {
                // Reconcile in place. A background environment must not grab focus
                // or mark another conversation as read when a web client deletes one.
                self.agents.reset();
                self.gallery = None;
                self.html_dialog = None;
                self.checkout = None;
                self.pending_fork = None;
                self.search = search::Search::Closed;
                self.transcript.reset();
                if project_removed {
                    self.project = None;
                    self.thread = None;
                } else if let Some(id) = removed {
                    let (project, next) = Self::after_leaving(project, id, workspace, auto_settle);
                    self.project = Some(project);
                    self.thread = next;
                    self.record_location();
                }
            }
        }
        // A command reply and its shell snapshot travel on different connections.
        // Keep the source visible until the new thread is actually selectable.
        let task = if let Some(fork) = &self.pending_fork
            && workspace.threads.contains_key(&fork.target)
            && self.thread.as_ref() == Some(&fork.source)
            && self.picker.is_none()
            && !self.agents.active()
            && let Some(project) = self.project.clone()
        {
            self.open_fork(project, fork.target.clone(), fork.edit, state)
        } else {
            self.sync_inner(state, false)
        };
        self.sync_draft_dock(previous_project.as_ref(), previous_thread.as_deref(), None);
        task
    }

    fn open_fork(
        &mut self,
        project: Project,
        target: String,
        edit: bool,
        state: &Backend,
    ) -> Task<Message> {
        let select = self.select(project, Some(target), state);
        if edit {
            Task::batch([
                select,
                self.composer.focus_restored_draft().map(Message::Composer),
            ])
        } else {
            select
        }
    }

    fn after_leaving(
        project: &Project,
        leaving: &str,
        workspace: &Workspace,
        auto_settle: bool,
    ) -> (Project, Option<String>) {
        let now = OffsetDateTime::now_utc();
        let next = workspace
            .threads
            .summaries()
            .filter(|thread| {
                !thread.is_side_chat()
                    && !thread.is_subagent()
                    && thread.project_id == project.id
                    && thread.id != leaving
                    && matches!(
                        thread.section(now, auto_settle),
                        ThreadSection::Pinned | ThreadSection::Active
                    )
            })
            .max_by_key(|thread| thread.activity_at(now));
        if let Some(thread) = next {
            return (project.clone(), Some(thread.id.clone()));
        }
        let recent = sidebar::recent_project(workspace, now, Some(leaving)).unwrap_or(project);
        (recent.clone(), None)
    }

    fn sync_inner(&mut self, state: &Backend, keep_exiting_transcript: bool) -> Task<Message> {
        if let Some(project) = &self.project
            && let Some(updated) = state.workspace.projects.get(&project.id)
        {
            self.project = Some(updated.clone());
        }
        if self.project.is_none() && self.requested.is_none() {
            let now = OffsetDateTime::now_utc();
            let active = state
                .workspace
                .threads
                .summaries()
                .filter(|thread| {
                    state.workspace.projects.contains_key(&thread.project_id)
                        && !self.sidebar.is_nested(thread)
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
            .and_then(|id| state.workspace.threads.get(id))
            .map(std::sync::Arc::as_ref);
        self.selection_confirmed = self.project.as_ref().is_some_and(|project| {
            state.workspace.projects.contains_key(&project.id)
                && (self.thread.is_none() || thread.is_some())
        });
        self.composer.select(
            self.project.as_ref().map(|project| project.id.as_str()),
            self.thread.as_deref(),
        );
        self.notifications.observe_provider(
            thread.filter(|t| {
                !self.agents.active() && (state.remote.is_none() || !t.runs.is_empty())
            }),
            state.providers.as_ref(),
            self.composer.pending().map(|p| p.id.as_str()),
        );
        self.composer.sync(thread, &state.workspace);
        let preserve_transcript = keep_exiting_transcript
            || (thread.is_none() && self.draft_dock.exiting_thread.is_some());
        let surface_target = self
            .project
            .as_ref()
            .zip(self.composer.thread_id())
            .map(|(project, thread)| (project.id.as_str(), thread));
        let right_panel = self
            .right_panel
            .sync(surface_target, state)
            .map(Message::RightPanel);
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
        let remote = state.remote.as_ref();
        self.terminal
            .set_read_only(remote.is_some_and(|r| !r.allows("terminal:operate")));
        let terminal_target = terminal_target.filter(|_| {
            remote.is_none_or(|r| r.allows("terminal:operate") || r.allows("terminal:read"))
        });
        let terminal = self
            .terminal
            .sync(terminal_target, terminal_connection::connector(state))
            .map(Message::Terminal);
        let transcript = if preserve_transcript {
            Task::none()
        } else if remote.is_some() {
            self.transcript
                .sync_remote(thread, remote)
                .map(Message::Transcript)
        } else {
            self.transcript
                .sync(
                    thread,
                    conversation_directory(self.project.as_ref(), thread),
                    state
                        .session
                        .as_ref()
                        .map(|session| session.thread_storage(thread)),
                )
                .map(Message::Transcript)
        };
        let details = if remote.is_some() {
            Task::none()
        } else {
            self.details
                .sync(
                    self.project.as_ref(),
                    thread,
                    state.project_service(),
                    self.draft_dock.is_animating(),
                )
                .map(Message::Details)
        };
        if !state.workspace.projects.is_empty() {
            let workspace = &state.workspace;
            let composer = &self.composer;
            self.terminal
                .prune(|id| workspace.threads.contains_key(id) || composer.has_draft_id(id));
            self.right_panel
                .prune(|id| workspace.threads.contains_key(id) || composer.has_draft_id(id));
        }
        Task::batch([transcript, details, terminal, right_panel])
    }

    pub(super) fn find_bar_open(&self) -> bool {
        matches!(self.search, search::Search::Find { .. })
    }

    pub(super) fn palette_open(&self) -> bool {
        self.search.is_palette()
    }

    #[cfg(test)]
    pub(super) fn shortcut(
        &self,
        shortcut: Shortcut,
        state: &Backend,
        settings: &Settings,
    ) -> Option<Message> {
        self.shortcut_with_sidebar(shortcut, state, &self.sidebar_view(state, settings))
    }

    pub(super) fn shortcut_with_sidebar(
        &self,
        shortcut: Shortcut,
        state: &Backend,
        view: &sidebar::View<'_>,
    ) -> Option<Message> {
        if self.export.is_some() {
            return matches!(shortcut, Shortcut::Escape)
                .then_some(Message::Export(export::Event::Close));
        }
        if self.checkout.is_some() {
            return matches!(shortcut, Shortcut::Escape)
                .then_some(Message::Checkout(checkout::Event::Cancel));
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
            Shortcut::NewThread => view.new_thread().unwrap_or(sidebar::Message::NewThread),
            Shortcut::OpenFolder => sidebar::Message::OpenFolder,
            Shortcut::Settings => sidebar::Message::Settings,
            Shortcut::Usage => sidebar::Message::Usage,
            Shortcut::Back => sidebar::Message::Back,
            Shortcut::Forward => sidebar::Message::Forward,
            Shortcut::PreviousThread => self.sidebar.step_thread(false, view)?,
            Shortcut::NextThread => self.sidebar.step_thread(true, view)?,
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
            Shortcut::Surface(kind)
                if self.right_panel.layout() != right_panel::Layout::Closed
                    && self.right_panel.active().is_none()
                    && self.right_panel_availability(state).allows_kind(kind) =>
            {
                return Some(Message::RightPanel(match kind {
                    SurfaceKind::Terminal => right_panel::Message::Open(Surface::Terminal),
                    SurfaceKind::Files => right_panel::Message::Open(Surface::Files),
                    SurfaceKind::Diff => right_panel::Message::Open(Surface::Diff),
                    SurfaceKind::PullRequest => right_panel::Message::Open(Surface::PullRequest),
                    SurfaceKind::SideChat => right_panel::Message::NewSideChat,
                }));
            }
            Shortcut::Surface(_) => return None,
            Shortcut::NumberedJump(index) if self.can_jump() => self.sidebar.jump(index, view)?,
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
        let previous_project = self.project.clone();
        let previous_thread = self.thread.clone();
        let prev_details_default = self.details_default(settings.preferences.show_details);
        let prev_details_visible = self.details.visible(prev_details_default);
        let prev_details_progress = self.details.progress(prev_details_default);
        let action = self.update_inner(message, state, settings);
        self.sync_draft_dock(
            previous_project.as_ref(),
            previous_thread.as_deref(),
            Some((
                settings.preferences.show_details,
                prev_details_visible,
                prev_details_progress,
            )),
        );
        action
    }

    pub(super) fn search_local_history(
        &mut self,
        query: String,
        local: &Workspace,
    ) -> Task<Message> {
        self.history_search = None;
        self.sidebar.local_hits.clear();
        if query.trim().is_empty() || query.trim().starts_with("ice-thread://") {
            return Task::none();
        }
        let threads = local.threads.clone();
        let (task, handle) = Task::perform(
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(180)).await;
                let text = query.clone();
                let hits = tokio::task::spawn_blocking(move || threads.search_messages(&text))
                    .await
                    .map_err(std::io::Error::other)
                    .and_then(|result| result)
                    .map_err(|error| error.to_string());
                (query, hits)
            },
            |(query, hits)| Message::LocalSearch(query, hits),
        )
        .abortable();
        self.history_search = Some(handle.abort_on_drop());
        task
    }

    fn update_inner(
        &mut self,
        message: Message,
        state: &Backend,
        settings: &mut Settings,
    ) -> Action {
        let appearance = settings.app_theme.appearance();
        let cs = settings.app_theme.colors();
        let old_layout = self.right_panel.layout();
        let old_terminal_dock = self.terminal.dock();
        let resized = matches!(
            message,
            Message::RightPanel(right_panel::Message::Resize(_))
                | Message::Terminal(terminal::Message::Split(_))
        );
        let layout_toggled = matches!(
            message,
            Message::Sidebar(sidebar::Message::Toggle) | Message::Details(details::Message::Toggle)
        );
        let task = match message {
            Message::ThreadDropped { source, side_chat } => {
                let (Some(environment), Some(thread)) =
                    (state.environment(), state.workspace.threads.get(&source))
                else {
                    return Action::Task(Task::none());
                };
                if let Some(id) = side_chat {
                    self.right_panel
                        .insert_thread(&id, environment, thread)
                        .map(Message::RightPanel)
                } else {
                    self.composer
                        .insert_thread(environment, thread)
                        .map(Message::Composer)
                }
            }
            Message::Gallery(event) => self.update_gallery(event),
            Message::Export(event) => self.update_export(event, state),
            Message::Html(event)
            | Message::Transcript(transcript::Message::Html(event))
            | Message::Agents(agents::Message::Transcript(transcript::Message::Html(event))) => {
                self.html_event(event, state)
            }
            Message::Settings(message) => {
                let before = settings.preferences.show_details;
                let action = settings.update(message);
                if before != settings.preferences.show_details {
                    self.details.use_preference(
                        self.details_default(before),
                        self.details_default(settings.preferences.show_details),
                    );
                }
                return Action::Settings(action);
            }
            Message::RemoteSearch(..) => Task::none(),
            Message::LocalSearch(query, hits) => {
                if self.sidebar.search == query {
                    match hits {
                        Ok(hits) if state.remote.is_some() => self.sidebar.local_hits = hits,
                        Ok(hits) => self.sidebar.remote_hits = hits,
                        Err(error) => self
                            .notifications
                            .show_error_message(i18n::panels().remote_thread_search, error),
                    }
                }
                Task::none()
            }
            Message::Sidebar(sidebar::Message::Search(query)) if state.remote.is_none() => {
                self.sidebar.remote_hits.clear();
                self.sidebar.update(sidebar::Message::Search(query.clone()));
                self.search_local_history(query, &state.workspace)
            }
            Message::Search(search::Event::Choose(action)) => {
                self.search = search::Search::Closed;
                return Action::Task(Task::done(Message::Sidebar(action)));
            }
            Message::Search(search::Event::OpenFile(path)) => {
                if matches!(self.search, search::Search::Files(_)) && state.environment().is_some()
                {
                    self.search = search::Search::Closed;
                    self.right_panel
                        .show_project_file(state, path.into())
                        .map(Message::RightPanel)
                } else {
                    Task::none()
                }
            }
            Message::Search(search::Event::Jump(message)) => {
                Task::done(Message::Transcript(transcript::Message::Jump(message)))
            }
            Message::Search(event) => self
                .search
                .update(
                    event,
                    self.project.as_ref(),
                    state.remote.is_some(),
                    self.thread
                        .as_ref()
                        .and_then(|id| state.workspace.threads.get(id))
                        .map(std::sync::Arc::as_ref),
                )
                .map(Message::Search),
            Message::Retry => return Action::Retry,
            Message::Sidebar(sidebar::Message::Match(id, message)) => {
                let select = self.select_thread_by_id(id, state);
                select.chain(Task::done(Message::Transcript(transcript::Message::Jump(
                    message,
                ))))
            }
            Message::Sidebar(message) => match self.sidebar.update(message) {
                sidebar::Action::Navigate(action) => return Action::Navigate(action),
                sidebar::Action::Update(command) => {
                    return Action::Settings(settings::Action::DesktopUpdate(command));
                }
                sidebar::Action::Settings => {
                    self.composer.close_picker();
                    self.right_panel.close_pickers();
                    settings.show(None);
                    Task::none()
                }
                sidebar::Action::ProjectSettings(id) => {
                    if let Some(project) = state.workspace.projects.get(&id) {
                        self.composer.close_picker();
                        self.right_panel.close_pickers();
                        settings.show(Some(project));
                    }
                    Task::none()
                }
                sidebar::Action::Usage => {
                    self.composer.close_picker();
                    self.right_panel.close_pickers();
                    if !state.workspace.projects.is_empty() {
                        let workspace = &state.workspace;
                        let composer = &self.composer;
                        self.terminal.prune(|id| {
                            workspace.threads.contains_key(id) || composer.has_draft_id(id)
                        });
                    }
                    return Action::OpenUsage;
                }
                sidebar::Action::Task(task) => task.map(Message::Sidebar),
                sidebar::Action::History { forward } => {
                    match self.history.step(forward, &state.workspace) {
                        Some(navigation::Location::Workspace { project, thread }) => {
                            match state.workspace.projects.get(&project) {
                                Some(project) => self.activate(project.clone(), thread, state),
                                None => Task::none(),
                            }
                        }
                        None => Task::none(),
                    }
                }
                sidebar::Action::OpenFolder => self.open_picker(state, settings),
                sidebar::Action::NewThread => match self.project.clone() {
                    Some(project) => self.select(project, None, state),
                    None => Task::none(),
                },
                sidebar::Action::NewThreadForProject(id) => match state.workspace.projects.get(&id)
                {
                    Some(project) => self.select(project.clone(), None, state),
                    None => Task::none(),
                },
                sidebar::Action::InspectBranch {
                    project_id,
                    thread_id,
                } => self
                    .thread_actions
                    .inspect_branch(state, &project_id, &thread_id)
                    .map(Message::ThreadActions),
                sidebar::Action::DiscardDraft {
                    project_id,
                    draft_id,
                } => {
                    let was_active = self.composer.discard_draft(project_id, &draft_id);
                    self.terminal.prune(|id| id != draft_id);
                    self.right_panel.prune(|id| id != draft_id);
                    if was_active {
                        self.sync_inner(state, false)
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
                sidebar::Action::Export(environment, thread_id, kind) => {
                    self.open_export(environment, thread_id, kind, state)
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
                match picker.update(message, state.project_service()) {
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
            Message::ForkSnapshotTimeout(target) => {
                if self
                    .pending_fork
                    .as_ref()
                    .is_some_and(|fork| fork.target == target)
                {
                    self.pending_fork = None;
                    self.notifications
                        .show_warning_message(i18n::workbench().fork_snapshot_timeout);
                }
                Task::none()
            }
            Message::ThreadActions(message) => {
                if let thread_actions::Message::ForkFinished { source, .. } = &message
                    && self.thread.as_ref() == Some(source)
                    && self.checkout.as_ref().is_some_and(|form| form.reverting)
                {
                    self.checkout = None;
                }
                match self.thread_actions.update(message) {
                    Some(thread_actions::Action::OpenFork {
                        source,
                        target,
                        draft,
                    }) => {
                        let edit = draft.is_some();
                        let restore = draft.map_or_else(Task::none, |draft| {
                            self.composer
                                .restore_edit_draft(
                                    &state.workspace,
                                    draft.project,
                                    target.clone(),
                                    &draft.prompt,
                                    draft.files,
                                )
                                .map(Message::Composer)
                        });
                        let navigation = if self.thread.as_ref() != Some(&source)
                            || self.agents.active()
                            || self.picker.is_some()
                        {
                            Task::none()
                        } else if state.workspace.threads.contains_key(&target) {
                            self.project.clone().map_or_else(Task::none, |project| {
                                self.open_fork(project, target, edit, state)
                            })
                        } else {
                            self.pending_fork = Some(PendingFork {
                                source,
                                target: target.clone(),
                                edit,
                            });
                            Task::future(async move {
                                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                                Message::ForkSnapshotTimeout(target)
                            })
                        };
                        Task::batch([restore, navigation])
                    }
                    Some(thread_actions::Action::Leave(leaving))
                        if self.thread.as_deref() == Some(&leaving) =>
                    {
                        let Some(project) = &self.project else {
                            return Action::Task(Task::none());
                        };
                        let (project, next) = Self::after_leaving(
                            project,
                            &leaving,
                            &state.workspace,
                            settings.preferences.auto_settle_threads,
                        );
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
                }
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
                if !self.sidebar.dismiss()
                    && !self.details.dismiss()
                    && !self.agents.dismiss()
                    && !self.right_panel.dismiss()
                {
                    self.transcript.dismiss();
                }
                Task::none()
            }
            Message::DismissNotification(id) => {
                self.notifications.dismiss(id);
                Task::none()
            }
            Message::OpenSideChatInPanel(id) => {
                self.open_side_chat_in_panel(id, state, appearance, cs)
            }
            Message::Terminal(terminal::Message::Quote(view)) => self
                .terminal
                .quote(view)
                .map_or_else(Task::none, |reference| {
                    self.composer
                        .add_reference(reference)
                        .map(Message::Composer)
                }),
            Message::Transcript(transcript::Message::Quote(citation))
            | Message::Agents(agents::Message::Transcript(transcript::Message::Quote(citation))) => {
                if let Some(environment) = state.environment() {
                    let mut citation = std::sync::Arc::unwrap_or_clone(citation);
                    citation.environment = environment.id.to_string();
                    let task = if self.agents.active() {
                        // The agent viewer has a Back button instead of a draft editor.
                        self.composer
                            .add_reference(ice::prompt_context::Reference::Reply(citation))
                    } else if self.thread.as_deref() == Some(citation.thread.as_str()) {
                        self.composer.cite(citation)
                    } else {
                        Task::none()
                    };
                    task.map(Message::Composer)
                } else {
                    self.notifications
                        .show_warning_message(i18n::composer().workspace_unavailable);
                    Task::none()
                }
            }
            Message::Transcript(transcript::Message::Inspect(selection)) => {
                self.open_gallery(selection, gallery::Origin::Main)
            }
            Message::Agents(agents::Message::Transcript(transcript::Message::Inspect(
                selection,
            ))) => self.open_gallery(selection, gallery::Origin::Agent),
            Message::FileOpened(result) => {
                if let Err(error) = result {
                    self.notifications
                        .show_error_message(i18n::workbench().could_not_open_file, error);
                }
                Task::none()
            }
            Message::Transcript(transcript::Message::TableCopyFailed(error))
            | Message::Agents(agents::Message::Transcript(transcript::Message::TableCopyFailed(
                error,
            ))) => {
                self.notifications
                    .show_error_message(i18n::transcript().table_copy_failed, error);
                Task::none()
            }
            Message::Transcript(transcript::Message::OpenVisualization(document))
            | Message::Agents(agents::Message::Transcript(
                transcript::Message::OpenVisualization(document),
            )) => Task::perform(
                crate::app::backend::blocking(move || document.open()),
                Message::FileOpened,
            ),
            Message::Transcript(transcript::Message::OpenInBrowser {
                path,
                remote_thread,
            })
            | Message::Agents(agents::Message::Transcript(transcript::Message::OpenInBrowser {
                path,
                remote_thread,
            })) => Self::open_html(state, path, remote_thread),
            Message::Transcript(transcript::Message::OpenFileInEditor(link))
            | Message::Agents(agents::Message::Transcript(
                transcript::Message::OpenFileInEditor(link),
            )) => self.open_file_in_editor(link),
            Message::Transcript(transcript::Message::RevealFile(path))
            | Message::Agents(agents::Message::Transcript(transcript::Message::RevealFile(path))) => {
                Task::perform(file_actions::Open::Reveal.run(path), Message::FileOpened)
            }
            Message::Transcript(transcript::Message::OpenExternalLink(link))
            | Message::Agents(agents::Message::Transcript(
                transcript::Message::OpenExternalLink(link),
            )) => self.open_transcript_link(&link, state, false),
            Message::Transcript(transcript::Message::OpenLink(link))
            | Message::Agents(agents::Message::Transcript(transcript::Message::OpenLink(link))) => {
                self.open_transcript_link(&link, state, settings.preferences.pull_requests_in_app)
            }
            Message::Transcript(transcript::Message::OpenThread(id))
            | Message::Agents(agents::Message::Transcript(transcript::Message::OpenThread(id))) => {
                self.open_thread_by_id(id, state)
            }
            Message::Transcript(transcript::Message::StopWaiting { thread_id, run_id }) => {
                if self.thread.as_ref() == Some(&thread_id)
                    && !self.agents.active()
                    && state
                        .workspace
                        .threads
                        .get(&thread_id)
                        .and_then(|thread| thread.local_runs().last())
                        .is_some_and(|run| run.id == run_id && run.provider_wait.is_some())
                {
                    return self.update_composer(composer::Message::Stop(run_id), state, settings);
                }
                Task::none()
            }
            Message::Transcript(transcript::Message::RestoreFollowUp {
                thread_id,
                run_id,
                message_id,
            }) => {
                let Some(thread) = state.workspace.threads.get(&thread_id) else {
                    return Action::Task(Task::none());
                };
                let Some(input) = thread.recoverable_follow_up(run_id, &message_id) else {
                    return Action::Task(Task::none());
                };
                if !self.can_restore_follow_up(&thread_id) {
                    return Action::Task(Task::none());
                }
                let environment = state.environment().map(|env| env.id);
                let project = thread.project_id.clone();
                let prompt = input.text.clone();
                let files = input.attachments.clone();
                let session = state.session.clone();
                let remote = state.remote.clone();
                Task::future(async move {
                    let result = thread_actions::prepare_draft(
                        project,
                        prompt,
                        files,
                        session.as_ref(),
                        remote.as_ref(),
                    )
                    .await;
                    Message::FollowUpRestored {
                        environment,
                        thread_id,
                        run_id,
                        message_id,
                        result,
                    }
                })
            }
            Message::FollowUpRestored {
                environment,
                thread_id,
                run_id,
                message_id,
                result,
            } => {
                if state.environment().map(|env| env.id) != environment
                    || state
                        .workspace
                        .threads
                        .get(&thread_id)
                        .and_then(|thread| thread.recoverable_follow_up(run_id, &message_id))
                        .is_none()
                    || !self.can_restore_follow_up(&thread_id)
                {
                    return Action::Task(Task::none());
                }
                match result {
                    Ok(draft) => {
                        let restore = self.composer.restore_edit_draft(
                            &state.workspace,
                            draft.project,
                            thread_id,
                            &draft.prompt,
                            draft.files,
                        );
                        Task::batch([restore, self.composer.focus_restored_draft()])
                            .map(Message::Composer)
                    }
                    Err(error) => {
                        self.notifications
                            .show_error_message(i18n::transcript().restore_follow_up, error);
                        Task::none()
                    }
                }
            }
            Message::RetryFinished(thread_id, result) => {
                if self.thread.as_ref() == Some(&thread_id)
                    && let Err(error) = result
                {
                    self.notifications
                        .show_error_message(i18n::composer().send_failed, error);
                }
                Task::none()
            }
            Message::Transcript(transcript::Message::RetryUnsent { thread_id, run_id }) => {
                let current = state.workspace.threads.get(&thread_id);
                if self.thread.as_ref() != Some(&thread_id)
                    || self.agents.active()
                    || current
                        .and_then(|t| t.retryable_unsent())
                        .is_none_or(|run| run.id != run_id)
                {
                    return Action::Task(Task::none());
                }
                let remote = state.remote.clone();
                let session = state.session.clone();
                Task::future(async move {
                    let result = if let Some(remote) = remote {
                        remote.retry_unsent(&thread_id, run_id).await
                    } else if let Some(session) = session {
                        session.retry_unsent(&thread_id, run_id)
                    } else {
                        return Message::RetryFinished(
                            thread_id,
                            Err(i18n::composer().workspace_unavailable.into()),
                        );
                    };
                    Message::RetryFinished(thread_id, result.map_err(|error| error.to_string()))
                })
            }
            Message::Checkout(event) => self.update_checkout(event, state),
            Message::Transcript(transcript::Message::Fork { thread_id, point }) => {
                if self.thread.as_ref() == Some(&thread_id)
                    && !self.agents.active()
                    && !self.thread_actions.forking.contains(&thread_id)
                    && self.pending_fork.is_none()
                {
                    let mut form = checkout::Dialog::fork(thread_id, point);
                    if form.ready(state, &self.composer) {
                        self.composer.close_picker();
                        let check = form.check_rollback(state);
                        self.checkout = Some(form);
                        return Action::Task(check);
                    }
                }
                Task::none()
            }
            Message::Transcript(message) => {
                let thread = self
                    .thread
                    .as_ref()
                    .and_then(|id| state.workspace.threads.get(id))
                    .map(std::sync::Arc::as_ref);
                self.transcript
                    .update(
                        message,
                        thread,
                        state.session.as_ref().map(Session::attachment_storage),
                    )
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
                    .and_then(|id| state.workspace.threads.get(id))
                    .map(std::sync::Arc::as_ref);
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
            Message::Details(details::Message::Agents(details::agents::Message::OpenThread(
                id,
            ))) => self.open_thread_by_id(id, state),
            Message::Details(details::Message::Agents(details::agents::Message::Select(id))) => {
                let parent = self
                    .thread
                    .as_ref()
                    .and_then(|id| state.workspace.threads.get(id))
                    .map(std::sync::Arc::as_ref);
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
            Message::CheckoutChanged(path, stats) => {
                if self.checkout_path(state) == Some(path.as_path()) {
                    let details_default = self.details_default(settings.preferences.show_details);
                    let details = if self.details.visible(details_default) {
                        self.details
                            .refresh_checkout(stats.clone())
                            .map(Message::Details)
                    } else {
                        Task::none()
                    };
                    Task::batch([
                        details,
                        self.right_panel
                            .refresh_diff(state.session.as_ref(), stats)
                            .map(Message::RightPanel),
                    ])
                } else {
                    Task::none()
                }
            }
            Message::Details(details::Message::SideChats(msg)) => match msg {
                details::side_chats::Message::OpenInPanel(id) => {
                    self.open_side_chat_in_panel(id, state, appearance, cs)
                }
                details::side_chats::Message::OpenInMain(id) => {
                    let (close_task, _) = self.right_panel.close_side_chat_tab(
                        &id,
                        false,
                        state.session.as_ref(),
                        &state.workspace,
                    );
                    Task::batch([
                        close_task.map(Message::RightPanel),
                        self.open_thread_by_id(id, state),
                    ])
                }
                other => {
                    if let Some(delete_id) = self
                        .details
                        .update_side_chat(other, settings.preferences.confirm_delete)
                    {
                        let (close_task, _) = self.right_panel.close_side_chat_tab(
                            &delete_id,
                            false,
                            state.session.as_ref(),
                            &state.workspace,
                        );
                        let delete_task =
                            state.session.as_ref().map_or_else(Task::none, |session| {
                                self.thread_actions
                                    .mutate(session, delete_id, ThreadMutation::Delete)
                                    .map(Message::ThreadActions)
                            });
                        Task::batch([close_task.map(Message::RightPanel), delete_task])
                    } else {
                        Task::none()
                    }
                }
            },
            Message::Details(details::Message::OpenDiff) => match self.update_right_panel(
                right_panel::Message::Open(Surface::Diff),
                state,
                settings,
                appearance,
                cs,
            ) {
                Ok(task) => task,
                Err(model) => return Action::ToggleFavorite(model),
            },
            Message::Details(message) => {
                let details_default = self.details_default(settings.preferences.show_details);
                self.details
                    .update(message, details_default, state.project_service())
                    .map(Message::Details)
            }
            Message::RightPanel(message) => {
                match self.update_right_panel(message, state, settings, appearance, cs) {
                    Ok(task) => task,
                    Err(model) => return Action::ToggleFavorite(model),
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
                    .update(
                        message,
                        terminal_connection::connector(state),
                        appearance,
                        cs,
                    )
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
        if (old_layout != self.right_panel.layout()
            || old_terminal_dock != self.terminal.dock()
            || resized
            || layout_toggled)
            && self.right_panel.layout() != right_panel::Layout::Expanded
        {
            return Action::Task(Task::batch([
                task,
                self.transcript.resume().map(Message::Transcript),
            ]));
        }
        Action::Task(task)
    }

    fn open_picker(&mut self, state: &Backend, settings: &Settings) -> Task<Message> {
        self.sidebar.dismiss();
        self.composer.close_picker();
        self.search = search::Search::Closed;
        let cwd = std::env::current_dir().unwrap_or_default();
        let base_dir = settings.default_projects_dir.as_deref();
        let (picker, task) = match &state.remote {
            Some(remote) => picker::Picker::remote(remote.clone()),
            None => picker::Picker::sources(base_dir, cwd),
        };
        self.picker = Some(picker);
        task.map(Message::Picker)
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
        self.checkout = None;
        self.pending_fork = None;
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
                Task::batch([self.sync_inner(state, false), focus, mark_read])
            } else {
                Task::batch([focus, mark_read])
            };
        }
        let keep_exiting_transcript = motion::is_enabled()
            && self.project.is_some()
            && self.thread.is_some()
            && thread.is_none();
        self.search = search::Search::Closed;
        self.project = Some(project);
        self.thread = thread;
        if !keep_exiting_transcript {
            self.transcript.reset();
        }
        Task::batch([
            self.sync_inner(state, keep_exiting_transcript),
            focus,
            mark_read,
        ])
    }

    fn record_location(&mut self) {
        if let Some(project) = &self.project {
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
        let previous_project = self.project.clone();
        let previous_thread = self.thread.clone();
        let task = self.select_thread_by_id(id, state);
        self.sync_draft_dock(previous_project.as_ref(), previous_thread.as_deref(), None);
        task
    }

    fn select_thread_by_id(&mut self, id: String, state: &Backend) -> Task<Message> {
        let thread = match state.workspace.threads.try_get(&id) {
            Ok(thread) => thread,
            Err(error) => {
                self.show_settings_error(error.to_string());
                return Task::none();
            }
        };
        let project = thread.and_then(|thread| state.workspace.projects.get(&thread.project_id));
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

    pub(super) fn show_session_omissions(&mut self, count: usize) {
        self.notifications
            .show_information_message(&i18n::current().session_omissions(count));
    }

    pub(super) fn show_migration_notice(&mut self, message: &str, failed: bool) {
        if failed {
            self.notifications
                .show_error_message(i18n::workbench().migrate_title, message.to_owned());
        } else {
            self.notifications.show_information_message(message);
        }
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

    fn open_side_chat_in_panel(
        &mut self,
        thread_id: String,
        state: &Backend,
        appearance: Appearance,
        cs: Colors,
    ) -> Task<Message> {
        self.composer.close_picker();
        let (panel, terminal) =
            self.right_panel
                .open_side_chat(thread_id, state.session.as_ref(), &state.workspace);
        self.apply_terminal_action(panel, terminal, state, appearance, cs)
    }

    fn apply_terminal_action(
        &mut self,
        panel: Task<right_panel::Message>,
        terminal: Option<right_panel::TerminalAction>,
        state: &Backend,
        appearance: Appearance,
        cs: Colors,
    ) -> Task<Message> {
        let dock = self.terminal.dock();
        let right = Some(terminal::Dock::Right);
        let action = match terminal {
            Some(right_panel::TerminalAction::Add) if dock == right => Some(terminal::Message::Add),
            Some(right_panel::TerminalAction::Show | right_panel::TerminalAction::Add) => {
                Some(terminal::Message::OpenRight)
            }
            Some(right_panel::TerminalAction::Select(number)) if dock == right => {
                Some(terminal::Message::Select(number))
            }
            Some(right_panel::TerminalAction::Hide) if dock == right => {
                Some(terminal::Message::Hide)
            }
            _ => None,
        };
        let terminal = action.map_or_else(Task::none, |message| {
            self.terminal
                .update(
                    message,
                    terminal_connection::connector(state),
                    appearance,
                    cs,
                )
                .map(Message::Terminal)
        });
        Task::batch([panel.map(Message::RightPanel), terminal])
    }

    fn update_right_panel(
        &mut self,
        message: right_panel::Message,
        state: &Backend,
        settings: &Settings,
        appearance: Appearance,
        cs: Colors,
    ) -> Result<Task<Message>, ModelSelection> {
        if matches!(
            message,
            right_panel::Message::Open(_)
                | right_panel::Message::Select(_)
                | right_panel::Message::SelectTerminal(_)
                | right_panel::Message::NewTerminal
                | right_panel::Message::NewSideChat
        ) {
            self.composer.close_picker();
        }
        let update = self.right_panel.update(message, state, settings);
        self.finish_right_panel_update(update, state, settings, appearance, cs)
    }

    fn finish_right_panel_update(
        &mut self,
        update: right_panel::Update,
        state: &Backend,
        settings: &Settings,
        appearance: Appearance,
        cs: Colors,
    ) -> Result<Task<Message>, ModelSelection> {
        let base = self.apply_terminal_action(update.task, update.terminal, state, appearance, cs);
        let Some(effect) = update.effect else {
            return Ok(base);
        };
        let extra = match effect {
            right_panel::Effect::AddReference(reference) => self
                .composer
                .add_reference(reference)
                .map(Message::Composer),
            right_panel::Effect::AddFileToChat(path) => {
                self.composer.append_file(path).map(Message::Composer)
            }
            right_panel::Effect::AddSideChatToChat(side_id) => {
                if let (Some(session), Some(side_thread)) = (
                    state.session.as_ref(),
                    state.workspace.threads.get(&side_id),
                ) {
                    let link = session
                        .environment()
                        .thread_markdown_link(&side_id, &side_thread.title);
                    self.composer.append_text(link).map(Message::Composer)
                } else {
                    Task::none()
                }
            }
            right_panel::Effect::PromoteSideChat(side_id) => self.open_thread_by_id(side_id, state),
            right_panel::Effect::ToggleFavorite(model) => {
                return Err(model);
            }
            right_panel::Effect::Preview(origin, selection) => {
                let origin = match origin {
                    Some(id) => gallery::Origin::SideChat(id),
                    None => gallery::Origin::Main,
                };
                self.open_gallery(selection, origin)
            }
            right_panel::Effect::OpenInBrowser(path) => Self::open_html(state, path, None),
            right_panel::Effect::Transcript(msg) => match msg {
                transcript::Message::TableCopyFailed(error) => {
                    self.notifications
                        .show_error_message(i18n::transcript().table_copy_failed, error);
                    Task::none()
                }
                transcript::Message::Html(event) => self.html_event(event, state),
                transcript::Message::OpenVisualization(document) => Task::perform(
                    crate::app::backend::blocking(move || document.open()),
                    Message::FileOpened,
                ),
                transcript::Message::OpenInBrowser {
                    path,
                    remote_thread,
                } => Self::open_html(state, path, remote_thread),
                transcript::Message::OpenFileInEditor(link) => self.open_file_in_editor(link),
                transcript::Message::RevealFile(path) => {
                    Task::perform(file_actions::Open::Reveal.run(path), Message::FileOpened)
                }
                transcript::Message::OpenExternalLink(link) => {
                    self.open_transcript_link(&link, state, false)
                }
                transcript::Message::OpenLink(link) => self.open_transcript_link(
                    &link,
                    state,
                    settings.preferences.pull_requests_in_app,
                ),
                transcript::Message::OpenThread(id) => self.open_thread_by_id(id, state),
                _ => Task::none(),
            },
            right_panel::Effect::ComposerNotice(notice) => {
                self.notifications.show_composer_notice(notice);
                Task::none()
            }
            right_panel::Effect::Error(error) => {
                self.notifications
                    .show_error_message(i18n::panels().surface_side_chat, error);
                Task::none()
            }
        };
        Ok(Task::batch([base, extra]))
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
            .environment()
            .map(|environment| environment.id.to_string());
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
        if let Some(target) = state.workspace.threads.get(&target_id) {
            if let Some(side) = target.side_chat.as_ref() {
                let parent_id = side.parent_id.clone();
                let select = self.open_thread_by_id(parent_id, state);
                let (open, _) = self.right_panel.open_side_chat(
                    target_id,
                    state.session.as_ref(),
                    &state.workspace,
                );
                return Task::batch([select, open.map(Message::RightPanel)]);
            }
            return self.open_thread_by_id(target_id, state);
        }
        Task::none()
    }

    fn open_html(
        state: &Backend,
        path: std::path::PathBuf,
        remote_thread: Option<String>,
    ) -> Task<Message> {
        match (state.remote.as_ref(), remote_thread) {
            (None, None) => {
                Task::perform(file_actions::Open::Browser.run(path), Message::FileOpened)
            }
            (Some(client), Some(thread)) => {
                let client = client.clone();
                Task::perform(
                    async move { client.open_html(&thread, &path).await },
                    Message::FileOpened,
                )
            }
            // Discard a stale click if the user has switched environments.
            _ => Task::none(),
        }
    }

    fn open_transcript_link(
        &mut self,
        link: &str,
        state: &Backend,
        in_app_pull_requests: bool,
    ) -> Task<Message> {
        if let Some(quote) = ice::prompt_context::Citation::parse(link) {
            if !state
                .environment()
                .is_some_and(|env| env.id.to_string() == quote.environment)
                || !state
                    .workspace
                    .threads
                    .get(&quote.thread)
                    .is_some_and(|thread| {
                        thread.runs.iter().any(|run| {
                            run.replies
                                .iter()
                                .any(|reply| reply.id.to_string() == quote.message)
                        })
                    })
            {
                self.notifications
                    .show_warning_message(i18n::composer().source_missing);
                return Task::none();
            }
            let select = if self.thread.as_ref() == Some(&quote.thread) {
                Task::none()
            } else {
                self.open_thread_by_id(quote.thread.clone(), state)
            };
            return select.chain(Task::done(Message::Transcript(
                transcript::Message::JumpQuote(quote.into()),
            )));
        }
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
        let Some(project) = &self.project else {
            return Task::none();
        };
        let root = self.checkout_path(state).unwrap_or(&project.root);
        if let Some(remote) = &state.remote {
            let href = link
                .strip_prefix("file://")
                .filter(|s| s.starts_with('/'))
                .unwrap_or(link);
            let Some((path, position)) = file_actions::parse_link(href) else {
                self.notifications
                    .show_warning_message(i18n::workbench().could_not_open_link);
                return Task::none();
            };
            if link.starts_with("sandbox:/mnt/data/")
                && let Some(thread) = self.thread.clone()
            {
                return Task::perform(
                    ice_desktop_panels::files::save_remote_file(remote.clone(), thread, path),
                    Message::FileOpened,
                );
            }
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if relative.components().any(|part| {
                !matches!(
                    part,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            }) {
                self.notifications
                    .show_warning_message(i18n::workbench().could_not_open_file);
                return Task::none();
            }
            return self
                .right_panel
                .show_project_file_at(
                    state,
                    relative.to_owned(),
                    file_actions::location(&position),
                )
                .map(Message::RightPanel);
        }
        let Some(target) = file_actions::Link::resolve(link, root) else {
            return Task::none();
        };
        let Some(path) = target.relative else {
            return self.open_file_in_editor(target);
        };
        self.right_panel
            .show_project_file_at(state, path, file_actions::location(&target.position))
            .map(Message::RightPanel)
    }

    fn html_event(&mut self, event: HtmlEvent, state: &Backend) -> Task<Message> {
        match event {
            HtmlEvent::Open(card, reference) => {
                self.html_dialog = Some(HtmlDialog::open(&card, reference))
            }
            HtmlEvent::Close => self.html_dialog = None,
            HtmlEvent::Zoom(steps) => {
                if let Some(dialog) = &mut self.html_dialog {
                    dialog.zoom(steps);
                }
            }
            HtmlEvent::Page(html_render::Action::Link(link)) => {
                return self.open_transcript_link(&link, state, false);
            }
            HtmlEvent::Page(html_render::Action::Images(images, index)) => {
                let items = images
                    .into_iter()
                    .enumerate()
                    .map(|(i, src)| gallery::Item {
                        name: format!("Image {}", i + 1),
                        source: gallery::Source::Html(src),
                    })
                    .collect();
                return self
                    .open_gallery(gallery::Selection { items, index }, gallery::Origin::Main);
            }
            HtmlEvent::Page(html_render::Action::Copy(value)) => {
                return iced::clipboard::write(value);
            }
        }
        Task::none()
    }

    pub(super) fn gallery_open(&self) -> bool {
        self.gallery.is_some()
    }

    fn open_gallery(
        &mut self,
        selection: gallery::Selection,
        origin: gallery::Origin,
    ) -> Task<Message> {
        if selection.current().is_none() {
            return Task::none();
        }
        let (gallery, capture) = gallery::Gallery::open(selection, origin);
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
            gallery::Event::LoadDetail(id, original) => {
                return gallery.load_detail(id, original).map(Message::Gallery);
            }
            gallery::Event::DetailLoaded(id, handle) => gallery.detail_loaded(id, handle),
            gallery::Event::Step(forward) => {
                gallery.step(forward);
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
            source: gallery::Source::Markdown(source) | gallery::Source::Html(source),
            ..
        }) = gallery.selection.current()
        else {
            return Task::none();
        };
        match &gallery.origin {
            gallery::Origin::Agent => self
                .agents
                .transcript
                .images
                .load(source, retry)
                .map(|msg| Message::Agents(agents::Message::Transcript(msg))),
            gallery::Origin::Main => self
                .transcript
                .images
                .load(source, retry)
                .map(Message::Transcript),
            gallery::Origin::SideChat(thread_id) => self
                .right_panel
                .load_side_chat_image(thread_id, source, retry)
                .map(Message::RightPanel),
        }
    }

    fn can_restore_follow_up(&mut self, thread_id: &str) -> bool {
        if self.thread.as_deref() != Some(thread_id) || self.agents.active() {
            return false;
        }
        if !self.composer.can_restore_in_place() {
            self.notifications
                .show_warning_message(i18n::transcript().draft_occupied);
            return false;
        }
        true
    }

    fn update_composer(
        &mut self,
        message: composer::Message,
        state: &Backend,
        settings: &Settings,
    ) -> Action {
        if let composer::Message::OpenCitation(link) = message {
            return Action::Task(self.open_transcript_link(&link, state, false));
        }
        let thread = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id))
            .map(std::sync::Arc::as_ref);
        if thread.is_some_and(|thread| {
            thread.rollback_pending() || thread.metadata.native_handoff_id.is_some()
        }) && matches!(
            message,
            composer::Message::Send
                | composer::Message::SendAlternate
                | composer::Message::SendQueued { .. }
                | composer::Message::ResumeQueue(_)
                | composer::Message::CompactContext(_)
        ) {
            return Action::Task(Task::none());
        }
        let service = state
            .remote
            .as_ref()
            .map(composer::Service::Remote)
            .or_else(|| {
                state
                    .session
                    .as_ref()
                    .map(|session| composer::Service::Local(session))
            });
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
                Action::Task(self.open_gallery(selection, gallery::Origin::Main))
            }
            composer::Action::SideChat { prompt, files } => {
                let Some(parent_id) = self.thread.clone() else {
                    return Action::Task(Task::none());
                };
                self.composer.close_picker();
                let appearance = settings.app_theme.appearance();
                let cs = settings.app_theme.colors();
                let update = self
                    .right_panel
                    .start_side_chat_with_prompt(&parent_id, prompt, files, state, settings);
                match self.finish_right_panel_update(update, state, settings, appearance, cs) {
                    Ok(task) => Action::Task(task),
                    Err(model) => Action::ToggleFavorite(model),
                }
            }
            composer::Action::None => Action::Task(Task::none()),
            composer::Action::Task(task) => Action::Task(task.map(Message::Composer)),
            composer::Action::Notify(notice, task) => {
                self.notifications.show_composer_notice(notice);
                Action::Task(task.map(Message::Composer))
            }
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
                Action::Task(self.sync_inner(state, false))
            }
        }
    }

    pub(super) fn focus_composer(&self) -> Task<Message> {
        self.composer.focus().map(Message::Composer)
    }

    pub(super) fn last_thread(&self, state: &Backend) -> String {
        self.thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id))
            .map(|thread| thread.title.clone())
            .or_else(|| self.project.as_ref().map(|project| project.title.clone()))
            .unwrap_or_default()
    }

    pub(super) fn selected_thread_id(&self) -> Option<&str> {
        self.thread.as_deref()
    }

    pub(super) fn transcript_cache_stats(&self) -> transcript::CacheStats {
        self.transcript.cache_stats()
    }

    pub(super) fn sidebar_view<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
    ) -> sidebar::View<'a> {
        sidebar::View {
            environments: None,
            peers: Vec::new(),
            pressed_thread: &self.pressed_thread,
            updates: &settings.desktop_updates,
            window_scale_factor: settings.window_scale_factor,
            jump_enabled: self.can_jump()
                && !settings.is_open()
                && !settings.desktop_updates.confirming(),
            keybindings: &settings.keybindings,
            workspace: &state.workspace,
            providers: state.providers.as_ref(),
            project_icons: &state.project_icons,
            export_access: state.export_access(),
            can_handoff_native: state.can_handoff_native(),
            can_import_session: state.can_import_session(),
            can_migrate_session: state.can_migrate_session(),
            remote: state.remote.is_some(),
            project: self.project.as_ref().map(|project| project.id.as_str()),
            thread: self
                .thread
                .as_deref()
                .map(|id| listed_ancestor(&state.workspace, id)),
            drafts: self.composer.draft_rows(|id| self.terminal.has_tabs(id)),
            group_threads: settings.preferences.group_threads,
            project_order: settings.preferences.project_order,
            working_section: settings.preferences.working_section,
            confirm_unpin: settings.preferences.confirm_unpin,
            confirm_archive: settings.preferences.confirm_archive,
            confirm_delete: settings.preferences.confirm_delete,
            environment: state.environment(),
            auto_settle: settings.preferences.auto_settle_threads,
            branches: &self.thread_actions.branches,
            regenerating: &self.thread_actions.regenerating,
        }
    }

    fn can_jump(&self) -> bool {
        self.sidebar.can_jump()
            && self.checkout.is_none()
            && self.export.is_none()
            && self.right_panel.layout() != right_panel::Layout::Expanded
            && !self.composer.picker_open()
            && matches!(
                self.search,
                search::Search::Closed | search::Search::Find { .. }
            )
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
        self.view_with_sidebar(
            state,
            settings,
            viewport,
            maximized,
            self.sidebar_view(state, settings),
        )
    }

    pub(super) fn view_with_sidebar<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        viewport: Viewport,
        maximized: bool,
        sidebar_view: sidebar::View<'a>,
    ) -> Element<'a, Message> {
        html_render::scale_factor(settings.window_scale_factor);
        let appearance = settings.app_theme.appearance();
        let cs = settings.app_theme.colors();
        let mut preferences = settings.preferences;
        preferences.appearance = appearance;
        let width = viewport.width;
        let project = self.project.as_ref();
        let thread: Option<&Thread> = self
            .thread
            .as_ref()
            .and_then(|id| state.workspace.threads.get(id))
            .map(std::sync::Arc::as_ref);
        let sidebar_width = self.sidebar.width(width);
        let layout = self.right_panel.layout();
        let right_animating = self.right_panel.is_layout_animating();
        let surfaces = self.right_panel_availability(state);
        let (split_ratio, lower, upper) = self.right_panel.split(width, sidebar_width);
        let active_ratio = self.right_panel.animated_ratio(split_ratio);
        let show_split = layout == right_panel::Layout::Split || right_animating;
        // The resizable divider takes one pixel out of the available width.
        let available = (width - 1.0).max(0.0);
        let visible_left = if show_split {
            available * active_ratio
        } else {
            width
        };
        let (workspace_width, right_panel_width) =
            self.right_panel.layout_widths(width, split_ratio);
        let conversation_width = (workspace_width - sidebar_width).max(0.0);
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
        let details_default = self.details_default(preferences.show_details);
        let show_details = (details_fit && self.current_path().is_some())
            .then(|| self.details.visible(details_default));
        let details_open = show_details.unwrap_or(false);
        let details_progress = if show_details.is_some() {
            self.details.progress(details_default)
        } else {
            0.0
        };
        let right_header = |header_width| {
            self.right_header(&state.workspace, maximized, surfaces, header_width, cs)
        };
        let (header, body): (Element<'a, Message>, Element<'a, Message>) = if layout
            == right_panel::Layout::Expanded
            && !right_animating
        {
            (
                right_header(width),
                split_slot::second_only(self.with_bottom_terminal(
                    self.right_surface(
                        state,
                        settings,
                        surfaces,
                        preferences,
                        right_panel_width,
                        viewport,
                        cs,
                    ),
                    settings,
                    appearance,
                    cs,
                ))
                .into(),
            )
        } else {
            let sidebar = self
                .sidebar
                .view(&sidebar_view, sidebar_width, cs)
                .map(Message::Sidebar);
            let header_window_controls = layout == right_panel::Layout::Closed;
            let header = self.header(
                (&sidebar_view, sidebar_width),
                thread,
                show_details,
                header_window_controls,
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
                    details_open,
                    details_progress,
                    Viewport::new(conversation_width, viewport.height),
                )
            } else {
                self.empty(state, cs)
            };
            // Keep the same widget tree while the panel moves. Replacing the
            // split with a row would reset editor focus and transcript scroll.
            let (min, max) = sidebar::Sidebar::width_limits(width);
            let left: Element<'_, Message> = if sidebar_view.environments.is_some()
                && sidebar_width >= min
                && sidebar_width <= max
                && min < max
            {
                let (_, limit) = sidebar::Sidebar::width_limits(workspace_width);
                let max = limit.max(sidebar_width);
                resizable(sidebar, body)
                    .axis(Axis::Horizontal)
                    .ratio(sidebar_width / workspace_width)
                    .limits(min / workspace_width, max / workspace_width)
                    .grip(true)
                    .on_resize(move |ratio| {
                        Message::Sidebar(sidebar::Message::Navigate(
                            sidebar::Navigation::Environment(
                                ice_desktop_environments::Event::Resize(ratio * workspace_width),
                            ),
                        ))
                    })
                    .into()
            } else {
                row![sidebar, body].width(Fill).height(Fill).into()
            };
            let left = motion::clipped_width(visible_left, workspace_width, left)
                .interactive(layout != right_panel::Layout::Expanded);
            if show_split {
                let left_header_width = visible_left.min((width - RIGHT_HEADER_MIN_WIDTH).max(0.0));
                let header = if layout == right_panel::Layout::Closed {
                    header
                } else if right_animating {
                    let layout_width = (width * split_ratio).max(sidebar_width);
                    row![
                        motion::clipped_width(left_header_width, layout_width, header)
                            .height(titlebar::HEIGHT)
                            .interactive(layout != right_panel::Layout::Expanded),
                        right_header(width - left_header_width),
                    ]
                    .width(Fill)
                    .into()
                } else {
                    row![
                        container(header).width(left_header_width),
                        right_header(width - left_header_width),
                    ]
                    .width(Fill)
                    .into()
                };
                let (min_limit, max_limit) = if right_animating {
                    (lower.min(active_ratio), upper.max(active_ratio))
                } else {
                    (lower, upper)
                };
                let right = motion::clipped_width(
                    available - visible_left,
                    right_panel_width,
                    self.right_surface(
                        state,
                        settings,
                        surfaces,
                        preferences,
                        right_panel_width.max(312.0),
                        viewport,
                        cs,
                    ),
                )
                .interactive(layout != right_panel::Layout::Closed);
                let body = split_slot::split(
                    resizable(left, right)
                        .axis(Axis::Horizontal)
                        .ratio(active_ratio)
                        .limits(min_limit, max_limit)
                        .grip(true)
                        .on_resize(|ratio| {
                            Message::RightPanel(right_panel::Message::Resize(ratio))
                        }),
                );
                (header, body.into())
            } else {
                (header, split_slot::first_only(left).into())
            }
        };
        let content = container(column![header, body].width(Fill).height(Fill))
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.background));
        let content = thread_drag::area(content.into(), self, state, sidebar_width, cs);
        let mut layers = Stack::new().push(content);
        if !maximized {
            layers = layers.push(titlebar::resize_border().map(Message::Titlebar));
        }
        let base = self.checkout_overlay(layers.into(), state, cs);
        let base = self.export_overlay(base, cs);
        let base = self.search.palette(
            base,
            search::PaletteContext {
                workspace: &state.workspace,
                project: self.project.as_ref(),
                can_find: self.thread.is_some() && !self.agents.active(),
                bindings: &settings.keybindings,
            },
            viewport,
            cs,
            Message::Search,
        );
        let base =
            picker::Picker::overlay(self.picker.as_ref(), base, viewport, cs, Message::Picker);
        let base = settings.overlay(
            base,
            viewport,
            &state.settings_context(settings),
            cs,
            Message::Settings,
        );
        let base =
            HtmlDialog::overlay(self.html_dialog.as_ref(), base, viewport, cs, Message::Html);
        let markdown = self
            .gallery
            .as_ref()
            .and_then(|g| match &g.selection.current()?.source {
                gallery::Source::Markdown(source) | gallery::Source::Html(source) => {
                    match &g.origin {
                        gallery::Origin::Agent => self.agents.transcript.images.get(source),
                        gallery::Origin::Main => self.transcript.images.get(source),
                        gallery::Origin::SideChat(thread_id) => {
                            self.right_panel.side_chat_image(thread_id, source)
                        }
                    }
                }
                _ => None,
            });
        let base = gallery::Gallery::overlay(
            self.gallery.as_ref(),
            base,
            markdown,
            viewport,
            Message::Gallery,
        );
        self.notifications.overlay(base)
    }

    #[allow(clippy::too_many_arguments)]
    fn header<'a>(
        &'a self,
        (sidebar_view, sidebar_width): (&sidebar::View<'_>, f32),
        thread: Option<&'a Thread>,
        show_details: Option<bool>,
        window_controls: bool,
        cs: Colors,
        maximized: bool,
        width: f32,
    ) -> Element<'a, Message> {
        let brand = self
            .sidebar
            .header(
                sidebar_view.new_thread(),
                self.history.can_go_back(sidebar_view.workspace),
                self.history.can_go_forward(sidebar_view.workspace),
                sidebar_width,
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
            let icon = match project {
                Some(project) => sidebar_view.project_icon(project),
                None => style::project_icon(name).into(),
            };
            let label = row![
                icon,
                container(
                    style::ui_text(sidebar::short(name, if compact { 7 } else { 30 }))
                        .size(style::text_size())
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
                    .on_press_maybe(sidebar_view.new_thread().map(Message::Sidebar)),
            );
        }
        if let (Some(thread), Some(project)) = (thread, project) {
            let subagent_ancestors = if thread.is_subagent() {
                subagent_ancestor_chain(sidebar_view.workspace, thread)
            } else if let Some(parent) = thread
                .side_chat
                .as_ref()
                .and_then(|side| sidebar_view.workspace.threads.get(&side.parent_id))
            {
                vec![parent.as_ref()]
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
            if thread.is_subagent() || thread.is_side_chat() {
                let icon = if thread.is_side_chat() {
                    lucide::MESSAGES_SQUARE
                } else {
                    lucide::BOT
                };
                let label = row![
                    icon.sized(13).color(cs.muted),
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
        if window_controls {
            panels = panels
                .push(self.terminal_toggle())
                .push(self.right_panel_toggle());
        }
        let environment = sidebar_view
            .environments
            .as_ref()
            .and_then(|overview| overview.title(width, cs))
            .map(|title| {
                title.map(|event| {
                    Message::Sidebar(sidebar::Message::Navigate(
                        sidebar::Navigation::Environment(event),
                    ))
                })
            });
        let main_bar = row![
            trail,
            environment,
            panels.padding([0, 8]),
            window_controls.then(|| titlebar::divider(cs)),
            window_controls.then(|| titlebar::window_buttons(maximized, cs).map(Message::Titlebar)),
        ]
        .align_y(Center)
        .width(Fill)
        .height(Fill);
        let main = container(main_bar)
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.toolbar));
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
        let thread = self
            .thread
            .as_deref()
            .and_then(|id| state.workspace.threads.get(id));
        let recorded = thread.is_some_and(|thread| {
            thread
                .local_runs()
                .iter()
                .rev()
                .any(|run| run.diff.is_some())
        });
        let side_chat = thread.is_some_and(|thread| {
            !thread.is_side_chat() && !thread.is_subagent() && thread.metadata.archived_at.is_none()
        });
        right_panel::Availability {
            terminal: self.terminal_available(),
            files: self.picker.is_none() && self.project.is_some() && state.environment().is_some(),
            git: (workspace_ready && (self.right_panel.git_available() || recorded))
                || (self.picker.is_none()
                    && self.project.is_some()
                    && state
                        .remote
                        .as_ref()
                        .is_some_and(|remote| remote.allows("filesystem:read"))),
            pull_request: workspace_ready && self.right_panel.git_available(),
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

    fn right_header<'a>(
        &'a self,
        workspace: &'a Workspace,
        maximized: bool,
        available: right_panel::Availability,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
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
        let tabs = self
            .right_panel
            .tabs(workspace, &self.terminal, cs)
            .map(|tabs| {
                container(tabs.map(Message::RightPanel))
                    .max_width((width - RIGHT_HEADER_CONTROLS_WIDTH).max(0.0))
            });
        let bar = row![
            tabs,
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

    #[allow(clippy::too_many_arguments)]
    fn right_surface<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        available: right_panel::Availability,
        preferences: settings::Preferences,
        panel_width: f32,
        viewport: Viewport,
        colors: Colors,
    ) -> Element<'a, Message> {
        let appearance = preferences.appearance;
        if self.right_panel.active() == Some(&Surface::Terminal)
            && self.terminal.dock() == Some(terminal::Dock::Right)
        {
            self.terminal
                .view(
                    appearance,
                    colors,
                    self.is_layout_animating(),
                    settings.terminal_font(),
                )
                .map(Message::Terminal)
        } else {
            self.right_panel
                .view(
                    state,
                    settings,
                    preferences,
                    panel_width,
                    viewport,
                    available,
                    colors,
                )
                .map(Message::RightPanel)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn conversation<'a>(
        &'a self,
        state: &'a Backend,
        settings: &'a Settings,
        appearance: Appearance,
        cs: Colors,
        thread: Option<&'a Thread>,
        details_open: bool,
        details_progress: f32,
        viewport: Viewport,
    ) -> Element<'a, Message> {
        let mut preferences = settings.preferences;
        preferences.appearance = appearance;
        let paper_width = viewport.width;
        let details_width = details::width(paper_width);
        let trailing = motion::lerp(
            CONTENT_GUTTER,
            details_width + DETAILS_RIGHT_INSET + DETAILS_GAP,
            details_progress,
        );
        let viewing_agent = self.agents.active();
        let pending = self.composer.pending().filter(|_| !viewing_agent);
        let project_draft = self.thread.is_none() && pending.is_none() && !viewing_agent;
        let dock_progress = self.draft_dock.progress(project_draft);
        let draft_animating = self.draft_dock.is_animating();
        let exiting_thread = if project_draft && draft_animating {
            self.draft_dock
                .exiting_thread
                .as_deref()
                .and_then(|id| state.workspace.threads.get(id))
                .map(std::sync::Arc::as_ref)
        } else {
            None
        };
        let displayed = if viewing_agent {
            self.agents.thread()
        } else {
            thread
                .or_else(|| {
                    state
                        .workspace
                        .threads
                        .get(&pending?.thread)
                        .map(std::sync::Arc::as_ref)
                })
                .or(exiting_thread)
        };
        let transcript_state = if viewing_agent {
            &self.agents.transcript
        } else {
            &self.transcript
        };
        let rail = displayed.filter(|thread| thread.runs.len() > 1);
        let leading = rail.map_or(CONTENT_GUTTER, |_| transcript::RAIL_WIDTH + 3.0);

        let draft_measure = preferences.typography.input_size();
        let draft_max_width =
            chat_max_width(preferences.chat_width, paper_width, draft_measure, true);
        let (draft_left, draft_chat_width) =
            place_column(paper_width, CONTENT_GUTTER, trailing, draft_max_width);

        let conv_measure = preferences.typography.chat_size();
        let conv_max_width =
            chat_max_width(preferences.chat_width, paper_width, conv_measure, false);
        let (conv_left, conv_chat_width) =
            place_column(paper_width, leading, trailing, conv_max_width);

        let composer_width = motion::lerp(draft_chat_width, conv_chat_width, dock_progress);
        let message_column = transcript::MessageColumn {
            left: conv_left,
            width: conv_chat_width,
        };
        let map_transcript = move |message| {
            if viewing_agent {
                Message::Agents(agents::Message::Transcript(message))
            } else {
                Message::Transcript(message)
            }
        };
        let wt = i18n::workbench();

        let show_draft = (project_draft || draft_animating)
            && (self.project.is_some() || self.draft_dock.exiting_project.is_some());
        let show_timeline = !project_draft || exiting_thread.is_some();

        let (hero_alpha, hero_offset_y, starters_alpha, starters_offset_y) = if project_draft {
            // Reverse (`1.0 -> 0.0`, + New thread): Hero softly materializes above once
            // exiting messages dissolve; starter cards fade in beneath the rising composer
            // in the final ~45% while preserving full clearance below the composer edge.
            let hero_a = ((0.75 - dock_progress) / 0.75).clamp(0.0, 1.0);
            let starters_a = ((0.45 - dock_progress) / 0.45).clamp(0.0, 1.0);
            (
                hero_a,
                -18.0 * (1.0 - hero_a),
                starters_a,
                14.0 * (1.0 - starters_a),
            )
        } else {
            // Forward (`0.0 -> 1.0`, Send first message): Hero drifts upward & fades out
            // in first ~55%; starter cards sink ahead of the composer & fade out in first ~45%.
            let hero_a = (1.0 - dock_progress / 0.55).clamp(0.0, 1.0);
            let starters_a = (1.0 - dock_progress / 0.45).clamp(0.0, 1.0);
            (
                hero_a,
                -26.0 * dock_progress,
                starters_a,
                18.0 * dock_progress,
            )
        };
        let (timeline_alpha, timeline_offset_y) = if !show_timeline {
            (0.0, 0.0)
        } else if project_draft {
            // Reverse exiting conversation: starts opaque at `t = 1.0` (zero first-frame pop)
            // and gently lifts/dissolves away across `1.0 -> 0.55`.
            let tl_a = ((dock_progress - 0.55) / 0.45).clamp(0.0, 1.0);
            (tl_a, -14.0 * (1.0 - tl_a))
        } else if draft_animating {
            let tl_a = ((dock_progress - 0.25) / 0.75).clamp(0.0, 1.0);
            (tl_a, 12.0 * (1.0 - tl_a))
        } else {
            (1.0, 0.0)
        };

        let composer = self
            .composer
            .view(
                state.providers.as_ref(),
                thread,
                crate::app::workbench::composer_settings(settings),
                composer::Defaults::new(
                    &state.workspace,
                    self.project.as_ref().map(|project| project.id.as_str()),
                ),
                Viewport::new(composer_width, viewport.height),
                cs,
            )
            .map(Message::Composer);

        let dock: Element<'a, Message> = if viewing_agent {
            column![
                style::control(wt.back_to_thread, ButtonStyle::Quiet)
                    .on_press(Message::Agents(agents::Message::Open(Vec::new())))
            ]
            .width(Fill)
            .into()
        } else {
            let mut dock = column![].spacing(conv_measure * 0.35).width(Fill);
            if !project_draft
                && let Some(thread) = thread
                && !thread.is_side_chat()
            {
                if let Some(child) = self
                    .sidebar
                    .waiting_subagent(&thread.id)
                    .and_then(|id| state.workspace.threads.get(id))
                {
                    dock = dock.push(child_waiting_banner(child, true, cs));
                } else if let Some((child, has_approval)) =
                    waiting_side_chat(&state.workspace, &thread.id, &self.right_panel)
                {
                    dock = dock.push(child_waiting_banner(child, has_approval, cs));
                }
            }
            if thread.is_some_and(Thread::rollback_pending) {
                dock = dock.push(
                    style::ui_text(i18n::workbench().rollback_pending)
                        .size(style::scaled(13.0))
                        .color(cs.muted),
                );
            } else if let Some(handoff) =
                thread.and_then(|thread| thread.metadata.native_handoff_id)
            {
                dock = dock.push(self.native_handoff_banner(state, handoff, cs));
            } else {
                dock = dock.push(composer);
            }
            if !project_draft
                && state.remote.is_some()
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
            dock.into()
        };

        let draft_project = if project_draft {
            self.project.as_ref()
        } else {
            self.draft_dock
                .exiting_project
                .as_ref()
                .or(self.project.as_ref())
        };
        let (hero, starters): (Element<'a, Message>, Element<'a, Message>) =
            if show_draft && let Some(project) = draft_project {
                let hero_cs = cs.with_alpha(hero_alpha);
                let heading = sidebar::draft_heading(
                    project,
                    &state.workspace,
                    preferences.project_order,
                    draft_chat_width,
                    preferences.typography.input_size(),
                    hero_cs,
                )
                .map(Message::Sidebar);

                let hero_view = container(heading)
                    .center_x(Fill)
                    .padding(Padding::ZERO.bottom(draft_measure * 0.45))
                    .into();

                let starters_cs = cs.with_alpha(starters_alpha);
                let context = self.execution_context(
                    draft_chat_width,
                    state,
                    &project.id,
                    &settings.favorite_models,
                    starters_cs,
                );
                let below = container(context)
                    .padding(Padding::ZERO.top(6.0))
                    .width(Fill)
                    .into();
                (hero_view, below)
            } else {
                (Space::new().into(), Space::new().into())
            };

        let timeline: Element<'a, Message> = if show_timeline {
            let timeline_cs = cs.with_alpha(timeline_alpha);
            let transcript = if viewing_agent && displayed.is_none() {
                message_column
                    .place(self.agents.view_loading(timeline_cs).map(Message::Agents))
                    .height(Fill)
                    .into()
            } else {
                let fork = match displayed {
                    Some(thread)
                        if !viewing_agent && !thread.is_side_chat() && state.can_fork() =>
                    {
                        if self.thread_actions.forking.contains(&thread.id)
                            || self
                                .pending_fork
                                .as_ref()
                                .is_some_and(|fork| fork.source == thread.id)
                        {
                            transcript::ForkButton::Pending
                        } else if state.can_edit_from_here()
                            && thread.can_edit_history()
                            && pending.is_none()
                            && self.composer.can_edit_history()
                        {
                            transcript::ForkButton::ReadyWithEdit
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
                            citation: self.composer.citation_source(),
                            cached_skills: self.composer.cached_skills(
                                displayed.map(|thread| thread.model.instance_id.as_str()),
                                conversation_directory(self.project.as_ref(), displayed),
                            ),
                            side_chat_embedded: false,
                        },
                        state.session.as_ref().map(Session::attachment_storage),
                        timeline_cs,
                        preferences,
                        message_column,
                        fork,
                    )
                    .map(map_transcript)
            };
            let mut timeline = Stack::new().push(transcript);
            if let Some(thread) = rail {
                timeline = timeline.push(
                    transcript_state
                        .rail(thread, timeline_cs)
                        .map(map_transcript),
                );
            }
            container(timeline)
                .padding(Padding::ZERO.right(titlebar::RESIZE_BORDER))
                .width(Fill)
                .height(Fill)
                .into()
        } else {
            Space::new().into()
        };

        let main_stage: Element<'a, Message> = motion::draft_dock_stage(
            motion::DraftDockConfig {
                progress: dock_progress,
                is_draft: project_draft,
                draft_left,
                draft_width: draft_chat_width,
                dock_width: conv_chat_width,
                dock_left: conv_left,
                dock_top_pad: DOCK_TOP_PAD,
                dock_bottom_pad: DOCK_BOTTOM_PAD,
                show_draft,
                show_timeline,
                hero_alpha,
                hero_offset_y,
                hero_interactive: project_draft && hero_alpha > 0.5,
                starters_alpha,
                starters_offset_y,
                starters_interactive: project_draft && starters_alpha > 0.5,
                timeline_alpha,
                timeline_offset_y,
                timeline_interactive: !project_draft && timeline_alpha > 0.5,
            },
            dock,
            timeline,
            hero,
            starters,
        )
        .into();

        // Keep the Scrollable in the same widget tree when the floating details card appears or disappears.
        let mut conversation = Stack::new()
            .push(settings.chat_background())
            .push(main_stage)
            .width(Fill)
            .height(Fill);
        if details_open || details_progress > 0.001 {
            let opacity = motion::popover_opacity(details_progress, details_open);
            let details_cs = cs.with_alpha(opacity);
            let right = self
                .details
                .view(
                    state.session.as_ref().map(|session| session.environment()),
                    &state.workspace,
                    state.providers.as_ref(),
                    thread,
                    details_width,
                    details_cs,
                )
                .map(Message::Details);
            conversation = conversation.push(
                container(motion::popover_reveal(
                    details_progress,
                    details_open,
                    right,
                ))
                .padding(Padding::new(DETAILS_INSET).right(DETAILS_RIGHT_INSET))
                .align_right(Fill),
            );
        }
        if let Some(find) = self
            .search
            .find_bar(thread, cs)
            .map(|bar| bar.map(Message::Search))
        {
            let right_inset = trailing.max(CONTENT_GUTTER + titlebar::RESIZE_BORDER);
            conversation = conversation.push(
                container(find)
                    .padding(Padding::ZERO.top(10.0).right(right_inset))
                    .align_right(Fill),
            );
        }
        self.with_bottom_terminal(conversation.into(), settings, appearance, cs)
    }

    fn execution_context(
        &self,
        width: f32,
        backend: &Backend,
        project: &str,
        favorites: &[ice::orchestration::ModelSelection],
        cs: Colors,
    ) -> Element<'_, Message> {
        let wt = i18n::workbench();
        let (independent, base, branch) = self.draft_checkout(backend, project);
        let icon = if independent {
            lucide::GIT_BRANCH
        } else {
            lucide::MONITOR
        };
        let label = row![
            icon.sized(13).color(cs.muted),
            style::ui_text(if independent {
                wt.new_worktree
            } else if backend.remote.is_some() {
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
        // This row is also the outgoing draft during the dock animation.
        // Keep its height and contents stable until that transition finishes.
        let picker = style::control_with(
            label.push(lucide::CHEVRON_DOWN.sized(12).color(cs.muted)),
            ButtonStyle::Quiet,
        )
        .size(Size::Sm)
        .padding_x(5.0)
        .on_press(Message::Checkout(checkout::Event::Open));
        let mut context = row![picker].spacing(6).align_y(Center);
        let branch = if independent {
            Some(if branch.is_empty() { base } else { branch })
        } else {
            self.details.branch()
        };
        if let Some(branch) = branch {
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
                        None,
                        favorites,
                        composer::Defaults::new(&backend.workspace, Some(project)),
                        cs,
                    )
                    .map(Message::Composer),
            )
            .padding([0, 5])
            .into()
    }

    fn with_bottom_terminal<'a>(
        &'a self,
        content: Element<'a, Message>,
        settings: &Settings,
        appearance: Appearance,
        cs: Colors,
    ) -> Element<'a, Message> {
        if self.terminal.bottom_visible() {
            let animating = self.terminal.is_animating();
            let ratio = self.terminal.animated_split();
            let (min_limit, max_limit) = if animating {
                (
                    terminal::MIN_SPLIT.min(ratio),
                    terminal::MAX_SPLIT.max(ratio),
                )
            } else {
                (terminal::MIN_SPLIT, terminal::MAX_SPLIT)
            };
            let pane = motion::inert(
                self.terminal.dock() == Some(terminal::Dock::Bottom),
                self.terminal
                    .view(
                        appearance,
                        cs,
                        self.is_layout_animating(),
                        settings.terminal_font(),
                    )
                    .map(Message::Terminal),
            );
            split_slot::split(
                resizable(content, pane)
                    .axis(Axis::Vertical)
                    .ratio(ratio)
                    .limits(min_limit, max_limit)
                    .grip(true)
                    .on_resize(|ratio| Message::Terminal(terminal::Message::Split(ratio))),
            )
            .into()
        } else {
            split_slot::first_only(content).into()
        }
    }

    fn empty<'a>(&'a self, state: &'a Backend, cs: Colors) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let mut info = empty(wt.open_workspace).icon(lucide::BOX);
        if let Some(error) = self.error.as_deref().or(state.error.as_deref()) {
            info = info.extra(
                style::ui_text(error)
                    .size(style::text_size())
                    .color(cs.danger),
            );
            if state.error.is_some() {
                info = info.content(
                    style::control(i18n::common().retry, ButtonStyle::Primary)
                        .on_press(Message::Retry),
                );
            }
        } else if self.requested.is_some() || state.is_connecting() {
            info = info.description(wt.opening_workspace);
        } else {
            info = info.content(
                style::control(wt.add_project, ButtonStyle::Primary)
                    .on_press(Message::Sidebar(sidebar::Message::OpenFolder)),
            );
        }
        container(info).center(Fill).into()
    }
}

fn waiting_side_chat<'a>(
    workspace: &'a Workspace,
    parent_id: &str,
    right_panel: &right_panel::Panel,
) -> Option<(&'a Thread, bool)> {
    workspace
        .side_chats(parent_id)
        .into_iter()
        .find_map(|child| {
            if right_panel.is_side_chat_visible(&child.id) {
                return None;
            }
            let active = child.runs.last().filter(|run| run.status.is_active())?;
            let has_approval = !active.approvals.is_empty();
            let has_question = active.questions.iter().any(|q| !q.message_response);
            (has_approval || has_question).then_some((child, has_approval))
        })
}

fn child_waiting_banner<'a>(
    child: &'a Thread,
    has_approval: bool,
    cs: Colors,
) -> Element<'a, Message> {
    let pt = i18n::panels();
    let (icon, heading, open) = if child.is_side_chat() {
        (
            lucide::MESSAGES_SQUARE,
            pt.side_chat_waiting,
            Message::OpenSideChatInPanel(child.id.clone()),
        )
    } else {
        (
            lucide::BOT,
            i18n::workbench().subagent_approval,
            Message::Sidebar(sidebar::Message::Thread(child.id.clone())),
        )
    };
    let title = if child.title.trim().is_empty() && child.is_side_chat() {
        pt.surface_side_chat
    } else {
        child.title.as_str()
    };
    let action_label = if has_approval {
        pt.side_chat_open_approval
    } else {
        pt.side_chat_open_question
    };
    let content = row![
        icon.sized(style::scaled(style::rem(0.875)))
            .color(cs.warning),
        style::ui_text(heading)
            .size(style::text_xs())
            .font(style::ui_font_medium())
            .color(cs.text),
        style::ui_text("·").size(style::text_xs()).color(cs.muted),
        container(
            style::ui_text(sidebar::short(title, 36))
                .size(style::text_xs())
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
        )
        .width(Fill)
        .clip(true),
        style::control(action_label, ButtonStyle::Quiet)
            .size(Size::Xs)
            .padding_x(8.0)
            .on_press(open),
    ]
    .spacing(6)
    .align_y(Center)
    .width(Fill);
    style::bordered_surface(
        container(content).padding([5, 10]).width(Fill),
        cs.surface_subtle,
        cs.warning.scale_alpha(0.35),
        style::Radius::MD,
    )
    .width(Fill)
    .into()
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

fn chat_max_width(mode: settings::ChatWidth, paper_width: f32, measure: f32, draft: bool) -> f32 {
    let font_floor = if draft {
        (48.0 * measure).max(704.0)
    } else {
        (52.0 * measure).max(736.0)
    };
    match mode {
        settings::ChatWidth::Comfortable => {
            // Scale responsively from t3code's 46rem (736px) reading baseline on compact windows
            // up to ~54% of wide monitors while capping line measure for comfortable scanning.
            let responsive = (paper_width * 0.54).clamp(736.0, 980.0);
            let target = font_floor.max(responsive);
            if draft { target.min(920.0) } else { target }
        }
        settings::ChatWidth::Wide => {
            let responsive = (paper_width * 0.68).clamp(1152.0, 1380.0);
            (68.0 * measure).max(responsive)
        }
        settings::ChatWidth::Full => f32::INFINITY,
    }
}

fn place_column(paper_width: f32, leading: f32, trailing: f32, max_width: f32) -> (f32, f32) {
    let lane_right = (paper_width - trailing).max(leading + 1.0);
    let available = (lane_right - leading).max(1.0);
    let width = available.min(max_width);
    // Keep the column centered on the full canvas whenever it clears both edges;
    // only nudge left when an open floating details card would otherwise encroach.
    let centered_left = (paper_width - width) * 0.5;
    let left = centered_left.min(lane_right - width).max(leading);
    (left, width)
}

#[cfg(test)]
mod column_layout_tests {
    use super::*;

    #[test]
    fn comfortable_width_scales_responsively_and_stays_centered_on_wide_screens() {
        // Compact window: fills the available lane cleanly without excess side margins.
        let narrow_max = chat_max_width(settings::ChatWidth::Comfortable, 700.0, 11.0, false);
        let (narrow_left, narrow_width) = place_column(700.0, 24.0, 24.0, narrow_max);
        assert_eq!(narrow_left, 24.0);
        assert_eq!(narrow_width, 652.0);

        // Standard laptop canvas with floating Details card: stays near 736px and avoids card.
        let std_max = chat_max_width(settings::ChatWidth::Comfortable, 1200.0, 14.0, false);
        assert_eq!(std_max, 736.0);
        let (std_left, std_width) = place_column(1200.0, 33.0, 298.0, std_max);
        assert_eq!(std_width, 736.0);
        assert!(std_left + std_width <= 1200.0 - 298.0 + 0.01);

        // Ultrawide 2000px canvas even with small chat font (11px): expands smoothly to 980px
        // and stays dead-centered on the canvas because it clears the Details card.
        let wide_max = chat_max_width(settings::ChatWidth::Comfortable, 2000.0, 11.0, false);
        assert_eq!(wide_max, 980.0);
        let (wide_left, wide_width) = place_column(2000.0, 33.0, 298.0, wide_max);
        assert_eq!(wide_width, 980.0);
        assert_eq!(wide_left, (2000.0 - 980.0) * 0.5);
    }
}
