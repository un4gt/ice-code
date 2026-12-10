use super::{Message, sidebar};
use crate::app::{
    i18n::{self, Locale},
    motion::{self, Presence, Spring, SpringParams},
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel, TypeScale},
};
use ice::orchestration::{Project, Thread, Workspace};
use iced::{
    Element, Fill, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    Icon,
    button::Size as ButtonSize,
    command,
    icon::lucide,
    input::input,
    kbd::kbd,
    primitive::{Layer, keys, layer::Animation, listbox},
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

#[derive(Clone, Default)]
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

#[derive(Clone)]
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

pub(super) struct Motion {
    find: Spring,
    palette: Presence,
    closing_find: Option<(String, usize)>,
    closing_palette: Option<Search>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            find: Spring::settled(0.0, SpringParams::SNAPPY),
            palette: Presence::closed(SpringParams::SNAPPY),
            closing_find: None,
            closing_palette: None,
        }
    }
}

impl Motion {
    pub(super) fn is_animating(&self) -> bool {
        self.find.is_active() || self.palette.is_animating()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        self.find.step(dt);
        if self.find.is_settled() && self.find.target() == 0.0 {
            self.closing_find = None;
        }
        self.palette.step(dt);
        if self.palette.is_dismissed() {
            self.closing_palette = None;
        }
    }

    pub(super) fn snap_closed(&mut self) {
        self.find.snap_to(0.0);
        self.palette.snap(false);
        self.closing_find = None;
        self.closing_palette = None;
    }

    pub(super) fn transition(
        &mut self,
        was_find: Option<(String, usize)>,
        was_palette: Option<Search>,
        animate_palette_close: bool,
        current: &Search,
    ) {
        let now_find = matches!(current, Search::Find { .. });
        let now_palette = current.is_palette();

        if now_find && was_find.is_none() {
            self.closing_find = None;
            self.find.animate_to(1.0);
        } else if !now_find && was_find.is_some() {
            if motion::is_enabled() {
                self.closing_find = was_find;
                self.find.animate_to(0.0);
            } else {
                self.closing_find = None;
                self.find.snap_to(0.0);
            }
        }

        if now_palette && was_palette.is_none() {
            self.closing_palette = None;
            self.palette.restart_open();
        } else if !now_palette && let Some(previous) = was_palette {
            if animate_palette_close && motion::is_enabled() {
                self.closing_palette = Some(previous);
                self.palette.hide();
            } else {
                self.closing_palette = None;
                self.palette.snap(false);
            }
        }
    }

    fn find_progress(&self, open: bool) -> f32 {
        let logical = if open { 1.0 } else { 0.0 };
        self.find.effective(logical).clamp(0.0, 1.0)
    }

    fn palette_progress(&self) -> f32 {
        self.palette.progress()
    }

