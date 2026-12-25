use super::thread_actions::Destination;
use ice::client::{ForkPoint, RollbackTarget, WorkspaceStrategy};
use ice_ui::input::input;
use iced::{
    Center, Element, Fill, Task,
    widget::{column, row},
};
use shadcn_iced::{
    button::{Size, button},
    dialog::dialog,
    icon::lucide,
};

use super::{Backend, ButtonStyle, Colors, Message, Workbench, composer, i18n, style};

#[derive(Clone, Debug)]
pub(in crate::app) enum Event {
    Open,
    Independent(bool),
    Base(String),
    Branch(String),
    Confirm,
    Checked {
        source: String,
        target: RollbackTarget,
        available: bool,
    },
    AskRollback,
    ConfirmRollback,
    Cancel,
}

#[derive(Default)]
pub(super) struct Dialog {
    fork: Option<(String, ForkPoint)>,
    rollback: Option<RollbackTarget>,
    checking: bool,
    confirming: bool,
    pub(super) reverting: bool,
    independent: bool,
    base: String,
    branch: String,
}

impl Dialog {
    pub(super) fn fork(source: String, point: ForkPoint) -> Self {
        Self {
            fork: Some((source, point)),
            independent: false,
            base: "HEAD".into(),
            ..Default::default()
        }
    }

    pub(super) fn check_rollback(&mut self, state: &Backend) -> Task<Message> {
        let Some((source, ForkPoint::BeforeRun { run_id })) = &self.fork else {
            return Task::none();
        };
        let Some(thread) = state.workspace.threads.get(source) else {
            return Task::none();
        };
        let Some(head) = thread.runs.last() else {
            return Task::none();
        };
        if !thread.queued.is_empty() || (state.session.is_none() && !state.remote_rollback) {
            return Task::none();
        }
        let target = RollbackTarget {
            before_run_id: *run_id,
            expected_last_run_id: head.id,
        };
        self.checking = true;
        let source = source.clone();
        let session = state.session.clone();
        let remote = state.remote.clone();
        Task::future(async move {
            let result = match (remote, session) {
                (Some(remote), _) => remote.can_rollback(&source, target).await,
                (_, Some(session)) => session.can_rollback(&source, target).await,
                _ => Ok(false),
            };
            if let Err(error) = &result {
                tracing::debug!(%error, "could not check conversation rollback");
            }
            Message::Checkout(Event::Checked {
                source,
                target,
                available: matches!(result, Ok(true)),
            })
        })
    }

    fn rollback_target(&self, state: &Backend) -> Option<RollbackTarget> {
        let (source, ForkPoint::BeforeRun { run_id }) = self.fork.as_ref()? else {
            return None;
        };
        let thread = state.workspace.threads.get(source)?;
        self.rollback.filter(|target| {
            (state.session.is_some() || state.remote_rollback)
                && thread.queued.is_empty()
                && thread.can_edit_history()
                && target.before_run_id == *run_id
                && thread
                    .runs
                    .last()
                    .is_some_and(|head| head.id == target.expected_last_run_id)
        })
    }

    fn editing(&self) -> bool {
        matches!(self.fork, Some((_, ForkPoint::BeforeRun { .. })))
    }

    pub(super) fn ready(&self, state: &Backend, composer: &composer::Composer) -> bool {
        if self.reverting
            || (self.independent && (!state.can_create_worktree() || self.base.trim().is_empty()))
        {
            return false;
        }
        match &self.fork {
            Some((source, ForkPoint::BeforeRun { run_id })) => {
                state.can_edit_from_here()
                    && composer.can_edit_history()
                    && state.workspace.threads.get(source).is_some_and(|thread| {
                        thread.can_edit_history()
                            && thread
                                .runs
                                .iter()
                                .any(|run| run.id == *run_id && run.has_editable_prompt())
                    })
            }
            Some(_) => state.can_fork(),
            None => true,
        }
    }

