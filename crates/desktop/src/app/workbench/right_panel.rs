use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};

use ice::orchestration::{ModelSelection, Thread, Workspace};
use ice_code_server::local::Session;
use ice_ui::{
    context_menu, dropdown_menu,
    menu::{item, menu},
};
use iced::{
    Center, Element, Fill, Size as Viewport, Task,
    widget::{Space, Stack, column, container, mouse_area, row, scrollable},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use shadcn_iced::{
    Icon, button::Size, icon::lucide, kbd::kbd, primitive::Align, separator::separator,
};
use uuid::Uuid;

use super::{
    composer::DraftFile,
    gallery, sidebar,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum SurfaceKind {
    Terminal,
    Files,
    Diff,
    PullRequest,
    SideChat,
}

impl SurfaceKind {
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

    fn open_message(self) -> Message {
        match self {
            Self::Terminal => Message::Open(Surface::Terminal),
            Self::Files => Message::Open(Surface::Files),
            Self::Diff => Message::Open(Surface::Diff),
            Self::PullRequest => Message::Open(Surface::PullRequest),
            Self::SideChat => Message::NewSideChat,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum Surface {
    Terminal,
    Files,
    Diff,
    PullRequest,
    SideChat(String),
}

impl Surface {
    fn from_saved(value: &str) -> Option<Self> {
        match value {
            "terminal" => Some(Self::Terminal),
            "files" => Some(Self::Files),
            "diff" => Some(Self::Diff),
            "pull-request" => Some(Self::PullRequest),
            _ => value
                .strip_prefix("side-chat:")
                .filter(|id| !id.is_empty())
                .map(|id| Self::SideChat(id.to_owned())),
        }
    }

    fn close_id(&self) -> String {
        match self {
            Self::Terminal => "Terminal".to_owned(),
            Self::Files => "Files".to_owned(),
            Self::Diff => "Diff".to_owned(),
            Self::PullRequest => "Pull request".to_owned(),
            Self::SideChat(id) => format!("side-chat-{id}"),
        }
    }

    fn side_chat_id(&self) -> Option<&str> {
        match self {
            Self::SideChat(id) => Some(id.as_str()),
            _ => None,
        }
    }

    fn static_presentation(&self) -> (&'static str, Icon) {
        let pt = i18n::panels();
        match self {
            Self::Terminal => (pt.surface_terminal, lucide::SQUARE_TERMINAL),
            Self::Files => (pt.surface_files, lucide::FILES),
            Self::Diff => (pt.surface_diff, lucide::FILE_DIFF),
            Self::PullRequest => (pt.surface_pull_request, lucide::GIT_PULL_REQUEST),
            Self::SideChat(_) => (pt.surface_side_chat, lucide::MESSAGES_SQUARE),
        }
    }
}

impl Serialize for Surface {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Terminal => serializer.serialize_str("terminal"),
            Self::Files => serializer.serialize_str("files"),
            Self::Diff => serializer.serialize_str("diff"),
            Self::PullRequest => serializer.serialize_str("pull-request"),
            Self::SideChat(id) => serializer.serialize_str(&format!("side-chat:{id}")),
        }
    }
}

impl<'de> Deserialize<'de> for Surface {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_saved(&value)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown surface: {value}")))
    }
}

fn deserialize_surfaces<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Surface>, D::Error> {
    let raw = Vec::<String>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|value| Surface::from_saved(&value))
        .collect())
}

fn deserialize_active_surface<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Surface>, D::Error> {
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(raw.and_then(|value| Surface::from_saved(&value)))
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
    NewSideChat,
    Open(Surface),
    Select(Surface),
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
    pub(super) side_chat: bool,
}

impl Availability {
    pub(super) fn allows_kind(self, kind: SurfaceKind) -> bool {
        match kind {
            SurfaceKind::Terminal => self.terminal,
            SurfaceKind::Files => self.files,
            SurfaceKind::Diff | SurfaceKind::PullRequest => self.git,
            SurfaceKind::SideChat => self.side_chat,
        }
    }
}

pub(super) enum TerminalAction {
    Show,
    Hide,
}

pub(super) enum Effect {
    AddFileToChat(String),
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

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
struct Tabs {
    #[serde(default)]
    layout: Layout,
    #[serde(default, deserialize_with = "deserialize_surfaces")]
    opened: Vec<Surface>,
    #[serde(default, deserialize_with = "deserialize_active_surface")]
    active: Option<Surface>,
}

impl Tabs {
    fn activate(&mut self, surface: Surface) {
        if !self.opened.contains(&surface) {
            self.opened.push(surface.clone());
        }
        self.active = Some(surface);
    }

    fn close(&mut self, surface: &Surface) -> bool {
        let Some(index) = self.opened.iter().position(|tab| tab == surface) else {
            return false;
        };
        self.opened.remove(index);
        if self.active.as_ref() == Some(surface) {
            self.active = self
                .opened
                .get(index)
                .or_else(|| self.opened.last())
                .cloned();
        }
        true
    }

    fn close_others(&mut self, keep: &Surface) -> Vec<Surface> {
        let mut closed = Vec::new();
        self.opened.retain(|tab| {
            if tab == keep {
                true
            } else {
                closed.push(tab.clone());
                false
            }
        });
        if self.opened.contains(keep) {
            self.active = Some(keep.clone());
        } else {
            self.active = self.opened.first().cloned();
        }
        closed
    }

    fn close_all(&mut self) -> Vec<Surface> {
        self.active = None;
        std::mem::take(&mut self.opened)
    }

