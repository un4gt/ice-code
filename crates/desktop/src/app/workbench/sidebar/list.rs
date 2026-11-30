use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use iced::{
    Center, Element, Fill,
    widget::{Column, Space, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    dropdown_menu::dropdown_menu,
    icon::lucide,
    menu::{item, menu},
    primitive::Align,
    tooltip::tooltip,
};
use t3coder_core::orchestration::{Project, Thread, ThreadSection, Workspace};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Message, Sidebar, View, menu, short, thread_row};
use crate::app::{
    settings::ProjectOrder,
    style::{self, ButtonStyle, Colors},
};

const SECTIONS: [ThreadSection; 5] = [
    ThreadSection::Pinned,
    ThreadSection::Active,
    ThreadSection::Settled,
    ThreadSection::Snoozed,
    ThreadSection::Archived,
];

struct Entry<'a> {
    thread: &'a Thread,
    project: &'a Project,
    activity: OffsetDateTime,
    hit: Option<super::super::search::Hit>,
}

impl Sidebar {
    pub(in crate::app::workbench) fn message_hit(
        &self,
        thread: &Thread,
        query: &str,
    ) -> Option<super::super::search::Hit> {
        if query.is_empty() || query.starts_with("ice-thread://") {
            return None;
        }
        super::super::search::matches(thread, query)
            .next_back()
            .or_else(|| self.remote_hits.get(&thread.id).cloned())
    }

