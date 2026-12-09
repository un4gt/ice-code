use std::path::{Path, PathBuf};

use ice::{
    orchestration::Project,
    workspace::{self, DirectoryListing},
};
use ice_code_server::local::Session;
use iced::{
    Center, Element, Fill, Padding, Size as Viewport, Task,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, operation, row, text},
};
use shadcn_iced::{
    Icon,
    button::Size as ButtonSize,
    command, dialog,
    icon::lucide,
    input::input,
    kbd::kbd,
    primitive::{Layer, keys, layer::Animation, listbox},
    separator::separator,
};
use uuid::Uuid;

use crate::app::{
    backend, i18n, scrolling,
    style::{self, ButtonStyle, Colors},
    titlebar,
};

mod paths;

const INPUT: &str = "project-picker-input";

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    ChooseSource(Source),
    Edit(String),
    Enter(PathBuf),
    TabComplete,
    ToggleParentBrowse,
    PickNativeFolder,
    NativeFolderPicked(Result<Option<PathBuf>, String>),
    Listed {
        request: String,
        result: Result<Option<DirectoryListing>, String>,
    },
    Prepared {
        request: Uuid,
        result: Result<Box<Project>, String>,
    },
    Submit,
    Back,
    Cancel,
}

pub(super) enum Action {
    None,
    Task(Task<Message>),
    Open { path: PathBuf, create: bool },
    Prepared(Box<Project>),
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Source {
    Local,
    New,
    Clone,
    Github,
}

#[derive(Clone, Debug)]
enum Step {
    Sources {
        query: String,
    },
    LocalFolder,
    NewProject {
        name: String,
        parent: String,
        picking_parent: bool,
    },
    CloneRepo {
        github: bool,
        input: String,
    },
    CloneDestination {
        github: bool,
        repository_label: String,
        remote_url: String,
        repo_name: String,
    },
}

pub(super) struct Picker {
    step: Step,
    from_sources: bool,
    base_dir: String,
    browse_input: String,
    browsed_directory: String,
    browse_generation: u64,
    cwd: PathBuf,
    server: Option<crate::app::settings::providers::remote::Remote>,
    listing: Option<DirectoryListing>,
    loading_listing: bool,
    picking_native: bool,
    error: Option<String>,
    preparing: Option<Uuid>,
}

impl Picker {
    pub(super) fn sources(base_dir: Option<&str>, cwd: PathBuf) -> (Self, Task<Message>) {
        let base_dir = paths::initial_query(base_dir, false);
        let state = Self::new_state(
            Step::Sources {
                query: String::new(),
            },
            false,
            base_dir,
            cwd,
            None,
        );
        (state, focus_input())
    }

    pub(super) fn with_source(
        base_dir: Option<&str>,
        cwd: PathBuf,
        source: Source,
    ) -> (Self, Task<Message>) {
        let base_dir = paths::initial_query(base_dir, false);
        let mut state = Self::new_state(
            Step::Sources {
                query: String::new(),
            },
            false,
            base_dir,
            cwd,
            None,
        );
        let task = state.enter_source(source, false);
        (state, task)
    }

    pub(super) fn remote(
        server: crate::app::settings::providers::remote::Remote,
    ) -> (Self, Task<Message>) {
        let base_dir = paths::initial_query(None, true);
        let mut state = Self::new_state(
            Step::LocalFolder,
            false,
            base_dir.clone(),
            PathBuf::new(),
            Some(server),
        );
        state.browse_input = base_dir;
        let task = Task::batch([state.sync_browse(), focus_input_at_end()]);
        (state, task)
    }

    fn new_state(
        step: Step,
        from_sources: bool,
        base_dir: String,
        cwd: PathBuf,
        server: Option<crate::app::settings::providers::remote::Remote>,
    ) -> Self {
        Self {
            step,
            from_sources,
            base_dir,
            browse_input: String::new(),
            browsed_directory: String::new(),
            browse_generation: 0,
            cwd,
            server,
            listing: None,
            loading_listing: false,
            picking_native: false,
            error: None,
            preparing: None,
        }
    }

    fn enter_source(&mut self, source: Source, from_sources: bool) -> Task<Message> {
        self.from_sources = from_sources;
        self.error = None;
        match source {
            Source::Local => {
                self.step = Step::LocalFolder;
                self.browse_input = self.base_dir.clone();
                self.browsed_directory.clear();
                self.listing = None;
                self.browse_generation = self.browse_generation.wrapping_add(1);
                Task::batch([self.sync_browse(), focus_input_at_end()])
            }
            Source::New => {
                self.step = Step::NewProject {
                    name: String::new(),
                    parent: self.base_dir.clone(),
                    picking_parent: false,
                };
                focus_input()
            }
            Source::Clone => {
                self.step = Step::CloneRepo {
                    github: false,
                    input: String::new(),
                };
                focus_input()
            }
            Source::Github => {
                self.step = Step::CloneRepo {
                    github: true,
                    input: String::new(),
                };
                focus_input()
            }
        }
    }