    fn side_chat_ids(&self) -> Vec<&str> {
        self.opened
            .iter()
            .filter_map(Surface::side_chat_id)
            .collect()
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
        self.layout() != Layout::Closed && self.active() == Some(&Surface::Diff)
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
        if let Some(session) = session {
            view.files
                .set_checkout(session, &scope.project, view.checkout.as_deref());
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
                let Some(view) = self.current_mut() else {
                    return Update::none();
                };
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
                if session.is_some_and(|session| session.environment().id == scope.environment) {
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
        let active = view.tabs.active.as_ref() == Some(surface);
        if !view.tabs.close(surface) {
            return (Task::none(), None);
        }
        if *surface == Surface::Files
            && std::mem::take(&mut view.return_to_diff)
            && active
            && view.tabs.opened.contains(&Surface::Diff)
        {
            view.tabs.active = Some(Surface::Diff);
        }
        cleanup_closed_surface(view, surface, delete_unused_side_chat, session);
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
        _workspace: &Workspace,
    ) -> (Task<Message>, Option<TerminalAction>) {
        let Some(view) = self
            .scope
            .as_ref()
            .and_then(|scope| self.surfaces.get_mut(scope))
        else {
            return (Task::none(), None);
        };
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
                    && self.active() == Some(&Surface::Files)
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
        let (Some(scope), Some(session)) = (self.scope.clone(), session) else {
            return (Task::none(), None);
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return (Task::none(), None);
        };
        let task = match view.tabs.active.clone() {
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
            Some(Surface::SideChat(thread_id)) => view
                .side_chat
                .open(&thread_id, &scope.project, Some(session), workspace)
                .map(SurfaceMessage::SideChat),
            None => Task::none(),
        };
        (
            task.map(move |message| Message::surface(scope.clone(), message)),
            None,
        )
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
        let Some(session) = backend.session.as_ref() else {
            return Update::none();
        };
        let Some(view) = self.surfaces.get_mut(&scope) else {
            return Update::none();
        };
        match message {
            SurfaceMessage::Files(files::Message::AddToChat(path))
                if self.scope.as_ref() == Some(&scope)
                    && view.tabs.active == Some(Surface::Files) =>
            {
                Update::effect(Effect::AddFileToChat(files::mention_path(&path)))
            }
            SurfaceMessage::Files(message) => {
                let task = view
                    .files
                    .update(message, session, &scope.project)
                    .map(SurfaceMessage::Files);
                Update::task(task.map(move |message| Message::surface(scope.clone(), message)))
            }
            SurfaceMessage::Diff(message) => {
                match view.diff.update(message, session, &scope.project) {
                    diff::Action::None => Update::none(),
                    diff::Action::Task(task) => Update::task(task.map(move |message| {
                        Message::surface(scope.clone(), SurfaceMessage::Diff(message))
                    })),
                    diff::Action::OpenFile(path)
                        if self.scope.as_ref() == Some(&scope)
                            && view.tabs.active == Some(Surface::Diff) =>
                    {
                        view.return_to_diff = true;
                        Update::task(show_file(view, scope, path, session))
                    }
                    diff::Action::OpenFile(_) => Update::none(),
                }
            }
            SurfaceMessage::PullRequest(message) => {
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
        colors: Colors,
    ) -> Option<Element<'a, Message>> {
        let view = self.current()?;
        if view.tabs.opened.is_empty() {
            return None;
        }
        let locale = i18n::current();
        let pt = locale.panels();
        let active_index = view
            .tabs
            .active
            .as_ref()
            .and_then(|active| view.tabs.opened.iter().position(|s| s == active));
        let multiple = view.tabs.opened.len() > 1;
        let tab_items: Vec<Element<'a, Message>> = view
            .tabs
            .opened
            .iter()
            .map(|surface| {
                let selected = view.tabs.active.as_ref() == Some(surface);
                let variant = if selected {
                    ButtonStyle::Plain
                } else {
                    ButtonStyle::Quiet
                };
                let (full_name, display_name, icon_el): (String, String, Element<'a, Message>) =
                    match surface {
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
                let title_button = style::control_with(
                    row![
                        icon_el,
                        style::ui_text(display_name).size(style::scaled(12.0)),
                    ]
                    .spacing(5)
                    .align_y(Center),
                    variant,
                )
                .size(Size::Sm)
                .padding_x(7.0)
                .on_press(Message::Select(surface.clone()));
                let title: Element<'a, Message> = if matches!(surface, Surface::SideChat(_)) {
                    ice_ui::tooltip::tooltip(title_button, full_name.clone()).into()
                } else {
                    title_button.into()
                };
                let close = style::icon_control(
                    lucide::X,
                    ButtonStyle::Quiet,
                    Some(Message::Close(surface.clone())),
                );
                let tab_row = row![
                    title,
                    container(ice_ui::tooltip::tooltip(
                        close,
                        locale.close_surface(&full_name)
                    ))
                    .id(format!("close-{}", surface.close_id())),
                ]
                .align_y(Center);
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
        Surface::Files => view.files.release_cache(),
        Surface::Diff => view.diff.release_cache(),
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

fn show_file(view: &mut Surfaces, scope: Scope, path: PathBuf, session: &Session) -> Task<Message> {
    view.files
        .set_checkout(session, &scope.project, view.checkout.as_deref());
    view.tabs.activate(Surface::Files);
    view.files
        .open_file(session, &scope.project, path)
        .map(move |message| Message::surface(scope.clone(), SurfaceMessage::Files(message)))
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
            option = option.on_select(kind.open_message());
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
        let (label, icon) = kind.presentation();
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
        .on_press_maybe(kind.map(SurfaceKind::open_message))
        .into()
}
