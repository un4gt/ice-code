use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};

use ice::orchestration::{ModelSelection, Thread, Workspace};
use ice_code_server::local::Session;
use ice_desktop_client::remote::Remote;
use ice_ui::{
    context_menu, dropdown_menu,
    menu::{item, menu},
};
use iced::{
    Center, Element, Fill, Size as Viewport, Task,
    widget::{Space, Stack, column, container, hover, mouse_area, row, scrollable},
};

use shadcn_iced::{Icon, button::Size, icon::lucide, kbd::kbd, primitive::Align};
use uuid::Uuid;

use super::{
    composer::{DraftFile, Notice},
    gallery, sidebar, terminal,
    transcript::{self, media::ImageState},
};
use crate::app::{
    backend::{self, Backend},
    i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    settings::{Preferences, Settings},
    style::{self, ButtonStyle, Colors},
};

use ice_desktop_panels::{diff, files, pull_request};
#[cfg(test)]
mod diff_tests;
mod side_chat;

const MIN_CONVERSATION_WIDTH: f32 = 252.0;
const MIN_PANEL_WIDTH: f32 = 312.0;
const LAUNCHER_WIDTH: f32 = 322.0;
const MAX_CACHED_SCOPES: usize = 4;

use ice_ui::panels::Tabs;
pub use ice_ui::panels::{Layout, SavedPanel, Scope, Surface};
pub use ice_ui::shortcuts::SurfaceKind;
fn presentation(kind: SurfaceKind) -> (&'static str, Icon) {
    let pt = i18n::panels();
    match kind {
        SurfaceKind::Terminal => (pt.surface_terminal, lucide::SQUARE_TERMINAL),
        SurfaceKind::Files => (pt.surface_files, lucide::FILES),
        SurfaceKind::Diff => (pt.surface_diff, lucide::FILE_DIFF),
        SurfaceKind::PullRequest => (pt.surface_pull_request, lucide::GIT_PULL_REQUEST),
        SurfaceKind::SideChat => (pt.surface_side_chat, lucide::MESSAGES_SQUARE),
    }
}

fn open_message(kind: SurfaceKind) -> Message {
    match kind {
        SurfaceKind::Terminal => Message::NewTerminal,
        SurfaceKind::Files => Message::Open(Surface::Files),
        SurfaceKind::Diff => Message::Open(Surface::Diff),
        SurfaceKind::PullRequest => Message::Open(Surface::PullRequest),
        SurfaceKind::SideChat => Message::NewSideChat,
    }
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    Expand,
    Resize(f32),
    NewSideChat,
    NewTerminal,
    Open(Surface),
    Select(Surface),
    SelectTerminal(u32),
    Close(Surface),
    CloseOthers(Surface),
    CloseAll,
    PromoteSideChat(String),
    RestoreActive(Scope),
    CheckoutChecked {
        request: u64,
        result: Result<bool, String>,
    },
    Surface(Scope, Box<SurfaceMessage>),
}

impl Message {
    pub(super) fn surface(scope: Scope, message: SurfaceMessage) -> Self {
        Self::Surface(scope, Box::new(message))
    }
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
    pub(super) pull_request: bool,
    pub(super) side_chat: bool,
}

impl Availability {
    pub(super) fn allows_kind(self, kind: SurfaceKind) -> bool {
        match kind {
            SurfaceKind::Terminal => self.terminal,
            SurfaceKind::Files => self.files,
            SurfaceKind::Diff => self.git,
            SurfaceKind::PullRequest => self.pull_request,
            SurfaceKind::SideChat => self.side_chat,
        }
    }
}

pub(super) enum TerminalAction {
    Show,
    Add,
    Select(u32),
    Hide,
}

pub(super) enum Effect {
    ComposerNotice(Notice),
    AddFileToChat(String),
    AddReference(ice::prompt_context::Reference),
    OpenInBrowser(PathBuf),
    AddSideChatToChat(String),
    PromoteSideChat(String),
    ToggleFavorite(ModelSelection),
    Preview(Option<String>, gallery::Selection),
    Transcript(transcript::Message),
    Error(String),
}

pub(super) struct Update {
    pub(super) task: Task<Message>,
    pub(super) terminal: Option<TerminalAction>,
    pub(super) effect: Option<Effect>,
}

impl Update {
    fn none() -> Self {
        Self {
            task: Task::none(),
            terminal: None,
            effect: None,
        }
    }

    fn task(task: Task<Message>) -> Self {
        Self {
            task,
            terminal: None,
            effect: None,
        }
    }

    fn from_pair((task, terminal): (Task<Message>, Option<TerminalAction>)) -> Self {
        Self {
            task,
            terminal,
            effect: None,
        }
    }

    fn effect(effect: Effect) -> Self {
        Self {
            task: Task::none(),
            terminal: None,
            effect: Some(effect),
        }
    }
}