    pub(super) fn is_busy(&self) -> bool {
        self.preparing.is_some()
    }

    fn can_go_back(&self) -> bool {
        match &self.step {
            Step::Sources { .. } => false,
            Step::NewProject {
                picking_parent: true,
                ..
            }
            | Step::CloneDestination { .. } => true,
            _ => self.from_sources && self.server.is_none(),
        }
    }

    fn is_browsing(&self) -> bool {
        matches!(
            self.step,
            Step::LocalFolder
                | Step::CloneDestination { .. }
                | Step::NewProject {
                    picking_parent: true,
                    ..
                }
        )
    }

    fn pinned_leaf(&self) -> Option<&str> {
        match &self.step {
            Step::CloneDestination { repo_name, .. } if !repo_name.is_empty() => {
                Some(repo_name.as_str())
            }
            _ => None,
        }
    }

    fn sync_browse(&mut self) -> Task<Message> {
        if self.browse_input.trim().is_empty() {
            self.browsed_directory.clear();
            self.listing = None;
            self.loading_listing = false;
            return Task::none();
        }
        let parsed = paths::parse_browse_path(&self.browse_input);
        let request = if parsed.directory.is_empty() {
            ".".to_owned()
        } else {
            parsed.directory
        };
        if request == self.browsed_directory && (self.listing.is_some() || self.loading_listing) {
            return Task::none();
        }
        self.browsed_directory = request.clone();
        self.listing = None;
        self.loading_listing = true;
        let (path, cwd) = (request.clone(), self.cwd.clone());
        if let Some(remote) = self.server.clone() {
            return Task::perform(
                async move {
                    remote
                        .browse(&path)
                        .await
                        .map(Some)
                        .map_err(|e| e.to_string())
                },
                move |result| Message::Listed { request, result },
            );
        }
        Task::perform(
            backend::blocking(move || match workspace::browse(&path, &cwd) {
                Ok(listing) => Ok(Some(listing)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }),
            move |result| Message::Listed { request, result },
        )
    }

    fn resolved_browse_target(&self) -> (String, bool) {
        let parsed = paths::parse_browse_path(&self.browse_input);
        let (_, exact) = self.listing.as_ref().map_or((Vec::new(), None), |listing| {
            paths::filter_entries(&listing.directories, &parsed.filter, self.pinned_leaf())
        });
        let target = if parsed.has_trailing_separator {
            self.listing
                .as_ref()
                .map(|listing| listing.parent.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.browse_input.trim().to_owned())
        } else if let Some(exact) = exact {
            exact.to_string_lossy().into_owned()
        } else {
            self.browse_input.trim().to_owned()
        };
        let will_create = !self.loading_listing
            && self.error.is_none()
            && !self.browse_input.trim().is_empty()
            && if parsed.has_trailing_separator {
                self.listing.is_none()
            } else {
                exact.is_none()
            };
        (target, will_create)
    }

    fn prepare_git(
        &mut self,
        parent: PathBuf,
        name: String,
        remote: Option<String>,
        session: Option<&Session>,
    ) -> Action {
        let Some(session) = session.cloned() else {
            self.error = Some(i18n::panels().picker_service_unavailable.to_owned());
            return Action::None;
        };
        let cwd = self.cwd.clone();
        let request = Uuid::new_v4();
        self.error = None;
        self.preparing = Some(request);
        Action::Task(Task::perform(
            backend::blocking(move || {
                session
                    .create_git_project(&parent, &cwd, &name, remote.as_deref())
                    .map(Box::new)
            }),
            move |result| Message::Prepared { request, result },
        ))
    }

    fn start_remote_open(&mut self, path: String) -> Action {
        let Some(remote) = self.server.clone() else {
            return Action::None;
        };
        let request = Uuid::new_v4();
        self.error = None;
        self.preparing = Some(request);
        Action::Task(Task::perform(
            async move {
                remote
                    .open_project(&path)
                    .await
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            },
            move |result| Message::Prepared { request, result },
        ))
    }

    fn go_back(&mut self) -> Task<Message> {
        self.error = None;
        match std::mem::replace(
            &mut self.step,
            Step::Sources {
                query: String::new(),
            },
        ) {
            Step::NewProject {
                name,
                parent,
                picking_parent: true,
            } => {
                self.step = Step::NewProject {
                    name,
                    parent,
                    picking_parent: false,
                };
                focus_input_at_end()
            }
            Step::CloneDestination {
                github,
                repository_label,
                ..
            } => {
                self.step = Step::CloneRepo {
                    github,
                    input: repository_label,
                };
                focus_input_at_end()
            }
            _ => {
                self.step = Step::Sources {
                    query: String::new(),
                };
                self.from_sources = false;
                focus_input()
            }
        }
    }

    fn current_input_value(&self) -> &str {
        match &self.step {
            Step::Sources { query } => query,
            Step::LocalFolder
            | Step::CloneDestination { .. }
            | Step::NewProject {
                picking_parent: true,
                ..
            } => &self.browse_input,
            Step::NewProject { name, .. } => name,
            Step::CloneRepo { input, .. } => input,
        }
    }

    pub(super) fn update(&mut self, message: Message, session: Option<&Session>) -> Action {
        match message {
            Message::Prepared { request, result } => {
                if self.preparing == Some(request) {
                    self.preparing = None;
                    match result {
                        Ok(project) => return Action::Prepared(project),
                        Err(error) => self.error = Some(error),
                    }
                }
            }
            _ if self.preparing.is_some() => {}
            Message::ChooseSource(source) => {
                return Action::Task(self.enter_source(source, true));
            }
            Message::Back => {
                if self.can_go_back() {
                    return Action::Task(self.go_back());
                }
            }
            Message::Cancel => return Action::Cancel,
            Message::Edit(value) => {
                self.error = None;
                match &mut self.step {
                    Step::Sources { query } => *query = value,
                    Step::NewProject {
                        name,
                        picking_parent: false,
                        ..
                    } => *name = value,
                    Step::CloneRepo { input, .. } => *input = value,
                    Step::LocalFolder
                    | Step::CloneDestination { .. }
                    | Step::NewProject {
                        picking_parent: true,
                        ..
                    } => {
                        self.browse_input = paths::clean_pasted_path(&value);
                        return Action::Task(self.sync_browse());
                    }
                }
            }
            Message::Enter(path) => {
                self.error = None;
                let entered = if self.server.is_some() {
                    format!("{}/", path.to_string_lossy().trim_end_matches(['/', '\\']))
                } else {
                    paths::directory_input(&path)
                };
                self.browse_input = match &self.step {
                    Step::CloneDestination { repo_name, .. } if !repo_name.is_empty() => {
                        paths::clone_destination_for_folder(&entered, repo_name)
                    }
                    _ => entered,
                };
                self.browse_generation = self.browse_generation.wrapping_add(1);
                return Action::Task(Task::batch([self.sync_browse(), focus_input_at_end()]));
            }
            Message::TabComplete => {
                if !self.is_browsing() {
                    return Action::None;
                }
                let parsed = paths::parse_browse_path(&self.browse_input);
                let Some(listing) = &self.listing else {
                    return Action::None;
                };
                let (visible, _) =
                    paths::filter_entries(&listing.directories, &parsed.filter, self.pinned_leaf());
                let Some(completion) = paths::tab_complete(&visible, &parsed.filter) else {
                    return Action::None;
                };
                match completion {
                    paths::TabCompletion::Enter(name) => {
                        let entered = paths::append_segment(&parsed.directory, &name, true);
                        self.browse_input = match &self.step {
                            Step::CloneDestination { repo_name, .. } if !repo_name.is_empty() => {
                                paths::clone_destination_for_folder(&entered, repo_name)
                            }
                            _ => entered,
                        };
                        self.browse_generation = self.browse_generation.wrapping_add(1);
                        return Action::Task(Task::batch([
                            self.sync_browse(),
                            focus_input_at_end(),
                        ]));
                    }
                    paths::TabCompletion::Extend(prefix) => {
                        if self.pinned_leaf().is_none() {
                            self.browse_input =
                                paths::append_segment(&parsed.directory, &prefix, false);
                            return Action::Task(focus_input_at_end());
                        }
                    }
                }
            }
            Message::ToggleParentBrowse => {
                if let Step::NewProject {
                    parent,
                    picking_parent,
                    ..
                } = &mut self.step
                {
                    self.error = None;
                    *picking_parent = true;
                    self.browse_input = paths::ensure_trailing_separator(parent);
                    self.browsed_directory.clear();
                    self.listing = None;
                    self.browse_generation = self.browse_generation.wrapping_add(1);
                    return Action::Task(Task::batch([self.sync_browse(), focus_input_at_end()]));
                }
            }
            Message::PickNativeFolder if self.server.is_none() && !self.picking_native => {
                self.picking_native = true;
                let title = i18n::workbench().add_project;
                let initial = self.native_picker_initial_dir();
                return Action::Task(Task::perform(
                    backend::blocking(move || {
                        let mut dialog = rfd::FileDialog::new().set_title(title);
                        if let Some(dir) = initial {
                            dialog = dialog.set_directory(dir);
                        }
                        Ok(dialog.pick_folder())
                    }),
                    Message::NativeFolderPicked,
                ));
            }
            Message::PickNativeFolder => {}
            Message::NativeFolderPicked(result) => {
                self.picking_native = false;
                match result {
                    Ok(Some(path)) => match &mut self.step {
                        Step::LocalFolder => {
                            return Action::Open {
                                path,
                                create: false,
                            };
                        }
                        Step::NewProject {
                            parent,
                            picking_parent,
                            ..
                        } => {
                            *parent = paths::directory_input(&path);
                            *picking_parent = false;
                            return Action::Task(focus_input_at_end());
                        }
                        Step::CloneDestination { repo_name, .. } => {
                            let dir = paths::directory_input(&path);
                            self.browse_input =
                                paths::clone_destination_for_folder(&dir, repo_name);
                            self.browse_generation = self.browse_generation.wrapping_add(1);
                            return Action::Task(Task::batch([
                                self.sync_browse(),
                                focus_input_at_end(),
                            ]));
                        }
                        _ => {}
                    },
                    Ok(None) => return Action::Task(focus_input()),
                    Err(error) => self.error = Some(error),
                }
            }
            Message::Listed { request, result } if request == self.browsed_directory => {
                self.loading_listing = false;
                match result {
                    Ok(listing) => {
                        self.listing = listing;
                        self.error = None;
                    }
                    Err(error) => {
                        self.listing = None;
                        self.error = Some(error);
                    }
                }
            }
            Message::Listed { .. } => {}
            Message::Submit => return self.submit(session),
        }
        Action::None
    }

    fn native_picker_initial_dir(&self) -> Option<PathBuf> {
        let candidate = match &self.step {
            Step::NewProject {
                parent,
                picking_parent: false,
                ..
            } => parent.as_str(),
            _ => {
                if let Some(listing) = &self.listing {
                    return listing.parent.is_dir().then(|| listing.parent.clone());
                }
                self.browse_input.as_str()
            }
        };
        let parsed = paths::parse_browse_path(candidate);
        let probe = if parsed.directory.is_empty() {
            candidate
        } else {
            parsed.directory.as_str()
        };
        ice::runtime::resolve_path(Path::new(probe))
            .ok()
            .filter(|dir| dir.is_dir())
    }

    fn submit(&mut self, session: Option<&Session>) -> Action {
        let pt = i18n::panels();
        match &self.step {
            Step::Sources { .. } => Action::None,
            Step::LocalFolder => {
                let (target, will_create) = self.resolved_browse_target();
                if target.trim().is_empty() {
                    return Action::None;
                }
                if self.server.is_some() {
                    return self.start_remote_open(target);
                }
                Action::Open {
                    path: PathBuf::from(target),
                    create: will_create,
                }
            }
            Step::NewProject {
                name,
                parent,
                picking_parent: false,
            } => {
                let folder = paths::sanitize_project_folder_name(name);
                if folder.is_empty() {
                    return Action::None;
                }
                self.prepare_git(PathBuf::from(parent.trim()), folder, None, session)
            }
            Step::NewProject {
                name,
                picking_parent: true,
                ..
            } => {
                let (target, _) = self.resolved_browse_target();
                if target.trim().is_empty() {
                    return Action::None;
                }
                let next_parent = paths::ensure_trailing_separator(&target);
                let name = name.clone();
                self.step = Step::NewProject {
                    name,
                    parent: next_parent,
                    picking_parent: false,
                };
                self.error = None;
                Action::Task(focus_input_at_end())
            }
            Step::CloneRepo { github, input } => {
                let github = *github;
                let label = input.trim().to_owned();
                match paths::normalize_clone_url(&label, github) {
                    Ok(remote_url) => {
                        let repo_name = paths::infer_repo_folder_name(&remote_url);
                        let destination =
                            paths::clone_destination_for_folder(&self.base_dir, &repo_name);
                        self.step = Step::CloneDestination {
                            github,
                            repository_label: label,
                            remote_url,
                            repo_name,
                        };
                        self.browse_input = destination;
                        self.browsed_directory.clear();
                        self.listing = None;
                        self.error = None;
                        self.browse_generation = self.browse_generation.wrapping_add(1);
                        Action::Task(Task::batch([self.sync_browse(), focus_input_at_end()]))
                    }
                    Err(paths::CloneUrlError::IncompleteGithubRepo) => {
                        self.error = Some(pt.picker_incomplete_github_repo.to_owned());
                        Action::None
                    }
                    Err(paths::CloneUrlError::Empty) => Action::None,
                }
            }
            Step::CloneDestination { remote_url, .. } => {
                let remote_url = remote_url.clone();
                let target = self.browse_input.trim().to_owned();
                let Some((parent, leaf)) = paths::split_parent_and_leaf(&target) else {
                    self.error = Some(pt.picker_invalid_destination.to_owned());
                    return Action::None;
                };
                self.prepare_git(parent, leaf, Some(remote_url), session)
            }
        }
    }

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, super::Message>,
        viewport: Viewport,
        cs: Colors,
    ) -> Element<'a, super::Message> {
        let top = if viewport.width >= 640.0 {
            viewport.height * 0.1
        } else {
            viewport.height * 0.04
        };
        let top = top.max(titlebar::HEIGHT + 8.0);
        let panel = self
            .view_panel(viewport, top, cs)
            .map(super::Message::Picker);
        Layer::new(base, panel, true)
            .animation(Animation::None)
            .align_y(iced::Top)
            .padding(Padding::ZERO.top(top))
            .on_dismiss(super::Message::Picker(Message::Cancel))
            .backdrop_with(dialog::backdrop)
            .into()
    }

