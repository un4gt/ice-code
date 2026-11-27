use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use iced::{
    Center, Element, Fill, Task,
    widget::{column, container, row, text},
};
use shadcn_iced::{button::Size, icon::lucide, scroll_area::scroll_area};
use t3coder_server::local::{
    Session,
    diff::{FileChange, FileList, FilePatch, FileStatus, PatchKind, Scope},
};
use tokio::sync::Mutex;

use super::patch;
use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    SetScope(Scope),
    Refresh,
    Select(usize),
    RetryPatch,
    OpenFile,
    FilesLoaded {
        request: u64,
        result: Result<Arc<FileList>, String>,
    },
    PatchLoaded {
        request: u64,
        result: Result<Arc<FilePatch>, String>,
    },
}

pub(super) enum Action {
    None,
    Task(Task<Message>),
    OpenFile(PathBuf),
}

#[derive(Default)]
pub(super) struct Panel {
    project: Option<String>,
    scope: Scope,
    requests: Arc<Requests>,
    files: Load<FileList>,
    selected: Option<usize>,
    patch: Load<FilePatch>,
}

#[derive(Default)]
struct Requests {
    latest: AtomicU64,
    gate: Arc<Mutex<()>>,
}

#[derive(Default)]
enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(Arc<T>),
    Failed(String),
}

impl<T> From<Result<Arc<T>, String>> for Load<T> {
    fn from(result: Result<Arc<T>, String>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

impl Panel {
    pub(super) fn open(&mut self, session: &Session, project_id: &str) -> Task<Message> {
        self.project = Some(project_id.into());
        self.scope = Scope::Changes;
        self.reload(session, project_id)
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        session: &Session,
        project_id: &str,
    ) -> Action {
        if self.project.as_deref() != Some(project_id) {
            return Action::None;
        }
        match message {
            Message::SetScope(scope) if scope != self.scope => {
                self.scope = scope;
                return Action::Task(self.reload(session, project_id));
            }
            Message::Refresh => return Action::Task(self.reload(session, project_id)),
            Message::Select(index) if self.selected != Some(index) => {
                return Action::Task(self.load_patch(session, project_id, index));
            }
            Message::RetryPatch if matches!(self.patch, Load::Failed(_)) => {
                if let Some(index) = self.selected {
                    return Action::Task(self.load_patch(session, project_id, index));
                }
            }
            Message::OpenFile => {
                if let Load::Ready(patch) = &self.patch
                    && let Some(path) = &patch.project_path
                {
                    return Action::OpenFile(path.clone());
                }
            }
            Message::FilesLoaded { request, result } if self.requests.is_latest(request) => {
                self.files = result.into();
            }
            Message::PatchLoaded { request, result } if self.requests.is_latest(request) => {
                self.patch = result.into();
            }
            _ => {}
        }
        Action::None
    }

    fn reload(&mut self, session: &Session, project_id: &str) -> Task<Message> {
        self.files = Load::Loading;
        self.selected = None;
        self.patch = Load::Idle;
        let session = session.clone();
        let project_id = project_id.to_owned();
        let scope = self.scope;
        self.requests.read(
            move || session.diff_files(&project_id, scope),
            |request, result| Message::FilesLoaded { request, result },
        )
    }

    fn load_patch(&mut self, session: &Session, project_id: &str, index: usize) -> Task<Message> {
        let Load::Ready(list) = &self.files else {
            return Task::none();
        };
        if index >= list.files().len() {
            return Task::none();
        }
        self.selected = Some(index);
        self.patch = Load::Loading;
        let list = list.clone();
        let session = session.clone();
        let project_id = project_id.to_owned();
        self.requests.read(
            move || session.diff_patch(&project_id, &list, index),
            |request, result| Message::PatchLoaded { request, result },
        )
    }

    pub(super) fn view(
        &self,
        colors: Colors,
        layout: crate::app::settings::DiffLayout,
    ) -> Element<'_, Message> {
        let toolbar = row![
            scope_button(Scope::Changes, "Changes", self.scope),
            scope_button(Scope::Uncommitted, "Uncommitted", self.scope),
            iced::widget::Space::new().width(Fill),
            style::icon_button(
                lucide::REFRESH_CW,
                "Refresh changes",
                ButtonStyle::Quiet,
                Some(Message::Refresh),
            ),
        ]
        .align_y(Center)
        .spacing(4);
        let mut body = column![toolbar].spacing(8);
        match &self.files {
            Load::Idle | Load::Loading => {
                body = body.push(notice("Loading changes…", colors));
            }
            Load::Failed(error) => body = body.push(error_notice(error, colors)),
            Load::Ready(list) => {
                let mut base = format!("Base · {}", list.base_label());
                if let Some(id) = list.base_commit() {
                    base.push_str(" · ");
                    base.push_str(&id.to_string()[..7]);
                }
                body = body.push(notice(base, colors));
                if list.truncated || list.rename_detection_limited {
                    let limit = match (list.truncated, list.rename_detection_limited) {
                        (true, true) => "File list and rename detection reached their limits.",
                        (true, false) => "Showing the first 500 changed files.",
                        _ => "Rename detection reached its limit.",
                    };
                    body = body.push(notice(limit, colors));
                }
                if list.worktree_verification_limited {
                    body = body.push(notice(
                        "Some staged changes could not be checked against the worktree.",
                        colors,
                    ));
                }
                if list.files().is_empty() {
                    body = body.push(notice("No changed files.", colors));
                } else {
                    let files = column(list.files().iter().enumerate().map(|(index, file)| {
                        file_row(index, file, self.selected == Some(index), colors)
                    }));
                    body = body.push(
                        scroll_area(files)
                            .width(Fill)
                            .height((list.files().len() as f32 * 32.0).min(192.0)),
                    );
                    if let Some(file) = self.selected.and_then(|index| list.files().get(index)) {
                        body = body.push(self.patch_view(file, colors, layout));
                    } else {
                        body = body.push(notice("Select a file to view its diff.", colors));
                    }
                }
            }
        }
        container(body.width(Fill).height(Fill)).padding(9).into()
    }

    fn patch_view(
        &self,
        file: &FileChange,
        colors: Colors,
        layout: crate::app::settings::DiffLayout,
    ) -> Element<'_, Message> {
        let data = match &self.patch {
            Load::Ready(data) => Some(data),
            _ => None,
        };
        let mut header = row![
            container(
                text(file_name(file))
                    .size(12)
                    .font(shadcn_iced::font::semibold())
                    .color(colors.text)
                    .wrapping(text::Wrapping::None)
            )
            .width(Fill)
            .clip(true)
        ]
        .align_y(Center)
        .spacing(6);
        if let Some(data) = data {
            if let PatchKind::Text { added, removed } = data.kind {
                header = header
                    .push(text(format!("+{added}")).size(11).color(colors.success))
                    .push(text(format!("−{removed}")).size(11).color(colors.danger));
            }
            if data.project_path.is_some() {
                header = header.push(
                    style::control("Open file", ButtonStyle::Quiet)
                        .size(Size::Sm)
                        .text_size(12.0)
                        .on_press(Message::OpenFile),
                );
            }
        }
        let mut body = column![header].spacing(5);
        match &self.patch {
            Load::Idle | Load::Loading => body = body.push(notice("Loading patch…", colors)),
            Load::Failed(error) => {
                body = body.push(error_notice(error, colors)).push(
                    style::control("Retry patch", ButtonStyle::Quiet)
                        .size(Size::Sm)
                        .text_size(12.0)
                        .on_press(Message::RetryPatch),
                );
            }
            Load::Ready(data) => {
                let label = match data.kind {
                    PatchKind::Text { .. } => None,
                    PatchKind::Metadata => Some("File metadata changed."),
                    PatchKind::Binary => Some("Binary file changed."),
                    PatchKind::TooLarge => Some("This file is too large to display a patch."),
                };
                if let Some(label) = label {
                    body = body.push(notice(label, colors));
                }
                if data.truncated {
                    body = body.push(notice(
                        "The patch preview reached its display limit.",
                        colors,
                    ));
                }
                if !data.contents.is_empty() {
                    body = body.push(patch::with_layout(&data.contents, layout, colors));
                }
            }
        }
        body.height(Fill).width(Fill).into()
    }
}

