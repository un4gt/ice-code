use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

const MAX_CACHED_REPOSITORIES: usize = 64;

use ice::orchestration::Thread;
use ice_ui::Element;
use ice_ui::{
    dropdown_menu,
    input::input,
    menu::{item, menu},
};
use ice_workspace::{
    files::WorkspaceFiles,
    repository::{Branch, CheckoutStats, Comparison, Repository, RepositoryAction},
};
use iced::{
    Center, Fill, Task,
    widget::{column, container, row},
};
use shadcn_iced::{
    button::Size, checkbox::checkbox, dialog::dialog, icon::lucide, popover::popover_with_width,
    primitive::Align,
};

use super::{control, error_text, label, menu_trigger, split_control};
use crate::{
    i18n, scrolling,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub enum Message {
    Read {
        request: u64,
        path: PathBuf,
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
pub enum CommitMessage {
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
    cache: HashMap<PathBuf, Option<Repository>>,
    cache_order: VecDeque<PathBuf>,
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
        if self.path.as_deref() != path {
            self.path = path.map(ToOwned::to_owned);
            self.completed_at = completed.map(ToOwned::to_owned);
            self.request += 1;
            self.reading = false;
            self.refresh_again = false;
            self.snapshot = path
                .and_then(|path| self.cache.get(path))
                .cloned()
                .flatten();
            self.commit = None;
            self.read_error = None;
            self.action_error = None;
            return self.refresh();
        }
        if switched {
            self.completed_at = completed.map(ToOwned::to_owned);
            self.commit = None;
            self.action_error = None;
            if let Some(path) = path
                && !self.cache.contains_key(path)
                && !self.reading
                && self.read_error.is_none()
            {
                return self.refresh();
            }
            return Task::none();
        }
        if self.completed_at.as_deref() != completed {
            self.completed_at = completed.map(ToOwned::to_owned);
            if completed.is_some() {
                return self.refresh();
            }
        }
        Task::none()
    }

    fn remember(&mut self, path: &Path, snapshot: Option<Repository>) {
        if self.cache.contains_key(path) {
            self.cache_order.retain(|entry| entry.as_path() != path);
        } else if self.cache.len() >= MAX_CACHED_REPOSITORIES
            && let Some(oldest) = self.cache_order.pop_front()
        {
            self.cache.remove(&oldest);
        }
        let key = path.to_path_buf();
        self.cache.insert(key.clone(), snapshot);
        self.cache_order.push_back(key);
    }

    fn forget(&mut self, path: &Path) {
        if self.cache.remove(path).is_some() {
            self.cache_order.retain(|entry| entry.as_path() != path);
        }
    }

    fn busy(&self) -> bool {
        self.path
            .as_ref()
            .is_some_and(|project| self.pending.contains(project))
    }

    pub(super) fn refresh(&mut self) -> Task<Message> {
        self.read(None)
    }

    pub(super) fn read(&mut self, stats: Option<CheckoutStats>) -> Task<Message> {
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
        let read_path = path.clone();
        Task::perform(
            ice_desktop_platform::blocking(move || match stats {
                Some(stats) => stats.repository(&read_path),
                None => WorkspaceFiles(read_path).repository(),
            }),
            move |snapshot| Message::Read {
                request,
                path,
                snapshot,
            },
        )
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        session: Option<&dyn ice::client::ProjectService>,
    ) -> Task<Message> {
        match message {
            Message::Read {
                request,
                path,
                snapshot,
            } => {
                if let Ok(repo) = &snapshot
                    && !self.pending.contains(&path)
                {
                    self.remember(&path, repo.clone());
                }
                if request == self.request && self.path.as_ref() == Some(&path) {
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
            }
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
                self.forget(&path);
            }
            Message::OpenDiff => {}
        }
        Task::none()
    }

    fn update_commit(
        &mut self,
        message: CommitMessage,
        session: Option<&dyn ice::client::ProjectService>,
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
                let (Some(session), Some(thread), Some(form)) = (
                    session.map(ice::client::ProjectService::to_owned_service),
                    self.thread.clone(),
                    self.commit.as_mut(),
                ) else {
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
            ice_desktop_platform::blocking(move || {
                work.act_on_repository(branch.as_deref(), action)
            }),
            move |result| Message::Applied { path, result },
        )
    }

    pub(super) fn view(&self, cs: Colors) -> Option<Element<'_, Message>> {
        let error = self
            .action_error
            .as_deref()
            .or(self.read_error.as_deref())
            .filter(|_| self.commit.is_none());
        if self.snapshot.is_none() && error.is_none() && self.commit.is_none() {
            return None;
        }
        let mut body = column![].spacing(2);
        if let Some(repo) = &self.snapshot {
            body = body
                .push(branch_picker(repo, self.busy(), cs))
                .push(self.commit_row(repo, cs))
                .push(changes_row(&repo.comparison, cs));
        }
        if let Some(error) = error {
            body = body.push(error_text(error, cs));
        }
        let base = container(body.width(Fill)).padding([4, 6]);
        Some(self.commit_dialog(base.into(), cs))
    }

    fn commit_row(&self, repo: &Repository, cs: Colors) -> Element<'_, Message> {
        let pt = i18n::panels();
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
        let mut push = item(pt.push_repository).icon(lucide::UPLOAD);
        if repo.can_push && !busy {
            push = push.on_select(Message::Push);
        }
        let options = menu().item(push).width(style::scaled(180.0).min(240.0));
        split_control(
            commit,
            dropdown_menu(menu_trigger(cs), options).align(Align::End),
        )
    }

    fn commit_dialog<'a>(&'a self, base: Element<'a, Message>, cs: Colors) -> Element<'a, Message> {
        let open = self.commit.as_ref();
        let dismiss = Message::Commit(CommitMessage::Dismiss);
        let modal = dialog(base, open.is_some()).on_close(dismiss.clone());
        let Some(form) = open else {
            return modal.into();
        };
        let pt = i18n::panels();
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
                let cancel = style::control(i18n::common().cancel, ButtonStyle::Plain)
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

fn branch_picker(repo: &Repository, busy: bool, cs: Colors) -> Element<'_, Message> {
    let line = row![
        lucide::GIT_BRANCH.sized(15).color(cs.muted),
        label(
            repo.branch
                .as_deref()
                .unwrap_or(i18n::panels().detached_head),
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
                style::ui_text(title)
                    .size(ice_ui::ui_text_size())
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
            scroll.height(
                (repo.branches.len() as f32 * style::scaled(28.0)).min(style::scaled(236.0)),
            )
        }),
        style::scaled(252.0).min(340.0),
    )
    .align(Align::End)
    .close_on_select(true)
    .into()
}

