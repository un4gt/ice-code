use super::{Message, sidebar};
use crate::app::{
    i18n::{self, Locale},
    style::{self, ButtonStyle, Colors},
};
use ice::orchestration::{Project, Thread, Workspace};
use iced::{
    Color, Element, Fill, Shadow, Task, Vector, border,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    button::Size as ButtonSize,
    command, dialog,
    icon::lucide,
    input::input,
    kbd::kbd,
    primitive::{Layer, keys, layer::Animation, listbox},
    separator::separator,
};
use std::sync::Arc;
use uuid::Uuid;

pub(super) use ice::orchestration::{MessageMatch as Hit, message_matches as matches};

#[derive(Clone, Debug)]
pub(in crate::app) enum Event {
    Find,
    Palette,
    Files,
    Back,
    Indexed(Uuid, Result<Arc<Vec<String>>, String>),
    OpenFile(String),
    Query(String),
    Step(bool),
    Close,
    Choose(sidebar::Message),
}

#[derive(Default)]
pub(super) enum Search {
    #[default]
    Closed,
    Find {
        query: String,
        index: usize,
    },
    Palette(String),
    Files(FilePicker),
}

pub(super) struct FilePicker {
    pub(super) request: Uuid,
    parent_query: String,
    query: String,
    index: Arc<Vec<String>>,
    matches: Vec<usize>,
    notice: Option<String>,
}

impl FilePicker {
    fn filter(&mut self) {
        let query = self
            .query
            .trim()
            .trim_start_matches(['@', '.', '/'])
            .replace(char::is_whitespace, "")
            .to_lowercase();
        let mut matches = Vec::new();
        for (index, path) in self.index.iter().enumerate() {
            let path = path.to_lowercase();
            let name = path.rsplit('/').next().unwrap_or(&path);
            let rank = if query.is_empty() || name == query {
                0
            } else if name.starts_with(&query) {
                1
            } else if name.contains(&query) {
                2
            } else if path.contains(&query) {
                3
            } else {
                let mut chars = path.chars();
                if !query.chars().all(|c| chars.any(|next| next == c)) {
                    continue;
                }
                4
            };
            matches.push((rank, path.len(), index));
        }
        if matches.len() > 200 {
            matches.select_nth_unstable(200);
            matches.truncate(200);
        }
        matches.sort_unstable();
        self.matches = matches.into_iter().map(|(_, _, index)| index).collect();
    }
}

impl Search {
    pub(super) fn palette_input(&self) -> Option<(&'static str, &str)> {
        let pt = i18n::panels();
        match self {
            Self::Palette(q) => Some((pt.palette_placeholder, q)),
            Self::Files(files) => Some((pt.files_placeholder, &files.query)),
            _ => None,
        }
    }

    pub(super) fn is_palette(&self) -> bool {
        self.palette_input().is_some()
    }

