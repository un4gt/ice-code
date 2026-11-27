use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use iced::{
    Center, Element, Fill, Font, Length, Task, clipboard,
    widget::{Column, Space, column, container, row, rule, scrollable, text},
};
use shadcn_iced::{
    button::Size, icon::lucide, popover::popover_with_width, primitive::Align,
    scroll_area::scroll_area,
};
use t3coder_server::local::{
    Editor, Session,
    files::{Entry, Kind, Preview},
    installed_editors,
};
use uuid::Uuid;

use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    ToggleDirectory(PathBuf),
    Select(PathBuf),
    Refresh,
    Copy,
    OpenInEditor(&'static str),
    DirectoryLoaded(PathBuf, u64, Result<Vec<Entry>, String>),
    PreviewLoaded(u64, Result<Preview, String>),
    EditorsLoaded(u64, Result<Vec<Editor>, String>),
    EditorOpened(u64, Result<(), String>),
}

enum Load<T> {
    Pending(u64),
    Done(Result<T, String>),
}

struct Selection {
    path: PathBuf,
    preview: Load<Preview>,
    display: Option<String>,
}

#[derive(Default)]
pub(super) struct Panel {
    scope: Option<(Uuid, String)>,
    sequence: u64,
    expanded: HashSet<PathBuf>,
    directories: HashMap<PathBuf, Load<Vec<Entry>>>,
    selection: Option<Selection>,
    editors: Option<Load<Vec<Editor>>>,
    opening_editor: Option<u64>,
    editor_error: Option<String>,
}

impl Panel {
    pub(super) fn open(&mut self, session: &Session, project_id: &str) -> Task<Message> {
        self.set_scope(session, project_id);
        if self.directories.contains_key(Path::new("")) {
            Task::none()
        } else {
            self.load_directory(session, project_id, PathBuf::new())
        }
    }

