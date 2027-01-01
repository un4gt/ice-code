use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use ice::editors::{Editor, installed_editors};
use ice_desktop_client::remote::Remote;
use ice_desktop_platform::file_actions;
use ice_ui::Element;
use ice_ui::{
    context_menu,
    menu::{item, menu},
};
use ice_workspace::files::{DesktopFiles, Entry, Kind, Preview};
use iced::{
    Center, Color, Fill, Font, Task, clipboard,
    widget::{Column, Space, column, container, row, rule, scrollable, text, text_editor},
};
use shadcn_iced::{
    button::Size, icon::lucide, popover::popover_with_width, primitive::Align, resizable::resizable,
};
use uuid::Uuid;

mod editing;
mod gutter;
mod paging;
#[cfg(test)]
mod remote_tests;

use crate::{
    i18n, scrolling,
    style::{self, ButtonStyle, Colors},
    syntax,
};

#[derive(Clone, Debug)]
pub enum Message {
    ToggleDirectory(PathBuf),
    Select(PathBuf),
    Refresh,
    OpenEntry(PathBuf, file_actions::Open),
    CopyMention(PathBuf),
    AddToChat(PathBuf),
    Comment(u64),
    Copy,
    CopyLoaded(u64, Result<String, String>),
    Browse,
    ToggleExplorer,
    ResizeExplorer(u16),
    Scrolled(scrollable::AbsoluteOffset),
    OpenInEditor(&'static str),
    DirectoryLoaded(PathBuf, u64, Result<Vec<Entry>, String>),
    PreviewLoaded(u64, Result<PreparedPreview, String>),
    WindowLoaded(u64, u64, Result<PreparedPreview, String>),
    Reloaded(u64, u64, Result<PreparedPreview, String>),
    EditorAction(u64, text_editor::Action),
    Save(u64),
    Saved(u64, Result<String, String>),
    Conflict(u64, Preview),
    DiskAction(u64, text_editor::Action),
    CopyDisk(u64),
    Overwrite(u64),
    History(u64, bool),
    Discard(u64),
    Rehighlight(u64, u64),
    Highlighted(u64, u64, Option<syntax::Highlighting>),
    EditorsLoaded(u64, Result<Vec<Editor>, String>),
    EditorOpened(u64, Result<(), String>),
}

enum Load<T> {
    Pending(u64),
    Done(Result<T, String>),
}

struct Selection {
    request: u64,
    path: PathBuf,
    preview: Load<PreparedPreview>,
    editor: Option<text_editor::Content>,
    editing: editing::Editing,
}

#[derive(Clone, Debug)]
pub struct PreparedPreview {
    file: Preview,
    supports_edits: bool,
    window: Option<ice_workspace::files::LineWindow>,
    view: iced_code_editor::View,
    shortened_text: Option<String>,
    highlighting: Option<syntax::Highlighting>,
}

impl PreparedPreview {
    fn new(file: Preview, path: &Path, directory: &Path) -> Self {
        let Some(text) = file.text.as_deref() else {
            return Self {
                file,
                supports_edits: false,
                window: None,
                view: Default::default(),
                shortened_text: None,
                highlighting: None,
            };
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let normalized = if text.contains('\r') {
            Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(text)
        };
        let shortened_text = limit_display(&normalized);
        let highlighting = syntax::highlight(
            path,
            shortened_text.as_deref().unwrap_or(&normalized),
            directory,
        );
        Self {
            file,
            supports_edits: false,
            window: None,
            view: Default::default(),
            shortened_text,
            highlighting,
        }
    }

    fn editor(&self) -> Option<text_editor::Content> {
        self.editor_at(None)
    }

    fn editor_at(
        &self,
        restore: Option<iced_code_editor::Visible>,
    ) -> Option<text_editor::Content> {
        let source = self
            .shortened_text
            .as_deref()
            .or(self.file.text.as_deref())?;
        let source = if self.offset() == 0 {
            source.strip_prefix('\u{feff}').unwrap_or(source)
        } else {
            source
        };
        Some(self.view.load(source, restore))
    }
}

#[derive(Clone, Copy)]
pub enum Source<'a> {
    Local(&'a dyn ice::client::ProjectService),
    Remote {
        client: &'a Remote,
        environment: Uuid,
        thread: Option<&'a str>,
    },
}

impl Source<'_> {
    fn environment_id(self) -> Uuid {
        match self {
            Self::Local(session) => session.environment().id,
            Self::Remote { environment, .. } => environment,
        }
    }
}

#[derive(Default)]
pub struct Panel {
    remote: bool,
    scope: Option<(Uuid, String)>,
    checkout: Option<PathBuf>,
    sequence: u64,
    expanded: HashSet<PathBuf>,
    directories: HashMap<PathBuf, Load<Vec<Entry>>>,
    tree_scroll: super::Scroll,
    selection: Option<Selection>,
    editors: Option<Load<Vec<Editor>>>,
    drafts: HashMap<(Option<PathBuf>, PathBuf), Selection>,
    opening_editor: Option<u64>,
    editor_error: Option<String>,
}

impl Panel {
    pub fn set_checkout(&mut self, session: Source<'_>, project: &str, path: Option<&Path>) {
        self.set_scope(session, project);
        if self.checkout.as_deref() == path {
            return;
        }
        self.park_draft();
        self.checkout = path.map(Path::to_owned);
        self.directories.clear();
        self.expanded.clear();
        self.tree_scroll = Default::default();
        self.opening_editor = None;
        self.editor_error = None;
    }

    fn workspace_files(
        &self,
        session: &dyn ice::client::ProjectService,
        project: &str,
    ) -> std::io::Result<DesktopFiles> {
        self.checkout
            .clone()
            .map_or_else(|| session.project_root(project), Ok)
            .map(DesktopFiles)
    }

    pub fn open(&mut self, session: Source<'_>, project_id: &str) -> Task<Message> {
        self.set_scope(session, project_id);
        let editors = self.discover_editors();
        let listing = if self.directories.contains_key(Path::new("")) {
            Task::none()
        } else {
            self.load_directory(session, project_id, PathBuf::new())
        };
        Task::batch([listing, editors, self.tree_scroll.restore()])
    }

    pub fn resume_file(
        &mut self,
        session: Source<'_>,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        self.set_scope(session, project_id);
        if self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.path == path)
        {
            return self.tree_scroll.restore();
        }
        if !self.directories.contains_key(Path::new("")) {
            return self.open_file(session, project_id, path);
        }
        self.select(session, project_id, path, None)
    }

