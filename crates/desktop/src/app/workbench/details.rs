use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

use iced::{
    Center, Element, Fill, Task, clipboard,
    widget::{Space, column, container, row, scrollable, text},
};
use t3coder_core::orchestration::{RunStatus, Thread};

use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors, Icon},
};

mod repository;

use repository::Repository;

pub(super) const WIDTH: f32 = 280.0;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    OpenFolder(PathBuf),
    OpenEditor(PathBuf),
    Copy(PathBuf),
    Opened(Result<(), String>),
    ToggleChanges,
    Refresh,
    Inspected {
        request: u64,
        result: Result<Option<Repository>, String>,
    },
}

#[derive(Default)]
pub(super) struct Details {
    visible: Option<bool>,
    path: Option<PathBuf>,
    completed_at: Option<String>,
    repository: Option<Repository>,
    changes: bool,
    request: u64,
    error: Option<String>,
}

impl Details {
    pub(super) fn visible(&self, default: bool) -> bool {
        self.visible.unwrap_or(default)
    }

    pub(super) fn use_preference(&mut self) {
        self.visible = None;
    }

    pub(super) fn branch(&self) -> Option<&str> {
        self.repository.as_ref().map(|repo| repo.branch.as_str())
    }

    pub(super) fn sync(&mut self, path: Option<&Path>, thread: Option<&Thread>) -> Task<Message> {
        let completion = thread
            .and_then(|thread| thread.runs.last())
            .and_then(|run| run.completed_at.as_deref());
        if self.path.as_deref() != path {
            self.path = path.map(Path::to_owned);
            self.completed_at = completion.map(str::to_owned);
            self.repository = None;
            self.changes = false;
            self.error = None;
            return self.inspect();
        }
        if completion.is_some() && self.completed_at.as_deref() != completion {
            self.completed_at = completion.map(str::to_owned);
            return self.inspect();
        }
        Task::none()
    }

    fn inspect(&mut self) -> Task<Message> {
        self.request += 1;
        let Some(path) = self.path.clone() else {
            return Task::none();
        };
        let request = self.request;
        Task::perform(
            backend::blocking(move || Repository::read(&path)),
            move |result| Message::Inspected { request, result },
        )
    }