    fn view_panel<'a>(&'a self, viewport: Viewport, top: f32, cs: Colors) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let common = locale.common();
        let busy = self.preparing.is_some();
        let can_back = self.can_go_back();
        let mod_enter = if cfg!(target_os = "macos") {
            "⌘ Enter"
        } else {
            "Ctrl Enter"
        };

        let leading: Element<'a, Message> = if can_back {
            style::icon_control(
                lucide::ARROW_LEFT,
                ButtonStyle::Quiet,
                (!busy).then_some(Message::Back),
            )
            .size(ButtonSize::IconXs)
            .into()
        } else {
            let icon = match &self.step {
                Step::Sources { .. } => lucide::SEARCH,
                Step::LocalFolder => lucide::FOLDER_PLUS,
                Step::NewProject { .. } => lucide::FOLDER_GIT_2,
                Step::CloneRepo { github: true, .. }
                | Step::CloneDestination { github: true, .. } => lucide::GIT_BRANCH,
                Step::CloneRepo { .. } | Step::CloneDestination { .. } => lucide::LINK,
            };
            container(icon.sized(15).color(cs.muted)).center(24).into()
        };

        let placeholder = match &self.step {
            Step::Sources { .. } => pt.picker_search_sources,
            Step::LocalFolder
            | Step::CloneDestination { .. }
            | Step::NewProject {
                picking_parent: true,
                ..
            } => pt.picker_path_placeholder,
            Step::NewProject { .. } => pt.picker_project_name,
            Step::CloneRepo { github: true, .. } => pt.picker_github_placeholder,
            Step::CloneRepo { github: false, .. } => pt.picker_git_url_placeholder,
        };

        let list_height = (viewport.height - top - 140.0).clamp(120.0, 340.0);
        let (body, has_listbox_items) = self.view_body(list_height, busy, cs);

        let value = self.current_input_value();
        let mut field = input(placeholder, value)
            .chromeless(true)
            .id(INPUT)
            .text_size(style::scaled(13.5))
            .width(Fill);
        if !busy {
            field = field.on_input(Message::Edit);
            if !has_listbox_items {
                field = field.on_submit(Message::Submit);
            }
        }

        let submit_button = self.header_submit_button(busy, mod_enter, cs);
        let mut input_bar = row![leading, field]
            .spacing(8)
            .padding([8, 12])
            .align_y(Center);
        if let Some(button) = submit_button {
            input_bar = input_bar.push(button);
        }

        let mut footer_hints = row![].spacing(6).align_y(Center);
        if has_listbox_items {
            footer_hints = footer_hints
                .push(kbd("↑"))
                .push(kbd("↓"))
                .push(
                    style::ui_text(pt.palette_navigate)
                        .size(style::scaled(11.5))
                        .color(cs.muted),
                )
                .push(Space::new().width(4))
                .push(kbd("Enter"))
                .push(
                    style::ui_text(pt.palette_select)
                        .size(style::scaled(11.5))
                        .color(cs.muted),
                );
        } else {
            let enter_label = match &self.step {
                Step::NewProject { .. } => pt.picker_create_action,
                Step::CloneRepo { .. } => pt.picker_continue_action,
                _ => pt.palette_select,
            };
            footer_hints = footer_hints.push(kbd("Enter")).push(
                style::ui_text(enter_label)
                    .size(style::scaled(11.5))
                    .color(cs.muted),
            );
        }
        if self.is_browsing() {
            footer_hints = footer_hints
                .push(Space::new().width(4))
                .push(kbd("Tab"))
                .push(
                    style::ui_text(pt.picker_tab_complete)
                        .size(style::scaled(11.5))
                        .color(cs.muted),
                );
        }
        if can_back {
            footer_hints = footer_hints
                .push(Space::new().width(4))
                .push(kbd("Backspace"))
                .push(
                    style::ui_text(common.back)
                        .size(style::scaled(11.5))
                        .color(cs.muted),
                );
        }
        footer_hints = footer_hints
            .push(Space::new().width(4))
            .push(kbd("Esc"))
            .push(
                style::ui_text(common.close)
                    .size(style::scaled(11.5))
                    .color(cs.muted),
            );

        let show_file_manager = self.server.is_none()
            && !matches!(self.step, Step::Sources { .. } | Step::CloneRepo { .. });
        let mut footer = row![footer_hints, Space::new().width(Fill)]
            .spacing(8)
            .align_y(Center)
            .padding([8, 12]);
        if show_file_manager {
            footer = footer.push(
                style::control(pt.picker_open_in_file_manager, ButtonStyle::Quiet)
                    .size(ButtonSize::Xs)
                    .on_press_maybe(
                        (!busy && !self.picking_native).then_some(Message::PickNativeFolder),
                    ),
            );
        }

        let panel = container(listbox::region(column![
            input_bar,
            separator(),
            body,
            separator(),
            footer,
        ]))
        .id("project-picker-dialog")
        .width((viewport.width - 32.0).clamp(1.0, 576.0))
        .clip(true)
        .style(dialog::panel);

        let is_browsing = self.is_browsing();
        let query_empty = value.is_empty();
        keys(panel, move |key, modifiers| {
            if busy {
                return None;
            }
            if matches!(key, Key::Named(Named::Escape)) {
                return Some(Message::Cancel);
            }
            if matches!(key, Key::Named(Named::Enter)) && modifiers.command() {
                return Some(Message::Submit);
            }
            if matches!(key, Key::Named(Named::Tab)) && is_browsing && modifiers.is_empty() {
                return Some(Message::TabComplete);
            }
            if matches!(key, Key::Named(Named::Backspace))
                && modifiers.is_empty()
                && can_back
                && query_empty
            {
                return Some(Message::Back);
            }
            None
        })
        .into()
    }

    fn header_submit_button<'a>(
        &self,
        busy: bool,
        mod_enter: &'static str,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let pt = i18n::panels();
        let (label, shortcut, enabled): (&'static str, &'static str, bool) = match &self.step {
            Step::Sources { .. } => return None,
            Step::LocalFolder => {
                let (target, will_create) = self.resolved_browse_target();
                let label = if busy {
                    pt.picker_creating
                } else if will_create && self.server.is_none() {
                    pt.picker_create_and_add_action
                } else {
                    pt.picker_add_action
                };
                (label, mod_enter, !busy && !target.trim().is_empty())
            }
            Step::NewProject {
                name,
                picking_parent: false,
                ..
            } => {
                let valid = !paths::sanitize_project_folder_name(name).is_empty();
                (
                    if busy {
                        pt.picker_creating
                    } else {
                        pt.picker_create_action
                    },
                    "Enter",
                    !busy && valid,
                )
            }
            Step::NewProject {
                picking_parent: true,
                ..
            } => {
                let (target, _) = self.resolved_browse_target();
                (
                    pt.picker_use_folder,
                    mod_enter,
                    !busy && !target.trim().is_empty(),
                )
            }
            Step::CloneRepo { input, .. } => (
                pt.picker_continue_action,
                "Enter",
                !busy && !input.trim().is_empty(),
            ),
            Step::CloneDestination { .. } => {
                let ready = paths::split_parent_and_leaf(&self.browse_input).is_some();
                (
                    if busy {
                        pt.picker_cloning
                    } else {
                        pt.picker_clone_action
                    },
                    mod_enter,
                    !busy && ready,
                )
            }
        };

        let content = row![
            style::ui_text(label)
                .size(style::scaled(12.0))
                .color(if enabled { cs.text } else { cs.muted })
                .wrapping(text::Wrapping::None),
            kbd(shortcut),
        ]
        .spacing(6)
        .align_y(Center);

        Some(
            style::control_with(content, ButtonStyle::Outline)
                .size(ButtonSize::Xs)
                .on_press_maybe(enabled.then_some(Message::Submit))
                .into(),
        )
    }

    fn view_body<'a>(
        &'a self,
        max_height: f32,
        busy: bool,
        cs: Colors,
    ) -> (Element<'a, Message>, bool) {
        let locale = i18n::current();
        let pt = locale.panels();
        let mut content = column![].width(Fill);
        let mut has_listbox_items = false;

        if let Some(error) = &self.error {
            content = content.push(
                container(
                    row![
                        lucide::CIRCLE_ALERT.sized(14).color(cs.danger),
                        style::ui_text(error)
                            .size(style::scaled(12.0))
                            .color(cs.danger)
                            .width(Fill),
                    ]
                    .spacing(8)
                    .align_y(Center),
                )
                .padding([8, 14])
                .width(Fill),
            );
        }

        match &self.step {
            Step::Sources { query } => {
                let folded = query.trim().to_lowercase();
                let options = [
                    (
                        Source::New,
                        lucide::FOLDER_GIT_2,
                        pt.picker_new_project,
                        pt.picker_new_project_desc,
                        "new project create empty repository git init 新建 项目",
                    ),
                    (
                        Source::Local,
                        lucide::FOLDER_PLUS,
                        pt.picker_local_folder,
                        pt.picker_local_folder_desc,
                        "local folder directory browse disk 本地 文件夹 目录",
                    ),
                    (
                        Source::Clone,
                        lucide::LINK,
                        pt.picker_repo_url,
                        pt.picker_repo_url_desc,
                        "git url clone remote repository 克隆 仓库 地址",
                    ),
                    (
                        Source::Github,
                        lucide::GIT_BRANCH,
                        pt.picker_github_repo,
                        pt.picker_github_repo_desc,
                        "github owner repo clone 仓库",
                    ),
                ];
                let mut list = listbox::Listbox::new(command::highlight)
                    .width(Fill)
                    .highlight_first(true)
                    .clear_on_leave(false)
                    .key(("sources", query.as_str()));
                let mut count = 0usize;
                for (source, icon, title, desc, keywords) in options {
                    let matches = folded.is_empty()
                        || title.to_lowercase().contains(&folded)
                        || desc.to_lowercase().contains(&folded)
                        || keywords.contains(&folded);
                    if !matches {
                        continue;
                    }
                    if count == 0 {
                        list = list.push(group_label(pt.picker_sources_group, cs));
                    }
                    count += 1;
                    list = list.item(
                        source_row(icon, title, desc, cs),
                        (!busy).then_some(Message::ChooseSource(source)),
                    );
                }
                if count == 0 {
                    content = content.push(empty_notice(pt.palette_no_results, cs));
                } else {
                    has_listbox_items = true;
                    content = content.push(
                        container(scrolling::vertical(list.padding([4, 6]), |scroll| scroll))
                            .max_height(max_height),
                    );
                }
            }
            Step::NewProject {
                name,
                parent,
                picking_parent: false,
            } => {
                let sanitized = paths::sanitize_project_folder_name(name);
                let title = if name.trim().is_empty() {
                    pt.picker_new_project.to_owned()
                } else {
                    name.trim().to_owned()
                };
                let subtitle = if sanitized.is_empty() {
                    locale.picker_goes_in_root(parent)
                } else {
                    let preview = paths::append_segment(parent, &sanitized, false);
                    locale.picker_creates_path(&preview)
                };
                let summary = row![
                    lucide::FOLDER_GIT_2.sized(16).color(cs.muted),
                    column![
                        style::ui_text(title)
                            .size(style::scaled(13.0))
                            .font(style::ui_font_medium())
                            .color(cs.text),
                        style::ui_text(subtitle)
                            .size(style::scaled(11.5))
                            .color(cs.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    style::control(pt.picker_change_folder, ButtonStyle::Quiet)
                        .size(ButtonSize::Xs)
                        .on_press_maybe((!busy).then_some(Message::ToggleParentBrowse)),
                ]
                .spacing(10)
                .align_y(Center)
                .padding([12, 14]);
                content = content.push(summary);
            }
            Step::CloneRepo { github, .. } => {
                let hint = if *github {
                    pt.picker_github_hint
                } else {
                    pt.picker_git_url_hint
                };
                content = content.push(empty_notice(hint, cs));
            }
            Step::LocalFolder
            | Step::CloneDestination { .. }
            | Step::NewProject {
                picking_parent: true,
                ..
            } => {
                if let Step::CloneDestination {
                    github,
                    repository_label,
                    remote_url,
                    ..
                } = &self.step
                {
                    let icon = if *github {
                        lucide::GIT_BRANCH
                    } else {
                        lucide::LINK
                    };
                    content = content
                        .push(group_label(pt.picker_repository_group, cs))
                        .push(
                            container(
                                row![
                                    icon.sized(15).color(cs.muted),
                                    column![
                                        style::ui_text(repository_label.clone())
                                            .size(style::scaled(13.0))
                                            .font(style::ui_font_medium())
                                            .color(cs.text),
                                        style::ui_text(remote_url.clone())
                                            .size(style::scaled(11.5))
                                            .color(cs.muted),
                                    ]
                                    .spacing(2)
                                    .width(Fill),
                                ]
                                .spacing(10)
                                .align_y(Center),
                            )
                            .padding([4, 14]),
                        );
                }

                let group_title = match &self.step {
                    Step::CloneDestination { .. } => pt.picker_clone_destination_group,
                    Step::NewProject { .. } => pt.picker_parent_folder_group,
                    _ if self.server.is_some() => pt.picker_remote_folder,
                    _ => pt.picker_directories_group,
                };
                let parsed = paths::parse_browse_path(&self.browse_input);
                let actively_filtering =
                    !parsed.filter.is_empty() && self.pinned_leaf() != Some(parsed.filter.as_str());
                if self.loading_listing && self.listing.is_none() {
                    content = content.push(empty_notice(pt.picker_loading_folders, cs));
                } else if let Some(listing) = &self.listing {
                    let (visible, exact) = paths::filter_entries(
                        &listing.directories,
                        &parsed.filter,
                        self.pinned_leaf(),
                    );
                    let mut list = listbox::Listbox::new(command::highlight)
                        .width(Fill)
                        .highlight_first(false)
                        .clear_on_leave(false)
                        .key((
                            self.browse_generation,
                            self.browsed_directory.as_str(),
                            parsed.filter.as_str(),
                        ));
                    let mut row_count = 0usize;
                    if !actively_filtering && let Some(parent) = listing.parent.parent() {
                        list = list.push(group_label(group_title, cs));
                        row_count += 1;
                        list = list.item(
                            directory_row(lucide::CORNER_LEFT_UP, "..", cs),
                            (!busy).then(|| Message::Enter(parent.to_path_buf())),
                        );
                    }
                    for dir in &visible {
                        if row_count == 0 {
                            list = list.push(group_label(group_title, cs));
                        }
                        row_count += 1;
                        list = list.item(
                            directory_row(lucide::FOLDER, &paths::entry_name(dir), cs),
                            (!busy).then(|| Message::Enter((*dir).clone())),
                        );
                    }
                    if row_count == 0 {
                        let hint = match &self.step {
                            Step::CloneDestination { .. } => pt.picker_clone_dest_hint,
                            Step::LocalFolder
                                if exact.is_none() && !self.browse_input.trim().is_empty() =>
                            {
                                pt.picker_create_folder_hint
                            }
                            _ => pt.palette_no_results,
                        };
                        content = content.push(empty_notice(hint, cs));
                    } else {
                        has_listbox_items = true;
                        content = content.push(
                            container(scrolling::vertical(list.padding([4, 6]), |scroll| scroll))
                                .max_height(max_height),
                        );
                    }
                } else if self.error.is_none() {
                    let hint = match &self.step {
                        Step::CloneDestination { .. } => pt.picker_clone_dest_hint,
                        Step::LocalFolder if !self.browse_input.trim().is_empty() => {
                            pt.picker_create_folder_hint
                        }
                        _ => pt.picker_loading_folders,
                    };
                    content = content.push(empty_notice(hint, cs));
                }
            }
        }

        (content.into(), has_listbox_items)
    }
}

fn focus_input() -> Task<Message> {
    operation::focus(INPUT)
}

fn focus_input_at_end() -> Task<Message> {
    Task::batch([
        operation::focus(INPUT),
        operation::move_cursor_to_end(INPUT),
    ])
}

fn group_label<'a>(label: &'static str, cs: Colors) -> Element<'a, Message> {
    container(
        style::ui_text(label)
            .size(style::scaled(11.5))
            .font(style::ui_font_medium())
            .color(cs.muted),
    )
    .padding(Padding::ZERO.top(6.0).bottom(4.0).left(10.0).right(10.0))
    .into()
}

