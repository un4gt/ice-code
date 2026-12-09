use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use ice::{
    environment::EnvironmentIdentity,
    orchestration::{Project, Thread, ThreadMutation, Workspace},
};
use ice_ui::{input::input, tooltip::tooltip};
use iced::{
    Center, Element, Fill, Subscription, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    icon::lucide,
    separator::{separator, vertical_separator},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::composer::DraftRow;
use crate::app::{
    brand, i18n, scrolling,
    settings::ProjectOrder,
    style::{self, ButtonStyle, Colors},
    titlebar, updates,
};

mod dialog;
mod list;
mod menu;
pub(in crate::app) mod snooze;
mod thread_row;

pub(super) use list::{draft_heading, ordered_projects, recent_project};

pub(in crate::app) const SEARCH: &str = "sidebar-search";

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Search(String),
    FocusSearch,
    Match(String, String),
    Toggle,
    Home,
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

pub(super) enum Action {
    Task(Task<Message>),
    History {
        forward: bool,
    },
    Home,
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
    InspectBranch(String),
}

pub(super) struct View<'a> {
    pub(super) updates: &'a updates::State,
    pub(super) jump_enabled: bool,
    pub(super) keybindings: &'a crate::app::settings::keybindings::Keybindings,
    pub(super) workspace: &'a Workspace,
    pub(super) project: Option<&'a str>,
    pub(super) thread: Option<&'a str>,
    pub(super) drafts: Vec<DraftRow<'a>>,
    pub(super) group_threads: bool,
    pub(super) project_order: ProjectOrder,
    pub(super) working_section: bool,
    pub(super) confirm_unpin: bool,
    pub(super) confirm_archive: bool,
    pub(super) confirm_delete: bool,
    pub(super) environment: Option<&'a EnvironmentIdentity>,
    pub(super) auto_settle: bool,
    pub(super) branches: &'a BTreeMap<String, Option<String>>,
    pub(super) regenerating: &'a BTreeSet<String>,
}

pub(super) struct Sidebar {
    pub(in crate::app) search: String,
    pub(super) remote_hits: BTreeMap<String, super::search::Hit>,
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
    dialog: Option<dialog::Dialog>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            search: String::new(),
            remote_hits: BTreeMap::new(),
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
            dialog: None,
        }
    }
}

impl Sidebar {
    pub(super) fn width(&self, window_width: f32) -> f32 {
        if self.collapsed {
            46.0
        } else {
            let scale = style::ui_scale().clamp(1.0, 1.35);
            (window_width * 0.16)
                .min(style::TEXT_SIZE as f32 * 22.0 * scale)
                .max(200.0 * scale)
        }
    }

    pub(super) fn hold_jump_modifier(&mut self, held: bool) {
        if held {
            self.jump_hint_at.get_or_insert_with(|| {
                OffsetDateTime::now_utc() + time::Duration::milliseconds(200)
            });
        } else {
            self.jump_hint_at = None;
        }
    }

    pub(super) fn can_jump(&self) -> bool {
        !self.collapsed && self.dialog.is_none() && self.menu.is_none()
    }

    pub(super) fn dismiss(&mut self) -> bool {
        let dialog_open = self.dialog.take().is_some();
        self.menu.take().is_some() || dialog_open
    }