    pub fn close_file(&mut self, path: &Path) {
        if self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.path == path)
        {
            self.park_draft();
            self.opening_editor = None;
            self.editor_error = None;
        }
    }

    pub fn open_file(
        &mut self,
        session: Source<'_>,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        self.open_file_at(session, project_id, path, None)
    }

    pub fn open_file_at(
        &mut self,
        session: Source<'_>,
        project_id: &str,
        path: PathBuf,
        target: Option<(usize, usize)>,
    ) -> Task<Message> {
        self.set_scope(session, project_id);
        if let Some(selection) = self.selection.as_mut().filter(|s| s.path == path)
            && (target.is_some() || selection.modified())
            && (selection.modified() || selection.contains_target(target))
        {
            selection.editing.target = target;
            if !selection.editing.deferred.is_empty() {
                return Task::none();
            }
            selection.editing.page_request = None;
            selection.jump();
            return Task::none();
        }
        if path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            self.expanded.extend(
                path.ancestors()
                    .skip(1)
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(Path::to_owned),
            );
        }
        // A file coming from Diff may have been created since the last listing.
        self.directories.clear();
        let listing = self.load_directory(session, project_id, PathBuf::new());
        let load = self.select(session, project_id, path, target);
        if let Some(selection) = self.selection.as_mut() {
            selection.editing.target = target;
            selection.jump();
        }
        Task::batch([listing, load])
    }

    pub fn update(
        &mut self,
        message: Message,
        session: Source<'_>,
        project_id: &str,
    ) -> Task<Message> {
        if !self.matches_scope(session, project_id) {
            return Task::none();
        }
        match message {
            // Routed by the right panel, which owns the tabs and their layout.
            Message::AddToChat(_)
            | Message::Comment(_)
            | Message::Browse
            | Message::ToggleExplorer
            | Message::ResizeExplorer(_) => {}
            Message::Scrolled(offset) => self.tree_scroll.offset = offset,
            Message::CopyMention(path) => {
                return clipboard::write(
                    ice_desktop_client::file_mention::FileMention::new(mention_path(&path))
                        .source(),
                );
            }
            Message::OpenEntry(relative, action) => {
                if let Source::Local(local) = session {
                    return self.open_entry(local, project_id, relative, action);
                }
                if let Source::Remote { client, thread, .. } = session
                    && matches!(action, file_actions::Open::Browser)
                {
                    let Some(thread) = thread else {
                        self.editor_error = Some(i18n::workbench().could_not_open_file.to_owned());
                        return Task::none();
                    };
                    let request = self.next_request();
                    self.opening_editor = Some(request);
                    self.editor_error = None;
                    let client = client.clone();
                    let thread = thread.to_owned();
                    return Task::perform(
                        async move { client.open_html(&thread, &relative).await },
                        move |result| Message::EditorOpened(request, result),
                    );
                }
            }
            Message::ToggleDirectory(path) => {
                if self.expanded.remove(&path) {
                    self.expanded.retain(|child| !child.starts_with(&path));
                    self.directories
                        .retain(|child, _| !child.starts_with(&path));
                } else {
                    self.expanded.insert(path.clone());
                    return self.load_directory(session, project_id, path);
                }
            }
            Message::Select(path) => return self.resume_file(session, project_id, path),
            Message::Refresh => {
                self.directories.clear();
                self.editors = None;
                let directory = self.load_directory(session, project_id, PathBuf::new());
                let preview = self
                    .selection
                    .as_ref()
                    .map(|selection| selection.path.clone())
                    .map(|path| self.select(session, project_id, path, None))
                    .unwrap_or_else(Task::none);
                return Task::batch([directory, preview, self.discover_editors()]);
            }
            Message::DirectoryLoaded(path, request, result) => {
                if !matches!(self.directories.get(&path), Some(Load::Pending(id)) if *id == request)
                {
                    return Task::none();
                }
                let mut children = Vec::new();
                if let Ok(entries) = &result {
                    let visible: HashSet<_> = entries
                        .iter()
                        .filter(|entry| entry.kind == Kind::Directory)
                        .map(|entry| entry.path.as_path())
                        .collect();
                    self.expanded.retain(|expanded| {
                        let Ok(child) = expanded.strip_prefix(&path) else {
                            return true;
                        };
                        child
                            .iter()
                            .next()
                            .is_none_or(|name| visible.contains(path.join(name).as_path()))
                    });
                    children.extend(
                        entries
                            .iter()
                            .filter(|entry| {
                                self.expanded.contains(&entry.path)
                                    && !self.directories.contains_key(&entry.path)
                            })
                            .map(|entry| entry.path.clone()),
                    );
                }
                self.directories.insert(path, Load::Done(result));
                return Task::batch(
                    children
                        .into_iter()
                        .map(|child| self.load_directory(session, project_id, child)),
                );
            }
            Message::PreviewLoaded(request, result) => {
                if let Some(selection) = &mut self.selection
                    && matches!(selection.preview, Load::Pending(id) if id == request)
                {
                    selection.editor = result.as_ref().ok().and_then(PreparedPreview::editor);
                    selection.preview = Load::Done(result);
                    selection.jump();
                }
            }
            Message::WindowLoaded(request, sequence, result) => {
                return self.finish_window(request, sequence, result, session, project_id);
            }
            Message::EditorAction(request, _) | Message::History(request, _) => {
                if let Some(selection) = self.selection.as_mut().filter(|s| s.request == request) {
                    if selection.partial() && !selection.editing.detached {
                        return self.window_action(message, session, project_id);
                    }
                    return selection.apply(message);
                }
            }
            Message::Rehighlight(request, generation) => {
                if let Some(selection) = self.selection_for(request) {
                    return selection.rehighlight(generation, session);
                }
            }
            Message::Highlighted(request, generation, result) => {
                if let Some(selection) = self.selection_for(request) {
                    selection.highlighted(generation, result);
                }
            }
            Message::Save(request) => {
                if let Some(selected) = self.selection_for(request)
                    && !selected.editing.deferred.is_empty()
                {
                    selected.editing.deferred.push(Message::Save(request));
                    return Task::none();
                }
                return self.save(request, session, project_id, false);
            }
            Message::Overwrite(request) => return self.save(request, session, project_id, true),
            Message::Conflict(request, disk) => {
                if let Some(selection) = self.selection_for(request)
                    && selection.editing.saving.take().is_some()
                {
                    selection.editing.conflict = editing::Conflict::new(disk);
                    selection.editing.confirm_discard = false;
                }
            }
            Message::DiskAction(request, action) => {
                if !action.is_edit()
                    && let Some(conflict) = self
                        .selection_for(request)
                        .and_then(|s| s.editing.conflict.as_mut())
                {
                    conflict.disk.perform(action);
                }
            }
            Message::CopyDisk(request) => {
                if let Some(conflict) = self
                    .selection_for(request)
                    .and_then(|s| s.editing.conflict.as_ref())
                {
                    return clipboard::write(conflict.disk.text());
                }
            }
            Message::Saved(request, result) => {
                if let Some(selection) = self.selection_for(request) {
                    selection.saved(result);
                }
                self.drafts.retain(|_, draft| draft.modified());
            }
            Message::Reloaded(request, reload, result) => {
                if let Some(selection) = self.selection_for(request)
                    && selection.editing.reloading == Some(reload)
                {
                    selection.editing.reloading = None;
                    match result {
                        Ok(preview) => {
                            selection.request = reload;
                            selection.editor = preview.editor();
                            selection.preview = Load::Done(Ok(preview));
                            selection.editing = editing::Editing::default();
                        }
                        Err(error) => selection.editing.error = Some(error),
                    }
                }
                self.drafts.retain(|_, draft| draft.modified());
            }
            Message::Discard(request) => {
                if let Some(selected) = self.selection.as_mut().filter(|s| {
                    s.request == request
                        && s.editing.saving.is_none()
                        && s.editing.reloading.is_none()
                }) {
                    if selected.editing.confirm_discard {
                        let path = selected.path.clone();
                        selected.editing.confirm_discard = false;
                        let reload = self.next_request();
                        if let Some(selection) = self.selection.as_mut() {
                            selection.editing.reloading = Some(reload);
                        }
                        return self.load_preview(
                            session,
                            project_id,
                            path,
                            paging::Read::Open(1),
                            move |result| Message::Reloaded(request, reload, result),
                        );
                    }
                    selected.editing.confirm_discard = true;
                }
            }
            Message::Copy => {
                if let Some(Selection {
                    request,
                    path,
                    preview: Load::Done(Ok(preview)),
                    editor,
                    editing,
                    ..
                }) = &self.selection
                    && let Some(text) = &preview.file.text
                {
                    if editing.dirty
                        && let Some(editor) = editor
                    {
                        return clipboard::write(editor.text());
                    }
                    if let Some(window) = &preview.window
                        && preview.file.byte_len <= ice_workspace::files::PREVIEW_LIMIT as u64
                    {
                        let request = *request;
                        return self.load_preview(
                            session,
                            project_id,
                            path.clone(),
                            paging::Read::Complete(window.version.clone()),
                            move |result| {
                                Message::CopyLoaded(
                                    request,
                                    result.and_then(|preview| {
                                        preview.file.text.ok_or_else(|| {
                                            "Could not read the complete file".to_owned()
                                        })
                                    }),
                                )
                            },
                        );
                    }
                    return clipboard::write(text.clone());
                }
            }
            Message::CopyLoaded(request, result) => {
                if let Some(selection) = self.selection.as_mut().filter(|s| s.request == request) {
                    match result {
                        Ok(text) => return clipboard::write(text),
                        Err(error) => selection.editing.error = Some(error),
                    }
                }
            }
            Message::OpenInEditor(id) => {
                if let Source::Local(local) = session {
                    return self.launch_editor(local, project_id, id);
                }
            }
            Message::EditorsLoaded(request, result) => {
                if matches!(self.editors, Some(Load::Pending(id)) if id == request) {
                    self.editors = Some(Load::Done(result));
                }
            }
            Message::EditorOpened(request, result) => {
                if self.opening_editor == Some(request) {
                    self.opening_editor = None;
                    self.editor_error = result.err();
                }
            }
        }
        Task::none()
    }

    fn matches_scope(&self, session: Source<'_>, project_id: &str) -> bool {
        self.scope.as_ref().is_some_and(|(environment, project)| {
            *environment == session.environment_id() && project == project_id
        })
    }

    fn set_scope(&mut self, session: Source<'_>, project_id: &str) {
        if !self.matches_scope(session, project_id) {
            *self = Self {
                scope: Some((session.environment_id(), project_id.to_owned())),
                remote: matches!(session, Source::Remote { .. }),
                sequence: self.sequence,
                ..Self::default()
            };
        }
    }

    fn next_request(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn load_directory(
        &mut self,
        session: Source<'_>,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        let request = self.next_request();
        self.directories
            .insert(path.clone(), Load::Pending(request));
        let directory = path.clone();
        let loaded = move |result| Message::DirectoryLoaded(path, request, result);
        match session {
            Source::Local(local) => {
                let files = self.workspace_files(local, project_id);
                Task::perform(
                    ice_desktop_platform::blocking(move || files?.list_directory(&directory)),
                    loaded,
                )
            }
            Source::Remote { client, thread, .. } => {
                let client = client.clone();
                let params = file_request(project_id, thread, &directory);
                Task::perform(
                    async move {
                        let result = client
                            .request("workspace.listDirectory", params)
                            .await
                            .map_err(|error| error.to_string())?;
                        serde_json::from_value(result).map_err(|error| error.to_string())
                    },
                    loaded,
                )
            }
        }
    }

    fn select(
        &mut self,
        session: Source<'_>,
        project_id: &str,
        path: PathBuf,
        target: Option<(usize, usize)>,
    ) -> Task<Message> {
        self.park_draft();
        if let Some(selection) = self.drafts.remove(&(self.checkout.clone(), path.clone())) {
            self.selection = Some(selection);
            self.editor_error = None;
            return self.tree_scroll.restore();
        }
        let request = self.next_request();
        self.selection = Some(Selection {
            request,
            path: path.clone(),
            preview: Load::Pending(request),
            editor: None,
            editing: Default::default(),
        });
        self.opening_editor = None;
        self.editor_error = None;
        let preview = self.load_preview(
            session,
            project_id,
            path,
            paging::Read::Open(target.map_or(1, |t| t.0)),
            move |result| Message::PreviewLoaded(request, result),
        );
        Task::batch([preview, self.discover_editors(), self.tree_scroll.restore()])
    }

    fn load_preview(
        &self,
        session: Source<'_>,
        project_id: &str,
        path: PathBuf,
        read: paging::Read,
        loaded: impl Fn(Result<PreparedPreview, String>) -> Message + Send + 'static,
    ) -> Task<Message> {
        match session {
            Source::Local(local) => {
                let files = self.workspace_files(local, project_id);
                let directory = syntax::directory(local.data_directory());
                Task::perform(
                    ice_desktop_platform::blocking(move || {
                        Ok(PreparedPreview::new(
                            files?.preview(&path)?,
                            &path,
                            &directory,
                        ))
                    }),
                    loaded,
                )
            }
            Source::Remote { client, thread, .. } => {
                let client = client.clone();
                let mut params = file_request(project_id, thread, &path);
                read.configure(&mut params);
                Task::perform(
                    async move {
                        let result = client
                            .request("workspace.previewFile", params)
                            .await
                            .map_err(|error| error.to_string())?;
                        let supports_edits = result["supportsEdits"] == true;
                        let window: Option<ice_workspace::files::LineWindow> = result
                            .get("window")
                            .map(|value| serde_json::from_value(value.clone()))
                            .transpose()
                            .map_err(|error| error.to_string())?;
                        let file: Preview =
                            serde_json::from_value(result).map_err(|error| error.to_string())?;
                        if let Some(window) = &window
                            && (window.first == 0
                                || window.last < window.first
                                || window.last
                                    > file.byte_len.min(usize::MAX as u64 - 1024) as usize + 1
                                || !file.truncated
                                || file.revision.is_some()
                                || !file.text.as_ref().is_some_and(|text| {
                                    text.split('\n').count() == window.last - window.first + 1
                                }))
                        {
                            return Err("Invalid remote file window".to_owned());
                        }
                        ice_desktop_platform::blocking(move || {
                            let userdata =
                                ice::runtime::RuntimePaths::resolve(None)?.userdata_dir();
                            let mut prepared =
                                PreparedPreview::new(file, &path, &syntax::directory(&userdata));
                            prepared.supports_edits = supports_edits;
                            prepared.window = window;
                            Ok(prepared)
                        })
                        .await
                    },
                    loaded,
                )
            }
        }
    }

    fn discover_editors(&mut self) -> Task<Message> {
        if self.remote || self.editors.is_some() {
            return Task::none();
        }
        let request = self.next_request();
        self.editors = Some(Load::Pending(request));
        Task::perform(
            ice_desktop_platform::blocking(|| Ok(installed_editors())),
            move |result| Message::EditorsLoaded(request, result),
        )
    }

    pub fn release_cache(&mut self) {
        self.sequence = self.sequence.wrapping_add(1);
        self.directories.clear();
        self.park_draft();
        self.editors = None;
        self.opening_editor = None;
        self.editor_error = None;
    }

    pub fn invalidate_language(&mut self, language: &'static str) {
        if self.selection.as_ref().is_some_and(|selection| {
            syntax::package_for_path(&selection.path).is_some_and(|package| package.id == language)
        }) {
            self.sequence = self.sequence.wrapping_add(1);
            self.park_draft();
        }
    }

    pub fn language_changed(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        language: &'static str,
    ) -> Task<Message> {
        let path = self.selection.as_ref().map(|selection| &selection.path);
        if let Some(path) = path
            && self.matches_scope(Source::Local(session), project_id)
            && syntax::package_for_path(path).is_some_and(|package| package.id == language)
        {
            return self.select(Source::Local(session), project_id, path.clone(), None);
        }
        Task::none()
    }

    fn launch_editor(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        id: &str,
    ) -> Task<Message> {
        let (
            Some(Selection {
                path,
                preview: Load::Done(Ok(_)),
                ..
            }),
            Some(Load::Done(Ok(editors))),
        ) = (&self.selection, &self.editors)
        else {
            return Task::none();
        };
        let Some(editor) = editors.iter().find(|editor| editor.id == id).cloned() else {
            return Task::none();
        };
        if self.opening_editor.is_some() {
            return Task::none();
        }
        self.open_entry(
            session,
            project_id,
            path.clone(),
            file_actions::Open::Editor(editor),
        )
    }

    fn open_entry(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        relative: PathBuf,
        action: file_actions::Open,
    ) -> Task<Message> {
        let request = self.next_request();
        self.opening_editor = Some(request);
        self.editor_error = None;
        let files = self.workspace_files(session, project_id);
        Task::perform(
            async move {
                let path =
                    ice_desktop_platform::blocking(move || files?.entry_path(&relative)).await?;
                action.run(path).await
            },
            move |result| Message::EditorOpened(request, result),
        )
    }

    fn refresh_button(&self) -> Element<'_, Message> {
        style::icon_button(
            lucide::REFRESH_CW,
            i18n::panels().refresh_files,
            ButtonStyle::Quiet,
            Some(Message::Refresh),
        )
    }

    fn error(&self, colors: Colors) -> Option<Element<'_, Message>> {
        self.editor_error.as_ref().map(|error| {
            style::ui_text(error)
                .size(style::scaled(12.0))
                .color(colors.danger)
                .into()
        })
    }

    pub fn view(&self, colors: Colors) -> Element<'_, Message> {
        column![
            row![Space::new().width(Fill), self.refresh_button()].padding([2, 8]),
            self.error(colors),
            self.directory(colors),
        ]
        .spacing(4)
        .width(Fill)
        .height(Fill)
        .into()
    }

    fn directory(&self, colors: Colors) -> Element<'_, Message> {
        let tree = self.tree(
            Column::new().spacing(2).width(Fill),
            Path::new(""),
            0,
            colors,
        );
        container(scrolling::vertical(tree, |scroll| {
            scroll
                .id(self.tree_scroll.id.clone())
                .on_scroll(|view| Message::Scrolled(view.absolute_offset()))
                .height(Fill)
                .width(Fill)
        }))
        .padding([0, 8])
        .width(Fill)
        .height(Fill)
        .into()
    }

    fn tree<'a>(
        &'a self,
        mut tree: Column<'a, Message>,
        path: &Path,
        depth: usize,
        colors: Colors,
    ) -> Column<'a, Message> {
        let pt = i18n::panels();
        let entries = match self.directories.get(path) {
            Some(Load::Done(Ok(entries))) if !entries.is_empty() => entries,
            list => {
                let label = match list {
                    Some(Load::Done(Err(error))) => style::ui_text(error).color(colors.danger),
                    Some(Load::Done(Ok(_))) => {
                        style::ui_text(pt.empty_directory).color(colors.muted)
                    }
                    _ => style::ui_text(pt.loading_files).color(colors.muted),
                };
                return tree.push(
                    row![
                        Space::new().width(indent(depth)),
                        label.size(style::scaled(12.0))
                    ]
                    .padding([4, 6]),
                );
            }
        };
        for entry in entries {
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let expanded = self.expanded.contains(&entry.path);
            let selected = self
                .selection
                .as_ref()
                .is_some_and(|selection| selection.path == entry.path);
            let (icon, action) = match entry.kind {
                Kind::Directory => (
                    if expanded {
                        lucide::CHEVRON_DOWN
                    } else {
                        lucide::CHEVRON_RIGHT
                    },
                    Message::ToggleDirectory(entry.path.clone()),
                ),
                Kind::File => (lucide::FILE, Message::Select(entry.path.clone())),
            };
            let button = style::control_with(
                row![
                    icon.sized(14).color(colors.muted),
                    style::ui_text(name)
                        .size(style::scaled(13.0))
                        .color(colors.text)
                        .width(Fill)
                ]
                .align_y(Center)
                .spacing(7),
                if selected {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Plain
                },
            )
            .size(Size::Sm)
            .padding_x(6.0)
            .width(Fill)
            .on_press(action);
            let target = |action| Message::OpenEntry(entry.path.clone(), action);
            let mut actions = menu();
            if entry.kind == Kind::File && file_actions::is_html(&entry.path) {
                actions = actions.item(
                    item(i18n::transcript().open_in_browser)
                        .icon(lucide::GLOBE)
                        .on_select(target(file_actions::Open::Browser)),
                );
            }
            if !self.remote {
                actions = actions
                    .item(
                        item(i18n::common().open)
                            .icon(lucide::PENCIL)
                            .on_select(target(file_actions::Open::Default)),
                    )
                    .item(
                        item(file_actions::reveal_label())
                            .icon(lucide::FOLDER_TREE)
                            .on_select(target(file_actions::Open::Reveal)),
                    );
            }
            if let Some(Load::Done(Ok(editors))) = &self.editors
                && !editors.is_empty()
            {
                let choices = editors.iter().fold(menu(), |options, editor| {
                    options.item(
                        item(editor.label)
                            .on_select(target(file_actions::Open::Editor(editor.clone()))),
                    )
                });
                actions = actions.sub(pt.open_with, choices);
            }
            let actions = actions
                .item(item(pt.copy_mention).on_select(Message::CopyMention(entry.path.clone())))
                .item(item(pt.add_to_chat).on_select(Message::AddToChat(entry.path.clone())));
            tree = tree.push(row![
                Space::new().width(indent(depth)),
                context_menu(button, actions)
            ]);
            if expanded {
                tree = self.tree(tree, &entry.path, depth + 1, colors);
            }
        }
        tree
    }

    pub fn comment(&self, request: u64) -> Option<ice::prompt_context::Reference> {
        let selection = self.selection.as_ref().filter(|s| s.request == request)?;
        let editor = selection.editor.as_ref()?;
        let mut lines = iced_code_editor::selected_lines(editor.cursor())?;
        let snapshot = editor
            .lines()
            .skip(lines.start)
            .take(lines.len())
            .map(|line| line.text.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let offset = selection.offset();
        lines = lines.start + offset..lines.end + offset;
        let path = mention_path(&selection.path);
        let label = if lines.len() == 1 {
            format!("L{}", lines.end)
        } else {
            format!("L{} to L{}", lines.start + 1, lines.end)
        };
        Some(ice::prompt_context::Reference::review(
            &path,
            &format!("file:{path}"),
            "File",
            lines,
            &label,
            snapshot,
        ))
    }

    pub fn view_file(
        &self,
        path: &Path,
        colors: Colors,
        panel_width: f32,
        explorer_width: Option<u16>,
    ) -> Element<'_, Message> {
        const CONTENT_MIN: f32 = 256.0;
        const TREE_MIN: f32 = 160.0;
        const TREE_MAX: f32 = 560.0;
        let pt = i18n::panels();
        let Some(selection) = self.selection.as_ref().filter(|file| file.path == path) else {
            return container(style::ui_text(pt.loading_preview).color(colors.muted))
                .center(Fill)
                .into();
        };
        let path = mention_path(path);
        let can_split = panel_width >= CONTENT_MIN + TREE_MIN;
        let can_copy =
            matches!(&selection.preview, Load::Done(Ok(preview)) if preview.file.text.is_some());
        let body: Element<'_, Message> = match &selection.preview {
            Load::Pending(_) => style::ui_text(pt.loading_preview)
                .size(style::scaled(13.0))
                .color(colors.muted)
                .into(),
            Load::Done(Err(error)) => style::ui_text(error)
                .size(style::scaled(13.0))
                .color(colors.danger)
                .into(),
            Load::Done(Ok(preview)) => preview_content(
                preview,
                selection.editor.as_ref(),
                selection.request,
                colors,
            ),
        };
        let body = container(body).width(Fill).height(Fill).padding([3, 8]);
        let content: Element<'_, Message> =
            if let Some(width) = explorer_width.filter(|_| can_split) {
                let max_width = TREE_MAX.min(panel_width - CONTENT_MIN);
                let width = f32::from(width).clamp(TREE_MIN, max_width);
                resizable(body, self.directory(colors))
                    .ratio(1.0 - width / panel_width)
                    .limits(1.0 - max_width / panel_width, 1.0 - TREE_MIN / panel_width)
                    .grip(true)
                    .on_resize(move |ratio| {
                        Message::ResizeExplorer(((1.0 - ratio) * panel_width).round() as u16)
                    })
                    .into()
            } else {
                body.into()
            };
        let content = if let Some(conflict) = &selection.editing.conflict {
            let request = selection.request;
            let ready = selection.editing.saving.is_none() && selection.editing.reloading.is_none();
            let disk = column![
                row![
                    style::ui_text(pt.disk_changed)
                        .size(style::scaled(12.0))
                        .color(colors.danger)
                        .width(Fill),
                    style::icon_button(
                        lucide::COPY,
                        pt.copy_disk,
                        ButtonStyle::Quiet,
                        Some(Message::CopyDisk(request))
                    ),
                    style::control(
                        if selection.editing.confirm_discard {
                            pt.confirm_discard_file
                        } else {
                            pt.reload_disk
                        },
                        ButtonStyle::Quiet
                    )
                    .size(Size::Sm)
                    .on_press_maybe(ready.then_some(Message::Discard(request)))
                ]
                .align_y(Center),
                text_editor(&conflict.disk)
                    .font(Font::MONOSPACE)
                    .size(style::scaled(12.0))
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .height(Fill)
                    .on_action(move |action| Message::DiskAction(request, action)),
            ]
            .width(Fill)
            .height(Fill)
            .padding([0, 8])
            .spacing(3);
            let draft = column![
                row![
                    style::ui_text(pt.my_edits)
                        .size(style::scaled(12.0))
                        .color(colors.text)
                        .width(Fill),
                    style::control(
                        if selection.editing.saving.is_some() {
                            i18n::common().saving
                        } else {
                            pt.overwrite_disk
                        },
                        ButtonStyle::Quiet
                    )
                    .size(Size::Sm)
                    .on_press_maybe(ready.then_some(Message::Overwrite(request)))
                ]
                .align_y(Center)
                .padding([0, 8]),
                content,
            ]
            .width(Fill)
            .height(Fill)
            .spacing(3);
            if panel_width >= style::scaled(720.0) && explorer_width.is_none() {
                row![disk, rule::vertical(1), draft].into()
            } else {
                column![disk, rule::horizontal(1), draft].into()
            }
        } else {
            content
        };
        let label =
            ice_ui::ellipsized::sized_label(&path, Some(colors.text), Fill, style::scaled(13.0));
        // Iced matches children by position. Keep optional notices in the header
        // so showing or clearing a save status never replaces the editor tree.
        let header = column![
            row![
                style::icon_button(
                    lucide::ARROW_LEFT,
                    pt.back_to_files,
                    ButtonStyle::Quiet,
                    Some(Message::Browse)
                ),
                ice_ui::tooltip::tooltip(label, path),
                selection
                    .editor
                    .as_ref()
                    .and_then(|editor| iced_code_editor::selected_lines(editor.cursor()))
                    .map(|_| style::icon_button(
                        lucide::MESSAGE_SQUARE_PLUS,
                        i18n::composer().comment,
                        ButtonStyle::Quiet,
                        Some(Message::Comment(selection.request))
                    )),
                matches!(&selection.preview, Load::Done(Ok(p)) if p.writable()).then(|| {
                    style::icon_button(
                        lucide::SAVE,
                        if selection.editing.saving.is_some() {
                            i18n::common().saving
                        } else {
                            pt.file_save
                        },
                        if selection.editing.dirty {
                            ButtonStyle::Selected
                        } else {
                            ButtonStyle::Quiet
                        },
                        (selection.editing.dirty
                            && selection.editing.saving.is_none()
                            && selection.editing.conflict.is_none())
                        .then_some(Message::Save(selection.request)),
                    )
                }),
                file_actions::is_html(&selection.path).then(|| style::icon_button(
                    lucide::GLOBE,
                    i18n::transcript().open_in_browser,
                    ButtonStyle::Quiet,
                    Some(Message::OpenEntry(
                        selection.path.clone(),
                        file_actions::Open::Browser
                    ))
                )),
                can_copy.then(|| style::icon_button(
                    lucide::COPY,
                    pt.copy_preview_text,
                    ButtonStyle::Quiet,
                    Some(Message::Copy)
                )),
                (!self.remote && matches!(selection.preview, Load::Done(Ok(_))))
                    .then(|| self.editor_menu(colors)),
                self.refresh_button(),
                can_split.then(|| style::icon_button(
                    lucide::FOLDER_TREE,
                    if explorer_width.is_some() {
                        pt.hide_file_explorer
                    } else {
                        pt.show_file_explorer
                    },
                    if explorer_width.is_some() {
                        ButtonStyle::Selected
                    } else {
                        ButtonStyle::Quiet
                    },
                    Some(Message::ToggleExplorer),
                )),
            ]
            .align_y(Center)
            .padding([2, 8])
            .spacing(4),
            rule::horizontal(1),
            self.error(colors),
            selection
                .editing
                .error
                .as_ref()
                .map(|error| style::ui_text(error)
                    .size(style::scaled(12.0))
                    .color(colors.danger)),
            selection
                .editing
                .reloading
                .is_some()
                .then(|| style::ui_text(pt.loading_preview)
                    .size(style::scaled(12.0))
                    .color(colors.muted)),
            (selection.modified() && selection.editing.conflict.is_none()).then(|| row![
                style::ui_text(if selection.editing.saving.is_some() {
                    i18n::common().saving
                } else {
                    pt.file_unsaved
                })
                .size(style::scaled(12.0))
                .color(colors.muted)
                .width(Fill),
                selection.editing.saving.is_none().then(|| style::control(
                    if selection.editing.confirm_discard {
                        pt.confirm_discard_file
                    } else {
                        pt.discard_file
                    },
                    ButtonStyle::Quiet
                )
                .size(Size::Sm)
                .on_press(Message::Discard(selection.request)))
            ]
            .align_y(Center)
            .padding([0, 8])),
        ]
        .width(Fill);
        column![header, content].width(Fill).height(Fill).into()
    }

    fn editor_menu(&self, colors: Colors) -> Element<'_, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let icon = lucide::EXTERNAL_LINK;
        if self.opening_editor.is_some() {
            return style::icon_button(icon, pt.opening_editor, ButtonStyle::Quiet, None);
        }
        let editors = match &self.editors {
            Some(Load::Done(Ok(editors))) if !editors.is_empty() => editors,
            state => {
                let hint = match state {
                    Some(Load::Done(Err(error))) => error,
                    Some(Load::Done(Ok(_))) => pt.no_supported_local_editors,
                    _ => pt.finding_local_editors_ellipsis,
                };
                return style::icon_button(icon, hint, ButtonStyle::Quiet, None);
            }
        };
        let options = column(editors.iter().map(|editor| {
            style::control(locale.open_in_editor(editor.label), ButtonStyle::Plain)
                .size(Size::Sm)
                .width(Fill)
                .on_press(Message::OpenInEditor(editor.id))
                .into()
        }));
        let trigger = style::control_with(icon.sized(15).color(colors.muted), ButtonStyle::Quiet)
            .size(Size::IconSm);
        popover_with_width(
            trigger,
            scrolling::vertical(options, |scroll| {
                scroll
                    .height((editors.len() as f32 * style::scaled(28.0)).min(style::scaled(196.0)))
                    .width(Fill)
            }),
            style::scaled(204.0).min(280.0),
        )
        .align(Align::End)
        .close_on_select(true)
        .into()
    }
}

