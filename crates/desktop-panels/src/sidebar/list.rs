use ice_desktop_client::preferences::ProjectOrder;
use ice_desktop_platform::notifications::RequestKind;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};

use ice::orchestration::{Project, SubagentStatus, Thread, ThreadSection, Workspace};
use ice_ui::Element;
use ice_ui::{
    dropdown_menu,
    menu::{item, menu},
    tooltip::tooltip,
};
use iced::{
    Center, Fill, Padding,
    widget::{Column, Space, column, container, row, text},
};
use shadcn_iced::{
    avatar::{Size as AvatarSize, avatar, avatar_group},
    button::Size,
    icon::lucide,
    primitive::Align,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Message, Sidebar, View, menu, short, thread_row};
use crate::{
    i18n, motion,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Pinned,
    Active,
    Working,
    Settled,
    Snoozed,
    Archived,
}

impl Section {
    fn spring_index(self) -> Option<usize> {
        match self {
            Self::Pinned => None,
            Self::Active => Some(super::SECTION_ACTIVE),
            Self::Working => Some(super::SECTION_WORKING),
            Self::Settled => Some(super::SECTION_SETTLED),
            Self::Snoozed => Some(super::SECTION_SNOOZED),
            Self::Archived => Some(super::SECTION_ARCHIVED),
        }
    }
}