fn source_row<'a>(
    icon: Icon,
    title: &'static str,
    description: &'static str,
    cs: Colors,
) -> Element<'a, Message> {
    container(
        row![
            icon.sized(16).color(cs.muted),
            column![
                style::ui_text(title)
                    .size(style::scaled(13.0))
                    .font(style::ui_font_medium())
                    .color(cs.text),
                style::ui_text(description)
                    .size(style::scaled(11.5))
                    .color(cs.muted),
            ]
            .spacing(2)
            .width(Fill),
        ]
        .spacing(10)
        .align_y(Center),
    )
    .padding([7, 10])
    .width(Fill)
    .into()
}

fn directory_row<'a>(icon: Icon, name: &str, cs: Colors) -> Element<'a, Message> {
    container(
        row![
            icon.sized(15).color(cs.muted),
            style::ellipsized::label(name, cs.text, Fill),
        ]
        .spacing(9)
        .align_y(Center),
    )
    .padding([6, 10])
    .width(Fill)
    .into()
}

fn empty_notice<'a>(label: &'static str, cs: Colors) -> Element<'a, Message> {
    container(
        style::ui_text(label)
            .size(style::scaled(12.5))
            .color(cs.muted),
    )
    .padding([18, 16])
    .width(Fill)
    .into()
}