    pub(super) fn update(&mut self, message: Message, default_visibility: bool) -> Task<Message> {
        match message {
            Message::Toggle => self.visible = Some(!self.visible(default_visibility)),
            Message::OpenFolder(path) => {
                return Task::perform(
                    backend::blocking(move || open::that_detached(path)),
                    Message::Opened,
                );
            }
            Message::OpenEditor(path) => {
                return Task::perform(
                    backend::blocking(move || open_editor(&path)),
                    Message::Opened,
                );
            }
            Message::Copy(path) => return clipboard::write(path.to_string_lossy().into_owned()),
            Message::Opened(result) => self.error = result.err(),
            Message::ToggleChanges => self.changes = !self.changes,
            Message::Refresh => return self.inspect(),
            Message::Inspected { request, result } if request == self.request => match result {
                Ok(repository) => {
                    self.repository = repository;
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            },
            Message::Inspected { .. } => {}
        }
        Task::none()
    }

    pub(super) fn view<'a>(
        &'a self,
        path: &'a Path,
        name: &'a str,
        thread: Option<&'a Thread>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let header = row![
            Icon::Monitor.view(cs.muted, 15),
            text(name).size(14),
            Space::new().width(Fill),
            style::icon_button(
                Icon::Folder,
                "Open in file manager",
                cs,
                ButtonStyle::Quiet,
                Some(Message::OpenFolder(path.to_owned()))
            ),
        ]
        .align_y(Center)
        .spacing(8)
        .padding([3, 9]);
        let path_row = row![
            text(path.to_string_lossy().into_owned())
                .size(11)
                .color(cs.muted)
                .width(Fill),
            style::icon_button(
                Icon::Copy,
                "Copy workspace path",
                cs,
                ButtonStyle::Quiet,
                Some(Message::Copy(path.to_owned()))
            ),
        ]
        .align_y(Center)
        .spacing(4)
        .padding([0, 9]);
        let mut body = column![
            header,
            path_row,
            container(
                style::control_with(
                    row![
                        Icon::Code.view(cs.accent, 15),
                        text("Open in VS Code").size(14)
                    ]
                    .align_y(Center)
                    .spacing(8),
                    cs,
                    ButtonStyle::Plain,
                )
                .width(Fill)
                .padding([6, 9])
                .on_press(Message::OpenEditor(path.to_owned()))
            )
            .padding([0, 6]),
        ]
        .width(Fill);
        if let Some(repository) = &self.repository {
            body = body
                .push(style::divider(cs))
                .push(self.git_summary(repository, cs));
        }
        if let Some(thread) = thread {
            let state = match thread.runs.last().map(|run| run.status) {
                Some(RunStatus::Starting | RunStatus::Running) => "Working",
                Some(RunStatus::Completed) => "Completed",
                Some(RunStatus::Interrupted) => "Stopped",
                Some(RunStatus::Failed) => "Failed",
                None => "Ready",
            };
            body = body.push(style::divider(cs)).push(
                row![
                    Icon::Agent.view(cs.muted, 15),
                    text(format!("Codex · {}", thread.model.model))
                        .size(12)
                        .width(Fill),
                    text(state).size(11).color(cs.muted),
                ]
                .align_y(Center)
                .spacing(7)
                .padding([9, 12]),
            );
        }
        if let Some(error) = &self.error {
            body = body.push(container(text(error).size(12).color(cs.danger)).padding([5, 9]));
        }
        style::surface(body, cs.surface, Some(cs.line), 15.0)
            .clip(true)
            .width(WIDTH)
            .into()
    }

    fn git_summary<'a>(&'a self, repo: &'a Repository, cs: Colors) -> Element<'a, Message> {
        let branch = row![
            Icon::Branch.view(cs.muted, 15),
            text(&repo.branch).size(14),
            Space::new().width(Fill),
            style::icon_button(
                Icon::Refresh,
                "Refresh Git status",
                cs,
                ButtonStyle::Quiet,
                Some(Message::Refresh)
            ),
        ]
        .align_y(Center)
        .spacing(8)
        .padding([0, 8]);
        let indicator = if self.changes { Icon::Up } else { Icon::Down };
        let changes = row![
            Icon::Changes.view(cs.muted, 15),
            text(if repo.changes.is_empty() {
                "Working tree clean".to_owned()
            } else {
                format!("Changes · {}", repo.changes.len())
            })
            .size(13),
            Space::new().width(Fill),
            text(format!("+{}", repo.added)).size(11).color(cs.success),
            text(format!("−{}", repo.removed)).size(11).color(cs.danger),
            indicator.view(cs.muted, 11),
        ]
        .align_y(Center)
        .spacing(5);
        let mut section = column![
            branch,
            style::control_with(changes, cs, ButtonStyle::Plain)
                .width(Fill)
                .on_press_maybe((!repo.changes.is_empty()).then_some(Message::ToggleChanges)),
        ];
        if self.changes {
            let entries = column(repo.changes.iter().map(|change| {
                row![
                    text(&change.status).size(11).color(cs.accent).width(27),
                    text(&change.path).size(12).width(Fill),
                ]
                .padding([3, 8])
                .spacing(5)
                .into()
            }));
            section = section
                .push(scrollable(entries).height((repo.changes.len() as f32 * 22.0).min(147.0)));
        }
        section.padding([3, 5]).into()
    }
}

fn open_editor(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    let editor = "code.cmd";
    #[cfg(not(target_os = "windows"))]
    let editor = "code";
    let status = match Command::new(editor)
        .arg("--reuse-window")
        .arg(path)
        .status()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "VS Code's `code` command was not found on this device",
            ));
        }
        result => result?,
    };
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("VS Code exited with {status}")))
    }
}
