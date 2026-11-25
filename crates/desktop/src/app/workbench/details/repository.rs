use std::collections::HashSet;

use iced::{
    Center, Element, Fill, Task,
    widget::{column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    checkbox::checkbox,
    dialog::dialog,
    dropdown_menu::dropdown_menu,
    icon::lucide,
    input::input,
    menu::{item, menu},
    popover::popover_with_width,
    primitive::Align,
    scroll_area::scroll_area,
};
use t3coder_core::orchestration::Thread;
use t3coder_server::local::{Branch, Comparison, Repository, RepositoryAction, Session};

use super::{control, error_text, label, placeholder};
use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Refresh,
    Read {
        request: u64,
        snapshot: Result<Option<Repository>, String>,
    },
    Switch(Branch),
    Push,
    Commit(CommitMessage),
    Applied {
        project: String,
        result: Result<(), String>,
    },
    ToggleChanges,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum CommitMessage {
    Open,
    Edit(String),
    StageAll(bool),
    Save,
    Dismiss,
}

#[derive(Default)]
pub(super) struct Pane {
    project: Option<String>,
    completed_at: Option<String>,
    snapshot: Option<Repository>,
    request: u64,
    reading: bool,
    pending: HashSet<String>,
    changes: bool,
    commit: Option<CommitForm>,
    read_error: Option<String>,
    action_error: Option<String>,
}

struct CommitForm {
    text: String,
    stage_all: bool,
}

impl Pane {
    pub(super) fn branch(&self) -> Option<&str> {
        self.snapshot.as_ref()?.branch.as_deref()
    }

    pub(super) fn sync(
        &mut self,
        project: Option<&str>,
        thread: Option<&Thread>,
        session: Option<&Session>,
    ) -> Task<Message> {
        let completed = thread
            .and_then(|thread| thread.runs.last())
            .and_then(|run| run.completed_at.as_deref());
        if self.project.as_deref() != project {
            self.project = project.map(ToOwned::to_owned);
            self.completed_at = completed.map(ToOwned::to_owned);
            self.request += 1;
            self.reading = false;
            self.snapshot = None;
            self.changes = false;
            self.commit = None;
            self.read_error = None;
            self.action_error = None;
            return self.refresh(session);
        }
        if self.completed_at.as_deref() != completed {
            self.completed_at = completed.map(ToOwned::to_owned);
            if completed.is_some() {
                return self.refresh(session);
            }
        }
        Task::none()
    }

    fn busy(&self) -> bool {
        self.project
            .as_ref()
            .is_some_and(|project| self.pending.contains(project))
    }

    pub(super) fn refresh(&mut self, session: Option<&Session>) -> Task<Message> {
        if self.reading || self.busy() {
            return Task::none();
        }
        let (Some(project), Some(session)) = (self.project.clone(), session.cloned()) else {
            return Task::none();
        };
        self.reading = true;
        self.request += 1;
        let request = self.request;
        Task::perform(
            backend::blocking(move || session.repository(&project)),
            move |snapshot| Message::Read { request, snapshot },
        )
    }

    pub(super) fn update(&mut self, message: Message, session: Option<&Session>) -> Task<Message> {
        match message {
            Message::Refresh => return self.refresh(session),
            Message::Read { request, snapshot } if request == self.request => {
                self.reading = false;
                match snapshot {
                    Ok(snapshot) => {
                        self.snapshot = snapshot;
                        self.read_error = None;
                    }
                    Err(error) => self.read_error = Some(error),
                }
            }
            Message::Read { .. } => {}
            Message::Switch(branch) => {
                return self.apply(session, RepositoryAction::Switch(branch));
            }
            Message::Push => return self.apply(session, RepositoryAction::Push),
            Message::Commit(message) => return self.update_commit(message, session),
            Message::Applied { project, result } => {
                self.pending.remove(&project);
                if self.project.as_ref() == Some(&project) {
                    self.action_error = result.err();
                    if self.action_error.is_none() {
                        self.commit = None;
                    }
                    return self.refresh(session);
                }
            }
            Message::ToggleChanges => {
                self.changes = !self.changes;
                if self.changes {
                    return self.refresh(session);
                }
            }
        }
        Task::none()
    }

    fn update_commit(
        &mut self,
        message: CommitMessage,
        session: Option<&Session>,
    ) -> Task<Message> {
        if self.busy() {
            return Task::none();
        }
        match message {
            CommitMessage::Open => {
                if let Some(repo) = &self.snapshot
                    && repo.dirty
                {
                    self.action_error = None;
                    self.commit = Some(CommitForm {
                        text: String::new(),
                        stage_all: !repo.staged,
                    });
                    return iced::widget::operation::focus("details-commit-message");
                }
            }
            CommitMessage::Edit(value) => {
                if let Some(form) = &mut self.commit {
                    form.text = value;
                }
            }
            CommitMessage::StageAll(value) => {
                if let Some(form) = &mut self.commit {
                    form.stage_all = value;
                }
            }
            CommitMessage::Save => {
                if let Some(form) = &self.commit
                    && self.can_commit(form)
                {
                    return self.apply(
                        session,
                        RepositoryAction::Commit {
                            message: form.text.trim().to_owned(),
                            stage_all: form.stage_all,
                        },
                    );
                }
            }
            CommitMessage::Dismiss => self.commit = None,
        }
        Task::none()
    }

    fn can_commit(&self, form: &CommitForm) -> bool {
        !self.busy()
            && !form.text.trim().is_empty()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|repo| repo.staged || (repo.dirty && form.stage_all))
    }

    fn apply(&mut self, session: Option<&Session>, action: RepositoryAction) -> Task<Message> {
        let (Some(project), Some(session), Some(snapshot)) =
            (self.project.clone(), session.cloned(), &self.snapshot)
        else {
            return Task::none();
        };
        if self.busy() {
            return Task::none();
        }
        let branch = snapshot.branch.clone();
        self.pending.insert(project.clone());
        self.request += 1;
        self.reading = false;
        self.action_error = None;
        let work = project.clone();
        Task::perform(
            backend::blocking(move || session.act_on_repository(&work, branch.as_deref(), action)),
            move |result| Message::Applied { project, result },
        )
    }

    pub(super) fn view(&self, cs: Colors) -> Element<'_, Message> {
        let mut body = column![];
        if let Some(repo) = &self.snapshot {
            body = body
                .push(branch_picker(repo, self.busy(), cs))
                .push(self.commit_row(repo, cs))
                .push(changes_row(&repo.comparison, self.changes, cs));
            if self.changes && !repo.comparison.files.is_empty() {
                let files = column(repo.comparison.files.iter().map(|file| {
                    let counts = match file.lines {
                        Some((added, removed)) => counts(added, removed, cs),
                        None => text("Binary").size(11).color(cs.muted).into(),
                    };
                    row![label(&file.path, 23), counts]
                        .height(24)
                        .padding([0, 8])
                        .spacing(6)
                        .align_y(Center)
                        .into()
                }));
                body = body.push(
                    scroll_area(files)
                        .height((repo.comparison.files.len() as f32 * 24.0).min(160.0)),
                );
            }
        }
        body = body.push(placeholder(lucide::PLUS, "Other repositories…", cs));
        if let Some(error) = self.action_error.as_deref().or(self.read_error.as_deref())
            && self.commit.is_none()
        {
            body = body.push(error_text(error, cs));
        }
        let base = container(body.width(Fill)).padding([6, 7]);
        self.commit_dialog(base.into(), cs)
    }

    fn commit_row(&self, repo: &Repository, cs: Colors) -> Element<'_, Message> {
        let busy = self.busy();
        let commit = control(
            row![
                lucide::GIT_COMMIT_HORIZONTAL.sized(15).color(cs.muted),
                label(if busy { "Git operation…" } else { "Commit" }, 24),
            ]
            .align_y(Center)
            .spacing(8),
        )
        .on_press_maybe((repo.dirty && !busy).then_some(Message::Commit(CommitMessage::Open)));
        let trigger = style::control_with(
            lucide::CHEVRON_DOWN.sized(14).color(cs.muted),
            ButtonStyle::Plain,
        )
        .size(Size::IconSm);
        let mut push = item("Push repository").icon(lucide::UPLOAD);
        if repo.can_push && !busy {
            push = push.on_select(Message::Push);
        }
        let options = menu().item(push).width(180.0);
        row![
            commit,
            dropdown_menu(trigger, options).align(Align::End),
            iced::widget::Space::new().width(4)
        ]
        .align_y(Center)
        .into()
    }

    fn commit_dialog<'a>(&'a self, base: Element<'a, Message>, cs: Colors) -> Element<'a, Message> {
        let open = self.commit.as_ref();
        let dismiss = Message::Commit(CommitMessage::Dismiss);
        let modal = dialog(base, open.is_some()).on_close(dismiss.clone());
        let Some(form) = open else {
            return modal.into();
        };
        let busy = self.busy();
        let submit = Message::Commit(CommitMessage::Save);
        let enabled = self.can_commit(form);
        let mut field = input("Commit message", &form.text).id("details-commit-message");
        if !busy {
            field = field.on_input(|value| Message::Commit(CommitMessage::Edit(value)));
        }
        if enabled {
            field = field.on_submit(submit.clone());
        }
        let content = column![
            field,
            checkbox(form.stage_all)
                .label("Stage all repository changes")
                .on_toggle(|value| Message::Commit(CommitMessage::StageAll(value)))
                .disabled(busy),
            self.action_error
                .as_deref()
                .map(|error| error_text(error, cs)),
        ]
        .spacing(10);
        modal
            .width(390.0)
            .title("Commit changes")
            .content(content)
            .footer_buttons(|fill| {
                let cancel = style::control("Cancel", ButtonStyle::Plain)
                    .size(Size::Sm)
                    .on_press_maybe((!busy).then(|| dismiss.clone()));
                let commit = style::control(
                    if busy { "Committing…" } else { "Commit" },
                    ButtonStyle::Primary,
                )
                .size(Size::Sm)
                .on_press_maybe(enabled.then(|| submit.clone()));
                if fill {
                    vec![cancel.width(Fill).into(), commit.width(Fill).into()]
                } else {
                    vec![cancel.into(), commit.into()]
                }
            })
            .into()
    }
}

