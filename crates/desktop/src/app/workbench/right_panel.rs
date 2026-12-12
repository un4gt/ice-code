use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};

use ice::orchestration::Workspace;
use ice_code_server::local::Session;
use ice_ui::{
    dropdown_menu,
    menu::{item, menu},
};
use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, container, row, scrollable},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    Icon, button::Size, icon::lucide, kbd::kbd, primitive::Align, separator::separator,
};
use uuid::Uuid;

use crate::app::{
    backend, i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    settings::DiffLayout,
    style::{self, ButtonStyle, Colors},
};

mod diff;
mod files;
pub(super) mod patch;
mod pull_request;
mod side_chat;

const MIN_CONVERSATION_WIDTH: f32 = 252.0;
const MIN_PANEL_WIDTH: f32 = 312.0;
const LAUNCHER_WIDTH: f32 = 322.0;
const MAX_CACHED_SCOPES: usize = 4;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Layout {
    #[default]
    Closed,
    Split,
    Expanded,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in crate::app) enum Surface {
    Terminal,
    Files,
    Diff,
    PullRequest,
    SideChat,
}

impl Surface {
    pub(in crate::app) fn from_key(key: &str) -> Option<Self> {
        match key {
            "t" => Some(Self::Terminal),
            "f" => Some(Self::Files),
            "d" => Some(Self::Diff),
            "p" => Some(Self::PullRequest),
            "s" => Some(Self::SideChat),
            _ => None,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Files => "Files",
            Self::Diff => "Diff",
            Self::PullRequest => "Pull request",
            Self::SideChat => "Side chat",
        }
    }