    pub(super) fn list<'a>(
        &self,
        view: &View<'a>,
        now: OffsetDateTime,
        cs: Colors,
    ) -> Column<'a, Message> {
        let query = self.search.trim();
        let text_query = query.to_lowercase();
        let reference = query.starts_with("ice-thread://");
        let matches =
            |value: &str| text_query.is_empty() || value.to_lowercase().contains(&text_query);
        let project_matches = |project: &Project| {
            !reference
                && (matches(&project.title)
                    || project
                        .root
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(matches))
        };
        let filter = self
            .filter
            .as_deref()
            .and_then(|id| view.workspace.projects.get(id));
        let mut entries: [Vec<Entry<'a>>; 5] = std::array::from_fn(|_| Vec::new());
        for thread in view.workspace.threads.values() {
            if thread.is_side_chat() {
                continue;
            }
            let Some(project) = view.workspace.projects.get(&thread.project_id) else {
                continue;
            };
            let hit =
                (!reference && !text_query.is_empty() && filter.is_none_or(|p| p.id == project.id))
                    .then(|| self.message_hit(thread, &text_query))
                    .flatten();
            let found = if reference {
                view.environment
                    .is_some_and(|env| env.thread_reference(&thread.id) == query)
            } else {
                filter.is_none_or(|filtered| filtered.id == project.id)
                    && (hit.is_some() || matches(&thread.title) || project_matches(project))
            };
            if found {
                let section = thread.section(now, view.auto_settle);
                let index = match section {
                    ThreadSection::Pinned => 0,
                    ThreadSection::Active => 1,
                    ThreadSection::Settled => 2,
                    ThreadSection::Snoozed => 3,
                    ThreadSection::Archived => 4,
                };
                entries[index].push(Entry {
                    thread,
                    project,
                    activity: thread.activity_at(now),
                    hit,
                });
            }
        }
        let mut drafts: Vec<_> = view
            .drafts
            .iter()
            .filter_map(|draft| {
                let project = view.workspace.projects.get(draft.project)?;
                (!reference
                    && !view.workspace.threads.contains_key(draft.id)
                    && filter.is_none_or(|filtered| filtered.id == project.id)
                    && (matches(&draft.preview) || project_matches(project)))
                .then_some((project, draft))
            })
            .collect();
        drafts.sort_by_key(|(project, draft)| (!draft.active, &project.title, &project.id));
        let projects_with_threads: BTreeSet<_> = entries
            .iter()
            .flatten()
            .map(|entry| entry.project.id.as_str())
            .chain(drafts.iter().map(|(project, _)| project.id.as_str()))
            .collect();
        let has_threads = !projects_with_threads.is_empty();
        let show_projects = self.projects || (!has_threads && !query.is_empty() && !reference);
        let projects = ordered_projects(view.workspace, view.project_order, now, None);
        let mut list = Column::new().width(Fill).spacing(3);
        if let Some(project) = filter {
            list = list.push(
                style::control_with(
                    row![
                        text(format!("Filtered by {}", short(&project.title, 20))).size(12),
                        Space::new().width(Fill),
                        lucide::X.sized(13)
                    ]
                    .align_y(Center)
                    .spacing(5),
                    ButtonStyle::Selected,
                )
                .size(Size::Sm)
                .width(Fill)
                .on_press(Message::ClearProjectFilter),
            );
        }
        if show_projects {
            for &project in &projects {
                if project_matches(project) || projects_with_threads.contains(project.id.as_str()) {
                    list = list.push(project_row(project, view));
                }
            }
        }
        if !drafts.is_empty() {
            list = list.push(heading("Drafts", drafts.len(), true, None, cs));
            for (project, draft) in drafts {
                let open = self.menu_is_open(draft.id, menu::Origin::Sidebar);
                let actions = open.then(|| {
                    let branch = view.branches.get(&project.id).and_then(Option::as_deref);
                    menu::draft_actions(draft, project, branch)
                });
                let row = thread_row::draft(draft, project, open, cs);
                list = list.push(menu::anchor(row, draft.id, &project.id, actions));
            }
        }
        for (section, mut entries) in SECTIONS.into_iter().zip(entries) {
            if entries.is_empty() {
                continue;
            }
            let (label, toggle) = match section {
                ThreadSection::Pinned => ("Pinned", None),
                ThreadSection::Active => ("Active", None),
                ThreadSection::Settled => ("Settled", Some((self.settled, Message::ToggleSettled))),
                ThreadSection::Snoozed => ("Snoozed", Some((self.snoozed, Message::ToggleSnoozed))),
                ThreadSection::Archived => {
                    ("Archived", Some((self.archived, Message::ToggleArchived)))
                }
            };
            let expanded =
                toggle.as_ref().is_none_or(|(expanded, _)| *expanded) || !query.is_empty();
            list = list.push(heading(
                label,
                entries.len(),
                expanded,
                toggle.map(|(_, message)| message),
                cs,
            ));
            if !expanded {
                continue;
            }
            if section == ThreadSection::Active && view.working_section {
                let running = |entry: &Entry<'_>| {
                    entry
                        .thread
                        .runs
                        .last()
                        .is_some_and(|run| run.status.is_active())
                };
                let working = entries.iter().filter(|entry| running(entry)).count();
                if working > 0 {
                    let expanded = self.working || !query.is_empty();
                    list = list.push(heading(
                        "Working",
                        working,
                        expanded,
                        Some(Message::ToggleWorking),
                        cs,
                    ));
                    if !expanded {
                        entries.retain(|entry| {
                            !running(entry) || view.thread == Some(entry.thread.id.as_str())
                        });
                    }
                }
            }
            if section == ThreadSection::Pinned {
                entries.sort_by_cached_key(|entry| {
                    let pinned = entry
                        .thread
                        .metadata
                        .pinned_at
                        .as_deref()
                        .and_then(|stamp| OffsetDateTime::parse(stamp, &Rfc3339).ok());
                    (Reverse(pinned), Reverse(entry.activity))
                });
            } else {
                entries.sort_by_key(|entry| Reverse(entry.activity));
            }
            if view.group_threads && section == ThreadSection::Active && !reference {
                // Project headings follow consecutive rows so Active stays sorted by activity.
                for group in entries.chunk_by(|left, right| left.project.id == right.project.id) {
                    list = list.push(project_row(group[0].project, view));
                    for entry in group {
                        list = list.push(self.thread(entry, view, now, cs));
                    }
                }
            } else if view.group_threads && section != ThreadSection::Pinned && !reference {
                let mut grouped = BTreeMap::<&str, Vec<Entry<'a>>>::new();
                for entry in entries {
                    grouped
                        .entry(entry.project.id.as_str())
                        .or_default()
                        .push(entry);
                }
                for &project in &projects {
                    if let Some(group) = grouped.remove(project.id.as_str()) {
                        list = list.push(project_row(project, view));
                        for entry in &group {
                            list = list.push(self.thread(entry, view, now, cs));
                        }
                    }
                }
            } else {
                for entry in &entries {
                    list = list.push(self.thread(entry, view, now, cs));
                }
            }
        }
        let empty = if view.workspace.projects.is_empty() {
            Some("Add a project to get started.")
        } else if !has_threads
            && !query.is_empty()
            && !projects.iter().any(|project| project_matches(project))
        {
            Some("No matching threads")
        } else if !has_threads && query.is_empty() && filter.is_some() {
            Some("No threads in this project")
        } else {
            None
        };
        if let Some(label) = empty {
            list = list.push(container(text(label).size(13).color(cs.muted)).padding(7));
        }
        list
    }

    fn thread<'a>(
        &self,
        entry: &Entry<'a>,
        view: &View<'a>,
        now: OffsetDateTime,
        cs: Colors,
    ) -> Element<'a, Message> {
        let Entry {
            thread, project, ..
        } = *entry;
        let open = self.menu_is_open(&thread.id, menu::Origin::Sidebar);
        let actions =
            open.then(|| menu::actions(thread, project, view, self.filter.as_deref(), now));
        let row = thread_row::view(thread, project, view, now, open, entry.hit.as_ref(), cs);
        menu::anchor(row, &thread.id, &project.id, actions)
    }
}