enum SectionRow<'a> {
    Project(&'a Project),
    Thread(Entry<'a>),
}

enum Row<'a, 'v> {
    Filter(&'a Project),
    Project(&'a Project),
    Heading(&'static str, usize, bool, Option<Message>),
    Section {
        section: Section,
        label: &'static str,
        count: usize,
        expanded: bool,
        toggle: Option<Message>,
        rows: Vec<SectionRow<'a>>,
    },
    WorkingSection {
        label: &'static str,
        count: usize,
        expanded: bool,
        summary_projects: Vec<&'a Project>,
        rows: Vec<SectionRow<'a>>,
    },
    Draft(usize, &'a Project, &'v super::DraftRow<'a>),
    Empty(&'static str),
}

pub(super) struct Entry<'a> {
    source: usize,
    pub(super) thread: &'a Thread,
    pub(super) project: &'a Project,
    pub(super) request: Option<RequestKind>,
    pub(super) section: ThreadSection,
    pub(super) working: Option<OffsetDateTime>,
    activity: OffsetDateTime,
    pub(super) hit: Option<super::super::search::Hit>,
}

impl Entry<'_> {
    pub(super) fn target(&self) -> Message {
        match &self.hit {
            Some(hit) => Message::Match(self.thread.id.clone(), hit.message.clone()),
            None => Message::Thread(self.thread.id.clone()),
        }
    }
}

impl<'a> View<'a> {
    // Index zero is the visible workbench. Other sources only contribute rows.
    fn source(&self, index: usize) -> &Self {
        if index == 0 {
            self
        } else {
            &self.peers[index - 1].1
        }
    }

    fn route(&self, message: Message, index: usize) -> Message {
        if index != 0
            && let Some(environment) = self.source(index).environment
        {
            return Message::Navigate(super::Navigation::Scoped(environment.id, Box::new(message)));
        }
        message
    }

    fn scoped(&self, element: Element<'a, Message>, index: usize) -> Element<'a, Message> {
        if index != 0
            && let Some(environment) = self.source(index).environment
        {
            let id = environment.id;
            return element.map(move |message| {
                Message::Navigate(super::Navigation::Scoped(id, Box::new(message)))
            });
        }
        element
    }
}

impl Sidebar {
    fn section_progress_for(&self, section: Section, expanded: bool) -> f32 {
        match section.spring_index() {
            Some(index) => self.section_progress(index, expanded),
            None => {
                if expanded {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    pub fn message_hit(&self, thread: &Thread, query: &str) -> Option<super::super::search::Hit> {
        if query.is_empty() || query.starts_with("ice-thread://") {
            return None;
        }
        super::super::search::matches(thread, query)
            .next_back()
            .or_else(|| self.remote_hits.get(&thread.id).cloned())
    }

    fn rows<'a, 'v>(&self, view: &'v View<'a>, now: OffsetDateTime) -> Vec<Row<'a, 'v>> {
        let query = self.search.trim();
        let text_query = query.to_lowercase();
        let parsed_reference = ice::environment::parse_thread_reference(query);
        let reference = parsed_reference.is_some();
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
        let mut entries = BTreeMap::<Section, Vec<Entry<'a>>>::new();
        let mut drafts = Vec::new();
        for source in 0..=view.peers.len() {
            if source != 0 && filter.is_some() {
                continue;
            }
            let owner = if source == 0 {
                self
            } else {
                view.peers[source - 1].0
            };
            let view = view.source(source);
            for thread in view.workspace.threads.summaries() {
                if thread.is_side_chat() || (!reference && owner.is_nested(thread)) {
                    continue;
                }
                let Some(project) = view.workspace.projects.get(&thread.project_id) else {
                    continue;
                };
                let hit = (!reference
                    && !text_query.is_empty()
                    && filter.is_none_or(|p| p.id == project.id))
                .then(|| {
                    if source != 0 && !view.remote {
                        super::super::search::matches(thread, &text_query)
                            .next_back()
                            .or_else(|| self.local_hits.get(&thread.id).cloned())
                    } else if source == 0 || owner.search.trim() == query {
                        owner.message_hit(thread, &text_query)
                    } else {
                        super::super::search::matches(thread, &text_query).next_back()
                    }
                })
                .flatten();
                let found = if let Some((ref target_env, ref target_id)) = parsed_reference {
                    let env_matches = target_env.as_deref().is_none_or(|env_id| {
                        view.environment
                            .is_some_and(|env| env.id.to_string() == env_id)
                    });
                    env_matches && thread.id == *target_id
                } else {
                    filter.is_none_or(|filtered| filtered.id == project.id)
                        && (hit.is_some() || matches(&thread.title) || project_matches(project))
                };
                if found {
                    let request = owner.requests.get(&thread.id).cloned();
                    // Waiting for a person returns the thread to Active, including when
                    // Working is collapsed. Preserve explicit pin, settle and snooze choices.
                    let working = owner
                        .remote_running
                        .get(&thread.id)
                        .copied()
                        .or_else(|| working_started(view.workspace, thread, now));
                    let section = thread.section(
                        now,
                        view.auto_settle && request.is_none() && working.is_none(),
                    );
                    let group = match section {
                        ThreadSection::Pinned => Section::Pinned,
                        ThreadSection::Active | ThreadSection::Settled
                            if view.working_section && request.is_none() && working.is_some() =>
                        {
                            Section::Working
                        }
                        ThreadSection::Active => Section::Active,
                        ThreadSection::Settled => Section::Settled,
                        ThreadSection::Snoozed => Section::Snoozed,
                        ThreadSection::Archived => Section::Archived,
                    };
                    entries.entry(group).or_default().push(Entry {
                        source,
                        working,
                        section,
                        thread,
                        project,
                        request,
                        activity: thread.activity_at(now),
                        hit,
                    });
                }
            }
            drafts.extend(view.drafts.iter().filter_map(|draft| {
                let project = view.workspace.projects.get(draft.project)?;
                (!reference
                    && !view.workspace.threads.contains_key(draft.id)
                    && filter.is_none_or(|filtered| filtered.id == project.id)
                    && (matches(&draft.preview) || project_matches(project)))
                .then_some((source, project, draft))
            }));
        }
        drafts.sort_by_key(|(source, project, draft)| {
            (!draft.active || *source != 0, &project.title, &project.id)
        });
        let projects_with_threads: BTreeSet<_> = entries
            .values()
            .flatten()
            .map(|entry| entry.project.id.as_str())
            .chain(drafts.iter().map(|(_, project, _)| project.id.as_str()))
            .collect();
        let has_threads = !projects_with_threads.is_empty();
        let show_projects = !has_threads && !query.is_empty() && !reference;
        let projects = ordered_projects(view.workspace, view.project_order, now, None);
        let mut rows = Vec::new();
        if let Some(project) = filter {
            rows.push(Row::Filter(project));
        }
        if show_projects {
            for &project in &projects {
                if project_matches(project) || projects_with_threads.contains(project.id.as_str()) {
                    rows.push(Row::Project(project));
                }
            }
        }
        let wt = i18n::workbench();
        if !drafts.is_empty() {
            rows.push(Row::Heading(wt.section_drafts, drafts.len(), true, None));
            rows.extend(
                drafts
                    .into_iter()
                    .map(|(source, project, draft)| Row::Draft(source, project, draft)),
            );
        }
        for (section, mut entries) in entries {
            let (label, expanded, toggle) = match section {
                Section::Pinned => (wt.section_pinned, true, None),
                Section::Active => (wt.section_active, self.active, Some(Message::ToggleActive)),
                Section::Working => (
                    wt.section_working,
                    self.working,
                    Some(Message::ToggleWorking),
                ),
                Section::Settled => (
                    wt.section_settled,
                    self.settled || !query.is_empty(),
                    Some(Message::ToggleSettled),
                ),
                Section::Snoozed => (
                    wt.section_snoozed,
                    self.snoozed || !query.is_empty(),
                    Some(Message::ToggleSnoozed),
                ),
                Section::Archived => (
                    wt.section_archived,
                    self.archived || !query.is_empty(),
                    Some(Message::ToggleArchived),
                ),
            };
            let progress = self.section_progress_for(section, expanded);
            let include_rows = expanded || progress > super::MOTION_EPSILON;
            if section == Section::Working {
                entries.sort_by_key(|entry| Reverse(entry.working));
                let count = entries.len();
                let summary_projects = entries.iter().take(3).map(|entry| entry.project).collect();
                let section_rows = if include_rows {
                    entries.into_iter().map(SectionRow::Thread).collect()
                } else {
                    Vec::new()
                };
                rows.push(Row::WorkingSection {
                    label,
                    count,
                    expanded,
                    summary_projects,
                    rows: section_rows,
                });
                continue;
            }
            let count = entries.len();
            let mut section_rows = Vec::new();
            if include_rows {
                if section == Section::Pinned {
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
                let group_projects =
                    view.group_threads && (view.peers.is_empty() || filter.is_some());
                if group_projects && section == Section::Active && !reference {
                    // Project headings follow consecutive rows so Active stays sorted by activity.
                    let mut previous = None;
                    for entry in entries {
                        if previous != Some(&entry.project.id) {
                            section_rows.push(SectionRow::Project(entry.project));
                            previous = Some(&entry.project.id);
                        }
                        section_rows.push(SectionRow::Thread(entry));
                    }
                } else if group_projects && section != Section::Pinned && !reference {
                    let mut grouped = BTreeMap::<&str, Vec<Entry<'a>>>::new();
                    for entry in entries {
                        grouped
                            .entry(entry.project.id.as_str())
                            .or_default()
                            .push(entry);
                    }
                    for &project in &projects {
                        if let Some(group) = grouped.remove(project.id.as_str()) {
                            section_rows.push(SectionRow::Project(project));
                            section_rows.extend(group.into_iter().map(SectionRow::Thread));
                        }
                    }
                } else {
                    section_rows.extend(entries.into_iter().map(SectionRow::Thread));
                }
            }
            rows.push(Row::Section {
                section,
                label,
                count,
                expanded,
                toggle,
                rows: section_rows,
            });
        }
        let empty = if !has_threads
            && view.workspace.projects.is_empty()
            && view
                .peers
                .iter()
                .all(|(_, peer)| peer.workspace.projects.is_empty())
        {
            Some(wt.empty_add_project)
        } else if !has_threads
            && !query.is_empty()
            && !projects.iter().any(|project| project_matches(project))
        {
            Some(wt.empty_no_matching_threads)
        } else if !has_threads && query.is_empty() && filter.is_some() {
            Some(wt.empty_no_project_threads)
        } else {
            None
        };
        if let Some(label) = empty {
            rows.push(Row::Empty(label));
        }
        rows
    }

    pub fn jump(&self, index: u8, view: &View<'_>) -> Option<Message> {
        let mut remaining = usize::from(index);
        for row in self.rows(view, OffsetDateTime::now_utc()) {
            match row {
                Row::Draft(source, project, _) => {
                    if remaining == 0 {
                        return Some(view.route(Message::Project(project.id.clone()), source));
                    }
                    remaining -= 1;
                }
                Row::Section {
                    expanded: true,
                    rows,
                    ..
                }
                | Row::WorkingSection {
                    expanded: true,
                    rows,
                    ..
                } => {
                    for item in rows {
                        if let SectionRow::Thread(entry) = item {
                            if remaining == 0 {
                                return Some(view.route(entry.target(), entry.source));
                            }
                            remaining -= 1;
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }

    pub fn step_thread(&self, forward: bool, view: &View<'_>) -> Option<Message> {
        let rows = self.rows(view, OffsetDateTime::now_utc());
        let mut threads = Vec::new();
        for row in &rows {
            match row {
                Row::Section {
                    expanded: true,
                    rows,
                    ..
                }
                | Row::WorkingSection {
                    expanded: true,
                    rows,
                    ..
                } => {
                    for item in rows {
                        if let SectionRow::Thread(entry) = item {
                            threads.push((entry.source, entry.thread.id.as_str()));
                        }
                    }
                }
                _ => {}
            }
        }
        if threads.is_empty() {
            return None;
        }
        let target = match view
            .thread
            .and_then(|current| threads.iter().position(|id| *id == (0, current)))
        {
            Some(index) if threads.len() == 1 => threads[index],
            Some(index) if forward => threads[(index + 1) % threads.len()],
            Some(index) => threads[(index + threads.len() - 1) % threads.len()],
            None if forward => threads[0],
            None => threads[threads.len() - 1],
        };
        Some(view.route(Message::Thread(target.1.to_owned()), target.0))
    }

    pub(super) fn list<'a>(
        &self,
        view: &View<'a>,
        now: OffsetDateTime,
        cs: Colors,
    ) -> Column<'a, Message> {
        let locale = i18n::current();
        let show_hints = view.jump_enabled && self.jump_hint_at.is_some_and(|at| now >= at);
        let mut slot = 0;
        let mut next_hint = || {
            slot += 1;
            show_hints
                .then(|| view.keybindings.jump_label(slot))
                .flatten()
        };
        let mut list = Column::new().width(Fill).spacing(2);
        let section_body =
            |section: Section,
             rows: Vec<SectionRow<'a>>,
             expanded: bool,
             next_hint: &mut dyn FnMut() -> Option<String>| {
                let index = section as usize;
                let mut hints = Vec::with_capacity(rows.len());
                let mut pinned = Vec::new();
                let sizes = rows
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let mut key = DefaultHasher::new();
                        let estimate = match item {
                            SectionRow::Project(project) => {
                                (i, &project.id).hash(&mut key);
                                hints.push(None);
                                style::scaled(30.0)
                            }
                            SectionRow::Thread(entry) => {
                                let source = view.source(entry.source);
                                (source.environment.map(|env| env.id), &entry.thread.id)
                                    .hash(&mut key);
                                hints.push(if expanded { next_hint() } else { None });
                                let owner = if entry.source == 0 {
                                    self
                                } else {
                                    view.peers[entry.source - 1].0
                                };
                                if owner
                                    .menu
                                    .as_ref()
                                    .is_some_and(|(id, _)| id == &entry.thread.id)
                                {
                                    pinned.push(i);
                                }
                                style::scaled(if entry.hit.is_some() { 76.0 } else { 54.0 })
                            }
                        };
                        iced_virtual_list::Row {
                            key: key.finish() as u128,
                            estimate,
                        }
                    })
                    .collect();
                let mut plan =
                    self.windows[index].plan(sizes, 2.0, style::rem(1.0).to_bits() as u64, 0..24);
                for i in pinned {
                    plan.pin(i);
                }
                let children = plan
                    .indices()
                    .map(|i| match &rows[i] {
                        SectionRow::Project(project) => project_row(project, view),
                        SectionRow::Thread(entry) => {
                            self.thread(entry, view, now, hints[i].take(), cs)
                        }
                    })
                    .collect();
                plan.finish(children, move |window| Message::ListWindow(index, window))
            };
        for row in self.rows(view, now) {
            match row {
                Row::Filter(project) => {
                    list = list.push(
                        style::control_with(
                            row![
                                style::ui_text(locale.filtered_by(&short(&project.title, 20)))
                                    .size(style::text_xs()),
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
                Row::Heading(label, count, expanded, toggle) => {
                    list = list.push(heading(label, count, expanded, toggle, cs));
                }
                Row::Section {
                    section,
                    label,
                    count,
                    expanded,
                    toggle,
                    rows,
                } => {
                    let header = heading(label, count, expanded, toggle, cs);
                    if section == Section::Pinned {
                        list = list.push(header);
                        if !rows.is_empty() {
                            list = list.push(section_body(section, rows, true, &mut next_hint));
                        }
                        continue;
                    }
                    let progress = self.section_progress_for(section, expanded);
                    if (!expanded && progress <= super::MOTION_EPSILON) || rows.is_empty() {
                        list = list.push(header);
                        continue;
                    }
                    let body = section_body(section, rows, expanded, &mut next_hint);
                    list = list.push(
                        column![
                            header,
                            motion::collapse(
                                progress,
                                expanded,
                                container(body).padding(Padding::ZERO.top(3)).width(Fill),
                            )
                            .fade(true),
                        ]
                        .width(Fill),
                    );
                }
                Row::WorkingSection {
                    label,
                    count,
                    expanded,
                    summary_projects,
                    rows,
                } => {
                    let progress = self.section_progress_for(Section::Working, expanded);
                    let show_summary = !expanded || progress < 1.0 - super::MOTION_EPSILON;
                    let show_expanded = expanded || progress > super::MOTION_EPSILON;
                    let mut block = Column::new().width(Fill);
                    if show_summary {
                        let summary = working_summary(count, summary_projects, cs);
                        if show_expanded {
                            block = block.push(
                                motion::collapse(1.0 - progress, !expanded, summary).fade(true),
                            );
                        } else {
                            block = block.push(summary);
                        }
                    }
                    if show_expanded {
                        let body = section_body(Section::Working, rows, expanded, &mut next_hint);
                        let expanded_group = column![
                            heading(label, count, expanded, Some(Message::ToggleWorking), cs),
                            container(body).padding(Padding::ZERO.top(3)).width(Fill),
                        ]
                        .width(Fill);
                        if show_summary {
                            block = block.push(
                                motion::collapse(progress, expanded, expanded_group).fade(true),
                            );
                        } else {
                            block = block.push(expanded_group);
                        }
                    }
                    list = list.push(block);
                }
                Row::Project(project) => {
                    list = list.push(project_row(project, view));
                }
                Row::Draft(source, project, draft) => {
                    let owner = if source == 0 {
                        self
                    } else {
                        view.peers[source - 1].0
                    };
                    let context = view.source(source);
                    let open = owner.menu_is_open(draft.id, menu::Origin::Sidebar);
                    let actions = open.then(|| {
                        let branch = context.branches.get(&project.id).and_then(Option::as_deref);
                        menu::draft_actions(draft, project, branch)
                    });
                    let metadata = view.thread_metadata(context, project, cs);
                    let row = thread_row::draft(draft, project, metadata, open, next_hint(), cs);
                    let row = menu::anchor(
                        row,
                        draft.id,
                        &project.id,
                        actions,
                        owner.menu_presence.progress(),
                    );
                    list = list.push(view.scoped(row, source));
                }
                Row::Empty(label) => {
                    let badge = style::bordered_surface(
                        lucide::MESSAGE_SQUARE_DASHED.sized(16).color(cs.faint),
                        cs.surface_subtle,
                        cs.border_subtle,
                        style::Radius::PILL,
                    )
                    .center(34);
                    list = list.push(
                        container(
                            column![
                                badge,
                                style::ui_text(label)
                                    .size(style::text_xs())
                                    .color(cs.muted)
                                    .align_x(Center),
                            ]
                            .spacing(10)
                            .align_x(Center),
                        )
                        .center_x(Fill)
                        .padding([28, 16]),
                    );
                }
            }
        }
        list
    }

    fn thread<'a>(
        &self,
        entry: &Entry<'a>,
        view: &View<'a>,
        now: OffsetDateTime,
        hint: Option<String>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let Entry {
            thread, project, ..
        } = *entry;
        let owner = if entry.source == 0 {
            self
        } else {
            view.peers[entry.source - 1].0
        };
        let context = view.source(entry.source);
        let open = owner.menu_is_open(&thread.id, menu::Origin::Sidebar);
        let snooze_open = owner.menu_is_open(&thread.id, menu::Origin::Snooze);
        let progress = owner.menu_presence.progress();
        let actions = open.then(|| menu::actions(thread, project, context, owner, now));
        let row = thread_row::view(
            entry,
            context,
            view.thread_metadata(context, project, cs),
            now,
            thread_row::RowState {
                menu_open: open,
                snooze_open,
                menu_progress: progress,
            },
            hint,
            cs,
        );
        view.scoped(
            menu::anchor(row, &thread.id, &project.id, actions, progress),
            entry.source,
        )
    }
}

pub fn draft_heading(
    project: &Project,
    workspace: &Workspace,
    order: ProjectOrder,
    width: f32,
    input_size: f32,
    cs: Colors,
) -> Element<'static, Message> {
    let wt = i18n::workbench();
    let heading_size = (input_size * 1.5).clamp(17.0, 30.0);
    let inline = width >= heading_size * 23.0;
    let name_width = width - if inline { heading_size * 11.5 } else { 28.0 };
    let title = short(&project.title, if inline { 28 } else { 36 });
    let label = if inline && wt.draft_heading_suffix.is_empty() {
        format!("{title}?")
    } else {
        title
    };
    let name = container(
        style::ui_text(label)
            .size(if inline { heading_size } else { input_size })
            .font(style::ui_font_medium())
            .color(cs.text)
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
    let mut choices = menu().width(style::scaled(252.0).min(340.0));
    for candidate in ordered_projects(workspace, order, OffsetDateTime::now_utc(), None) {
        choices = choices.radio(
            short(&candidate.title, 28),
            candidate.id == project.id,
            Message::Project(candidate.id.clone()),
        );
    }
    let choices = choices.separator().item(
        item(wt.add_project)
            .icon(lucide::FOLDER_PLUS)
            .on_select(Message::OpenFolder),
    );
    let picker =
        dropdown_menu(tooltip(trigger, project.title.clone()), choices).align(Align::Center);
    if inline {
        let mut line = row![
            style::ui_text(wt.draft_heading_prefix)
                .size(heading_size)
                .color(cs.text),
            picker
        ]
        .align_y(Center);
        if !wt.draft_heading_suffix.is_empty() {
            line = line.push(
                style::ui_text(wt.draft_heading_suffix)
                    .size(heading_size)
                    .color(cs.text),
            );
        }
        line.into()
    } else {
        column![
            style::ui_text(wt.draft_heading_stacked)
                .size(heading_size)
                .color(cs.text)
                .align_x(Center),
            picker,
        ]
        .align_x(Center)
        .into()
    }
}

pub fn recent_project<'a>(
    workspace: &'a Workspace,
    now: OffsetDateTime,
    leaving: Option<&str>,
) -> Option<&'a Project> {
    ordered_projects(workspace, ProjectOrder::RecentActivity, now, leaving)
        .into_iter()
        .next()
}

pub fn ordered_projects<'a>(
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
            for thread in workspace.threads.summaries().filter(|thread| {
                !thread.is_side_chat()
                    && !thread.is_subagent()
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

pub(super) fn project_row<'a>(project: &'a Project, view: &View<'a>) -> Element<'a, Message> {
    let selected = view.project == Some(project.id.as_str())
        && view.thread.is_none()
        && !view.drafts.iter().any(|draft| draft.active);
    let name = style::ui_text(short(&project.title, 26))
        .size(style::text_sm())
        .font(if selected {
            style::ui_font_medium()
        } else {
            style::ui_font()
        });
    let select = style::control_with(
        row![view.project_icon(project), name]
            .align_y(Center)
            .spacing(7)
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
    .on_press(Message::Project(project.id.clone()));
    let Some(environment) = view.environment.filter(|_| view.can_import_session) else {
        return select.into();
    };
    let wt = i18n::workbench();
    let trigger = style::control_with(lucide::CHEVRON_DOWN.sized(13), ButtonStyle::Quiet)
        .size(Size::Xs)
        .padding_x(5.0);
    let actions = menu()
        .item(
            item(wt.import_session)
                .icon(lucide::HISTORY)
                .on_select(Message::Navigate(super::Navigation::ImportSession(
                    environment.id,
                    project.id.clone(),
                ))),
        )
        .item(menu::project_settings(project));
    let more = dropdown_menu(tooltip(trigger, wt.project_actions), actions).align(Align::End);
    row![select, more]
        .align_y(Center)
        .spacing(2)
        .width(Fill)
        .into()
}

fn working_summary(count: usize, projects: Vec<&Project>, cs: Colors) -> Element<'static, Message> {
    let locale = i18n::current();
    let avatars = avatar_group(projects.into_iter().map(|project| {
        avatar(
            project
                .title
                .chars()
                .find(|c| c.is_alphanumeric())
                .unwrap_or('•')
                .to_uppercase()
                .to_string(),
        )
        .size(AvatarSize::Sm)
        .diameter(20.0)
    }));
    style::control_with(
        row![
            avatars,
            style::ui_text(locale.working_count(count))
                .size(style::text_xs())
                .color(cs.muted),
            Space::new().width(Fill),
            lucide::CHEVRON_RIGHT.sized(12).color(cs.muted)
        ]
        .spacing(6)
        .align_y(Center),
        ButtonStyle::Quiet,
    )
    .width(Fill)
    .size(Size::Sm)
    .padding_x(7.0)
    .on_press(Message::ToggleWorking)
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
        style::ui_text(label)
            .size(style::text_xs())
            .font(style::ui_font_medium())
            .color(cs.sidebar_muted),
        style::ui_text(count.to_string())
            .size(style::text_2xs())
            .color(cs.sidebar_muted.scale_alpha(0.75)),
        toggle.as_ref().map(|_| chevron
            .sized(style::scaled(style::rem(0.75)))
            .color(cs.sidebar_muted.scale_alpha(0.75))),
        Space::new().width(Fill),
    ]
    .align_y(Center)
    .spacing(6);
    let inner: Element<'a, Message> = if let Some(toggle) = toggle {
        style::control_with(content, ButtonStyle::Quiet)
            .width(Fill)
            .size(Size::Sm)
            .padding_x(7.0)
            .on_press(toggle)
            .into()
    } else {
        container(content).width(Fill).padding([4, 8]).into()
    };
    container(inner)
        .padding(Padding::ZERO.bottom(1))
        .width(Fill)
        .into()
}

pub(super) fn working_started(
    workspace: &Workspace,
    thread: &Thread,
    now: OffsetDateTime,
) -> Option<OffsetDateTime> {
    if let Some(run) = thread.runs.last().filter(|run| run.status.is_active()) {
        return Some(
            run.started_at
                .as_deref()
                .and_then(|stamp| OffsetDateTime::parse(stamp, &Rfc3339).ok())
                .or_else(|| OffsetDateTime::parse(&run.requested_at, &Rfc3339).ok())
                .unwrap_or(now),
        );
    }
    if !workspace.delegated_tasks.is_empty() {
        let mut visited = HashSet::from([thread.id.as_str()]);
        if let Some(child_started) =
            active_delegated_started(workspace, &thread.id, now, &mut visited)
        {
            return Some(child_started);
        }
    }
    if thread.subagents.iter().any(|agent| {
        matches!(
            agent.status,
            SubagentStatus::Running | SubagentStatus::Pending
        )
    }) {
        return Some(thread.activity_at(now));
    }
    None
}

fn active_delegated_started<'a>(
    workspace: &'a Workspace,
    parent_id: &str,
    now: OffsetDateTime,
    visited: &mut HashSet<&'a str>,
) -> Option<OffsetDateTime> {
    let mut earliest: Option<OffsetDateTime> = None;
    for task in workspace
        .delegated_tasks
        .values()
        .filter(|task| task.parent_thread == parent_id && !task.cancelled && !task.delivered)
    {
        if !visited.insert(task.child_thread.as_str()) {
            continue;
        }
        let Some(child) = workspace.threads.get(&task.child_thread) else {
            continue;
        };
        let started = child
            .local_runs()
            .last()
            .filter(|run| run.status.is_active())
            .map(|run| {
                run.started_at
                    .as_deref()
                    .and_then(|stamp| OffsetDateTime::parse(stamp, &Rfc3339).ok())
                    .or_else(|| OffsetDateTime::parse(&run.requested_at, &Rfc3339).ok())
                    .unwrap_or(now)
            })
            .or_else(|| active_delegated_started(workspace, &child.id, now, visited));
        if let Some(started) = started {
            earliest = Some(earliest.map_or(started, |current| current.min(started)));
        }
    }
    earliest
}