    pub(super) fn subscription(&self, workspace: &Workspace) -> Subscription<Message> {
        let now = OffsetDateTime::now_utc();
        let hint = self.jump_hint_at.filter(|deadline| *deadline > now);
        if workspace.threads.is_empty() {
            return hint.map_or_else(Subscription::none, |at| Subscription::run_with(at, wake_at));
        }
        let running = workspace.threads.values().any(|thread| {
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
            .values()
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

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Search(value) => self.search = value,
            Message::FocusSearch => {
                self.dismiss();
                self.collapsed = false;
                return Action::Task(iced::widget::operation::focus(SEARCH));
            }
            Message::Toggle => {
                self.dismiss();
                self.collapsed = !self.collapsed;
            }
            Message::Home => {
                self.dismiss();
                return Action::Home;
            }
            Message::ToggleProjects => self.projects = !self.projects,
            Message::ToggleActive => self.active = !self.active,
            Message::ToggleWorking => self.working = !self.working,
            Message::ToggleSettled => self.settled = !self.settled,
            Message::ToggleSnoozed => self.snoozed = !self.snoozed,
            Message::ToggleArchived => self.archived = !self.archived,
            Message::Back => return Action::History { forward: false },
            Message::Forward => return Action::History { forward: true },
            Message::OpenFolder => return Action::OpenFolder,
            Message::NewThread => return Action::NewThread,
            Message::Project(id) => return Action::Project(id),
            Message::Match(id, _) | Message::Thread(id) => return Action::Thread(id),
            Message::Settings => {
                self.dismiss();
                return Action::Settings;
            }
            Message::Usage => {
                self.dismiss();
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

    pub(super) fn title_menu<'a>(
        &self,
        thread: &Thread,
        project: &Project,
        view: &View<'_>,
        max_chars: usize,
        cs: Colors,
    ) -> Element<'a, Message> {
        let origin = menu::Origin::Title;
        let regenerating = view.regenerating.contains(&thread.id);
        let actions = self.menu_is_open(&thread.id, origin).then(|| {
            menu::actions(
                thread,
                project,
                view,
                self.filter.as_deref(),
                OffsetDateTime::now_utc(),
            )
        });
        let anchor = style::control_with(
            row![
                container(
                    style::ui_text(if regenerating {
                        i18n::workbench().regenerating.to_owned()
                    } else {
                        short(&thread.title, max_chars)
                    })
                    .size(style::text_size())
                    .wrapping(text::Wrapping::None)
                )
                .max_width(if max_chars <= 10 {
                    84.0
                } else if max_chars <= 24 {
                    168.0
                } else {
                    425.0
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
        menu::dropdown(anchor.into(), &thread.id, actions, origin)
    }

    fn update_menu(&mut self, message: menu::Message) -> Action {
        if !matches!(
            &message,
            menu::Message::Open { .. } | menu::Message::Close { .. }
        ) {
            self.dismiss();
        }
        match message {
            menu::Message::Open {
                thread_id,
                project_id,
                origin,
            } => {
                self.menu = Some((thread_id, origin));
                return Action::InspectBranch(project_id);
            }
            menu::Message::Close { thread_id, origin } => {
                if self
                    .menu
                    .as_ref()
                    .is_some_and(|opened| opened == &(thread_id, origin))
                {
                    self.menu = None;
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
            menu::Message::Filter(filter) => self.filter = filter,
            menu::Message::Copy(value) => return Action::Task(iced::clipboard::write(value)),
            menu::Message::Dialog(open) => self.dialog = Some(dialog::Dialog::new(open)),
        }
        Action::Task(Task::none())
    }

    pub(super) fn header(
        &self,
        can_go_back: bool,
        can_go_forward: bool,
        at_home: bool,
        cs: Colors,
    ) -> Element<'static, Message> {
        let wt = i18n::workbench();
        let toggle =
            titlebar::brand_button(lucide::PANEL_LEFT, wt.toggle_sidebar, Some(Message::Toggle));
        if self.collapsed {
            return container(toggle).center(Fill).into();
        }
        let dark = style::is_dark(cs.sidebar);
        let brand = tooltip(
            style::control_with(
                row![
                    brand::titlebar_icon(dark),
                    text("ice code")
                        .size(13.5)
                        .font(shadcn_iced::font::semibold())
                        .color(cs.text),
                ]
                .spacing(7)
                .align_y(Center),
                if at_home {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Plain
                },
            )
            .size(Size::Xs)
            .padding_x(6.0)
            .on_press(Message::Home),
            wt.home_title,
        )
        .side(shadcn_iced::primitive::Side::Bottom);
        let history = row![
            titlebar::brand_button(
                lucide::ARROW_LEFT,
                wt.back,
                can_go_back.then_some(Message::Back),
            ),
            titlebar::brand_button(
                lucide::ARROW_RIGHT,
                wt.forward,
                can_go_forward.then_some(Message::Forward),
            ),
        ]
        .spacing(2)
        .align_y(Center);
        row![toggle, brand, Space::new().width(Fill), history]
            .spacing(4)
            .align_y(Center)
            .height(Fill)
            .padding([0, 8])
            .into()
    }

    pub(super) fn view<'a>(
        &'a self,
        view: &View<'a>,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let now = OffsetDateTime::now_utc();
        let quiet = ButtonStyle::Quiet;
        let open = style::icon_button(
            lucide::FOLDER_PLUS,
            wt.add_project,
            quiet,
            Some(Message::OpenFolder),
        );
        let compose = style::icon_button(
            lucide::SQUARE_PEN,
            wt.new_thread_shortcut,
            quiet,
            view.project.map(|_| Message::NewThread),
        );
        let settings = style::icon_button(
            lucide::SETTINGS,
            wt.settings_title,
            quiet,
            Some(Message::Settings),
        );
        let usage = style::icon_button(
            lucide::CHART_NO_AXES_COLUMN,
            wt.usage_title,
            quiet,
            Some(Message::Usage),
        );
        let update: Option<Element<'a, Message>> = view.updates.enabled().then(|| {
            let action = view.updates.action().map(Message::Update);
            let trigger: Element<_> = if !self.collapsed
                && let Some(label) = view.updates.sidebar_label()
            {
                style::control(label, quiet)
                    .size(Size::Sm)
                    .disabled(action.is_none())
                    .on_press_maybe(action)
                    .into()
            } else {
                let icon = match view.updates.action() {
                    Some(updates::Command::Download) => lucide::DOWNLOAD,
                    Some(updates::Command::Restart) => lucide::ROTATE_CW,
                    _ => lucide::REFRESH_CW,
                };
                style::icon_control(icon, quiet, action).into()
            };
            tooltip(trigger, view.updates.description()).into()
        });
        let body: Element<_> = if self.collapsed {
            column![
                open,
                compose,
                Space::new().height(Fill),
                settings,
                usage,
                update
            ]
            .padding([7, 8])
            .spacing(4)
            .into()
        } else {
            let dark = style::is_dark(cs.sidebar);
            let search_bg =
                style::mix_color(cs.sidebar, cs.background, if dark { 0.42 } else { 0.55 });
            let search_border = cs.line.scale_alpha(0.85);
            let mut search_row = row![
                lucide::SEARCH.sized(13).color(cs.muted),
                input(wt.search_placeholder, &self.search)
                    .id(SEARCH)
                    .on_input(Message::Search)
                    .chromeless(true)
                    .padding([0, 0])
                    .text_size(style::text_size())
                    .width(Fill),
            ]
            .spacing(6)
            .align_y(Center)
            .width(Fill);
            if !self.search.is_empty() {
                search_row = search_row.push(
                    style::icon_control(
                        lucide::X,
                        ButtonStyle::Quiet,
                        Some(Message::Search(String::new())),
                    )
                    .size(Size::IconXs),
                );
            }
            let search = container(search_row)
                .height(28)
                .align_y(Center)
                .padding([0, 8])
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(search_bg.into()),
                    border: iced::border::rounded(6.0).width(1).color(search_border),
                    ..Default::default()
                });
            let projects = style::icon_button(
                lucide::FOLDER,
                if self.projects {
                    wt.hide_projects
                } else {
                    wt.show_projects
                },
                if self.projects {
                    ButtonStyle::Selected
                } else {
                    quiet
                },
                Some(Message::ToggleProjects),
            );
            let toolbar = row![search, projects, open, compose]
                .padding([4, 8])
                .spacing(4)
                .align_y(Center);
            let footer = row![settings, usage, update]
                .align_y(Center)
                .spacing(4)
                .padding([3, 6]);
            column![
                toolbar,
                scrolling::vertical(self.list(view, now, cs).padding([5, 6]), |scroll| scroll
                    .id("thread-list")
                    .width(Fill)
                    .height(Fill)),
                separator(),
                footer,
            ]
            .spacing(3)
            .padding(iced::Padding::ZERO.top(3))
            .into()
        };
        let base = row![
            style::surface(body, cs.sidebar, 0.0)
                .width(width - 1.0)
                .height(Fill),
            vertical_separator(),
        ]
        .height(Fill)
        .into();
        dialog::view(base, self.dialog.as_ref(), now, cs)
    }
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

pub(super) fn short(label: &str, max: usize) -> String {
    let mut chars = label.chars();
    let mut short: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}
