mod review;
use ice_workspace::diff::history::{History, Review};
pub use review::Mode;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use ice_desktop_platform::file_actions;
use ice_ui::{
    Element, context_menu,
    menu::{item, menu},
};
use ice_workspace::diff::{FileChange, FileList, FilePatch, FileStatus, PatchKind, Scope};
use ice_workspace::repository::CheckoutStats;
use iced::{
    Center, Fill, Task,
    widget::{column, container, row, text},
};
use shadcn_iced::{button::Size, icon::lucide};
use tokio::sync::Mutex;

use super::{Scroll, patch};
use crate::{
    i18n, scrolling,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub enum Message {
    SelectLine(patch::Line, bool),
    Comment,
    SetScope(Scope),
    Mode(Mode),
    Search(String, ice_desktop_client::preferences::DiffLayout),
    NextMatch,
    PickRevision(usize),
    ReviewFile(usize),
    HistoryLoaded(u64, Result<Arc<History>, String>),
    ReviewLoaded(u64, Result<Arc<Review>, String>),
    Refresh,
    CheckoutChanged(CheckoutStats),
    Select(usize),
    RetryPatch,
    OpenFile,
    OpenInBrowser(PathBuf),
    Scrolled(bool, iced::widget::scrollable::AbsoluteOffset),
    FilesLoaded {
        request: u64,
        result: Result<Arc<Snapshot>, String>,
    },
    PatchLoaded {
        request: u64,
        result: Result<Arc<FilePatch>, String>,
    },
}

pub enum Action {
    None,
    Task(Task<Message>),
    OpenFile(PathBuf),
    OpenInBrowser(PathBuf),
}

#[derive(Default)]
pub struct Panel {
    review: review::Browser,
    project: Option<String>,
    scope: Scope,
    checkout: Option<PathBuf>,
    lists: Arc<Requests>,
    patches: Arc<Requests>,
    refreshing: bool,
    refresh_again: bool,
    files: Load<FileList>,
    selected: Option<usize>,
    selected_path: Option<Vec<u8>>,
    patch: Load<FilePatch>,
    list_scroll: Scroll,
    patch_scroll: Scroll,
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

#[derive(Debug)]
pub struct Snapshot {
    files: Arc<FileList>,
    patch_request: u64,
    patch: Option<Result<Arc<FilePatch>, String>>,
}

impl Panel {
    pub fn open(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        checkout: Option<&Path>,
    ) -> Task<Message> {
        if self.project.as_deref() != Some(project_id) || self.checkout.as_deref() != checkout {
            self.project = Some(project_id.to_owned());
            self.checkout = checkout.map(Path::to_owned);
            self.scope = Scope::Changes;
            self.reset();
        }
        Task::batch([
            self.reload(session, project_id),
            self.list_scroll.restore(),
            self.patch_scroll.restore(),
        ])
    }

    pub fn release_cache(&mut self) {
        self.review.clear();
        self.refreshing = false;
        self.refresh_again = false;
        self.selected = None;
        self.lists.latest.fetch_add(1, Ordering::Relaxed);
        self.patches.latest.fetch_add(1, Ordering::Relaxed);
        self.files = Load::Idle;
        self.patch = Load::Idle;
    }

    fn reset(&mut self) {
        self.refreshing = false;
        self.refresh_again = false;
        self.selected = None;
        self.selected_path = None;
        self.files = Load::Idle;
        self.patches.latest.fetch_add(1, Ordering::Relaxed);
        self.set_patch(Load::Idle);
        self.list_scroll.offset = Default::default();
        self.patch_scroll.offset = Default::default();
    }

    fn set_patch(&mut self, patch: Load<FilePatch>) {
        // An incremental checkout refresh can reuse the exact patch on screen.
        if let (Load::Ready(current), Load::Ready(next)) = (&self.patch, &patch)
            && Arc::ptr_eq(current, next)
        {
            return;
        }
        self.review.clear_selection();
        self.patch = patch;
    }

    pub fn update(
        &mut self,
        message: Message,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
    ) -> Action {
        if self.project.as_deref() != Some(project_id) {
            return Action::None;
        }
        if matches!(&message, Message::CheckoutChanged(_)) && self.review.active() {
            return if self.review.mode == Mode::Checkout {
                Action::Task(self.review.checkout_changed(self.scope))
            } else {
                Action::None
            };
        }
        match message {
            Message::Scrolled(patch, offset) => {
                if patch {
                    self.patch_scroll.offset = offset;
                } else {
                    self.list_scroll.offset = offset;
                }
            }
            Message::SetScope(scope) if scope != self.scope => {
                self.reset();
                self.scope = scope;
                return Action::Task(self.reload(session, project_id));
            }
            Message::Refresh => return Action::Task(self.reload(session, project_id)),
            Message::CheckoutChanged(stats) => {
                return Action::Task(self.refresh_checkout(session, project_id, stats));
            }
            Message::Select(index) if self.selected != Some(index) => {
                self.patch_scroll.offset = Default::default();
                return Action::Task(self.load_patch(session, project_id, index));
            }
            Message::RetryPatch if matches!(self.patch, Load::Failed(_)) => {
                if let Some(index) = self.selected {
                    return Action::Task(self.load_patch(session, project_id, index));
                }
            }
            Message::OpenInBrowser(path) => return Action::OpenInBrowser(path),
            Message::OpenFile => {
                if let Load::Ready(patch) = &self.patch
                    && let Some(path) = &patch.project_path
                {
                    return Action::OpenFile(path.clone());
                }
            }
            Message::FilesLoaded { request, result } if self.lists.is_latest(request) => {
                self.refreshing = false;
                let mut patch = Task::none();
                match result {
                    Ok(snapshot) => {
                        self.selected =
                            self.selected_path.as_deref().and_then(|path| {
                                snapshot.files.files().iter().position(|file| {
                                    file.new_path().or(file.old_path()) == Some(path)
                                })
                            });
                        self.files = Load::Ready(snapshot.files.clone());
                        if let Some(index) = self.selected {
                            if self.patches.is_latest(snapshot.patch_request)
                                && let Some(result) = &snapshot.patch
                            {
                                self.patches.latest.fetch_add(1, Ordering::Relaxed);
                                self.set_patch(result.clone().into());
                            } else {
                                patch = self.load_patch(session, project_id, index);
                            }
                        } else {
                            self.selected_path = None;
                            self.patches.latest.fetch_add(1, Ordering::Relaxed);
                            self.set_patch(Load::Idle);
                        }
                    }
                    Err(error) => {
                        self.review.clear_selection();
                        self.files = Load::Failed(error);
                    }
                }
                if std::mem::take(&mut self.refresh_again) {
                    return Action::Task(Task::batch([patch, self.reload(session, project_id)]));
                }
                return Action::Task(patch);
            }
            Message::PatchLoaded { request, result } if self.patches.is_latest(request) => {
                self.set_patch(result.into());
                return Action::Task(self.patch_scroll.restore());
            }
            _ => {}
        }
        Action::None
    }

    fn reload(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
    ) -> Task<Message> {
        self.refresh_checkout(session, project_id, CheckoutStats::default())
    }

    fn refresh_checkout(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        stats: CheckoutStats,
    ) -> Task<Message> {
        if self.refreshing {
            self.refresh_again = true;
            return Task::none();
        }
        self.refreshing = true;
        if !matches!(self.files, Load::Ready(_)) {
            self.files = Load::Loading;
        }
        let session = session.to_owned_service();
        let project_id = project_id.to_owned();
        let scope = self.scope;
        let checkout = self.checkout.clone();
        let selected = self.selected_path.clone();
        let cached_patch = match (&self.files, &self.patch) {
            (Load::Ready(list), Load::Ready(patch)) if stats.follows(list) => Some(patch.clone()),
            _ => None,
        };
        let patch_request = self.patches.latest.load(Ordering::Relaxed);
        self.lists.read(
            move || {
                let root = ice_workspace::files::WorkspaceFiles(match checkout {
                    Some(root) => root,
                    None => session.project_root(&project_id)?,
                });
                let files = stats.diff_files(&root.0, &project_id, scope)?;
                let patch = selected.and_then(|path| {
                    let index = files.files().iter().position(|file| {
                        file.new_path().or(file.old_path()) == Some(path.as_slice())
                    })?;
                    if let Some(patch) = cached_patch
                        && stats.reuses_patch(&files, &path)
                    {
                        return Some(Ok(patch));
                    }
                    Some(
                        root.diff_patch(&project_id, &files, index)
                            .map(Arc::new)
                            .map_err(|e| e.to_string()),
                    )
                });
                Ok(Snapshot {
                    files,
                    patch_request,
                    patch,
                })
            },
            |request, result| Message::FilesLoaded { request, result },
        )
    }

    fn load_patch(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
        index: usize,
    ) -> Task<Message> {
        let Load::Ready(list) = &self.files else {
            return Task::none();
        };
        let Some(file) = list.files().get(index) else {
            return Task::none();
        };
        self.selected_path = file.new_path().or(file.old_path()).map(<[u8]>::to_vec);
        self.selected = Some(index);
        let list = list.clone();
        self.set_patch(Load::Loading);
        let session = session.to_owned_service();
        let project_id = project_id.to_owned();
        let checkout = self.checkout.clone();
        self.patches.read(
            move || {
                ice_workspace::files::WorkspaceFiles(match checkout {
                    Some(root) => root,
                    None => session.project_root(&project_id)?,
                })
                .diff_patch(&project_id, &list, index)
            },
            |request, result| Message::PatchLoaded { request, result },
        )
    }

    #[cfg(windows)]
    pub fn accessible_controls<M: Clone>(
        &self,
        controls: &mut std::collections::HashMap<
            iced::widget::Id,
            ice_desktop_platform::accessibility::Control<M>,
        >,
        action: impl Fn(Message) -> M,
    ) {
        use ice_desktop_platform::accessibility::Control;
        controls.insert(
            "diff-open-file".into(),
            Control::button(i18n::panels().open_file, action(Message::OpenFile)),
        );
        if let Load::Ready(files) = &self.files {
            for (index, file) in files.files().iter().enumerate() {
                let label = file_name(file);
                let mut c = Control::new(
                    ice_desktop_platform::accessibility::Role::ListBoxOption,
                    &label,
                );
                c.selected = Some(self.selected == Some(index));
                c.click = Some(action(Message::Select(index)));
                controls.insert(format!("diff-path/{label}").into(), c);
            }
        }
    }
    pub fn view(
        &self,
        colors: Colors,
        layout: ice_desktop_client::preferences::DiffLayout,
    ) -> Element<'_, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let toolbar = row![
            scope_button(
                pt.changes,
                self.review.mode == Mode::Checkout && self.scope == Scope::Changes,
                Message::SetScope(Scope::Changes)
            ),
            scope_button(
                pt.uncommitted,
                self.review.mode == Mode::Checkout && self.scope == Scope::Uncommitted,
                Message::SetScope(Scope::Uncommitted)
            ),
            scope_button(
                pt.diff_turn,
                self.review.mode == Mode::Turn,
                Message::Mode(Mode::Turn)
            ),
            scope_button(
                pt.diff_commit,
                self.review.mode == Mode::Commit,
                Message::Mode(Mode::Commit)
            ),
            iced::widget::Space::new().width(Fill),
            style::icon_button(
                lucide::REFRESH_CW,
                pt.refresh_changes,
                ButtonStyle::Quiet,
                Some(Message::Refresh),
            ),
        ]
        .align_y(Center)
        .spacing(4);
        let comment = self.review.lines.map(|lines| {
            ice_ui::tooltip::tooltip(
                style::control(
                    format!("{} · {}", i18n::composer().quote, lines.label()),
                    ButtonStyle::Selected,
                )
                .size(Size::Sm)
                .on_press(Message::Comment),
                i18n::composer().comment,
            )
        });
        let search = iced::widget::text_input(pt.diff_find, &self.review.query)
            .on_input(move |query| Message::Search(query, layout))
            .on_submit(Message::NextMatch)
            .size(style::scaled(12.0))
            .padding(6);
        let mut body =
            column![toolbar, row![search, comment].align_y(Center).spacing(4)].spacing(8);
        if self.review.active() {
            body = body.push(self.review.view(colors, layout));
            return container(body.width(Fill).height(Fill)).padding(9).into();
        }
        match &self.files {
            Load::Idle | Load::Loading => {
                body = body.push(notice(pt.loading_changes, colors));
            }
            Load::Failed(error) => body = body.push(error_notice(error, colors)),
            Load::Ready(list) => {
                let mut base = locale.diff_base(list.base_label());
                if let Some(id) = list.base_commit() {
                    base.push_str(" · ");
                    base.push_str(&id.to_string()[..7]);
                }
                body = body.push(notice(base, colors));
                if list.truncated || list.rename_detection_limited {
                    let limit = match (list.truncated, list.rename_detection_limited) {
                        (true, true) => pt.diff_limits_both,
                        (true, false) => pt.diff_limit_files,
                        _ => pt.diff_limit_renames,
                    };
                    body = body.push(notice(limit, colors));
                }
                if list.worktree_verification_limited {
                    body = body.push(notice(pt.diff_worktree_verification_limited, colors));
                }
                if list.files().is_empty() {
                    body = body.push(notice(pt.no_changed_files, colors));
                } else {
                    let files = column(list.files().iter().enumerate().map(|(index, file)| {
                        let row = file_row(index, file, self.selected == Some(index), colors);
                        browser_menu(row, list, index, file)
                    }));
                    body = body.push(scrolling::vertical(files, |scroll| {
                        scroll
                            .id(self.list_scroll.id.clone())
                            .on_scroll(|view| Message::Scrolled(false, view.absolute_offset()))
                            .width(Fill)
                            .height(
                                (list.files().len() as f32 * style::scaled(32.0))
                                    .min(style::scaled(192.0)),
                            )
                    }));
                    if let Some(index) = self.selected
                        && let Some(file) = list.files().get(index)
                    {
                        body = body.push(self.patch_view(list, index, file, colors, layout));
                    } else {
                        body = body.push(notice(pt.select_file_for_diff, colors));
                    }
                }
            }
        }
        container(body.width(Fill).height(Fill)).padding(9).into()
    }

    fn patch_view(
        &self,
        list: &FileList,
        index: usize,
        file: &FileChange,
        colors: Colors,
        layout: ice_desktop_client::preferences::DiffLayout,
    ) -> Element<'_, Message> {
        let pt = i18n::panels();
        let data = match &self.patch {
            Load::Ready(data) => Some(data),
            _ => None,
        };
        let mut header = row![
            container(
                style::ui_text(file_name(file))
                    .size(style::scaled(12.0))
                    .font(style::ui_font_semibold())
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
                    .push(
                        style::ui_text(format!("+{added}"))
                            .size(style::scaled(11.0))
                            .color(colors.success),
                    )
                    .push(
                        style::ui_text(format!("−{removed}"))
                            .size(style::scaled(11.0))
                            .color(colors.danger),
                    );
            }
            if data.project_path.is_some() {
                header = header.push(
                    container(
                        style::control(pt.open_file, ButtonStyle::Quiet)
                            .size(Size::Sm)
                            .text_size(style::scaled(12.0))
                            .on_press(Message::OpenFile),
                    )
                    .id("diff-open-file"),
                );
            }
        }
        let mut body = column![browser_menu(header.into(), list, index, file)].spacing(5);
        match &self.patch {
            Load::Idle | Load::Loading => body = body.push(notice(pt.loading_patch, colors)),
            Load::Failed(error) => {
                body = body.push(error_notice(error, colors)).push(
                    style::control(pt.retry_patch, ButtonStyle::Quiet)
                        .size(Size::Sm)
                        .text_size(style::scaled(12.0))
                        .on_press(Message::RetryPatch),
                );
            }
            Load::Ready(data) => {
                let label = match data.kind {
                    PatchKind::Text { .. } => None,
                    PatchKind::Metadata => Some(pt.file_metadata_changed),
                    PatchKind::Binary => Some(pt.binary_file_changed),
                    PatchKind::TooLarge => Some(pt.file_too_large_for_patch),
                };
                if let Some(label) = label {
                    body = body.push(notice(label, colors));
                }
                if data.truncated {
                    body = body.push(notice(pt.patch_preview_limit, colors));
                }
                if !data.contents.is_empty() {
                    body = body.push(crate::scrolling::smooth(
                        patch::with_selection(
                            &data.contents,
                            layout,
                            colors,
                            Some(self.review.interaction()),
                        )
                        .id(self.patch_scroll.id.clone())
                        .on_scroll(|view| Message::Scrolled(true, view.absolute_offset())),
                    ));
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
                ice_desktop_platform::blocking(move || {
                    let _guard = guard;
                    work().map(Arc::new)
                })
                .await
            },
            move |result| message(request, result),
        )
    }
}