    fn palette_mounted(&self) -> bool {
        self.palette.is_mounted()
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
        motion: &Motion,
        thread: Option<&Thread>,
        cs: Colors,
    ) -> Option<Element<'_, Message>> {
        let (open, query, index) = match self {
            Self::Find { query, index } => (true, query.as_str(), *index),
            _ => {
                let (query, index) = motion.closing_find.as_ref()?;
                if !motion.find.is_active() {
                    return None;
                }
                (false, query.as_str(), *index)
            }
        };
        let progress = motion.find_progress(open);
        if !open && progress <= 0.001 {
            return None;
        }
        let fade_alpha = if progress < 0.30 {
            (progress / 0.30).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let cs = cs.with_alpha(fade_alpha);
        let folded = query.trim().to_lowercase();
        let hits = thread
            .map(|t| matches(t, &folded).collect::<Vec<_>>())
            .unwrap_or_default();
        let current = hits.get(index);
        let pt = i18n::panels();
        let change = |event| Message::Search(event);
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
                .text_size(style::scaled(TypeScale::UI))
                .on_input(|q| Message::Search(Event::Query(q)))
                .on_submit(change(Event::Step(true)))
                .width(240),
            style::ui_text(counter)
                .size(style::scaled(TypeScale::CAPTION))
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
                        .size(style::scaled(TypeScale::CAPTION))
                        .color(cs.muted)
                        .wrapping(text::Wrapping::None),
                )
                .max_width(340.0)
                .clip(true),
            );
        }
        let surface = container(
            style::elevated_surface_alpha(
                body,
                cs.elevated,
                cs.border,
                Radius::MD,
                ShadowLevel::Floating,
                cs.dark,
                cs.opacity,
            )
            .padding([6, 10]),
        )
        .padding([6, 12]);
        Some(motion::collapse(progress, open, surface).fade(true).into())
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
        let open = self.search.is_palette();
        let active_search = if open {
            Some(&self.search)
        } else if self.search_motion.palette_mounted() {
            self.search_motion.closing_palette.as_ref()
        } else {
            None
        };
        let mounted = open || active_search.is_some();
        let progress = self.search_motion.palette_progress();
        let backdrop_alpha = motion::backdrop_alpha(progress, cs.dark);
        let cs = cs.with_alpha(motion::modal_opacity(progress, open));
        let panel: Element<'a, Message> = if let Some(search) = active_search
            && let Some((placeholder, query)) = search.palette_input()
        {
            let mut list = listbox::Listbox::new(command::highlight)
                .width(Fill)
                .highlight_first(true)
                .clear_on_leave(false)
                .key((placeholder, query));
            let mut empty = None;
            let files_mode = matches!(search, Search::Files(_));
            if let Search::Files(files) = search {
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
                            lucide::FILE.sized(14).color(cs.muted),
                            column![
                                text(name.to_owned()).size(TypeScale::UI).color(cs.text),
                                text(path.clone()).size(TypeScale::CAPTION).color(cs.muted)
                            ]
                            .spacing(2)
                        ]
                        .spacing(8)
                        .align_y(iced::Center);
                        list = list.item(
                            container(content).padding([5, 10]),
                            Some(Message::Search(Event::OpenFile(path.clone()))),
                        );
                    }
                }
            } else {
                type PaletteAction = (String, Option<String>, Icon, Option<&'static str>, Event);
                let choose = |action| Event::Choose(action);
                let mut actions: Vec<PaletteAction> = vec![
                    (
                        project.map_or_else(
                            || pt.action_new_thread.into(),
                            |p| locale.new_thread_in_project(&p.title),
                        ),
                        Some(project.map_or_else(
                            || alt.action_new_thread.into(),
                            |p| alt_locale.new_thread_in_project(&p.title),
                        )),
                        lucide::SQUARE_PEN,
                        Some("Ctrl+N"),
                        choose(sidebar::Message::NewThread),
                    ),
                    (
                        pt.action_go_to_file.into(),
                        Some(alt.action_go_to_file.into()),
                        lucide::FILE_SEARCH,
                        Some("Ctrl+P"),
                        Event::Files,
                    ),
                ];
                if self.thread.is_some() && !self.agents.active() {
                    actions.push((
                        pt.action_find_in_thread.into(),
                        Some(alt.action_find_in_thread.into()),
                        lucide::SEARCH,
                        Some("Ctrl+F"),
                        Event::Find,
                    ));
                }
                actions.extend([
                    (
                        pt.action_open_workspace.into(),
                        Some(alt.action_open_workspace.into()),
                        lucide::FOLDER_OPEN,
                        Some("Ctrl+O"),
                        choose(sidebar::Message::OpenFolder),
                    ),
                    (
                        pt.action_search_threads.into(),
                        Some(alt.action_search_threads.into()),
                        lucide::LIST_FILTER,
                        None,
                        choose(sidebar::Message::FocusSearch),
                    ),
                    (
                        locale.common().settings.into(),
                        Some(alt_locale.common().settings.into()),
                        lucide::SETTINGS,
                        Some("Ctrl+,"),
                        choose(sidebar::Message::Settings),
                    ),
                    (
                        locale.workbench().usage_title.into(),
                        Some(alt_locale.workbench().usage_title.into()),
                        lucide::BAR_CHART_2,
                        None,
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
                                    lucide::FOLDER,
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
                                    lucide::MESSAGE_SQUARE,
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
                        .filter(|(name, alias, _, _, _)| {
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
                    for (name, _, icon, shortcut, event) in items {
                        let row_content = row![
                            icon.sized(14).color(cs.muted),
                            text(name).size(TypeScale::UI).color(cs.text),
                            Space::new().width(Fill),
                            shortcut.map(kbd),
                        ]
                        .spacing(8)
                        .align_y(iced::Center);
                        list = list.item(
                            container(row_content).padding([6, 10]),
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
                container(text(empty).size(TypeScale::UI).color(cs.muted))
                    .center_x(Fill)
                    .padding(20)
                    .into()
            } else {
                container(iced::widget::scrollable(list.padding([4, 6])))
                    .max_height(list_height)
                    .into()
            };
            let input = row![
                lucide::SEARCH.sized(15).color(cs.muted),
                input(placeholder, query)
                    .chromeless(true)
                    .text_size(TypeScale::BODY)
                    .id("command-query")
                    .on_input(|q| Message::Search(Event::Query(q)))
                    .width(Fill)
            ]
            .spacing(8)
            .padding([10, 14])
            .align_y(iced::Center);
            let footer = style::surface(
                row![
                    kbd("↑"),
                    kbd("↓"),
                    text(pt.palette_navigate)
                        .size(TypeScale::CAPTION)
                        .color(cs.faint),
                    kbd("Enter"),
                    text(if files_mode {
                        pt.open_file
                    } else {
                        pt.palette_select
                    })
                    .size(TypeScale::CAPTION)
                    .color(cs.faint),
                    Space::new().width(Fill),
                    kbd("Esc"),
                    text(if files_mode {
                        locale.common().back
                    } else {
                        locale.common().close
                    })
                    .size(TypeScale::CAPTION)
                    .color(cs.faint)
                ]
                .spacing(6)
                .align_y(iced::Center)
                .padding([8, 14]),
                cs.surface_subtle,
                0.0,
            )
            .width(Fill);
            let panel = style::elevated_surface_alpha(
                listbox::region(column![
                    input,
                    style::hairline_h(cs.border_subtle, 0.0),
                    results,
                    style::hairline_h(cs.border_subtle, 0.0),
                    footer
                ]),
                cs.elevated,
                cs.border,
                Radius::XL,
                ShadowLevel::Modal,
                cs.dark,
                cs.opacity,
            )
            .id("command-dialog")
            .width((viewport.width - 32.0).clamp(1.0, 576.0))
            .clip(true);
            let panel = keys(panel, move |key, modifiers| {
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
                (key == &iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape)).then_some(
                    Message::Search(if files_mode {
                        Event::Back
                    } else {
                        Event::Close
                    }),
                )
            });
            motion::modal_reveal(progress, open, panel).into()
        } else {
            Space::new().into()
        };
        Layer::new(base, panel, mounted)
            .animation(Animation::None)
            .align_y(iced::Top)
            .padding(iced::Padding::ZERO.top(top))
            .on_dismiss(Message::Search(Event::Close))
            .backdrop_with(move |_| iced::Color::BLACK.scale_alpha(backdrop_alpha))
            .into()
    }
}

fn group_label<'a>(label: &str, cs: Colors) -> Element<'a, Message> {
    container(
        text(label.to_owned())
            .size(TypeScale::CAPTION)
            .font(shadcn_iced::font::semibold())
            .color(cs.faint),
    )
    .padding([6, 10])
    .into()
}