pub fn mention_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

fn indent(depth: usize) -> f32 {
    depth.min(12) as f32 * 12.0
}

fn preview_content<'a>(
    preview: &'a PreparedPreview,
    editor: Option<&'a text_editor::Content>,
    request: u64,
    colors: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let pt = locale.panels();
    let Some(editor) = editor else {
        return style::ui_text(locale.binary_file_bytes(preview.file.byte_len))
            .size(style::scaled(12.0))
            .color(colors.muted)
            .into();
    };
    let notice = match (preview.file.truncated, preview.shortened_text.is_some()) {
        _ if preview.window.as_ref().is_some_and(|w| w.editable) => None,
        _ if preview.window.as_ref().is_some_and(|w| !w.clipped) => Some(pt.file_read_only.into()),
        (true, shortened) => Some(locale.file_preview_truncated(preview.file.byte_len, shortened)),
        (false, true) => Some(pt.preview_lines_shortened.into()),
        (false, false) if !preview.writable() => Some(pt.file_read_only.into()),
        (false, false) => None,
    };
    let background = colors.background;
    let dark = background.r * 0.2126 + background.g * 0.7152 + background.b * 0.0722 < 0.5;
    let size = iced::Pixels(style::scaled(12.0));
    // Iced counts visible lines by division, while cosmic-text adds their
    // heights. Whole logical pixels keep both counts in sync on redraw.
    let line_height = text::LineHeight::default().to_absolute(size).0.round();
    let digits = (editor.line_count() + preview.offset()).max(1).ilog10() + 1;
    let width = size.0 * 0.67 * digits.max(2) as f32 + 16.0;
    let field = text_editor(editor)
        .font(Font::MONOSPACE)
        .size(size)
        .line_height(iced::Pixels(line_height))
        .padding(iced::Padding::from([4, 2]).left(width))
        .wrapping(text::Wrapping::WordOrGlyph)
        .height(Fill)
        .style(move |theme, status| text_editor::Style {
            background: Color::TRANSPARENT.into(),
            border: iced::Border::default(),
            value: colors.text,
            ..text_editor::default(theme, status)
        })
        .key_binding(move |event| editing::binding(event, request))
        .on_action(move |action| Message::EditorAction(request, action));
    let content: Element<'a, Message> = if let Some(highlighting) = &preview.highlighting {
        field
            .highlight_with::<syntax::EditorHighlighter>(
                syntax::EditorSettings {
                    highlighting: highlighting.clone(),
                    dark,
                },
                syntax::format,
            )
            .into()
    } else {
        field.into()
    };
    let code = Element::new(gutter::Numbered {
        content,
        offset: preview.offset(),
        width,
        size,
        line_height,
        current: editor.cursor().position.line,
        colors,
    });
    column![
        notice.map(|notice| {
            style::ui_text(notice)
                .size(style::scaled(12.0))
                .color(colors.muted)
        }),
        container(code).id("files-editor").width(Fill).height(Fill)
    ]
    .height(Fill)
    .into()
}