    pub(super) fn open_file(
        &mut self,
        session: &Session,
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

    pub(super) fn update(
        &mut self,
        message: Message,
        session: &Session,
        project_id: &str,
    ) -> Task<Message> {
        if !self.matches_scope(session, project_id) {
            return Task::none();
        }
        match message {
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
            Message::Select(path) => return self.select(session, project_id, path),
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
                return Task::batch([directory, preview]);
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
                    selection.display = result
                        .as_ref()
                        .ok()
                        .and_then(|preview| preview.text.as_deref())
                        .and_then(limit_display);
                    selection.preview = Load::Done(result);
                }
            }
            Message::Copy => {
                if let Some(Selection {
                    preview: Load::Done(Ok(preview)),
                    ..
                }) = &self.selection
                    && let Some(text) = &preview.text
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

    fn matches_scope(&self, session: &Session, project_id: &str) -> bool {
        self.scope.as_ref().is_some_and(|(environment, project)| {
            *environment == session.environment().id && project == project_id
        })
    }

    fn set_scope(&mut self, session: &Session, project_id: &str) {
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
        session: &Session,
        project_id: &str,
        path: PathBuf,
    ) -> Task<Message> {
        let request = self.next_request();
        self.directories
            .insert(path.clone(), Load::Pending(request));
        let session = session.clone();
        let project = project_id.to_owned();
        let directory = path.clone();
        Task::perform(
            backend::blocking(move || session.list_project_directory(&project, &directory)),
            move |result| Message::DirectoryLoaded(path, request, result),
        )
    }

    fn select(&mut self, session: &Session, project_id: &str, path: PathBuf) -> Task<Message> {
        let request = self.next_request();
        self.selection = Some(Selection {
            path: path.clone(),
            preview: Load::Pending(request),
            display: None,
        });
        self.opening_editor = None;
        self.editor_error = None;
        let session = session.clone();
        let project = project_id.to_owned();
        let preview = Task::perform(
            backend::blocking(move || session.preview_project_file(&project, &path)),
            move |result| Message::PreviewLoaded(request, result),
        );
        if self.editors.is_some() {
            return preview;
        }
        let request = self.next_request();
        self.editors = Some(Load::Pending(request));
        Task::batch([
            preview,
            Task::perform(
                backend::blocking(|| Ok(installed_editors())),
                move |result| Message::EditorsLoaded(request, result),
            ),
        ])
    }

    fn launch_editor(&mut self, session: &Session, project_id: &str, id: &str) -> Task<Message> {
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
        let path = path.clone();
        let request = self.next_request();
        self.opening_editor = Some(request);
        self.editor_error = None;
        let session = session.clone();
        let project = project_id.to_owned();
        Task::perform(
            backend::blocking(move || session.open_project_file(&project, &path, &editor)),
            move |result| Message::EditorOpened(request, result),
        )
    }

    pub(super) fn view(&self, colors: Colors) -> Element<'_, Message> {
        let refresh = style::icon_button(
            lucide::REFRESH_CW,
            "Refresh files",
            ButtonStyle::Quiet,
            Some(Message::Refresh),
        );
        let tree = self.tree(
            Column::new().spacing(2).width(Fill),
            Path::new(""),
            0,
            colors,
        );
        let tree_height = if self.selection.is_some() {
            Length::FillPortion(2)
        } else {
            Fill
        };
        let directory = scroll_area(tree).height(Fill).width(Fill);
        column![
            row![Space::new().width(Fill), refresh].padding([2, 8]),
            container(directory)
                .padding([0, 8])
                .width(Fill)
                .height(tree_height),
            self.selection.as_ref().map(|selection| {
                column![rule::horizontal(1), self.preview(selection, colors)]
                    .height(Length::FillPortion(3))
            }),
        ]
        .spacing(4)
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
        let entries = match self.directories.get(path) {
            Some(Load::Done(Ok(entries))) if !entries.is_empty() => entries,
            list => {
                let label = match list {
                    Some(Load::Done(Err(error))) => text(error).color(colors.danger),
                    Some(Load::Done(Ok(_))) => text("Empty directory").color(colors.muted),
                    _ => text("Loading files…").color(colors.muted),
                };
                return tree
                    .push(row![Space::new().width(indent(depth)), label.size(12)].padding([4, 6]));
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
                    text(name).size(13).color(colors.text).width(Fill)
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
            tree = tree.push(row![Space::new().width(indent(depth)), button]);
            if expanded {
                tree = self.tree(tree, &entry.path, depth + 1, colors);
            }
        }
        tree
    }

    fn preview<'a>(&'a self, selection: &'a Selection, colors: Colors) -> Element<'a, Message> {
        let path = selection.path.to_string_lossy();
        let can_copy =
            matches!(&selection.preview, Load::Done(Ok(preview)) if preview.text.is_some());
        let body: Element<'_, Message> = match &selection.preview {
            Load::Pending(_) => text("Loading preview…").size(13).color(colors.muted).into(),
            Load::Done(Err(error)) => text(error).size(13).color(colors.danger).into(),
            Load::Done(Ok(preview)) => {
                preview_content(preview, selection.display.as_deref(), colors)
            }
        };
        column![
            row![
                text(path).size(13).color(colors.text).width(Fill),
                can_copy.then(|| style::icon_button(
                    lucide::COPY,
                    "Copy preview text",
                    ButtonStyle::Quiet,
                    Some(Message::Copy)
                )),
                matches!(selection.preview, Load::Done(Ok(_))).then(|| self.editor_menu(colors)),
            ]
            .align_y(Center)
            .spacing(4),
            self.editor_error
                .as_ref()
                .map(|error| text(error).size(12).color(colors.danger)),
            body,
        ]
        .spacing(5)
        .padding([3, 8])
        .height(Fill)
        .into()
    }

    fn editor_menu(&self, colors: Colors) -> Element<'_, Message> {
        let icon = lucide::EXTERNAL_LINK;
        if self.opening_editor.is_some() {
            return style::icon_button(icon, "Opening editor…", ButtonStyle::Quiet, None);
        }
        let editors = match &self.editors {
            Some(Load::Done(Ok(editors))) if !editors.is_empty() => editors,
            state => {
                let hint = match state {
                    Some(Load::Done(Err(error))) => error,
                    Some(Load::Done(Ok(_))) => "No supported local editors detected",
                    _ => "Finding local editors…",
                };
                return style::icon_button(icon, hint, ButtonStyle::Quiet, None);
            }
        };
        let options = column(editors.iter().map(|editor| {
            style::control(format!("Open in {}", editor.label), ButtonStyle::Plain)
                .size(Size::Sm)
                .width(Fill)
                .on_press(Message::OpenInEditor(editor.id))
                .into()
        }));
        let trigger = style::control_with(icon.sized(15).color(colors.muted), ButtonStyle::Quiet)
            .size(Size::IconSm);
        popover_with_width(
            trigger,
            scroll_area(options)
                .height((editors.len() as f32 * 28.0).min(196.0))
                .width(Fill),
            204.0,
        )
        .align(Align::End)
        .close_on_select(true)
        .into()
    }
}

