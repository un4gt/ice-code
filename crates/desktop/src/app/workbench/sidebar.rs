use std::collections::HashMap;

use iced::{
    Center, Element, Fill, Task, border,
    widget::{Space, column, container, row, scrollable, text, text_input},
};
use t3coder_core::orchestration::{Project, Thread, Workspace};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::app::{
    settings::ProjectOrder,
    style::{self, ButtonStyle, Colors, Icon},
};

const SEARCH: &str = "sidebar-search";
const RECENT: usize = 7;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Search(String),
    FocusSearch,
    Toggle,
    ToggleProjects,
    ToggleWorking,
    ToggleSettled,
    Back,
    Forward,
    OpenFolder,
    NewThread,
    Project(String),
    Thread(String),
    Settings,
    Usage,
}

pub(super) enum Action {
    Task(Task<Message>),
    History { forward: bool },
    OpenFolder,
    NewThread,
    Project(String),
    Thread(String),
    Settings,
    Usage,
}

pub(super) struct View<'a> {
    pub(super) workspace: &'a Workspace,
    pub(super) project: Option<&'a str>,
    pub(super) thread: Option<&'a str>,
    pub(super) group_threads: bool,
    pub(super) project_order: ProjectOrder,
    pub(super) working_section: bool,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
}

pub(super) struct Sidebar {
    search: String,
    collapsed: bool,
    projects: bool,
    working: bool,
    settled: bool,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            search: String::new(),
            collapsed: false,
            projects: false,
            working: true,
            settled: false,
        }
    }
}