    fn presentation(self) -> (&'static str, Icon) {
        let pt = i18n::panels();
        match self {
            Self::Terminal => (pt.surface_terminal, lucide::SQUARE_TERMINAL),
            Self::Files => (pt.surface_files, lucide::FILES),
            Self::Diff => (pt.surface_diff, lucide::FILE_DIFF),
            Self::PullRequest => (pt.surface_pull_request, lucide::GIT_PULL_REQUEST),
            Self::SideChat => (pt.surface_side_chat, lucide::MESSAGES_SQUARE),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) struct Scope {
    environment: Uuid,
    project: String,
    thread: String,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    Expand,
    Resize(f32),
    Open(Surface),
    Select(Surface),
    Close(Surface),
    RestoreActive(Scope),
    CheckoutChecked {
        request: u64,
        result: Result<bool, String>,
    },
    Surface(Scope, SurfaceMessage),
}

#[derive(Clone, Debug)]
pub(in crate::app) enum SurfaceMessage {
    Files(files::Message),
    Diff(diff::Message),
    PullRequest(pull_request::Message),
    SideChat(side_chat::Message),
}

#[derive(Clone, Copy)]
pub(super) struct Availability {
    pub(super) terminal: bool,
    pub(super) files: bool,
    pub(super) git: bool,
    pub(super) side_chat: bool,
}

impl Availability {
    pub(super) fn allows(self, surface: Surface) -> bool {
        match surface {
            Surface::Terminal => self.terminal,
            Surface::Files => self.files,
            Surface::Diff | Surface::PullRequest => self.git,
            Surface::SideChat => self.side_chat,
        }
    }
}

pub(super) enum TerminalAction {
    Show,
    Hide,
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
struct Tabs {
    #[serde(default)]
    layout: Layout,
    opened: Vec<Surface>,
    active: Option<Surface>,
}

impl Tabs {
    fn activate(&mut self, surface: Surface) {
        if !self.opened.contains(&surface) {
            self.opened.push(surface);
        }
        self.active = Some(surface);
    }

    fn close(&mut self, surface: Surface) -> bool {
        let Some(index) = self.opened.iter().position(|tab| *tab == surface) else {
            return false;
        };
        self.opened.remove(index);
        if self.active == Some(surface) {
            self.active = self
                .opened
                .get(index)
                .or_else(|| self.opened.last())
                .copied();
        }
        true
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(in crate::app) struct SavedPanel {
    scope: Scope,
    tabs: Tabs,
}

#[derive(Default)]
struct Surfaces {
    ratio: Option<f32>,
    checkout: Option<PathBuf>,
    return_to_diff: bool,
    tabs: Tabs,
    files: files::Panel,
    diff: diff::Panel,
    pull_request: pull_request::Panel,
    side_chat: side_chat::Panel,
}

impl Surfaces {
    fn release_heavy_cache(&mut self) {
        self.files.release_cache();
        self.diff.release_cache();
        self.pull_request.close();
    }
}

struct Checkout {
    root: Option<PathBuf>,
    environment: Uuid,
    project: String,
    result: Option<Result<bool, String>>,
}

pub(super) struct Panel {
    scope: Option<Scope>,
    surfaces: BTreeMap<Scope, Surfaces>,
    recent_scopes: VecDeque<Scope>,
    checkout: Option<Checkout>,
    checkout_request: u64,
    open_spring: Spring,
    expand_spring: Spring,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            scope: None,
            surfaces: BTreeMap::new(),
            recent_scopes: VecDeque::new(),
            checkout: None,
            checkout_request: 0,
            open_spring: Spring::settled(0.0, SpringParams::SMOOTH),
            expand_spring: Spring::settled(0.0, SpringParams::SMOOTH),
        }
    }
}

impl Panel {
    pub(super) fn is_animating(&self) -> bool {
        self.open_spring.is_active() || self.expand_spring.is_active()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        let was_animating = self.is_animating();
        self.open_spring.step(dt);
        self.expand_spring.step(dt);
        if was_animating
            && !self.is_animating()
            && self.layout() == Layout::Closed
            && let Some(view) = self.current_mut()
        {
            view.release_heavy_cache();
        }
    }

    pub(super) fn prune(&mut self, mut keep_thread: impl FnMut(&str) -> bool) {
        let active = self.scope.clone();
        self.surfaces
            .retain(|scope, _| active.as_ref() == Some(scope) || keep_thread(&scope.thread));
        self.recent_scopes
            .retain(|scope| self.surfaces.contains_key(scope));
    }

    fn touch_scope(&mut self, scope: &Scope) {
        if let Some(position) = self.recent_scopes.iter().position(|item| item == scope) {
            self.recent_scopes.remove(position);
        }
        self.recent_scopes.push_back(scope.clone());
        while self.recent_scopes.len() > MAX_CACHED_SCOPES {
            if let Some(evicted) = self.recent_scopes.pop_front()
                && self.scope.as_ref() != Some(&evicted)
                && let Some(view) = self.surfaces.get_mut(&evicted)
            {
                view.release_heavy_cache();
            }
        }
    }

    fn animate_layout(&mut self) {
        let (open, expand) = layout_targets(self.layout());
        let open_params = if open > 0.5 {
            SpringParams::SMOOTH
        } else {
            SpringParams::SMOOTH.exit()
        };
        let expand_params = if expand > 0.5 {
            SpringParams::SMOOTH
        } else {
            SpringParams::SMOOTH.exit()
        };
        self.open_spring.animate_to_with(open, open_params);
        self.expand_spring.animate_to_with(expand, expand_params);
    }

    fn snap_layout(&mut self) {
        let (open, expand) = layout_targets(self.layout());
        self.open_spring.snap_to(open);
        self.expand_spring.snap_to(expand);
    }

    pub(super) fn animated_ratio(&self, split_ratio: f32) -> f32 {
        let (logical_open, logical_expand) = layout_targets(self.layout());
        let open = self.open_spring.effective(logical_open).clamp(0.0, 1.0);
        let expand = self.expand_spring.effective(logical_expand).clamp(0.0, 1.0);
        motion::lerp(1.0, motion::lerp(split_ratio, 0.0, expand), open).clamp(0.0, 1.0)
    }

    pub(super) fn restore(&mut self, saved: Vec<SavedPanel>) {
        for SavedPanel { scope, tabs } in saved {
            let mut restored = Tabs {
                layout: tabs.layout,
                ..Tabs::default()
            };
            for surface in tabs.opened {
                if !restored.opened.contains(&surface) {
                    restored.opened.push(surface);
                }
            }
            restored.active = tabs
                .active
                .filter(|active| restored.opened.contains(active))
                .or_else(|| restored.opened.first().copied());
            self.surfaces.entry(scope).or_default().tabs = restored;
        }
        self.snap_layout();
    }

    pub(super) fn saved(&self, workspace: &Workspace) -> Vec<SavedPanel> {
        self.surfaces
            .iter()
            .filter(|(scope, state)| {
                (state.tabs.layout != Layout::Closed || !state.tabs.opened.is_empty())
                    && workspace
                        .threads
                        .get(&scope.thread)
                        .is_some_and(|thread| thread.project_id == scope.project)
            })
            .map(|(scope, state)| SavedPanel {
                scope: scope.clone(),
                tabs: state.tabs.clone(),
            })
            .collect()
    }

    pub(super) fn layout(&self) -> Layout {
        self.current().map_or(Layout::Closed, |v| v.tabs.layout)
    }

    pub(super) fn active(&self) -> Option<Surface> {
        self.current()?.tabs.active
    }

    #[cfg(windows)]
    pub(super) fn accessible_diff(
        &self,
        controls: &mut std::collections::HashMap<
            iced::widget::Id,
            crate::app::accessibility::Control,
        >,
    ) {
        if let Some(scope) = self.scope.as_ref()
            && let Some(view) = self.current()
            && view.tabs.active == Some(Surface::Diff)
        {
            view.diff.accessible_controls(scope, controls);
        }
    }

    fn current(&self) -> Option<&Surfaces> {
        self.surfaces.get(self.scope.as_ref()?)
    }

    fn current_mut(&mut self) -> Option<&mut Surfaces> {
        self.surfaces.get_mut(self.scope.as_ref()?)
    }

    pub(super) fn diff_visible(&self) -> bool {
        self.layout() != Layout::Closed && self.active() == Some(Surface::Diff)
    }

    pub(super) fn refresh_diff(&mut self, session: Option<&Session>) -> Task<Message> {
        if !self.diff_visible() {
            return Task::none();
        }
        let Some((scope, session)) = self.scope.clone().zip(session) else {
            return Task::none();
        };
        if let Some(view) = self.surfaces.get_mut(&scope)
            && let diff::Action::Task(task) =
                view.diff
                    .update(diff::Message::Refresh, session, &scope.project)
        {
            return task.map(move |m| Message::Surface(scope.clone(), SurfaceMessage::Diff(m)));
        }
        Task::none()
    }

    pub(super) fn git_available(&self) -> bool {
        self.checkout
            .as_ref()
            .and_then(|checkout| checkout.result.as_ref())
            .is_some_and(|result| matches!(result, Ok(true)))
    }

    pub(super) fn split(&self, width: f32, sidebar: f32) -> (f32, f32, f32) {
        let width = width.max(sidebar + MIN_CONVERSATION_WIDTH + MIN_PANEL_WIDTH);
        let lower = (sidebar + MIN_CONVERSATION_WIDTH) / width;
        let upper = ((width - MIN_PANEL_WIDTH) / width).max(lower);
        let initial = (sidebar + (width - sidebar) * 0.57) / width;
        (
            self.current()
                .and_then(|v| v.ratio)
                .unwrap_or(initial)
                .clamp(lower, upper),
            lower,
            upper,
        )
    }

    pub(super) fn sync(
        &mut self,
        target: Option<(&str, &str)>,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> Task<Message> {
        let next = target
            .zip(session)
            .map(|((project, thread), session)| Scope {
                environment: session.environment().id,
                project: project.to_owned(),
                thread: thread.to_owned(),
            });
        let switched = self.scope != next;
        if switched && let Some(previous) = self.current_mut() {
            if previous.tabs.layout == Layout::Closed {
                previous.release_heavy_cache();
            } else if previous.tabs.opened.contains(&Surface::PullRequest) {
                previous.pull_request.close();
            }
        }
        self.scope = next;
        let Some(scope) = self.scope.clone() else {
            self.checkout = None;
            self.snap_layout();
            return Task::none();
        };
        let view = self.surfaces.entry(scope.clone()).or_default();
        let checkout = workspace
            .threads
            .get(&scope.thread)
            .and_then(|t| t.metadata.worktree_path.clone());
        let checkout_changed = view.checkout != checkout;
        if checkout_changed {
            view.checkout = checkout;
        }
        if let Some(session) = session {
            view.files
                .set_checkout(session, &scope.project, view.checkout.as_deref());
        }
        let side_chat = if view.tabs.opened.contains(&Surface::SideChat) {
            let scope = scope.clone();
            view.side_chat
                .sync(&scope.thread, workspace)
                .map(move |message| {
                    Message::Surface(scope.clone(), SurfaceMessage::SideChat(message))
                })
        } else {
            Task::none()
        };
        let restore = if (switched || checkout_changed)
            && view.tabs.layout != Layout::Closed
            && view.tabs.active.is_some()
        {
            Task::done(Message::RestoreActive(scope.clone()))
        } else {
            Task::none()
        };
        if switched {
            self.touch_scope(&scope);
            self.snap_layout();
        }
        Task::batch([side_chat, restore, self.probe(session, false)])
    }

    fn probe(&mut self, session: Option<&Session>, refresh: bool) -> Task<Message> {
        let (Some(scope), Some(session)) = (self.scope.as_ref(), session.cloned()) else {
            return Task::none();
        };
        let root = self.current().and_then(|v| v.checkout.clone());
        let same = self.checkout.as_ref().is_some_and(|checkout| {
            checkout.environment == scope.environment
                && checkout.project == scope.project
                && checkout.root == root
        });
        if same && !refresh {
            return Task::none();
        }
        if !same {
            self.checkout = Some(Checkout {
                root: root.clone(),
                environment: scope.environment,
                project: scope.project.clone(),
                result: None,
            });
        }
        self.checkout_request = self.checkout_request.wrapping_add(1);
        let request = self.checkout_request;
        let project = scope.project.clone();
        Task::perform(
            backend::blocking(move || {
                session
                    .checkout_files(&project, root.as_deref())?
                    .has_git_checkout()
            }),
            move |result| Message::CheckoutChecked { request, result },
        )
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        match message {
            Message::Toggle if self.layout() == Layout::Closed => {
                let Some(view) = self.current_mut() else {
                    return (Task::none(), None);
                };
                view.tabs.layout = Layout::Split;
                self.animate_layout();
                let (task, terminal) = self.load_active(session, workspace);
                return (Task::batch([task, self.probe(session, true)]), terminal);
            }
            Message::Toggle => {
                if let Some(view) = self.current_mut() {
                    view.tabs.layout = Layout::Closed;
                    if view.tabs.opened.contains(&Surface::PullRequest) {
                        view.pull_request.close();
                    }
                    self.animate_layout();
                    if !self.is_animating()
                        && let Some(view) = self.current_mut()
                    {
                        view.release_heavy_cache();
                    }
                }
            }
            Message::Expand => {
                let Some(view) = self.current_mut() else {
                    return (Task::none(), None);
                };
                view.tabs.layout = match view.tabs.layout {
                    Layout::Closed => Layout::Closed,
                    Layout::Split => Layout::Expanded,
                    Layout::Expanded => Layout::Split,
                };
                self.animate_layout();
            }
            Message::Resize(ratio) => {
                let updated = if let Some(view) = self.current_mut()
                    && view.tabs.layout == Layout::Split
                {
                    view.ratio = Some(ratio);
                    true
                } else {
                    false
                };
                if updated {
                    self.snap_layout();
                }
            }
            Message::Open(surface) => {
                let opened = if let Some(view) = self.current_mut() {
                    view.tabs.activate(surface);
                    if view.tabs.layout == Layout::Closed {
                        view.tabs.layout = Layout::Split;
                    }
                    true
                } else {
                    false
                };
                if opened {
                    self.animate_layout();
                    return self.load_active(session, workspace);
                }
            }
            Message::Select(surface) => {
                if let Some(view) = self
                    .scope
                    .as_ref()
                    .and_then(|scope| self.surfaces.get_mut(scope))
                    && view.tabs.opened.contains(&surface)
                    && view.tabs.active != Some(surface)
                {
                    view.tabs.active = Some(surface);
                    return self.load_active(session, workspace);
                }
            }
            Message::Close(surface) => return self.close(surface, session, workspace),
            Message::RestoreActive(scope)
                if self.scope.as_ref() == Some(&scope) && self.layout() != Layout::Closed =>
            {
                return self.load_active(session, workspace);
            }
            Message::CheckoutChecked { request, result } if request == self.checkout_request => {
                if let Some(checkout) = &mut self.checkout {
                    checkout.result = Some(result);
                }
            }
            Message::Surface(scope, message) => {
                if let Some(session) =
                    session.filter(|session| session.environment().id == scope.environment)
                {
                    return (
                        self.update_surface(scope, message, session, workspace),
                        None,
                    );
                }
            }
            Message::RestoreActive(_) | Message::CheckoutChecked { .. } => {}
        }
        (Task::none(), None)
    }

    pub(super) fn close(
        &mut self,
        surface: Surface,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        let Some(view) = self
            .scope
            .as_ref()
            .and_then(|scope| self.surfaces.get_mut(scope))
        else {
            return (Task::none(), None);
        };
        let active = view.tabs.active == Some(surface);
        if !view.tabs.close(surface) {
            return (Task::none(), None);
        }
        if surface == Surface::Files
            && std::mem::take(&mut view.return_to_diff)
            && active
            && view.tabs.opened.contains(&Surface::Diff)
        {
            view.tabs.active = Some(Surface::Diff);
        }
        match surface {
            Surface::Files => view.files.release_cache(),
            Surface::Diff => view.diff.release_cache(),
            Surface::PullRequest => view.pull_request.close(),
            Surface::Terminal | Surface::SideChat => {}
        }
        let (task, terminal) = if active {
            self.load_active(session, workspace)
        } else {
            (Task::none(), None)
        };
        (
            task,
            if surface == Surface::Terminal {
                Some(TerminalAction::Hide)
            } else {
                terminal
            },
        )
    }

    pub(super) fn language_changed(
        &mut self,
        id: &'static str,
        session: Option<&Session>,
    ) -> Task<Message> {
        let Some(session) = session else {
            return Task::none();
        };
        let env_id = session.environment().id;
        let active_files_scope = self
            .scope
            .as_ref()
            .filter(|scope| {
                scope.environment == env_id
                    && self.layout() != Layout::Closed
                    && self.active() == Some(Surface::Files)
            })
            .cloned();
        let mut reload = Task::none();
        for (scope, view) in &mut self.surfaces {
            if scope.environment != env_id {
                continue;
            }
            if active_files_scope.as_ref() == Some(scope) {
                let scope_key = scope.clone();
                reload = view
                    .files
                    .language_changed(session, &scope.project, id)
                    .map(move |message| {
                        Message::Surface(scope_key.clone(), SurfaceMessage::Files(message))
                    });
            } else {
                view.files.invalidate_language(id);
            }
        }
        reload
    }

    pub(super) fn side_prompt(&mut self, session: &Session, prompt: String) {
        if let Some(scope) = &self.scope
            && let Some(view) = self.surfaces.get_mut(scope)
        {
            view.side_chat.set_prompt(session, &scope.thread, prompt);
        }
    }

    fn load_active(
        &mut self,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        let (Some(scope), Some(session)) = (self.scope.clone(), session) else {
            return (Task::none(), None);
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return (Task::none(), None);
        };
        let task = match view.tabs.active {
            Some(Surface::Terminal) => return (Task::none(), Some(TerminalAction::Show)),
            Some(Surface::Files) => view
                .files
                .open(session, &scope.project)
                .map(SurfaceMessage::Files),
            Some(Surface::Diff) => view
                .diff
                .open(session, &scope.project, view.checkout.as_deref())
                .map(SurfaceMessage::Diff),
            Some(Surface::PullRequest) => view
                .pull_request
                .open(session, &scope.project)
                .map(SurfaceMessage::PullRequest),
            Some(Surface::SideChat) => view
                .side_chat
                .open(session, &scope.thread, workspace)
                .map(SurfaceMessage::SideChat),
            None => Task::none(),
        };
        (
            task.map(move |message| Message::Surface(scope.clone(), message)),
            None,
        )
    }

    pub(super) fn chat_mention(&self, message: &Message) -> Option<String> {
        if let Message::Surface(scope, SurfaceMessage::Files(files::Message::AddToChat(path))) =
            message
            && self.scope.as_ref() == Some(scope)
            && self.current()?.tabs.active == Some(Surface::Files)
        {
            return Some(files::mention_path(path));
        }
        None
    }

    pub(super) fn show_project_file(&mut self, session: &Session, path: PathBuf) -> Task<Message> {
        let Some(scope) = self.scope.clone() else {
            return Task::none();
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Task::none();
        };
        if view.tabs.layout == Layout::Closed {
            view.tabs.layout = Layout::Split;
        }
        let task = show_file(view, scope, path, session);
        self.animate_layout();
        task
    }

    pub(super) fn show_pull_request_link(
        &mut self,
        session: &Session,
        link: &url::Url,
    ) -> Option<Task<Message>> {
        let scope = self.scope.clone()?;
        let view = self.surfaces.get_mut(&scope)?;
        let task = view.pull_request.open_link(session, link)?;
        view.tabs.activate(Surface::PullRequest);
        if view.tabs.layout == Layout::Closed {
            view.tabs.layout = Layout::Split;
        }
        self.animate_layout();
        Some(task.map(move |message| {
            Message::Surface(scope.clone(), SurfaceMessage::PullRequest(message))
        }))
    }

    fn update_surface(
        &mut self,
        scope: Scope,
        message: SurfaceMessage,
        session: &Session,
        workspace: &Workspace,
    ) -> Task<Message> {
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Task::none();
        };
        let task = match message {
            SurfaceMessage::Files(message) => view
                .files
                .update(message, session, &scope.project)
                .map(SurfaceMessage::Files),
            SurfaceMessage::Diff(message) => {
                match view.diff.update(message, session, &scope.project) {
                    diff::Action::None => Task::none(),
                    diff::Action::Task(task) => task.map(SurfaceMessage::Diff),
                    diff::Action::OpenFile(path)
                        if self.scope.as_ref() == Some(&scope)
                            && view.tabs.active == Some(Surface::Diff) =>
                    {
                        view.return_to_diff = true;
                        return show_file(view, scope, path, session);
                    }
                    diff::Action::OpenFile(_) => Task::none(),
                }
            }
            SurfaceMessage::PullRequest(message) => view
                .pull_request
                .update(message, session, &scope.project)
                .map(SurfaceMessage::PullRequest),
            SurfaceMessage::SideChat(message) => view
                .side_chat
                .update(message, session, &scope.thread, workspace)
                .map(SurfaceMessage::SideChat),
        };
        task.map(move |message| Message::Surface(scope.clone(), message))
    }

    pub(super) fn tabs(&self, colors: Colors) -> Option<Element<'_, Message>> {
        let view = self.current()?;
        if view.tabs.opened.is_empty() {
            return None;
        }
        let active_index = view
            .tabs
            .active
            .and_then(|active| view.tabs.opened.iter().position(|s| *s == active));
        let tab_items: Vec<Element<'_, Message>> = view
            .tabs
            .opened
            .iter()
            .map(|surface| {
                let surface = *surface;
                let (name, icon) = surface.presentation();
                let selected = view.tabs.active == Some(surface);
                let variant = if selected {
                    ButtonStyle::Plain
                } else {
                    ButtonStyle::Quiet
                };
                let title = style::control_with(
                    row![
                        icon.sized(13),
                        style::ui_text(name).size(style::scaled(12.0))
                    ]
                    .spacing(5)
                    .align_y(Center),
                    variant,
                )
                .size(Size::Sm)
                .padding_x(7.0)
                .on_press(Message::Select(surface));
                let close = style::icon_control(
                    lucide::X,
                    ButtonStyle::Quiet,
                    Some(Message::Close(surface)),
                );
                row![
                    title,
                    container(ice_ui::tooltip::tooltip(
                        close,
                        i18n::current().close_surface(name)
                    ))
                    .id(format!("close-{}", surface.id())),
                ]
                .align_y(Center)
                .into()
            })
            .collect();
        let indicator = motion::tab_indicator(tab_items, active_index, colors.selected)
            .pill(true)
            .spacing(5.0)
            .padding([3.0, 7.0])
            .radius(6.0);
        let strip = scrollable(indicator)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .width(4)
                    .scroller_width(3)
                    .spacing(3),
            ))
            .style(scrolling::style)
            .width(Fill);
        Some(
            column![
                container(strip).style(move |_| container::Style {
                    background: Some(colors.background.into()),
                    ..Default::default()
                }),
                separator()
            ]
            .into(),
        )
    }