fn limit_display(content: &str) -> Option<String> {
    const MAX_LINES: usize = 50_000;
    const MAX_LINE_BYTES: usize = 16 * 1024;
    let mut lines = content.split_inclusive('\n');
    if lines.clone().take(MAX_LINES + 1).count() <= MAX_LINES
        && lines.clone().all(|line| line.len() <= MAX_LINE_BYTES)
    {
        return None;
    }
    let mut display = String::new();
    for line in lines.by_ref().take(MAX_LINES) {
        if line.len() <= MAX_LINE_BYTES {
            display.push_str(line);
        } else {
            display.push_str(&line[..line.floor_char_boundary(MAX_LINE_BYTES)]);
            display.push('…');
            if line.ends_with('\n') {
                display.push('\n');
            }
        }
    }
    Some(display)
}

pub async fn save_remote_file(client: Remote, thread: String, path: PathBuf) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid remote file name")?
        .to_owned();
    let target = ice_desktop_platform::blocking(move || {
        Ok(rfd::FileDialog::new().set_file_name(name).save_file())
    })
    .await?;
    let Some(target) = target else { return Ok(()) };
    let bytes = client
        .workspace_download(&thread, &path.to_string_lossy())
        .await
        .map_err(|error| error.to_string())?;
    tokio::fs::write(target, bytes)
        .await
        .map_err(|error| error.to_string())
}

