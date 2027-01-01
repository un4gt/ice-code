use super::{
    Action, ButtonStyle, Colors, Element, History, Load, Message, Panel, Review, Scope, Size,
    error_notice, i18n, notice, patch, scrolling, style,
};
use crate::files::Source;
use ice::orchestration::Thread;
use ice_desktop_client::{preferences::DiffLayout, remote::Remote};
use ice_workspace::diff::{PatchKind, history};
use iced::{
    Fill, Task,
    widget::{column, container, text},
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Checkout,
    Turn,
    Commit,
}

#[derive(Clone, Debug)]
enum Revision {
    Turn {
        id: uuid::Uuid,
        number: Option<usize>,
        diff: Option<Arc<str>>,
    },
    Commit(String),
}

#[derive(Clone, Debug)]
struct Choice {
    label: String,
    revision: Revision,
}

impl PartialEq for Choice {
    fn eq(&self, other: &Self) -> bool {
        match (&self.revision, &other.revision) {
            (Revision::Turn { id: a, .. }, Revision::Turn { id: b, .. }) => a == b,
            (Revision::Commit(a), Revision::Commit(b)) => a == b,
            _ => false,
        }
    }
}

impl std::fmt::Display for Choice {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str(&self.label)
    }
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) lines: Option<patch::Selection>,
    anchor: Option<patch::Line>,
    pub(super) mode: Mode,
    pub(super) query: String,
    root: PathBuf,
    remote: Option<Remote>,
    thread: String,
    choices: Vec<Choice>,
    current: usize,
    recent: bool,
    request: u64,
    data: Load<Review>,
    matches: Vec<usize>,
    selected: Option<usize>,
    layout: Option<DiffLayout>,
    scroll: crate::Scroll,
    refresh_pending: bool,
}

impl Panel {
    pub fn open_workspace(
        &mut self,
        source: Source<'_>,
        project: &str,
        root: &Path,
        checkout: Option<&Path>,
        thread: Option<&Thread>,
    ) -> Task<Message> {
        let root = checkout.unwrap_or(root);
        if self.project.as_deref() != Some(project) || self.review.root != root {
            self.release_cache();
            self.scope = Scope::Changes;
            self.review.mode = Mode::Checkout;
            self.review.query.clear();
            self.selected_path = None;
        }
        self.review.root = root.to_owned();
        self.review.remote = match source {
            Source::Local(_) => None,
            Source::Remote { client, .. } => Some(client.clone()),
        };
        self.project = Some(project.to_owned());
        self.checkout = checkout.map(Path::to_owned);
        if let Source::Local(session) = source
            && !self.review.active()
        {
            return self.open(session, project, checkout);
        }
        self.review.refresh(self.scope, thread)
    }

    pub fn update_workspace(
        &mut self,
        message: Message,
        source: Source<'_>,
        project: &str,
        thread: Option<&Thread>,
    ) -> Action {
        if self.project.as_deref() != Some(project) {
            return Action::None;
        }
        match message {
            Message::SelectLine(line, pressed) => {
                if pressed {
                    self.review.anchor = Some(line);
                    self.review.lines = Some(patch::Selection::new(line, line));
                } else if let Some(start) = self.review.anchor.take() {
                    self.review.lines = Some(patch::Selection::new(start, line));
                }
                return Action::None;
            }
            Message::SetScope(scope) => {
                if scope == self.scope && self.review.mode == Mode::Checkout {
                    return Action::None;
                }
                self.scope = scope;
                self.reset();
                self.review.clear();
                self.review.mode = Mode::Checkout;
            }
            Message::Mode(mode) => {
                if self.review.mode == mode {
                    return Action::None;
                }
                self.review.clear();
                self.review.mode = mode;
            }
            Message::Search(value, layout) => {
                self.review.layout = Some(layout);
                let was_active = self.review.active();
                self.review.query = value;
                if self.review.active() == was_active {
                    self.review.filter();
                    return Action::Task(self.review.show_match());
                }
                self.review.clear();
                if !self.review.active() {
                    self.reset();
                }
            }
            Message::Refresh if self.review.active() => {}
            Message::PickRevision(index) if index < self.review.choices.len() => {
                self.review.current = index;
                return Action::Task(self.review.load(self.scope));
            }
            Message::NextMatch if !self.review.query.trim().is_empty() => {
                self.review.next_match();
                return Action::Task(self.review.show_match());
            }
            Message::ReviewFile(index) => {
                if self.review.matches.contains(&index) {
                    self.review.select_file(Some(index));
                    return Action::Task(self.review.show_match());
                }
                return Action::None;
            }
            Message::ReviewLoaded(request, result) => {
                if self.review.request == request {
                    self.review.data = result.into();
                    self.review.filter();
                    if std::mem::take(&mut self.review.refresh_pending) {
                        return Action::Task(self.review.load(self.scope));
                    }
                    return Action::Task(self.review.show_match());
                }
                return Action::None;
            }
            Message::HistoryLoaded(request, result) => {
                if self.review.request != request {
                    return Action::None;
                }
                match result {
                    Ok(history) => {
                        self.review.recent = history.truncated;
                        let choices = history
                            .commits
                            .iter()
                            .map(|c| Choice {
                                label: format!(
                                    "{} · {}",
                                    c.sha.chars().take(7).collect::<String>(),
                                    ice_desktop_client::short(&c.subject, 48)
                                ),
                                revision: Revision::Commit(c.sha.clone()),
                            })
                            .collect();
                        self.review.set_choices(choices);
                        return Action::Task(self.review.load(self.scope));
                    }
                    Err(error) => self.review.data = Load::Failed(error),
                }
                return Action::None;
            }
            other => {
                if let Source::Local(session) = source
                    && !self.review.active()
                {
                    return self.update(other, session, project);
                }
                return Action::None;
            }
        }
        if let Source::Local(session) = source
            && !self.review.active()
        {
            Action::Task(self.reload(session, project))
        } else {
            Action::Task(self.review.refresh(self.scope, thread))
        }
    }
}

