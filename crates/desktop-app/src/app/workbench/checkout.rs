use ice::client::WorkspaceStrategy;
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
use uuid::Uuid;

use super::{Backend, ButtonStyle, Colors, Message, Workbench, composer, i18n, style};

#[derive(Clone, Debug)]
pub(in crate::app) enum Event {
    Open,
    Independent(bool),
    Base(String),
    Branch(String),
    Confirm,
    Cancel,
}

pub(super) struct Dialog {
    fork: Option<(String, Uuid)>,
    independent: bool,
    base: String,
    branch: String,
}

impl Dialog {
    pub(super) fn fork(source: String, run: Uuid) -> Self {
        Self {
            fork: Some((source, run)),
            independent: false,
            base: "HEAD".into(),
            branch: String::new(),
        }
    }

    fn ready(&self, state: &Backend) -> bool {
        (!self.independent || (state.can_create_worktree() && !self.base.trim().is_empty()))
            && (self.fork.is_none() || state.can_fork())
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
            });
            self.composer.close_picker();
            return Task::none();
        }
        let Some(form) = &mut self.checkout else {
            return Task::none();
        };
        match event {
            Event::Open => {}
            Event::Cancel => self.checkout = None,
            Event::Independent(value) => form.independent = value,
            Event::Base(value) => form.base = value,
            Event::Branch(value) => form.branch = value,
            Event::Confirm => {
                if !form.ready(state) {
                    return Task::none();
                }
                let strategy = form.strategy();
                let fork = form.fork.take();
                self.checkout = None;
                if let Some((source, run)) = fork {
                    if self.thread.as_ref() == Some(&source) && !self.agents.active() {
                        return self
                            .thread_actions
                            .fork(state, source, run, Some(strategy))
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
        let ready = form.ready(state);
        let overlay = if fork {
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
                let confirm = button(if fork { wt.fork_chat } else { common.done })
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
