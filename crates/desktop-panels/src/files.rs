use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use ice::editors::{Editor, installed_editors};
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
    Copy,
    Browse,
    ToggleExplorer,
    ResizeExplorer(u16),
    Scrolled(scrollable::AbsoluteOffset),
    OpenInEditor(&'static str),
    DirectoryLoaded(PathBuf, u64, Result<Vec<Entry>, String>),
    PreviewLoaded(u64, Result<PreparedPreview, String>),
    EditorAction(u64, text_editor::Action),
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
}

#[derive(Clone, Debug)]
pub struct PreparedPreview {
    file: Preview,
    display: Option<String>,
    shortened: bool,
    highlighting: Option<syntax::Highlighting>,
}

impl PreparedPreview {
    fn new(file: Preview, path: &Path, directory: &Path) -> Self {
        let Some(text) = file.text.as_deref().filter(|text| !text.is_empty()) else {
            return Self {
                file,
                display: None,
                shortened: false,
                highlighting: None,
            };
        };
        let normalized = if text.contains('\r') {
            Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(text)
        };
        let shortened_text = limit_display(&normalized);
        let shortened = shortened_text.is_some();
        let highlighting = syntax::highlight(
            path,
            shortened_text.as_deref().unwrap_or(&normalized),
            directory,
        );
        let display = shortened_text.or(match normalized {
            Cow::Owned(text) => Some(text),
            Cow::Borrowed(_) => None,
        });
        Self {
            file,
            display,
            shortened,
            highlighting,
        }
    }

    fn displayed_text(&self) -> Option<&str> {
        self.display.as_deref().or(self.file.text.as_deref())
    }

    fn editor(&self) -> Option<text_editor::Content> {
        self.highlighting.as_ref()?;
        self.displayed_text().map(text_editor::Content::with_text)
    }
}

#[derive(Default)]
pub struct Panel {
    scope: Option<(Uuid, String)>,
    checkout: Option<PathBuf>,
    sequence: u64,
    expanded: HashSet<PathBuf>,
    directories: HashMap<PathBuf, Load<Vec<Entry>>>,
    tree_scroll: super::Scroll,
    selection: Option<Selection>,
    editors: Option<Load<Vec<Editor>>>,
    opening_editor: Option<u64>,
    editor_error: Option<String>,
}

impl Panel {
    pub fn set_checkout(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project: &str,
        path: Option<&Path>,
    ) {
        self.set_scope(session, project);
        if self.checkout.as_deref() == path {
            return;
        }
        self.checkout = path.map(Path::to_owned);
        self.directories.clear();
        self.expanded.clear();
        self.tree_scroll = Default::default();
        self.selection = None;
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

    pub fn open(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
    ) -> Task<Message> {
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
        session: &dyn ice::client::ProjectService,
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
        self.select(session, project_id, path)
    }

    pub fn close_file(&mut self, path: &Path) {
        if self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.path == path)
        {
            self.selection = None;
            self.opening_editor = None;
            self.editor_error = None;
        }
    }

    pub fn open_file(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        self.set_scope(session, project_id);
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
        Task::batch([
            self.load_directory(session, project_id, PathBuf::new()),
            self.select(session, project_id, path),
        ])
    }

    pub fn update(
        &mut self,
        message: Message,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
    ) -> Task<Message> {
        if !self.matches_scope(session, project_id) {
            return Task::none();
        }
        match message {
            // Routed by the right panel, which owns the tabs and their layout.
            Message::AddToChat(_)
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
                return self.open_entry(session, project_id, relative, action);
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
                    .map(|path| self.select(session, project_id, path))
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
                }
            }
            Message::EditorAction(request, action) => {
                if !action.is_edit()
                    && let Some(editor) = self
                        .selection
                        .as_mut()
                        .filter(|selection| selection.request == request)
                        .and_then(|selection| selection.editor.as_mut())
                {
                    editor.perform(action);
                }
            }
            Message::Copy => {
                if let Some(Selection {
                    preview: Load::Done(Ok(preview)),
                    ..
                }) = &self.selection
                    && let Some(text) = &preview.file.text
                {
                    return clipboard::write(text.clone());
                }
            }
            Message::OpenInEditor(id) => return self.launch_editor(session, project_id, id),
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