impl Requests {
    fn is_latest(&self, request: u64) -> bool {
        self.latest.load(Ordering::Relaxed) == request
    }

    fn read<T: Send + Sync + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
        message: impl Fn(u64, Result<Arc<T>, String>) -> Message + Send + 'static,
    ) -> Task<Message> {
        let request = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        let requests = self.clone();
        Task::perform(
            async move {
                let guard = requests.gate.clone().lock_owned().await;
                if !requests.is_latest(request) {
                    return Err("Diff request superseded".into());
                }
                // Keep the guard with libgit2's blocking work, even if the UI task is dropped.
                backend::blocking(move || {
                    let _guard = guard;
                    work().map(Arc::new)
                })
                .await
            },
            move |result| message(request, result),
        )
    }
}

fn scope_button(scope: Scope, label: &'static str, active: Scope) -> Element<'static, Message> {
    let style = if scope == active {
        ButtonStyle::Selected
    } else {
        ButtonStyle::Quiet
    };
    style::control(label, style)
        .size(Size::Sm)
        .text_size(12.0)
        .on_press(Message::SetScope(scope))
        .into()
}

fn file_row(
    index: usize,
    file: &FileChange,
    active: bool,
    colors: Colors,
) -> Element<'static, Message> {
    let (label, tone) = match file.status() {
        FileStatus::Added => ("A", colors.success),
        FileStatus::Deleted => ("D", colors.danger),
        FileStatus::Modified => ("M", colors.text),
        FileStatus::Renamed => ("R", colors.accent),
        FileStatus::Copied => ("C", colors.accent),
        FileStatus::Untracked => ("?", colors.success),
        FileStatus::TypeChanged => ("T", colors.accent),
        FileStatus::Unreadable | FileStatus::Conflicted => ("!", colors.danger),
    };
    let name = container(
        text(file_name(file))
            .size(12)
            .color(colors.text)
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .clip(true);
    let content = row![text(label).size(12).color(tone).width(13), name]
        .align_y(Center)
        .spacing(6);
    let style = if active {
        ButtonStyle::Selected
    } else {
        ButtonStyle::Plain
    };
    style::control_with(content, style)
        .size(Size::Sm)
        .padding_x(7.0)
        .width(Fill)
        .on_press(Message::Select(index))
        .into()
}

fn file_name(file: &FileChange) -> String {
    fn display(path: &[u8]) -> String {
        match std::str::from_utf8(path) {
            Ok(path) => path.escape_debug().to_string(),
            Err(_) => path.escape_ascii().to_string(),
        }
    }

    match (file.old_path(), file.new_path()) {
        (Some(old), Some(new)) if old != new => format!("{} → {}", display(old), display(new)),
        (Some(path), _) | (_, Some(path)) => display(path),
        _ => String::new(),
    }
}

fn notice<'a>(label: impl text::IntoFragment<'a>, colors: Colors) -> Element<'a, Message> {
    text(label).size(12).color(colors.muted).into()
}

fn error_notice(error: &str, colors: Colors) -> Element<'_, Message> {
    text(error)
        .size(12)
        .color(colors.danger)
        .wrapping(text::Wrapping::Glyph)
        .into()
}