    fn strategy(&self) -> WorkspaceStrategy {
        if !self.independent {
            return WorkspaceStrategy::Root { branch: None };
        }
        let branch = self.branch.trim();
        WorkspaceStrategy::worktree(
            self.base.trim().to_owned(),
            (!branch.is_empty()).then(|| branch.to_owned()),
        )
    }
}

impl Workbench {
    pub(super) fn draft_checkout(&self, state: &Backend, project: &str) -> (bool, &str, &str) {
        let strategy = self.composer.workspace_strategy(project);
        match strategy {
            Some(WorkspaceStrategy::Worktree {
                base_ref, branch, ..
            }) => (true, base_ref, branch.as_deref().unwrap_or_default()),
            _ => {
                let defaults = composer::Defaults::new(&state.workspace, Some(project));
                let independent = strategy.is_none() && defaults.worktree_by_default();
                (independent, "HEAD", "")
            }
        }
    }

    pub(super) fn update_checkout(&mut self, event: Event, state: &Backend) -> Task<Message> {
        if matches!(event, Event::Open)
            && self.thread.is_none()
            && let Some(project) = &self.project
        {
            let (independent, base, branch) = self.draft_checkout(state, &project.id);
            self.checkout = Some(Dialog {
                fork: None,
                independent,
                base: base.to_owned(),
                branch: branch.to_owned(),
                ..Default::default()
            });
            self.composer.close_picker();
            return Task::none();
        }
        let Some(form) = &mut self.checkout else {
            return Task::none();
        };
        if form.reverting {
            return Task::none();
        }
        match event {
            Event::Checked {
                source,
                target,
                available,
            } => {
                if form.checking
                    && matches!(&form.fork,
                        Some((id, ForkPoint::BeforeRun {run_id})) if id == &source && *run_id == target.before_run_id
                    )
                {
                    form.checking = false;
                    form.rollback = available.then_some(target);
                }
            }
            Event::AskRollback | Event::ConfirmRollback => {
                let Some(target) = form.rollback_target(state) else {
                    return Task::none();
                };
                if !self.composer.can_restore_in_place()
                    || !form.ready(state, &self.composer)
                    || form.independent
                {
                    return Task::none();
                }
                if matches!(event, Event::AskRollback) {
                    form.confirming = true;
                    return Task::none();
                }
                if form.confirming
                    && let Some((source, point)) = &form.fork
                    && self.thread.as_ref() == Some(source)
                    && !self.agents.active()
                {
                    form.reverting = true;
                    return self
                        .thread_actions
                        .edit_or_fork(state, source.clone(), *point, Destination::InPlace(target))
                        .map(Message::ThreadActions);
                }
            }
            Event::Open => {}
            Event::Cancel => self.checkout = None,
            Event::Independent(value) => form.independent = value,
            Event::Base(value) => form.base = value,
            Event::Branch(value) => form.branch = value,
            Event::Confirm => {
                if form.confirming || !form.ready(state, &self.composer) {
                    return Task::none();
                }
                let strategy = form.strategy();
                let fork = form.fork.take();
                self.checkout = None;
                if let Some((source, point)) = fork {
                    if self.thread.as_ref() == Some(&source) && !self.agents.active() {
                        return self
                            .thread_actions
                            .edit_or_fork(state, source, point, Destination::New(strategy))
                            .map(Message::ThreadActions);
                    }
                } else if self.thread.is_none() {
                    self.composer.set_workspace_strategy(strategy);
                    return self.focus_composer();
                }
            }
        }
        Task::none()
    }