#[derive(Default)]
struct Surfaces {
    ratio: Option<f32>,
    checkout: Option<PathBuf>,
    return_to_diff: Option<PathBuf>,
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
    remote: Option<Remote>,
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
            remote: None,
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
        self.open_spring.is_active()
            || self.expand_spring.is_active()
            || self.current().is_some_and(|v| v.side_chat.is_animating())
    }

    pub(super) fn is_layout_animating(&self) -> bool {
        self.open_spring.is_active() || self.expand_spring.is_active()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        let was_layout_animating = self.is_layout_animating();
        self.open_spring.step(dt);
        self.expand_spring.step(dt);
        if let Some(view) = self.current_mut() {
            view.side_chat.advance_motion(dt);
        }
        if was_layout_animating
            && !self.is_layout_animating()
            && self.layout() == Layout::Closed
            && let Some(view) = self.current_mut()
        {
            view.release_heavy_cache();
        }
    }

    pub(super) fn set_modifiers(&mut self, command: bool) {
        if let Some(view) = self.current_mut() {
            view.side_chat.set_modifiers(command);
        }
    }

    pub(super) fn close_pickers(&mut self) {
        if let Some(view) = self.current_mut() {
            view.side_chat.close_pickers();
        }
    }

    pub(super) fn dismiss(&mut self) -> bool {
        if self.layout() == Layout::Closed {
            return false;
        }
        let Some(view) = self.current_mut() else {
            return false;
        };
        let Some(id) = view
            .tabs
            .active
            .as_ref()
            .and_then(Surface::side_chat_id)
            .map(str::to_owned)
        else {
            return false;
        };
        view.side_chat.dismiss(&id)
    }

    pub(super) fn insert_thread(
        &mut self,
        id: &str,
        environment: &ice::environment::EnvironmentIdentity,
        thread: &Thread,
    ) -> Task<Message> {
        if !self.is_side_chat_visible(id) {
            return Task::none();
        }
        let Some(scope) = self.scope.clone() else {
            return Task::none();
        };
        let Some(view) = self.current_mut() else {
            return Task::none();
        };
        view.side_chat
            .insert_thread(id, environment, thread)
            .map(move |msg| Message::surface(scope.clone(), SurfaceMessage::SideChat(msg)))
    }

    pub(super) fn side_chat_image(&self, thread_id: &str, source: &str) -> Option<&ImageState> {
        self.current()?.side_chat.image(thread_id, source)
    }

    pub(super) fn load_side_chat_image(
        &mut self,
        thread_id: &str,
        source: &str,
        retry: bool,
    ) -> Task<Message> {
        let Some(scope) = self.scope.clone() else {
            return Task::none();
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Task::none();
        };
        view.side_chat
            .load_image(thread_id, source, retry)
            .map(move |message| Message::surface(scope.clone(), SurfaceMessage::SideChat(message)))
    }

    pub(super) fn is_side_chat_visible(&self, thread_id: &str) -> bool {
        self.layout() != Layout::Closed
            && matches!(self.active(), Some(Surface::SideChat(id)) if id == thread_id)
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

    // Lay out each pane at the wider end of its transition. Only the divider
    // and clip bounds move between frames, so long transcripts wrap once.
    pub(super) fn layout_widths(&self, width: f32, split_ratio: f32) -> (f32, f32) {
        let available = (width - 1.0).max(0.0);
        let split = available * split_ratio;
        let left = if self.open_spring.is_active() || self.layout() == Layout::Closed {
            width
        } else {
            split
        };
        let right = if self.expand_spring.is_active() || self.layout() == Layout::Expanded {
            width
        } else {
            available - split
        };
        (left, right)
    }

    pub(super) fn restore(&mut self, saved: Vec<SavedPanel>) {
        for SavedPanel { scope, tabs } in saved {
            let mut restored = Tabs {
                layout: tabs.layout,
                explorer_open: tabs.explorer_open,
                explorer_width: tabs.explorer_width,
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
                .or_else(|| restored.opened.first().cloned());
            self.surfaces.entry(scope).or_default().tabs = restored;
        }
        self.snap_layout();
    }

    pub(super) fn saved(&self, workspace: &Workspace) -> Vec<SavedPanel> {
        self.surfaces
            .iter()
            .filter_map(|(scope, state)| {
                if workspace
                    .threads
                    .get(&scope.thread)
                    .is_none_or(|thread| thread.project_id != scope.project)
                {
                    return None;
                }
                let mut tabs = state.tabs.clone();
                if !workspace.projects.is_empty() {
                    tabs.opened.retain(|surface| match surface {
                        Surface::SideChat(id) => workspace
                            .threads
                            .get(id)
                            .is_some_and(|t| t.metadata.archived_at.is_none()),
                        _ => true,
                    });
                    if tabs
                        .active
                        .as_ref()
                        .is_some_and(|active| !tabs.opened.contains(active))
                    {
                        tabs.active = tabs.opened.first().cloned();
                    }
                }
                (tabs.layout != Layout::Closed || !tabs.opened.is_empty()).then_some(SavedPanel {
                    scope: scope.clone(),
                    tabs,
                })
            })
            .collect()
    }

    pub(super) fn layout(&self) -> Layout {
        self.current().map_or(Layout::Closed, |v| v.tabs.layout)
    }

    pub(super) fn active(&self) -> Option<&Surface> {
        self.current()?.tabs.active.as_ref()
    }

    #[cfg(windows)]
    pub(super) fn accessible_controls(
        &self,
        controls: &mut std::collections::HashMap<
            iced::widget::Id,
            crate::app::accessibility::Control<crate::app::workbench::Message>,
        >,
    ) {
        let Some((scope, view)) = self.scope.as_ref().zip(self.current()) else {
            return;
        };
        for tab in &view.tabs.opened {
            if let Surface::File(path) = tab {
                let label = i18n::current().close_surface(&files::mention_path(path));
                controls.insert(
                    format!("close-{}", tab.close_id()).into(),
                    crate::app::accessibility::Control::button(
                        &label,
                        super::Message::RightPanel(Message::Close(tab.clone())),
                    ),
                );
            }
        }
        if view.tabs.active == Some(Surface::Diff) {
            view.diff.accessible_controls(controls, |message| {
                crate::app::workbench::Message::RightPanel(Message::surface(
                    scope.clone(),
                    SurfaceMessage::Diff(message),
                ))
            });
        }
    }

    fn current(&self) -> Option<&Surfaces> {
        self.surfaces.get(self.scope.as_ref()?)
    }

    fn current_mut(&mut self) -> Option<&mut Surfaces> {
        self.surfaces.get_mut(self.scope.as_ref()?)
    }

    pub(super) fn diff_visible(&self) -> bool {
        self.layout() != Layout::Closed && self.active() == Some(&Surface::Diff)
    }

    pub(super) fn refresh_diff(
        &mut self,
        session: Option<&Session>,
        stats: ice_code_server::local::CheckoutStats,
    ) -> Task<Message> {
        if !self.diff_visible() {
            return Task::none();
        }
        let Some((scope, session)) = self.scope.clone().zip(session) else {
            return Task::none();
        };
        if let Some(view) = self.surfaces.get_mut(&scope)
            && let diff::Action::Task(task) = view.diff.update(
                diff::Message::CheckoutChanged(stats),
                session,
                &scope.project,
            )
        {
            return task.map(move |m| Message::surface(scope.clone(), SurfaceMessage::Diff(m)));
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
        backend: &Backend,
    ) -> Task<Message> {
        let workspace = &backend.workspace;
        let session = backend.session.as_ref();
        let reconnected = self
            .remote
            .as_ref()
            .zip(backend.remote.as_ref())
            .is_some_and(|(old, new)| !old.same_workspace(new));
        self.remote = backend.remote.clone();
        let next = target
            .zip(backend.environment())
            .map(|((project, thread), environment)| Scope {
                environment: environment.id,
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
        if reconnected {
            for cached in self.surfaces.values_mut() {
                cached.files.release_cache();
                cached.diff.release_cache();
            }
        }
        let view = self.surfaces.entry(scope.clone()).or_default();
        if !workspace.projects.is_empty() {
            let active_surface = view.tabs.active.clone();
            view.tabs.opened.retain(|surface| match surface {
                Surface::SideChat(id) => {
                    if let Some(thread) = workspace.threads.get(id) {
                        thread.metadata.archived_at.is_none()
                    } else {
                        // Keep the active deleted side chat open so the pane shows the deleted notice.
                        active_surface.as_ref() == Some(surface)
                    }
                }
                _ => true,
            });
            if view
                .tabs
                .active
                .as_ref()
                .is_some_and(|active| !view.tabs.opened.contains(active))
            {
                view.tabs.active = view.tabs.opened.first().cloned();
            }
        }
        let checkout = workspace
            .threads
            .get(&scope.thread)
            .and_then(|t| t.metadata.worktree_path.clone());
        let checkout_changed = view.checkout != checkout;
        if checkout_changed {
            view.checkout = checkout;
        }
        if let Some(source) = file_source(session, self.remote.as_ref(), &scope, workspace) {
            view.files
                .set_checkout(source, &scope.project, view.checkout.as_deref());
        }
        let open_side_chats: Vec<String> = view
            .tabs
            .side_chat_ids()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let side_chat_refs: Vec<&str> = open_side_chats.iter().map(String::as_str).collect();
        let side_chat = if !side_chat_refs.is_empty() {
            let scope_key = scope.clone();
            view.side_chat
                .sync(&side_chat_refs, &scope.project, session, workspace)
                .map(move |message| {
                    Message::surface(scope_key.clone(), SurfaceMessage::SideChat(message))
                })
        } else {
            view.side_chat.clear();
            Task::none()
        };
        let restore = if (switched || checkout_changed || reconnected)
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

    pub(super) fn open_side_chat(
        &mut self,
        thread_id: String,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        let opened = if let Some(view) = self.current_mut() {
            view.tabs.activate(Surface::SideChat(thread_id));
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
        (Task::none(), None)
    }

    pub(super) fn start_side_chat_with_prompt(
        &mut self,
        parent_id: &str,
        prompt: String,
        files: Vec<DraftFile>,
        backend: &Backend,
        settings: &Settings,
    ) -> Update {
        let (Some(scope), Some(session)) = (self.scope.clone(), backend.session.as_ref()) else {
            return Update::none();
        };
        let thread_id = match session.fork_side_chat(parent_id) {
            Ok(id) => id,
            Err(error) => return Update::effect(Effect::Error(error.to_string())),
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Update::none();
        };
        view.tabs.activate(Surface::SideChat(thread_id.clone()));
        if view.tabs.layout == Layout::Closed {
            view.tabs.layout = Layout::Split;
        }
        let action = view.side_chat.start_with_prompt(
            &thread_id,
            &scope.project,
            prompt,
            files,
            backend,
            settings,
        );
        self.animate_layout();
        self.finish_side_chat_action(scope, action, backend)
    }

    pub(super) fn close_side_chat_tab(
        &mut self,
        thread_id: &str,
        delete_unused: bool,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        self.close_surface(
            &Surface::SideChat(thread_id.to_owned()),
            delete_unused,
            session,
            workspace,
        )
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        backend: &Backend,
        settings: &Settings,
    ) -> Update {
        let session = backend.session.as_ref();
        let workspace = &backend.workspace;
        match message {
            Message::Toggle if self.layout() == Layout::Closed => {
                let files_only = self.remote.is_some();
                let Some(view) = self.current_mut() else {
                    return Update::none();
                };
                if files_only && view.tabs.active.is_none() {
                    view.tabs.activate(Surface::Files);
                }
                view.tabs.layout = Layout::Split;
                self.animate_layout();
                let (task, terminal) = self.load_active(session, workspace);
                return Update {
                    task: Task::batch([task, self.probe(session, true)]),
                    terminal,
                    effect: None,
                };
            }
            Message::Toggle => {
                if let Some(view) = self.current_mut() {
                    view.tabs.layout = Layout::Closed;
                    if view.tabs.opened.contains(&Surface::PullRequest) {
                        view.pull_request.close();
                    }
                    self.animate_layout();
                    if !self.is_layout_animating()
                        && let Some(view) = self.current_mut()
                    {
                        view.release_heavy_cache();
                    }
                }
            }
            Message::Expand => {
                let Some(view) = self.current_mut() else {
                    return Update::none();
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
            Message::NewSideChat => {
                let (Some(scope), Some(session)) = (self.scope.clone(), session) else {
                    return Update::none();
                };
                match session.fork_side_chat(&scope.thread) {
                    Ok(thread_id) => {
                        return Update::from_pair(self.open_side_chat(
                            thread_id,
                            Some(session),
                            workspace,
                        ));
                    }
                    Err(error) => return Update::effect(Effect::Error(error.to_string())),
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
                    return Update::from_pair(self.load_active(session, workspace));
                }
            }
            Message::NewTerminal => {
                if let Some(view) = self.current_mut() {
                    let action = if view.tabs.opened.contains(&Surface::Terminal) {
                        TerminalAction::Add
                    } else {
                        TerminalAction::Show
                    };
                    view.tabs.activate(Surface::Terminal);
                    return Update::from_pair((Task::none(), Some(action)));
                }
            }
            Message::SelectTerminal(number) => {
                if let Some(view) = self.current_mut()
                    && view.tabs.opened.contains(&Surface::Terminal)
                {
                    view.tabs.active = Some(Surface::Terminal);
                    return Update::from_pair((Task::none(), Some(TerminalAction::Select(number))));
                }
            }
            Message::Select(surface) => {
                if let Some(view) = self
                    .scope
                    .as_ref()
                    .and_then(|scope| self.surfaces.get_mut(scope))
                    && view.tabs.opened.contains(&surface)
                    && view.tabs.active.as_ref() != Some(&surface)
                {
                    view.tabs.active = Some(surface);
                    return Update::from_pair(self.load_active(session, workspace));
                }
            }
            Message::Close(surface) => {
                return Update::from_pair(self.close_surface(&surface, true, session, workspace));
            }
            Message::CloseOthers(keep) => {
                return Update::from_pair(self.close_others(&keep, session, workspace));
            }
            Message::CloseAll => {
                return Update::from_pair(self.close_all(session, workspace));
            }
            Message::PromoteSideChat(id) => {
                let (task, terminal) =
                    self.close_surface(&Surface::SideChat(id.clone()), false, session, workspace);
                return Update {
                    task,
                    terminal,
                    effect: Some(Effect::PromoteSideChat(id)),
                };
            }
            Message::RestoreActive(scope)
                if self.scope.as_ref() == Some(&scope) && self.layout() != Layout::Closed =>
            {
                return Update::from_pair(self.load_active(session, workspace));
            }
            Message::CheckoutChecked { request, result } if request == self.checkout_request => {
                if let Some(checkout) = &mut self.checkout {
                    checkout.result = Some(result);
                }
            }
            Message::Surface(scope, message) => {
                if backend
                    .environment()
                    .is_some_and(|environment| environment.id == scope.environment)
                {
                    return self.update_surface(scope, *message, backend, settings);
                }
            }
            Message::RestoreActive(_) | Message::CheckoutChecked { .. } => {}
        }
        Update::none()
    }

    pub(super) fn close(
        &mut self,
        surface: Surface,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        self.close_surface(&surface, true, session, workspace)
    }

    fn close_surface(
        &mut self,
        surface: &Surface,
        delete_unused_side_chat: bool,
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
        if let Surface::File(path) = surface
            && view.files.prevent_close(path)
        {
            view.tabs.active = Some(surface.clone());
            return self.load_active(session, workspace);
        }
        let active = view.tabs.active.as_ref() == Some(surface);
        if !view.tabs.close(surface) {
            return (Task::none(), None);
        }
        if let Surface::File(path) = surface
            && view.return_to_diff.as_ref() == Some(path)
            && active
            && view.tabs.opened.contains(&Surface::Diff)
        {
            view.tabs.active = Some(Surface::Diff);
        }
        cleanup_closed_surface(view, surface, delete_unused_side_chat, session);
        if matches!(surface, Surface::File(_) | Surface::Files) && view.tabs.opened.is_empty() {
            view.tabs.layout = Layout::Closed;
            self.animate_layout();
            return (Task::none(), None);
        }
        let (task, terminal) = if active {
            self.load_active(session, workspace)
        } else {
            (Task::none(), None)
        };
        (
            task,
            if *surface == Surface::Terminal {
                Some(TerminalAction::Hide)
            } else {
                terminal
            },
        )
    }

    fn close_others(
        &mut self,
        keep: &Surface,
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
        if let Some(dirty) = view.tabs.opened.iter().find(|tab| {
            *tab != keep && matches!(tab, Surface::File(path) if view.files.prevent_close(path))
        }) {
            view.tabs.active = Some(dirty.clone());
            return self.load_active(session, workspace);
        }
        let prev_active = view.tabs.active.clone();
        let closed = view.tabs.close_others(keep);
        if closed.is_empty() {
            return (Task::none(), None);
        }
        let mut closed_terminal = false;
        for surface in &closed {
            if *surface == Surface::Terminal {
                closed_terminal = true;
            }
            cleanup_closed_surface(view, surface, true, session);
        }
        let active_changed = view.tabs.active != prev_active;
        let (task, terminal) = if active_changed {
            self.load_active(session, workspace)
        } else {
            (Task::none(), None)
        };
        (
            task,
            if closed_terminal && *keep != Surface::Terminal {
                Some(TerminalAction::Hide)
            } else {
                terminal
            },
        )
    }

    fn close_all(
        &mut self,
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
        if let Some(dirty) = view
            .tabs
            .opened
            .iter()
            .find(|tab| matches!(tab, Surface::File(path) if view.files.prevent_close(path)))
        {
            view.tabs.active = Some(dirty.clone());
            return self.load_active(session, workspace);
        }
        let closed = view.tabs.close_all();
        let mut closed_terminal = false;
        for surface in &closed {
            if *surface == Surface::Terminal {
                closed_terminal = true;
            }
            cleanup_closed_surface(view, surface, true, session);
        }
        (
            Task::none(),
            closed_terminal.then_some(TerminalAction::Hide),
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
                    && matches!(self.active(), Some(Surface::File(_)))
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
                        Message::surface(scope_key.clone(), SurfaceMessage::Files(message))
                    });
            } else {
                view.files.invalidate_language(id);
            }
        }
        reload
    }

    fn load_active(
        &mut self,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        let Some(scope) = self.scope.clone() else {
            return (Task::none(), None);
        };
        let Some(source) = file_source(session, self.remote.as_ref(), &scope, workspace) else {
            return (Task::none(), None);
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return (Task::none(), None);
        };
        let task = match (view.tabs.active.clone(), session) {
            (Some(Surface::Files), _) => view
                .files
                .open(source, &scope.project)
                .map(SurfaceMessage::Files),
            (Some(Surface::File(path)), _) => view
                .files
                .resume_file(source, &scope.project, path)
                .map(SurfaceMessage::Files),
            (Some(Surface::Terminal), _) => {
                return (Task::none(), Some(TerminalAction::Show));
            }
            (Some(Surface::Diff), _) => {
                let Some(project) = workspace.projects.get(&scope.project) else {
                    return (Task::none(), None);
                };
                view.diff
                    .open_workspace(
                        source,
                        &scope.project,
                        &project.root,
                        view.checkout.as_deref(),
                        workspace.threads.get(&scope.thread).map(AsRef::as_ref),
                    )
                    .map(SurfaceMessage::Diff)
            }
            (Some(Surface::PullRequest), Some(session)) => view
                .pull_request
                .open(session, &scope.project)
                .map(SurfaceMessage::PullRequest),
            (Some(Surface::SideChat(thread_id)), Some(session)) => view
                .side_chat
                .open(&thread_id, &scope.project, Some(session), workspace)
                .map(SurfaceMessage::SideChat),
            _ => Task::none(),
        };
        (
            task.map(move |message| Message::surface(scope.clone(), message)),
            None,
        )
    }

    pub(super) fn show_project_file(&mut self, backend: &Backend, path: PathBuf) -> Task<Message> {
        self.show_project_file_at(backend, path, None)
    }

    pub(super) fn show_project_file_at(
        &mut self,
        backend: &Backend,
        path: PathBuf,
        target: Option<(usize, usize)>,
    ) -> Task<Message> {
        let Some(scope) = self.scope.clone() else {
            return Task::none();
        };
        let Some(source) = file_source(
            backend.session.as_ref(),
            backend.remote.as_ref(),
            &scope,
            &backend.workspace,
        ) else {
            return Task::none();
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Task::none();
        };
        if view.tabs.layout == Layout::Closed {
            view.tabs.layout = Layout::Split;
        }
        let task = show_file(view, &scope, path, source, target);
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
            Message::surface(scope.clone(), SurfaceMessage::PullRequest(message))
        }))
    }

    fn update_surface(
        &mut self,
        scope: Scope,
        message: SurfaceMessage,
        backend: &Backend,
        settings: &Settings,
    ) -> Update {
        let session = backend.session.as_ref();
        let Some(source) =
            file_source(session, backend.remote.as_ref(), &scope, &backend.workspace)
        else {
            return Update::none();
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Update::none();
        };
        let files_active = self.scope.as_ref() == Some(&scope)
            && matches!(view.tabs.active, Some(Surface::Files | Surface::File(_)));
        match message {
            SurfaceMessage::Files(files::Message::Comment(request)) if files_active => view
                .files
                .comment(request)
                .map_or_else(Update::none, |reference| {
                    Update::effect(Effect::AddReference(reference))
                }),
            SurfaceMessage::Files(files::Message::AddToChat(path)) if files_active => {
                Update::effect(Effect::AddFileToChat(files::mention_path(&path)))
            }
            SurfaceMessage::Files(message) => {
                match &message {
                    files::Message::Select(_)
                    | files::Message::Browse
                    | files::Message::ToggleExplorer
                    | files::Message::ResizeExplorer(_)
                        if !files_active =>
                    {
                        return Update::none();
                    }
                    files::Message::Select(path) => view.tabs.open_file(path.clone()),
                    files::Message::Browse => {
                        view.tabs.activate(Surface::Files);
                        return Update::from_pair(self.load_active(session, &backend.workspace));
                    }
                    files::Message::ToggleExplorer => {
                        view.tabs.explorer_open = !view.tabs.explorer_open;
                        return Update::from_pair(self.load_active(session, &backend.workspace));
                    }
                    files::Message::ResizeExplorer(width) => {
                        view.tabs.explorer_width = Some(*width);
                        return Update::none();
                    }
                    _ => {}
                }
                let task = view
                    .files
                    .update(message, source, &scope.project)
                    .map(SurfaceMessage::Files);
                Update::task(task.map(move |message| Message::surface(scope.clone(), message)))
            }
            SurfaceMessage::Diff(diff::Message::Comment)
                if self.scope.as_ref() == Some(&scope)
                    && view.tabs.active == Some(Surface::Diff) =>
            {
                view.diff
                    .take_comment()
                    .map_or_else(Update::none, |reference| {
                        Update::effect(Effect::AddReference(reference))
                    })
            }
            SurfaceMessage::Diff(message) => {
                let thread = backend
                    .workspace
                    .threads
                    .get(&scope.thread)
                    .map(AsRef::as_ref);
                match view
                    .diff
                    .update_workspace(message, source, &scope.project, thread)
                {
                    diff::Action::None => Update::none(),
                    diff::Action::Task(task) => Update::task(task.map(move |message| {
                        Message::surface(scope.clone(), SurfaceMessage::Diff(message))
                    })),
                    diff::Action::OpenInBrowser(path)
                        if self.scope.as_ref() == Some(&scope)
                            && view.tabs.active == Some(Surface::Diff) =>
                    {
                        Update::effect(Effect::OpenInBrowser(path))
                    }
                    diff::Action::OpenFile(path)
                        if self.scope.as_ref() == Some(&scope)
                            && view.tabs.active == Some(Surface::Diff) =>
                    {
                        view.return_to_diff = Some(path.clone());
                        Update::task(show_file(view, &scope, path, source, None))
                    }
                    diff::Action::OpenFile(_) | diff::Action::OpenInBrowser(_) => Update::none(),
                }
            }
            SurfaceMessage::PullRequest(message) => {
                let Some(session) = session else {
                    return Update::none();
                };
                let task = view
                    .pull_request
                    .update(message, session, &scope.project)
                    .map(SurfaceMessage::PullRequest);
                Update::task(task.map(move |message| Message::surface(scope.clone(), message)))
            }
            SurfaceMessage::SideChat(message) => {
                let action = view
                    .side_chat
                    .update(message, &scope.project, backend, settings);
                self.finish_side_chat_action(scope, action, backend)
            }
        }
    }

    fn finish_side_chat_action(
        &mut self,
        scope: Scope,
        action: side_chat::Action,
        backend: &Backend,
    ) -> Update {
        match action {
            side_chat::Action::None => Update::none(),
            side_chat::Action::Task(task) => Update::task(task.map(move |message| {
                Message::surface(scope.clone(), SurfaceMessage::SideChat(message))
            })),
            side_chat::Action::Notify(notice, task) => Update {
                task: task.map(move |message| {
                    Message::surface(scope.clone(), SurfaceMessage::SideChat(message))
                }),
                ..Update::effect(Effect::ComposerNotice(notice))
            },
            side_chat::Action::AddToChat(id) => Update::effect(Effect::AddSideChatToChat(id)),
            side_chat::Action::Close(id) => Update::from_pair(self.close_surface(
                &Surface::SideChat(id),
                true,
                backend.session.as_ref(),
                &backend.workspace,
            )),
            side_chat::Action::Deleted(id) => Update::from_pair(self.close_surface(
                &Surface::SideChat(id),
                false,
                backend.session.as_ref(),
                &backend.workspace,
            )),
            side_chat::Action::ToggleFavorite(model) => {
                Update::effect(Effect::ToggleFavorite(model))
            }
            side_chat::Action::Preview(origin, selection) => {
                Update::effect(Effect::Preview(origin, selection))
            }
            side_chat::Action::Transcript(message) => Update::effect(Effect::Transcript(message)),
        }
    }

    pub(super) fn tabs<'a>(
        &'a self,
        workspace: &'a Workspace,
        terminal: &'a terminal::Panel,
        colors: Colors,
    ) -> Option<Element<'a, Message>> {
        let view = self.current()?;
        if view.tabs.opened.is_empty() {
            return None;
        }
        let locale = i18n::current();
        let pt = locale.panels();
        // Keep the saved terminal surface independent of its live session tabs.
        let terminal_tabs = terminal.right_tabs();
        let multiple_terminals = terminal_tabs.is_some_and(|(tabs, _)| tabs.len() > 1);
        let mut entries = Vec::new();
        let mut active_index = None;
        for surface in &view.tabs.opened {
            let active = view.tabs.active.as_ref() == Some(surface);
            if *surface == Surface::Terminal
                && let Some((tabs, selected)) = terminal_tabs
            {
                for tab in tabs {
                    if active && tab.number == selected {
                        active_index = Some(entries.len());
                    }
                    entries.push((surface, Some(tab)));
                }
            } else {
                if active {
                    active_index = Some(entries.len());
                }
                entries.push((surface, None));
            }
        }
        let multiple = view.tabs.opened.len() > 1;
        let tab_items: Vec<Element<'a, Message>> = entries
            .into_iter()
            .enumerate()
            .map(|(index, (surface, session))| {
                let selected = active_index == Some(index);
                let variant = if selected {
                    ButtonStyle::Plain
                } else {
                    ButtonStyle::Quiet
                };
                let (full_name, display_name, icon_el): (String, String, Element<'a, Message>) =
                    match surface {
                        Surface::File(path) => {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            let title = sidebar::short(&name, 24);
                            (
                                files::mention_path(path),
                                if view.files.modified(path) {
                                    format!("● {title}")
                                } else {
                                    title
                                },
                                lucide::FILE.sized(13).into(),
                            )
                        }
                        Surface::SideChat(id) => {
                            let thread = workspace.threads.get(id).map(std::sync::Arc::as_ref);
                            let full = thread
                                .map(|t| t.title.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(pt.surface_side_chat);
                            let short = sidebar::short(full, 22);
                            let icon = side_chat_tab_icon(thread, colors);
                            (full.to_owned(), short, icon)
                        }
                        other => {
                            let (name, icon) = other.static_presentation();
                            (name.to_owned(), name.to_owned(), icon.sized(13).into())
                        }
                    };
                let (display_name, select) = match session {
                    Some(tab) => (
                        locale.terminal_tab(tab.number),
                        (!tab.closing).then_some(Message::SelectTerminal(tab.number)),
                    ),
                    None => (display_name, Some(Message::Select(surface.clone()))),
                };
                let mut title_button = style::control_with(
                    row![
                        container(icon_el).width(16).center_x(16),
                        style::ui_text(display_name).size(style::scaled(12.0)),
                    ]
                    .spacing(5)
                    .align_y(Center),
                    variant,
                )
                .size(Size::Xs)
                .padding_x(7.0)
                .on_press_maybe(select);
                if selected {
                    title_button = title_button.without_background();
                }
                let title: Element<'a, Message> =
                    if matches!(surface, Surface::SideChat(_) | Surface::File(_)) {
                        ice_ui::tooltip::tooltip(title_button, full_name.clone()).into()
                    } else if session.is_some() && selected {
                        ice_ui::tooltip::tooltip(title_button, terminal.selected_status()).into()
                    } else {
                        title_button.into()
                    };
                let tab_row = if session.is_some() && multiple_terminals {
                    title
                } else {
                    let close = style::icon_control(
                        lucide::X,
                        ButtonStyle::Quiet,
                        Some(Message::Close(surface.clone())),
                    )
                    .size(Size::IconXs)
                    .width(18.0)
                    .height(18.0);
                    let background = if selected {
                        colors.selected
                    } else {
                        colors.hover
                    };
                    let close = container(ice_ui::tooltip::tooltip(
                        close,
                        locale.close_surface(&full_name),
                    ))
                    .id(format!("close-{}", surface.close_id()))
                    .style(move |_| container::Style {
                        background: Some(background.into()),
                        border: iced::border::rounded(5.0),
                        ..Default::default()
                    });
                    hover(
                        title,
                        container(close)
                            .padding(iced::Padding {
                                top: 0.0,
                                right: 0.0,
                                bottom: 0.0,
                                left: 7.0,
                            })
                            .center_y(Fill),
                    )
                };
                let tab_row = mouse_area(tab_row).on_middle_press(Message::Close(surface.clone()));
                let mut tab_menu = menu().min_width(style::scaled(168.0));
                if let Surface::SideChat(id) = surface {
                    tab_menu = tab_menu
                        .item(
                            item(pt.side_chat_open_in_main)
                                .icon(lucide::ARROW_UP_LEFT)
                                .on_select(Message::PromoteSideChat(id.clone())),
                        )
                        .separator();
                }
                let close_others = if multiple {
                    item(pt.side_chat_close_others).on_select(Message::CloseOthers(surface.clone()))
                } else {
                    item(pt.side_chat_close_others)
                };
                tab_menu = tab_menu
                    .item(
                        item(locale.close_surface(&full_name))
                            .icon(lucide::X)
                            .on_select(Message::Close(surface.clone())),
                    )
                    .item(close_others)
                    .item(item(pt.side_chat_close_all).on_select(Message::CloseAll));
                context_menu(tab_row, tab_menu).into()
            })
            .collect();
        let anchor = if active_index == tab_items.len().checked_sub(1) {
            scrollable::Anchor::End
        } else {
            scrollable::Anchor::Start
        };
        let indicator = motion::tab_indicator(tab_items, active_index, colors.selected)
            .pill(true)
            .spacing(5.0)
            .padding([2.0, 7.0])
            .radius(6.0);
        let strip = scrollable(indicator)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .anchor(anchor)
                    .width(4)
                    .scroller_width(3)
                    .spacing(3),
            ))
            .style(scrolling::style)
            .width(iced::Shrink);
        Some(strip.into())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view<'a>(
        &'a self,
        backend: &'a Backend,
        settings: &'a Settings,
        preferences: Preferences,
        panel_width: f32,
        viewport: Viewport,
        available: Availability,
        colors: Colors,
    ) -> Element<'a, Message> {
        if let Some((scope, view)) = self.scope.as_ref().zip(self.current()) {
            let child = match view.tabs.active.as_ref() {
                Some(Surface::Files) => Some(view.files.view(colors).map(SurfaceMessage::Files)),
                Some(Surface::File(path)) => Some(
                    view.files
                        .view_file(
                            path,
                            colors,
                            panel_width,
                            view.tabs
                                .explorer_open
                                .then_some(view.tabs.explorer_width.unwrap_or(256)),
                        )
                        .map(SurfaceMessage::Files),
                ),
                Some(Surface::Diff) => Some(
                    view.diff
                        .view(colors, preferences.diff_layout)
                        .map(SurfaceMessage::Diff),
                ),
                Some(Surface::PullRequest) => Some(
                    view.pull_request
                        .view(colors, preferences.diff_layout)
                        .map(SurfaceMessage::PullRequest),
                ),
                Some(Surface::SideChat(thread_id)) => Some(
                    view.side_chat
                        .view(
                            thread_id,
                            &scope.project,
                            backend,
                            settings,
                            preferences,
                            panel_width,
                            viewport,
                            colors,
                        )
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
                let scope_key = scope.clone();
                return child.map(move |message| Message::surface(scope_key.clone(), message));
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

fn side_chat_tab_icon<'a, M: 'a>(thread: Option<&Thread>, colors: Colors) -> Element<'a, M> {
    let dot_color = thread.and_then(|thread| {
        let active = thread.runs.last().filter(|run| run.status.is_active())?;
        if !active.approvals.is_empty() || active.questions.iter().any(|q| !q.message_response) {
            Some(colors.warning)
        } else {
            Some(colors.accent)
        }
    });
    let base = lucide::MESSAGES_SQUARE.sized(13);
    let Some(dot_color) = dot_color else {
        return base.into();
    };
    let dot = style::surface(Space::new().width(6).height(6), dot_color, 3.0);
    Stack::new()
        .push(container(base).padding([1, 2]))
        .push(container(dot).align_right(Fill).align_bottom(Fill))
        .width(17)
        .height(15)
        .into()
}

fn cleanup_closed_surface(
    view: &mut Surfaces,
    surface: &Surface,
    delete_unused_side_chat: bool,
    session: Option<&Session>,
) {
    match surface {
        Surface::Files | Surface::File(_) => {
            if let Surface::File(path) = surface {
                view.files.close_file(path);
                if view.return_to_diff.as_ref() == Some(path) {
                    view.return_to_diff = None;
                }
            }
            if !view
                .tabs
                .opened
                .iter()
                .any(|tab| matches!(tab, Surface::Files | Surface::File(_)))
            {
                view.files.release_cache();
            }
        }
        Surface::Diff => {
            view.return_to_diff = None;
            view.diff.release_cache();
        }
        Surface::PullRequest => view.pull_request.close(),
        Surface::Terminal => {}
        Surface::SideChat(id) => {
            view.side_chat.remove(id);
            if delete_unused_side_chat && let Some(session) = session {
                let _ = session.delete_unused_side_chat(id);
            }
        }
    }
}

fn layout_targets(layout: Layout) -> (f32, f32) {
    match layout {
        Layout::Closed => (0.0, 0.0),
        Layout::Split => (1.0, 0.0),
        Layout::Expanded => (1.0, 1.0),
    }
}

fn file_source<'a>(
    session: Option<&'a Session>,
    remote: Option<&'a Remote>,
    scope: &'a Scope,
    workspace: &Workspace,
) -> Option<files::Source<'a>> {
    if let Some(session) = session {
        return Some(files::Source::Local(session));
    }
    Some(files::Source::Remote {
        client: remote?,
        environment: scope.environment,
        thread: workspace
            .threads
            .contains_key(&scope.thread)
            .then_some(scope.thread.as_str()),
    })
}

fn show_file(
    view: &mut Surfaces,
    scope: &Scope,
    path: PathBuf,
    session: files::Source<'_>,
    target: Option<(usize, usize)>,
) -> Task<Message> {
    view.files
        .set_checkout(session, &scope.project, view.checkout.as_deref());
    let task = if path.as_os_str().is_empty() || path == std::path::Path::new(".") {
        view.tabs.activate(Surface::Files);
        view.files.open(session, &scope.project)
    } else {
        view.tabs.open_file(path.clone());
        view.files
            .open_file_at(session, &scope.project, path, target)
    };
    let scope = scope.clone();
    task.map(move |message| Message::surface(scope.clone(), SurfaceMessage::Files(message)))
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
                .map(|(label, icon, key, kind)| { surface_row(label, icon, key, kind, colors) })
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
    for (label, icon, key, kind) in surfaces(available) {
        let mut option = item(label).icon(icon).shortcut(key);
        if let Some(kind) = kind {
            option = option.on_select(open_message(kind));
        }
        options = options.item(option);
    }
    dropdown_menu(trigger, options)
        .align(Align::Start)
        .animate(false)
        .into()
}

type SurfaceEntry = (&'static str, Icon, &'static str, Option<SurfaceKind>);

fn surfaces(available: Availability) -> [SurfaceEntry; 8] {
    let pt = i18n::panels();
    let entry = |kind: SurfaceKind, key| {
        let (label, icon) = presentation(kind);
        (
            label,
            icon,
            key,
            available.allows_kind(kind).then_some(kind),
        )
    };
    [
        (pt.surface_browser, lucide::EARTH, "B", None),
        entry(SurfaceKind::Terminal, "T"),
        entry(SurfaceKind::Files, "F"),
        entry(SurfaceKind::Diff, "D"),
        entry(SurfaceKind::PullRequest, "P"),
        (pt.surface_linked_items, lucide::LINK_2, "L", None),
        (pt.surface_device, lucide::SMARTPHONE, "M", None),
        entry(SurfaceKind::SideChat, "S"),
    ]
}

fn surface_row(
    label: &'static str,
    icon: Icon,
    key: &'static str,
    kind: Option<SurfaceKind>,
    colors: Colors,
) -> Element<'static, Message> {
    let tone = if kind.is_some() {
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
        .disabled(kind.is_none())
        .on_press_maybe(kind.map(open_message))
        .into()
}