impl Sidebar {
    pub(super) fn width(&self) -> f32 {
        if self.collapsed { 46.0 } else { 256.0 }
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Search(value) => self.search = value,
            Message::FocusSearch => {
                self.collapsed = false;
                return Action::Task(iced::widget::operation::focus(SEARCH));
            }
            Message::Toggle => self.collapsed = !self.collapsed,
            Message::ToggleProjects => self.projects = !self.projects,
            Message::ToggleWorking => self.working = !self.working,
            Message::ToggleSettled => self.settled = !self.settled,
            Message::Back => return Action::History { forward: false },
            Message::Forward => return Action::History { forward: true },
            Message::OpenFolder => return Action::OpenFolder,
            Message::NewThread => return Action::NewThread,
            Message::Project(id) => return Action::Project(id),
            Message::Thread(id) => return Action::Thread(id),
            Message::Settings => return Action::Settings,
            Message::Usage => return Action::Usage,
        }
        Action::Task(Task::none())
    }

    pub(super) fn view<'a>(&'a self, view: View<'a>, cs: Colors) -> Element<'a, Message> {
        let quiet = ButtonStyle::Quiet;
        let toggle = style::icon_button(
            Icon::Sidebar,
            "Toggle sidebar",
            cs,
            quiet,
            Some(Message::Toggle),
        );
        let open = style::icon_button(
            Icon::Folder,
            "Open workspace",
            cs,
            quiet,
            Some(Message::OpenFolder),
        );
        let compose = style::icon_button(
            Icon::Compose,
            "New thread (Ctrl+N)",
            cs,
            quiet,
            view.project.map(|_| Message::NewThread),
        );
        let settings = style::icon_button(
            Icon::Settings,
            "Settings",
            cs,
            quiet,
            Some(Message::Settings),
        );
        let usage = style::icon_button(Icon::Usage, "Usage", cs, quiet, Some(Message::Usage));
        let body: Element<_> = if self.collapsed {
            column![
                toggle,
                open,
                compose,
                Space::new().height(Fill),
                settings,
                usage,
            ]
            .padding([7, 8])
            .spacing(4)
            .into()
        } else {
            let header = row![
                toggle,
                text("ice code").size(15).font(iced::Font {
                    weight: iced::font::Weight::Semibold,
                    ..iced::Font::DEFAULT
                }),
                style::icon_button(
                    Icon::Back,
                    "Back",
                    cs,
                    quiet,
                    view.can_go_back.then_some(Message::Back)
                ),
                style::icon_button(
                    Icon::Forward,
                    "Forward",
                    cs,
                    quiet,
                    view.can_go_forward.then_some(Message::Forward)
                ),
            ]
            .spacing(3)
            .height(52)
            .align_y(Center)
            .padding([0, 5]);
            let search = row![
                Icon::Search.view(cs.muted, 15),
                text_input("Search", &self.search)
                    .id(SEARCH)
                    .on_input(Message::Search)
                    .padding([6, 4])
                    .size(14)
                    .style(move |_, status| text_input::Style {
                        background: cs.sidebar.into(),
                        border: if matches!(status, text_input::Status::Focused { .. }) {
                            border::rounded(5).width(1).color(cs.line)
                        } else {
                            border::rounded(5)
                        },
                        icon: cs.muted,
                        placeholder: cs.muted,
                        value: cs.text,
                        selection: cs.selected,
                    }),
                open,
                compose,
            ]
            .padding([4, 8])
            .spacing(2)
            .align_y(Center);
            let footer = row![
                settings,
                usage,
                Space::new().width(Fill),
                style::icon_button(
                    Icon::Monitor,
                    "Projects",
                    cs,
                    quiet,
                    Some(Message::ToggleProjects)
                ),
            ]
            .align_y(Center)
            .spacing(4)
            .padding([3, 6]);
            column![
                header,
                search,
                scrollable(self.threads(&view, cs).padding([5, 6]))
                    .width(Fill)
                    .height(Fill),
                style::divider(cs),
                footer,
            ]
            .spacing(3)
            .into()
        };
        row![
            style::surface(body, cs.sidebar, None, 0.0)
                .width(self.width() - 1.0)
                .height(Fill),
            container(Space::new())
                .width(1)
                .height(Fill)
                .style(move |_| container::Style::default().background(cs.line)),
        ]
        .height(Fill)
        .into()
    }

    fn threads<'a>(&self, view: &View<'a>, cs: Colors) -> iced::widget::Column<'a, Message> {
        let query = self.search.trim().to_lowercase();
        let matches = |title: &str| query.is_empty() || title.to_lowercase().contains(&query);
        let mut threads = view
            .workspace
            .threads
            .values()
            .filter_map(|thread| {
                let project = view.workspace.projects.get(&thread.project_id)?;
                (matches(&project.title) || matches(&thread.title)).then_some((thread, project))
            })
            .collect::<Vec<_>>();
        threads.sort_by(|left, right| right.0.updated_at.cmp(&left.0.updated_at));
        let now = OffsetDateTime::now_utc();
        let mut list = column![].spacing(3).width(Fill);
        if view.group_threads || self.projects || threads.is_empty() {
            let mut projects = view.workspace.projects.values().collect::<Vec<_>>();
            match view.project_order {
                ProjectOrder::Name => {
                    projects.sort_by_cached_key(|project| project.title.to_lowercase())
                }
                ProjectOrder::RecentActivity => {
                    let mut activity = HashMap::<&str, &str>::new();
                    for thread in view.workspace.threads.values() {
                        let stamp = activity
                            .entry(&thread.project_id)
                            .or_insert(&thread.updated_at);
                        *stamp = (*stamp).max(&thread.updated_at);
                    }
                    projects.sort_by(|left, right| {
                        let left = activity
                            .get(left.id.as_str())
                            .copied()
                            .unwrap_or(&left.updated_at);
                        let right = activity
                            .get(right.id.as_str())
                            .copied()
                            .unwrap_or(&right.updated_at);
                        right.cmp(left)
                    });
                }
            }
            for project in projects {
                let project_threads = threads.iter().filter(|(_, item)| item.id == project.id);
                if !matches(&project.title) && project_threads.clone().next().is_none() {
                    continue;
                }
                let selected = view.project == Some(project.id.as_str()) && view.thread.is_none();
                list = list.push(
                    style::control_with(
                        row![
                            style::project_badge(&project.title, cs),
                            text(short(&project.title, 26)).size(13),
                        ]
                        .align_y(Center)
                        .spacing(6),
                        cs,
                        selected_style(selected),
                    )
                    .width(Fill)
                    .padding([6, 7])
                    .on_press(Message::Project(project.id.clone())),
                );
                if view.group_threads {
                    for (thread, _) in project_threads {
                        list = list.push(thread_row(thread, project, view.thread, now, cs));
                    }
                }
            }
        }
        if !view.group_threads {
            let (working, idle): (Vec<_>, Vec<_>) = threads.into_iter().partition(|(thread, _)| {
                view.working_section && thread.runs.last().is_some_and(|run| run.status.is_active())
            });
            let mut older = Vec::new();
            for (index, (thread, project)) in idle.into_iter().enumerate() {
                if index < RECENT || view.thread == Some(thread.id.as_str()) || !query.is_empty() {
                    list = list.push(thread_row(thread, project, view.thread, now, cs));
                } else {
                    older.push((thread, project));
                }
            }
            if !working.is_empty() {
                list = list.push(section(
                    "Working",
                    working.len(),
                    self.working,
                    Message::ToggleWorking,
                    cs,
                ));
                if self.working || !query.is_empty() {
                    for (thread, project) in working {
                        list = list.push(thread_row(thread, project, view.thread, now, cs));
                    }
                }
            }
            if !older.is_empty() {
                list = list.push(section(
                    "Settled",
                    older.len(),
                    self.settled,
                    Message::ToggleSettled,
                    cs,
                ));
                if self.settled {
                    for (thread, project) in older {
                        list = list.push(thread_row(thread, project, view.thread, now, cs));
                    }
                }
            }
        }
        if view.workspace.projects.is_empty() {
            list = list.push(
                container(
                    text("Open a folder to get started.")
                        .size(13)
                        .color(cs.muted),
                )
                .padding(7),
            );
        } else if !query.is_empty()
            && !view
                .workspace
                .projects
                .values()
                .any(|project| matches(&project.title))
            && !view
                .workspace
                .threads
                .values()
                .any(|thread| matches(&thread.title))
        {
            list = list
                .push(container(text("No matching threads").size(13).color(cs.muted)).padding(7));
        }
        list
    }
}