pub(in crate::app::workbench) fn draft_heading(
    project: &Project,
    workspace: &Workspace,
    order: ProjectOrder,
    width: f32,
    input_size: f32,
    cs: Colors,
) -> Element<'static, Message> {
    let heading_size = (input_size * 1.5).clamp(17.0, 30.0);
    let inline = width >= heading_size * 23.0;
    let name_width = width - if inline { heading_size * 11.5 } else { 28.0 };
    let title = short(&project.title, if inline { 28 } else { 36 });
    let label = if inline { format!("{title}?") } else { title };
    let name = container(
        text(label)
            .size(if inline { heading_size } else { input_size })
            .font(shadcn_iced::font::medium())
            .wrapping(text::Wrapping::None),
    )
    .max_width(name_width)
    .clip(true);
    let trigger = style::control_with(
        row![name, lucide::CHEVRON_DOWN.sized(13).color(cs.muted)]
            .align_y(Center)
            .spacing(5),
        ButtonStyle::Quiet,
    )
    .size(if inline { Size::Default } else { Size::Sm })
    .padding_x(5.0);
    let mut choices = menu().width(252.0);
    for candidate in ordered_projects(workspace, order, OffsetDateTime::now_utc(), None) {
        choices = choices.radio(
            short(&candidate.title, 28),
            candidate.id == project.id,
            Message::Project(candidate.id.clone()),
        );
    }
    let choices = choices.separator().item(
        item("Add project")
            .icon(lucide::FOLDER_PLUS)
            .on_select(Message::OpenFolder),
    );
    let picker =
        dropdown_menu(tooltip(trigger, project.title.clone()), choices).align(Align::Center);
    if inline {
        row![text("What should we build in").size(heading_size), picker]
            .align_y(Center)
            .into()
    } else {
        column![
            text("What should we build?")
                .size(heading_size)
                .align_x(Center),
            picker,
        ]
        .align_x(Center)
        .into()
    }
}

pub(in crate::app::workbench) fn recent_project<'a>(
    workspace: &'a Workspace,
    now: OffsetDateTime,
    leaving: Option<&str>,
) -> Option<&'a Project> {
    ordered_projects(workspace, ProjectOrder::RecentActivity, now, leaving)
        .into_iter()
        .next()
}

fn ordered_projects<'a>(
    workspace: &'a Workspace,
    order: ProjectOrder,
    now: OffsetDateTime,
    leaving: Option<&str>,
) -> Vec<&'a Project> {
    let mut projects = workspace.projects.values().collect::<Vec<_>>();
    match order {
        ProjectOrder::Name => projects.sort_by_cached_key(|project| project.title.to_lowercase()),
        ProjectOrder::RecentActivity => {
            let mut activity = BTreeMap::<&str, OffsetDateTime>::new();
            for thread in workspace.threads.values().filter(|thread| {
                !thread.is_side_chat()
                    && leaving != Some(thread.id.as_str())
                    && thread.metadata.archived_at.is_none()
            }) {
                let recent = thread.activity_at(now);
                let last = activity.entry(&thread.project_id).or_insert(recent);
                *last = (*last).max(recent);
            }
            projects.sort_by_cached_key(|project| {
                Reverse(
                    activity
                        .get(project.id.as_str())
                        .copied()
                        .or_else(|| OffsetDateTime::parse(&project.updated_at, &Rfc3339).ok()),
                )
            });
        }
    }
    projects
}

fn project_row<'a>(project: &'a Project, view: &View<'a>) -> Element<'a, Message> {
    let selected = view.project == Some(project.id.as_str())
        && view.thread.is_none()
        && !view.drafts.iter().any(|draft| draft.active);
    style::control_with(
        row![
            style::project_icon(&project.title),
            text(short(&project.title, 26)).size(13)
        ]
        .align_y(Center)
        .spacing(6)
        .width(Fill),
        if selected {
            ButtonStyle::Selected
        } else {
            ButtonStyle::Plain
        },
    )
    .width(Fill)
    .size(Size::Sm)
    .padding_x(7.0)
    .on_press(Message::Project(project.id.clone()))
    .into()
}

fn heading<'a>(
    label: &'static str,
    count: usize,
    expanded: bool,
    toggle: Option<Message>,
    cs: Colors,
) -> Element<'a, Message> {
    let chevron = if expanded {
        lucide::CHEVRON_DOWN
    } else {
        lucide::CHEVRON_RIGHT
    };
    let content = row![
        text(label).size(12).color(cs.muted),
        Space::new().width(Fill),
        text(count.to_string()).size(12).color(cs.muted),
        toggle.as_ref().map(|_| chevron.sized(12).color(cs.muted)),
    ]
    .align_y(Center)
    .spacing(6);
    if let Some(toggle) = toggle {
        style::control_with(content, ButtonStyle::Quiet)
            .width(Fill)
            .size(Size::Sm)
            .padding_x(8.0)
            .on_press(toggle)
            .into()
    } else {
        container(content).width(Fill).padding([5, 8]).into()
    }
}