fn scope_button(label: &'static str, active: bool, message: Message) -> Element<'static, Message> {
    let style = if active {
        ButtonStyle::Selected
    } else {
        ButtonStyle::Quiet
    };
    style::control(label, style)
        .size(Size::Sm)
        .text_size(style::scaled(12.0))
        .padding_x(6.0)
        .on_press(message)
        .into()
}

fn browser_menu<'a>(
    area: Element<'a, Message>,
    list: &FileList,
    index: usize,
    file: &FileChange,
) -> Element<'a, Message> {
    if file
        .new_path()
        .and_then(ice_workspace::diff::native_path)
        .is_some_and(file_actions::is_html)
        && let Some(path) = list.working_file(index)
    {
        let options = menu().item(
            item(i18n::transcript().open_in_browser)
                .icon(lucide::GLOBE)
                .on_select(Message::OpenInBrowser(path)),
        );
        return context_menu(area, options).into();
    }
    area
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
        style::ui_text(file_name(file))
            .size(style::scaled(12.0))
            .color(colors.text)
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .clip(true);
    let content = row![
        style::ui_text(label)
            .size(style::scaled(12.0))
            .color(tone)
            .width(style::scaled(13.0)),
        name
    ]
    .align_y(Center)
    .spacing(6);
    let style = if active {
        ButtonStyle::Selected
    } else {
        ButtonStyle::Plain
    };
    container(
        style::control_with(content, style)
            .size(Size::Sm)
            .padding_x(7.0)
            .width(Fill)
            .on_press(Message::Select(index)),
    )
    .id(format!("diff-path/{}", file_name(file)))
    .width(Fill)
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
    style::ui_text(label)
        .size(style::scaled(12.0))
        .color(colors.muted)
        .into()
}

fn error_notice(error: &str, colors: Colors) -> Element<'_, Message> {
    style::ui_text(error)
        .size(style::scaled(12.0))
        .color(colors.danger)
        .wrapping(text::Wrapping::Glyph)
        .into()
}

#[cfg(feature = "test-support")]
impl Panel {
    pub fn selected_patch(&self) -> Option<&str> {
        match &self.patch {
            Load::Ready(patch) => Some(&patch.contents),
            _ => None,
        }
    }
    pub fn selected_path(&self) -> Option<&[u8]> {
        self.selected_path.as_deref()
    }
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }
    pub fn loaded_files(&self) -> Option<&FileList> {
        match &self.files {
            Load::Ready(files) => Some(files),
            _ => None,
        }
    }
}