fn file_request(project: &str, thread: Option<&str>, path: &Path) -> serde_json::Value {
    serde_json::json!({
        "projectId": project,
        "threadId": thread,
        "path": path.to_string_lossy().replace('\\', "/")
    })
}

#[cfg(test)]
mod tests {
    use ice_code_server::local::Session;
    use std::fs;

    use super::*;

    #[tokio::test]
    async fn right_click_an_unselected_entry_adds_that_entry_to_chat()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;

        use iced::{Event, Size, mouse};
        let mut ui = Interface::new(Size::new(500.0, 500.0)).await?;
        let colors = style::Appearance::Light.colors();
        let mut panel = Panel::default();
        let path = PathBuf::from("other file.rs");
        panel.directories.insert(
            PathBuf::new(),
            Load::Done(Ok(vec![
                Entry {
                    path: PathBuf::from("src"),
                    kind: Kind::Directory,
                },
                Entry {
                    path: path.clone(),
                    kind: Kind::File,
                },
            ])),
        );
        let (labels, _) = ui.prepare(panel.view(colors), None);
        let row = labels.at("other file.rs").ok_or("missing file row")?;
        let press = |b| Event::Mouse(mouse::Event::ButtonPressed(b));
        let (_, messages) =
            ui.prepare(panel.view(colors), Some((press(mouse::Button::Right), row)));
        assert!(messages.is_empty());
        let (labels, _) = ui.prepare(panel.view(colors), None);
        let add = labels.at("Add to chat").ok_or("missing file menu")?;
        ui.prepare(panel.view(colors), Some((press(mouse::Button::Left), add)));
        let (_, messages) = ui.prepare(
            panel.view(colors),
            Some((
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                add,
            )),
        );
        assert!(
            matches!(messages.as_slice(), [Message::AddToChat(target)] if target == &path),
            "{messages:?}"
        );
        assert!(panel.selection.is_none());
        Ok(())
    }

    fn editable_panel(path: &Path, text: String) -> Panel {
        let selection = Selection {
            request: 1,
            path: path.to_owned(),
            editor: Some(text_editor::Content::with_text(&text)),
            editing: Default::default(),
            preview: Load::Done(Ok(PreparedPreview {
                supports_edits: false,
                window: None,
                view: Default::default(),
                file: Preview {
                    byte_len: text.len() as u64,
                    text: Some(text),
                    truncated: false,
                    revision: Some("test".into()),
                },
                shortened_text: None,
                highlighting: None,
            })),
        };
        Panel {
            selection: Some(selection),
            ..Panel::default()
        }
    }

    #[tokio::test]
    async fn file_editor_keeps_focus_when_save_status_changes() -> Result<(), &'static str> {
        use ice_ui::test_interface::Interface;
        use iced::{Event, keyboard, mouse};

        let path = Path::new("notes.txt");
        let mut panel = editable_panel(path, String::new());
        let colors = style::Appearance::Light.colors();
        let mut ui = Interface::new(iced::Size::new(720., 360.)).await?;
        let (labels, _) = ui.prepare(panel.view_file(path, colors, 720., None), None);
        let point = labels
            .containers
            .get(&iced::widget::Id::new("files-editor"))
            .ok_or("missing editor")?
            .center();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                panel.view_file(path, colors, 720., None),
                Some((Event::Mouse(event), point)),
            );
            for message in messages {
                let _ = panel.selection.as_mut().ok_or("file")?.apply(message);
            }
        }

        for (letter, code) in [
            ("a", keyboard::key::Code::KeyA),
            ("b", keyboard::key::Code::KeyB),
            ("c", keyboard::key::Code::KeyC),
        ] {
            let event = Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(letter.into()),
                modified_key: keyboard::Key::Character(letter.into()),
                physical_key: keyboard::key::Physical::Code(code),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: Some(letter.into()),
                repeat: false,
            });
            let (_, messages) = ui.prepare(
                panel.view_file(path, colors, 720., None),
                Some((event, point)),
            );
            assert!(
                matches!(messages.as_slice(), [Message::EditorAction(_, action)] if action.is_edit()),
                "editor lost focus while typing {letter}: {messages:?}"
            );
            let selection = panel.selection.as_mut().ok_or("file")?;
            for message in messages {
                let _ = selection.apply(message);
            }
            if letter == "b" {
                selection.editing.saving = Some("ab".into());
                selection.saved(Ok("revision-2".into()));
                assert!(!selection.modified());
            }
        }
        let editor = panel
            .selection
            .as_ref()
            .and_then(|file| file.editor.as_ref())
            .ok_or("editor")?;
        assert_eq!(editor.text(), "abc");
        Ok(())
    }

    #[tokio::test]
    async fn file_uses_the_full_height_with_or_without_the_optional_tree()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;

        let path = PathBuf::from("docs/evidence/data.log");
        let mut panel = editable_panel(&path, "one line of a long document\n".repeat(120));
        panel.directories.insert(
            PathBuf::new(),
            Load::Done(Ok(vec![Entry {
                path: "docs".into(),
                kind: Kind::Directory,
            }])),
        );
        let colors = style::Appearance::Light.colors();
        let mut ui = Interface::new(iced::Size::new(720., 600.)).await?;
        for (width, explorer_width, show_tree) in [
            (720., None, false),
            (720., Some(220), true),
            (312., Some(220), false),
            (720., None, false),
        ] {
            ui.viewport.width = width;
            let (labels, _) =
                ui.prepare(panel.view_file(&path, colors, width, explorer_width), None);
            let content = labels
                .containers
                .get(&iced::widget::Id::new("files-editor"))
                .ok_or("file editor")?;
            assert!(content.y < 60. && content.height > 540., "{content:?}");
            if show_tree {
                assert!(
                    labels
                        .at("docs")
                        .is_some_and(|point| point.x > content.x + content.width)
                );
                assert!((content.width - 480.).abs() < 16., "{content:?}");
            } else {
                assert!(labels.at("docs").is_none());
                assert!(content.width > width - 32., "{content:?}");
            }
        }
        let (labels, _) = ui.prepare(panel.view(colors), None);
        assert!(labels.at("docs").is_some());
        assert!(labels.vertical_scroll.is_empty());
        Ok(())
    }

    #[test]
    fn reverse_selection_at_column_zero_quotes_only_the_edited_lines() -> Result<(), &'static str> {
        use text_editor::{Cursor, Position};
        let mut editor = text_editor::Content::with_text("unsaved 一\nsecond\nnot selected");
        editor.move_to(Cursor {
            position: Position { line: 0, column: 3 },
            selection: Some(Position { line: 2, column: 0 }),
        });
        let panel = Panel {
            selection: Some(Selection {
                request: 5,
                path: "src/main.rs".into(),
                editor: Some(editor),
                preview: Load::Pending(5),
                editing: Default::default(),
            }),
            ..Default::default()
        };
        assert!(panel.comment(4).is_none());
        let reference = panel.comment(5).ok_or("missing selection")?;
        assert_eq!(reference.excerpt(), "unsaved 一\nsecond");
        assert_eq!(reference.label(), "main.rs L1 to L2");
        Ok(())
    }

    #[tokio::test]
    async fn linked_line_is_visible_after_loading_and_retargeting_a_long_file()
    -> Result<(), Box<dyn std::error::Error>> {
        use iced::{
            Pixels, Rectangle, Renderer, Size,
            advanced::{
                layout::{Layout, Limits},
                mouse,
                renderer::{self, Headless},
                widget::Tree,
            },
        };
        let source = "one ordinary line\n".repeat(1700);
        let path = PathBuf::from("notes.txt");
        let preview = PreparedPreview::new(
            Preview {
                byte_len: source.len() as u64,
                text: Some(source),
                truncated: false,
                revision: Some("test".into()),
            },
            &path,
            Path::new(""),
        );
        assert!(preview.writable());
        let mut selection = Selection {
            request: 1,
            path,
            editor: preview.editor(),
            preview: Load::Done(Ok(preview)),
            editing: Default::default(),
        };
        let colors = style::Appearance::Light.colors();
        let mut renderer =
            <Renderer as Headless>::new(Font::MONOSPACE, Pixels(12.0), Some("tiny-skia"))
                .await
                .ok_or("tiny-skia renderer")?;
        let dimensions = Size::new(390, 176);
        let viewport = Size::new(dimensions.width as f32, dimensions.height as f32);
        let bounds = Rectangle::with_size(viewport);
        let mut tree = Tree::empty();
        for (href, line) in [("notes.txt:1537:3", 1537), ("notes.txt#L11C3", 11)] {
            let (file, suffix) = file_actions::parse_link(href).ok_or("missing file link")?;
            assert_eq!(file, selection.path);
            selection.editing.target = file_actions::location(&suffix);
            selection.jump();
            let cursor = selection.editor.as_ref().ok_or("missing editor")?.cursor();
            assert_eq!(cursor.position.line + 1, line);
            assert_eq!(cursor.position.column, 2);
            let Load::Done(Ok(preview)) = &selection.preview else {
                return Err("missing file".into());
            };
            let mut view = preview_content(preview, selection.editor.as_ref(), 1, colors);
            tree.diff(view.as_widget());
            let widget = view.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &Limits::new(viewport, viewport));
            iced::advanced::Renderer::reset(&mut renderer, bounds);
            widget.draw(
                &tree,
                &mut renderer,
                &style::Appearance::Light.theme(),
                &renderer::Style {
                    text_color: colors.text,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &bounds,
            );
            let pixels = renderer.screenshot(dimensions, 1.0, colors.background);
            if let Some(path) = std::env::var_os("ICE_SYNTAX_PREVIEW_CAPTURE") {
                image::save_buffer(
                    PathBuf::from(path).with_extension(format!("line-{line}.png")),
                    &pixels,
                    dimensions.width,
                    dimensions.height,
                    image::ColorType::Rgba8,
                )?;
            }
            // The active line number is the only accent-coloured text in this plain file.
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .any(|(i, pixel)| {
                        i % (dimensions.width as usize) < 44
                            && pixel[2].saturating_sub(pixel[0]) > 80
                    }),
                "line {line} did not scroll into view"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn highlighted_preview_redraws_at_a_fractional_line_boundary()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;
        use iced::{
            Rectangle, Size,
            advanced::{
                layout::{Layout, Limits},
                mouse, renderer,
            },
        };

        let source = "<p>hello</p>\n".repeat(40);
        let preview = PreparedPreview::new(
            Preview {
                byte_len: source.len() as u64,
                text: Some(source),
                truncated: false,
                revision: None,
            },
            Path::new("report.html"),
            Path::new(""),
        );
        let editor = preview.editor().ok_or("expected highlighted HTML")?;
        let appearance = style::Appearance::Light;
        let colors = appearance.colors();

        // The editor gets 405.6 px after padding. At 15.6 px per line, Iced
        // requested line 27 after the first highlight had reshaped only 26.
        let viewport = Size::new(550.0, 413.6);
        let bounds = Rectangle::with_size(viewport);
        let mut ui = Interface::new(viewport).await?;
        for _ in 0..2 {
            let mut view = preview_content(&preview, Some(&editor), 1, colors);
            ui.tree.diff(view.as_widget());
            let widget = view.as_widget_mut();
            let node = widget.layout(&mut ui.tree, &ui.renderer, &Limits::new(viewport, viewport));
            iced::advanced::Renderer::reset(&mut ui.renderer, bounds);
            widget.draw(
                &ui.tree,
                &mut ui.renderer,
                &appearance.theme(),
                &renderer::Style {
                    text_color: colors.text,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &bounds,
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn toml_preview_draws_highlights_and_allows_unsaved_edits()
    -> Result<(), Box<dyn std::error::Error>> {
        use iced::{
            Pixels, Rectangle, Renderer, Size,
            advanced::{
                layout::{Layout, Limits},
                mouse,
                renderer::{self, Headless},
                widget::Tree,
            },
        };

        let sandbox = tempfile::tempdir()?;
        let root = sandbox.path().join("project");
        fs::create_dir(&root)?;
        let source = "# Install with prek\r\nrepos = [\"local\", \"你好\"]\r\n\r\n[[hooks]]\r\nname = \"clang-format\"\r\npass_filenames = false\r\n";
        let path = PathBuf::from("prek.toml");
        fs::write(root.join(&path), source)?;

        let config = ice::config::ConfigFile::new(sandbox.path().join("config.toml"));
        let disabled = ["codex", "claude", "opencode", "pi"]
            .map(|provider| {
                format!("[providers.{provider}]\ndriver = \"{provider}\"\nenabled = false\n")
            })
            .concat();
        fs::write(config.path(), disabled)?;
        let session = Session::open_with_config(&sandbox.path().join("state"), config)?;
        let project = session.open_project(&root, sandbox.path())?;
        let mut panel = Panel::default();
        let checkout = sandbox.path().join("worktree");
        fs::create_dir(&checkout)?;
        fs::write(checkout.join(&path), "checkout revision")?;
        panel.set_checkout(Source::Local(&session), &project.id, Some(&checkout));
        let checkout_files = panel.workspace_files(&session, &project.id)?;
        assert_eq!(
            checkout_files.preview(&path)?.text.as_deref(),
            Some("checkout revision")
        );
        assert!(
            checkout_files
                .list_directory(Path::new(""))?
                .iter()
                .any(|entry| entry.path == path)
        );
        panel.set_checkout(Source::Local(&session), &project.id, None);
        assert_eq!(
            panel
                .workspace_files(&session, &project.id)?
                .preview(&path)?
                .text
                .as_deref(),
            Some(source)
        );
        let _ = panel.open_file_at(
            Source::Local(&session),
            &project.id,
            path.clone(),
            Some((2, 21)),
        );
        let request = panel
            .selection
            .as_ref()
            .ok_or("No preview request")?
            .request;
        let preview = PreparedPreview::new(
            session.preview_project_file(&project.id, &path)?,
            &path,
            &syntax::directory(session.data_directory()),
        );
        assert_eq!(preview.file.text.as_deref(), Some(source));
        assert!(preview.shortened_text.is_none());
        let _ = panel.update(
            Message::PreviewLoaded(request, Ok(preview)),
            Source::Local(&session),
            &project.id,
        );
        let before = panel
            .selection
            .as_ref()
            .and_then(|selected| selected.editor.as_ref())
            .ok_or("Preview did not use Iced TextEditor")?
            .text();
        let editor = panel
            .selection
            .as_ref()
            .and_then(|s| s.editor.as_ref())
            .ok_or("editor")?;
        let at = editor.cursor().position;
        assert_eq!(at.line, 1);
        assert_eq!(at.column, "repos = [\"local\", \"你".len());
        let _ = panel.open_file_at(
            Source::Local(&session),
            &project.id,
            path.clone(),
            Some((1, 1)),
        );
        let _ = panel.update(
            Message::EditorAction(
                request,
                text_editor::Action::Edit(text_editor::Edit::Insert('x')),
            ),
            Source::Local(&session),
            &project.id,
        );
        let selected = panel.selection.as_ref().ok_or("Preview was closed")?;
        assert!(selected.modified());
        assert_ne!(
            selected.editor.as_ref().ok_or("Missing editor")?.text(),
            before
        );
        let _ = panel.update(
            Message::History(request, false),
            Source::Local(&session),
            &project.id,
        );
        assert!(!panel.modified(&path));

        let theme = style::Appearance::Light.theme();
        let colors = style::Appearance::Light.colors();
        let mut renderer =
            <Renderer as Headless>::new(Font::MONOSPACE, Pixels(12.0), Some("tiny-skia"))
                .await
                .ok_or("tiny-skia renderer")?;
        let dimensions = Size::new(500, 180);
        let viewport = Size::new(dimensions.width as f32, dimensions.height as f32);
        let bounds = Rectangle::with_size(viewport);
        iced::advanced::Renderer::reset(&mut renderer, bounds);
        let mut view = panel.view_file(&path, colors, viewport.width, None);
        let mut tree = Tree::new(view.as_widget());
        let widget = view.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &Limits::new(viewport, viewport));
        widget.draw(
            &tree,
            &mut renderer,
            &theme,
            &renderer::Style {
                text_color: colors.text,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &bounds,
        );
        let pixels = renderer.screenshot(dimensions, 1.0, colors.background);
        let (rgba, _) = pixels.as_chunks::<4>();
        assert!(
            rgba.iter().any(|pixel| {
                pixel[1].saturating_sub(pixel[0]) > 25 && pixel[1].saturating_sub(pixel[2]) > 25
            }),
            "TOML string color did not reach the rendered preview"
        );
        assert!(
            rgba.iter().any(|pixel| {
                pixel[0].saturating_sub(pixel[1]) > 30 && pixel[1].saturating_sub(pixel[2]) > 25
            }),
            "TOML key color did not reach the rendered preview"
        );
        if let Some(path) = std::env::var_os("ICE_SYNTAX_PREVIEW_CAPTURE") {
            image::save_buffer(
                path,
                &pixels,
                dimensions.width,
                dimensions.height,
                image::ColorType::Rgba8,
            )?;
        }
        drop(view);
        let local = Source::Local(&session);
        let _ = panel.update(Message::History(request, true), local, &project.id);
        assert!(panel.modified(&path));
        panel.release_cache();
        let _ = panel.resume_file(local, &project.id, path.clone());
        assert!(panel.prevent_close(&path));
        use iced::{Event, keyboard};
        let mut ui = ice_ui::test_interface::Interface::new(viewport).await?;
        let (labels, _) = ui.prepare(panel.view_file(&path, colors, viewport.width, None), None);
        let point = labels
            .containers
            .get(&iced::widget::Id::new("files-editor"))
            .ok_or("missing file editor")?
            .center();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                panel.view_file(&path, colors, viewport.width, None),
                Some((Event::Mouse(event), point)),
            );
            for message in messages {
                let _ = panel.update(message, local, &project.id);
            }
        }
        let save = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character("s".into()),
            modified_key: keyboard::Key::Character("s".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyS),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::COMMAND,
            text: None,
            repeat: false,
        });
        let (_, messages) = ui.prepare(
            panel.view_file(&path, colors, viewport.width, None),
            Some((save, point)),
        );
        assert!(matches!(messages.as_slice(), [Message::Save(id)] if *id == request));
        let task = panel.update(Message::Save(request), local, &project.id);
        let _ = panel.update(
            Message::EditorAction(
                request,
                text_editor::Action::Edit(text_editor::Edit::Insert('y')),
            ),
            local,
            &project.id,
        );
        use iced::futures::StreamExt;
        let mut stream = iced_runtime::task::into_stream(task).ok_or("expected save")?;
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                let _ = panel.update(message, local, &project.id);
            }
        }
        assert_eq!(fs::read_to_string(root.join(&path))?, format!("x{source}"));
        assert!(
            panel.modified(&path),
            "edits made during the save must remain dirty"
        );
        assert_eq!(
            fs::read_to_string(checkout.join(&path))?,
            "checkout revision"
        );
        // Recheck the version the user actually compared, including a third-party
        // change after the first conflict has already been displayed.
        let draft = panel
            .selection
            .as_ref()
            .and_then(|s| s.editor.as_ref())
            .ok_or("draft")?
            .text();
        for (external, message) in [
            ("version two", Message::Save(request)),
            ("version three", Message::Overwrite(request)),
        ] {
            fs::write(root.join(&path), external)?;
            let task = panel.update(message, local, &project.id);
            let mut stream = iced_runtime::task::into_stream(task).ok_or("conflict task")?;
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    let _ = panel.update(message, local, &project.id);
                }
            }
            assert_eq!(fs::read_to_string(root.join(&path))?, external);
            let selection = panel.selection.as_ref().ok_or("draft after conflict")?;
            assert_eq!(
                selection
                    .editing
                    .conflict
                    .as_ref()
                    .ok_or("disk version")?
                    .disk
                    .text(),
                external
            );
            assert_eq!(selection.editor.as_ref().ok_or("my edits")?.text(), draft);
            for width in [370.0, 900.0] {
                ui.viewport.width = width;
                let (labels, _) = ui.prepare(panel.view_file(&path, colors, width, None), None);
                let disk = labels
                    .at(i18n::panels().disk_changed)
                    .ok_or("disk version label")?;
                let mine = labels.at(i18n::panels().my_edits).ok_or("draft label")?;
                if width < 500.0 {
                    assert!(mine.y > disk.y)
                } else {
                    assert!(mine.x > disk.x)
                }
            }
            assert!(
                iced_runtime::task::into_stream(panel.update(
                    Message::Save(request),
                    local,
                    &project.id
                ))
                .is_none()
            );
            panel.release_cache();
            let _ = panel.resume_file(local, &project.id, path.clone());
        }
        let _ = panel.update(Message::Discard(request), local, &project.id);
        let _ = panel.update(Message::Discard(request), local, &project.id);
        let reload = panel
            .selection
            .as_ref()
            .and_then(|s| s.editing.reloading)
            .ok_or("reload request")?;
        let _ = panel.update(
            Message::Reloaded(request, reload, Err("offline".into())),
            local,
            &project.id,
        );
        assert_eq!(
            panel
                .selection
                .as_ref()
                .and_then(|s| s.editor.as_ref())
                .ok_or("retained draft")?
                .text(),
            draft
        );
        let task = panel.update(Message::Overwrite(request), local, &project.id);
        let mut stream = iced_runtime::task::into_stream(task).ok_or("confirmed save")?;
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                let _ = panel.update(message, local, &project.id);
            }
        }
        assert!(!panel.modified(&path));
        assert_eq!(fs::read_to_string(root.join(&path))?, draft);
        session.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn diff_file_reveals_ancestors_and_old_results_are_ignored()
    -> Result<(), Box<dyn std::error::Error>> {
        let sandbox = tempfile::tempdir()?;
        let session = Session::open_with_config(
            &sandbox.path().join("state"),
            ice::config::ConfigFile::new(sandbox.path().join("config.toml")),
        )
        .expect("open the isolated local service");
        let project = |name: &str| -> std::io::Result<String> {
            let root = sandbox.path().join(name);
            fs::create_dir(&root)?;
            Ok(session.open_project(&root, sandbox.path())?.id)
        };
        let first = project("first")?;
        let second = project("second")?;
        let root = PathBuf::new();
        let ancestor = PathBuf::from("src");
        let nested = ancestor.join("nested");
        let file = nested.join("file.txt");
        let mut panel = Panel::default();

        let _ = panel.open(Source::Local(&session), &first);
        let old_root = panel.sequence;
        let _ = panel.open_file(Source::Local(&session), &first, file.clone());
        let Load::Pending(old_preview) = panel
            .selection
            .as_ref()
            .ok_or("missing requested file")?
            .preview
        else {
            panic!("expected a preview request");
        };
        assert!(panel.expanded.contains(&ancestor));
        assert!(panel.expanded.contains(&nested));

        let _ = panel.update(
            Message::DirectoryLoaded(root.clone(), old_root, Err("old result".into())),
            Source::Local(&session),
            &first,
        );
        let Load::Pending(current_root) = panel.directories[&root] else {
            panic!("an older result replaced the current directory request");
        };
        let _ = panel.update(
            Message::DirectoryLoaded(
                root,
                current_root,
                Ok(vec![Entry {
                    path: ancestor.clone(),
                    kind: Kind::Directory,
                }]),
            ),
            Source::Local(&session),
            &first,
        );
        assert!(matches!(
            panel.directories.get(&ancestor),
            Some(Load::Pending(_))
        ));
        assert!(!panel.directories.contains_key(&nested));

        let _ = panel.open(Source::Local(&session), &second);
        assert!(panel.selection.is_none());
        let _ = panel.open_file(Source::Local(&session), &first, file);
        let _ = panel.update(
            Message::PreviewLoaded(old_preview, Err("old result".into())),
            Source::Local(&session),
            &first,
        );
        assert!(matches!(
            panel.selection.map(|file| file.preview),
            Some(Load::Pending(_))
        ));
        Ok(())
    }
}
