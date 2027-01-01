use ice_desktop_client::preferences::ProjectOrder;
use std::{
    cell::{Cell, OnceCell},
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use ice::{
    environment::EnvironmentIdentity,
    orchestration::{Project, Thread, ThreadMutation, Workspace},
};
use ice_ui::Element;
use ice_ui::{input::input, tooltip::tooltip};
use iced::{
    Alignment, Center, Fill, Padding, Subscription, Task, Vector, border,
    widget::{Column, Space, Stack, button as iced_button, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    icon::lucide,
    primitive::{Pressable, Side},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    brand, i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    style::{self, ButtonStyle, Colors, Radius},
    titlebar, updates,
};
use ice_desktop_client::DraftRow;
use ice_desktop_client::requests::{pending_approval, pending_input};
use ice_desktop_platform::notifications::{Observation, RequestKind};

mod dialog;
mod export;
mod list;
mod menu;
mod migrations;
pub use ice_ui::snooze;
mod thread_row;

pub use export::{Export, markdown_path, thread_exports};
pub use list::{draft_heading, recent_project};

pub const SEARCH: &str = "sidebar-search";

const COLLAPSED_WIDTH: f32 = 46.0;
const LIST_INSET: f32 = 8.0;
// Matches T3 Code's `SIDEBAR_WIDTH` (`16rem` = 204.8px logical / 256px at 125% DPI).
const MIN_EXPANDED_WIDTH: f32 = style::rem(16.0);
const MAX_EXPANDED_WIDTH: f32 = style::rem(16.5);
pub const MOTION_EPSILON: f32 = 0.001;

pub const SECTION_ACTIVE: usize = 0;
pub const SECTION_WORKING: usize = 1;
pub const SECTION_SETTLED: usize = 2;
pub const SECTION_SNOOZED: usize = 3;
pub const SECTION_ARCHIVED: usize = 4;

#[derive(Clone, Debug)]
pub enum Navigation {
    Environment(ice_desktop_environments::Event),
    Scoped(uuid::Uuid, Box<Message>),
    ImportSession(uuid::Uuid, String),
    MigrateSession(uuid::Uuid, String, uuid::Uuid),
    LoadMigration(uuid::Uuid, String),
    OpenMigration(uuid::Uuid, String),
}

#[derive(Clone, Debug)]
pub enum Message {
    ListWindow(usize, iced_virtual_list::Window),
    Navigate(Navigation),
    Search(String),
    FocusSearch,
    CloseSearch,
    Match(String, String),
    Toggle,
    ToggleProjects,
    ToggleActive,
    ToggleWorking,
    ToggleSettled,
    ToggleSnoozed,
    ToggleArchived,
    Back,
    Forward,
    OpenFolder,
    NewThread,
    Project(String),
    Thread(String),
    Settings,
    Usage,
    Update(updates::Command),
    ClearProjectFilter,
    Menu(menu::Message),
    Dialog(dialog::Message),
    Tick,
}

pub enum Action {
    Navigate(Navigation),
    Task(Task<Message>),
    History {
        forward: bool,
    },
    OpenFolder,
    NewThread,
    Project(String),
    Thread(String),
    Settings,
    ProjectSettings(String),
    Usage,
    Update(updates::Command),
    ThreadMutation {
        thread_id: String,
        mutation: ThreadMutation,
    },
    NewThreadForProject(String),
    DiscardDraft {
        project_id: String,
        draft_id: String,
    },
    RegenerateTitle(String),
    Export(uuid::Uuid, String, Export),
    InspectBranch {
        project_id: String,
        thread_id: String,
    },
}

pub struct View<'a> {
    pub environments: Option<ice_desktop_environments::Overview<'a>>,
    pub peers: Vec<(&'a Sidebar, View<'a>)>,
    pub pressed_thread: &'a Cell<Option<String>>,
    pub updates: &'a updates::Status,
    pub window_scale_factor: f32,
    pub jump_enabled: bool,
    pub keybindings: &'a ice_desktop_client::keybindings::Keybindings,
    pub workspace: &'a Workspace,
    pub providers: Option<&'a ice::provider::ProviderCatalogs>,
    pub export_access: ice::provider::SessionExports,
    pub can_handoff_native: bool,
    pub can_import_session: bool,
    pub can_migrate_session: bool,
    pub remote: bool,
    pub project_icons: &'a BTreeMap<String, iced::widget::image::Handle>,
    pub project: Option<&'a str>,
    pub thread: Option<&'a str>,
    pub drafts: Vec<DraftRow<'a>>,
    pub group_threads: bool,
    pub project_order: ProjectOrder,
    pub working_section: bool,
    pub confirm_unpin: bool,
    pub confirm_archive: bool,
    pub confirm_delete: bool,
    pub environment: Option<&'a EnvironmentIdentity>,
    pub auto_settle: bool,
    pub branches: &'a BTreeMap<std::path::PathBuf, String>,
    pub regenerating: &'a BTreeSet<String>,
}

impl View<'_> {
    pub fn new_thread(&self) -> Option<Message> {
        if self.environments.is_some() {
            Some(Message::Navigate(Navigation::Environment(
                ice_desktop_environments::Event::Open(ice_desktop_environments::Mode::New),
            )))
        } else {
            self.project.map(|_| Message::NewThread)
        }
    }

    pub fn project_icon<M: 'static>(&self, project: &Project) -> Element<'static, M> {
        style::project_icon_for(project, self.project_icons.get(&project.id)).into()
    }
}