    pub(super) fn update(
        &mut self,
        event: Event,
        project: Option<&Project>,
        remote: bool,
        thread: Option<&Thread>,
    ) -> Task<Message> {
        let step = match &event {
            Event::Step(forward) => Some(*forward),
            _ => None,
        };
        match event {
            Event::Find => {
                if !matches!(self, Self::Find { .. }) {
                    *self = Self::Find {
                        query: String::new(),
                        index: 0,
                    };
                }
                return iced::widget::operation::focus("thread-find");
            }
            Event::Palette => {
                *self = Self::Palette(String::new());
            }
            Event::Files => {
                let request = Uuid::new_v4();
                let parent_query = match self {
                    Self::Palette(q) => std::mem::take(q),
                    _ => String::new(),
                };
                let pt = i18n::panels();
                let (notice, task) = match project {
                    None => (pt.files_open_project_notice, Task::none()),
                    Some(_) if remote => (pt.files_local_only_notice, Task::none()),
                    Some(project) => {
                        let root = thread
                            .and_then(|t| t.metadata.worktree_path.as_ref())
                            .unwrap_or(&project.root)
                            .clone();
                        let task = Task::perform(
                            crate::app::backend::blocking(move || {
                                let mut paths: Vec<_> =
                                    ice::workspace::project_file_paths(&root)?.collect();
                                paths.sort_unstable();
                                Ok(Arc::new(paths))
                            }),
                            move |result| Message::Search(Event::Indexed(request, result)),
                        );
                        (pt.files_indexing_notice, task)
                    }
                };
                *self = Self::Files(FilePicker {
                    request,
                    parent_query,
                    query: String::new(),
                    index: Arc::default(),
                    matches: Vec::new(),
                    notice: Some(notice.into()),
                });
                return task;
            }
            Event::Indexed(request, result) => {
                if let Self::Files(files) = self
                    && files.request == request
                {
                    match result {
                        Ok(index) => {
                            files.notice = None;
                            files.index = index;
                            files.filter();
                        }
                        Err(error) => files.notice = Some(error),
                    }
                }
                return Task::none();
            }
            Event::Back => {
                if let Self::Files(files) = self {
                    *self = Self::Palette(std::mem::take(&mut files.parent_query));
                    return iced::widget::operation::focus("command-query");
                }
            }
            Event::Close | Event::Choose(_) | Event::OpenFile(_) => *self = Self::Closed,
            Event::Query(value) => match self {
                Self::Find { query, index } => {
                    *query = value;
                    *index = 0;
                }
                Self::Palette(query) => {
                    *query = value;
                    return Task::none();
                }
                Self::Files(files) => {
                    files.query = value;
                    files.filter();
                    return Task::none();
                }
                Self::Closed => return Task::none(),
            },
            Event::Step(_) => {}
        }
        if let Self::Find { query, index } = self
            && let Some(thread) = thread
        {
            let query = query.trim().to_lowercase();
            let hits: Vec<_> = matches(thread, &query).collect();
            if !hits.is_empty() {
                *index = match step {
                    Some(true) => (*index + 1) % hits.len(),
                    Some(false) => (*index + hits.len() - 1) % hits.len(),
                    _ => 0,
                };
                return Task::done(Message::Transcript(super::transcript::Message::Jump(
                    hits[*index].message.clone(),
                )));
            }
        }
        Task::none()
    }

    pub(super) fn find_bar(
        &self,
        thread: Option<&Thread>,
        cs: Colors,
    ) -> Option<Element<'_, Message>> {
        let Self::Find { query, index } = self else {
            return None;
        };
        let folded = query.trim().to_lowercase();
        let hits = thread
            .map(|t| matches(t, &folded).collect::<Vec<_>>())
            .unwrap_or_default();
        let current = hits.get(*index);
        let pt = i18n::panels();
        let change = |event| Message::Search(event);
        let dark = style::is_dark(cs.surface_overlay);
        let counter = format!(
            "{} / {}",
            if current.is_some() { index + 1 } else { 0 },
            hits.len()
        );
        let divider = container(Space::new().width(1).height(14))
            .style(move |_| container::Style::default().background(cs.line));
        let step_button = |icon, label, event| {
            ice_ui::tooltip::tooltip(
                style::icon_control(icon, ButtonStyle::Quiet, event).size(ButtonSize::IconXs),
                label,
            )
        };
        let bar = row![
            lucide::SEARCH.sized(13).color(cs.muted),
            input(pt.find_placeholder, query)
                .id("thread-find")
                .chromeless(true)
                .padding([0, 0])
                .text_size(style::text_size())
                .on_input(|q| Message::Search(Event::Query(q)))
                .on_submit(change(Event::Step(true)))
                .width(210),
            style::ui_text(counter)
                .size(style::scaled(11.0))
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
            divider,
            row![
                step_button(
                    lucide::CHEVRON_UP,
                    pt.find_previous,
                    current.map(|_| change(Event::Step(false))),
                ),
                step_button(
                    lucide::CHEVRON_DOWN,
                    pt.find_next,
                    current.map(|_| change(Event::Step(true))),
                ),
                step_button(lucide::X, pt.find_close, Some(change(Event::Close))),
            ]
            .spacing(2)
            .align_y(iced::Center),
        ]
        .align_y(iced::Center)
        .spacing(8)
        .height(28);
        let mut body = column![bar].spacing(6);
        if let Some(hit) = current {
            body = body.push(
                container(
                    style::ui_text(hit.snippet.clone())
                        .size(style::scaled(11.0))
                        .color(cs.muted)
                        .wrapping(text::Wrapping::None),
                )
                .max_width(340.0)
                .clip(true),
            );
        }
        Some(
            container(body)
                .padding([6, 10])
                .style(move |_| container::Style {
                    background: Some(cs.surface_overlay.into()),
                    border: border::rounded(9.0).width(1).color(cs.line),
                    shadow: Shadow {
                        color: Color::BLACK.scale_alpha(if dark { 0.36 } else { 0.12 }),
                        offset: Vector::new(0.0, 4.0),
                        blur_radius: 14.0,
                    },
                    ..Default::default()
                })
                .into(),
        )
    }
}