fn indent(depth: usize) -> f32 {
    depth.min(12) as f32 * 12.0
}

fn preview_content<'a>(
    preview: &'a Preview,
    display: Option<&'a str>,
    colors: Colors,
) -> Element<'a, Message> {
    let Some(content) = preview.text.as_deref() else {
        return text(format!(
            "Binary or non-UTF-8 file · {} bytes",
            preview.byte_len
        ))
        .size(12)
        .color(colors.muted)
        .into();
    };
    if content.is_empty() {
        return text("Empty file").size(12).color(colors.muted).into();
    }
    let notice = match (preview.truncated, display.is_some()) {
        (true, true) => Some(format!(
            "First 1 MiB of {} bytes · Some lines shortened or omitted",
            preview.byte_len
        )),
        (true, false) => Some(format!("First 1 MiB of {} bytes", preview.byte_len)),
        (false, true) => Some("Some lines shortened or omitted in the preview".into()),
        (false, false) => None,
    };
    let code = text(display.unwrap_or(content))
        .font(Font::MONOSPACE)
        .size(12)
        .wrapping(text::Wrapping::None)
        .color(colors.text);
    column![
        notice.map(|notice| text(notice).size(12).color(colors.muted)),
        scrollable(container(code).padding([4, 2]))
            .direction(scrollable::Direction::Both {
                vertical: scrollable::Scrollbar::new(),
                horizontal: scrollable::Scrollbar::new(),
            })
            .width(Fill)
            .height(Fill),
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
    use std::fs;

    use super::*;

    #[tokio::test]
    async fn diff_file_reveals_ancestors_and_old_results_are_ignored() {
        let sandbox = tempfile::tempdir().unwrap();
        let session = Session::open_with_config(
            &sandbox.path().join("state"),
            t3coder_core::config::ConfigFile::new(sandbox.path().join("config.toml")),
        )
        .expect("open the isolated local service");
        let project = |name| {
            let root = sandbox.path().join(name);
            fs::create_dir(&root).unwrap();
            session.open_project(&root, sandbox.path()).unwrap().id
        };
        let first = project("first");
        let second = project("second");
        let root = PathBuf::new();
        let ancestor = PathBuf::from("src");
        let nested = ancestor.join("nested");
        let file = nested.join("file.txt");
        let mut panel = Panel::default();

        let _ = panel.open(&session, &first);
        let old_root = panel.sequence;
        let _ = panel.open_file(&session, &first, file.clone());
        let Load::Pending(old_preview) = panel.selection.as_ref().unwrap().preview else {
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
        assert!(matches!(panel.selection.unwrap().preview, Load::Pending(_)));
    }
}