pub struct Sidebar {
    windows: [iced_virtual_list::Window; 6],
    pub environment_width: Option<f32>,
    pub search: String,
    pub local_hits: BTreeMap<String, super::search::Hit>,
    pub remote_hits: BTreeMap<String, super::search::Hit>,
    requests: BTreeMap<String, RequestKind>,
    remote_children: BTreeSet<String>,
    remote_running: BTreeMap<String, OffsetDateTime>,
    running: usize,
    search_open: bool,
    jump_hint_at: Option<OffsetDateTime>,
    collapsed: bool,
    projects: bool,
    active: bool,
    working: bool,
    settled: bool,
    snoozed: bool,
    archived: bool,
    filter: Option<String>,
    menu: Option<(String, menu::Origin)>,
    migration_links: OnceCell<migrations::Links>,
    dialog: Option<dialog::Dialog>,
    last_expanded_width: Cell<f32>,
    collapse_spring: Spring,
    search_spring: Spring,
    projects_spring: Spring,
    menu_presence: motion::Presence,
    section_springs: [Spring; 5],
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            windows: Default::default(),
            environment_width: None,
            search: String::new(),
            local_hits: BTreeMap::new(),
            remote_hits: BTreeMap::new(),
            requests: BTreeMap::new(),
            remote_children: BTreeSet::new(),
            remote_running: BTreeMap::new(),
            running: 0,
            search_open: false,
            jump_hint_at: None,
            collapsed: false,
            projects: false,
            active: true,
            working: true,
            settled: false,
            snoozed: false,
            archived: false,
            filter: None,
            menu: None,
            migration_links: OnceCell::new(),
            dialog: None,
            last_expanded_width: Cell::new(style::rem(16.25)),
            collapse_spring: Spring::settled(1.0, SpringParams::SMOOTH),
            search_spring: Spring::settled(0.0, SpringParams::SNAPPY),
            projects_spring: Spring::settled(0.0, SpringParams::SNAPPY),
            menu_presence: motion::Presence::closed(SpringParams::MICRO),
            section_springs: [
                Spring::settled(1.0, SpringParams::SNAPPY),
                Spring::settled(1.0, SpringParams::SNAPPY),
                Spring::settled(0.0, SpringParams::SNAPPY),
                Spring::settled(0.0, SpringParams::SNAPPY),
                Spring::settled(0.0, SpringParams::SNAPPY),
            ],
        }
    }
}

pub fn listed_ancestor<'a>(workspace: &'a Workspace, thread_id: &'a str) -> &'a str {
    let mut current = thread_id;
    for _ in 0..16 {
        let Some(thread) = workspace.threads.get(current) else {
            break;
        };
        if !thread.is_subagent() && !thread.is_side_chat() {
            return current;
        }
        let Some(parent) = thread
            .side_chat
            .as_ref()
            .map(|side| side.parent_id.as_str())
            .or(thread.metadata.parent_thread.as_deref())
        else {
            break;
        };
        current = parent;
    }
    thread_id
}

impl Sidebar {
    pub fn running(&self) -> usize {
        self.running
    }

    pub fn is_nested(&self, thread: &Thread) -> bool {
        thread.is_subagent() || thread.is_side_chat() || self.remote_children.contains(&thread.id)
    }

    pub fn sync_remote(&mut self, threads: &BTreeMap<String, Observation>) {
        self.remote_children.clear();
        self.remote_running.clear();
        self.sync_requests(
            threads
                .iter()
                .filter_map(|(id, row)| row.pending_request(id)),
        );
        for (id, row) in threads {
            if row.nested() {
                self.remote_children.insert(id.clone());
            } else if let Some(started) = row.active_since() {
                self.remote_running.insert(id.clone(), started);
            }
        }
        self.running = self.remote_running.len();
    }

    pub fn sync_local_requests(&mut self, workspace: &Workspace) {
        self.running = workspace
            .threads
            .summaries()
            .filter(|thread| {
                !thread.is_subagent()
                    && !thread.is_side_chat()
                    && thread.metadata.archived_at.is_none()
                    && thread.runs.last().is_some_and(|run| run.status.is_active())
            })
            .count();
        self.sync_requests(workspace.threads.summaries().filter_map(|thread| {
            if thread.metadata.archived_at.is_some() {
                return None;
            }
            let approval = pending_approval(thread).is_some();
            if !approval && pending_input(thread).is_none() {
                return None;
            }
            let listed = listed_ancestor(workspace, &thread.id);
            let kind = if approval {
                RequestKind::approval(&thread.id, listed, thread.is_side_chat())
            } else {
                RequestKind::Input
            };
            Some((listed, kind))
        }));
    }