impl super::Workbench {
    pub(super) fn palette<'a>(
        &self,
        base: Element<'a, Message>,
        ws: &Workspace,
        viewport: iced::Size,
        cs: Colors,
        bindings: &'a crate::app::settings::keybindings::Keybindings,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let alt_locale = match locale {
            Locale::En => Locale::ZhCn,
            Locale::ZhCn => Locale::En,
        };
        let alt = alt_locale.panels();
        let project = self.project.as_ref();
        let top = if viewport.width >= 640.0 {
            viewport.height * 0.1
        } else {
            viewport.height * 0.04
        };
        let top = top.max(crate::app::titlebar::HEIGHT + 8.0);
        let panel: Element<'a, Message> =
            if let Some((placeholder, query)) = self.search.palette_input() {
                let mut list = listbox::Listbox::new(command::highlight)
                    .width(Fill)
                    .highlight_first(true)
                    .clear_on_leave(false)
                    .key((placeholder, query));
                let mut empty = None;
                let files_mode = matches!(self.search, Search::Files(_));
                if let Search::Files(files) = &self.search {
                    if files.matches.is_empty() {
                        empty = Some(files.notice.clone().unwrap_or_else(|| {
                            if query.trim().is_empty() {
                                pt.files_none_found
                            } else {
                                pt.files_no_matches
                            }
                            .into()
                        }));
                    } else {
                        if let Some(project) = project {
                            list = list.push(group_label(&project.title, cs));
                        }
                        for &index in &files.matches {
                            let path = &files.index[index];
                            let name = path.rsplit('/').next().unwrap_or(path);
                            let content = row![
                                lucide::FILE.sized(14),
                                column![
                                    text(name.to_owned()).size(13),
                                    text(path.clone()).size(11).color(cs.muted)
                                ]
                                .spacing(2)
                            ]
                            .spacing(8)
                            .align_y(iced::Center);
                            list = list.item(
                                container(content).padding([4, 8]),
                                Some(Message::Search(Event::OpenFile(path.clone()))),
                            );
                        }
                    }
                } else {
                    let choose = |action| Event::Choose(action);
                    let mut actions = vec![
                        (
                            project.map_or_else(
                                || pt.action_new_thread.into(),
                                |p| locale.new_thread_in_project(&p.title),
                            ),
                            Some(project.map_or_else(
                                || alt.action_new_thread.into(),
                                |p| alt_locale.new_thread_in_project(&p.title),
                            )),
                            choose(sidebar::Message::NewThread),
                        ),
                        (
                            pt.action_go_to_file.into(),
                            Some(alt.action_go_to_file.into()),
                            Event::Files,
                        ),
                    ];
                    if self.thread.is_some() && !self.agents.active() {
                        actions.push((
                            pt.action_find_in_thread.into(),
                            Some(alt.action_find_in_thread.into()),
                            Event::Find,
                        ));
                    }
                    actions.extend([
                        (
                            pt.action_open_workspace.into(),
                            Some(alt.action_open_workspace.into()),
                            choose(sidebar::Message::OpenFolder),
                        ),
                        (
                            pt.action_search_threads.into(),
                            Some(alt.action_search_threads.into()),
                            choose(sidebar::Message::FocusSearch),
                        ),
                        (
                            locale.common().settings.into(),
                            Some(alt_locale.common().settings.into()),
                            choose(sidebar::Message::Settings),
                        ),
                        (
                            locale.workbench().usage_title.into(),
                            Some(alt_locale.workbench().usage_title.into()),
                            choose(sidebar::Message::Usage),
                        ),
                    ]);
                    let groups = [
                        (pt.palette_group_actions, actions),
                        (
                            pt.palette_group_projects,
                            ws.projects
                                .values()
                                .map(|p| {
                                    (
                                        p.title.clone(),
                                        None,
                                        choose(sidebar::Message::Project(p.id.clone())),
                                    )
                                })
                                .collect(),
                        ),
                        (
                            pt.palette_group_threads,
                            ws.threads
                                .values()
                                .filter(|t| !t.is_side_chat() && !t.is_subagent())
                                .map(|t| {
                                    (
                                        t.title.clone(),
                                        None,
                                        choose(sidebar::Message::Thread(t.id.clone())),
                                    )
                                })
                                .collect(),
                        ),
                    ];
                    let query = query.trim().to_lowercase();
                    let mut any = false;
                    for (group, items) in groups {
                        let mut items = items
                            .into_iter()
                            .filter(|(name, alias, _)| {
                                name.to_lowercase().contains(&query)
                                    || alias
                                        .as_deref()
                                        .is_some_and(|other| other.to_lowercase().contains(&query))
                            })
                            .peekable();
                        if items.peek().is_none() {
                            continue;
                        }
                        any = true;
                        list = list.push(group_label(group, cs));
                        for (name, _, event) in items {
                            list = list.item(
                                container(text(name).size(13)).padding([6, 8]),
                                Some(Message::Search(event)),
                            );
                        }
                    }
                    if !any {
                        empty = Some(pt.palette_no_results.into());
                    }
                }
                let list_height = (viewport.height - top - 110.0).clamp(40.0, 324.0);
                let results: Element<'a, Message> = if let Some(empty) = empty {
                    container(text(empty).size(13).color(cs.muted))
                        .center_x(Fill)
                        .padding(20)
                        .into()
                } else {
                    container(crate::app::scrolling::smooth(iced::widget::scrollable(
                        list.padding([0, 6]),
                    )))
                    .max_height(list_height)
                    .into()
                };
                let input = row![
                    lucide::SEARCH.sized(15).color(cs.muted),
                    input(placeholder, query)
                        .chromeless(true)
                        .id("command-query")
                        .on_input(|q| Message::Search(Event::Query(q)))
                        .width(Fill)
                ]
                .spacing(6)
                .padding([6, 14])
                .align_y(iced::Center);
                let footer = row![
                    kbd("↑"),
                    kbd("↓"),
                    text(pt.palette_navigate).size(12),
                    kbd("Enter"),
                    text(if files_mode {
                        pt.open_file
                    } else {
                        pt.palette_select
                    })
                    .size(12),
                    kbd("Esc"),
                    text(if files_mode {
                        locale.common().back
                    } else {
                        locale.common().close
                    })
                    .size(12)
                ]
                .spacing(5)
                .align_y(iced::Center)
                .padding([7, 14]);
                let panel = container(listbox::region(column![
                    input,
                    results,
                    separator(),
                    footer
                ]))
                .id("command-dialog")
                .width((viewport.width - 32.0).clamp(1.0, 576.0))
                .clip(true)
                .style(dialog::panel);
                keys(panel, move |key, modifiers| {
                    if matches!(
                        bindings.shortcut(key, modifiers),
                        Some(crate::app::windows::Shortcut::FilePicker)
                    ) {
                        return Some(Message::Search(if files_mode {
                            Event::Close
                        } else {
                            Event::Files
                        }));
                    }
                    (key == &iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape))
                        .then_some(Message::Search(if files_mode {
                            Event::Back
                        } else {
                            Event::Close
                        }))
                })
                .into()
            } else {
                Space::new().into()
            };
        Layer::new(base, panel, self.search.is_palette())
            .animation(Animation::None)
            .align_y(iced::Top)
            .padding(iced::Padding::ZERO.top(top))
            .on_dismiss(Message::Search(Event::Close))
            .backdrop_with(dialog::backdrop)
            .into()
    }
}

fn group_label<'a>(label: &str, cs: Colors) -> Element<'a, Message> {
    container(text(label.to_owned()).size(12).color(cs.muted))
        .padding([5, 8])
        .into()
}