    pub(super) fn checkout_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
        state: &Backend,
        cs: Colors,
    ) -> Element<'a, Message> {
        let overlay =
            dialog(base, self.checkout.is_some()).on_close(Message::Checkout(Event::Cancel));
        let Some(form) = &self.checkout else {
            return overlay.into();
        };
        let wt = i18n::workbench();
        let common = i18n::common();
        let fork = form.fork.is_some();
        if form.confirming {
            let ready = form.ready(state, &self.composer)
                && self.composer.can_restore_in_place()
                && form.rollback_target(state).is_some();
            return overlay
                .width(446.0)
                .title(i18n::transcript().edit_from_here)
                .description(wt.rollback_hint)
                .footer_buttons(move |_| {
                    let cancel = style::control(common.cancel, ButtonStyle::Plain)
                        .size(Size::Sm)
                        .on_press_maybe(
                            (!form.reverting).then_some(Message::Checkout(Event::Cancel)),
                        );
                    let confirm = style::control(
                        if form.reverting {
                            wt.rolling_back
                        } else {
                            wt.rollback_confirm
                        },
                        ButtonStyle::Destructive,
                    )
                    .size(Size::Sm)
                    .on_press_maybe(ready.then_some(Message::Checkout(Event::ConfirmRollback)));
                    vec![cancel.into(), confirm.into()]
                })
                .into();
        }
        let choice = |independent, label| {
            let selected = form.independent == independent;
            let icon = if independent {
                lucide::GIT_BRANCH
            } else {
                lucide::FOLDER
            };
            let content = row![
                icon.sized(15),
                style::ui_text(label).size(style::scaled(13.0)),
                iced::widget::Space::new().width(Fill),
                selected.then(|| lucide::CHECK.sized(14))
            ]
            .align_y(Center)
            .spacing(7);
            style::control_with(
                content,
                if selected {
                    ButtonStyle::Plain
                } else {
                    ButtonStyle::Quiet
                },
            )
            .size(Size::Sm)
            .width(Fill)
            .on_press(Message::Checkout(Event::Independent(independent)))
        };
        let label = |s| style::ui_text(s).size(style::scaled(12.0)).color(cs.muted);
        let mut body = column![
            row![
                choice(
                    false,
                    if fork {
                        wt.source_folder
                    } else {
                        wt.current_checkout
                    }
                ),
                choice(true, wt.new_worktree)
            ]
            .spacing(6)
        ]
        .spacing(10);
        if form.independent {
            if state.can_create_worktree() {
                body = body
                    .push(
                        column![
                            label(wt.worktree_base),
                            input("HEAD", &form.base)
                                .on_input(|value| Message::Checkout(Event::Base(value)))
                        ]
                        .spacing(5),
                    )
                    .push(
                        column![
                            label(wt.worktree_branch),
                            input(wt.branch_auto, &form.branch)
                                .on_input(|value| Message::Checkout(Event::Branch(value)))
                        ]
                        .spacing(5),
                    )
                    .push(label(wt.worktree_hint));
            } else {
                body = body.push(label(wt.worktree_unavailable));
            }
        }
        let ready = form.ready(state, &self.composer);
        if !form.independent && form.checking {
            body = body.push(label(wt.check_rollback));
        } else if !form.independent && form.rollback_target(state).is_some() {
            if self.composer.can_restore_in_place() {
                body = body.push(
                    style::control(wt.rollback, ButtonStyle::Outline)
                        .size(Size::Sm)
                        .width(Fill)
                        .on_press_maybe(ready.then_some(Message::Checkout(Event::AskRollback))),
                );
            } else {
                body = body.push(label(wt.rollback_draft));
            }
        }
        let edit = form.editing();
        let overlay = if edit {
            overlay
                .title(i18n::transcript().edit_from_here)
                .description(wt.edit_hint)
        } else if fork {
            overlay.title(wt.fork_chat).description(wt.fork_hint)
        } else {
            overlay.title(wt.choose_workspace)
        };
        overlay
            .width(446.0)
            .content(body)
            .footer_buttons(move |fill| {
                let cancel = style::control(common.cancel, ButtonStyle::Plain)
                    .size(Size::Sm)
                    .on_press(Message::Checkout(Event::Cancel));
                let confirm = button(if edit {
                    wt.edit_in_new_thread
                } else if fork {
                    wt.fork_chat
                } else {
                    common.done
                })
                .size(Size::Sm)
                .on_press_maybe(ready.then_some(Message::Checkout(Event::Confirm)));
                if fill {
                    vec![cancel.width(Fill).into(), confirm.width(Fill).into()]
                } else {
                    vec![cancel.into(), confirm.into()]
                }
            })
            .into()
    }
}