    pub fn sync_requests<'a>(&mut self, requests: impl Iterator<Item = (&'a str, RequestKind)>) {
        self.requests.clear();
        for (thread, kind) in requests {
            // Show the parent's own approval first. Never let a child mask it.
            let current = self
                .requests
                .entry(thread.to_owned())
                .or_insert(RequestKind::Input);
            if *current == RequestKind::Input || kind == RequestKind::Approval {
                *current = kind;
            }
        }
    }

    pub fn waiting_subagent(&self, thread: &str) -> Option<&str> {
        match self.requests.get(thread) {
            Some(RequestKind::SubagentApproval(id)) => Some(id),
            _ => None,
        }
    }

    pub fn is_animating(&self) -> bool {
        self.collapse_spring.is_active()
            || self.search_spring.is_active()
            || self.projects_spring.is_active()
            || self.menu_presence.is_animating()
            || self.section_springs.iter().any(Spring::is_active)
    }

    pub fn advance_motion(&mut self, dt: f32) {
        self.collapse_spring.step(dt);
        self.search_spring.step(dt);
        self.projects_spring.step(dt);
        self.menu_presence.step(dt);
        for spring in &mut self.section_springs {
            spring.step(dt);
        }
    }

    fn expand_progress(&self) -> f32 {
        let target = if self.collapsed { 0.0 } else { 1.0 };
        self.collapse_spring.effective(target).clamp(0.0, 1.0)
    }

    fn search_active(&self) -> bool {
        !self.collapsed && (self.search_open || !self.search.is_empty())
    }

    fn search_progress(&self) -> f32 {
        let target = if self.search_active() { 1.0 } else { 0.0 };
        self.search_spring.effective(target).clamp(0.0, 1.0)
    }

    pub fn section_progress(&self, index: usize, expanded: bool) -> f32 {
        let target = if expanded { 1.0 } else { 0.0 };
        self.section_springs
            .get(index)
            .map_or(target, |spring| spring.effective(target))
            .clamp(0.0, 1.0)
    }

    fn sync_search_section_springs(&mut self) {
        let searching = !self.search.trim().is_empty();
        self.section_springs[SECTION_SETTLED].animate_to(if self.settled || searching {
            1.0
        } else {
            0.0
        });
        self.section_springs[SECTION_SNOOZED].animate_to(if self.snoozed || searching {
            1.0
        } else {
            0.0
        });
        self.section_springs[SECTION_ARCHIVED].animate_to(if self.archived || searching {
            1.0
        } else {
            0.0
        });
    }

    pub fn pending_requests(&self) -> usize {
        self.requests.len()
    }

    pub fn width_limits(window_width: f32) -> (f32, f32) {
        let scale = style::ui_scale();
        let max = (570.0 * scale).min((window_width - 420.0 * scale).max(230.0));
        ((244.0 * scale).min(max), max)
    }

    fn expanded_width(&self, window_width: f32) -> f32 {
        if let Some(width) = self.environment_width {
            let (min, max) = Self::width_limits(window_width);
            return width.clamp(min, max);
        }
        let scale = style::ui_scale().clamp(1.0, 1.35);
        (window_width * 0.145).clamp(MIN_EXPANDED_WIDTH * scale, MAX_EXPANDED_WIDTH * scale)
    }

    pub fn width(&self, window_width: f32) -> f32 {
        let expanded = self.expanded_width(window_width);
        self.last_expanded_width.set(expanded);
        motion::lerp(COLLAPSED_WIDTH, expanded, self.expand_progress())
    }

    pub fn thread_list_span(&self, window_width: f32) -> std::ops::Range<f32> {
        // The sidebar reserves one logical pixel for its right divider.
        LIST_INSET..self.expanded_width(window_width) - 1.0 - LIST_INSET
    }

    pub fn hold_jump_modifier(&mut self, held: bool) {
        if held {
            self.jump_hint_at.get_or_insert_with(|| {
                OffsetDateTime::now_utc() + time::Duration::milliseconds(200)
            });
        } else {
            self.jump_hint_at = None;
        }
    }

    pub fn can_jump(&self) -> bool {
        !self.collapsed && self.dialog.is_none() && self.menu.is_none()
    }

    fn dismiss_popups(&mut self) -> bool {
        let dialog_open = self.dialog.take().is_some();
        let menu_open = self.menu.take().is_some();
        if menu_open {
            self.migration_links.take();
            self.menu_presence.snap(false);
        }
        menu_open || dialog_open
    }

    pub fn reset_scope(&mut self) {
        self.filter = None;
        self.dismiss_popups();
        self.dismiss();
    }

    pub fn dismiss(&mut self) -> bool {
        if self.dismiss_popups() {
            return true;
        }
        if self.search_open || !self.search.is_empty() {
            self.search_open = false;
            self.search.clear();
            self.remote_hits.clear();
            self.search_spring
                .animate_to_with(0.0, SpringParams::SNAPPY.exit());
            self.sync_search_section_springs();
            return true;
        }
        false
    }

    pub fn subscription(&self, workspace: &Workspace) -> Subscription<Message> {
        let now = OffsetDateTime::now_utc();
        let hint = self.jump_hint_at.filter(|deadline| *deadline > now);
        if workspace.threads.is_empty() {
            return hint.map_or_else(Subscription::none, |at| Subscription::run_with(at, wake_at));
        }
        let running = workspace.threads.summaries().any(|thread| {
            thread.runs.last().is_some_and(|run| run.status.is_active())
                || thread.subagents.iter().any(|agent| {
                    matches!(
                        agent.status,
                        ice::orchestration::SubagentStatus::Running
                            | ice::orchestration::SubagentStatus::Pending
                    )
                })
        });
        let cadence = Duration::from_secs(if running { 1 } else { 30 });
        let wake = workspace
            .threads
            .summaries()
            .filter_map(|thread| thread.metadata.snoozed_until.as_deref())
            .filter_map(|until| OffsetDateTime::parse(until, &Rfc3339).ok())
            .filter(|until| *until > now)
            .chain(hint)
            .min();
        let tick = iced::time::every(cadence).map(|_| Message::Tick);
        if let Some(wake) = wake {
            Subscription::batch([tick, Subscription::run_with(wake, wake_at)])
        } else {
            tick
        }
    }

    pub fn update(&mut self, message: Message) -> Action {
        match message {
            Message::ListWindow(section, window) => {
                if let Some(current) = self.windows.get_mut(section) {
                    *current = window;
                }
            }
            Message::Navigate(action) => return Action::Navigate(action),
            Message::Search(value) => {
                self.search = value;
                if !self.search.is_empty() && !self.search_open {
                    self.search_open = true;
                    self.search_spring
                        .animate_to_with(1.0, SpringParams::SNAPPY);
                }
                self.sync_search_section_springs();
            }
            Message::FocusSearch => {
                self.dismiss_popups();
                self.collapsed = false;
                self.collapse_spring
                    .animate_to_with(1.0, SpringParams::SMOOTH);
                self.search_open = true;
                self.search_spring
                    .animate_to_with(1.0, SpringParams::SNAPPY);
                return Action::Task(iced::widget::operation::focus(SEARCH));
            }
            Message::CloseSearch => {
                self.search_open = false;
                self.search.clear();
                self.local_hits.clear();
                self.remote_hits.clear();
                self.search_spring
                    .animate_to_with(0.0, SpringParams::SNAPPY.exit());
                self.sync_search_section_springs();
            }
            Message::Match(id, _) | Message::Thread(id) => return Action::Thread(id),
            Message::Toggle => {
                self.dismiss_popups();
                self.collapsed = !self.collapsed;
                if self.collapsed {
                    self.search_spring
                        .animate_to_with(0.0, SpringParams::SNAPPY.exit());
                    self.collapse_spring
                        .animate_to_with(0.0, SpringParams::SMOOTH.exit());
                } else {
                    if self.search_active() {
                        self.search_spring
                            .animate_to_with(1.0, SpringParams::SNAPPY);
                    }
                    self.collapse_spring
                        .animate_to_with(1.0, SpringParams::SMOOTH);
                }
            }
            Message::ToggleProjects => {
                self.projects = !self.projects;
                self.projects_spring
                    .animate_to(if self.projects { 1.0 } else { 0.0 });
            }
            Message::ToggleActive => {
                self.active = !self.active;
                self.section_springs[SECTION_ACTIVE].animate_to(if self.active {
                    1.0
                } else {
                    0.0
                });
            }
            Message::ToggleWorking => {
                self.working = !self.working;
                self.section_springs[SECTION_WORKING].animate_to(if self.working {
                    1.0
                } else {
                    0.0
                });
            }
            Message::ToggleSettled => {
                self.settled = !self.settled;
                self.sync_search_section_springs();
            }
            Message::ToggleSnoozed => {
                self.snoozed = !self.snoozed;
                self.sync_search_section_springs();
            }
            Message::ToggleArchived => {
                self.archived = !self.archived;
                self.sync_search_section_springs();
            }
            Message::Back => return Action::History { forward: false },
            Message::Forward => return Action::History { forward: true },
            Message::OpenFolder => return Action::OpenFolder,
            Message::NewThread => return Action::NewThread,
            Message::Project(id) => return Action::Project(id),
            Message::Settings => {
                self.dismiss_popups();
                return Action::Settings;
            }
            Message::Usage => {
                self.dismiss_popups();
                return Action::Usage;
            }
            Message::Update(command) => return Action::Update(command),
            Message::ClearProjectFilter => self.filter = None,
            Message::Menu(message) => return self.update_menu(message),
            Message::Dialog(dialog::Message::Close) => self.dialog = None,
            Message::Dialog(dialog::Message::Edit(value)) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.edit(value);
                }
            }
            Message::Dialog(dialog::Message::Submit) => {
                let mutation = self
                    .dialog
                    .as_ref()
                    .and_then(|dialog| dialog.mutation(OffsetDateTime::now_utc()));
                if let Some((thread_id, mutation)) = mutation {
                    let thread_id = thread_id.to_owned();
                    self.dialog = None;
                    return Action::ThreadMutation {
                        thread_id,
                        mutation,
                    };
                }
            }
            Message::Tick => {}
        }
        Action::Task(Task::none())
    }

    fn menu_is_open(&self, thread_id: &str, origin: menu::Origin) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|(id, opened_from)| id == thread_id && *opened_from == origin)
    }

    pub fn title_menu<'a>(
        &self,
        thread: &Thread,
        project: &Project,
        view: &View<'_>,
        max_chars: usize,
        cs: Colors,
    ) -> Element<'a, Message> {
        let origin = menu::Origin::Title;
        let regenerating = view.regenerating.contains(&thread.id);
        let actions = self
            .menu_is_open(&thread.id, origin)
            .then(|| menu::actions(thread, project, view, self, OffsetDateTime::now_utc()));
        let wt = i18n::workbench();
        let anchor = style::control_with(
            row![
                container(
                    style::ui_text(if regenerating {
                        wt.regenerating.to_owned()
                    } else {
                        short(&thread.title, max_chars)
                    })
                    .size(style::text_sm())
                    .font(style::ui_font_medium())
                    .wrapping(text::Wrapping::None)
                )
                .max_width(if max_chars <= 10 {
                    92.0
                } else if max_chars <= 24 {
                    184.0
                } else {
                    440.0
                })
                .clip(true),
                if regenerating {
                    lucide::REFRESH_CW
                } else {
                    lucide::CHEVRON_DOWN
                }
                .sized(12)
                .color(cs.muted)
            ]
            .align_y(Center)
            .spacing(3),
            if actions.is_some() {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Plain
            },
        )
        .size(Size::Xs)
        .padding_x(4.0)
        .on_press(menu::open(&thread.id, &thread.project_id, origin));
        menu::dropdown(
            anchor.into(),
            &thread.id,
            actions,
            origin,
            self.menu_presence.progress(),
        )
    }

    fn update_menu(&mut self, message: menu::Message) -> Action {
        if !matches!(
            &message,
            menu::Message::Open { .. } | menu::Message::Close { .. }
        ) {
            self.dismiss_popups();
        }
        match message {
            menu::Message::Open {
                thread_id,
                project_id,
                origin,
            } => {
                self.menu = Some((thread_id.clone(), origin));
                self.migration_links.take();
                self.menu_presence.restart_open();
                if origin != menu::Origin::Snooze {
                    return Action::InspectBranch {
                        project_id,
                        thread_id,
                    };
                }
            }
            menu::Message::Close { thread_id, origin } => {
                if self
                    .menu
                    .as_ref()
                    .is_some_and(|opened| opened == &(thread_id, origin))
                {
                    self.menu = None;
                    self.migration_links.take();
                    self.menu_presence.snap(false);
                }
            }
            menu::Message::NewThread(id) => return Action::NewThreadForProject(id),
            menu::Message::ProjectSettings(id) => return Action::ProjectSettings(id),
            menu::Message::DiscardDraft {
                project_id,
                draft_id,
            } => {
                return Action::DiscardDraft {
                    project_id,
                    draft_id,
                };
            }
            menu::Message::Mutate {
                thread_id,
                mutation,
            } => {
                if let ThreadMutation::Snooze(until) = &mutation
                    && *until <= OffsetDateTime::now_utc()
                {
                    return Action::Task(Task::none());
                }
                return Action::ThreadMutation {
                    thread_id,
                    mutation,
                };
            }
            menu::Message::Regenerate(id) => return Action::RegenerateTitle(id),
            menu::Message::Export(environment, id, kind) => {
                return Action::Export(environment, id, kind);
            }
            menu::Message::Navigate(action) => return Action::Navigate(action),
            menu::Message::Filter(filter) => self.filter = filter,
            menu::Message::Copy(value) => return Action::Task(iced::clipboard::write(value)),
            menu::Message::Dialog(open) => self.dialog = Some(dialog::Dialog::new(open)),
        }
        Action::Task(Task::none())
    }

    pub fn header<'a>(
        &'a self,
        new_thread: Option<Message>,
        can_go_back: bool,
        can_go_forward: bool,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let ct = i18n::common();
        let expand_progress = self.expand_progress();
        let toggle =
            titlebar::brand_button(lucide::PANEL_LEFT, wt.toggle_sidebar, Some(Message::Toggle));
        if self.collapsed && expand_progress <= MOTION_EPSILON {
            return container(toggle).center(Fill).into();
        }
        let search_open = self.search_active();
        let search_progress = self.search_progress();
        let brand_visible = !search_open || search_progress < 1.0 - MOTION_EPSILON;
        let search_visible = search_open || search_progress > MOTION_EPSILON;
        let expand_fade = ((expand_progress - 0.30) / 0.45).clamp(0.0, 1.0);

        let brand_layer: Element<'a, Message> = if brand_visible {
            let dark = style::is_dark(cs.sidebar);
            let search_fade = (1.0 - search_progress * 1.5).clamp(0.0, 1.0);
            let brand_alpha = search_fade * expand_fade;
            let toggle_slot = container(toggle)
                .width(COLLAPSED_WIDTH - 1.0)
                .height(Fill)
                .align_x(Center)
                .align_y(Center);
            let compact_brand = (can_go_back || can_go_forward) && width < style::scaled(248.0);
            let brand = row![
                brand::titlebar_icon(dark).opacity(brand_alpha),
                (!compact_brand).then(|| text("ICE")
                    .size(style::text_sm())
                    .font(shadcn_iced::font::semibold())
                    .color(cs.text.scale_alpha(brand_alpha))
                    .wrapping(text::Wrapping::None)),
                (!compact_brand).then(|| text("Code")
                    .size(style::text_sm())
                    .font(style::ui_font_medium())
                    .color(cs.muted.scale_alpha(brand_alpha))
                    .wrapping(text::Wrapping::None)),
            ]
            .spacing(style::rem(0.25))
            .align_y(Center);
            let mut right_controls = iced::widget::Row::new().spacing(2).align_y(Center);
            if can_go_back || can_go_forward {
                right_controls = right_controls
                    .push(titlebar::brand_button(
                        lucide::ARROW_LEFT,
                        wt.back,
                        can_go_back.then_some(Message::Back),
                    ))
                    .push(titlebar::brand_button(
                        lucide::ARROW_RIGHT,
                        wt.forward,
                        can_go_forward.then_some(Message::Forward),
                    ));
            }
            right_controls = right_controls
                .push(titlebar::brand_button(
                    lucide::SEARCH,
                    wt.search_placeholder,
                    Some(Message::FocusSearch),
                ))
                .push(titlebar::brand_button(
                    lucide::SQUARE_PEN,
                    wt.new_thread_shortcut,
                    new_thread.clone(),
                ));
            let rest = row![brand, Space::new().width(Fill), right_controls]
                .spacing(2)
                .align_y(Center)
                .width(Fill)
                .height(Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 6.0,
                    bottom: 0.0,
                    left: 0.0,
                });
            let rest: Element<'a, Message> = if expand_fade < 1.0 - MOTION_EPSILON {
                motion::reveal(Vector::ZERO, 1.0, expand_fade, rest)
                    .interactive(!self.collapsed)
                    .into()
            } else {
                rest.into()
            };
            let brand_bar = row![toggle_slot, rest]
                .align_y(Center)
                .width(Fill)
                .height(Fill);
            let offset = if search_progress <= MOTION_EPSILON {
                Vector::ZERO
            } else {
                Vector::new(-4.0 * search_progress, 0.0)
            };
            motion::reveal(offset, 1.0, search_fade, brand_bar)
                .interactive(!search_open)
                .into()
        } else {
            Space::new().width(Fill).height(Fill).into()
        };

        let mut header = Stack::new().width(Fill).height(Fill).push(brand_layer);
        if search_visible {
            let search_cs = cs.with_alpha(search_progress);
            let stroke = if search_open {
                search_cs.focus.scale_alpha(0.65)
            } else {
                search_cs.sidebar_border
            };
            let field = style::bordered_surface(
                input(wt.search_placeholder, &self.search)
                    .id(SEARCH)
                    .icon(lucide::SEARCH)
                    .on_input(Message::Search)
                    .chromeless(true)
                    .padding([4, 4])
                    .text_size(style::text_sm()),
                search_cs.sidebar_control_surface,
                stroke,
                Radius::SM,
            )
            .padding([0, 6])
            .height(30)
            .width(Fill)
            .align_y(Center);
            let close =
                titlebar::brand_button(lucide::X, ct.clear_search, Some(Message::CloseSearch));
            let compose =
                titlebar::brand_button(lucide::SQUARE_PEN, wt.new_thread_shortcut, new_thread);
            let search_bar = row![field, close, compose]
                .spacing(4)
                .align_y(Center)
                .height(Fill)
                .padding([0, 10]);
            let offset = if search_progress >= 1.0 - MOTION_EPSILON {
                Vector::ZERO
            } else {
                Vector::new(6.0 * (1.0 - search_progress), 0.0)
            };
            header = header.push(
                motion::reveal(offset, 1.0, search_progress, search_bar).interactive(search_open),
            );
        }
        if expand_progress >= 1.0 - MOTION_EPSILON {
            header.into()
        } else {
            let layout_width = self.last_expanded_width.get().max(width);
            motion::clipped_width(width, layout_width, header).into()
        }
    }

    pub fn view<'a>(&'a self, view: &View<'a>, width: f32, cs: Colors) -> Element<'a, Message> {
        let expand_progress = self.expand_progress();
        let now = OffsetDateTime::now_utc();
        let body: Element<'a, Message> = if self.collapsed && expand_progress <= MOTION_EPSILON {
            self.collapsed_rail(view)
        } else if !self.collapsed && expand_progress >= 1.0 - MOTION_EPSILON {
            self.expanded_body(view, now, cs)
        } else {
            let rail_opacity = (1.0 - expand_progress / 0.25).clamp(0.0, 1.0);
            let expanded_opacity = ((expand_progress - 0.18) / 0.32).clamp(0.0, 1.0);
            let layout_width = self.last_expanded_width.get().max(width);
            let mut layers = Stack::new().width(width).height(Fill);
            if expanded_opacity > MOTION_EPSILON {
                let expanded = motion::clipped_width(
                    width,
                    layout_width,
                    motion::reveal(
                        Vector::ZERO,
                        1.0,
                        expanded_opacity,
                        self.expanded_body(view, now, cs.with_alpha(expanded_opacity)),
                    )
                    .interactive(!self.collapsed),
                )
                .interactive(!self.collapsed);
                layers = layers.push(expanded);
            }
            if rail_opacity > MOTION_EPSILON {
                layers = layers.push(
                    motion::reveal(Vector::ZERO, 1.0, rail_opacity, self.collapsed_rail(view))
                        .interactive(self.collapsed),
                );
            }
            layers.into()
        };

        let base = style::surface(
            row![
                container(body).width(Fill).height(Fill),
                style::hairline_v(cs.sidebar_divider),
            ]
            .width(Fill)
            .height(Fill),
            cs.sidebar,
            0.0,
        )
        .width(width)
        .height(Fill)
        .into();
        dialog::view(base, self.dialog.as_ref(), now, cs)
    }

    fn collapsed_rail<'a>(&'a self, view: &View<'a>) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let quiet = ButtonStyle::Quiet;
        let open = rail_icon_button(
            lucide::FOLDER_PLUS,
            wt.add_project,
            Some(Message::OpenFolder),
        );
        let compose = rail_icon_button(
            lucide::SQUARE_PEN,
            wt.new_thread_shortcut,
            view.new_thread(),
        );
        let settings =
            rail_icon_button(lucide::SETTINGS, wt.settings_title, Some(Message::Settings));
        let usage = rail_icon_button(
            lucide::CHART_NO_AXES_COLUMN,
            wt.usage_title,
            Some(Message::Usage),
        );
        let update: Option<Element<'a, Message>> = view.updates.enabled().then(|| {
            let action = view.updates.action().map(Message::Update);
            let icon = match view.updates.action() {
                Some(updates::Command::Download) => lucide::DOWNLOAD,
                Some(updates::Command::Restart) => lucide::ROTATE_CW,
                _ => lucide::REFRESH_CW,
            };
            tooltip(
                style::icon_control(icon, quiet, action),
                view.updates.description(),
            )
            .side(Side::Right)
            .into()
        });
        column![
            open,
            compose,
            Space::new().height(Fill),
            settings,
            usage,
            update,
        ]
        .align_x(Center)
        .padding([7, 0])
        .spacing(4)
        .width(COLLAPSED_WIDTH)
        .height(Fill)
        .into()
    }

    fn expanded_body<'a>(
        &'a self,
        view: &View<'a>,
        now: OffsetDateTime,
        body_cs: Colors,
    ) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let settings = footer_icon_button(
            lucide::SETTINGS,
            wt.settings_title,
            Some(Message::Settings),
            body_cs,
        );
        let usage = footer_icon_button(
            lucide::CHART_NO_AXES_COLUMN,
            wt.usage_title,
            Some(Message::Usage),
            body_cs,
        );
        let ready = view.updates.phase == updates::Phase::Ready;
        let prompt: Option<Element<'a, Message>> = ready.then(|| {
            let t = i18n::updates();
            let actions = row![
                style::control(t.update_later, ButtonStyle::Quiet)
                    .size(Size::Xs)
                    .on_press(Message::Update(updates::Command::Later)),
                style::control(t.restart_now, ButtonStyle::Primary)
                    .size(Size::Xs)
                    .on_press(Message::Update(updates::Command::RestartNow)),
            ]
            .spacing(6);
            column![
                tooltip(
                    style::ui_text(t.update_ready)
                        .size(style::text_xs())
                        .font(style::ui_font_medium()),
                    view.updates.description(),
                )
                .side(Side::Top),
                actions,
            ]
            .width(Fill)
            .align_x(Center)
            .padding([6, 12])
            .spacing(4)
            .into()
        });
        let update: Option<Element<'a, Message>> = (view.updates.enabled() && !ready).then(|| {
            let trigger: Element<_> = match view.updates.action() {
                None if let Some(label) = view.updates.sidebar_label() => {
                    style::control(label, ButtonStyle::Quiet)
                        .size(Size::Sm)
                        .disabled(true)
                        .into()
                }
                Some(command @ updates::Command::Download) => {
                    footer_update_badge_button(lucide::DOWNLOAD, Message::Update(command), body_cs)
                }
                Some(command @ updates::Command::Restart) => {
                    footer_update_badge_button(lucide::ROTATE_CW, Message::Update(command), body_cs)
                }
                other => {
                    footer_icon_button_raw(lucide::REFRESH_CW, other.map(Message::Update), body_cs)
                }
            };
            tooltip(trigger, view.updates.description())
                .side(Side::Top)
                .into()
        });

        let projects = self.project_accordion(view, now, body_cs);
        let actions = container(projects).padding([4.0, LIST_INSET]).width(Fill);
        let strip = view.environments.as_ref().map(|overview| {
            overview
                .strip(self.last_expanded_width.get(), body_cs)
                .map(|event| Message::Navigate(Navigation::Environment(event)))
        });
        let footer = row![settings, usage, Space::new().width(Fill), update]
            .align_y(Center)
            .spacing(6)
            .padding([0, 12])
            .height(44);
        column![
            strip,
            actions,
            scrolling::vertical(
                self.list(view, now, body_cs).padding([0.0, LIST_INSET]),
                |scroll| scroll.id("thread-list").width(Fill).height(Fill)
            ),
            prompt,
            style::hairline_h(body_cs.sidebar_divider, 10.0),
            footer,
        ]
        .spacing(2)
        .into()
    }

    fn project_accordion<'a>(
        &self,
        view: &View<'a>,
        now: OffsetDateTime,
        cs: Colors,
    ) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let projects = list::ordered_projects(view.workspace, view.project_order, now, None);
        let chevron = if self.projects {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_RIGHT
        };
        let trigger = style::control_with(
            row![
                style::ui_text(wt.projects_title)
                    .size(style::text_xs())
                    .font(style::ui_font_medium())
                    .color(cs.sidebar_muted),
                style::ui_text(projects.len().to_string())
                    .size(style::text_2xs())
                    .color(cs.sidebar_muted.scale_alpha(0.75)),
                chevron
                    .sized(style::scaled(style::rem(0.75)))
                    .color(cs.sidebar_muted.scale_alpha(0.75)),
                Space::new().width(Fill),
            ]
            .spacing(6)
            .align_y(Center)
            .width(Fill),
            ButtonStyle::Quiet,
        )
        .size(Size::Sm)
        .width(Fill)
        .padding_x(7.0)
        .on_press(Message::ToggleProjects);

        let add_project = section_action_button(
            lucide::FOLDER_PLUS,
            wt.add_project,
            Some(Message::OpenFolder),
            cs,
        );
        let header_row = row![trigger, add_project]
            .align_y(Center)
            .spacing(2)
            .width(Fill);

        let progress = self
            .projects_spring
            .effective(if self.projects { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0);
        if !self.projects && progress <= MOTION_EPSILON {
            return header_row.into();
        }

        let content: Element<'a, Message> = if projects.is_empty() {
            container(
                style::ui_text(wt.empty_add_project)
                    .size(style::text_xs())
                    .color(cs.muted),
            )
            .padding(Padding::ZERO.left(8).top(4).bottom(4))
            .into()
        } else {
            let count = projects.len();
            let mut items = Column::new().width(Fill).spacing(2);
            for project in projects {
                items = items.push(list::project_row(project, view));
            }
            let padded = items.padding(Padding::ZERO.top(2).bottom(2));
            let body: Element<'a, Message> = if count > 6 {
                container(scrolling::vertical(padded, |scroll| scroll.width(Fill)))
                    .max_height(180.0)
                    .into()
            } else {
                padded.into()
            };
            container(body)
                .padding(Padding::ZERO.top(2))
                .width(Fill)
                .into()
        };

        column![
            header_row,
            motion::collapse(progress, self.projects, content).fade(true)
        ]
        .width(Fill)
        .into()
    }
}