impl Panel {
    pub fn take_comment(&mut self) -> Option<ice::prompt_context::Reference> {
        let lines = self.review.lines.take()?;
        self.review.anchor = None;
        let (path, contents) = if self.review.active() {
            let Load::Ready(review) = &self.review.data else {
                return None;
            };
            let file = review.files.get(self.review.selected?)?;
            (file.path.to_string(), file.patch.contents.as_str())
        } else {
            let Load::Ready(patch) = &self.patch else {
                return None;
            };
            (
                String::from_utf8_lossy(self.selected_path.as_ref()?).into_owned(),
                patch.contents.as_str(),
            )
        };
        let (section, title) = match self.review.mode {
            Mode::Checkout => match self.scope {
                Scope::Changes => ("changes".to_owned(), "Changes"),
                Scope::Uncommitted => ("uncommitted".to_owned(), "Uncommitted"),
            },
            Mode::Commit | Mode::Turn => {
                let choice = self.review.choices.get(self.review.current)?;
                let section = match &choice.revision {
                    Revision::Commit(sha) => format!("commit:{sha}"),
                    Revision::Turn { id, .. } => format!("turn:{id}"),
                };
                (section, choice.label.as_str())
            }
        };
        let range = lines.first.index..lines.last.index + 1;
        let snapshot = selected_patch(contents, lines)?;
        Some(ice::prompt_context::Reference::review(
            &path,
            &section,
            title,
            range,
            &lines.label(),
            snapshot,
        ))
    }
}

fn selected_patch(contents: &str, lines: patch::Selection) -> Option<String> {
    let mut snapshot = Vec::new();
    let mut hunk = None;
    for (index, line) in contents.lines().enumerate().take(lines.last.index + 1) {
        if line.starts_with("@@ ") {
            hunk = Some(line);
            continue;
        }
        if index < lines.first.index {
            continue;
        }
        let keep = match line.as_bytes().first() {
            Some(b'-') => lines.includes(index, true),
            Some(b'+') => lines.includes(index, false),
            Some(b' ') => true,
            _ => false,
        };
        if keep {
            if let Some(header) = hunk.take() {
                snapshot.push(header)
            }
            snapshot.push(line);
        }
    }
    (!snapshot.is_empty()).then(|| snapshot.join("\n"))
}

impl Browser {
    pub(super) fn interaction(&self) -> patch::Interaction<Message> {
        patch::Interaction {
            selected: self.lines,
            event: Message::SelectLine,
        }
    }
    pub(super) fn active(&self) -> bool {
        self.remote.is_some() || self.mode != Mode::Checkout || !self.query.trim().is_empty()
    }

    // Invalidate both endpoints with the displayed patch, never on receipt
    // of a message that might belong to an older request.
    pub(super) fn clear_selection(&mut self) {
        self.lines = None;
        self.anchor = None;
    }

    fn select_file(&mut self, index: Option<usize>) {
        if self.selected != index {
            self.clear_selection();
            self.selected = index;
        }
    }