    fn matches_scope(&self, session: &dyn ice::client::ProjectService, project_id: &str) -> bool {
        self.scope.as_ref().is_some_and(|(environment, project)| {
            *environment == session.environment().id && project == project_id
        })
    }

    fn set_scope(&mut self, session: &dyn ice::client::ProjectService, project_id: &str) {
        if !self.matches_scope(session, project_id) {
            *self = Self {
                scope: Some((session.environment().id, project_id.to_owned())),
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
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        let request = self.next_request();
        self.directories
            .insert(path.clone(), Load::Pending(request));
        let files = self.workspace_files(session, project_id);
        let directory = path.clone();
        Task::perform(
            ice_desktop_platform::blocking(move || files?.list_directory(&directory)),
            move |result| Message::DirectoryLoaded(path, request, result),
        )
    }

    fn select(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        let request = self.next_request();
        self.selection = Some(Selection {
            request,
            path: path.clone(),
            preview: Load::Pending(request),
            editor: None,
        });
        self.opening_editor = None;
        self.editor_error = None;
        let files = self.workspace_files(session, project_id);
        let syntax_directory = syntax::directory(session.data_directory());
        let preview = Task::perform(
            ice_desktop_platform::blocking(move || {
                let file = files?.preview(&path)?;
                Ok(PreparedPreview::new(file, &path, &syntax_directory))
            }),
            move |result| Message::PreviewLoaded(request, result),
        );
        Task::batch([preview, self.discover_editors(), self.tree_scroll.restore()])
    }

    fn discover_editors(&mut self) -> Task<Message> {
        if self.editors.is_some() {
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
        self.selection = None;
        self.editors = None;
        self.opening_editor = None;
        self.editor_error = None;
    }

    pub fn invalidate_language(&mut self, language: &'static str) {
        if self.selection.as_ref().is_some_and(|selection| {
            syntax::package_for_path(&selection.path).is_some_and(|package| package.id == language)
        }) {
            self.sequence = self.sequence.wrapping_add(1);
            self.selection = None;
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
            && self.matches_scope(session, project_id)
            && syntax::package_for_path(path).is_some_and(|package| package.id == language)
        {
            return self.select(session, project_id, path.clone());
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
            let mut actions = menu()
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
        let label =
            ice_ui::ellipsized::sized_label(&path, Some(colors.text), Fill, style::scaled(13.0));
        column![
            row![
                style::icon_button(
                    lucide::ARROW_LEFT,
                    pt.back_to_files,
                    ButtonStyle::Quiet,
                    Some(Message::Browse)
                ),
                ice_ui::tooltip::tooltip(label, path),
                can_copy.then(|| style::icon_button(
                    lucide::COPY,
                    pt.copy_preview_text,
                    ButtonStyle::Quiet,
                    Some(Message::Copy)
                )),
                matches!(selection.preview, Load::Done(Ok(_))).then(|| self.editor_menu(colors)),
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
            content,
        ]
        .width(Fill)
        .height(Fill)
        .into()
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
    let Some(content) = preview.displayed_text() else {
        return style::ui_text(locale.binary_file_bytes(preview.file.byte_len))
            .size(style::scaled(12.0))
            .color(colors.muted)
            .into();
    };
    if content.is_empty() {
        return style::ui_text(pt.empty_file)
            .size(style::scaled(12.0))
            .color(colors.muted)
            .into();
    }
    let notice = match (preview.file.truncated, preview.shortened) {
        (true, shortened) => Some(locale.file_preview_truncated(preview.file.byte_len, shortened)),
        (false, true) => Some(pt.preview_lines_shortened.into()),
        (false, false) => None,
    };
    let code: Element<'a, Message> =
        if let (Some(editor), Some(highlighting)) = (editor, &preview.highlighting) {
            let background = colors.background;
            let dark = background.r * 0.2126 + background.g * 0.7152 + background.b * 0.0722 < 0.5;
            let size = iced::Pixels(style::scaled(12.0));
            // Iced counts visible lines by division, while cosmic-text adds their
            // heights. Whole logical pixels keep both counts in sync on redraw.
            let line_height = text::LineHeight::default().to_absolute(size);
            text_editor(editor)
                .font(Font::MONOSPACE)
                .size(size)
                .line_height(iced::Pixels(line_height.0.round()))
                .padding([4, 2])
                .wrapping(text::Wrapping::WordOrGlyph)
                .height(Fill)
                .style(move |theme, status| text_editor::Style {
                    background: Color::TRANSPARENT.into(),
                    border: iced::Border::default(),
                    value: colors.text,
                    ..text_editor::default(theme, status)
                })
                .highlight_with::<syntax::EditorHighlighter>(
                    syntax::EditorSettings {
                        highlighting: highlighting.clone(),
                        dark,
                    },
                    syntax::format,
                )
                .on_action(move |action| Message::EditorAction(request, action))
                .into()
        } else {
            let text = text(content)
                .font(Font::MONOSPACE)
                .size(style::scaled(12.0))
                .wrapping(text::Wrapping::None)
                .color(colors.text);
            scrolling::smooth(
                scrollable(container(text).padding([4, 2]))
                    .direction(scrollable::Direction::Both {
                        vertical: scrollable::Scrollbar::new(),
                        horizontal: scrollable::Scrollbar::new(),
                    })
                    .style(scrolling::style)
                    .width(Fill)
                    .height(Fill),
            )
        };
    column![
        notice.map(|notice| {
            style::ui_text(notice)
                .size(style::scaled(12.0))
                .color(colors.muted)
        }),
        code
    ]
    .height(Fill)
    .into()
}

fn limit_display(content: &str) -> Option<String> {
    const MAX_LINES: usize = 1200;
    const MAX_LINE_BYTES: usize = 1024;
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

    #[tokio::test]
    async fn file_uses_the_full_height_with_or_without_the_optional_tree()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;

        let path = PathBuf::from("docs/evidence/data.log");
        let text = "one line of a long document\n".repeat(120);
        let mut panel = Panel::default();
        panel.directories.insert(
            PathBuf::new(),
            Load::Done(Ok(vec![Entry {
                path: "docs".into(),
                kind: Kind::Directory,
            }])),
        );
        panel.selection = Some(Selection {
            request: 1,
            path: path.clone(),
            editor: None,
            preview: Load::Done(Ok(PreparedPreview {
                file: Preview {
                    byte_len: text.len() as u64,
                    text: Some(text),
                    truncated: false,
                },
                display: None,
                shortened: false,
                highlighting: None,
            })),
        });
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
            let content = &labels
                .vertical_scroll
                .first()
                .ok_or("file scroll area")?
                .bounds;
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
    async fn toml_preview_draws_highlights_and_rejects_edits()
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
        panel.set_checkout(&session, &project.id, Some(&checkout));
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
        panel.set_checkout(&session, &project.id, None);
        assert_eq!(
            panel
                .workspace_files(&session, &project.id)?
                .preview(&path)?
                .text
                .as_deref(),
            Some(source)
        );
        let _ = panel.open_file(&session, &project.id, path.clone());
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
        assert!(!preview.shortened);
        let _ = panel.update(
            Message::PreviewLoaded(request, Ok(preview)),
            &session,
            &project.id,
        );
        let before = panel
            .selection
            .as_ref()
            .and_then(|selected| selected.editor.as_ref())
            .ok_or("Preview did not use Iced TextEditor")?
            .text();
        let _ = panel.update(
            Message::EditorAction(
                request,
                text_editor::Action::Edit(text_editor::Edit::Insert('x')),
            ),
            &session,
            &project.id,
        );
        let selected = panel.selection.as_ref().ok_or("Preview was closed")?;
        assert_eq!(
            selected.editor.as_ref().ok_or("Missing editor")?.text(),
            before
        );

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

        let _ = panel.open(&session, &first);
        let old_root = panel.sequence;
        let _ = panel.open_file(&session, &first, file.clone());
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
            &session,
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
            &session,
            &first,
        );
        assert!(matches!(
            panel.directories.get(&ancestor),
            Some(Load::Pending(_))
        ));
        assert!(!panel.directories.contains_key(&nested));

        let _ = panel.open(&session, &second);
        assert!(panel.selection.is_none());
        let _ = panel.open_file(&session, &first, file);
        let _ = panel.update(
            Message::PreviewLoaded(old_preview, Err("old result".into())),
            &session,
            &first,
        );
        assert!(matches!(
            panel.selection.map(|file| file.preview),
            Some(Load::Pending(_))
        ));
        Ok(())
    }
}