    pub(super) fn view<'a>(
        &'a self,
        workspace: &'a Workspace,
        available: Availability,
        colors: Colors,
        diff_layout: DiffLayout,
    ) -> Element<'a, Message> {
        if let Some((scope, view)) = self.scope.as_ref().zip(self.current()) {
            let child = match view.tabs.active {
                Some(Surface::Files) => Some(view.files.view(colors).map(SurfaceMessage::Files)),
                Some(Surface::Diff) => Some(
                    view.diff
                        .view(colors, diff_layout)
                        .map(SurfaceMessage::Diff),
                ),
                Some(Surface::PullRequest) => Some(
                    view.pull_request
                        .view(colors, diff_layout)
                        .map(SurfaceMessage::PullRequest),
                ),
                Some(Surface::SideChat) => Some(
                    view.side_chat
                        .view(&scope.thread, workspace, colors)
                        .map(SurfaceMessage::SideChat),
                ),
                Some(Surface::Terminal) => {
                    return container(
                        style::ui_text(i18n::panels().opening_terminal)
                            .size(style::scaled(13.0))
                            .color(colors.muted),
                    )
                    .center(Fill)
                    .into();
                }
                None => None,
            };
            if let Some(child) = child {
                return child.map(|message| Message::Surface(scope.clone(), message));
            }
        }
        let git_error = self
            .checkout
            .as_ref()
            .and_then(|checkout| checkout.result.as_ref())
            .and_then(|result| result.as_ref().err());
        launcher(available, git_error.map(String::as_str), colors)
    }
}