fn branch_picker(repo: &Repository, busy: bool, cs: Colors) -> Element<'_, Message> {
    let line = row![
        lucide::GIT_BRANCH.sized(15).color(cs.muted),
        label(repo.branch.as_deref().unwrap_or("Detached HEAD"), 32),
        lucide::CHEVRON_DOWN.sized(13).color(cs.muted)
    ]
    .align_y(Center)
    .spacing(8);
    let trigger = control(line);
    if busy || repo.branches.is_empty() {
        return trigger.into();
    }
    let options = column(repo.branches.iter().map(|branch| {
        let current = matches!(branch, Branch::Local(name) if repo.branch.as_deref() == Some(name));
        let icon = if matches!(branch, Branch::Local(_)) {
            lucide::GIT_BRANCH
        } else {
            lucide::CLOUD
        };
        let title = super::super::sidebar::short(branch.name(), 27);
        control(
            row![
                icon.sized(14).color(cs.muted),
                text(title)
                    .size(14)
                    .width(Fill)
                    .wrapping(iced::widget::text::Wrapping::None),
                current.then(|| lucide::CHECK.sized(13).color(cs.accent))
            ]
            .align_y(Center)
            .spacing(8),
        )
        .on_press_maybe((!current).then(|| Message::Switch(branch.clone())))
        .into()
    }));
    popover_with_width(
        trigger,
        scroll_area(options).height((repo.branches.len() as f32 * 28.0).min(236.0)),
        252.0,
    )
    .align(Align::End)
    .close_on_select(true)
    .into()
}

fn changes_row(comparison: &Comparison, open: bool, cs: Colors) -> Element<'_, Message> {
    let name = comparison
        .base
        .as_deref()
        .map_or_else(|| "Changes".into(), |base| format!("Changes vs {base}"));
    let row = row![
        lucide::FILE_DIFF.sized(15).color(cs.muted),
        label(&name, 24),
        counts(comparison.added, comparison.removed, cs)
    ]
    .align_y(Center)
    .spacing(8);
    control(row)
        .expanded(open)
        .on_press_maybe((!comparison.files.is_empty()).then_some(Message::ToggleChanges))
        .into()
}

fn counts<'a>(added: u64, removed: u64, cs: Colors) -> Element<'a, Message> {
    row![
        text(format!("+{added}")).size(12).color(cs.success),
        text(format!("−{removed}")).size(12).color(cs.danger)
    ]
    .align_y(Center)
    .spacing(6)
    .into()
}