fn changes_row(comparison: &Comparison, cs: Colors) -> Element<'_, Message> {
    let locale = i18n::current();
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
        style::ui_text(format!("+{added}"))
            .size(style::text_xs())
            .color(cs.success),
        style::ui_text(format!("−{removed}"))
            .size(style::text_xs())
            .color(cs.danger)
    ]
    .align_y(Center)
    .spacing(6)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::{ModelSelection, Workspace};

    fn sample_repo(branch: &str) -> Repository {
        Repository {
            branch: Some(branch.into()),
            branches: vec![Branch::Local(branch.into())],
            staged: false,
            dirty: false,
            can_push: false,
            comparison: Comparison::default(),
        }
    }

    #[tokio::test]
    async fn commit_row_shares_hover_but_keeps_menu_clicks_separate()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;
        use iced::{
            Event, Point, Rectangle, Size,
            advanced::{
                layout::{Layout, Limits},
                renderer::{self, Headless},
            },
            mouse,
        };

        let mut repo = sample_repo("master");
        repo.dirty = true;
        repo.can_push = true;
        let pane = Pane::default();
        let dimensions = Size::new(248, 180);
        let viewport = Size::new(dimensions.width as f32, dimensions.height as f32);
        let mut ui = Interface::new(viewport).await?;
        let view = || pane.commit_row(&repo, style::Appearance::Light.colors());
        let (labels, _) = ui.prepare(view(), None);
        let commit = labels.at(i18n::panels().commit).ok_or("missing Commit")?;
        // The far edge used to be an inert spacer outside the dropdown.
        let arrow = Point::new(viewport.width - 2.0, commit.y);

        for appearance in [style::Appearance::Light, style::Appearance::Graphite] {
            let colors = appearance.colors();
            let mut element = pane.commit_row(&repo, colors);
            let widget = element.as_widget_mut();
            let viewport = Rectangle::with_size(ui.viewport);
            let node = widget.layout(
                &mut ui.tree,
                &ui.renderer,
                &Limits::new(Size::ZERO, ui.viewport),
            );
            let mut render = |cursor| {
                iced::advanced::Renderer::reset(&mut ui.renderer, viewport);
                widget.draw(
                    &ui.tree,
                    &mut ui.renderer,
                    &appearance.theme(),
                    &renderer::Style {
                        text_color: colors.text,
                    },
                    Layout::new(&node),
                    cursor,
                    &viewport,
                );
                ui.renderer.screenshot(dimensions, 1.0, colors.elevated)
            };
            let idle = render(mouse::Cursor::Unavailable);
            let hovered = render(mouse::Cursor::Available(commit));
            assert!(hovered == render(mouse::Cursor::Available(arrow)));
            let edge = (arrow.y as usize * dimensions.width as usize + arrow.x as usize) * 4;
            assert_ne!(&idle[edge..edge + 4], &hovered[edge..edge + 4]);
        }

        let mut click = |point| {
            let mut messages = Vec::new();
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                messages.extend(ui.prepare(view(), Some((Event::Mouse(event), point))).1);
            }
            messages
        };
        assert!(matches!(
            click(commit).as_slice(),
            [Message::Commit(CommitMessage::Open)]
        ));
        assert!(click(arrow).is_empty());
        let (labels, _) = ui.prepare(view(), None);
        assert!(labels.at(i18n::panels().push_repository).is_some());
        Ok(())
    }

    #[test]
    fn switching_threads_in_same_path_keeps_snapshot_and_caches_per_path() -> std::io::Result<()> {
        let mut workspace = Workspace::default();
        let path_a = PathBuf::from("repo-a");
        let path_b = PathBuf::from("repo-b");
        workspace.add_project("p-a".into(), path_a.clone(), "Repo A".into(), None)?;
        workspace.add_project("p-b".into(), path_b.clone(), "Repo B".into(), None)?;
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
        };
        workspace.open_thread("t-a1".into(), "p-a".into(), "A1".into(), model.clone())?;
        workspace.open_thread("t-a2".into(), "p-a".into(), "A2".into(), model.clone())?;
        workspace.open_thread("t-b1".into(), "p-b".into(), "B1".into(), model)?;
        let thread_a1 = workspace
            .threads
            .get("t-a1")
            .ok_or_else(|| std::io::Error::other("missing t-a1"))?;
        let thread_a2 = workspace
            .threads
            .get("t-a2")
            .ok_or_else(|| std::io::Error::other("missing t-a2"))?;
        let thread_b1 = workspace
            .threads
            .get("t-b1")
            .ok_or_else(|| std::io::Error::other("missing t-b1"))?;

        let mut pane = Pane::default();

        let _ = pane.sync(Some(&path_a), Some(thread_a1));
        assert!(pane.reading);
        assert!(pane.snapshot.is_none());
        let req_a = pane.request;

        let _ = pane.update(
            Message::Read {
                request: req_a,
                path: path_a.clone(),
                snapshot: Ok(Some(sample_repo("main"))),
            },
            None,
        );
        assert!(!pane.reading);
        assert_eq!(pane.branch(), Some("main"));

        // Switching to another thread in the same checkout keeps the snapshot without re-reading.
        let _ = pane.sync(Some(&path_a), Some(thread_a2));
        assert!(!pane.reading);
        assert_eq!(pane.request, req_a);
        assert_eq!(pane.branch(), Some("main"));

        // Switching to an uncached checkout clears the visible snapshot and starts a read.
        let _ = pane.sync(Some(&path_b), Some(thread_b1));
        assert!(pane.reading);
        assert!(pane.snapshot.is_none());
        let req_b = pane.request;
        let _ = pane.update(
            Message::Read {
                request: req_b,
                path: path_b.clone(),
                snapshot: Ok(Some(sample_repo("topic"))),
            },
            None,
        );
        assert_eq!(pane.branch(), Some("topic"));

        // Switching back to repo-a immediately restores the cached snapshot while refreshing.
        let _ = pane.sync(Some(&path_a), Some(thread_a1));
        assert_eq!(pane.branch(), Some("main"));
        assert!(pane.reading);
        Ok(())
    }
}