fn section<'a>(
    label: &'static str,
    count: usize,
    expanded: bool,
    message: Message,
    cs: Colors,
) -> Element<'a, Message> {
    let arrow = if expanded { Icon::Up } else { Icon::Down };
    style::control_with(
        row![
            text(label).size(12),
            Space::new().width(Fill),
            text(count.to_string()).size(12),
            arrow.view(cs.muted, 12)
        ]
        .align_y(Center)
        .spacing(6),
        cs,
        ButtonStyle::Quiet,
    )
    .width(Fill)
    .padding([7, 8])
    .on_press(message)
    .into()
}

fn thread_row<'a>(
    thread: &'a Thread,
    project: &'a Project,
    current: Option<&str>,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'a, Message> {
    let active = thread.runs.last().is_some_and(|run| run.status.is_active());
    let hint = if active {
        "Working".to_owned()
    } else {
        age(&thread.updated_at, now)
    };
    let header = row![
        style::project_badge(&project.title, cs),
        text(short(&project.title, 20)).size(12).color(cs.muted),
        Space::new().width(Fill),
        text(hint)
            .size(11)
            .color(if active { cs.accent } else { cs.muted }),
    ]
    .align_y(Center)
    .spacing(5);
    let footer = row![
        Icon::Monitor.view(cs.muted, 12),
        text("Local").size(11).color(cs.muted),
        Space::new().width(Fill),
        Icon::Agent.view(cs.muted, 13),
    ]
    .align_y(Center)
    .spacing(5);
    style::control_with(
        column![
            header,
            text(short(&thread.title, 33)).size(14).color(cs.text),
            footer
        ]
        .spacing(4)
        .width(Fill),
        cs,
        selected_style(current == Some(thread.id.as_str())),
    )
    .width(Fill)
    .padding([7, 9])
    .on_press(Message::Thread(thread.id.clone()))
    .into()
}

fn selected_style(selected: bool) -> ButtonStyle {
    if selected {
        ButtonStyle::Selected
    } else {
        ButtonStyle::Plain
    }
}

fn age(value: &str, now: OffsetDateTime) -> String {
    let Ok(at) = OffsetDateTime::parse(value, &Rfc3339) else {
        return String::new();
    };
    let minutes = (now - at).whole_minutes();
    match minutes {
        ..=0 => "Now".into(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

pub(super) fn short(label: &str, max: usize) -> String {
    let mut chars = label.chars();
    let mut short: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}