fn layout_targets(layout: Layout) -> (f32, f32) {
    match layout {
        Layout::Closed => (0.0, 0.0),
        Layout::Split => (1.0, 0.0),
        Layout::Expanded => (1.0, 1.0),
    }
}

fn show_file(view: &mut Surfaces, scope: Scope, path: PathBuf, session: &Session) -> Task<Message> {
    view.files
        .set_checkout(session, &scope.project, view.checkout.as_deref());
    view.tabs.activate(Surface::Files);
    view.files
        .open_file(session, &scope.project, path)
        .map(move |message| Message::Surface(scope.clone(), SurfaceMessage::Files(message)))
}

fn launcher(
    available: Availability,
    git_error: Option<&str>,
    colors: Colors,
) -> Element<'_, Message> {
    let locale = i18n::current();
    let body = column![
        style::ui_text(locale.panels().open_a_surface)
            .size(style::scaled(14.0))
            .font(style::ui_font_semibold())
            .color(colors.text),
        column(
            surfaces(available)
                .into_iter()
                .map(|(label, icon, key, surface)| {
                    surface_row(label, icon, key, surface, colors)
                })
        )
        .spacing(3)
        .width(Fill),
        git_error.map(|error| style::ui_text(locale.git_checkout_error(error))
            .size(style::scaled(12.0))
            .color(colors.danger)),
    ]
    .align_x(Center)
    .spacing(13);
    container(
        container(body)
            .max_width(style::scaled(LAUNCHER_WIDTH).min(420.0))
            .padding([0, 12])
            .width(Fill),
    )
    .center(Fill)
    .into()
}

