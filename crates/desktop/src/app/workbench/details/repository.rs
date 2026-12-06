use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use ice_code_server::local::{
    Branch, Comparison, Repository, RepositoryAction, files::WorkspaceFiles,
};
use ice_ui::{
    dropdown_menu,
    menu::{item, menu},
};
use iced::{
    Center, Element, Fill, Task,
    widget::{column, container, row, text},
};
use shadcn_iced::{
    button::Size, checkbox::checkbox, dialog::dialog, icon::lucide, input::input,
    popover::popover_with_width, primitive::Align,
};
use t3coder_core::orchestration::Thread;

use super::{control, error_text, label, placeholder};
use crate::app::{
    backend,
    i18n::Locale,
    scrolling,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Read {
        request: u64,
        snapshot: Result<Option<Repository>, String>,
    },
    Switch(Branch),
    Push,
    Commit(CommitMessage),
    Applied {
        path: PathBuf,
        result: Result<(), String>,
    },
    OpenDiff,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum CommitMessage {
    Open,
    Edit(String),
    Generate,
    Generated(uuid::Uuid, Result<String, String>),
    StageAll(bool),
    Save,
    Dismiss,
}

#[derive(Default)]
pub(super) struct Pane {
    path: Option<PathBuf>,
    thread: Option<String>,
    completed_at: Option<String>,
    snapshot: Option<Repository>,
    request: u64,
    reading: bool,
    refresh_again: bool,
    pending: HashSet<PathBuf>,
    commit: Option<CommitForm>,
    read_error: Option<String>,
    action_error: Option<String>,
}

struct CommitForm {
    generating: Option<uuid::Uuid>,
    text: String,
    stage_all: bool,
}

impl Pane {
    pub(super) fn branch(&self) -> Option<&str> {
        self.snapshot.as_ref()?.branch.as_deref()
    }

    pub(super) fn sync(&mut self, path: Option<&Path>, thread: Option<&Thread>) -> Task<Message> {
        let completed = thread
            .and_then(|thread| thread.runs.last())
            .and_then(|run| run.completed_at.as_deref());
        let thread_id = thread.map(|t| t.id.as_str());
        let switched = self.thread.as_deref() != thread_id;
        self.thread = thread_id.map(str::to_owned);
        if self.path.as_deref() != path || switched {
            self.path = path.map(ToOwned::to_owned);
            self.completed_at = completed.map(ToOwned::to_owned);
            self.request += 1;
            self.reading = false;
            self.refresh_again = false;
            self.snapshot = None;
            self.commit = None;
            self.read_error = None;
            self.action_error = None;
            return self.refresh();
        }
        if self.completed_at.as_deref() != completed {
            self.completed_at = completed.map(ToOwned::to_owned);
            if completed.is_some() {
                return self.refresh();
            }
        }
        Task::none()
    }

    fn busy(&self) -> bool {
        self.path
            .as_ref()
            .is_some_and(|project| self.pending.contains(project))
    }

    pub(super) fn refresh(&mut self) -> Task<Message> {
        if self.reading {
            self.refresh_again = true;
            return Task::none();
        }
        if self.busy() {
            return Task::none();
        }
        let Some(path) = self.path.clone() else {
            return Task::none();
        };
        self.reading = true;
        self.request += 1;
        let request = self.request;
        Task::perform(
            backend::blocking(move || WorkspaceFiles(path).repository()),
            move |snapshot| Message::Read { request, snapshot },
        )
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        session: Option<&ice_code_server::local::Session>,
    ) -> Task<Message> {
        match message {
            Message::Read { request, snapshot } if request == self.request => {
                self.reading = false;
                match snapshot {
                    Ok(snapshot) => {
                        self.snapshot = snapshot;
                        self.read_error = None;
                    }
                    Err(error) => self.read_error = Some(error),
                }
                if std::mem::take(&mut self.refresh_again) {
                    return self.refresh();
                }
            }
            Message::Read { .. } => {}
            Message::Switch(branch) => {
                return self.apply(RepositoryAction::Switch(branch));
            }
            Message::Push => return self.apply(RepositoryAction::Push),
            Message::Commit(message) => return self.update_commit(message, session),
            Message::Applied { path, result } => {
                self.pending.remove(&path);
                if self.path.as_ref() == Some(&path) {
                    self.action_error = result.err();
                    if self.action_error.is_none() {
                        self.commit = None;
                    }
                    return self.refresh();
                }
            }
            Message::OpenDiff => {}
        }
        Task::none()
    }

    fn update_commit(
        &mut self,
        message: CommitMessage,
        session: Option<&ice_code_server::local::Session>,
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
                        generating: None,
                        text: String::new(),
                        stage_all: !repo.staged,
                    });
                    return iced::widget::operation::focus("details-commit-message");
                }
            }
            CommitMessage::Generate => {
                let (Some(session), Some(thread), Some(form)) =
                    (session.cloned(), self.thread.clone(), self.commit.as_mut())
                else {
                    return Task::none();
                };
                if form.generating.is_some() {
                    return Task::none();
                }
                let id = uuid::Uuid::new_v4();
                form.generating = Some(id);
                let stage_all = form.stage_all;
                return Task::perform(
                    async move {
                        session
                            .generate_commit_subject(&thread, stage_all)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |r| Message::Commit(CommitMessage::Generated(id, r)),
                );
            }
            CommitMessage::Generated(id, result) => {
                if let Some(form) = self.commit.as_mut().filter(|f| f.generating == Some(id)) {
                    form.generating = None;
                    match result {
                        Ok(text) => form.text = text,
                        Err(error) => self.action_error = Some(error),
                    }
                }
            }
            CommitMessage::Edit(value) => {
                if let Some(form) = &mut self.commit {
                    form.generating = None;
                    form.text = value;
                }
            }
            CommitMessage::StageAll(value) => {
                if let Some(form) = &mut self.commit {
                    form.generating = None;
                    form.stage_all = value;
                }
            }
            CommitMessage::Save => {
                if let Some(form) = &self.commit
                    && self.can_commit(form)
                {
                    return self.apply(RepositoryAction::Commit {
                        message: form.text.trim().to_owned(),
                        stage_all: form.stage_all,
                    });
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

    fn apply(&mut self, action: RepositoryAction) -> Task<Message> {
        let (Some(path), Some(snapshot)) = (self.path.clone(), &self.snapshot) else {
            return Task::none();
        };
        if self.busy() {
            return Task::none();
        }
        let branch = snapshot.branch.clone();
        self.pending.insert(path.clone());
        self.request += 1;
        self.reading = false;
        self.action_error = None;
        let work = WorkspaceFiles(path.clone());
        Task::perform(
            backend::blocking(move || work.act_on_repository(branch.as_deref(), action)),
            move |result| Message::Applied { path, result },
        )
    }

    pub(super) fn view(&self, locale: Locale, cs: Colors) -> Element<'_, Message> {
        let pt = locale.panels();
        let mut body = column![];
        if let Some(repo) = &self.snapshot {
            body = body
                .push(branch_picker(repo, self.busy(), locale, cs))
                .push(self.commit_row(repo, locale, cs))
                .push(changes_row(&repo.comparison, locale, cs));
        }
        body = body.push(placeholder(lucide::PLUS, pt.other_repositories, cs));
        if let Some(error) = self.action_error.as_deref().or(self.read_error.as_deref())
            && self.commit.is_none()
        {
            body = body.push(error_text(error, cs));
        }
        let base = container(body.width(Fill)).padding([4, 6]);
        self.commit_dialog(base.into(), locale, cs)
    }

    fn commit_row(&self, repo: &Repository, locale: Locale, cs: Colors) -> Element<'_, Message> {
        let pt = locale.panels();
        let busy = self.busy();
        let commit = control(
            row![
                lucide::GIT_COMMIT_HORIZONTAL.sized(15).color(cs.muted),
                label(if busy { pt.git_operation } else { pt.commit }, 24),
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
        let mut push = item(pt.push_repository).icon(lucide::UPLOAD);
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

    fn commit_dialog<'a>(
        &'a self,
        base: Element<'a, Message>,
        locale: Locale,
        cs: Colors,
    ) -> Element<'a, Message> {
        let pt = locale.panels();
        let open = self.commit.as_ref();
        let dismiss = Message::Commit(CommitMessage::Dismiss);
        let modal = dialog(base, open.is_some()).on_close(dismiss.clone());
        let Some(form) = open else {
            return modal.into();
        };
        let busy = self.busy();
        let submit = Message::Commit(CommitMessage::Save);
        let enabled = self.can_commit(form);
        let mut field = input(pt.commit_message, &form.text).id("details-commit-message");
        if !busy {
            field = field.on_input(|value| Message::Commit(CommitMessage::Edit(value)));
        }
        if enabled {
            field = field.on_submit(submit.clone());
        }
        let content = column![
            field,
            self.thread.as_ref().map(|_| style::control(
                if form.generating.is_some() {
                    pt.generating
                } else {
                    pt.generate_message
                },
                ButtonStyle::Quiet
            )
            .on_press_maybe(
                (!busy && form.generating.is_none())
                    .then_some(Message::Commit(CommitMessage::Generate))
            )),
            checkbox(form.stage_all)
                .label(pt.stage_all_changes)
                .on_toggle(|value| Message::Commit(CommitMessage::StageAll(value)))
                .disabled(busy),
            self.action_error
                .as_deref()
                .map(|error| error_text(error, cs)),
        ]
        .spacing(10);
        modal
            .width(390.0)
            .title(pt.commit_changes)
            .content(content)
            .footer_buttons(|fill| {
                let cancel = style::control(locale.common().cancel, ButtonStyle::Plain)
                    .size(Size::Sm)
                    .on_press_maybe((!busy).then(|| dismiss.clone()));
                let commit = style::control(
                    if busy { pt.committing } else { pt.commit },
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

fn branch_picker(
    repo: &Repository,
    busy: bool,
    locale: Locale,
    cs: Colors,
) -> Element<'_, Message> {
    let line = row![
        lucide::GIT_BRANCH.sized(15).color(cs.muted),
        label(
            repo.branch
                .as_deref()
                .unwrap_or(locale.panels().detached_head),
            32
        ),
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
                    .size(ice_ui::DEFAULT_TEXT_SIZE)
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
        scrolling::vertical(options, |scroll| {
            scroll.height((repo.branches.len() as f32 * 28.0).min(236.0))
        }),
        252.0,
    )
    .align(Align::End)
    .close_on_select(true)
    .into()
}

fn changes_row(comparison: &Comparison, locale: Locale, cs: Colors) -> Element<'_, Message> {
    let name = comparison.base.as_deref().map_or_else(
        || locale.panels().changes.into(),
        |base| locale.changes_vs(base),
    );
    let row = row![
        lucide::FILE_DIFF.sized(15).color(cs.muted),
        label(&name, 24),
        counts(comparison.added, comparison.removed, cs),
        lucide::CHEVRON_RIGHT.sized(12).color(cs.muted),
    ]
    .align_y(Center)
    .spacing(8);
    container(control(row).on_press(Message::OpenDiff))
        .id("changes")
        .width(Fill)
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