    pub(super) fn clear(&mut self) {
        self.clear_selection();
        self.request = self.request.wrapping_add(1);
        self.data = Load::Idle;
        self.choices.clear();
        self.matches.clear();
        self.selected = None;
        self.current = 0;
        self.recent = false;
        self.refresh_pending = false;
    }

    fn set_choices(&mut self, choices: Vec<Choice>) {
        self.current = self
            .choices
            .get(self.current)
            .and_then(|previous| choices.iter().position(|choice| choice == previous))
            .unwrap_or(0);
        self.choices = choices;
    }

    fn begin_load(&mut self) -> u64 {
        self.clear_selection();
        self.request = self.request.wrapping_add(1);
        self.data = Load::Loading;
        self.matches.clear();
        self.selected = None;
        self.request
    }

    fn refresh(&mut self, scope: Scope, thread: Option<&Thread>) -> Task<Message> {
        match self.mode {
            Mode::Checkout => self.load(scope),
            Mode::Turn => {
                self.thread = thread.map(|t| t.id.clone()).unwrap_or_default();
                let choices = thread
                    .map(Thread::local_runs)
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, run)| run.chat_message_id().is_some())
                    .map(|(index, run)| {
                        let prompt = run.prompt.lines().next().unwrap_or_default();
                        Choice {
                            label: format!(
                                "#{} · {}",
                                run.remote_diff_turn_count.unwrap_or(index + 1),
                                ice_desktop_client::short(prompt, 48)
                            ),
                            revision: Revision::Turn {
                                id: run.id,
                                number: run.remote_diff_turn_count,
                                diff: run.diff.clone(),
                            },
                        }
                    })
                    .collect();
                self.set_choices(choices);
                self.load(scope)
            }
            Mode::Commit => {
                let request = self.begin_load();
                let root = self.root.clone();
                let remote = self.remote.clone();
                Task::perform(
                    async move {
                        if let Some(remote) = remote {
                            let data = remote
                                .request("review.getBranchCommits", json!({"cwd":root}))
                                .await
                                .map_err(|e| e.to_string())?;
                            serde_json::from_value::<History>(data)
                                .map(Arc::new)
                                .map_err(|e| e.to_string())
                        } else {
                            ice_desktop_platform::blocking(move || {
                                let Some(repo) = ice_workspace::repository::open(&root)? else {
                                    return Ok(Arc::new(History::default()));
                                };
                                history::commits(&repo, None).map(Arc::new)
                            })
                            .await
                        }
                    },
                    move |result| Message::HistoryLoaded(request, result),
                )
            }
        }
    }

    pub(super) fn checkout_changed(&mut self, scope: Scope) -> Task<Message> {
        if matches!(self.data, Load::Loading) {
            self.refresh_pending = true;
            return Task::none();
        }
        self.load(scope)
    }

    fn load(&mut self, scope: Scope) -> Task<Message> {
        let request = self.begin_load();
        let revision = self.choices.get(self.current).map(|c| c.revision.clone());
        if self.mode != Mode::Checkout && revision.is_none() {
            self.data = Load::Idle;
            return Task::none();
        }
        let remote = self.remote.clone();
        let root = self.root.clone();
        let thread = self.thread.clone();
        Task::perform(
            async move {
                let sha = match revision {
                    Some(Revision::Turn { id, number, diff }) => {
                        let contents = if let (Some(remote), Some(count)) = (&remote, number) {
                            let params = json!({
                                "threadId": thread, "fromTurnCount": count - 1, "toTurnCount": count
                            });
                            let result = remote
                                .request("orchestration.getTurnDiff", params)
                                .await
                                .map_err(|error| error.to_string())?;
                            if result["iceRunId"] != id.to_string() {
                                return Err("The thread changed. Refresh the turn list.".to_owned());
                            }
                            result["diff"].as_str().map(Arc::<str>::from)
                        } else {
                            diff
                        };
                        let Some(contents) = contents else {
                            return Err(i18n::panels().diff_not_captured.into());
                        };
                        return ice_desktop_platform::blocking(move || {
                            Review::turn(&contents).map(Arc::new)
                        })
                        .await;
                    }
                    Some(Revision::Commit(sha)) => Some(sha),
                    None => None,
                };
                if let Some(remote) = remote {
                    let kind = if scope == Scope::Changes {
                        "branch-range"
                    } else {
                        "working-tree"
                    };
                    let params = json!({
                        "cwd": root, "sourceKind": kind, "commitSha": sha, "iceFilePatches": true
                    });
                    let mut data = remote
                        .request("review.getDiffPreview", params)
                        .await
                        .map_err(|error| error.to_string())?;
                    if let Some(review) = data.get_mut("iceReview") {
                        return serde_json::from_value::<Review>(review.take())
                            .map(Arc::new)
                            .map_err(|e| e.to_string());
                    }
                    // Older hosts return only the combined unified diff.
                    ice_desktop_platform::blocking(move || {
                        let source = &data["sources"][0];
                        let mut review = Review::turn(source["diff"].as_str().unwrap_or_default())?;
                        review.truncated |= source["truncated"] == true
                            || source["files"]
                                .as_array()
                                .is_some_and(|files| files.len() > review.files.len());
                        Ok(Arc::new(review))
                    })
                    .await
                } else {
                    ice_desktop_platform::blocking(move || {
                        Review::checkout(&root, scope, sha.as_deref()).map(Arc::new)
                    })
                    .await
                }
            },
            move |result| Message::ReviewLoaded(request, result),
        )
    }

    fn filter(&mut self) {
        self.matches.clear();
        let Load::Ready(data) = &self.data else {
            return;
        };
        let query = self.query.trim().to_lowercase();
        for (index, file) in data.files.iter().enumerate() {
            if query.is_empty()
                || file.path.to_lowercase().contains(&query)
                || file.patch.contents.to_lowercase().contains(&query)
            {
                self.matches.push(index);
            }
        }
        if !self
            .selected
            .is_some_and(|index| self.matches.contains(&index))
        {
            self.select_file(self.matches.first().copied());
        }
    }

    fn next_match(&mut self) {
        if let Some(index) = self
            .matches
            .iter()
            .position(|number| Some(*number) == self.selected)
        {
            let next = self
                .matches
                .get(index + 1)
                .or_else(|| self.matches.first())
                .copied();
            self.select_file(next);
        }
    }

    fn show_match(&mut self) -> Task<Message> {
        let Load::Ready(review) = &self.data else {
            return Task::none();
        };
        let Some(file) = self.selected.and_then(|index| review.files.get(index)) else {
            return Task::none();
        };
        self.scroll.offset.y = self.layout.map_or(0.0, |layout| {
            patch::first_match_offset(&file.patch.contents, &self.query, layout)
        });
        self.scroll.restore()
    }

    pub(super) fn view(&self, colors: Colors, layout: DiffLayout) -> Element<'_, Message> {
        let pt = i18n::panels();
        let mut body = column![].spacing(6);
        if !self.choices.is_empty() {
            let choices = &self.choices;
            let picker = iced::widget::pick_list(
                choices.as_slice(),
                choices.get(self.current),
                move |choice| {
                    Message::PickRevision(choices.iter().position(|c| c == &choice).unwrap_or(0))
                },
            )
            .width(Fill)
            .text_size(style::scaled(12.0));
            body = body.push(picker);
        }
        if self.recent {
            body = body.push(notice(pt.diff_recent, colors));
        }
        match &self.data {
            Load::Loading => body = body.push(notice(pt.loading_changes, colors)),
            Load::Failed(error) => body = body.push(error_notice(error, colors)),
            Load::Idle => {
                body = body.push(notice(
                    if self.mode == Mode::Turn {
                        pt.diff_no_turns
                    } else {
                        pt.diff_no_commits
                    },
                    colors,
                ))
            }
            Load::Ready(review) => {
                if !review.base.is_empty() {
                    body = body.push(notice(i18n::current().diff_base(&review.base), colors));
                }
                if review.truncated {
                    body = body.push(notice(pt.diff_partial, colors));
                }
                if self.matches.is_empty() {
                    if !review.truncated || !self.query.trim().is_empty() {
                        body = body.push(notice(
                            if self.query.trim().is_empty() {
                                pt.no_changed_files
                            } else {
                                pt.diff_no_match
                            },
                            colors,
                        ));
                    }
                } else {
                    let files = column(self.matches.iter().map(|&index| {
                        let file = &review.files[index];
                        let variant = if self.selected == Some(index) {
                            ButtonStyle::Selected
                        } else {
                            ButtonStyle::Quiet
                        };
                        let label = match file.patch.kind {
                            PatchKind::Text { added, removed } => {
                                format!("+{added}  −{removed}    {}", file.path)
                            }
                            _ => file.path.clone(),
                        };
                        let content = container(
                            style::ui_text(label)
                                .size(style::scaled(12.0))
                                .wrapping(text::Wrapping::None),
                        )
                        .width(Fill)
                        .clip(true);
                        style::control_with(content, variant)
                            .size(Size::Sm)
                            .width(Fill)
                            .on_press(Message::ReviewFile(index))
                            .into()
                    }));
                    body = body.push(scrolling::vertical(files, |s| {
                        s.width(Fill)
                            .height(style::scaled(32.0) * self.matches.len().min(5) as f32)
                    }));
                    if let Some(file) = self.selected.and_then(|i| review.files.get(i)) {
                        if !self.query.trim().is_empty()
                            && let Some(position) =
                                self.matches.iter().position(|i| Some(*i) == self.selected)
                        {
                            body = body.push(notice(
                                format!(
                                    "{} / {}  ·  {}",
                                    position + 1,
                                    self.matches.len(),
                                    file.path
                                ),
                                colors,
                            ));
                        }
                        let label = match file.patch.kind {
                            PatchKind::Binary => Some(pt.binary_file_changed),
                            PatchKind::TooLarge => Some(pt.file_too_large_for_patch),
                            PatchKind::Metadata => Some(pt.file_metadata_changed),
                            PatchKind::Text { .. } => None,
                        };
                        if let Some(label) = label {
                            body = body.push(notice(label, colors));
                        }
                        if file.patch.truncated {
                            body = body.push(notice(pt.patch_preview_limit, colors));
                        }
                        if !file.patch.contents.is_empty() {
                            body = body.push(scrolling::smooth(
                                patch::with_selection(
                                    &file.patch.contents,
                                    layout,
                                    colors,
                                    Some(self.interaction()),
                                )
                                .id(self.scroll.id.clone()),
                            ));
                        }
                    }
                }
            }
        }
        body.width(Fill).height(Fill).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn late_diff_results_preserve_the_drag_and_comment_on_the_current_file()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice::prompt_context::Reference;
        use ice_code_server::local::Session;
        use ice_workspace::diff::{FilePatch, TurnFile};

        let dir = tempfile::tempdir()?;
        let session = Session::open_with_config(
            &dir.path().join("state"),
            ice::config::ConfigFile::new(dir.path().join("config.toml")),
        )?;
        let send = |panel: &mut Panel, message| {
            panel.update_workspace(message, Source::Local(&session), "p", None)
        };
        let file = |name: &str| TurnFile {
            path: name.into(),
            patch: FilePatch {
                kind: PatchKind::Text {
                    added: 2,
                    removed: 1,
                },
                contents: format!("@@ -1 +1,2 @@\n-old\n+first {name}\n+last"),
                truncated: false,
                project_path: None,
            },
        };
        let line = |number: usize| patch::Line {
            index: number + 1,
            number: number as u64,
            old: false,
            split: true,
        };
        let mut panel = Panel {
            project: Some("p".into()),
            ..Panel::default()
        };
        panel.review.query = "first".into();
        send(&mut panel, Message::Refresh);
        let old = panel.review.request;
        send(&mut panel, Message::Refresh);
        let current = panel.review.request;
        let review = Review {
            files: vec![file("a.rs"), file("b.rs")],
            ..Review::default()
        };
        send(
            &mut panel,
            Message::ReviewLoaded(current, Ok(Arc::new(review))),
        );
        send(&mut panel, Message::ReviewFile(1));
        send(&mut panel, Message::SelectLine(line(2), true));
        send(
            &mut panel,
            Message::ReviewLoaded(old, Ok(Arc::new(Review::default()))),
        );
        send(&mut panel, Message::SelectLine(line(1), false));
        send(
            &mut panel,
            Message::HistoryLoaded(old, Err("late history".into())),
        );
        let Some(Reference::Snapshot(comment)) = panel.take_comment() else {
            return Err("late response discarded the selected lines".into());
        };
        assert_eq!(comment["filePath"], "b.rs");
        assert_eq!(comment["rangeLabel"], "+1 to +2");
        assert_eq!(comment["diff"], "@@ -1 +1,2 @@\n+first b.rs\n+last");

        send(&mut panel, Message::SelectLine(line(1), true));
        send(&mut panel, Message::ReviewFile(0));
        send(&mut panel, Message::SelectLine(line(2), false));
        assert!(panel.take_comment().is_none());

        // Checkout uses independent request counters for its file list and patch.
        panel.release_cache();
        panel.review.query.clear();
        panel.selected_path = Some(b"b.rs".to_vec());
        let patch = Arc::new(file("b.rs").patch);
        panel.set_patch(Load::Ready(patch.clone()));
        send(&mut panel, Message::SelectLine(line(1), true));
        send(
            &mut panel,
            Message::FilesLoaded {
                request: 0,
                result: Err("superseded list".into()),
            },
        );
        send(&mut panel, Message::SelectLine(line(2), false));
        send(
            &mut panel,
            Message::PatchLoaded {
                request: 0,
                result: Ok(Arc::new(file("a.rs").patch)),
            },
        );
        panel.set_patch(Load::Ready(patch));
        let Some(Reference::Snapshot(comment)) = panel.take_comment() else {
            return Err("late checkout response discarded the selected lines".into());
        };
        assert_eq!(comment["filePath"], "b.rs");
        assert_eq!(comment["diff"], "@@ -1 +1,2 @@\n+first b.rs\n+last");

        send(&mut panel, Message::SelectLine(line(1), true));
        panel.set_patch(Load::Ready(Arc::new(file("a.rs").patch)));
        send(&mut panel, Message::SelectLine(line(2), false));
        assert!(panel.take_comment().is_none());
        session.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn dragging_across_patch_rows_emits_both_endpoints()
    -> Result<(), Box<dyn std::error::Error>> {
        use iced::{Event, mouse};
        for layout in [DiffLayout::Unified, DiffLayout::Split] {
            let mut ui =
                ice_ui::test_interface::Interface::new(iced::Size::new(640., 200.)).await?;
            let patch = "@@ -1,1 +1,2 @@\n-old\n+first\n+last";
            let browser = Browser::default();
            let view = || {
                patch::with_selection(
                    patch,
                    layout,
                    crate::style::Appearance::Light.colors(),
                    Some(browser.interaction()),
                )
                .into()
            };
            let (labels, _) = ui.prepare(view(), None);
            let first = labels.at("+first").ok_or("first")?;
            let last = labels.at("+last").ok_or("last")?;
            let (_, pressed) = ui.prepare(
                view(),
                Some((
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    first,
                )),
            );
            let (_, released) = ui.prepare(
                view(),
                Some((
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    last,
                )),
            );
            assert!(
                matches!(pressed.as_slice(),[Message::SelectLine(line,true)] if line.number==1&&!line.old),
                "{pressed:?}"
            );
            assert!(
                matches!(released.as_slice(),[Message::SelectLine(line,false)] if line.number==2&&!line.old),
                "{released:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn reversed_split_selection_excludes_deletions_from_the_new_side() {
        let line = |index| patch::Line {
            index,
            old: false,
            number: index as u64,
            split: true,
        };
        let lines = patch::Selection::new(line(4), line(1));
        let patch = "@@ -1,2 +1,3 @@\n a\n-removed\n+first\n+second\n next";
        assert_eq!(
            selected_patch(patch, lines).as_deref(),
            Some("@@ -1,2 +1,3 @@\n a\n+first\n+second")
        );
    }

    #[test]
    fn search_finds_text_in_other_files_and_ignores_obsolete_loads()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = ["apple","梨子","ICE CODE"].iter().enumerate().map(|(index,word)| {
            format!("diff --git a/{index}.txt b/{index}.txt\n--- a/{index}.txt\n+++ b/{index}.txt\n@@ -1 +1 @@\n-old\n+{word}\n")
        }).collect::<String>();
        let review = Review::turn(&input)?;
        assert_eq!(review.files.len(), 3);
        let mut browser = Browser {
            data: Load::Ready(Arc::new(review)),
            ..Browser::default()
        };
        for (query, expected) in [
            ("梨子", Some(1)),
            ("ice code", Some(2)),
            ("0.txt", Some(0)),
            ("missing", None),
        ] {
            browser.query = query.to_string();
            browser.filter();
            assert_eq!(browser.selected, expected);
            assert_eq!(browser.matches.len(), usize::from(expected.is_some()));
        }
        let request = browser.request;
        browser.query = "old".into();
        browser.filter();
        assert_eq!(browser.selected, Some(0));
        browser.next_match();
        assert_eq!(browser.selected, Some(1));
        browser.next_match();
        browser.next_match();
        assert_eq!(browser.selected, Some(0));
        browser.clear();
        assert_ne!(browser.request, request);
        assert!(Review::turn("")?.files.is_empty());
        assert!(Review::turn(&format!("{input}\n\n[truncated]"))?.truncated);
        Ok(())
    }
}