fn footer_icon_button<'a>(
    icon: shadcn_iced::Icon,
    label: &'a str,
    on_press: Option<Message>,
    cs: Colors,
) -> Element<'a, Message> {
    tooltip(footer_icon_button_raw(icon, on_press, cs), label)
        .side(Side::Top)
        .into()
}

fn footer_icon_button_raw<'a>(
    icon: shadcn_iced::Icon,
    on_press: Option<Message>,
    cs: Colors,
) -> Element<'a, Message> {
    let disabled = on_press.is_none();
    ice_ui::blur_pointer_focus(
        Pressable::new(container(icon.sized(16)).center(Fill))
            .width(30)
            .height(30)
            .focusable(true)
            .on_press_maybe(on_press)
            .style(move |_theme, status| {
                if disabled {
                    return iced_button::Style {
                        background: None,
                        text_color: cs.faint,
                        border: border::rounded(Radius::SM),
                        ..Default::default()
                    };
                }
                let (background, text_color) = match status {
                    iced_button::Status::Hovered => {
                        (Some(cs.sidebar_row_hover), cs.sidebar_foreground)
                    }
                    iced_button::Status::Pressed => {
                        (Some(cs.sidebar_row_active), cs.sidebar_foreground)
                    }
                    _ => (None, cs.sidebar_muted),
                };
                iced_button::Style {
                    background: background.map(Into::into),
                    text_color,
                    border: border::rounded(Radius::SM),
                    ..Default::default()
                }
            }),
    )
}