pub(super) fn add_button(available: Availability) -> Element<'static, Message> {
    let trigger =
        style::control_with(lucide::PLUS.sized(15), ButtonStyle::Quiet).size(Size::IconSm);
    let mut options = menu().width(style::scaled(260.0).min(340.0));
    for (label, icon, key, surface) in surfaces(available) {
        let mut option = item(label).icon(icon).shortcut(key);
        if let Some(surface) = surface {
            option = option.on_select(Message::Open(surface));
        }
        options = options.item(option);
    }
    dropdown_menu(trigger, options)
        .align(Align::Start)
        .animate(false)
        .into()
}

type SurfaceEntry = (&'static str, Icon, &'static str, Option<Surface>);

fn surfaces(available: Availability) -> [SurfaceEntry; 8] {
    let pt = i18n::panels();
    let entry = |surface: Surface, key| {
        let (label, icon) = surface.presentation();
        (
            label,
            icon,
            key,
            available.allows(surface).then_some(surface),
        )
    };
    [
        (pt.surface_browser, lucide::EARTH, "B", None),
        entry(Surface::Terminal, "T"),
        entry(Surface::Files, "F"),
        entry(Surface::Diff, "D"),
        entry(Surface::PullRequest, "P"),
        (pt.surface_linked_items, lucide::LINK_2, "L", None),
        (pt.surface_device, lucide::SMARTPHONE, "M", None),
        entry(Surface::SideChat, "S"),
    ]
}

fn surface_row(
    label: &'static str,
    icon: Icon,
    key: &'static str,
    surface: Option<Surface>,
    colors: Colors,
) -> Element<'static, Message> {
    let tone = if surface.is_some() {
        colors.text
    } else {
        colors.muted.scale_alpha(0.68)
    };
    let content = row![
        icon.sized(15).color(tone),
        style::ui_text(label).size(style::scaled(14.0)).color(tone),
        Space::new().width(Fill),
        (key == "B").then(|| lucide::CHEVRON_DOWN.sized(12).color(tone)),
        kbd(key),
    ]
    .align_y(Center)
    .spacing(9);
    style::control_with(content, ButtonStyle::Plain)
        .size(Size::Sm)
        .padding_x(9.0)
        .width(Fill)
        .disabled(surface.is_none())
        .on_press_maybe(surface.map(Message::Open))
        .into()
}