fn footer_update_badge_button<'a>(
    icon: shadcn_iced::Icon,
    message: Message,
    cs: Colors,
) -> Element<'a, Message> {
    let dot = style::surface(Space::new(), cs.text, Radius::PILL)
        .width(6)
        .height(6);
    let content = Stack::new()
        .width(Fill)
        .height(Fill)
        .push(container(icon.sized(15)).center(Fill))
        .push(
            container(dot)
                .width(Fill)
                .height(Fill)
                .align_x(Alignment::End)
                .align_y(Alignment::Start)
                .padding(Padding::ZERO.top(4).right(4)),
        );
    ice_ui::blur_pointer_focus(
        Pressable::new(content)
            .width(32)
            .height(32)
            .focusable(true)
            .on_press(message)
            .style(move |_theme, status| {
                let (background, text_color) = match status {
                    iced_button::Status::Pressed => (cs.selected, cs.text),
                    iced_button::Status::Hovered => (cs.selected, cs.text),
                    _ => (cs.hover, cs.text),
                };
                iced_button::Style {
                    background: Some(background.into()),
                    text_color,
                    border: border::rounded(Radius::PILL),
                    ..Default::default()
                }
            }),
    )
}

fn section_action_button<'a>(
    icon: shadcn_iced::Icon,
    label: &'a str,
    on_press: Option<Message>,
    cs: Colors,
) -> Element<'a, Message> {
    let disabled = on_press.is_none();
    tooltip(
        ice_ui::blur_pointer_focus(
            Pressable::new(container(icon.sized(14)).center(Fill))
                .width(24)
                .height(24)
                .on_press_maybe(on_press)
                .style(move |_theme, status| {
                    if disabled {
                        return iced_button::Style {
                            background: None,
                            text_color: cs.faint,
                            border: border::rounded(Radius::SM),
                            ..Default::default()
                        };
                    }
                    let (background, text_color) = match status {
                        iced_button::Status::Hovered => {
                            (Some(cs.sidebar_row_hover), cs.sidebar_foreground)
                        }
                        iced_button::Status::Pressed => (Some(cs.sidebar_row_active), cs.accent),
                        _ => (None, cs.sidebar_muted),
                    };
                    iced_button::Style {
                        background: background.map(Into::into),
                        text_color,
                        border: border::rounded(Radius::SM),
                        ..Default::default()
                    }
                }),
        ),
        label,
    )
    .side(Side::Bottom)
    .into()
}

fn rail_icon_button<'a>(
    icon: shadcn_iced::Icon,
    label: &'a str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    tooltip(
        style::icon_control(icon, ButtonStyle::Quiet, on_press),
        label,
    )
    .side(Side::Right)
    .into()
}

fn wake_at(deadline: &OffsetDateTime) -> impl iced::futures::Stream<Item = Message> + use<> {
    let deadline = *deadline;
    iced::futures::stream::once(async move {
        let remaining = (deadline - OffsetDateTime::now_utc())
            .try_into()
            .unwrap_or_default();
        tokio::time::sleep(remaining).await;
        Message::Tick
    })
}

pub use ice_desktop_client::short;
